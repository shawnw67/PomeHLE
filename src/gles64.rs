/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Minimal recording OpenGL ES layer for the ARM64 prototype.
//!
//! This does not rasterise. It implements the object/binding state EAGL setup
//! needs and records the first draw call, so the ARM64 call chain can reach
//! actual game rendering code before a host GL backend is wired in. Returns
//! plausible values (framebuffer complete, 1x1 objects, version strings) so
//! apps do not fail their capability checks.

use crate::image::Image;
use crate::mem64::Mem64;
use std::collections::{HashMap, HashSet};

const STRING_ARENA_BASE: u64 = 0x9_0000_0000;
const STRING_ARENA_SIZE: u64 = 0x1_0000;

const GL_FRAMEBUFFER_BINDING_OES: u32 = 0x8ca6;
const GL_RENDERBUFFER_BINDING_OES: u32 = 0x8ca7;
const GL_VIEWPORT: u32 = 0x0ba2;
const GL_MAX_TEXTURE_SIZE: u32 = 0x86a3;
const GL_MAX_TEXTURE_UNITS: u32 = 0x84e2;
const GL_FRAMEBUFFER_COMPLETE_OES: u32 = 0x8cd5;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_TEXTURE_ENV: u32 = 0x2300;
const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
const GL_MODULATE: u32 = 0x2100;
const GL_DECAL: u32 = 0x2101;
const GL_REPLACE: u32 = 0x1e01;
const GL_BLEND: u32 = 0x0be2;
const GL_ADD: u32 = 0x0104;
const GL_FLOAT: u32 = 0x1406;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNSIGNED_SHORT: u32 = 0x1403;
const GL_RGBA: u32 = 0x1908;
const GL_RGB: u32 = 0x1907;
const GL_ALPHA: u32 = 0x1906;
const GL_LUMINANCE: u32 = 0x1909;
const GL_LUMINANCE_ALPHA: u32 = 0x190a;
const GL_BGRA_EXT: u32 = 0x80e1;
const GL_PROJECTION: u32 = 0x1701;
const GL_MODELVIEW: u32 = 0x1700;
const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
const GL_VERTEX_ARRAY: u32 = 0x8074;
const GL_COLOR_ARRAY: u32 = 0x8076;

#[derive(Clone, Debug)]
struct Texture64 {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct Pointer64 {
    pointer: u64,
    size: usize,
    stride: usize,
    kind: u32,
}

fn format_channels(format: u32) -> usize {
    match format {
        GL_RGBA | GL_BGRA_EXT => 4,
        GL_RGB => 3,
        GL_ALPHA | GL_LUMINANCE => 1,
        GL_LUMINANCE_ALPHA => 2,
        _ => 4,
    }
}

fn decode_pixel(bytes: &[u8], source: usize, format: u32) -> [u8; 4] {
    match format {
        GL_RGBA => [
            bytes[source],
            bytes[source + 1],
            bytes[source + 2],
            bytes[source + 3],
        ],
        GL_BGRA_EXT => [
            bytes[source + 2],
            bytes[source + 1],
            bytes[source],
            bytes[source + 3],
        ],
        GL_RGB => [bytes[source], bytes[source + 1], bytes[source + 2], 255],
        GL_ALPHA => [255, 255, 255, bytes[source]],
        GL_LUMINANCE => [bytes[source], bytes[source], bytes[source], 255],
        GL_LUMINANCE_ALPHA => [
            bytes[source],
            bytes[source],
            bytes[source],
            bytes[source + 1],
        ],
        _ => [255, 0, 255, 255],
    }
}

fn identity() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn multiply(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    // OpenGL matrices are column-major: element (row, column) is at
    // `column * 4 + row`.
    let mut out = [0.0f32; 16];
    for column in 0..4 {
        for row in 0..4 {
            out[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
        }
    }
    out
}

#[inline]
fn blend_factor(factor: u32, s: [f32; 4], d: [f32; 4]) -> [f32; 4] {
    match factor {
        0x0000 => [0.0; 4],                                         // GL_ZERO
        0x0001 => [1.0; 4],                                         // GL_ONE
        0x0300 => s,                                                // GL_SRC_COLOR
        0x0301 => [1.0 - s[0], 1.0 - s[1], 1.0 - s[2], 1.0 - s[3]], // GL_ONE_MINUS_SRC_COLOR
        0x0302 => [s[3]; 4],                                        // GL_SRC_ALPHA
        0x0303 => [1.0 - s[3]; 4],                                  // GL_ONE_MINUS_SRC_ALPHA
        0x0304 => [d[3]; 4],                                        // GL_DST_ALPHA
        0x0305 => [1.0 - d[3]; 4],                                  // GL_ONE_MINUS_DST_ALPHA
        0x0306 => d,                                                // GL_DST_COLOR
        0x0307 => [1.0 - d[0], 1.0 - d[1], 1.0 - d[2], 1.0 - d[3]], // GL_ONE_MINUS_DST_COLOR
        _ => [1.0; 4],
    }
}

pub struct Gles64 {
    next_object: u32,
    framebuffers: HashSet<u32>,
    renderbuffers: HashSet<u32>,
    textures: HashSet<u32>,
    texture_data: HashMap<u32, Texture64>,
    bound_texture: u32,
    texture_2d_enabled: bool,
    blend_enabled: bool,
    blend_src: u32,
    blend_dst: u32,
    tex_env_mode: u32,
    vertex_pointer: Option<Pointer64>,
    texcoord_pointer: Option<Pointer64>,
    color_pointer: Option<Pointer64>,
    color_array_enabled: bool,
    current_color: [f32; 4],
    clear_color: [f32; 4],
    matrix_mode: u32,
    modelview: [f32; 16],
    projection: [f32; 16],
    modelview_stack: Vec<[f32; 16]>,
    projection_stack: Vec<[f32; 16]>,
    framebuffer: Vec<u8>,
    framebuffer_size: (usize, usize),
    bound_framebuffer: u32,
    bound_renderbuffer: u32,
    viewport: (i32, i32, i32, i32),
    renderbuffer_size: (i32, i32),
    string_next: u64,
    /// First `glDrawArrays`/`glDrawElements` seen, for the session report.
    pub first_draw: Option<String>,
    pub calls: usize,
    /// Unimplemented `gl*` entry points, deduplicated.
    pub unknown: Vec<String>,
    trace_textures: bool,
    trace_draws: bool,
    draw_trace_count: usize,
    /// Draw calls per bound texture, for narrowing down missing HUD/map
    /// rendering without enabling the full (very noisy) draw trace.
    draw_counts: HashMap<u32, u64>,
    /// Screen bounds and peak alpha of each texture's draws. Useful for
    /// distinguishing a world-map draw from HUD decorations without dumping
    /// every vertex.
    draw_bounds: HashMap<u32, (u64, f32, f32, f32, f32, f32)>,
    fbo_draws: HashMap<u32, u64>,
    /// Most recent draws, kept only for the experimental window's diagnostics.
    recent_draws: Vec<String>,
    force_texture: bool,
    trace_texture: Option<u32>,
    force_opaque: bool,
}

impl Gles64 {
    /// Match the drawable to the app's declared interface size. The guest's
    /// projection is built for this logical size; keeping a portrait 320x480
    /// buffer made landscape apps render a narrow centre strip.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport = (0, 0, width as i32, height as i32);
        self.framebuffer_size = (width as usize, height as usize);
        self.framebuffer = vec![0; width as usize * height as usize * 4];
    }

    pub fn new(mem: &mut Mem64) -> Result<Self, String> {
        mem.map_zeroed_range(STRING_ARENA_BASE, STRING_ARENA_SIZE)
            .map_err(|e| format!("Could not map GLES string arena: {e}"))?;
        Ok(Self {
            next_object: 1,
            framebuffers: HashSet::new(),
            renderbuffers: HashSet::new(),
            textures: HashSet::new(),
            texture_data: HashMap::new(),
            bound_texture: 0,
            texture_2d_enabled: false,
            blend_enabled: false,
            blend_src: 0x0302, // GL_SRC_ALPHA
            blend_dst: 0x0303, // GL_ONE_MINUS_SRC_ALPHA
            tex_env_mode: GL_MODULATE,
            vertex_pointer: None,
            texcoord_pointer: None,
            color_pointer: None,
            color_array_enabled: false,
            current_color: [1.0, 1.0, 1.0, 1.0],
            clear_color: [0.0, 0.0, 0.0, 1.0],
            matrix_mode: GL_MODELVIEW,
            modelview: identity(),
            projection: identity(),
            modelview_stack: Vec::new(),
            projection_stack: Vec::new(),
            framebuffer: vec![0; 320 * 480 * 4],
            framebuffer_size: (320, 480),
            bound_framebuffer: 0,
            bound_renderbuffer: 0,
            viewport: (0, 0, 320, 480),
            renderbuffer_size: (320, 480),
            string_next: STRING_ARENA_BASE,
            first_draw: None,
            calls: 0,
            unknown: Vec::new(),
            trace_textures: std::env::var("POMEHLE_ARM64_GLES_TRACE").as_deref() == Ok("1"),
            trace_draws: std::env::var("POMEHLE_ARM64_GLES_DRAWS").as_deref() == Ok("1"),
            draw_trace_count: 0,
            draw_counts: HashMap::new(),
            draw_bounds: HashMap::new(),
            fbo_draws: HashMap::new(),
            recent_draws: Vec::new(),
            force_texture: std::env::var("POMEHLE_ARM64_GLES_FORCE_TEXTURE").as_deref() == Ok("1"),
            trace_texture: std::env::var("POMEHLE_ARM64_GLES_TRACE_TEXTURE")
                .ok()
                .and_then(|value| value.parse().ok()),
            force_opaque: std::env::var("POMEHLE_ARM64_GLES_FORCE_OPAQUE").as_deref() == Ok("1"),
        })
    }

    fn alloc_string(&mut self, mem: &mut Mem64, value: &str) -> Result<u64, String> {
        let bytes = value.as_bytes();
        let size = (bytes.len() + 1) as u64;
        let start = self.string_next;
        if start + size > STRING_ARENA_BASE + STRING_ARENA_SIZE {
            return Err("GLES string arena exhausted".into());
        }
        mem.write_bytes(start, bytes)
            .ok_or("Could not write GLES string")?;
        mem.write_bytes(start + bytes.len() as u64, &[0])
            .ok_or("Could not terminate GLES string")?;
        self.string_next = start + size;
        Ok(start)
    }

    fn allocate(&mut self) -> u32 {
        let name = self.next_object;
        self.next_object += 1;
        name
    }

    /// Dispatch one `gl*` call. `args` are x0..x7.
    pub fn handle(
        &mut self,
        name: &str,
        args: &[u64],
        floats: &[f32; 8],
        stack_args: &[u64],
        mem: &mut Mem64,
    ) -> Result<u64, String> {
        self.calls += 1;
        let a = |index: usize| args.get(index).copied().unwrap_or(0);
        let u32_at = |index: usize| a(index) as u32;
        match name {
            "glGetError" => Ok(0),
            "glGetString" => {
                let value = match u32_at(0) {
                    0x1f00 => "PomeHLE ARM64 prototype",
                    0x1f01 => "PomeHLE recording GLES",
                    0x1f02 => "OpenGL ES-CM 1.1 PomeHLE",
                    0x1f03 => {
                        "GL_OES_framebuffer_object GL_OES_depth24 GL_OES_rgb8_rgba8 \
                         GL_OES_texture_compression_pvrtc GL_EXT_texture_format_BGRA8888 \
                         GL_OES_blend_subtract GL_OES_blend_func_separate"
                    }
                    _ => "",
                };
                Ok(self.alloc_string(mem, value)?)
            }
            "glGenFramebuffersOES" | "glGenFramebuffers" => {
                let count = u32_at(0);
                let ptr = a(1);
                for index in 0..count {
                    let name = self.allocate();
                    self.framebuffers.insert(name);
                    mem.write_bytes(ptr + index as u64 * 4, &name.to_le_bytes())
                        .ok_or("glGenFramebuffersOES: bad output pointer")?;
                }
                Ok(0)
            }
            "glGenRenderbuffersOES" | "glGenRenderbuffers" => {
                let count = u32_at(0);
                let ptr = a(1);
                for index in 0..count {
                    let name = self.allocate();
                    self.renderbuffers.insert(name);
                    mem.write_bytes(ptr + index as u64 * 4, &name.to_le_bytes())
                        .ok_or("glGenRenderbuffersOES: bad output pointer")?;
                }
                Ok(0)
            }
            "glGenTextures" => {
                let count = u32_at(0);
                let ptr = a(1);
                for index in 0..count {
                    let name = self.allocate();
                    self.textures.insert(name);
                    mem.write_bytes(ptr + index as u64 * 4, &name.to_le_bytes())
                        .ok_or("glGenTextures: bad output pointer")?;
                }
                Ok(0)
            }
            "glBindTexture" => {
                self.bound_texture = u32_at(1);
                Ok(0)
            }
            "glTexImage2D" => {
                let width = u32_at(3) as usize;
                let height = u32_at(4) as usize;
                let format = u32_at(6);
                let kind = u32_at(7);
                let pointer = stack_args.first().copied().unwrap_or(0);
                if width == 0 || height == 0 || width > 8192 || height > 8192 {
                    return Ok(0);
                }
                let channels = format_channels(format);
                let mut pixels = vec![0u8; width * height * 4];
                if format == GL_ALPHA || format == GL_LUMINANCE {
                    // A texture created for a glyph atlas starts transparent
                    // (or black for luminance) and is filled by
                    // glTexSubImage2D.
                    for pixel in pixels.as_chunks_mut::<4>().0 {
                        pixel[3] = 0;
                        if format == GL_LUMINANCE {
                            pixel[0..3].fill(0);
                        } else {
                            pixel[0..3].fill(255);
                        }
                    }
                }
                if pointer != 0 {
                    if let Some(bytes) = mem.read_bytes(pointer, width * height * channels) {
                        for index in 0..width * height {
                            let source = index * channels;
                            let dest = index * 4;
                            if kind == GL_UNSIGNED_BYTE {
                                pixels[dest..dest + 4]
                                    .copy_from_slice(&decode_pixel(&bytes, source, format));
                            } else {
                                pixels[dest..dest + 4].copy_from_slice(&[255, 0, 255, 255]);
                            }
                        }
                    }
                }
                if self.trace_textures {
                    let nonzero = pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0 || p[3] != 0)
                        .count();
                    let colors: HashSet<[u8; 4]> =
                        pixels.as_chunks::<4>().0.iter().copied().collect();
                    eprintln!(
                        "[gles-tex] id={} {}x{} format={:#x} type={:#x} ptr={:#x} nonzero={} colors={}",
                        self.bound_texture,
                        width,
                        height,
                        format,
                        kind,
                        pointer,
                        nonzero,
                        colors.len()
                    );
                }
                self.texture_data.insert(
                    self.bound_texture,
                    Texture64 {
                        width,
                        height,
                        pixels,
                    },
                );
                Ok(0)
            }
            "glTexSubImage2D" => {
                let x_offset = u32_at(2) as usize;
                let y_offset = u32_at(3) as usize;
                let width = u32_at(4) as usize;
                let height = u32_at(5) as usize;
                let format = u32_at(6);
                let kind = u32_at(7);
                let pointer = stack_args.first().copied().unwrap_or(0);
                if self.trace_textures {
                    eprintln!(
                        "[gles-subtex] id={} {}x{} at ({},{}) format={:#x} type={:#x} ptr={:#x}",
                        self.bound_texture,
                        width,
                        height,
                        x_offset,
                        y_offset,
                        format,
                        kind,
                        pointer
                    );
                }
                let Some(texture) = self.texture_data.get_mut(&self.bound_texture) else {
                    return Ok(0);
                };
                let channels = format_channels(format);
                if pointer == 0 || width == 0 || height == 0 || kind != GL_UNSIGNED_BYTE {
                    return Ok(0);
                }
                let Some(bytes) = mem.read_bytes(pointer, width * height * channels) else {
                    return Ok(0);
                };
                for row in 0..height {
                    let y = y_offset + row;
                    if y >= texture.height {
                        break;
                    }
                    for column in 0..width {
                        let x = x_offset + column;
                        if x >= texture.width {
                            break;
                        }
                        let source = (row * width + column) * channels;
                        let dest = (y * texture.width + x) * 4;
                        texture.pixels[dest..dest + 4]
                            .copy_from_slice(&decode_pixel(&bytes, source, format));
                    }
                }
                Ok(0)
            }
            "glTexParameteri" | "glTexParameterf" => Ok(0),
            "glTexEnvi" | "glTexEnvf" => {
                if u32_at(0) == GL_TEXTURE_ENV && u32_at(1) == GL_TEXTURE_ENV_MODE {
                    self.tex_env_mode = u32_at(2);
                    if std::env::var("POMEHLE_ARM64_GLES_ENABLE_TRACE").as_deref() == Ok("1") {
                        eprintln!("[gles-env] tex_env_mode={:#x}", self.tex_env_mode);
                    }
                }
                Ok(0)
            }
            "glEnable" | "glDisable" => {
                let enabled = name == "glEnable";
                if u32_at(0) == GL_TEXTURE_2D {
                    if enabled != self.texture_2d_enabled {
                        if std::env::var("POMEHLE_ARM64_GLES_ENABLE_TRACE").as_deref() == Ok("1") {
                            eprintln!("[gles-enable] {name} GL_TEXTURE_2D -> {enabled}");
                        }
                        self.texture_2d_enabled = enabled;
                    }
                } else if u32_at(0) == 0x0be2 {
                    self.blend_enabled = enabled;
                    if std::env::var("POMEHLE_ARM64_GLES_ENABLE_TRACE").as_deref() == Ok("1") {
                        eprintln!("[gles-enable] {name} GL_BLEND -> {enabled}");
                    }
                }
                Ok(0)
            }
            "glBlendFunc" => {
                self.blend_src = u32_at(0);
                self.blend_dst = u32_at(1);
                Ok(0)
            }
            "glEnableClientState" | "glDisableClientState" => {
                let enabled = name == "glEnableClientState";
                if u32_at(0) == GL_COLOR_ARRAY {
                    self.color_array_enabled = enabled;
                }
                if std::env::var("POMEHLE_ARM64_GLES_ENABLE_TRACE").as_deref() == Ok("1") {
                    eprintln!(
                        "[gles-client] {name} cap={:#x} color_array={}",
                        a(0),
                        self.color_array_enabled
                    );
                }
                Ok(0)
            }
            "glVertexPointer" => {
                self.vertex_pointer = Some(Pointer64 {
                    pointer: a(3),
                    size: u32_at(0).max(2) as usize,
                    stride: u32_at(2) as usize,
                    kind: u32_at(1),
                });
                Ok(0)
            }
            "glTexCoordPointer" => {
                self.texcoord_pointer = Some(Pointer64 {
                    pointer: a(3),
                    size: u32_at(0).max(2) as usize,
                    stride: u32_at(2) as usize,
                    kind: u32_at(1),
                });
                Ok(0)
            }
            "glColorPointer" => {
                self.color_pointer = Some(Pointer64 {
                    pointer: a(3),
                    size: u32_at(0).max(3) as usize,
                    stride: u32_at(2) as usize,
                    kind: u32_at(1),
                });
                Ok(0)
            }
            "glColor4f" => {
                self.current_color = [floats[0], floats[1], floats[2], floats[3]];
                Ok(0)
            }
            "glColor4ub" | "glColor4x" => {
                self.current_color = [
                    (a(0) & 0xff) as f32 / 255.0,
                    (a(1) & 0xff) as f32 / 255.0,
                    (a(2) & 0xff) as f32 / 255.0,
                    (a(3) & 0xff) as f32 / 255.0,
                ];
                Ok(0)
            }
            "glMatrixMode" => {
                self.matrix_mode = u32_at(0);
                Ok(0)
            }
            "glLoadIdentity" => {
                if self.matrix_mode == GL_PROJECTION {
                    self.projection = identity();
                } else {
                    self.modelview = identity();
                }
                Ok(0)
            }
            "glPushMatrix" => {
                let matrix = if self.matrix_mode == GL_PROJECTION {
                    self.projection
                } else {
                    self.modelview
                };
                if self.matrix_mode == GL_PROJECTION {
                    self.projection_stack.push(matrix);
                } else {
                    self.modelview_stack.push(matrix);
                }
                Ok(0)
            }
            "glPopMatrix" => {
                let matrix = if self.matrix_mode == GL_PROJECTION {
                    self.projection_stack.pop()
                } else {
                    self.modelview_stack.pop()
                };
                if let Some(matrix) = matrix {
                    if self.matrix_mode == GL_PROJECTION {
                        self.projection = matrix;
                    } else {
                        self.modelview = matrix;
                    }
                }
                Ok(0)
            }
            "glFrustumf" => {
                let (left, right, bottom, top, near, far) = (
                    floats[0], floats[1], floats[2], floats[3], floats[4], floats[5],
                );
                let mut matrix = [0.0f32; 16];
                matrix[0] = (2.0 * near) / (right - left);
                matrix[5] = (2.0 * near) / (top - bottom);
                matrix[8] = (right + left) / (right - left);
                matrix[9] = (top + bottom) / (top - bottom);
                matrix[10] = -(far + near) / (far - near);
                matrix[11] = -1.0;
                matrix[14] = -(2.0 * far * near) / (far - near);
                if self.matrix_mode == GL_PROJECTION {
                    self.projection = multiply(&matrix, &self.projection);
                } else {
                    self.modelview = multiply(&matrix, &self.modelview);
                }
                Ok(0)
            }
            "glOrthof" => {
                let (left, right, bottom, top, near, far) = (
                    floats[0], floats[1], floats[2], floats[3], floats[4], floats[5],
                );
                let mut matrix = identity();
                matrix[0] = 2.0 / (right - left);
                matrix[5] = 2.0 / (top - bottom);
                matrix[10] = -2.0 / (far - near);
                matrix[12] = -(right + left) / (right - left);
                matrix[13] = -(top + bottom) / (top - bottom);
                matrix[14] = -(far + near) / (far - near);
                if self.matrix_mode == GL_PROJECTION {
                    self.projection = multiply(&matrix, &self.projection);
                } else {
                    self.modelview = multiply(&matrix, &self.modelview);
                }
                Ok(0)
            }
            "glTranslatef" => {
                let mut matrix = identity();
                matrix[12] = floats[0];
                matrix[13] = floats[1];
                matrix[14] = floats[2];
                self.modelview = multiply(&self.modelview, &matrix);
                Ok(0)
            }
            "glScalef" => {
                let mut matrix = identity();
                matrix[0] = floats[0];
                matrix[5] = floats[1];
                matrix[10] = floats[2];
                self.modelview = multiply(&self.modelview, &matrix);
                Ok(0)
            }
            "glRotatef" => {
                let angle = floats[0].to_radians();
                let (s, c) = angle.sin_cos();
                let (x, y, z) = (floats[1], floats[2], floats[3]);
                let length = (x * x + y * y + z * z).sqrt();
                if length > 0.0 {
                    let (x, y, z) = (x / length, y / length, z / length);
                    let mut matrix = identity();
                    matrix[0] = c + x * x * (1.0 - c);
                    matrix[1] = x * y * (1.0 - c) - z * s;
                    matrix[2] = x * z * (1.0 - c) + y * s;
                    matrix[4] = y * x * (1.0 - c) + z * s;
                    matrix[5] = c + y * y * (1.0 - c);
                    matrix[6] = y * z * (1.0 - c) - x * s;
                    matrix[8] = z * x * (1.0 - c) - y * s;
                    matrix[9] = z * y * (1.0 - c) + x * s;
                    matrix[10] = c + z * z * (1.0 - c);
                    self.modelview = multiply(&self.modelview, &matrix);
                }
                Ok(0)
            }
            "glClearColor" => {
                self.clear_color = [floats[0], floats[1], floats[2], floats[3]];
                Ok(0)
            }
            "glClear" => {
                if std::env::var("POMEHLE_ARM64_GLES_FBO_TRACE").as_deref() == Ok("1") {
                    eprintln!(
                        "[gles-fbo] clear mask={:#x} framebuffer={}",
                        a(0),
                        self.bound_framebuffer
                    );
                }
                if a(0) & 0x4000 != 0 {
                    // Diagnostics describe the frame after its last colour
                    // clear; cumulative counters mix title/menu/HUD frames.
                    self.draw_counts.clear();
                    self.draw_bounds.clear();
                    self.recent_draws.clear();
                    let color = [
                        (self.clear_color[0].clamp(0.0, 1.0) * 255.0) as u8,
                        (self.clear_color[1].clamp(0.0, 1.0) * 255.0) as u8,
                        (self.clear_color[2].clamp(0.0, 1.0) * 255.0) as u8,
                        (self.clear_color[3].clamp(0.0, 1.0) * 255.0) as u8,
                    ];
                    for pixel in self.framebuffer.as_chunks_mut::<4>().0 {
                        *pixel = color;
                    }
                }
                Ok(0)
            }
            "glBindFramebufferOES" | "glBindFramebuffer" => {
                self.bound_framebuffer = u32_at(1);
                if std::env::var("POMEHLE_ARM64_GLES_FBO_TRACE").as_deref() == Ok("1") {
                    eprintln!("[gles-fbo] bind framebuffer={}", self.bound_framebuffer);
                }
                Ok(0)
            }
            "glBindRenderbufferOES" | "glBindRenderbuffer" => {
                self.bound_renderbuffer = u32_at(1);
                Ok(0)
            }
            "glFramebufferRenderbufferOES" | "glFramebufferRenderbuffer" => Ok(0),
            "glRenderbufferStorageOES" | "glRenderbufferStorage" => {
                self.renderbuffer_size = (a(2) as i32, a(3) as i32);
                let width = a(2).max(1) as usize;
                let height = a(3).max(1) as usize;
                if self.framebuffer_size != (width, height) {
                    self.framebuffer_size = (width, height);
                    self.framebuffer = vec![0; width * height * 4];
                }
                Ok(0)
            }
            "glCheckFramebufferStatusOES" | "glCheckFramebufferStatus" => {
                Ok(GL_FRAMEBUFFER_COMPLETE_OES as u64)
            }
            "glIsFramebufferOES" | "glIsFramebuffer" => {
                Ok(self.framebuffers.contains(&u32_at(0)) as u64)
            }
            "glIsRenderbufferOES" | "glIsRenderbuffer" => {
                Ok(self.renderbuffers.contains(&u32_at(0)) as u64)
            }
            "glIsTexture" => Ok(self.textures.contains(&u32_at(0)) as u64),
            "glGetIntegerv" => {
                let pname = u32_at(0);
                let ptr = a(1);
                let values: Vec<i32> = match pname {
                    GL_FRAMEBUFFER_BINDING_OES => vec![self.bound_framebuffer as i32],
                    GL_RENDERBUFFER_BINDING_OES => vec![self.bound_renderbuffer as i32],
                    GL_VIEWPORT => {
                        let (x, y, width, height) = self.viewport;
                        vec![x, y, width, height]
                    }
                    GL_MAX_TEXTURE_SIZE => vec![4096],
                    GL_MAX_TEXTURE_UNITS => vec![4],
                    _ => vec![0],
                };
                for (index, value) in values.iter().enumerate() {
                    mem.write_bytes(ptr + index as u64 * 4, &value.to_le_bytes())
                        .ok_or("glGetIntegerv: bad output pointer")?;
                }
                Ok(0)
            }
            "glGetFloatv" | "glGetFixedv" => {
                let pname = u32_at(0);
                let ptr = a(1);
                let values: Vec<i32> = match pname {
                    GL_MAX_TEXTURE_SIZE => vec![4096],
                    _ => vec![0, 0, 0, 0],
                };
                for (index, value) in values.iter().enumerate() {
                    mem.write_bytes(ptr + index as u64 * 4, &value.to_le_bytes())
                        .ok_or("glGet*v: bad output pointer")?;
                }
                Ok(0)
            }
            "glViewport" => {
                self.viewport = (a(0) as i32, a(1) as i32, a(2) as i32, a(3) as i32);
                if std::env::var("POMEHLE_ARM64_GLES_TRACE").as_deref() == Ok("1") {
                    eprintln!("[gles-viewport] {}x{} at {},{}", a(2), a(3), a(0), a(1));
                }
                let width = self.viewport.2.max(1) as usize;
                let height = self.viewport.3.max(1) as usize;
                if self.framebuffer_size != (width, height) {
                    self.framebuffer_size = (width, height);
                    self.framebuffer = vec![0; width * height * 4];
                }
                Ok(0)
            }
            "glDrawArrays" => {
                if self.first_draw.is_none() {
                    self.first_draw = Some(format!(
                        "glDrawArrays(mode={:#x}, first={}, count={})",
                        u32_at(0),
                        u32_at(1),
                        u32_at(2)
                    ));
                }
                self.draw_arrays(u32_at(0), a(1) as usize, a(2) as usize, mem)?;
                Ok(0)
            }
            "glDrawElements" => {
                if self.first_draw.is_none() {
                    self.first_draw = Some(format!(
                        "glDrawElements(mode={:#x}, count={}, type={:#x})",
                        u32_at(0),
                        u32_at(1),
                        u32_at(2)
                    ));
                }
                self.draw_elements(u32_at(0), a(1) as usize, u32_at(2), a(3), mem)?;
                Ok(0)
            }
            "glGetRenderbufferParameterivOES" | "glGetRenderbufferParameteriv" => {
                let pname = u32_at(1);
                let ptr = a(2);
                let value = match pname {
                    0x8d42 => self.renderbuffer_size.0 as u32,
                    0x8d43 => self.renderbuffer_size.1 as u32,
                    _ => 0,
                };
                mem.write_bytes(ptr, &value.to_le_bytes())
                    .ok_or("glGetRenderbufferParameterivOES: bad pointer")?;
                Ok(0)
            }
            // Pure state entry points: accept and ignore. The recorder is not
            // a rasteriser, but the guest must be able to complete setup.
            _ if name.starts_with("gl") => {
                if !self.unknown.iter().any(|known| known == name) {
                    self.unknown.push(name.to_string());
                }
                Ok(0)
            }
            _ => {
                if self.trace_textures {
                    eprintln!("[gles-unknown] {name}");
                }
                Ok(0)
            }
        }
    }

    fn component_size(kind: u32) -> usize {
        match kind {
            GL_UNSIGNED_BYTE => 1,
            GL_UNSIGNED_SHORT => 2,
            _ => 4,
        }
    }

    fn read_components(
        &self,
        mem: &Mem64,
        pointer: Pointer64,
        index: usize,
        count: usize,
    ) -> Option<Vec<f32>> {
        let bytes_per_component = Self::component_size(pointer.kind);
        let default_stride = pointer.size * bytes_per_component;
        let stride = if pointer.stride == 0 {
            default_stride
        } else {
            pointer.stride
        };
        let address = pointer
            .pointer
            .wrapping_add((index.saturating_mul(stride)) as u64);
        let bytes = mem.read_bytes(address, count * bytes_per_component)?;
        let mut values = Vec::with_capacity(count);
        for component in 0..count {
            let offset = component * bytes_per_component;
            match pointer.kind {
                GL_UNSIGNED_BYTE => values.push(bytes[offset] as f32 / 255.0),
                GL_UNSIGNED_SHORT => {
                    let value = u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
                    values.push(value as f32 / 65535.0);
                }
                _ => {
                    let value = f32::from_le_bytes(bytes[offset..offset + 4].try_into().ok()?);
                    values.push(value);
                }
            }
        }
        Some(values)
    }

    fn vertex_at(&self, mem: &Mem64, index: usize) -> Option<[f32; 3]> {
        let pointer = self.vertex_pointer?;
        let values = self.read_components(mem, pointer, index, pointer.size.min(3))?;
        Some([
            values.first().copied().unwrap_or(0.0),
            values.get(1).copied().unwrap_or(0.0),
            values.get(2).copied().unwrap_or(0.0),
        ])
    }

    fn texcoord_at(&self, mem: &Mem64, index: usize) -> Option<[f32; 2]> {
        let pointer = self.texcoord_pointer?;
        let values = self.read_components(mem, pointer, index, pointer.size.min(2))?;
        Some([
            values.first().copied().unwrap_or(0.0),
            values.get(1).copied().unwrap_or(0.0),
        ])
    }

    fn color_at(&self, mem: &Mem64, index: usize) -> [f32; 4] {
        if !self.color_array_enabled {
            return self.current_color;
        }
        let Some(pointer) = self.color_pointer else {
            return self.current_color;
        };
        let Some(values) = self.read_components(mem, pointer, index, pointer.size.min(4)) else {
            return self.current_color;
        };
        [
            values.first().copied().unwrap_or(1.0),
            values.get(1).copied().unwrap_or(1.0),
            values.get(2).copied().unwrap_or(1.0),
            values.get(3).copied().unwrap_or(1.0),
        ]
    }

    fn transform(&self, point: [f32; 3]) -> [f32; 4] {
        let mut value = [point[0], point[1], point[2], 1.0];
        for matrix in [&self.modelview, &self.projection] {
            let mut output = [0.0f32; 4];
            for row in 0..4 {
                output[row] = (0..4)
                    .map(|column| matrix[column * 4 + row] * value[column])
                    .sum();
            }
            value = output;
        }
        value
    }

    fn screen_position(&self, point: [f32; 3]) -> ([f32; 2], [f32; 2]) {
        let clip = self.transform(point);
        let w = if clip[3].abs() > f32::EPSILON {
            clip[3]
        } else {
            1.0
        };
        let ndc = [clip[0] / w, clip[1] / w];
        let (width, height) = self.framebuffer_size;
        let (viewport_x, viewport_y, viewport_width, viewport_height) = self.viewport;
        let viewport_width = if viewport_width > 0 {
            viewport_width as f32
        } else {
            width as f32
        };
        let viewport_height = if viewport_height > 0 {
            viewport_height as f32
        } else {
            height as f32
        };
        let x = viewport_x as f32 + (ndc[0] + 1.0) * 0.5 * viewport_width;
        // GL's framebuffer origin is bottom-left; PNG rows are top-down.
        let y = viewport_y as f32 + (1.0 - ndc[1]) * 0.5 * viewport_height;
        ([x, y], ndc)
    }

    fn sample_texture(&self, texture: &Texture64, u: f32, v: f32) -> [f32; 4] {
        if texture.width == 0 || texture.height == 0 {
            return [1.0, 1.0, 1.0, 1.0];
        }
        let u = u.rem_euclid(1.0);
        let v = v.rem_euclid(1.0);
        let x = (u * texture.width as f32).floor() as usize;
        let y = (v * texture.height as f32).floor() as usize;
        let x = x.min(texture.width - 1);
        let y = y.min(texture.height - 1);
        let index = (y * texture.width + x) * 4;
        if index + 4 > texture.pixels.len() {
            return [1.0, 1.0, 1.0, 1.0];
        }
        [
            texture.pixels[index] as f32 / 255.0,
            texture.pixels[index + 1] as f32 / 255.0,
            texture.pixels[index + 2] as f32 / 255.0,
            texture.pixels[index + 3] as f32 / 255.0,
        ]
    }

    fn draw_triangle(
        &mut self,
        points: [([f32; 2], [f32; 2]); 3],
        colors: [[f32; 4]; 3],
        mem: &Mem64,
    ) {
        let [(p0, t0), (p1, t1), (p2, t2)] = points;
        let min_x = p0[0].min(p1[0]).min(p2[0]).floor().max(0.0) as i32;
        let max_x = p0[0]
            .max(p1[0])
            .max(p2[0])
            .ceil()
            .min(self.framebuffer_size.0 as f32) as i32;
        let min_y = p0[1].min(p1[1]).min(p2[1]).floor().max(0.0) as i32;
        let max_y = p0[1]
            .max(p1[1])
            .max(p2[1])
            .ceil()
            .min(self.framebuffer_size.1 as f32) as i32;
        let area = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p2[0] - p0[0]) * (p1[1] - p0[1]);
        if area.abs() < 1e-6 {
            return;
        }
        // The game enables GL_TEXTURE_2D while building its texture cache and
        // later submits batched sprites with texture coordinates without
        // re-enabling it (the state is per EAGL context on device). Until this
        // prototype tracks per-context GL state, honour an explicit texture
        // coordinate array as evidence that the draw is textured.
        let has_texcoords = self.texcoord_pointer.is_some() && self.bound_texture != 0;
        let texture = if self.texture_2d_enabled || self.force_texture || has_texcoords {
            self.texture_data.get(&self.bound_texture).cloned()
        } else {
            None
        };
        for y in min_y..max_y {
            for x in min_x..max_x {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let w0 = ((p1[0] - px) * (p2[1] - py) - (p2[0] - px) * (p1[1] - py)) / area;
                let w1 = ((p2[0] - px) * (p0[1] - py) - (p0[0] - px) * (p2[1] - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -0.0001 || w1 < -0.0001 || w2 < -0.0001 {
                    continue;
                }
                let mut color = [
                    w0 * colors[0][0] + w1 * colors[1][0] + w2 * colors[2][0],
                    w0 * colors[0][1] + w1 * colors[1][1] + w2 * colors[2][1],
                    w0 * colors[0][2] + w1 * colors[1][2] + w2 * colors[2][2],
                    w0 * colors[0][3] + w1 * colors[1][3] + w2 * colors[2][3],
                ];
                if let Some(texture) = &texture {
                    let u = w0 * t0[0] + w1 * t1[0] + w2 * t2[0];
                    let v = w0 * t0[1] + w1 * t1[1] + w2 * t2[1];
                    let sample = self.sample_texture(texture, u, v);
                    color = match self.tex_env_mode {
                        GL_REPLACE => sample,
                        GL_DECAL => [sample[0], sample[1], sample[2], color[3] * sample[3]],
                        GL_ADD => [
                            (color[0] + sample[0]).min(1.0),
                            (color[1] + sample[1]).min(1.0),
                            (color[2] + sample[2]).min(1.0),
                            color[3] * sample[3],
                        ],
                        GL_BLEND => [
                            color[0] * (1.0 - sample[0]) + sample[0],
                            color[1] * (1.0 - sample[1]) + sample[1],
                            color[2] * (1.0 - sample[2]) + sample[2],
                            color[3] * sample[3],
                        ],
                        _ => [
                            color[0] * sample[0],
                            color[1] * sample[1],
                            color[2] * sample[2],
                            color[3] * sample[3],
                        ],
                    };
                    if self.force_opaque {
                        color[3] = 1.0;
                    }
                }
                let index = ((y as usize) * self.framebuffer_size.0 + x as usize) * 4;
                if index + 4 > self.framebuffer.len() {
                    continue;
                }
                let sr = color[0].clamp(0.0, 1.0);
                let sg = color[1].clamp(0.0, 1.0);
                let sb = color[2].clamp(0.0, 1.0);
                let sa = color[3].clamp(0.0, 1.0);
                if !self.blend_enabled {
                    self.framebuffer[index] = (sr * 255.0 + 0.5) as u8;
                    self.framebuffer[index + 1] = (sg * 255.0 + 0.5) as u8;
                    self.framebuffer[index + 2] = (sb * 255.0 + 0.5) as u8;
                    self.framebuffer[index + 3] = 255;
                    continue;
                }
                if self.blend_src == 0x0302 && self.blend_dst == 0x0303 {
                    // Fast path: standard GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA.
                    if sa <= 0.0 {
                        continue;
                    }
                    let inv = 1.0 - sa;
                    let dr = self.framebuffer[index] as f32;
                    let dg = self.framebuffer[index + 1] as f32;
                    let db = self.framebuffer[index + 2] as f32;
                    let da = self.framebuffer[index + 3] as f32 * (1.0 / 255.0);
                    self.framebuffer[index] = (sr * 255.0 * sa + dr * inv + 0.5) as u8;
                    self.framebuffer[index + 1] = (sg * 255.0 * sa + dg * inv + 0.5) as u8;
                    self.framebuffer[index + 2] = (sb * 255.0 * sa + db * inv + 0.5) as u8;
                    self.framebuffer[index + 3] = ((sa + da * inv) * 255.0).clamp(0.0, 255.0) as u8;
                } else {
                    let dr = self.framebuffer[index] as f32 * (1.0 / 255.0);
                    let dg = self.framebuffer[index + 1] as f32 * (1.0 / 255.0);
                    let db = self.framebuffer[index + 2] as f32 * (1.0 / 255.0);
                    let da = self.framebuffer[index + 3] as f32 * (1.0 / 255.0);
                    let s = [sr, sg, sb, sa];
                    let d = [dr, dg, db, da];
                    let sf = blend_factor(self.blend_src, s, d);
                    let df = blend_factor(self.blend_dst, s, d);
                    for c in 0..4 {
                        let out = (s[c] * sf[c] + d[c] * df[c]).clamp(0.0, 1.0);
                        self.framebuffer[index + c] = (out * 255.0 + 0.5) as u8;
                    }
                }
            }
        }
        let _ = mem;
    }

    fn record_draw(&mut self, kind: &str, mode: u32, count: usize) {
        *self.draw_counts.entry(self.bound_texture).or_insert(0) += 1;
        *self.fbo_draws.entry(self.bound_framebuffer).or_insert(0) += 1;
        if std::env::var("POMEHLE_ARM64_GLES_RECENT").as_deref() == Ok("1") {
            let entry = format!(
                "{kind} mode={mode:#x} count={count} tex={} tex2d={} texcoord={} vertex={} color={:?}",
                self.bound_texture,
                self.texture_2d_enabled,
                self.texcoord_pointer.is_some(),
                self.vertex_pointer.is_some(),
                self.current_color
            );
            self.recent_draws.push(entry);
            if self.recent_draws.len() > 80 {
                self.recent_draws.remove(0);
            }
        }
    }

    pub fn begin_frame(&mut self) {
        self.draw_counts.clear();
        self.draw_bounds.clear();
        self.fbo_draws.clear();
        self.recent_draws.clear();
    }

    pub fn draw_diagnostics(&self) -> String {
        let mut counts: Vec<(u32, u64)> = self.draw_counts.iter().map(|(k, v)| (*k, *v)).collect();
        counts.sort_unstable_by_key(|(_, count)| std::cmp::Reverse(*count));
        let summary = counts
            .iter()
            .take(64)
            .map(|(id, count)| {
                let bounds = self
                    .draw_bounds
                    .get(id)
                    .copied()
                    .unwrap_or((0, 0.0, 0.0, 0.0, 0.0, 0.0));
                format!(
                    "{id}:{count}[{:.0},{:.0}-{:.0},{:.0} a{:.2}]",
                    bounds.1, bounds.2, bounds.3, bounds.4, bounds.5
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let fbos = self
            .fbo_draws
            .iter()
            .map(|(id, count)| format!("{id}:{count}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "draws={summary} fbos={fbos} recent=[{}]",
            self.recent_draws.join(" | ")
        )
    }

    fn note_texture_draw(&mut self, vertices: &[([f32; 2], [f32; 2])], colors: &[[f32; 4]]) {
        if vertices.is_empty() || self.bound_texture == 0 {
            return;
        }
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (point, _) in vertices {
            min_x = min_x.min(point[0]);
            min_y = min_y.min(point[1]);
            max_x = max_x.max(point[0]);
            max_y = max_y.max(point[1]);
        }
        let max_alpha = colors.iter().map(|color| color[3]).fold(0.0f32, f32::max);
        let entry = self.draw_bounds.entry(self.bound_texture).or_insert((
            0,
            f32::MAX,
            f32::MAX,
            f32::MIN,
            f32::MIN,
            0.0,
        ));
        entry.0 += 1;
        entry.1 = entry.1.min(min_x);
        entry.2 = entry.2.min(min_y);
        entry.3 = entry.3.max(max_x);
        entry.4 = entry.4.max(max_y);
        entry.5 = entry.5.max(max_alpha);
    }

    fn draw_arrays(
        &mut self,
        mode: u32,
        first: usize,
        count: usize,
        mem: &Mem64,
    ) -> Result<(), String> {
        self.record_draw("arrays", mode, count);
        if self.trace_draws && self.bound_texture != 0 && self.draw_trace_count < 400 {
            self.draw_trace_count += 1;
            let texture = self.texture_data.get(&self.bound_texture);
            eprintln!(
                "[gles-draw] arrays mode={mode:#x} first={first} count={count} tex={} tex_size={:?} color={:?}",
                self.bound_texture,
                texture.map(|t| (t.width, t.height)),
                self.current_color
            );
        }
        if self.vertex_pointer.is_none() || count < 3 {
            return Ok(());
        }
        let mut vertices = Vec::with_capacity(count);
        let mut colors = Vec::with_capacity(count);
        for index in 0..count {
            let Some(vertex) = self.vertex_at(mem, first + index) else {
                return Ok(());
            };
            let (screen, _) = self.screen_position(vertex);
            let texcoord = self.texcoord_at(mem, first + index).unwrap_or([0.0, 0.0]);
            vertices.push((screen, texcoord));
            colors.push(self.color_at(mem, first + index));
        }
        self.note_texture_draw(&vertices, &colors);
        if self.trace_texture == Some(self.bound_texture) {
            eprintln!(
                "[gles-target] tex={} count={count} first_vertices={:?} first_texcoords={:?} first_colors={:?}",
                self.bound_texture,
                vertices.iter().take(4).map(|(p, _)| *p).collect::<Vec<_>>(),
                vertices.iter().take(4).map(|(_, t)| *t).collect::<Vec<_>>(),
                colors.iter().take(4).collect::<Vec<_>>()
            );
        }
        let triangles: Vec<[usize; 3]> = match mode {
            0x0004 => (0..count.saturating_sub(2))
                .step_by(3)
                .map(|index| [index, index + 1, index + 2])
                .collect(),
            0x0005 => (0..count.saturating_sub(2))
                .map(|index| {
                    if index % 2 == 0 {
                        [index, index + 1, index + 2]
                    } else {
                        [index + 1, index, index + 2]
                    }
                })
                .collect(),
            0x0006 => (1..count.saturating_sub(1))
                .map(|index| [0, index, index + 1])
                .collect(),
            _ => Vec::new(),
        };
        for triangle in triangles {
            self.draw_triangle(
                [
                    vertices[triangle[0]],
                    vertices[triangle[1]],
                    vertices[triangle[2]],
                ],
                [
                    colors[triangle[0]],
                    colors[triangle[1]],
                    colors[triangle[2]],
                ],
                mem,
            );
        }
        Ok(())
    }

    fn draw_elements(
        &mut self,
        mode: u32,
        count: usize,
        kind: u32,
        indices_pointer: u64,
        mem: &Mem64,
    ) -> Result<(), String> {
        self.record_draw("elements", mode, count);
        if self.trace_draws && self.bound_texture != 0 && self.draw_trace_count < 400 {
            self.draw_trace_count += 1;
            let texture = self.texture_data.get(&self.bound_texture);
            eprintln!(
                "[gles-draw] elements mode={mode:#x} count={count} kind={kind} tex={} tex_size={:?} color={:?}",
                self.bound_texture,
                texture.map(|t| (t.width, t.height)),
                self.current_color
            );
        }
        let bytes_per_index = if kind == GL_UNSIGNED_SHORT { 2 } else { 1 };
        let bytes = mem
            .read_bytes(indices_pointer, count * bytes_per_index)
            .ok_or("glDrawElements: bad index pointer")?;
        let mut indices = Vec::with_capacity(count);
        for index in 0..count {
            let value = if bytes_per_index == 2 {
                u16::from_le_bytes([bytes[index * 2], bytes[index * 2 + 1]]) as usize
            } else {
                bytes[index] as usize
            };
            indices.push(value);
        }
        // Reuse the array path by uploading a temporary copy of the indexed
        // vertices into the normal draw loop.
        let mut vertices = Vec::with_capacity(count);
        let mut colors = Vec::with_capacity(count);
        for index in &indices {
            let Some(vertex) = self.vertex_at(mem, *index) else {
                return Ok(());
            };
            let (screen, _) = self.screen_position(vertex);
            let texcoord = self.texcoord_at(mem, *index).unwrap_or([0.0, 0.0]);
            vertices.push((screen, texcoord));
            colors.push(self.color_at(mem, *index));
        }
        self.note_texture_draw(&vertices, &colors);
        if self.trace_texture == Some(self.bound_texture) {
            eprintln!(
                "[gles-target] tex={} count={count} first_vertices={:?} first_texcoords={:?} first_colors={:?}",
                self.bound_texture,
                vertices.iter().take(4).map(|(p, _)| *p).collect::<Vec<_>>(),
                vertices.iter().take(4).map(|(_, t)| *t).collect::<Vec<_>>(),
                colors.iter().take(4).collect::<Vec<_>>()
            );
        }
        let triangles: Vec<[usize; 3]> = match mode {
            0x0004 => (0..count.saturating_sub(2))
                .step_by(3)
                .map(|index| [index, index + 1, index + 2])
                .collect(),
            0x0005 => (0..count.saturating_sub(2))
                .map(|index| {
                    if index % 2 == 0 {
                        [index, index + 1, index + 2]
                    } else {
                        [index + 1, index, index + 2]
                    }
                })
                .collect(),
            0x0006 => (1..count.saturating_sub(1))
                .map(|index| [0, index, index + 1])
                .collect(),
            _ => Vec::new(),
        };
        for triangle in triangles {
            self.draw_triangle(
                [
                    vertices[triangle[0]],
                    vertices[triangle[1]],
                    vertices[triangle[2]],
                ],
                [
                    colors[triangle[0]],
                    colors[triangle[1]],
                    colors[triangle[2]],
                ],
                mem,
            );
        }
        Ok(())
    }

    pub fn save_texture_png(&self, name: u32, path: &str) -> Result<(), String> {
        let texture = self
            .texture_data
            .get(&name)
            .ok_or_else(|| format!("texture {name} is not uploaded"))?;
        let image = Image::from_pixels(
            texture.width as u32,
            texture.height as u32,
            texture.pixels.clone(),
        );
        let mut output = Vec::new();
        let result = image.write_png_image(
            &mut output as *mut Vec<u8> as *mut std::ffi::c_void,
            texture.width as i32,
            texture.height as i32,
            &texture.pixels,
            (texture.width * 4) as i32,
        );
        if result == 0 {
            return Err("stb_image_write failed".into());
        }
        std::fs::write(path, output).map_err(|error| error.to_string())
    }

    /// Diagnostic state for the experimental window trace.
    pub fn debug_state(&self) -> ((i32, i32, i32, i32), u32, [f32; 4]) {
        (self.viewport, self.bound_framebuffer, self.clear_color)
    }

    pub fn texture_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.texture_data.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    pub fn framebuffer(&self) -> (u32, u32, &[u8]) {
        (
            self.framebuffer_size.0 as u32,
            self.framebuffer_size.1 as u32,
            &self.framebuffer,
        )
    }

    pub fn save_png(&self, path: &str) -> Result<(), String> {
        let (width, height, pixels) = self.framebuffer();
        let image = Image::from_pixels(width, height, pixels.to_vec());
        let mut output = Vec::new();
        let result = image.write_png_image(
            &mut output as *mut Vec<u8> as *mut std::ffi::c_void,
            width as i32,
            height as i32,
            pixels,
            (width * 4) as i32,
        );
        if result == 0 {
            return Err("stb_image_write failed".into());
        }
        std::fs::write(path, output).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zeros() -> [u64; 8] {
        [0; 8]
    }

    #[test]
    fn resize_switches_drawable_to_landscape() {
        let mut mem = Mem64::new();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.resize(480, 320);
        assert_eq!(gles.debug_state().0, (0, 0, 480, 320));
        let (width, height, _) = gles.framebuffer();
        assert_eq!((width, height), (480, 320));
        gles.resize(320, 480);
        assert_eq!(gles.debug_state().0, (0, 0, 320, 480));
        let (width, height, _) = gles.framebuffer();
        assert_eq!((width, height), (320, 480));
    }

    #[test]
    fn color_array_enable_controls_color_source() {
        let mut mem = Mem64::new();
        let mut gles = Gles64::new(&mut mem).unwrap();
        let address = 0x10000u64;
        let mut bytes = Vec::new();
        for value in [0.25f32, 0.5, 0.75, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        mem.map(address, &bytes).unwrap();
        gles.handle(
            "glColor4f",
            &zeros(),
            &[0.1, 0.2, 0.3, 1.0, 0.0, 0.0, 0.0, 0.0],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        gles.handle(
            "glColorPointer",
            &[4, 0x1406, 0, address, 0, 0, 0, 0],
            &[0.0; 8],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        assert_eq!(gles.color_at(&mem, 0), [0.1, 0.2, 0.3, 1.0]);
        gles.handle(
            "glEnableClientState",
            &[GL_COLOR_ARRAY as u64, 0, 0, 0, 0, 0, 0, 0],
            &[0.0; 8],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        assert_eq!(gles.color_at(&mem, 0), [0.25, 0.5, 0.75, 0.0]);
        gles.handle(
            "glDisableClientState",
            &[GL_COLOR_ARRAY as u64, 0, 0, 0, 0, 0, 0, 0],
            &[0.0; 8],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        assert_eq!(gles.color_at(&mem, 0), [0.1, 0.2, 0.3, 1.0]);
    }

    #[test]
    fn column_major_translation_moves_origin() {
        let mut mem = Mem64::new();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.handle(
            "glTranslatef",
            &zeros(),
            &[10.0, 20.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        assert_eq!(gles.transform([0.0, 0.0, 0.0]), [10.0, 20.0, 0.0, 1.0]);
    }

    #[test]
    fn frustum_projects_unit_quad_into_viewport() {
        let mut mem = Mem64::new();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.handle(
            "glMatrixMode",
            &[GL_PROJECTION as u64, 0, 0, 0, 0, 0, 0, 0],
            &[0.0; 8],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        gles.handle("glLoadIdentity", &zeros(), &[0.0; 8], &[0; 2], &mut mem)
            .unwrap();
        gles.handle(
            "glFrustumf",
            &zeros(),
            &[-0.1, 0.1, 0.15, -0.15, 0.1, 1000.0, 0.0, 0.0],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        gles.handle(
            "glMatrixMode",
            &[GL_MODELVIEW as u64, 0, 0, 0, 0, 0, 0, 0],
            &[0.0; 8],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        gles.handle(
            "glTranslatef",
            &zeros(),
            &[0.0, 0.0, -0.1, 0.0, 0.0, 0.0, 0.0, 0.0],
            &[0; 2],
            &mut mem,
        )
        .unwrap();
        let (_, ndc) = gles.screen_position([-0.1, -0.15, 0.0]);
        assert!((ndc[0] + 1.0).abs() < 1e-4, "ndc={ndc:?}");
        assert!((ndc[1] - 1.0).abs() < 1e-4, "ndc={ndc:?}");
    }
}
