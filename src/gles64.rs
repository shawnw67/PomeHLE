/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Native hardware OpenGL ES pass-through for 64-bit ARM64 guest apps.
//!
//! On Android this dispatches guest `gl*` calls directly to native OpenGL ES
//! 1.1 (`PomeHLE_gl_bindings::gles11`), and on macOS directly to hardware
//! OpenGL 2.1 compatibility profile (`PomeHLE_gl_bindings::gl21compat`).
//! Because 64-bit native execution maps guest memory 1:1 into the host address
//! space, vertex/index/texture pointers pass straight to the GPU driver with
//! zero software rasterization and zero CPU readback.

use crate::mem64::Mem64;
use std::ffi::c_void;

#[cfg(all(not(target_os = "android"), target_os = "macos"))]
use PomeHLE_gl_bindings::gl21compat as gl;
#[cfg(target_os = "android")]
use PomeHLE_gl_bindings::gles11 as gl;

// Native mappings must stay above the 4 GiB Mach-O __PAGEZERO guard.
const STRING_ARENA_BASE: u64 = 0x5_1000_0000;
const STRING_ARENA_SIZE: u64 = 0x1_0000;

const GL_COLOR_ATTACHMENT0_OES: u32 = 0x8ce0;
const GL_FRAMEBUFFER_OES: u32 = 0x8d40;
const GL_RENDERBUFFER_OES: u32 = 0x8d41;
const GL_RENDERBUFFER_WIDTH_OES: u32 = 0x8d42;
const GL_RENDERBUFFER_HEIGHT_OES: u32 = 0x8d43;
const GL_FRAMEBUFFER_COMPLETE_OES: u32 = 0x8cd5;
const GL_BGRA_EXT: u32 = 0x80e1;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_TEXTURE0: u32 = 0x84c0;
const GL_BLEND: u32 = 0x0be2;
const GL_DEPTH_TEST: u32 = 0x0b71;
const GL_SCISSOR_TEST: u32 = 0x0c11;
const GL_CULL_FACE: u32 = 0x0b44;
const GL_ALPHA_TEST: u32 = 0x0bc0;
const GL_MODELVIEW: u32 = 0x1700;
const GL_PROJECTION: u32 = 0x1701;
const GL_VERTEX_ARRAY: u32 = 0x8074;
const GL_NORMAL_ARRAY: u32 = 0x8075;
const GL_COLOR_ARRAY: u32 = 0x8076;
const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const GL_TEXTURE_ENV: u32 = 0x2300;
const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
const GL_MODULATE: u32 = 0x2100;
const GL_REPLACE: u32 = 0x1e01;
const GL_LINEAR: i32 = 0x2601;
const GL_CLAMP_TO_EDGE: i32 = 0x812f;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_TRIANGLE_STRIP: u32 = 0x0005;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_FLOAT: u32 = 0x1406;

const GL_VERTEX_ARRAY_POINTER: u32 = 0x808e;
const GL_NORMAL_ARRAY_POINTER: u32 = 0x808f;
const GL_COLOR_ARRAY_POINTER: u32 = 0x8090;
const GL_TEXTURE_COORD_ARRAY_POINTER: u32 = 0x8092;

#[derive(Clone, Copy)]
struct ClientPtr {
    size: i32,
    kind: u32,
    stride: i32,
    ptr: u64,
    vbo: u32,
}

impl Default for ClientPtr {
    fn default() -> Self {
        Self {
            size: 4,
            kind: GL_FLOAT,
            stride: 0,
            ptr: 0,
            vbo: 0,
        }
    }
}

pub struct Gles64 {
    native_ready: bool,
    bound_framebuffer: u32,
    bound_renderbuffer: u32,
    bound_array_buffer: u32,
    bound_element_buffer: u32,
    bound_texture: [u32; 8],
    active_texture_unit: usize,
    client_active_unit: usize,
    matrix_mode: u32,
    viewport: (i32, i32, i32, i32),
    clear_color: [f32; 4],
    current_color: [f32; 4],
    tex_env_mode: u32,
    texture_2d_enabled: [bool; 8],
    blend_enabled: bool,
    depth_test_enabled: bool,
    scissor_enabled: bool,
    cull_face_enabled: bool,
    alpha_test_enabled: bool,
    vertex_array_enabled: bool,
    texcoord_array_enabled: [bool; 8],
    color_array_enabled: bool,
    normal_array_enabled: bool,
    vertex_ptr: ClientPtr,
    normal_ptr: u64,
    color_ptr: u64,
    texcoord_ptr: [ClientPtr; 8],
    present_fb: u32,
    present_rb: u32,
    present_tex: u32,
    present_size: (u32, u32),
    renderbuffer_size: (i32, i32),
    presented: bool,
    string_next: u64,
    pub first_draw: Option<String>,
    pub calls: usize,
    pub unknown: Vec<String>,
}

impl Gles64 {
    pub fn new(mem: &mut Mem64) -> Result<Self, String> {
        mem.map_zeroed_range(STRING_ARENA_BASE, STRING_ARENA_SIZE)
            .map_err(|e| format!("Could not map GLES string arena: {e}"))?;
        Ok(Self {
            native_ready: false,
            bound_framebuffer: 0,
            bound_renderbuffer: 0,
            bound_array_buffer: 0,
            bound_element_buffer: 0,
            bound_texture: [0; 8],
            active_texture_unit: 0,
            client_active_unit: 0,
            matrix_mode: GL_MODELVIEW,
            viewport: (0, 0, 320, 480),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            current_color: [1.0, 1.0, 1.0, 1.0],
            tex_env_mode: GL_MODULATE,
            texture_2d_enabled: [false; 8],
            blend_enabled: false,
            depth_test_enabled: false,
            scissor_enabled: false,
            cull_face_enabled: false,
            alpha_test_enabled: false,
            vertex_array_enabled: false,
            texcoord_array_enabled: [false; 8],
            color_array_enabled: false,
            normal_array_enabled: false,
            vertex_ptr: ClientPtr::default(),
            normal_ptr: 0,
            color_ptr: 0,
            texcoord_ptr: [ClientPtr::default(); 8],
            present_fb: 0,
            present_rb: 0,
            present_tex: 0,
            present_size: (320, 480),
            renderbuffer_size: (320, 480),
            presented: false,
            string_next: STRING_ARENA_BASE,
            first_draw: None,
            calls: 0,
            unknown: Vec::new(),
        })
    }

    pub fn enable_native_gles(&mut self) {
        self.native_ready = true;
    }

    pub fn is_native_active(&self) -> bool {
        self.native_ready
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport = (0, 0, width as i32, height as i32);
        self.renderbuffer_size = (width as i32, height as i32);
        self.present_size = (width.max(1), height.max(1));
    }

    pub fn begin_frame(&mut self) {}

    pub fn mark_presented(&mut self) {
        self.presented = true;
    }

    pub fn take_presented(&mut self) -> bool {
        std::mem::take(&mut self.presented)
    }

    /// Called by `-[EAGLContext renderbufferStorage:fromDrawable:]` to back the
    /// currently bound renderbuffer with a real GPU color texture.
    pub fn bind_present_renderbuffer(&mut self) {
        self.present_rb = self.bound_renderbuffer;
        let (w, h) = self.present_size;
        self.renderbuffer_size = (w as i32, h as i32);
        if self.native_ready {
            self.ensure_present_texture(w, h);
        }
    }

    fn ensure_present_texture(&mut self, w: u32, h: u32) {
        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            let w = w.max(1);
            let h = h.max(1);
            if self.present_tex == 0 {
                let mut tex = 0u32;
                gl::GenTextures(1, &mut tex);
                self.present_tex = tex;
            }
            let prev = self.bound_texture[self.active_texture_unit];
            gl::BindTexture(GL_TEXTURE_2D, self.present_tex);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            gl::TexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as i32,
                w as i32,
                h as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            gl::BindTexture(GL_TEXTURE_2D, prev);
            self.present_size = (w, h);
        }
    }

    /// Blit the GPU offscreen color texture (`present_tex`) directly onto the
    /// window's default framebuffer 0 without any CPU readback.
    pub fn blit_to_window(&self, drawable: (i32, i32), viewport: (i32, i32, i32, i32)) {
        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            if !self.native_ready || self.present_tex == 0 {
                return;
            }
            Self::bind_fbo_raw(0);
            gl::BindBuffer(GL_ARRAY_BUFFER, 0);
            gl::Disable(GL_BLEND);
            gl::Disable(GL_DEPTH_TEST);
            gl::Disable(GL_SCISSOR_TEST);
            gl::Disable(GL_CULL_FACE);
            gl::Disable(GL_ALPHA_TEST);
            let lighting_was_on = gl::IsEnabled(0x0B50) != 0;
            let fog_was_on = gl::IsEnabled(0x0B60) != 0;
            if lighting_was_on {
                gl::Disable(0x0B50);
            }
            if fog_was_on {
                gl::Disable(0x0B60);
            }
            gl::ColorMask(1, 1, 1, 1);
            gl::Viewport(0, 0, drawable.0, drawable.1);
            gl::ClearColor(0.0, 0.0, 0.0, 1.0);
            gl::Clear(GL_COLOR_BUFFER_BIT);
            gl::Viewport(viewport.0, viewport.1, viewport.2, viewport.3);

            gl::MatrixMode(GL_PROJECTION);
            gl::PushMatrix();
            gl::LoadIdentity();
            gl::MatrixMode(GL_MODELVIEW);
            gl::PushMatrix();
            gl::LoadIdentity();

            gl::ActiveTexture(GL_TEXTURE0);
            gl::ClientActiveTexture(GL_TEXTURE0);
            gl::Enable(GL_TEXTURE_2D);
            gl::BindTexture(GL_TEXTURE_2D, self.present_tex);
            gl::TexEnvi(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_REPLACE as i32);
            gl::Color4f(1.0, 1.0, 1.0, 1.0);

            gl::DisableClientState(GL_COLOR_ARRAY);
            gl::DisableClientState(GL_NORMAL_ARRAY);
            gl::EnableClientState(GL_VERTEX_ARRAY);
            gl::EnableClientState(GL_TEXTURE_COORD_ARRAY);
            let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            let uvs: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            gl::VertexPointer(2, GL_FLOAT, 0, verts.as_ptr() as *const c_void);
            gl::TexCoordPointer(2, GL_FLOAT, 0, uvs.as_ptr() as *const c_void);
            gl::DrawArrays(GL_TRIANGLE_STRIP, 0, 4);

            // Restore guest GL state.
            gl::MatrixMode(GL_MODELVIEW);
            gl::PopMatrix();
            gl::MatrixMode(GL_PROJECTION);
            gl::PopMatrix();
            gl::MatrixMode(self.matrix_mode);

            gl::TexEnvi(
                GL_TEXTURE_ENV,
                GL_TEXTURE_ENV_MODE,
                self.tex_env_mode as i32,
            );
            gl::BindTexture(GL_TEXTURE_2D, self.bound_texture[0]);
            if !self.texture_2d_enabled[0] {
                gl::Disable(GL_TEXTURE_2D);
            }
            gl::ActiveTexture(GL_TEXTURE0 + self.active_texture_unit as u32);
            gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);

            // Restore even the initial null arrays. Never leave pointers
            // into this presentation frame on the host GL context.
            let vertex = self.vertex_ptr;
            gl::BindBuffer(GL_ARRAY_BUFFER, vertex.vbo);
            gl::VertexPointer(
                vertex.size,
                vertex.kind,
                vertex.stride,
                vertex.ptr as *const c_void,
            );
            let uv = self.texcoord_ptr[0];
            gl::ClientActiveTexture(GL_TEXTURE0);
            gl::BindBuffer(GL_ARRAY_BUFFER, uv.vbo);
            gl::TexCoordPointer(uv.size, uv.kind, uv.stride, uv.ptr as *const c_void);
            gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);
            gl::BindBuffer(GL_ARRAY_BUFFER, self.bound_array_buffer);

            if !self.vertex_array_enabled {
                gl::DisableClientState(GL_VERTEX_ARRAY);
            }
            if !self.texcoord_array_enabled[0] {
                gl::ClientActiveTexture(GL_TEXTURE0);
                gl::DisableClientState(GL_TEXTURE_COORD_ARRAY);
                gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);
            }
            if self.color_array_enabled {
                gl::EnableClientState(GL_COLOR_ARRAY);
            }
            if self.normal_array_enabled {
                gl::EnableClientState(GL_NORMAL_ARRAY);
            }
            if self.blend_enabled {
                gl::Enable(GL_BLEND);
            }
            if self.depth_test_enabled {
                gl::Enable(GL_DEPTH_TEST);
            }
            if self.scissor_enabled {
                gl::Enable(GL_SCISSOR_TEST);
            }
            if self.cull_face_enabled {
                gl::Enable(GL_CULL_FACE);
            }
            if self.alpha_test_enabled {
                gl::Enable(GL_ALPHA_TEST);
            }
            if lighting_was_on {
                gl::Enable(0x0B50);
            }
            if fog_was_on {
                gl::Enable(0x0B60);
            }
            gl::ClearColor(
                self.clear_color[0],
                self.clear_color[1],
                self.clear_color[2],
                self.clear_color[3],
            );
            gl::Color4f(
                self.current_color[0],
                self.current_color[1],
                self.current_color[2],
                self.current_color[3],
            );
            gl::Viewport(
                self.viewport.0,
                self.viewport.1,
                self.viewport.2,
                self.viewport.3,
            );
            Self::bind_fbo_raw(self.bound_framebuffer);
        }
    }

    #[cfg(target_os = "android")]
    unsafe fn bind_fbo_raw(fb: u32) {
        gl::BindFramebufferOES(GL_FRAMEBUFFER_OES, fb);
    }

    #[cfg(all(not(target_os = "android"), target_os = "macos"))]
    unsafe fn bind_fbo_raw(fb: u32) {
        gl::BindFramebufferEXT(GL_FRAMEBUFFER_OES, fb);
    }

    pub fn handle(
        &mut self,
        name: &str,
        args: &[u64],
        floats: &[f32],
        stack_args: &[u64],
        mem: &mut Mem64,
    ) -> Result<u64, String> {
        self.calls += 1;
        let a = |i: usize| -> u64 {
            if i < args.len() {
                args[i]
            } else {
                stack_args.get(i.saturating_sub(8)).copied().unwrap_or(0)
            }
        };
        let u32_at = |i: usize| a(i) as u32;
        let i32_at = |i: usize| a(i) as i32;

        // Guest client array state is independent of the temporary arrays
        // used when presenting the window. A pointer can also be a VBO byte
        // offset. Preserve all 64 bits without dereferencing or translating it.
        match name {
            "glGetPointerv" => {
                let pointer = match u32_at(0) {
                    GL_VERTEX_ARRAY_POINTER => self.vertex_ptr.ptr,
                    GL_NORMAL_ARRAY_POINTER => self.normal_ptr,
                    GL_COLOR_ARRAY_POINTER => self.color_ptr,
                    GL_TEXTURE_COORD_ARRAY_POINTER => {
                        self.texcoord_ptr[self.client_active_unit].ptr
                    }
                    _ => {
                        // Let the driver set the GL error for invalid queries.
                        #[cfg(any(target_os = "android", target_os = "macos"))]
                        if self.native_ready {
                            let mut unused = std::ptr::null_mut();
                            unsafe { gl::GetPointerv(u32_at(0), &raw mut unused) };
                        }
                        return Ok(0);
                    }
                };
                if a(1) != 0 {
                    mem.write_u64(a(1), pointer)
                        .ok_or_else(|| format!("glGetPointerv: unmapped output {:#x}", a(1)))?;
                }
                return Ok(0);
            }
            "glClientActiveTexture" => {
                let unit = u32_at(0).wrapping_sub(GL_TEXTURE0) as usize;
                if unit < self.texcoord_ptr.len() {
                    self.client_active_unit = unit;
                }
                #[cfg(any(target_os = "android", target_os = "macos"))]
                if self.native_ready {
                    unsafe { gl::ClientActiveTexture(u32_at(0)) };
                }
                return Ok(0);
            }
            "glBindBuffer" => {
                match u32_at(0) {
                    GL_ARRAY_BUFFER => self.bound_array_buffer = u32_at(1),
                    GL_ELEMENT_ARRAY_BUFFER => self.bound_element_buffer = u32_at(1),
                    _ => {}
                }
                #[cfg(any(target_os = "android", target_os = "macos"))]
                if self.native_ready {
                    unsafe { gl::BindBuffer(u32_at(0), u32_at(1)) };
                }
                return Ok(0);
            }
            "glVertexPointer" | "glTexCoordPointer" | "glColorPointer" | "glNormalPointer" => {
                let first = usize::from(name != "glNormalPointer");
                let size = if first == 0 { 3 } else { i32_at(0) };
                let kind = u32_at(first);
                let stride = i32_at(first + 1);
                let ptr = a(first + 2);
                // Invalid setters leave the previous pointer intact.
                const GL_BYTE: u32 = 0x1400;
                const GL_SHORT: u32 = 0x1402;
                const GL_FIXED: u32 = 0x140c;
                let valid = if name == "glColorPointer" {
                    size == 4 && matches!(kind, GL_UNSIGNED_BYTE | GL_FLOAT | GL_FIXED)
                } else {
                    (2..=4).contains(&size)
                        && matches!(kind, GL_BYTE | GL_SHORT | GL_FLOAT | GL_FIXED)
                };
                if valid && stride >= 0 {
                    let array = ClientPtr {
                        size,
                        kind,
                        stride,
                        ptr,
                        vbo: self.bound_array_buffer,
                    };
                    match name {
                        "glVertexPointer" => self.vertex_ptr = array,
                        "glTexCoordPointer" => self.texcoord_ptr[self.client_active_unit] = array,
                        "glColorPointer" => self.color_ptr = ptr,
                        _ => self.normal_ptr = ptr,
                    }
                }
                #[cfg(any(target_os = "android", target_os = "macos"))]
                if self.native_ready {
                    let p = ptr as *const c_void;
                    unsafe {
                        match name {
                            "glVertexPointer" => gl::VertexPointer(size, kind, stride, p),
                            "glTexCoordPointer" => gl::TexCoordPointer(size, kind, stride, p),
                            "glColorPointer" => gl::ColorPointer(size, kind, stride, p),
                            _ => gl::NormalPointer(kind, stride, p),
                        }
                    }
                }
                return Ok(0);
            }
            _ => {}
        }
        if name == "glGetString" {
            let text = match u32_at(0) {
                0x1f00 => "Imagination Technologies",
                0x1f01 => "PowerVR SGX 543",
                0x1f02 => "OpenGL ES-CM 1.1",
                0x1f03 => {
                    "GL_OES_framebuffer_object GL_OES_texture_npot GL_EXT_texture_format_BGRA8888"
                }
                _ => "",
            };
            return self.alloc_string(mem, text);
        }
        if !self.native_ready {
            // Headless unit tests without a window/GL context: keep minimal
            // return values so non-rendering tests continue to pass.
            return match name {
                "glCheckFramebufferStatusOES" | "glCheckFramebufferStatus" => {
                    Ok(GL_FRAMEBUFFER_COMPLETE_OES as u64)
                }
                "glGetRenderbufferParameterivOES" | "glGetRenderbufferParameteriv" => {
                    let v = match u32_at(1) {
                        GL_RENDERBUFFER_WIDTH_OES => self.renderbuffer_size.0 as u32,
                        GL_RENDERBUFFER_HEIGHT_OES => self.renderbuffer_size.1 as u32,
                        _ => 0,
                    };
                    if a(2) != 0 {
                        let _ = mem.write_bytes(a(2), &v.to_le_bytes());
                    }
                    Ok(0)
                }
                "glDrawArrays" | "glDrawElements" => {
                    if self.first_draw.is_none() {
                        self.first_draw = Some(format!("{name}(mode={:#x})", u32_at(0)));
                    }
                    Ok(0)
                }
                _ => Ok(0),
            };
        }

        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            match name {
                // ----- Framebuffers & Renderbuffers -----
                "glGenFramebuffersOES" | "glGenFramebuffers" => {
                    let n = i32_at(0);
                    let ptr = a(1) as *mut u32;
                    if n > 0 && !ptr.is_null() {
                        #[cfg(target_os = "android")]
                        gl::GenFramebuffersOES(n, ptr);
                        #[cfg(not(target_os = "android"))]
                        gl::GenFramebuffersEXT(n, ptr);
                    }
                    Ok(0)
                }
                "glDeleteFramebuffersOES" | "glDeleteFramebuffers" => {
                    let n = i32_at(0);
                    let ptr = a(1) as *const u32;
                    if n > 0 && !ptr.is_null() {
                        #[cfg(target_os = "android")]
                        gl::DeleteFramebuffersOES(n, ptr);
                        #[cfg(not(target_os = "android"))]
                        gl::DeleteFramebuffersEXT(n, ptr);
                    }
                    Ok(0)
                }
                "glBindFramebufferOES" | "glBindFramebuffer" => {
                    self.bound_framebuffer = u32_at(1);
                    Self::bind_fbo_raw(self.bound_framebuffer);
                    Ok(0)
                }
                "glGenRenderbuffersOES" | "glGenRenderbuffers" => {
                    let n = i32_at(0);
                    let ptr = a(1) as *mut u32;
                    if n > 0 && !ptr.is_null() {
                        #[cfg(target_os = "android")]
                        gl::GenRenderbuffersOES(n, ptr);
                        #[cfg(not(target_os = "android"))]
                        gl::GenRenderbuffersEXT(n, ptr);
                    }
                    Ok(0)
                }
                "glDeleteRenderbuffersOES" | "glDeleteRenderbuffers" => {
                    let n = i32_at(0);
                    let ptr = a(1) as *const u32;
                    if n > 0 && !ptr.is_null() {
                        #[cfg(target_os = "android")]
                        gl::DeleteRenderbuffersOES(n, ptr);
                        #[cfg(not(target_os = "android"))]
                        gl::DeleteRenderbuffersEXT(n, ptr);
                    }
                    Ok(0)
                }
                "glBindRenderbufferOES" | "glBindRenderbuffer" => {
                    self.bound_renderbuffer = u32_at(1);
                    #[cfg(target_os = "android")]
                    gl::BindRenderbufferOES(u32_at(0), self.bound_renderbuffer);
                    #[cfg(not(target_os = "android"))]
                    gl::BindRenderbufferEXT(u32_at(0), self.bound_renderbuffer);
                    Ok(0)
                }
                "glRenderbufferStorageOES" | "glRenderbufferStorage" => {
                    let w = i32_at(2).max(1);
                    let h = i32_at(3).max(1);
                    self.renderbuffer_size = (w, h);
                    if self.bound_renderbuffer == self.present_rb && self.present_rb != 0 {
                        self.ensure_present_texture(w as u32, h as u32);
                    } else {
                        #[cfg(target_os = "android")]
                        gl::RenderbufferStorageOES(u32_at(0), u32_at(1), w, h);
                        #[cfg(not(target_os = "android"))]
                        gl::RenderbufferStorageEXT(u32_at(0), u32_at(1), w, h);
                    }
                    Ok(0)
                }
                "glFramebufferRenderbufferOES" | "glFramebufferRenderbuffer" => {
                    let target = u32_at(0);
                    let attachment = u32_at(1);
                    let rb_target = u32_at(2);
                    let rb = u32_at(3);
                    if attachment == GL_COLOR_ATTACHMENT0_OES
                        && rb != 0
                        && rb == self.present_rb
                        && self.present_tex != 0
                    {
                        self.present_fb = self.bound_framebuffer;
                        #[cfg(target_os = "android")]
                        gl::FramebufferTexture2DOES(
                            target,
                            attachment,
                            GL_TEXTURE_2D,
                            self.present_tex,
                            0,
                        );
                        #[cfg(not(target_os = "android"))]
                        gl::FramebufferTexture2DEXT(
                            target,
                            attachment,
                            GL_TEXTURE_2D,
                            self.present_tex,
                            0,
                        );
                    } else {
                        #[cfg(target_os = "android")]
                        gl::FramebufferRenderbufferOES(target, attachment, rb_target, rb);
                        #[cfg(not(target_os = "android"))]
                        gl::FramebufferRenderbufferEXT(target, attachment, rb_target, rb);
                    }
                    Ok(0)
                }
                "glFramebufferTexture2DOES" | "glFramebufferTexture2D" => {
                    #[cfg(target_os = "android")]
                    gl::FramebufferTexture2DOES(
                        u32_at(0),
                        u32_at(1),
                        u32_at(2),
                        u32_at(3),
                        i32_at(4),
                    );
                    #[cfg(not(target_os = "android"))]
                    gl::FramebufferTexture2DEXT(
                        u32_at(0),
                        u32_at(1),
                        u32_at(2),
                        u32_at(3),
                        i32_at(4),
                    );
                    Ok(0)
                }
                "glCheckFramebufferStatusOES" | "glCheckFramebufferStatus" => {
                    #[cfg(target_os = "android")]
                    let st = gl::CheckFramebufferStatusOES(u32_at(0));
                    #[cfg(not(target_os = "android"))]
                    let st = gl::CheckFramebufferStatusEXT(u32_at(0));
                    Ok(st as u64)
                }
                "glGetRenderbufferParameterivOES" | "glGetRenderbufferParameteriv" => {
                    let pname = u32_at(1);
                    let ptr = a(2) as *mut i32;
                    if !ptr.is_null() {
                        if self.bound_renderbuffer == self.present_rb && self.present_rb != 0 {
                            *ptr = match pname {
                                GL_RENDERBUFFER_WIDTH_OES => self.present_size.0 as i32,
                                GL_RENDERBUFFER_HEIGHT_OES => self.present_size.1 as i32,
                                _ => 0,
                            };
                        } else {
                            #[cfg(target_os = "android")]
                            gl::GetRenderbufferParameterivOES(u32_at(0), pname, ptr);
                            #[cfg(not(target_os = "android"))]
                            gl::GetRenderbufferParameterivEXT(u32_at(0), pname, ptr);
                        }
                    }
                    Ok(0)
                }
                "glIsFramebufferOES" | "glIsFramebuffer" => {
                    #[cfg(target_os = "android")]
                    let r = gl::IsFramebufferOES(u32_at(0));
                    #[cfg(not(target_os = "android"))]
                    let r = gl::IsFramebufferEXT(u32_at(0));
                    Ok(r as u64)
                }
                "glIsRenderbufferOES" | "glIsRenderbuffer" => {
                    #[cfg(target_os = "android")]
                    let r = gl::IsRenderbufferOES(u32_at(0));
                    #[cfg(not(target_os = "android"))]
                    let r = gl::IsRenderbufferEXT(u32_at(0));
                    Ok(r as u64)
                }

                // ----- Buffers -----
                "glGenBuffers" => {
                    if i32_at(0) > 0 && a(1) != 0 {
                        gl::GenBuffers(i32_at(0), a(1) as *mut u32);
                    }
                    Ok(0)
                }
                "glDeleteBuffers" => {
                    if i32_at(0) > 0 && a(1) != 0 {
                        gl::DeleteBuffers(i32_at(0), a(1) as *const u32);
                    }
                    Ok(0)
                }

                "glBufferData" => {
                    gl::BufferData(u32_at(0), a(1) as isize, a(2) as *const c_void, u32_at(3));
                    Ok(0)
                }
                "glBufferSubData" => {
                    gl::BufferSubData(
                        u32_at(0),
                        a(1) as isize,
                        a(2) as isize,
                        a(3) as *const c_void,
                    );
                    Ok(0)
                }
                "glIsBuffer" => Ok(gl::IsBuffer(u32_at(0)) as u64),

                // ----- Textures -----
                "glGenTextures" => {
                    if i32_at(0) > 0 && a(1) != 0 {
                        gl::GenTextures(i32_at(0), a(1) as *mut u32);
                    }
                    Ok(0)
                }
                "glDeleteTextures" => {
                    if i32_at(0) > 0 && a(1) != 0 {
                        gl::DeleteTextures(i32_at(0), a(1) as *const u32);
                    }
                    Ok(0)
                }
                "glBindTexture" => {
                    let tex = u32_at(1);
                    self.bound_texture[self.active_texture_unit] = tex;
                    gl::BindTexture(u32_at(0), tex);
                    Ok(0)
                }
                "glIsTexture" => Ok(gl::IsTexture(u32_at(0)) as u64),
                "glActiveTexture" => {
                    let unit = u32_at(0).saturating_sub(GL_TEXTURE0) as usize;
                    if unit < self.bound_texture.len() {
                        self.active_texture_unit = unit;
                    }
                    gl::ActiveTexture(u32_at(0));
                    Ok(0)
                }

                "glTexImage2D" => {
                    let target = u32_at(0);
                    let level = i32_at(1);
                    let mut internal = i32_at(2);
                    let w = i32_at(3);
                    let h = i32_at(4);
                    let border = i32_at(5);
                    let mut format = u32_at(6);
                    let kind = u32_at(7);
                    let pixels = a(8);
                    // Swizzle BGRA8888 to RGBA8888 on upload for universal GPU
                    // compatibility.
                    if format == GL_BGRA_EXT
                        && kind == GL_UNSIGNED_BYTE
                        && pixels != 0
                        && w > 0
                        && h > 0
                    {
                        let len = (w as usize) * (h as usize) * 4;
                        let src = std::slice::from_raw_parts(pixels as *const u8, len);
                        let mut rgba = src.to_vec();
                        for px in rgba.chunks_exact_mut(4) {
                            px.swap(0, 2);
                        }
                        if internal == GL_BGRA_EXT as i32 {
                            internal = GL_RGBA as i32;
                        }
                        format = GL_RGBA;
                        gl::TexImage2D(
                            target,
                            level,
                            internal,
                            w,
                            h,
                            border,
                            format,
                            kind,
                            rgba.as_ptr() as *const c_void,
                        );
                    } else {
                        gl::TexImage2D(
                            target,
                            level,
                            internal,
                            w,
                            h,
                            border,
                            format,
                            kind,
                            pixels as *const c_void,
                        );
                    }
                    Ok(0)
                }
                "glTexSubImage2D" => {
                    gl::TexSubImage2D(
                        u32_at(0),
                        i32_at(1),
                        i32_at(2),
                        i32_at(3),
                        i32_at(4),
                        i32_at(5),
                        u32_at(6),
                        u32_at(7),
                        a(8) as *const c_void,
                    );
                    Ok(0)
                }
                "glCompressedTexImage2D" => {
                    let target = u32_at(0);
                    let level = i32_at(1);
                    let internal = u32_at(2);
                    let w = i32_at(3);
                    let h = i32_at(4);
                    let border = i32_at(5);
                    let image_size = i32_at(6);
                    let data = a(7);
                    if data != 0 && image_size > 0 && w > 0 && h > 0 {
                        let slice =
                            std::slice::from_raw_parts(data as *const u8, image_size as usize);
                        if let Some((is_2bit, is_opaque)) = match internal {
                            0x8c00 => Some((false, true)),
                            0x8c01 => Some((true, true)),
                            0x8c02 => Some((false, false)),
                            0x8c03 => Some((true, false)),
                            _ => None,
                        } {
                            let expected = if is_2bit {
                                ((w as usize).max(16) * (h as usize).max(8)) / 4
                            } else {
                                ((w as usize).max(8) * (h as usize).max(8)) / 2
                            };
                            if slice.len() == expected {
                                let rgba = crate::image::decode_pvrtc_with_alpha(
                                    slice, is_2bit, w as u32, h as u32, is_opaque,
                                );
                                gl::TexImage2D(
                                    target,
                                    level,
                                    GL_RGBA as i32,
                                    w,
                                    h,
                                    border,
                                    GL_RGBA,
                                    GL_UNSIGNED_BYTE,
                                    rgba.as_ptr() as *const c_void,
                                );
                                return Ok(0);
                            }
                        }
                    }
                    gl::CompressedTexImage2D(
                        target,
                        level,
                        internal,
                        w,
                        h,
                        border,
                        image_size,
                        data as *const c_void,
                    );
                    Ok(0)
                }
                "glTexParameteri" => {
                    gl::TexParameteri(u32_at(0), u32_at(1), i32_at(2));
                    Ok(0)
                }
                "glTexParameterf" => {
                    gl::TexParameterf(u32_at(0), u32_at(1), floats[0]);
                    Ok(0)
                }
                "glTexParameteriv" => {
                    gl::TexParameteriv(u32_at(0), u32_at(1), a(2) as *const i32);
                    Ok(0)
                }
                "glTexParameterfv" => {
                    gl::TexParameterfv(u32_at(0), u32_at(1), a(2) as *const f32);
                    Ok(0)
                }
                "glTexEnvi" => {
                    if u32_at(0) == GL_TEXTURE_ENV && u32_at(1) == GL_TEXTURE_ENV_MODE {
                        self.tex_env_mode = u32_at(2);
                    }
                    gl::TexEnvi(u32_at(0), u32_at(1), i32_at(2));
                    Ok(0)
                }
                "glTexEnvf" => {
                    if u32_at(0) == GL_TEXTURE_ENV && u32_at(1) == GL_TEXTURE_ENV_MODE {
                        self.tex_env_mode = floats[0] as u32;
                    }
                    gl::TexEnvf(u32_at(0), u32_at(1), floats[0]);
                    Ok(0)
                }
                "glTexEnviv" => {
                    gl::TexEnviv(u32_at(0), u32_at(1), a(2) as *const i32);
                    Ok(0)
                }
                "glTexEnvfv" => {
                    gl::TexEnvfv(u32_at(0), u32_at(1), a(2) as *const f32);
                    Ok(0)
                }
                "glPixelStorei" => {
                    gl::PixelStorei(u32_at(0), i32_at(1));
                    Ok(0)
                }
                "glGenerateMipmapOES" | "glGenerateMipmap" => {
                    #[cfg(target_os = "android")]
                    gl::GenerateMipmapOES(u32_at(0));
                    #[cfg(not(target_os = "android"))]
                    gl::GenerateMipmapEXT(u32_at(0));
                    Ok(0)
                }

                // ----- Matrices -----
                "glMatrixMode" => {
                    self.matrix_mode = u32_at(0);
                    gl::MatrixMode(self.matrix_mode);
                    Ok(0)
                }
                "glLoadIdentity" => {
                    gl::LoadIdentity();
                    Ok(0)
                }
                "glLoadMatrixf" => {
                    if a(0) != 0 {
                        gl::LoadMatrixf(a(0) as *const f32);
                    }
                    Ok(0)
                }
                "glMultMatrixf" => {
                    if a(0) != 0 {
                        gl::MultMatrixf(a(0) as *const f32);
                    }
                    Ok(0)
                }
                "glPushMatrix" => {
                    gl::PushMatrix();
                    Ok(0)
                }
                "glPopMatrix" => {
                    gl::PopMatrix();
                    Ok(0)
                }
                "glOrthof" => {
                    #[cfg(target_os = "android")]
                    gl::Orthof(
                        floats[0], floats[1], floats[2], floats[3], floats[4], floats[5],
                    );
                    #[cfg(not(target_os = "android"))]
                    gl::Ortho(
                        floats[0] as f64,
                        floats[1] as f64,
                        floats[2] as f64,
                        floats[3] as f64,
                        floats[4] as f64,
                        floats[5] as f64,
                    );
                    Ok(0)
                }
                "glFrustumf" => {
                    #[cfg(target_os = "android")]
                    gl::Frustumf(
                        floats[0], floats[1], floats[2], floats[3], floats[4], floats[5],
                    );
                    #[cfg(not(target_os = "android"))]
                    gl::Frustum(
                        floats[0] as f64,
                        floats[1] as f64,
                        floats[2] as f64,
                        floats[3] as f64,
                        floats[4] as f64,
                        floats[5] as f64,
                    );
                    Ok(0)
                }
                "glTranslatef" => {
                    gl::Translatef(floats[0], floats[1], floats[2]);
                    Ok(0)
                }
                "glScalef" => {
                    gl::Scalef(floats[0], floats[1], floats[2]);
                    Ok(0)
                }
                "glRotatef" => {
                    gl::Rotatef(floats[0], floats[1], floats[2], floats[3]);
                    Ok(0)
                }

                // ----- Render State -----
                "glEnable" | "glDisable" => {
                    let cap = u32_at(0);
                    let on = name == "glEnable";
                    match cap {
                        GL_TEXTURE_2D => self.texture_2d_enabled[self.active_texture_unit] = on,
                        GL_BLEND => self.blend_enabled = on,
                        GL_DEPTH_TEST => self.depth_test_enabled = on,
                        GL_SCISSOR_TEST => self.scissor_enabled = on,
                        GL_CULL_FACE => self.cull_face_enabled = on,
                        GL_ALPHA_TEST => self.alpha_test_enabled = on,
                        _ => {}
                    }
                    if on {
                        gl::Enable(cap);
                    } else {
                        gl::Disable(cap);
                    }
                    Ok(0)
                }
                "glEnableClientState" | "glDisableClientState" => {
                    let arr = u32_at(0);
                    let on = name == "glEnableClientState";
                    match arr {
                        GL_VERTEX_ARRAY => self.vertex_array_enabled = on,
                        GL_TEXTURE_COORD_ARRAY => {
                            self.texcoord_array_enabled[self.client_active_unit] = on
                        }
                        GL_COLOR_ARRAY => self.color_array_enabled = on,
                        GL_NORMAL_ARRAY => self.normal_array_enabled = on,
                        _ => {}
                    }
                    if on {
                        gl::EnableClientState(arr);
                    } else {
                        gl::DisableClientState(arr);
                    }
                    Ok(0)
                }
                "glBlendFunc" => {
                    gl::BlendFunc(u32_at(0), u32_at(1));
                    Ok(0)
                }
                "glAlphaFunc" => {
                    gl::AlphaFunc(u32_at(0), floats[0]);
                    Ok(0)
                }
                "glViewport" => {
                    let (x, y, w, h) = (i32_at(0), i32_at(1), i32_at(2), i32_at(3));
                    self.viewport = (x, y, w, h);
                    gl::Viewport(x, y, w, h);
                    Ok(0)
                }
                "glScissor" => {
                    gl::Scissor(i32_at(0), i32_at(1), i32_at(2), i32_at(3));
                    Ok(0)
                }
                "glClearColor" => {
                    self.clear_color = [floats[0], floats[1], floats[2], floats[3]];
                    gl::ClearColor(floats[0], floats[1], floats[2], floats[3]);
                    Ok(0)
                }
                "glClearDepthf" => {
                    #[cfg(target_os = "android")]
                    gl::ClearDepthf(floats[0]);
                    #[cfg(not(target_os = "android"))]
                    gl::ClearDepth(floats[0] as f64);
                    Ok(0)
                }
                "glClearStencil" => {
                    gl::ClearStencil(i32_at(0));
                    Ok(0)
                }
                "glClear" => {
                    gl::Clear(u32_at(0));
                    Ok(0)
                }
                "glColor4f" => {
                    self.current_color = [floats[0], floats[1], floats[2], floats[3]];
                    gl::Color4f(floats[0], floats[1], floats[2], floats[3]);
                    Ok(0)
                }
                "glColor4ub" => {
                    let (r, g, b, al) = (a(0) as u8, a(1) as u8, a(2) as u8, a(3) as u8);
                    self.current_color = [
                        r as f32 / 255.0,
                        g as f32 / 255.0,
                        b as f32 / 255.0,
                        al as f32 / 255.0,
                    ];
                    gl::Color4ub(r, g, b, al);
                    Ok(0)
                }
                "glColorMask" => {
                    gl::ColorMask(a(0) as u8, a(1) as u8, a(2) as u8, a(3) as u8);
                    Ok(0)
                }
                "glDepthFunc" => {
                    gl::DepthFunc(u32_at(0));
                    Ok(0)
                }
                "glDepthMask" => {
                    gl::DepthMask(a(0) as u8);
                    Ok(0)
                }
                "glDepthRangef" => {
                    #[cfg(target_os = "android")]
                    gl::DepthRangef(floats[0], floats[1]);
                    #[cfg(not(target_os = "android"))]
                    gl::DepthRange(floats[0] as f64, floats[1] as f64);
                    Ok(0)
                }
                "glCullFace" => {
                    gl::CullFace(u32_at(0));
                    Ok(0)
                }
                "glFrontFace" => {
                    gl::FrontFace(u32_at(0));
                    Ok(0)
                }
                "glStencilFunc" => {
                    gl::StencilFunc(u32_at(0), i32_at(1), u32_at(2));
                    Ok(0)
                }
                "glStencilOp" => {
                    gl::StencilOp(u32_at(0), u32_at(1), u32_at(2));
                    Ok(0)
                }
                "glStencilMask" => {
                    gl::StencilMask(u32_at(0));
                    Ok(0)
                }
                "glShadeModel" => {
                    gl::ShadeModel(u32_at(0));
                    Ok(0)
                }
                "glHint" => {
                    gl::Hint(u32_at(0), u32_at(1));
                    Ok(0)
                }
                "glLineWidth" => {
                    gl::LineWidth(floats[0]);
                    Ok(0)
                }
                "glPointSize" => {
                    gl::PointSize(floats[0]);
                    Ok(0)
                }
                "glPolygonOffset" => {
                    gl::PolygonOffset(floats[0], floats[1]);
                    Ok(0)
                }
                "glFogf" => {
                    gl::Fogf(u32_at(0), floats[0]);
                    Ok(0)
                }
                "glFogfv" => {
                    gl::Fogfv(u32_at(0), a(1) as *const f32);
                    Ok(0)
                }
                "glLightf" => {
                    gl::Lightf(u32_at(0), u32_at(1), floats[0]);
                    Ok(0)
                }
                "glLightfv" => {
                    gl::Lightfv(u32_at(0), u32_at(1), a(2) as *const f32);
                    Ok(0)
                }
                "glLightModelf" => {
                    gl::LightModelf(u32_at(0), floats[0]);
                    Ok(0)
                }
                "glLightModelfv" => {
                    gl::LightModelfv(u32_at(0), a(1) as *const f32);
                    Ok(0)
                }
                "glMaterialf" => {
                    gl::Materialf(u32_at(0), u32_at(1), floats[0]);
                    Ok(0)
                }
                "glMaterialfv" => {
                    gl::Materialfv(u32_at(0), u32_at(1), a(2) as *const f32);
                    Ok(0)
                }
                "glFlush" => {
                    gl::Flush();
                    Ok(0)
                }
                "glFinish" => {
                    gl::Finish();
                    Ok(0)
                }

                // ----- Vertex Arrays & Draw Calls -----
                "glDrawArrays" => {
                    if self.first_draw.is_none() {
                        self.first_draw = Some(format!(
                            "glDrawArrays(mode={:#x}, first={}, count={})",
                            u32_at(0),
                            i32_at(1),
                            i32_at(2)
                        ));
                    }
                    gl::DrawArrays(u32_at(0), i32_at(1), i32_at(2));
                    Ok(0)
                }
                "glDrawElements" => {
                    if self.first_draw.is_none() {
                        self.first_draw = Some(format!(
                            "glDrawElements(mode={:#x}, count={}, type={:#x})",
                            u32_at(0),
                            i32_at(1),
                            u32_at(2)
                        ));
                    }
                    gl::DrawElements(u32_at(0), i32_at(1), u32_at(2), a(3) as *const c_void);
                    Ok(0)
                }

                // ----- Queries -----
                "glGetError" => Ok(gl::GetError() as u64),
                "glGetIntegerv" => {
                    if a(1) != 0 {
                        gl::GetIntegerv(u32_at(0), a(1) as *mut i32);
                    }
                    Ok(0)
                }
                "glGetFloatv" => {
                    if a(1) != 0 {
                        gl::GetFloatv(u32_at(0), a(1) as *mut f32);
                    }
                    Ok(0)
                }
                "glGetBooleanv" => {
                    if a(1) != 0 {
                        gl::GetBooleanv(u32_at(0), a(1) as *mut u8);
                    }
                    Ok(0)
                }
                "glIsEnabled" => Ok(gl::IsEnabled(u32_at(0)) as u64),
                "glCopyTexImage2D" => {
                    gl::CopyTexImage2D(
                        u32_at(0),
                        i32_at(1),
                        u32_at(2),
                        i32_at(3),
                        i32_at(4),
                        i32_at(5),
                        i32_at(6),
                        i32_at(7),
                    );
                    Ok(0)
                }
                "glCopyTexSubImage2D" => {
                    gl::CopyTexSubImage2D(
                        u32_at(0),
                        i32_at(1),
                        i32_at(2),
                        i32_at(3),
                        i32_at(4),
                        i32_at(5),
                        i32_at(6),
                        i32_at(7),
                    );
                    Ok(0)
                }

                // ----- OpenGL ES 1.1 Fixed-Point (16.16 GLfixed) -----
                "glClearColorx" => {
                    let (r, g, b, al) = (
                        fixed_to_f32(i32_at(0)),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                        fixed_to_f32(i32_at(3)),
                    );
                    self.clear_color = [r, g, b, al];
                    #[cfg(target_os = "android")]
                    gl::ClearColorx(i32_at(0), i32_at(1), i32_at(2), i32_at(3));
                    #[cfg(not(target_os = "android"))]
                    gl::ClearColor(r, g, b, al);
                    Ok(0)
                }
                "glClearDepthx" => {
                    #[cfg(target_os = "android")]
                    gl::ClearDepthx(i32_at(0));
                    #[cfg(not(target_os = "android"))]
                    gl::ClearDepth(fixed_to_f32(i32_at(0)) as f64);
                    Ok(0)
                }
                "glColor4x" => {
                    #[cfg(target_os = "android")]
                    gl::Color4x(i32_at(0), i32_at(1), i32_at(2), i32_at(3));
                    #[cfg(not(target_os = "android"))]
                    gl::Color4f(
                        fixed_to_f32(i32_at(0)),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                        fixed_to_f32(i32_at(3)),
                    );
                    Ok(0)
                }
                "glAlphaFuncx" => {
                    #[cfg(target_os = "android")]
                    gl::AlphaFuncx(u32_at(0), i32_at(1));
                    #[cfg(not(target_os = "android"))]
                    gl::AlphaFunc(u32_at(0), fixed_to_f32(i32_at(1)));
                    Ok(0)
                }
                "glDepthRangex" => {
                    #[cfg(target_os = "android")]
                    gl::DepthRangex(i32_at(0), i32_at(1));
                    #[cfg(not(target_os = "android"))]
                    gl::DepthRange(
                        fixed_to_f32(i32_at(0)) as f64,
                        fixed_to_f32(i32_at(1)) as f64,
                    );
                    Ok(0)
                }
                "glOrthox" => {
                    #[cfg(target_os = "android")]
                    gl::Orthox(
                        i32_at(0),
                        i32_at(1),
                        i32_at(2),
                        i32_at(3),
                        i32_at(4),
                        i32_at(5),
                    );
                    #[cfg(not(target_os = "android"))]
                    gl::Ortho(
                        fixed_to_f32(i32_at(0)) as f64,
                        fixed_to_f32(i32_at(1)) as f64,
                        fixed_to_f32(i32_at(2)) as f64,
                        fixed_to_f32(i32_at(3)) as f64,
                        fixed_to_f32(i32_at(4)) as f64,
                        fixed_to_f32(i32_at(5)) as f64,
                    );
                    Ok(0)
                }
                "glFrustumx" => {
                    #[cfg(target_os = "android")]
                    gl::Frustumx(
                        i32_at(0),
                        i32_at(1),
                        i32_at(2),
                        i32_at(3),
                        i32_at(4),
                        i32_at(5),
                    );
                    #[cfg(not(target_os = "android"))]
                    gl::Frustum(
                        fixed_to_f32(i32_at(0)) as f64,
                        fixed_to_f32(i32_at(1)) as f64,
                        fixed_to_f32(i32_at(2)) as f64,
                        fixed_to_f32(i32_at(3)) as f64,
                        fixed_to_f32(i32_at(4)) as f64,
                        fixed_to_f32(i32_at(5)) as f64,
                    );
                    Ok(0)
                }
                "glTranslatex" => {
                    #[cfg(target_os = "android")]
                    gl::Translatex(i32_at(0), i32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    gl::Translatef(
                        fixed_to_f32(i32_at(0)),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                    );
                    Ok(0)
                }
                "glScalex" => {
                    #[cfg(target_os = "android")]
                    gl::Scalex(i32_at(0), i32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    gl::Scalef(
                        fixed_to_f32(i32_at(0)),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                    );
                    Ok(0)
                }
                "glRotatex" => {
                    #[cfg(target_os = "android")]
                    gl::Rotatex(i32_at(0), i32_at(1), i32_at(2), i32_at(3));
                    #[cfg(not(target_os = "android"))]
                    gl::Rotatef(
                        fixed_to_f32(i32_at(0)),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                        fixed_to_f32(i32_at(3)),
                    );
                    Ok(0)
                }
                "glLoadMatrixx" => {
                    if a(0) != 0 {
                        #[cfg(target_os = "android")]
                        gl::LoadMatrixx(a(0) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(0) as *const i32, 16);
                            let mat: [f32; 16] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::LoadMatrixf(mat.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glMultMatrixx" => {
                    if a(0) != 0 {
                        #[cfg(target_os = "android")]
                        gl::MultMatrixx(a(0) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(0) as *const i32, 16);
                            let mat: [f32; 16] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::MultMatrixf(mat.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glTexParameterx" => {
                    #[cfg(target_os = "android")]
                    gl::TexParameterx(u32_at(0), u32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    gl::TexParameteri(u32_at(0), u32_at(1), i32_at(2));
                    Ok(0)
                }
                "glTexParameterxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::TexParameterxv(u32_at(0), u32_at(1), a(2) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        gl::TexParameteriv(u32_at(0), u32_at(1), a(2) as *const i32);
                    }
                    Ok(0)
                }
                "glTexEnvx" => {
                    #[cfg(target_os = "android")]
                    gl::TexEnvx(u32_at(0), u32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    {
                        let pname = u32_at(1);
                        if matches!(pname, 0x8573 | 0x0D1C) {
                            gl::TexEnvf(u32_at(0), pname, fixed_to_f32(i32_at(2)));
                        } else {
                            gl::TexEnvi(u32_at(0), pname, i32_at(2));
                        }
                    }
                    Ok(0)
                }
                "glTexEnvxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::TexEnvxv(u32_at(0), u32_at(1), a(2) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let pname = u32_at(1);
                            if pname == 0x2201 {
                                let src = std::slice::from_raw_parts(a(2) as *const i32, 4);
                                let v: [f32; 4] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                                gl::TexEnvfv(u32_at(0), pname, v.as_ptr());
                            } else {
                                gl::TexEnviv(u32_at(0), pname, a(2) as *const i32);
                            }
                        }
                    }
                    Ok(0)
                }
                "glLightx" => {
                    #[cfg(target_os = "android")]
                    gl::Lightx(u32_at(0), u32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    gl::Lightf(u32_at(0), u32_at(1), fixed_to_f32(i32_at(2)));
                    Ok(0)
                }
                "glLightxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::Lightxv(u32_at(0), u32_at(1), a(2) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(2) as *const i32, 4);
                            let v: [f32; 4] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::Lightfv(u32_at(0), u32_at(1), v.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glLightModelx" => {
                    #[cfg(target_os = "android")]
                    gl::LightModelx(u32_at(0), i32_at(1));
                    #[cfg(not(target_os = "android"))]
                    gl::LightModelf(u32_at(0), fixed_to_f32(i32_at(1)));
                    Ok(0)
                }
                "glLightModelxv" => {
                    if a(1) != 0 {
                        #[cfg(target_os = "android")]
                        gl::LightModelxv(u32_at(0), a(1) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(1) as *const i32, 4);
                            let v: [f32; 4] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::LightModelfv(u32_at(0), v.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glMaterialx" => {
                    #[cfg(target_os = "android")]
                    gl::Materialx(u32_at(0), u32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    gl::Materialf(u32_at(0), u32_at(1), fixed_to_f32(i32_at(2)));
                    Ok(0)
                }
                "glMaterialxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::Materialxv(u32_at(0), u32_at(1), a(2) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(2) as *const i32, 4);
                            let v: [f32; 4] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::Materialfv(u32_at(0), u32_at(1), v.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glFogx" => {
                    #[cfg(target_os = "android")]
                    gl::Fogx(u32_at(0), i32_at(1));
                    #[cfg(not(target_os = "android"))]
                    {
                        if u32_at(0) == 0x0B65 {
                            gl::Fogi(u32_at(0), i32_at(1));
                        } else {
                            gl::Fogf(u32_at(0), fixed_to_f32(i32_at(1)));
                        }
                    }
                    Ok(0)
                }
                "glFogxv" => {
                    if a(1) != 0 {
                        #[cfg(target_os = "android")]
                        gl::Fogxv(u32_at(0), a(1) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(1) as *const i32, 4);
                            let v: [f32; 4] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::Fogfv(u32_at(0), v.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glLineWidthx" => {
                    #[cfg(target_os = "android")]
                    gl::LineWidthx(i32_at(0));
                    #[cfg(not(target_os = "android"))]
                    gl::LineWidth(fixed_to_f32(i32_at(0)));
                    Ok(0)
                }
                "glPointSizex" => {
                    #[cfg(target_os = "android")]
                    gl::PointSizex(i32_at(0));
                    #[cfg(not(target_os = "android"))]
                    gl::PointSize(fixed_to_f32(i32_at(0)));
                    Ok(0)
                }
                "glPointParameterx" => {
                    #[cfg(target_os = "android")]
                    gl::PointParameterx(u32_at(0), i32_at(1));
                    #[cfg(not(target_os = "android"))]
                    gl::PointParameterf(u32_at(0), fixed_to_f32(i32_at(1)));
                    Ok(0)
                }
                "glPointParameterxv" => {
                    if a(1) != 0 {
                        #[cfg(target_os = "android")]
                        gl::PointParameterxv(u32_at(0), a(1) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(1) as *const i32, 3);
                            let v: [f32; 3] = std::array::from_fn(|i| fixed_to_f32(src[i]));
                            gl::PointParameterfv(u32_at(0), v.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glPolygonOffsetx" => {
                    #[cfg(target_os = "android")]
                    gl::PolygonOffsetx(i32_at(0), i32_at(1));
                    #[cfg(not(target_os = "android"))]
                    gl::PolygonOffset(fixed_to_f32(i32_at(0)), fixed_to_f32(i32_at(1)));
                    Ok(0)
                }
                "glNormal3x" => {
                    #[cfg(target_os = "android")]
                    gl::Normal3x(i32_at(0), i32_at(1), i32_at(2));
                    #[cfg(not(target_os = "android"))]
                    gl::Normal3f(
                        fixed_to_f32(i32_at(0)),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                    );
                    Ok(0)
                }
                "glMultiTexCoord4x" => {
                    #[cfg(target_os = "android")]
                    gl::MultiTexCoord4x(u32_at(0), i32_at(1), i32_at(2), i32_at(3), i32_at(4));
                    #[cfg(not(target_os = "android"))]
                    gl::MultiTexCoord4f(
                        u32_at(0),
                        fixed_to_f32(i32_at(1)),
                        fixed_to_f32(i32_at(2)),
                        fixed_to_f32(i32_at(3)),
                        fixed_to_f32(i32_at(4)),
                    );
                    Ok(0)
                }
                "glSampleCoveragex" => {
                    #[cfg(target_os = "android")]
                    gl::SampleCoveragex(i32_at(0), u32_at(1) as u8);
                    #[cfg(not(target_os = "android"))]
                    gl::SampleCoverage(fixed_to_f32(i32_at(0)), u32_at(1) as u8);
                    Ok(0)
                }
                "glClipPlanef" => {
                    if a(1) != 0 {
                        #[cfg(target_os = "android")]
                        gl::ClipPlanef(u32_at(0), a(1) as *const f32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(1) as *const f32, 4);
                            let eq: [f64; 4] = std::array::from_fn(|i| src[i] as f64);
                            gl::ClipPlane(u32_at(0), eq.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glClipPlanex" => {
                    if a(1) != 0 {
                        #[cfg(target_os = "android")]
                        gl::ClipPlanex(u32_at(0), a(1) as *const i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let src = std::slice::from_raw_parts(a(1) as *const i32, 4);
                            let eq: [f64; 4] = std::array::from_fn(|i| fixed_to_f32(src[i]) as f64);
                            gl::ClipPlane(u32_at(0), eq.as_ptr());
                        }
                    }
                    Ok(0)
                }
                "glGetFixedv" => {
                    if a(1) != 0 {
                        #[cfg(target_os = "android")]
                        gl::GetFixedv(u32_at(0), a(1) as *mut i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let mut buf = [0.0f32; 16];
                            let n = gl_get_param_count(u32_at(0));
                            gl::GetFloatv(u32_at(0), buf.as_mut_ptr());
                            let dst = std::slice::from_raw_parts_mut(a(1) as *mut i32, n);
                            for i in 0..n {
                                dst[i] = f32_to_fixed(buf[i]);
                            }
                        }
                    }
                    Ok(0)
                }
                "glGetLightfv" => {
                    if a(2) != 0 {
                        gl::GetLightfv(u32_at(0), u32_at(1), a(2) as *mut f32);
                    }
                    Ok(0)
                }
                "glGetLightxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::GetLightxv(u32_at(0), u32_at(1), a(2) as *mut i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let mut buf = [0.0f32; 4];
                            gl::GetLightfv(u32_at(0), u32_at(1), buf.as_mut_ptr());
                            let n = if matches!(u32_at(1), 0x1200..=0x1203) {
                                4
                            } else if u32_at(1) == 0x1204 {
                                3
                            } else {
                                1
                            };
                            let dst = std::slice::from_raw_parts_mut(a(2) as *mut i32, n);
                            for i in 0..n {
                                dst[i] = f32_to_fixed(buf[i]);
                            }
                        }
                    }
                    Ok(0)
                }
                "glGetMaterialfv" => {
                    if a(2) != 0 {
                        gl::GetMaterialfv(u32_at(0), u32_at(1), a(2) as *mut f32);
                    }
                    Ok(0)
                }
                "glGetMaterialxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::GetMaterialxv(u32_at(0), u32_at(1), a(2) as *mut i32);
                        #[cfg(not(target_os = "android"))]
                        {
                            let mut buf = [0.0f32; 4];
                            gl::GetMaterialfv(u32_at(0), u32_at(1), buf.as_mut_ptr());
                            let n = if u32_at(1) == 0x1601 { 1 } else { 4 };
                            let dst = std::slice::from_raw_parts_mut(a(2) as *mut i32, n);
                            for i in 0..n {
                                dst[i] = f32_to_fixed(buf[i]);
                            }
                        }
                    }
                    Ok(0)
                }
                "glGetTexEnviv" => {
                    if a(2) != 0 {
                        gl::GetTexEnviv(u32_at(0), u32_at(1), a(2) as *mut i32);
                    }
                    Ok(0)
                }
                "glGetTexEnvfv" => {
                    if a(2) != 0 {
                        gl::GetTexEnvfv(u32_at(0), u32_at(1), a(2) as *mut f32);
                    }
                    Ok(0)
                }
                "glGetTexEnvxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::GetTexEnvxv(u32_at(0), u32_at(1), a(2) as *mut i32);
                        #[cfg(not(target_os = "android"))]
                        gl::GetTexEnviv(u32_at(0), u32_at(1), a(2) as *mut i32);
                    }
                    Ok(0)
                }
                "glGetTexParameteriv" => {
                    if a(2) != 0 {
                        gl::GetTexParameteriv(u32_at(0), u32_at(1), a(2) as *mut i32);
                    }
                    Ok(0)
                }
                "glGetTexParameterfv" => {
                    if a(2) != 0 {
                        gl::GetTexParameterfv(u32_at(0), u32_at(1), a(2) as *mut f32);
                    }
                    Ok(0)
                }
                "glGetTexParameterxv" => {
                    if a(2) != 0 {
                        #[cfg(target_os = "android")]
                        gl::GetTexParameterxv(u32_at(0), u32_at(1), a(2) as *mut i32);
                        #[cfg(not(target_os = "android"))]
                        gl::GetTexParameteriv(u32_at(0), u32_at(1), a(2) as *mut i32);
                    }
                    Ok(0)
                }

                _ if name.starts_with("gl") => {
                    if !self.unknown.iter().any(|k| k == name) {
                        log!("[arm64-gles] WARNING: unimplemented GL call {name}");
                        self.unknown.push(name.to_string());
                    }
                    Ok(0)
                }
                _ => Ok(0),
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        Ok(0)
    }

    fn alloc_string(&mut self, mem: &mut Mem64, text: &str) -> Result<u64, String> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let address = self.string_next;
        let end = address + bytes.len() as u64;
        if end > STRING_ARENA_BASE + STRING_ARENA_SIZE {
            return Err("GLES string arena exhausted".into());
        }
        mem.write_bytes(address, &bytes)
            .ok_or("Could not write GLES string")?;
        self.string_next = (end + 7) & !7;
        Ok(address)
    }

    pub fn draw_diagnostics(&self) -> String {
        format!(
            "native={} fbo={} tex={} viewport={:?}",
            self.native_ready, self.bound_framebuffer, self.present_tex, self.viewport
        )
    }

    pub fn save_texture_png(&self, _name: u32, _path: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn debug_state(&self) -> ((i32, i32, i32, i32), u32, [f32; 4]) {
        (self.viewport, self.bound_framebuffer, self.clear_color)
    }

    pub fn texture_ids(&self) -> Vec<u32> {
        Vec::new()
    }

    pub fn framebuffer(&self) -> (u32, u32, &[u8]) {
        (self.present_size.0, self.present_size.1, &[])
    }

    pub fn save_png(&self, _path: &str) -> Result<(), String> {
        Ok(())
    }
}

#[inline]
fn fixed_to_f32(v: i32) -> f32 {
    v as f32 / 65536.0
}

#[cfg(all(not(target_os = "android"), target_os = "macos"))]
#[inline]
fn f32_to_fixed(v: f32) -> i32 {
    (v * 65536.0)
        .round()
        .clamp(i32::MIN as f32, i32::MAX as f32) as i32
}

#[cfg(all(not(target_os = "android"), target_os = "macos"))]
fn gl_get_param_count(pname: u32) -> usize {
    match pname {
        0x0BA6 | 0x0BA7 | 0x0BA8 => 16, // MODELVIEW / PROJECTION / TEXTURE matrix
        0x0B00 | 0x0C22 | 0x0BA2 | 0x0C10 | 0x0B66 | 0x0B53 => 4,
        0x0B02 => 3,
        0x0B70 | 0x846D | 0x846E | 0x0D3A => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: u64 = 0x1_0040_0000;

    fn setup() -> (Gles64, Mem64) {
        let mut mem = Mem64::new();
        mem.map_zeroed_range(OUTPUT, 0x10000).unwrap();
        (Gles64::new(&mut mem).unwrap(), mem)
    }

    fn call(gles: &mut Gles64, mem: &mut Mem64, name: &str, args: &[u64]) {
        gles.handle(name, args, &[], &[], mem).unwrap();
    }

    fn query(gles: &mut Gles64, mem: &mut Mem64, pname: u32) -> u64 {
        mem.write_u64(OUTPUT, u64::MAX).unwrap();
        mem.write_u64(OUTPUT + 8, 123).unwrap();
        call(gles, mem, "glGetPointerv", &[pname.into(), OUTPUT]);
        assert_eq!(mem.read_u64(OUTPUT + 8), Some(123));
        mem.read_u64(OUTPUT).unwrap()
    }

    #[test]
    fn client_pointer_save_restore_replaces_uninitialized_output() {
        let (mut g, mut m) = setup();
        let vertex = 0x4_001c_dd98;
        let uv = 0x72_390e_0b08;
        assert_eq!(query(&mut g, &mut m, GL_VERTEX_ARRAY_POINTER), 0);
        call(&mut g, &mut m, "glVertexPointer", &[2, 0x1406, 0, vertex]);
        call(&mut g, &mut m, "glTexCoordPointer", &[2, 0x1406, 0, uv]);
        call(
            &mut g,
            &mut m,
            "glColorPointer",
            &[4, 0x1401, 0, 0x6_0000_0030],
        );
        call(
            &mut g,
            &mut m,
            "glNormalPointer",
            &[0x1406, 12, 0x6_0000_0040],
        );
        let saved = query(&mut g, &mut m, GL_VERTEX_ARRAY_POINTER);
        assert_eq!(saved, vertex);
        assert_eq!(query(&mut g, &mut m, GL_TEXTURE_COORD_ARRAY_POINTER), uv);
        assert_eq!(query(&mut g, &mut m, GL_COLOR_ARRAY_POINTER), 0x6_0000_0030);
        assert_eq!(
            query(&mut g, &mut m, GL_NORMAL_ARRAY_POINTER),
            0x6_0000_0040
        );
        call(&mut g, &mut m, "glVertexPointer", &[2, 0x1406, 0, saved]);
        assert_eq!(g.vertex_ptr.ptr, vertex);
    }

    #[test]
    fn client_units_keep_independent_vbo_offsets() {
        let (mut g, mut m) = setup();
        call(&mut g, &mut m, "glBindBuffer", &[0x8892, 7]);
        call(&mut g, &mut m, "glTexCoordPointer", &[2, 0x1406, 16, 32]);
        call(&mut g, &mut m, "glClientActiveTexture", &[0x84c1]);
        call(&mut g, &mut m, "glTexCoordPointer", &[2, 0x1406, 16, 64]);
        call(&mut g, &mut m, "glBindBuffer", &[0x8892, 0]);
        assert_eq!(query(&mut g, &mut m, GL_TEXTURE_COORD_ARRAY_POINTER), 64);
        call(&mut g, &mut m, "glClientActiveTexture", &[0x84c0]);
        call(&mut g, &mut m, "glTexCoordPointer", &[1, 0x1406, 16, 99]);
        assert_eq!(query(&mut g, &mut m, GL_TEXTURE_COORD_ARRAY_POINTER), 32);
        assert_eq!(g.texcoord_ptr[0].vbo, 7);
        assert_eq!(query(&mut g, &mut m, 0xffff), u64::MAX);
        assert!(g
            .handle("glGetPointerv", &[0x808e, 1], &[], &[], &mut m)
            .is_err());
    }

    #[test]
    fn gles11_fixed_point_conversion_roundtrips() {
        assert!((fixed_to_f32(65536) - 1.0).abs() < 1e-6);
        assert!((fixed_to_f32(-65536) - (-1.0)).abs() < 1e-6);
        assert!((fixed_to_f32(32768) - 0.5).abs() < 1e-6);
        assert!((fixed_to_f32(0)).abs() < 1e-6);
        #[cfg(all(not(target_os = "android"), target_os = "macos"))]
        {
            assert_eq!(f32_to_fixed(1.0), 65536);
            assert_eq!(f32_to_fixed(-2.5), -163840);
            assert_eq!(gl_get_param_count(0x0BA6), 16);
        }
    }
}
