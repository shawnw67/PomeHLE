//! Portable Metal-to-OpenGL rendering backend for the ARM64 host.
//!
//! Android has no Metal framework, so Unity's Metal-only iOS builds need a
//! software shim: this module implements the subset of the Metal object model
//! that the runtime uses (device/queue/buffers/textures/pipelines/encoders)
//! on top of OpenGL ES 3.0 (Android) or OpenGL 3.3 core (used to exercise the
//! same code path on macOS during development).
//!
//! Shaders are translated from the MSL subset emitted by HLSLcc to GLSL by
//! `arm64_msl`. Draws execute immediately: vertex/index data is read from the
//! guest shadow buffers at draw time, uniforms are uploaded from the guest's
//! constant buffers, and the drawable texture is read back to RGBA pixels on
//! command-buffer commit.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;

use crate::arm64_metal::{compressed_block_geometry, region_upload_len, MetalReply};
use crate::arm64_metal_common::{
    dispatch_attachment, dispatch_blend_state, dispatch_depth_desc, dispatch_pipeline_desc,
    dispatch_render_pass_desc, dispatch_stencil_desc, dispatch_tex_desc, dispatch_vertex_attr_desc,
    dispatch_vertex_desc, dispatch_vertex_layout_desc, is_metal_layer_selector, AttachmentData,
    BlendState, DepthDesc, DrawableData, LayerData, PipelineDescData, RenderPassData, StencilDesc,
    TexDesc, VertexAttrDesc, VertexDescData, VertexLayoutDesc,
};
use crate::arm64_msl::{translate_msl_library, Dialect, Scalar, TranslatedStage, Ty};
use crate::mem64::Mem64;
use crate::objc64::Objc64Runtime;

#[cfg(not(target_os = "android"))]
use PomeHLE_gl_bindings::gl33core as gl;
#[cfg(target_os = "android")]
use PomeHLE_gl_bindings::gles30 as gl;

#[cfg(target_os = "android")]
const DIALECT: Dialect = Dialect::Es300;
#[cfg(not(target_os = "android"))]
const DIALECT: Dialect = Dialect::Gl330;

// GL constants (kept local so both bindings modules work unchanged).
const GL_FALSE: u8 = 0;
const GL_DEPTH_TEST: u32 = 0x0B71;
const GL_CULL_FACE: u32 = 0x0B44;
const GL_BLEND: u32 = 0x0BE2;
const GL_SCISSOR_TEST: u32 = 0x0C11;
const GL_POLYGON_OFFSET_FILL: u32 = 0x8037;
const GL_ZERO: u32 = 0;
const GL_ONE: u32 = 1;
const GL_SRC_COLOR: u32 = 0x0300;
const GL_ONE_MINUS_SRC_COLOR: u32 = 0x0301;
const GL_SRC_ALPHA: u32 = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_DST_ALPHA: u32 = 0x0304;
const GL_ONE_MINUS_DST_ALPHA: u32 = 0x0305;
const GL_DST_COLOR: u32 = 0x0306;
const GL_ONE_MINUS_DST_COLOR: u32 = 0x0307;
const GL_SRC_ALPHA_SATURATE: u32 = 0x0308;
const GL_CONSTANT_COLOR: u32 = 0x8001;
const GL_ONE_MINUS_CONSTANT_COLOR: u32 = 0x8002;
const GL_CONSTANT_ALPHA: u32 = 0x8003;
const GL_ONE_MINUS_CONSTANT_ALPHA: u32 = 0x8004;
const GL_FUNC_ADD: u32 = 0x8006;
const GL_MIN: u32 = 0x8007;
const GL_MAX: u32 = 0x8008;
const GL_FUNC_SUBTRACT: u32 = 0x800A;
const GL_FUNC_REVERSE_SUBTRACT: u32 = 0x800B;
const GL_NEVER: u32 = 0x0200;
const GL_LESS: u32 = 0x0201;
const GL_EQUAL: u32 = 0x0202;
const GL_LEQUAL: u32 = 0x0203;
const GL_GREATER: u32 = 0x0204;
const GL_NOTEQUAL: u32 = 0x0205;
const GL_GEQUAL: u32 = 0x0206;
const GL_ALWAYS: u32 = 0x0207;
const GL_CW: u32 = 0x0900;
const GL_CCW: u32 = 0x0901;
const GL_FRONT: u32 = 0x0404;
const GL_BACK: u32 = 0x0405;
const GL_POINTS: u32 = 0;
const GL_LINES: u32 = 1;
const GL_LINE_LOOP: u32 = 2;
const GL_LINE_STRIP: u32 = 3;
const GL_TRIANGLES: u32 = 4;
const GL_TRIANGLE_STRIP: u32 = 5;
const GL_TRIANGLE_FAN: u32 = 6;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const GL_STREAM_DRAW: u32 = 0x88E0;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_CUBE_MAP: u32 = 0x8513;
const GL_TEXTURE_CUBE_MAP_POSITIVE_X: u32 = 0x8515;
const GL_NEAREST: u32 = 0x2600;
const GL_LINEAR: u32 = 0x2601;
const GL_NEAREST_MIPMAP_NEAREST: u32 = 0x2700;
const GL_LINEAR_MIPMAP_NEAREST: u32 = 0x2701;
const GL_NEAREST_MIPMAP_LINEAR: u32 = 0x2702;
const GL_LINEAR_MIPMAP_LINEAR: u32 = 0x2703;
const GL_TEXTURE_MAX_LEVEL: u32 = 0x813D;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_TEXTURE_WRAP_R: u32 = 0x8072;
const GL_CLAMP_TO_EDGE: u32 = 0x812F;
const GL_REPEAT: u32 = 0x2901;
const GL_MIRRORED_REPEAT: u32 = 0x8370;
const GL_TEXTURE0: u32 = 0x84C0;
const GL_RGBA: u32 = 0x1908;
const GL_RED: u32 = 0x1903;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNSIGNED_SHORT: u32 = 0x1403;
const GL_UNSIGNED_INT: u32 = 0x1405;
const GL_FLOAT: u32 = 0x1406;
const GL_HALF_FLOAT: u32 = 0x140B;
const GL_RGBA8: i32 = 0x8058;
const GL_RGBA16F: i32 = 0x881A;
const GL_R8: i32 = 0x8229;
const GL_DEPTH_COMPONENT16: u32 = 0x81A5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_DEPTH_BUFFER_BIT: u32 = 0x0100;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_DEPTH_ATTACHMENT: u32 = 0x8D00;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_UNPACK_ALIGNMENT: u32 = 0x0CF5;
const GL_PACK_ALIGNMENT: u32 = 0x0D05;
const GL_PROGRAM_POINT_SIZE: u32 = 0x8642;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_INFO_LOG_LENGTH: u32 = 0x8B84;
const GL_UNSIGNED_INT_2_10_10_10_REV: u32 = 0x8368;

const HANDLE_BASE: u64 = 0x50_0000_0000;
const SHADOW_BASE: u64 = 0xa_0000_0000;

#[derive(Clone, Debug, Default)]
struct BufferData {
    guest_ptr: u64,
    length: usize,
    /// Inline storage for buffers created from guest bytes on the stack.
    inline: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
struct TextureData {
    width: u32,
    height: u32,
    depth: u32,
    mip_levels: u32,
    array_length: u32,
    sample_count: u32,
    pixel_format: u32,
    texture_type: u32,
    storage_mode: u32,
    usage: u32,
    gl_tex: u32,
    gl_fbo: u32,
    max_alloc_level: u32,
}

impl TextureData {
    fn from_desc(d: &TexDesc) -> Self {
        Self {
            width: d.width.max(1),
            height: d.height.max(1),
            depth: d.depth.max(1),
            mip_levels: d.mip_levels.max(1),
            array_length: d.array_length.max(1),
            sample_count: d.sample_count.max(1),
            pixel_format: d.pixel_format,
            texture_type: d.texture_type,
            storage_mode: d.storage_mode,
            usage: d.usage,
            gl_tex: 0,
            gl_fbo: 0,
            max_alloc_level: 0,
        }
    }
}

#[derive(Clone, Debug)]
struct SamplerDesc {
    min_filter: u32,
    mag_filter: u32,
    mip_filter: u32,
    s_address: u32,
    t_address: u32,
    r_address: u32,
    max_anisotropy: u32,
    compare_func: u32,
    gl_sampler: u32,
}

impl SamplerDesc {
    fn new() -> Self {
        Self {
            min_filter: 1,
            mag_filter: 1,
            mip_filter: 1,
            s_address: 1,
            t_address: 1,
            r_address: 1,
            max_anisotropy: 1,
            compare_func: 0,
            gl_sampler: 0,
        }
    }
}

#[derive(Clone, Debug)]
struct CommandBufferData {
    presents: Vec<u64>,
    completed: Vec<u64>,
}

impl CommandBufferData {
    fn new() -> Self {
        Self {
            presents: Vec::new(),
            completed: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct UniformLeaf {
    loc: i32,
    offset: usize,
    ty: Ty,
    count: usize,
    array_stride: usize,
}

#[derive(Clone, Debug)]
struct UniformUpload {
    binding: u32,
    leaves: Vec<UniformLeaf>,
}

#[derive(Clone, Debug)]
struct VertexAttrBinding {
    location: u32,
    format: u32,
    offset: u32,
    buffer_index: u32,
}

#[derive(Clone, Debug)]
struct PipelineState {
    program: u32,
    vertex: TranslatedStage,
    fragment: TranslatedStage,
    attrs: Vec<VertexAttrBinding>,
    layouts: HashMap<u32, VertexLayoutDesc>,
    vertex_uniforms: Vec<UniformUpload>,
    fragment_uniforms: Vec<UniformUpload>,
    blend: BlendState,
    depth_format: u32,
    stencil_format: u32,
}

#[derive(Clone, Debug)]
struct EncoderData {
    command_buffer: u64,
    target_tex: u64,
    target_w: u32,
    target_h: u32,
    has_depth: bool,
    pipeline: u64,
    depth_state: u64,
    vb_binds: [(u64, u64); 16],
    fb_binds: [(u64, u64); 16],
    vt_textures: [u64; 16],
    ft_textures: [u64; 16],
    vt_samplers: [u64; 16],
    ft_samplers: [u64; 16],
    viewport: [f64; 6],
    viewport_set: bool,
    scissor_set: bool,
    scissor: [i32; 4],
    cull_mode: u32,
    winding: u32,
    depth_bias: [f32; 3],
    blend_color: [f32; 4],
    stencil_ref: u32,
    triangle_fill: u32,
}

impl EncoderData {
    fn new(command_buffer: u64, target_tex: u64, w: u32, h: u32) -> Self {
        Self {
            command_buffer,
            target_tex,
            target_w: w,
            target_h: h,
            has_depth: false,
            pipeline: 0,
            depth_state: 0,
            vb_binds: [(0, 0); 16],
            fb_binds: [(0, 0); 16],
            vt_textures: [0; 16],
            ft_textures: [0; 16],
            vt_samplers: [0; 16],
            ft_samplers: [0; 16],
            viewport: [0.0, 0.0, w as f64, h as f64, 0.0, 1.0],
            viewport_set: false,
            scissor_set: false,
            scissor: [0, 0, 0, 0],
            cull_mode: 0,
            winding: 0,
            depth_bias: [0.0; 3],
            blend_color: [0.0; 4],
            stencil_ref: 0,
            triangle_fill: 0,
        }
    }
}

#[derive(Clone, Debug)]
struct LibraryData {
    functions: Vec<(String, TranslatedStage)>,
}

#[derive(Clone, Debug)]
struct FunctionData {
    stage: TranslatedStage,
    name: String,
}

enum Obj {
    Class { name: String },
    Unknown,
    Device,
    CommandQueue,
    CommandBuffer(CommandBufferData),
    Buffer(BufferData),
    Texture(TextureData),
    TexDesc(TexDesc),
    Library(LibraryData),
    Function(FunctionData),
    CompileOptions,
    RenderPipelineDesc(PipelineDescData),
    RenderPipeline(PipelineState),
    PipelineColorAttachment(BlendState),
    DepthStencilDesc(DepthDesc),
    DepthStencilState(DepthDesc),
    StencilDesc(StencilDesc),
    SamplerDesc(SamplerDesc),
    SamplerState(SamplerDesc),
    RenderPassDesc(RenderPassData),
    Attachment(AttachmentData),
    ObjectArray(Vec<u64>),
    VertexDesc(VertexDescData),
    VertexAttrDesc(VertexAttrDesc),
    VertexLayoutDesc(VertexLayoutDesc),
    Layer(LayerData),
    Drawable(DrawableData),
    Encoder(EncoderData),
}

pub struct HostMetal {
    enabled: bool,
    trace: bool,
    textrace: bool,
    draw_trace: bool,
    frame_trace: bool,
    dump_shaders: bool,
    objects: HashMap<u64, Obj>,
    classes: HashMap<String, u64>,
    host_objects: HashSet<u64>,
    alias: HashMap<u64, u64>,
    next_handle: u64,
    shadow_next: u64,
    shadow_free: Vec<(u64, u64)>,
    latest_frame: Option<(usize, usize, Vec<u8>)>,
    /// When set, drawable presents expose their GL texture directly instead
    /// of reading the whole frame back to CPU memory (Android direct present).
    direct_present: bool,
    latest_present_texture: Option<(usize, usize, u32)>,
    completed_block_queue: Vec<u64>,
    default_vao: u32,
    stream_vbo: u32,
    stream_ebo: u32,
    buffer_refs: HashMap<u64, u32>,
    released_buffers: Vec<u64>,
    device_token: u64,
    frame_draws: u64,
    frame_no: u64,
    shader_counter: u32,
    draw_log_budget: u32,
    vp_trace: bool,
    vp_seen: HashSet<String>,
    vert_dump_times: Vec<f64>,
    vert_dump_start: Option<std::time::Instant>,
    vert_dump_frame: Option<u64>,
    vert_dump_idx: usize,
    vert_dump_count: u32,
    vert_dump_quad_draw: i64,
    vert_dump_quad_idx: u32,
    draw_prim_hint: u64,
    vert_dump_quads2: Vec<i64>,
    texdump_draws2: Vec<i64>,
    texdump_pending: Vec<u64>,
    texwatch_sigs: HashMap<u64, u64>,
    pix_probes: Vec<(i32, i32)>,
    tgt_trace: bool,
    tgt_draws: HashMap<(u32, u32, bool), u32>,
    tgt_sig: String,
    screen_tex: u64,
    unknown_selectors: HashSet<String>,
    warned_formats: HashSet<u32>,
    warned_vertex_formats: HashSet<u32>,
    deferred_uploads: Vec<(u64, u32, u32, Region, Vec<u8>, usize)>,
}

impl HostMetal {
    pub fn new() -> Self {
        let trace = std::env::var("POMEHLE_ARM64_METAL_TRACE").as_deref() == Ok("1");
        let textrace = std::env::var("POMEHLE_ARM64_MTL_TEXTRACE").as_deref() == Ok("1");
        let draw_trace = std::env::var("POMEHLE_ARM64_METAL_DRAW_TRACE").as_deref() == Ok("1");
        let frame_trace = std::env::var("POMEHLE_ARM64_METAL_FRAMES").as_deref() == Ok("1");
        let dump_shaders = std::env::var("POMEHLE_ARM64_GLES_DUMP_SHADERS").as_deref() == Ok("1");
        let vp_trace = std::env::var("POMEHLE_ARM64_GLES_VP_TRACE").as_deref() == Ok("1");
        let tgt_trace = std::env::var("POMEHLE_ARM64_GLES_TGT_TRACE").as_deref() == Ok("1");
        let vert_dump_times: Vec<f64> = std::env::var("POMEHLE_ARM64_MTL_VERTDUMP")
            .ok()
            .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect())
            .unwrap_or_default();
        let vert_dump_quad_draw: i64 = std::env::var("POMEHLE_ARM64_MTL_VERTDUMP_QUADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(-1);
        let vert_dump_quad_idx: u32 = std::env::var("POMEHLE_ARM64_MTL_VERTDUMP_QUADS_IDX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let vert_dump_quads2: Vec<i64> = std::env::var("POMEHLE_ARM64_MTL_VERTDUMP_QUADS2")
            .ok()
            .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect())
            .unwrap_or_default();
        let texdump_draws2: Vec<i64> = std::env::var("POMEHLE_ARM64_MTL_TEXDUMP2")
            .ok()
            .map(|v| v.split(',').filter_map(|s| s.trim().parse().ok()).collect())
            .unwrap_or_default();
        let pix_probes: Vec<(i32, i32)> = std::env::var("POMEHLE_ARM64_MTL_PIXPROBE")
            .ok()
            .map(|v| {
                v.split(';')
                    .filter_map(|p| {
                        let mut it = p.split(',');
                        Some((
                            it.next()?.trim().parse().ok()?,
                            it.next()?.trim().parse().ok()?,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            enabled: std::env::var("POMEHLE_ARM64_HOST_METAL").as_deref() != Ok("0"),
            trace,
            textrace,
            draw_trace,
            frame_trace,
            dump_shaders,
            objects: HashMap::new(),
            classes: HashMap::new(),
            host_objects: HashSet::new(),
            alias: HashMap::new(),
            next_handle: 1,
            shadow_next: SHADOW_BASE,
            shadow_free: Vec::new(),
            latest_frame: None,
            direct_present: false,
            latest_present_texture: None,
            completed_block_queue: Vec::new(),
            default_vao: 0,
            stream_vbo: 0,
            stream_ebo: 0,
            buffer_refs: HashMap::new(),
            released_buffers: Vec::new(),
            device_token: 0,
            frame_draws: 0,
            frame_no: 0,
            shader_counter: 0,
            draw_log_budget: 40,
            vp_trace,
            vp_seen: HashSet::new(),
            vert_dump_times,
            vert_dump_start: None,
            vert_dump_frame: None,
            vert_dump_idx: 0,
            vert_dump_count: 0,
            vert_dump_quad_draw,
            vert_dump_quad_idx,
            draw_prim_hint: 3,
            vert_dump_quads2,
            texdump_draws2,
            texdump_pending: Vec::new(),
            texwatch_sigs: HashMap::new(),
            pix_probes,
            tgt_trace,
            tgt_draws: HashMap::new(),
            tgt_sig: String::new(),
            screen_tex: 0,
            unknown_selectors: HashSet::new(),
            warned_formats: HashSet::new(),
            warned_vertex_formats: HashSet::new(),
            deferred_uploads: Vec::new(),
        }
    }

    fn alloc_token(&mut self) -> u64 {
        let id = self.next_handle;
        self.next_handle += 1;
        let token = HANDLE_BASE + id * 16;
        self.host_objects.insert(token);
        token
    }

    fn new_obj(&mut self, obj: Obj) -> u64 {
        let token = self.alloc_token();
        self.objects.insert(token, obj);
        token
    }

    fn obj_kind_name(&self, token: u64) -> &'static str {
        match self.objects.get(&token) {
            Some(Obj::Class { .. }) => "Class",
            Some(Obj::Unknown) => "Unknown",
            Some(Obj::Device) => "Device",
            Some(Obj::CommandQueue) => "CommandQueue",
            Some(Obj::CommandBuffer(_)) => "CommandBuffer",
            Some(Obj::Buffer(_)) => "Buffer",
            Some(Obj::Texture(_)) => "Texture",
            Some(Obj::TexDesc(_)) => "TexDesc",
            Some(Obj::Library(_)) => "Library",
            Some(Obj::Function(_)) => "Function",
            Some(Obj::CompileOptions) => "CompileOptions",
            Some(Obj::RenderPipelineDesc(_)) => "PipelineDesc",
            Some(Obj::RenderPipeline(_)) => "Pipeline",
            Some(Obj::PipelineColorAttachment(_)) => "PipelineColorAttachment",
            Some(Obj::DepthStencilDesc(_)) | Some(Obj::DepthStencilState(_)) => "DepthStencil",
            Some(Obj::StencilDesc(_)) => "StencilDesc",
            Some(Obj::SamplerDesc(_)) | Some(Obj::SamplerState(_)) => "Sampler",
            Some(Obj::RenderPassDesc(_)) => "RenderPassDesc",
            Some(Obj::Attachment(_)) => "Attachment",
            Some(Obj::ObjectArray(_)) => "ObjectArray",
            Some(Obj::VertexDesc(_)) => "VertexDesc",
            Some(Obj::VertexAttrDesc(_)) => "VertexAttrDesc",
            Some(Obj::VertexLayoutDesc(_)) => "VertexLayoutDesc",
            Some(Obj::Layer(_)) => "Layer",
            Some(Obj::Drawable(_)) => "Drawable",
            Some(Obj::Encoder(_)) => "Encoder",
            None => "missing",
        }
    }

    fn allocate_instance(&mut self, class_name: &str) -> Option<u64> {
        let obj = match class_name {
            "MTLRenderPassDescriptor" => {
                let mut colors = Vec::new();
                for i in 0..8u8 {
                    let att = self.new_obj(Obj::Attachment(AttachmentData {
                        kind: 0,
                        clear_color: [0.0, 0.0, 0.0, 1.0],
                        ..Default::default()
                    }));
                    colors.push(att);
                }
                let color_array = self.new_obj(Obj::ObjectArray(colors));
                let depth = self.new_obj(Obj::Attachment(AttachmentData {
                    kind: 1,
                    clear_depth: 1.0,
                    ..Default::default()
                }));
                let stencil = self.new_obj(Obj::Attachment(AttachmentData {
                    kind: 2,
                    ..Default::default()
                }));
                Obj::RenderPassDesc(RenderPassData {
                    color_array,
                    depth_attachment: depth,
                    stencil_attachment: stencil,
                })
            }
            "MTLRenderPassColorAttachmentDescriptor" => Obj::Attachment(AttachmentData {
                kind: 0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            }),
            "MTLRenderPassDepthAttachmentDescriptor" => Obj::Attachment(AttachmentData {
                kind: 1,
                clear_depth: 1.0,
                ..Default::default()
            }),
            "MTLRenderPassStencilAttachmentDescriptor" => {
                Obj::Attachment(AttachmentData::default())
            }
            "MTLRenderPipelineDescriptor" => {
                let mut colors = Vec::new();
                for _ in 0..8 {
                    let att = self.new_obj(Obj::PipelineColorAttachment(BlendState {
                        write_mask: 0xf,
                        ..Default::default()
                    }));
                    colors.push(att);
                }
                let color_array = self.new_obj(Obj::ObjectArray(colors));
                Obj::RenderPipelineDesc(PipelineDescData {
                    color_array,
                    sample_count: 1,
                    ..Default::default()
                })
            }
            "MTLRenderPipelineColorAttachmentDescriptor" => {
                Obj::PipelineColorAttachment(BlendState {
                    write_mask: 0xf,
                    ..Default::default()
                })
            }
            "MTLTextureDescriptor" => Obj::TexDesc(TexDesc::new()),
            "MTLSamplerDescriptor" => Obj::SamplerDesc(SamplerDesc::new()),
            "MTLDepthStencilDescriptor" => Obj::DepthStencilDesc(DepthDesc::default()),
            "MTLStencilDescriptor" => Obj::StencilDesc(StencilDesc::default()),
            "MTLVertexDescriptor" => {
                let attributes = self.new_obj(Obj::ObjectArray(Vec::new()));
                let layouts = self.new_obj(Obj::ObjectArray(Vec::new()));
                Obj::VertexDesc(VertexDescData {
                    attributes,
                    layouts,
                })
            }
            "MTLVertexAttributeDescriptor" => Obj::VertexAttrDesc(VertexAttrDesc::default()),
            "MTLVertexBufferLayoutDescriptor" => Obj::VertexLayoutDesc(VertexLayoutDesc {
                stride: 0,
                step_function: 1,
                step_rate: 1,
            }),
            "MTLCompileOptions" => Obj::CompileOptions,
            "CAMetalLayer" => Obj::Layer(LayerData {
                pixel_format: 80,
                ..Default::default()
            }),
            _ => Obj::Unknown,
        };
        Some(self.new_obj(obj))
    }

    pub fn resolve_class(&mut self, name: &str) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let metal_family =
            name.starts_with("MTL") || name == "CAMetalLayer" || name == "CAMetalDrawable";
        if !metal_family {
            return None;
        }
        if let Some(&token) = self.classes.get(name) {
            return Some(token);
        }
        let token = self.new_obj(Obj::Class {
            name: name.to_string(),
        });
        self.classes.insert(name.to_string(), token);
        if self.trace {
            log!("[metal-gles] resolve class {name} -> {token:#x}");
        }
        Some(token)
    }

    pub fn create_default_device(&mut self) -> u64 {
        if !self.enabled {
            return 0;
        }
        if self.device_token != 0 {
            return self.device_token;
        }
        let token = self.new_obj(Obj::Device);
        self.device_token = token;
        token
    }

    pub fn alloc_host_class(&mut self, class: u64, _init: bool) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let name = match self.objects.get(&class) {
            Some(Obj::Class { name }) => name.clone(),
            _ => return None,
        };
        let token = self.allocate_instance(&name);
        if self.trace {
            log!("[metal-gles] alloc {name} -> {token:?}");
        }
        Some(token.unwrap_or(0))
    }

    pub fn is_host_receiver(&self, receiver: u64) -> bool {
        self.enabled
            && (self.host_objects.contains(&receiver) || self.alias.contains_key(&receiver))
    }

    pub fn system_framework_is_hosted(&self, path: &str) -> bool {
        self.enabled
            && (path.starts_with("/System/Library/Frameworks/") || path.starts_with("/usr/lib/"))
    }

    pub fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
        self.latest_frame.clone()
    }

    pub fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
        self.latest_frame
            .as_ref()
            .map(|(w, h, pixels)| (*w, *h, pixels.as_slice()))
    }

    pub fn set_direct_present(&mut self, on: bool) {
        self.direct_present = on;
    }

    pub fn frame_texture(&self) -> Option<(usize, usize, u32)> {
        if self.direct_present {
            self.latest_present_texture
        } else {
            None
        }
    }

    pub fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
        self.latest_frame.take()
    }

    pub fn take_completed_blocks(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.completed_block_queue)
    }

    fn alloc_shadow(&mut self, mem: &mut Mem64, len: usize) -> Result<u64, String> {
        let size = ((len.max(1) + 4095) / 4096 * 4096) as u64;
        if let Some(index) = self
            .shadow_free
            .iter()
            .position(|&(_, available)| available >= size)
        {
            let (base, available) = self.shadow_free.remove(index);
            if available > size {
                self.shadow_free.push((base + size, available - size));
            }
            mem.fill_pattern(base, &[0], size)
                .ok_or_else(|| "metal-gles shadow recycle: fill failed".to_string())?;
            return Ok(base);
        }
        let base = self.shadow_next;
        mem.map_zeroed_range(base, size)
            .map_err(|e| format!("metal-gles shadow map: {e}"))?;
        self.shadow_next = self.shadow_next.wrapping_add(size);
        Ok(base)
    }

    fn free_shadow(&mut self, ptr: u64, len: usize) {
        if ptr == 0 {
            return;
        }
        let size = ((len.max(1) + 4095) / 4096 * 4096) as u64;
        self.shadow_free.push((ptr, size));
    }

    fn guest_string(&self, objc: &mut Objc64Runtime, mem: &mut Mem64, ptr: u64) -> String {
        if ptr == 0 {
            return String::new();
        }
        match objc.read_string_object(mem, ptr) {
            Ok(Some(text)) => text,
            _ => String::new(),
        }
    }

    fn read_buffer_bytes(
        &self,
        token: u64,
        offset: u64,
        len: usize,
        mem: &Mem64,
    ) -> Option<Vec<u8>> {
        let Obj::Buffer(data) = self.objects.get(&token)? else {
            return None;
        };
        if let Some(inline) = &data.inline {
            let start = offset as usize;
            if start >= inline.len() {
                return None;
            }
            let n = len.min(inline.len() - start);
            let mut out = inline[start..start + n].to_vec();
            if out.len() < len {
                out.resize(len, 0);
            }
            return Some(out);
        }
        let start = offset as usize;
        if data.guest_ptr == 0 || start >= data.length {
            return None;
        }
        let n = len.min(data.length - start);
        let mut out = mem.read_bytes(data.guest_ptr + offset, n)?;
        if out.len() < len {
            out.resize(len, 0);
        }
        Some(out)
    }

    fn create_internal_buffer(&mut self, bytes: Vec<u8>) -> u64 {
        let len = bytes.len();
        self.new_obj(Obj::Buffer(BufferData {
            guest_ptr: 0,
            length: len,
            inline: Some(bytes),
        }))
    }

    pub unsafe fn try_dispatch(
        &mut self,
        objc: &mut Objc64Runtime,
        mem: &mut Mem64,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
        stack_sp: u64,
    ) -> Option<Result<MetalReply, String>> {
        if !self.enabled {
            return None;
        }
        let mut actual = receiver;
        if !self.host_objects.contains(&receiver) {
            // Guest-side CAMetalLayer (usually a CAEAGLLayer reused by Unity).
            let class_name = objc.object_class(receiver).map(|s| s.to_string());
            let address_name = objc.class_name_for_address(receiver).map(|s| s.to_string());
            let mut adopted = false;
            if class_name.as_deref() == Some("CAEAGLLayer") && is_metal_layer_selector(selector) {
                if let Some(layer) = self.allocate_instance("CAMetalLayer") {
                    self.alias.insert(receiver, layer);
                    self.host_objects.insert(receiver);
                    actual = layer;
                    adopted = true;
                }
            }
            if !adopted && class_name.is_none() {
                if let Some(name) = address_name {
                    if let Some(cls) = self.resolve_class(&name) {
                        actual = cls;
                    }
                }
            }
        }
        if let Some(&target) = self.alias.get(&actual) {
            actual = target;
        }
        if !self.host_objects.contains(&actual) {
            return None;
        }
        if self.trace {
            let kind = self.obj_kind_name(actual);
            log!(
                "[metal-gles] {actual:#x} ({kind}) {selector} args={:x?} v0={:#x} v1={:#x}",
                &args[..args.len().min(6)],
                vectors[0][0],
                vectors[1][0]
            );
        }
        Some(self.dispatch_host(objc, mem, actual, selector, args, vectors, stack_sp))
    }

    unsafe fn dispatch_host(
        &mut self,
        objc: &mut Objc64Runtime,
        mem: &mut Mem64,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
        stack_sp: u64,
    ) -> Result<MetalReply, String> {
        let reply = |x0: u64| -> Result<MetalReply, String> {
            Ok(MetalReply {
                x0,
                ..Default::default()
            })
        };
        let a0 = args.first().copied().unwrap_or(0);
        let a1 = args.get(1).copied().unwrap_or(0);
        let a2 = args.get(2).copied().unwrap_or(0);
        let a3 = args.get(3).copied().unwrap_or(0);
        let a4 = args.get(4).copied().unwrap_or(0);
        let a5 = args.get(5).copied().unwrap_or(0);

        // ---- object lifetime / generic NSObject selectors ----
        match selector {
            "retain" => {
                if matches!(self.objects.get(&receiver), Some(Obj::Buffer(_))) {
                    if let Some(pos) = self.released_buffers.iter().position(|b| *b == receiver) {
                        self.released_buffers.remove(pos);
                        self.buffer_refs.insert(receiver, 1);
                    } else {
                        *self.buffer_refs.entry(receiver).or_insert(1) += 1;
                    }
                }
                return reply(receiver);
            }
            "release" => {
                if matches!(self.objects.get(&receiver), Some(Obj::Buffer(_))) {
                    let count = *self.buffer_refs.get(&receiver).unwrap_or(&1);
                    if count > 1 {
                        self.buffer_refs.insert(receiver, count - 1);
                    } else if count > 0 {
                        self.buffer_refs.insert(receiver, 0);
                        if !self.released_buffers.contains(&receiver) {
                            self.released_buffers.push(receiver);
                        }
                    }
                }
                return reply(0);
            }
            "autorelease" => return reply(receiver),
            "conformsToProtocol:" => return reply(1),
            "setLabel:"
            | "pushDebugGroup:"
            | "popDebugGroup"
            | "popDebugGroup:"
            | "setName:"
            | "setPreprocessorMacros:"
            | "setFastMathEnabled:" => return reply(0),
            "label" | "description" | "localizedDescription" => return reply(0),
            _ => {}
        }

        // Class-level methods.
        if let Some(Obj::Class { name }) = self.objects.get(&receiver) {
            let name = name.clone();
            match selector {
                "alloc" | "new" => {
                    let token = self.allocate_instance(&name).unwrap_or(0);
                    return reply(token);
                }
                "layer" => {
                    let token = self.allocate_instance("CAMetalLayer").unwrap_or(0);
                    return reply(token);
                }
                "vertexDescriptor" => {
                    let token = self.allocate_instance("MTLVertexDescriptor").unwrap_or(0);
                    return reply(token);
                }
                "texture2DDescriptorWithPixelFormat:width:height:mipmapped:" => {
                    let w = a1 as u32;
                    let h = a2 as u32;
                    let mips = if a3 != 0 {
                        32 - (w.max(h).max(1)).leading_zeros() + 1
                    } else {
                        1
                    };
                    let token = self.new_obj(Obj::TexDesc(TexDesc {
                        width: w,
                        height: h,
                        mip_levels: mips,
                        pixel_format: a0 as u32,
                        ..TexDesc::new()
                    }));
                    return reply(token);
                }
                "init" => return reply(receiver),
                "initialize" => return reply(0),
                "allocWithZone:" => {
                    let token = self.allocate_instance(&name).unwrap_or(0);
                    return reply(token);
                }
                _ => {
                    if !self
                        .unknown_selectors
                        .contains(&format!("class:{name}:{selector}"))
                    {
                        self.unknown_selectors
                            .insert(format!("class:{name}:{selector}"));
                        log!("[metal-gles] unimplemented class selector +[{name} {selector}]");
                    }
                    return reply(0);
                }
            }
        }

        if matches!(self.objects.get(&receiver), Some(Obj::Unknown) | None) {
            if selector == "init" {
                return reply(receiver);
            }
            if selector == "release" || selector == "retain" || selector == "autorelease" {
                return reply(if selector == "release" { 0 } else { receiver });
            }
            if selector == "conformsToProtocol:" {
                return reply(1);
            }
            // Unknown objects behave like nil as far as optional features go.
            if selector.starts_with("set")
                || selector.starts_with("add")
                || selector == "endEncoding"
            {
                return reply(0);
            }
            if !self
                .unknown_selectors
                .contains(&format!("unknown:{selector}"))
            {
                self.unknown_selectors.insert(format!("unknown:{selector}"));
                log!("[metal-gles] message {selector} to unimplemented object {receiver:#x}");
            }
            return reply(0);
        }

        // `alloc` on a Class handled above; `init` on freshly allocated
        // objects.
        if selector == "init" {
            return reply(receiver);
        }
        if selector == "new" {
            return reply(receiver);
        }

        // ---- Device ----
        if matches!(self.objects.get(&receiver), Some(Obj::Device)) {
            match selector {
                "newCommandQueue" | "newCommandQueueWithMaxCommandBufferCount:" => {
                    let token = self.new_obj(Obj::CommandQueue);
                    return reply(token);
                }
                "newBufferWithLength:options:" => {
                    let length = a0 as usize;
                    let guest = self.alloc_shadow(mem, length)?;
                    let token = self.new_obj(Obj::Buffer(BufferData {
                        guest_ptr: guest,
                        length,
                        inline: None,
                    }));
                    self.buffer_refs.insert(token, 1);
                    if self.trace {
                        log!("[metal-gles] newBufferWithLength {length} -> {token:#x} shadow {guest:#x}");
                    }
                    return reply(token);
                }
                "newBufferWithBytes:length:options:" => {
                    let length = a1 as usize;
                    let bytes = mem.read_bytes(a0, length).unwrap_or_default();
                    let guest = self.alloc_shadow(mem, length)?;
                    if bytes.len() >= length {
                        let _ = mem.write_bytes(guest, &bytes[..length]);
                    }
                    let token = self.new_obj(Obj::Buffer(BufferData {
                        guest_ptr: guest,
                        length,
                        inline: None,
                    }));
                    self.buffer_refs.insert(token, 1);
                    return reply(token);
                }
                "newTextureWithDescriptor:" => {
                    let desc = match self.objects.get(&a0) {
                        Some(Obj::TexDesc(d)) => d.clone(),
                        _ => return Err("newTextureWithDescriptor: bad descriptor".into()),
                    };
                    let token = self.new_obj(Obj::Texture(TextureData::from_desc(&desc)));
                    if self.textrace {
                        log!(
                            "[textrace] new {token:#x} {}x{} fmt={} mips={} array={} samples={}",
                            desc.width,
                            desc.height,
                            desc.pixel_format,
                            desc.mip_levels,
                            desc.array_length,
                            desc.sample_count
                        );
                    }
                    if self.trace || self.draw_trace {
                        log!(
                            "[metal-gles] newTexture {token:#x} {}x{} fmt={} mips={} array={} samples={}",
                            desc.width, desc.height, desc.pixel_format, desc.mip_levels, desc.array_length, desc.sample_count
                        );
                    }
                    return reply(token);
                }
                "newSamplerStateWithDescriptor:" => {
                    let desc = match self.objects.get(&a0) {
                        Some(Obj::SamplerDesc(d)) => d.clone(),
                        _ => return Err("newSamplerState: bad descriptor".into()),
                    };
                    let token = self.new_obj(Obj::SamplerState(desc));
                    return reply(token);
                }
                "newDepthStencilStateWithDescriptor:" => {
                    let desc = match self.objects.get(&a0) {
                        Some(Obj::DepthStencilDesc(d)) => d.clone(),
                        _ => DepthDesc::default(),
                    };
                    let token = self.new_obj(Obj::DepthStencilState(desc));
                    return reply(token);
                }
                "newLibraryWithSource:options:error:" => {
                    let source = self.guest_string(objc, mem, a0);
                    return self.create_library(&source);
                }
                "newRenderPipelineStateWithDescriptor:error:" => {
                    let state = self.create_pipeline(a0)?;
                    return reply(state);
                }
                "newRenderPipelineStateWithDescriptor:options:reflection:error:" => {
                    let state = self.create_pipeline(a0)?;
                    if a2 != 0 {
                        let _ = mem.write_bytes(a2, &0u64.to_le_bytes());
                    }
                    return reply(state);
                }
                "newLibraryWithData:error:" => {
                    log!("[metal-gles] newLibraryWithData unsupported");
                    return reply(0);
                }
                "supportsTextureSampleCount:" => {
                    return reply(if a0 <= 1 { 1 } else { 0 });
                }
                "supportsFeatureSet:" => return reply(0),
                "supportsFamily:" => return reply(0),
                "supportsCounterSampling:" => return reply(0),
                "maxBufferLength" => return reply(1u64 << 30),
                "maxThreadgroupMemoryLength" => return reply(16384),
                "recommendedMaxWorkingSetSize" => return reply(512u64 << 20),
                "areProgrammableSamplePositionsSupported" => return reply(0),
                "maxThreadsPerThreadgroup" => {
                    let mut bytes = Vec::with_capacity(24);
                    for v in [1024u64, 1024, 1024] {
                        bytes.extend_from_slice(&v.to_le_bytes());
                    }
                    return Ok(MetalReply {
                        sret: Some(bytes),
                        ..Default::default()
                    });
                }
                "name" => {
                    let text = "PomeHLE GLES3";
                    if let Ok(s) = objc.alloc_string(mem, text) {
                        return reply(s);
                    }
                    return reply(0);
                }
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- CommandQueue ----
        if matches!(self.objects.get(&receiver), Some(Obj::CommandQueue)) {
            match selector {
                "commandBuffer" => {
                    let token = self.new_obj(Obj::CommandBuffer(CommandBufferData::new()));
                    return reply(token);
                }
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- CommandBuffer ----
        if matches!(self.objects.get(&receiver), Some(Obj::CommandBuffer(_))) {
            match selector {
                "presentDrawable:"
                | "presentDrawable:atTime:"
                | "presentDrawable:afterMinimumDuration:" => {
                    if let Some(Obj::CommandBuffer(cb)) = self.objects.get_mut(&receiver) {
                        if a0 != 0 {
                            cb.presents.push(a0);
                        }
                    }
                    return reply(0);
                }
                "addCompletedHandler:" => {
                    if let Some(Obj::CommandBuffer(cb)) = self.objects.get_mut(&receiver) {
                        if a0 != 0 {
                            cb.completed.push(a0);
                        }
                    }
                    return reply(0);
                }
                "addScheduledHandler:" => return reply(0),
                "commit" => {
                    self.commit_command_buffer(receiver)?;
                    return reply(0);
                }
                "waitUntilCompleted" | "waitUntilScheduled" => return reply(0),
                "renderCommandEncoderWithDescriptor:" => {
                    return self.create_render_encoder(mem, receiver, a0);
                }
                "blitCommandEncoder" => {
                    let token = self.new_obj(Obj::Encoder(EncoderData::new(receiver, 0, 0, 0)));
                    return reply(token);
                }
                "status" => return reply(1),
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- Layer / Drawable ----
        if matches!(self.objects.get(&receiver), Some(Obj::Layer(_))) {
            return self.dispatch_layer(objc, mem, receiver, selector, args, vectors);
        }
        if let Some(Obj::Drawable(d)) = self.objects.get(&receiver) {
            match selector {
                "texture" => return reply(d.texture),
                "label" => return reply(0),
                "addPresentedHandler:" => return reply(0),
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- Descriptor setters/getters and simple property getters ----
        if let Some(reply) = self.dispatch_descriptor(receiver, selector, args, vectors, mem)? {
            return Ok(reply);
        }

        // ---- Buffer ----
        if matches!(self.objects.get(&receiver), Some(Obj::Buffer(_))) {
            match selector {
                "contents" => {
                    if let Some(Obj::Buffer(b)) = self.objects.get(&receiver) {
                        return reply(b.guest_ptr);
                    }
                }
                "length" => {
                    if let Some(Obj::Buffer(b)) = self.objects.get(&receiver) {
                        return reply(b.length as u64);
                    }
                }
                "didModifyRange:" => return reply(0),
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- Texture ----
        if matches!(self.objects.get(&receiver), Some(Obj::Texture(_))) {
            return self.dispatch_texture(mem, receiver, selector, args, stack_sp);
        }

        // ---- Library / Function ----
        if matches!(self.objects.get(&receiver), Some(Obj::Library(_))) {
            match selector {
                "newFunctionWithName:" => {
                    let name = self.guest_string(objc, mem, a0);
                    let stage = match self.objects.get(&receiver) {
                        Some(Obj::Library(lib)) => {
                            match lib.functions.iter().find(|(n, _)| *n == name) {
                                Some((_, stage)) => stage.clone(),
                                None => match lib.functions.first() {
                                    Some((other, stage)) => {
                                        log!(
                                            "[metal-gles] function {name:?} not in library, using {other:?}"
                                        );
                                        stage.clone()
                                    }
                                    None => return reply(0),
                                },
                            }
                        }
                        _ => return reply(0),
                    };
                    let token = self.new_obj(Obj::Function(FunctionData { stage, name }));
                    return reply(token);
                }
                _ => return self.unimplemented(selector, receiver),
            }
        }
        if matches!(self.objects.get(&receiver), Some(Obj::Function(_))) {
            match selector {
                "name" => {
                    if let Some(Obj::Function(f)) = self.objects.get(&receiver) {
                        if let Ok(s) = objc.alloc_string(mem, &f.name) {
                            return reply(s);
                        }
                    }
                    return reply(0);
                }
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- ObjectArray ----
        if matches!(self.objects.get(&receiver), Some(Obj::ObjectArray(_))) {
            match selector {
                "objectAtIndexedSubscript:" => {
                    if let Some(Obj::ObjectArray(items)) = self.objects.get(&receiver) {
                        return reply(items.get(a0 as usize).copied().unwrap_or(0));
                    }
                }
                "setObject:atIndexedSubscript:" => {
                    if let Some(Obj::ObjectArray(items)) = self.objects.get_mut(&receiver) {
                        let index = a1 as usize;
                        if index < 64 {
                            if items.len() <= index {
                                items.resize(index + 1, 0);
                            }
                            items[index] = a0;
                        }
                    }
                    return reply(0);
                }
                "count" => {
                    if let Some(Obj::ObjectArray(items)) = self.objects.get(&receiver) {
                        return reply(items.len() as u64);
                    }
                }
                _ => return self.unimplemented(selector, receiver),
            }
        }

        // ---- Encoder / draw ----
        if matches!(self.objects.get(&receiver), Some(Obj::Encoder(_))) {
            return self.dispatch_encoder(objc, mem, receiver, selector, args, vectors, stack_sp);
        }

        self.unimplemented(selector, receiver)
    }

    fn unimplemented(&mut self, selector: &str, receiver: u64) -> Result<MetalReply, String> {
        let kind = self.obj_kind_name(receiver);
        let key = format!("{kind}:{selector}");
        if self.unknown_selectors.insert(key) {
            log!("[metal-gles] unimplemented selector {selector} on {kind} ({receiver:#x})");
        }
        Ok(MetalReply::default())
    }

    fn dispatch_descriptor(
        &mut self,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
        _mem: &mut Mem64,
    ) -> Result<Option<MetalReply>, String> {
        let a0 = args.first().copied().unwrap_or(0);
        let scalar = |v: u64| {
            Some(MetalReply {
                x0: v,
                ..Default::default()
            })
        };
        if let Some(obj) = self.objects.get_mut(&receiver) {
            let hit = match obj {
                Obj::TexDesc(d) => dispatch_tex_desc(d, selector, a0),
                Obj::SamplerDesc(s) => match selector {
                    "setMinFilter:" => {
                        s.min_filter = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "minFilter" => scalar(s.min_filter as u64),
                    "setMagFilter:" => {
                        s.mag_filter = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "magFilter" => scalar(s.mag_filter as u64),
                    "setMipFilter:" => {
                        s.mip_filter = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "mipFilter" => scalar(s.mip_filter as u64),
                    "setSAddressMode:" => {
                        s.s_address = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "sAddressMode" => scalar(s.s_address as u64),
                    "setTAddressMode:" => {
                        s.t_address = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "tAddressMode" => scalar(s.t_address as u64),
                    "setRAddressMode:" => {
                        s.r_address = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "rAddressMode" => scalar(s.r_address as u64),
                    "setMaxAnisotropy:" => {
                        s.max_anisotropy = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "setCompareFunction:" => {
                        s.compare_func = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "setLodMinClamp:" | "setLodMaxClamp:" => Some(MetalReply::default()),
                    _ => None,
                },
                Obj::DepthStencilDesc(d) => dispatch_depth_desc(d, selector, a0),
                Obj::StencilDesc(s) => dispatch_stencil_desc(s, selector, a0),
                Obj::Attachment(att) => dispatch_attachment(att, selector, a0, vectors),
                Obj::RenderPassDesc(p) => dispatch_render_pass_desc(p, selector, a0),
                Obj::RenderPipelineDesc(p) => dispatch_pipeline_desc(p, selector, a0),
                Obj::PipelineColorAttachment(b) => dispatch_blend_state(b, selector, a0),
                Obj::VertexDesc(v) => dispatch_vertex_desc(v, selector, a0),
                Obj::VertexAttrDesc(v) => dispatch_vertex_attr_desc(v, selector, a0),
                Obj::VertexLayoutDesc(v) => dispatch_vertex_layout_desc(v, selector, a0),
                Obj::Buffer(_) => match selector {
                    "storageMode" => scalar(0),
                    "setLabel:" => Some(MetalReply::default()),
                    _ => None,
                },
                Obj::Texture(t) => match selector {
                    "width" => scalar(t.width as u64),
                    "height" => scalar(t.height as u64),
                    "depth" => scalar(t.depth as u64),
                    "mipmapLevelCount" => scalar(t.mip_levels as u64),
                    "arrayLength" => scalar(t.array_length as u64),
                    "sampleCount" => scalar(t.sample_count as u64),
                    "pixelFormat" => scalar(t.pixel_format as u64),
                    "textureType" => scalar(t.texture_type as u64),
                    "storageMode" => scalar(t.storage_mode as u64),
                    "usage" => scalar(t.usage as u64),
                    "heap" => scalar(0),
                    "setPurgeableState:" => scalar(a0),
                    "setLabel:" => Some(MetalReply::default()),
                    _ => None,
                },
                _ => None,
            };
            if hit.is_some() {
                return Ok(hit);
            }
        }
        Ok(None)
    }

    fn dispatch_layer(
        &mut self,
        _objc: &mut Objc64Runtime,
        _mem: &mut Mem64,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
    ) -> Result<MetalReply, String> {
        let a0 = args.first().copied().unwrap_or(0);
        let reply = |x0: u64| {
            Ok(MetalReply {
                x0,
                ..Default::default()
            })
        };
        if selector == "nextDrawable" {
            let state = match self.objects.get(&receiver) {
                Some(Obj::Layer(l)) => l.clone(),
                _ => LayerData::default(),
            };
            let width = if state.width != 0 { state.width } else { 480 };
            let height = if state.height != 0 { state.height } else { 320 };
            let format = if state.pixel_format != 0 {
                state.pixel_format
            } else {
                80
            };
            let tex = self.new_obj(Obj::Texture(TextureData {
                width,
                height,
                depth: 1,
                mip_levels: 1,
                array_length: 1,
                sample_count: 1,
                pixel_format: format,
                texture_type: 2,
                storage_mode: 0,
                usage: 5,
                gl_tex: 0,
                gl_fbo: 0,
                max_alloc_level: 0,
            }));
            self.screen_tex = tex;
            let drawable = self.new_obj(Obj::Drawable(DrawableData {
                texture: tex,
                width,
                height,
                pixel_format: format,
            }));
            if let Some(Obj::Layer(l)) = self.objects.get_mut(&receiver) {
                l.current_drawable = drawable;
            }
            if self.trace {
                log!("[metal-gles] nextDrawable {receiver:#x} -> {drawable:#x} tex={tex:#x} {width}x{height} fmt={format}");
            }
            return reply(drawable);
        }
        match selector {
            "setDevice:" => {
                if let Some(Obj::Layer(l)) = self.objects.get_mut(&receiver) {
                    l.device = a0;
                }
                reply(0)
            }
            "device" => {
                let d = match self.objects.get(&receiver) {
                    Some(Obj::Layer(l)) => l.device,
                    _ => 0,
                };
                reply(d)
            }
            "setPixelFormat:" => {
                if let Some(Obj::Layer(l)) = self.objects.get_mut(&receiver) {
                    l.pixel_format = a0 as u32;
                }
                reply(0)
            }
            "pixelFormat" => {
                let v = match self.objects.get(&receiver) {
                    Some(Obj::Layer(l)) => l.pixel_format,
                    _ => 0,
                };
                reply(v as u64)
            }
            "setFramebufferOnly:" => {
                if let Some(Obj::Layer(l)) = self.objects.get_mut(&receiver) {
                    l.framebuffer_only = a0 != 0;
                }
                reply(0)
            }
            "framebufferOnly" => {
                let v = match self.objects.get(&receiver) {
                    Some(Obj::Layer(l)) => l.framebuffer_only,
                    _ => false,
                };
                reply(v as u64)
            }
            "setDrawableSize:" => {
                let w = f64::from_bits(vectors[0][0]).max(1.0) as u32;
                let h = f64::from_bits(vectors[1][0]).max(1.0) as u32;
                if let Some(Obj::Layer(l)) = self.objects.get_mut(&receiver) {
                    l.width = w;
                    l.height = h;
                }
                reply(0)
            }
            "drawableSize" => {
                let (w, h) = match self.objects.get(&receiver) {
                    Some(Obj::Layer(l)) => (l.width, l.height),
                    _ => (0, 0),
                };
                Ok(MetalReply {
                    vectors: [(w as f64).to_bits(), (h as f64).to_bits(), 0, 0],
                    has_vectors: true,
                    ..Default::default()
                })
            }
            "setContentsScale:" | "setRasterizationScale:" => {
                let scale = f64::from_bits(vectors[0][0]);
                if let Some(Obj::Layer(l)) = self.objects.get_mut(&receiver) {
                    l.contents_scale = scale;
                }
                reply(0)
            }
            "contentsScale" => {
                let s = match self.objects.get(&receiver) {
                    Some(Obj::Layer(l)) if l.contents_scale > 0.0 => l.contents_scale,
                    _ => 1.0,
                };
                Ok(MetalReply {
                    vectors: [s.to_bits(), 0, 0, 0],
                    has_vectors: true,
                    ..Default::default()
                })
            }
            "frame" | "bounds" => {
                let (w, h) = match self.objects.get(&receiver) {
                    Some(Obj::Layer(l)) => (l.width as f64, l.height as f64),
                    _ => (0.0, 0.0),
                };
                Ok(MetalReply {
                    vectors: [0, 0, w.to_bits(), h.to_bits()],
                    has_vectors: true,
                    ..Default::default()
                })
            }
            "setFrame:"
            | "setBounds:"
            | "setAllowsNextDrawableTimeout:"
            | "setMaximumDrawableCount:"
            | "setMasksToBounds:"
            | "setContentsGravity:"
            | "setNeedsDisplay"
            | "display"
            | "setNeedsLayout" => reply(0),
            _ => self.unimplemented(selector, receiver),
        }
    }

    fn create_library(&mut self, source: &str) -> Result<MetalReply, String> {
        let idx = self.shader_counter;
        self.shader_counter += 1;
        if self.dump_shaders || self.trace {
            let dir = if cfg!(target_os = "android") {
                crate::paths::user_data_base_path().join("pme_shaders")
            } else {
                std::path::PathBuf::from("/tmp/pme_shaders")
            };
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join(format!("shader-{idx}.msl")), source);
        }
        let functions = match translate_msl_library(source, DIALECT) {
            Ok(functions) => functions,
            Err(err) => {
                let msg = format!(
                    "MSL→GLSL translation failed (shader {idx}): {err}\n---MSL---\n{}",
                    &source[..source.len().min(4000)]
                );
                self.dump_shader_failure(idx, source, "", &err);
                return Err(msg);
            }
        };
        for (name, stage) in &functions {
            if self.trace || self.dump_shaders {
                log!(
                    "[metal-gles] translated shader {idx} {name}: vertex={} attrs={} varyings={} textures={} samplers={} outputs={} glsl={} bytes warnings={:?}",
                    stage.is_vertex,
                    stage.attributes.len(),
                    stage.varyings.len(),
                    stage.textures.len(),
                    stage.samplers.len(),
                    stage.outputs.len(),
                    stage.glsl.len(),
                    stage.warnings
                );
            }
            if self.dump_shaders || self.trace {
                let dir = if cfg!(target_os = "android") {
                    crate::paths::user_data_base_path().join("pme_shaders")
                } else {
                    std::path::PathBuf::from("/tmp/pme_shaders")
                };
                let ext = if stage.is_vertex { "vert" } else { "frag" };
                let _ = std::fs::write(
                    dir.join(format!("shader-{idx}-{name}.{ext}.glsl")),
                    &stage.glsl,
                );
            }
        }
        let token = self.new_obj(Obj::Library(LibraryData { functions }));
        Ok(MetalReply {
            x0: token,
            ..Default::default()
        })
    }

    fn dump_shader_failure(&self, idx: u32, source: &str, glsl: &str, err: &str) {
        let dir = if cfg!(target_os = "android") {
            crate::paths::user_data_base_path().join("pme_shader_fail")
        } else {
            std::path::PathBuf::from("/tmp/pme_shader_fail")
        };
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(format!("shader-{idx}.msl")), source);
        let _ = std::fs::write(dir.join(format!("shader-{idx}.glsl")), glsl);
        let _ = std::fs::write(dir.join(format!("shader-{idx}.err.txt")), err);
    }

    fn create_pipeline(&mut self, desc_token: u64) -> Result<u64, String> {
        let desc = match self.objects.get(&desc_token) {
            Some(Obj::RenderPipelineDesc(d)) => d.clone(),
            _ => return Err("pipeline descriptor missing".into()),
        };
        let vertex_stage = match self.objects.get(&desc.vertex_fn) {
            Some(Obj::Function(f)) => f.stage.clone(),
            _ => return Err("pipeline vertex function missing".into()),
        };
        let fragment_stage = match self.objects.get(&desc.fragment_fn) {
            Some(Obj::Function(f)) => f.stage.clone(),
            _ => return Err("pipeline fragment function missing".into()),
        };
        let program = unsafe { compile_program(&vertex_stage.glsl, &fragment_stage.glsl) }
            .map_err(|err| {
                self.dump_shader_failure(
                    self.shader_counter,
                    "",
                    &format!(
                        "// VERTEX\n{}\n// FRAGMENT\n{}",
                        vertex_stage.glsl, fragment_stage.glsl
                    ),
                    &err,
                );
                format!("GLSL program link failed: {err}")
            })?;

        // Texture sampler uniforms: bind sampler2D uniform to texture unit =
        // binding index.
        unsafe {
            gl::UseProgram(program);
            for stage in [&vertex_stage, &fragment_stage] {
                for tex in &stage.textures {
                    let name = CString::new(tex.name.as_str()).unwrap_or_default();
                    let loc = gl::GetUniformLocation(program, name.as_ptr());
                    if loc >= 0 {
                        gl::Uniform1i(loc, tex.index as i32);
                    }
                }
            }
        }

        // Vertex descriptor attributes/layouts.
        let mut attrs = Vec::new();
        let mut layouts = HashMap::new();
        if desc.vertex_desc != 0 {
            if let Some(Obj::VertexDesc(vd)) = self.objects.get(&desc.vertex_desc) {
                let vd = vd.clone();
                if let Some(Obj::ObjectArray(items)) = self.objects.get(&vd.attributes) {
                    for (index, &tok) in items.iter().enumerate() {
                        if tok == 0 {
                            continue;
                        }
                        if let Some(Obj::VertexAttrDesc(a)) = self.objects.get(&tok) {
                            if a.format != 0 {
                                attrs.push(VertexAttrBinding {
                                    location: index as u32,
                                    format: a.format,
                                    offset: a.offset,
                                    buffer_index: a.buffer_index,
                                });
                            }
                        }
                    }
                }
                if let Some(Obj::ObjectArray(items)) = self.objects.get(&vd.layouts) {
                    for (index, &tok) in items.iter().enumerate() {
                        if tok == 0 {
                            continue;
                        }
                        if let Some(Obj::VertexLayoutDesc(l)) = self.objects.get(&tok) {
                            layouts.insert(index as u32, l.clone());
                        }
                    }
                }
            }
        }

        let vertex_uniforms = unsafe { resolve_uniforms(program, &vertex_stage) };
        let fragment_uniforms = unsafe { resolve_uniforms(program, &fragment_stage) };

        let mut blend = BlendState {
            write_mask: 0xf,
            ..Default::default()
        };
        if let Some(Obj::ObjectArray(items)) = self.objects.get(&desc.color_array) {
            if let Some(&att_tok) = items.first() {
                if let Some(Obj::PipelineColorAttachment(b)) = self.objects.get(&att_tok) {
                    blend = b.clone();
                }
            }
        }
        let diag = if self.trace || self.draw_trace {
            let vu: usize = vertex_uniforms.iter().map(|u| u.leaves.len()).sum();
            let fu: usize = fragment_uniforms.iter().map(|u| u.leaves.len()).sum();
            Some((
                vertex_stage
                    .buffers
                    .iter()
                    .map(|b| b.binding)
                    .collect::<Vec<_>>(),
                fragment_stage
                    .buffers
                    .iter()
                    .map(|b| b.binding)
                    .collect::<Vec<_>>(),
                vu,
                fu,
                attrs
                    .iter()
                    .map(|a| (a.location, a.format, a.offset, a.buffer_index))
                    .collect::<Vec<_>>(),
            ))
        } else {
            None
        };
        let state = PipelineState {
            program,
            vertex: vertex_stage,
            fragment: fragment_stage,
            attrs,
            layouts,
            vertex_uniforms,
            fragment_uniforms,
            blend,
            depth_format: desc.depth_format,
            stencil_format: desc.stencil_format,
        };
        let token = self.new_obj(Obj::RenderPipeline(state));
        if let Some((vbuf, fbuf, vu, fu, attrs)) = diag {
            log!(
                "[metal-gles] pipeline created {token:#x} program={program} vb_buffers={vbuf:?} fb_buffers={fbuf:?} vuploads={vu} fleaves={fu} attrs={attrs:?}"
            );
        }
        Ok(token)
    }

    fn create_render_encoder(
        &mut self,
        mem: &mut Mem64,
        command_buffer: u64,
        pass_token: u64,
    ) -> Result<MetalReply, String> {
        let pass = match self.objects.get(&pass_token) {
            Some(Obj::RenderPassDesc(p)) => p.clone(),
            _ => return Err("render pass descriptor missing".into()),
        };
        let color_attachment = match self.objects.get(&pass.color_array) {
            Some(Obj::ObjectArray(items)) => items.first().copied().unwrap_or(0),
            _ => 0,
        };
        let att = match self.objects.get(&color_attachment) {
            Some(Obj::Attachment(a)) => a.clone(),
            _ => return Err("render pass has no color attachment".into()),
        };
        let tex_token = att.texture;
        let tex = match self.objects.get(&tex_token) {
            Some(Obj::Texture(t)) => t.clone(),
            _ => return Err("render pass color attachment has no texture".into()),
        };
        let (w, h) = (tex.width.max(1), tex.height.max(1));
        let fbo = self.ensure_fbo(tex_token, att.slice as u32, att.level as u32)?;
        unsafe {
            gl::BindFramebuffer(GL_FRAMEBUFFER, fbo);
            gl::Viewport(0, 0, w as i32, h as i32);
            gl::Disable(GL_SCISSOR_TEST);
            // GL_PROGRAM_POINT_SIZE is desktop-only; GLES always takes the
            // point size from the shader, and glEnable rejects the enum.
            #[cfg(not(target_os = "android"))]
            gl::Enable(GL_PROGRAM_POINT_SIZE);
            if att.load_action == 2 {
                let c = att.clear_color;
                gl::ColorMask(1, 1, 1, 1);
                gl::ClearColor(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32);
                let mut mask = GL_COLOR_BUFFER_BIT;
                let has_depth_attachment = pass.depth_attachment != 0
                    && matches!(self.objects.get(&pass.depth_attachment), Some(Obj::Attachment(d)) if d.texture != 0);
                if has_depth_attachment {
                    gl::DepthMask(1);
                    gl::ClearDepthf(att.clear_depth.max(0.0) as f32);
                    mask |= GL_DEPTH_BUFFER_BIT;
                }
                gl::Clear(mask);
            }
        }
        if self.textrace {
            log!("[textrace] encoder tgt={tex_token:#x} {w}x{h}");
        }
        let enc = EncoderData::new(command_buffer, tex_token, w, h);
        let token = self.new_obj(Obj::Encoder(enc));
        if self.textrace {
            self.texwatch_probe("post-encoder-create");
        }
        let _ = mem;
        Ok(MetalReply {
            x0: token,
            ..Default::default()
        })
    }

    unsafe fn dispatch_texture(
        &mut self,
        mem: &mut Mem64,
        receiver: u64,
        selector: &str,
        args: &[u64],
        stack_sp: u64,
    ) -> Result<MetalReply, String> {
        let a0 = args.first().copied().unwrap_or(0);
        let a1 = args.get(1).copied().unwrap_or(0);
        let a2 = args.get(2).copied().unwrap_or(0);
        let a3 = args.get(3).copied().unwrap_or(0);
        let a4 = args.get(4).copied().unwrap_or(0);
        let a5 = args.get(5).copied().unwrap_or(0);
        let reply = |x0: u64| {
            Ok(MetalReply {
                x0,
                ..Default::default()
            })
        };
        match selector {
            "replaceRegion:mipmapLevel:withBytes:bytesPerRow:" => {
                let region = read_region(mem, a0)?;
                let row = a3 as usize;
                let pf = match self.objects.get(&receiver) {
                    Some(Obj::Texture(t)) => t.pixel_format,
                    _ => 0,
                };
                let len = region_upload_len(pf, region.size, a3, None);
                let pixels = mem
                    .read_bytes(a2, len)
                    .ok_or_else(|| format!("replaceRegion: unreadable {len} bytes at {a2:#x}"))?;
                self.upload_region(receiver, 0, a1 as u32, region, &pixels, row)?;
                return reply(0);
            }
            "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:" => {
                let region = read_region(mem, a0)?;
                let row = a4 as usize;
                let pf = match self.objects.get(&receiver) {
                    Some(Obj::Texture(t)) => t.pixel_format,
                    _ => 0,
                };
                let len = region_upload_len(pf, region.size, a4, Some(a5));
                let pixels = mem.read_bytes(a3, len).ok_or_else(|| {
                    format!("replaceRegion(slice): unreadable {len} bytes at {a3:#x}")
                })?;
                self.upload_region(receiver, a2 as u32, a1 as u32, region, &pixels, row)?;
                return reply(0);
            }
            "getBytes:bytesPerRow:fromRegion:mipmapLevel:" => {
                if self.textrace {
                    log!("[textrace] getBytes tex={receiver:#x} bpr={a1} region={a2:#x}");
                }
                let region = read_region(mem, a2)?;
                let row = a1 as usize;
                let pixels = self.read_texture_region(receiver, region, row)?;
                let _ = mem.write_bytes(a0, &pixels);
                return reply(0);
            }
            "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:" => {
                if self.textrace {
                    log!("[textrace] getBytes(slice) tex={receiver:#x} bpr={a1}");
                }
                let region = read_region(mem, a3)?;
                let row = a1 as usize;
                let pixels = self.read_texture_region(receiver, region, row)?;
                let _ = mem.write_bytes(a0, &pixels);
                return reply(0);
            }
            "setLabel:" => return reply(0),
            "heap" => return reply(0),
            "setPurgeableState:" => return reply(a0),
            _ => {}
        }
        let _ = (a5, stack_sp);
        self.unimplemented(selector, receiver)
    }

    fn get_texture_clone(&self, token: u64) -> Result<TextureData, String> {
        match self.objects.get(&token) {
            Some(Obj::Texture(t)) => Ok(t.clone()),
            _ => Err(format!("texture token {token:#x} missing")),
        }
    }

    fn flush_deferred_uploads(&mut self) {
        if self.deferred_uploads.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.deferred_uploads);
        for (tok, slice, level, region, pixels, bpr) in pending {
            let _ = self.upload_region(tok, slice, level, region, &pixels, bpr);
        }
    }

    fn ensure_texture_gl(&mut self, token: u64) -> Result<u32, String> {
        self.flush_deferred_uploads();
        let mut t = self.get_texture_clone(token)?;
        if t.gl_tex == 0 {
            unsafe {
                create_gl_texture(&mut t)?;
            }
            if let Some(Obj::Texture(slot)) = self.objects.get_mut(&token) {
                *slot = t.clone();
            }
        }
        Ok(t.gl_tex)
    }

    fn ensure_fbo(&mut self, tex_token: u64, slice: u32, level: u32) -> Result<u32, String> {
        let mut t = self.get_texture_clone(tex_token)?;
        if t.gl_tex == 0 {
            unsafe {
                create_gl_texture(&mut t)?;
            }
        }
        if t.gl_fbo == 0 {
            unsafe {
                let mut fbo = 0u32;
                gl::GenFramebuffers(1, &mut fbo);
                t.gl_fbo = fbo;
            }
        }
        unsafe {
            let target = if is_cube_texture(&t) {
                GL_TEXTURE_CUBE_MAP_POSITIVE_X + (slice % 6)
            } else {
                GL_TEXTURE_2D
            };
            gl::BindFramebuffer(GL_FRAMEBUFFER, t.gl_fbo);
            gl::FramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                target,
                t.gl_tex,
                level as i32,
            );
            gl::BindFramebuffer(GL_FRAMEBUFFER, 0);
        }
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t.clone();
        }
        Ok(t.gl_fbo)
    }

    fn upload_region(
        &mut self,
        tex_token: u64,
        slice: u32,
        level: u32,
        region: Region,
        pixels: &[u8],
        bytes_per_row: usize,
    ) -> Result<(), String> {
        let mut t = self.get_texture_clone(tex_token)?;
        if self.textrace && (region.size[0] * region.size[1]) <= 20000 {
            let head: Vec<String> = pixels.iter().take(12).map(|b| format!("{b:02x}")).collect();
            log!(
                "[textrace] upload tex={tex_token:#x} lvl={level} slice={slice} org=({},{}) size=({}x{}) bpr={bytes_per_row} fmt={} bytes={} head={}",
                region.origin[0], region.origin[1], region.size[0], region.size[1], t.pixel_format, pixels.len(), head.join("")
            );
        }
        unsafe {
            if t.gl_tex == 0 && create_gl_texture(&mut t).is_err() {
                // Worker thread without an active EGL context: defer GL texture
                // creation and pixel upload until SDLThread binds/renders it.
                self.deferred_uploads.push((
                    tex_token,
                    slice,
                    level,
                    region,
                    pixels.to_vec(),
                    bytes_per_row,
                ));
                return Ok(());
            }
            let target = if is_cube_texture(&t) {
                GL_TEXTURE_CUBE_MAP
            } else {
                GL_TEXTURE_2D
            };
            let (internal, format, type_) = gl_format_for(t.pixel_format);
            let dst_target = if is_cube_texture(&t) {
                GL_TEXTURE_CUBE_MAP_POSITIVE_X + (slice % 6)
            } else {
                target
            };
            let w = region.size[0].max(1) as usize;
            let h = region.size[1].max(1) as usize;
            if let Some((cinternal, bw, bh, _)) = compressed_gl_format(t.pixel_format) {
                let blocks_w = (w as u64 + bw - 1) / bw;
                let blocks_h = (h as u64 + bh - 1) / bh;
                let needed = bytes_per_row.saturating_mul(blocks_h as usize);
                if pixels.len() < needed {
                    return Err(format!(
                        "compressed upload truncated: have {} need {needed} (fmt {} {}x{} bpr={bytes_per_row})",
                        pixels.len(),
                        t.pixel_format,
                        w,
                        h
                    ));
                }
                let x = region.origin[0];
                let y = region.origin[1];
                let bx = (x / bw) as i32;
                let by = (y / bh) as i32;
                let mut sub_w = blocks_w;
                let mut sub_h = blocks_h;
                if x % bw != 0 || y % bh != 0 {
                    sub_w = (sub_w.saturating_sub(1)).max(1);
                    sub_h = (sub_h.saturating_sub(1)).max(1);
                }
                gl::BindTexture(target, t.gl_tex);
                gl::PixelStorei(GL_UNPACK_ALIGNMENT, 1);
                gl::CompressedTexSubImage2D(
                    dst_target,
                    level as i32,
                    bx,
                    by,
                    sub_w as i32,
                    sub_h as i32,
                    cinternal as u32,
                    needed as i32,
                    pixels.as_ptr() as *const _,
                );
                if self.trace || self.draw_trace {
                    let err = gl::GetError();
                    if err != 0 && self.draw_log_budget > 0 {
                        self.draw_log_budget -= 1;
                        log!(
                            "[metal-gles] compressed upload GL error {err:#x} tex={tex_token:#x} fmt={} lvl={level} slice={slice} org=({x},{y}) size=({w}x{h}) blocks=({blocks_w}x{blocks_h})",
                            t.pixel_format
                        );
                    }
                }
                if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
                    *slot = t;
                }
                return Ok(());
            }
            let (converted, upload_w, upload_h) =
                convert_region(t.pixel_format, w, h, pixels, bytes_per_row)?;
            gl::BindTexture(target, t.gl_tex);
            gl::PixelStorei(GL_UNPACK_ALIGNMENT, 1);
            // Allocate mip levels as needed.
            if level == 0 && t.max_alloc_level == 0 {
                // Base storage allocated at creation (possibly with different
                // placeholder size). Re-specify if it must match the upload.
            }
            let mut l = t.max_alloc_level;
            while l < level {
                l += 1;
                let lw = (t.width >> l).max(1) as i32;
                let lh = (t.height >> l).max(1) as i32;
                gl::TexImage2D(
                    dst_target,
                    l as i32,
                    internal,
                    lw,
                    lh,
                    0,
                    format,
                    type_,
                    std::ptr::null(),
                );
            }
            if level > t.max_alloc_level {
                t.max_alloc_level = level;
            }
            let x = region.origin[0] as i32;
            let y = region.origin[1] as i32;
            gl::TexSubImage2D(
                dst_target,
                level as i32,
                x,
                y,
                upload_w as i32,
                upload_h as i32,
                format,
                type_,
                converted.as_ptr() as *const _,
            );
            if self.textrace
                && t.pixel_format == 70
                && t.width == 256
                && t.height == 16
                && level == 0
            {
                let sigfull = converted.iter().fold(1469598103934665603u64, |h, b| {
                    (h ^ *b as u64).wrapping_mul(1099511628211)
                });
                log!(
                    "[textrace] upload-fullsig tex={tex_token:#x} sig={sigfull:x} bytes={}",
                    converted.len()
                );
            }
            if level == 0 && t.mip_levels > 1 {
                gl::TexParameteri(
                    target,
                    GL_TEXTURE_MIN_FILTER,
                    GL_LINEAR_MIPMAP_LINEAR as i32,
                );
                gl::GenerateMipmap(target);
            }
            if self.trace || self.draw_trace {
                let err = gl::GetError();
                if err != 0 && self.draw_log_budget > 0 {
                    self.draw_log_budget -= 1;
                    log!(
                        "[metal-gles] texture upload GL error {err:#x} tex={tex_token:#x} fmt={} region={:?}",
                        t.pixel_format, region
                    );
                }
            }
        }
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t;
        }
        if self.textrace {
            let tag = format!(
                "post-upload tex={tex_token:#x} lvl={level} org=({},{}) size=({}x{}) fmt={}",
                region.origin[0],
                region.origin[1],
                region.size[0],
                region.size[1],
                match self.objects.get(&tex_token) {
                    Some(Obj::Texture(tt)) => tt.pixel_format,
                    _ => 0,
                }
            );
            self.texwatch_probe(&tag);
        }
        if self.textrace
            && std::env::var("POMEHLE_ARM64_MTL_TEXREADBACK").as_deref() == Ok("1")
            && level == 0
            && slice == 0
            && region.size[0] * region.size[1] <= 4096
            && matches!(self.objects.get(&tex_token), Some(Obj::Texture(tt)) if tt.pixel_format == 70)
        {
            let w0 = region.size[0].max(1);
            let h0 = region.size[1].max(1);
            if let Ok(rb) = self.read_texture_region(
                tex_token,
                Region {
                    origin: [0, 0, 0],
                    size: [w0, h0, 1],
                },
                (w0 * 4) as usize,
            ) {
                let head: Vec<String> = rb.iter().take(12).map(|b| format!("{b:02x}")).collect();
                let sig = rb.iter().fold(1469598103934665603u64, |h, b| {
                    (h ^ *b as u64).wrapping_mul(1099511628211)
                });
                if w0 == 256 && h0 == 16 {
                    self.texwatch_sigs.insert(tex_token, sig);
                }
                log!(
                    "[textrace] readback-after-upload tex={tex_token:#x} sig={sig:x} head={}",
                    head.join("")
                );
            }
        }
        Ok(())
    }

    fn texwatch_probe(&mut self, tag: &str) {
        if std::env::var("POMEHLE_ARM64_MTL_TEXWATCH").as_deref() != Ok("1") {
            return;
        }
        let toks: Vec<u64> = self
            .objects
            .iter()
            .filter_map(|(k, v)| match v {
                Obj::Texture(t) if t.pixel_format == 70 && t.width == 256 && t.height == 16 => {
                    Some(*k)
                }
                _ => None,
            })
            .collect();
        for tok in toks {
            if let Ok(rb) = self.read_texture_region(
                tok,
                Region {
                    origin: [0, 0, 0],
                    size: [16, 1, 1],
                },
                64,
            ) {
                let sig = rb.iter().fold(1469598103934665603u64, |h, b| {
                    (h ^ *b as u64).wrapping_mul(1099511628211)
                });
                if self.texwatch_sigs.get(&tok).copied() != Some(sig) {
                    let rb2 = self
                        .read_texture_region(
                            tok,
                            Region {
                                origin: [0, 0, 0],
                                size: [16, 1, 1],
                            },
                            64,
                        )
                        .unwrap_or_default();
                    let sig2 = rb2.iter().fold(1469598103934665603u64, |h, b| {
                        (h ^ *b as u64).wrapping_mul(1099511628211)
                    });
                    let h1: String = rb.iter().take(8).map(|b| format!("{b:02x}")).collect();
                    let h2: String = rb2.iter().take(8).map(|b| format!("{b:02x}")).collect();
                    log!("[texwatch] {tag} tok={tok:#x} sig={sig:x} sig2={sig2:x} h1={h1} h2={h2} prev={prev:?} frame={f} draws={d}", prev = self.texwatch_sigs.get(&tok).copied(), f = self.frame_no, d = self.frame_draws);
                    self.texwatch_sigs.insert(tok, sig2);
                }
            }
        }
    }

    fn read_texture_region(
        &mut self,
        tex_token: u64,
        region: Region,
        row: usize,
    ) -> Result<Vec<u8>, String> {
        self.read_texture_slice_region(tex_token, 0, 0, region, row)
    }

    fn read_texture_slice_region(
        &mut self,
        tex_token: u64,
        slice: u32,
        level: u32,
        region: Region,
        row: usize,
    ) -> Result<Vec<u8>, String> {
        let mut t = self.get_texture_clone(tex_token)?;
        let w = region.size[0].max(1) as usize;
        let h = region.size[1].max(1) as usize;
        let mut out = vec![0u8; row * h];
        unsafe {
            let (internal, format, type_) = gl_format_for(t.pixel_format);
            if t.gl_tex == 0 {
                create_gl_texture(&mut t)?;
            }
            let use_cube = is_cube_texture(&t);
            let fbo = self.ensure_fbo(tex_token, if use_cube { slice % 6 } else { 0 }, level)?;
            let mut prev_fbo: i32 = 0;
            gl::GetIntegerv(GL_FRAMEBUFFER_BINDING, &mut prev_fbo);
            gl::BindFramebuffer(GL_FRAMEBUFFER, fbo);
            gl::PixelStorei(GL_PACK_ALIGNMENT, 1);
            let ox = region.origin[0] as i32;
            let oy = region.origin[1] as i32;
            if t.pixel_format == 115 {
                // RGBA16Float: prefer a direct half-float readback; drivers
                // that only allow RGBA8 reads fall back to an 8-bit expand.
                while gl::GetError() != 0 {}
                gl::ReadPixels(
                    ox,
                    oy,
                    w as i32,
                    h as i32,
                    GL_RGBA,
                    GL_HALF_FLOAT,
                    out.as_mut_ptr() as *mut _,
                );
                let err = gl::GetError();
                if err != 0 {
                    let mut rgba = vec![0u8; w * h * 4];
                    gl::ReadPixels(
                        ox,
                        oy,
                        w as i32,
                        h as i32,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        rgba.as_mut_ptr() as *mut _,
                    );
                    for (pi, px) in rgba.chunks_exact(4).enumerate() {
                        for c in 0..4 {
                            let hv = f32_to_f16(px[c] as f32 / 255.0);
                            let o = pi * 8 + c * 2;
                            if o + 1 < out.len() {
                                out[o] = hv as u8;
                                out[o + 1] = (hv >> 8) as u8;
                            }
                        }
                    }
                }
            } else if format == GL_RGBA && type_ == GL_UNSIGNED_BYTE {
                gl::ReadPixels(
                    ox,
                    oy,
                    w as i32,
                    h as i32,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    out.as_mut_ptr() as *mut _,
                );
                if t.pixel_format == 80 || t.pixel_format == 81 {
                    for px in out.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                }
            } else if t.pixel_format == 1 {
                // A8 stored expanded as RGBA (0,0,0,a).
                let mut rgba = vec![0u8; w * h * 4];
                gl::ReadPixels(
                    ox,
                    oy,
                    w as i32,
                    h as i32,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    rgba.as_mut_ptr() as *mut _,
                );
                for y in 0..h {
                    for x in 0..w {
                        out[y * row + x] = rgba[(y * w + x) * 4 + 3];
                    }
                }
            } else if t.pixel_format == 20 {
                let mut rgba = vec![0u8; w * h * 4];
                gl::ReadPixels(
                    ox,
                    oy,
                    w as i32,
                    h as i32,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    rgba.as_mut_ptr() as *mut _,
                );
                for y in 0..h {
                    for x in 0..w {
                        out[y * row + x * 2] = rgba[(y * w + x) * 4];
                        out[y * row + x * 2 + 1] = 0;
                    }
                }
            }
            let _ = (internal, slice);
            gl::BindFramebuffer(GL_FRAMEBUFFER, prev_fbo as u32);
        }
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t;
        }
        Ok(out)
    }

    /// `copyFromTexture:...:toBuffer:...` for the GLES backend: read the
    /// selected texture slice from the current GL state and write it into the
    /// guest shadow buffer using the Metal destination row/image strides.
    fn copy_texture_slice_to_guest_buffer(
        &mut self,
        mem: &mut Mem64,
        tex_token: u64,
        slice: u32,
        level: u32,
        origin: [u64; 3],
        size: [u64; 3],
        buffer_token: u64,
        destination_offset: u64,
        destination_bytes_per_row: usize,
        destination_bytes_per_image: usize,
    ) -> Result<(), String> {
        let (guest_ptr, buf_len) = match self.objects.get(&buffer_token) {
            Some(Obj::Buffer(b)) => (b.guest_ptr, b.length),
            _ => return Err(format!("copyFromTexture: buffer {buffer_token:#x} missing")),
        };
        if guest_ptr == 0 {
            return Ok(());
        }
        let pf = match self.objects.get(&tex_token) {
            Some(Obj::Texture(t)) => t.pixel_format,
            _ => return Err(format!("copyFromTexture: texture {tex_token:#x} missing")),
        };
        let region = Region { origin, size };
        let tight_row = (size[0].max(1) as usize)
            * match pf {
                1 => 1usize,
                20 => 2,
                115 => 8,
                _ => 4,
            };
        let data = self.read_texture_slice_region(tex_token, slice, level, region, tight_row)?;
        let h = size[1].max(1) as usize;
        let row = destination_bytes_per_row.max(tight_row);
        let span = row.saturating_mul(h.max(1));
        let base = destination_offset as usize;
        if base + span > buf_len {
            return Err(format!(
                "copyFromTexture: guest buffer overflow buf={buffer_token:#x} off={base} span={span} len={buf_len}"
            ));
        }
        for y in 0..h {
            let src_start = y * tight_row;
            let dst = guest_ptr + (base + y * row) as u64;
            if src_start < data.len() {
                let n = tight_row.min(data.len() - src_start);
                let _ = mem.write_bytes(dst, &data[src_start..src_start + n]);
            }
        }
        let _ = destination_bytes_per_image;
        Ok(())
    }

    unsafe fn dispatch_encoder(
        &mut self,
        objc: &mut Objc64Runtime,
        mem: &mut Mem64,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
        stack_sp: u64,
    ) -> Result<MetalReply, String> {
        let a0 = args.first().copied().unwrap_or(0);
        let a1 = args.get(1).copied().unwrap_or(0);
        let a2 = args.get(2).copied().unwrap_or(0);
        let a3 = args.get(3).copied().unwrap_or(0);
        let a4 = args.get(4).copied().unwrap_or(0);
        let a5 = args.get(5).copied().unwrap_or(0);
        let reply = |x0: u64| {
            Ok(MetalReply {
                x0,
                ..Default::default()
            })
        };
        match selector {
            "setVertexBuffer:offset:atIndex:" | "setVertexBuffer:offset:attributeStride:atIndex:" => {
                let idx = if selector.contains("attributeStride") { a3 } else { a2 } as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        e.vb_binds[idx] = (a0, a1);
                    }
                }
                return reply(0);
            }
            "setFragmentBuffer:offset:atIndex:" | "setFragmentBuffer:offset:attributeStride:atIndex:" => {
                let idx = if selector.contains("attributeStride") { a3 } else { a2 } as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        e.fb_binds[idx] = (a0, a1);
                    }
                }
                return reply(0);
            }
            "setBuffer:offset:atIndex:" | "setBuffer:offset:attributeStride:atIndex:" => {
                let idx = if selector.contains("attributeStride") { a3 } else { a2 } as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        e.vb_binds[idx] = (a0, a1);
                        e.fb_binds[idx] = (a0, a1);
                    }
                }
                return reply(0);
            }
            "setVertexBufferOffset:atIndex:" | "setVertexBufferOffset:attributeStride:atIndex:" => {
                let idx = if selector.contains("attributeStride") { a2 } else { a1 } as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        e.vb_binds[idx].1 = a0;
                    }
                }
                return reply(0);
            }
            "setFragmentBufferOffset:atIndex:" | "setFragmentBufferOffset:attributeStride:atIndex:" => {
                let idx = if selector.contains("attributeStride") { a2 } else { a1 } as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        e.fb_binds[idx].1 = a0;
                    }
                }
                return reply(0);
            }
            "setVertexBytes:length:atIndex:" | "setFragmentBytes:length:atIndex:" | "setBytes:length:atIndex:" => {
                let len = a1 as usize;
                let bytes = mem
                    .read_bytes(a0, len)
                    .ok_or_else(|| format!("{selector}: unreadable {len} bytes at {a0:#x}"))?;
                let token = self.create_internal_buffer(bytes);
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    let idx = a2 as usize;
                    if idx < 16 {
                        if selector.starts_with("setVertex") {
                            e.vb_binds[idx] = (token, 0);
                        } else if selector.starts_with("setFragment") {
                            e.fb_binds[idx] = (token, 0);
                        } else {
                            e.vb_binds[idx] = (token, 0);
                            e.fb_binds[idx] = (token, 0);
                        }
                    }
                }
                return reply(0);
            }
            "setVertexTexture:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if (a1 as usize) < 16 { e.vt_textures[a1 as usize] = a0; }
                }
                return reply(0);
            }
            "setFragmentTexture:atIndex:" | "setTexture:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if (a1 as usize) < 16 {
                        e.ft_textures[a1 as usize] = a0;
                        if selector == "setTexture:atIndex:" {
                            e.vt_textures[a1 as usize] = a0;
                        }
                    }
                }
                return reply(0);
            }
            "setVertexTextures:withRange:" | "setFragmentTextures:withRange:" | "setTextures:withRange:" => {
                let loc = a1 as usize;
                let count = a2 as usize;
                let raw = mem.read_bytes(a0, count * 8).unwrap_or_default();
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    for i in 0..count.min(16) {
                        let dst = loc + i;
                        if dst >= 16 || raw.len() < (i + 1) * 8 {
                            break;
                        }
                        let value = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
                        if selector.starts_with("setVertex") {
                            e.vt_textures[dst] = value;
                        } else if selector.starts_with("setFragment") {
                            e.ft_textures[dst] = value;
                        } else {
                            e.vt_textures[dst] = value;
                            e.ft_textures[dst] = value;
                        }
                    }
                }
                return reply(0);
            }
            "setVertexSamplerState:atIndex:" | "setFragmentSamplerState:atIndex:" | "setSamplerState:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    let idx = a1 as usize;
                    if idx < 16 {
                        if selector.starts_with("setVertex") {
                            e.vt_samplers[idx] = a0;
                        } else if selector.starts_with("setFragment") {
                            e.ft_samplers[idx] = a0;
                        } else {
                            e.vt_samplers[idx] = a0;
                            e.ft_samplers[idx] = a0;
                        }
                    }
                }
                return reply(0);
            }
            "setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:"
            | "setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:"
            | "setSamplerState:lodMinClamp:lodMaxClamp:atIndex:"
            | "setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:lodMaxClamp:"
            | "setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:lodMaxClamp:"
            | "setSamplerState:lodMinClamp:lodMaxClamp:atIndex:lodMaxClamp:" => {
                let idx = a1 as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        if selector.starts_with("setVertex") {
                            e.vt_samplers[idx] = a0;
                        } else if selector.starts_with("setFragment") {
                            e.ft_samplers[idx] = a0;
                        } else {
                            e.vt_samplers[idx] = a0;
                            e.ft_samplers[idx] = a0;
                        }
                    }
                }
                return reply(0);
            }
            "setVertexSamplerStates:withRange:" | "setFragmentSamplerStates:withRange:" | "setSamplerStates:withRange:" => {
                let loc = a1 as usize;
                let count = a2 as usize;
                let raw = mem.read_bytes(a0, count * 8).unwrap_or_default();
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    for i in 0..count.min(16) {
                        let dst = loc + i;
                        if dst >= 16 || raw.len() < (i + 1) * 8 {
                            break;
                        }
                        let value = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
                        if selector.starts_with("setVertex") {
                            e.vt_samplers[dst] = value;
                        } else if selector.starts_with("setFragment") {
                            e.ft_samplers[dst] = value;
                        } else {
                            e.vt_samplers[dst] = value;
                            e.ft_samplers[dst] = value;
                        }
                    }
                }
                return reply(0);
            }
            "setRenderPipelineState:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.pipeline = a0;
                }
                return reply(0);
            }
            "setDepthStencilState:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.depth_state = a0;
                }
                return reply(0);
            }
            "setStencilReferenceValue:" | "setStencilFrontReferenceValue:backReferenceValue:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.stencil_ref = a0 as u32;
                }
                return reply(0);
            }
            "setCullMode:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.cull_mode = a0 as u32;
                }
                return reply(0);
            }
            "setFrontFacingWinding:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.winding = a0 as u32;
                }
                return reply(0);
            }
            "setTriangleFillMode:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.triangle_fill = a0 as u32;
                }
                return reply(0);
            }
            "setDepthBias:slopeScale:clamp:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.depth_bias = [
                        f32::from_bits(vectors[0][0] as u32),
                        f32::from_bits(vectors[1][0] as u32),
                        f32::from_bits(vectors[2][0] as u32),
                    ];
                }
                return reply(0);
            }
            "setBlendColorRed:green:blue:alpha:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.blend_color = [
                        f32::from_bits(vectors[0][0] as u32),
                        f32::from_bits(vectors[1][0] as u32),
                        f32::from_bits(vectors[2][0] as u32),
                        f32::from_bits(vectors[3][0] as u32),
                    ];
                }
                return reply(0);
            }
            "setViewport:" => {
                let mut viewport = [
                    f64::from_bits(vectors[0][0]),
                    f64::from_bits(vectors[1][0]),
                    f64::from_bits(vectors[2][0]),
                    f64::from_bits(vectors[3][0]),
                    f64::from_bits(vectors[4][0]),
                    f64::from_bits(vectors[5][0]),
                ];
                if self.draw_trace && self.frame_draws <= 2 {
                    log!("[metal-gles] setViewport a0={a0:#x} vectors={:?} parsed={viewport:?}", &vectors[..6]);
                }
                if a0 != 0 {
                    if let Some(bytes) = mem.read_bytes(a0, 48) {
                        if bytes.len() == 48 {
                            let mut from_mem = [0.0f64; 6];
                            for (i, slot) in from_mem.iter_mut().enumerate() {
                                *slot = f64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
                            }
                            if from_mem[2].is_finite()
                                && from_mem[3].is_finite()
                                && from_mem[2] > 0.0
                                && from_mem[3] > 0.0
                            {
                                viewport = from_mem;
                            }
                        }
                    }
                }
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.viewport = viewport;
                    e.viewport_set = true;
                }
                return reply(0);
            }
            "setScissorRect:" => {
                let bytes = mem.read_bytes(a0, 32).unwrap_or_default();
                if bytes.len() == 32 {
                    let rect = [
                        u64::from_le_bytes(bytes[0..8].try_into().unwrap()) as i32,
                        u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as i32,
                        u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as i32,
                        u64::from_le_bytes(bytes[24..32].try_into().unwrap()) as i32,
                    ];
                    if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                        e.scissor = rect;
                        e.scissor_set = true;
                    }
                }
                return reply(0);
            }
            "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:"
            | "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:baseVertex:baseInstance:" => {
                self.frame_draws += 1;
                let stack_args = if selector.contains("baseVertex") { stack_sp } else { 0 };
                self.draw_indexed(mem, receiver, args, stack_args)?;
                return reply(0);
            }
            "drawPrimitives:vertexStart:vertexCount:"
            | "drawPrimitives:vertexStart:vertexCount:instanceCount:" => {
                self.frame_draws += 1;
                let primitive = a0;
                let vertex_start = a1;
                let vertex_count = a2;
                let instance_count = if selector.contains("instanceCount") {
                    a3.max(1)
                } else {
                    1
                };
                if vertex_count > 0 {
                    let mut idx_bytes = Vec::with_capacity(vertex_count as usize * 4);
                    for i in 0..vertex_count {
                        let v = (vertex_start + i) as u32;
                        idx_bytes.extend_from_slice(&v.to_le_bytes());
                    }
                    let tok = self.create_internal_buffer(idx_bytes);
                    let draw_args = [
                        primitive,
                        vertex_count,
                        1u64,
                        tok,
                        0u64,
                        instance_count,
                    ];
                    let res = self.draw_indexed(mem, receiver, &draw_args, 0);
                    self.objects.remove(&tok);
                    res?;
                }
                return reply(0);
            }
            "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:" => {
                let source_origin_ptr = a3;
                let source_size_ptr = a4;
                let to_buffer = a5;
                let origin_bytes = if source_origin_ptr != 0 {
                    mem.read_bytes(source_origin_ptr, 24).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let size_bytes = if source_size_ptr != 0 {
                    mem.read_bytes(source_size_ptr, 24).unwrap_or_default()
                } else {
                    Vec::new()
                };
                if origin_bytes.len() != 24 || size_bytes.len() != 24 {
                    return Err(format!(
                        "copyFromTexture: unreadable MTLOrigin/MTLSize at {source_origin_ptr:#x}/{source_size_ptr:#x}"
                    ));
                }
                let mut source_origin = [0u64; 3];
                let mut source_size = [0u64; 3];
                for i in 0..3 {
                    source_origin[i] =
                        u64::from_le_bytes(origin_bytes[i * 8..i * 8 + 8].try_into().unwrap());
                    source_size[i] =
                        u64::from_le_bytes(size_bytes[i * 8..i * 8 + 8].try_into().unwrap());
                }
                let stack_bytes = mem
                    .read_bytes(stack_sp, 24)
                    .ok_or_else(|| format!("copyFromTexture: unreadable stack args at {stack_sp:#x}"))?;
                let mut stack_words = [0u64; 3];
                for i in 0..3 {
                    stack_words[i] =
                        u64::from_le_bytes(stack_bytes[i * 8..i * 8 + 8].try_into().unwrap());
                }
                if self.trace || self.draw_trace {
                    log!(
                        "[metal-gles] copyFromTexture tex={a0:#x} slice={a1} level={a2} origin={source_origin:?} size={source_size:?} buf={to_buffer:#x} off={} bpr={} bpi={}",
                        stack_words[0], stack_words[1], stack_words[2]
                    );
                }
                self.copy_texture_slice_to_guest_buffer(
                    mem,
                    a0,
                    a1 as u32,
                    a2 as u32,
                    source_origin,
                    source_size,
                    to_buffer,
                    stack_words[0],
                    stack_words[1] as usize,
                    stack_words[2] as usize,
                )?;
                return reply(0);
            }
            "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:" => {
                let source_buffer = a0;
                let source_offset = a1;
                let bpr = a2 as usize;
                let source_size_ptr = a4;
                let to_texture = a5;
                let size_bytes = mem
                    .read_bytes(source_size_ptr, 24)
                    .ok_or_else(|| format!("blit copy: unreadable MTLSize at {source_size_ptr:#x}"))?;
                let mut source_size = [0u64; 3];
                for i in 0..3 {
                    source_size[i] = u64::from_le_bytes(size_bytes[i * 8..i * 8 + 8].try_into().unwrap());
                }
                let stack_bytes = mem
                    .read_bytes(stack_sp, 32)
                    .ok_or_else(|| format!("blit copy: unreadable stack args at {stack_sp:#x}"))?;
                let mut stack_words = [0u64; 4];
                for i in 0..4 {
                    stack_words[i] = u64::from_le_bytes(stack_bytes[i * 8..i * 8 + 8].try_into().unwrap());
                }
                let dest_slice = stack_words[0] as u32;
                let dest_level = stack_words[1] as u32;
                let dest_origin_ptr = stack_words[2];
                let mut origin = [0u64; 3];
                if dest_origin_ptr != 0 {
                    if let Some(ob) = mem.read_bytes(dest_origin_ptr, 24) {
                        if ob.len() == 24 {
                            for i in 0..3 {
                                origin[i] = u64::from_le_bytes(ob[i * 8..i * 8 + 8].try_into().unwrap());
                            }
                        }
                    }
                }
                let width = source_size[0] as usize;
                let height = source_size[1] as usize;
                let bytes_len = bpr.saturating_mul(height).max(1);
                let pixels = self
                    .read_buffer_bytes(source_buffer, source_offset, bytes_len, mem)
                    .ok_or_else(|| format!("blit copy: unreadable source buffer {source_buffer:#x} off={source_offset} len={bytes_len}"))?;
                if self.trace || self.draw_trace {
                    log!(
                        "[metal-gles] blit copy buf={source_buffer:#x} off={source_offset:#x} bpr={bpr} size={source_size:?} tex={to_texture:#x} slice={dest_slice} level={dest_level} origin={origin:?}"
                    );
                }
                let region = Region {
                    origin,
                    size: [width as u64, height as u64, 1],
                };
                self.upload_region(to_texture, dest_slice, dest_level, region, &pixels, bpr)?;
                return reply(0);
            }
            "endEncoding" => { if self.textrace { log!("[textrace] endEncoding enc={receiver:#x}"); } return reply(0); }
            "setDepthClipMode:" | "setDepthClipMode" => return reply(0),
            "setRenderPipelineState" => return reply(0),
            _ => {}
        }
        let _ = objc;
        self.unimplemented(selector, receiver)
    }
}

// ---------------------------------------------------------------------------
// Helpers

#[derive(Clone, Copy, Debug)]
struct Region {
    origin: [u64; 3],
    size: [u64; 3],
}

fn read_region(mem: &Mem64, ptr: u64) -> Result<Region, String> {
    let bytes = mem
        .read_bytes(ptr, 48)
        .ok_or_else(|| format!("could not read MTLRegion at {ptr:#x}"))?;
    let mut origin = [0u64; 3];
    let mut size = [0u64; 3];
    for i in 0..3 {
        origin[i] = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
        size[i] = u64::from_le_bytes(bytes[24 + i * 8..32 + i * 8].try_into().unwrap());
    }
    Ok(Region { origin, size })
}

unsafe fn create_gl_texture(t: &mut TextureData) -> Result<(), String> {
    if t.gl_tex != 0 {
        return Ok(());
    }
    let mut tex = 0u32;
    gl::GenTextures(1, &mut tex);
    if tex == 0 {
        return Err("glGenTextures failed".into());
    }
    let target = if is_cube_texture(t) {
        GL_TEXTURE_CUBE_MAP
    } else {
        GL_TEXTURE_2D
    };
    gl::BindTexture(target, tex);
    gl::TexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR as i32);
    gl::TexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR as i32);
    gl::TexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE as i32);
    gl::TexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE as i32);
    gl::TexParameteri(target, GL_TEXTURE_WRAP_R, GL_CLAMP_TO_EDGE as i32);
    gl::PixelStorei(GL_UNPACK_ALIGNMENT, 1);
    let w = t.width.max(1) as i32;
    let h = t.height.max(1) as i32;
    let mips = t.mip_levels.max(1);
    gl::TexParameteri(target, GL_TEXTURE_MAX_LEVEL, (mips - 1) as i32);
    let mut lw = w;
    let mut lh = h;
    if let Some((internal, bw, bh, bpb)) = compressed_gl_format(t.pixel_format) {
        for level in 0..mips {
            let blocks_w = ((lw.max(1) as u64) + bw - 1) / bw;
            let blocks_h = ((lh.max(1) as u64) + bh - 1) / bh;
            let image_size = (blocks_w * blocks_h * bpb) as i32;
            if target == GL_TEXTURE_CUBE_MAP {
                for face in 0..6u32 {
                    gl::CompressedTexImage2D(
                        GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
                        level as i32,
                        internal as u32,
                        lw,
                        lh,
                        0,
                        image_size,
                        std::ptr::null(),
                    );
                }
            } else {
                gl::CompressedTexImage2D(
                    target,
                    level as i32,
                    internal as u32,
                    lw,
                    lh,
                    0,
                    image_size,
                    std::ptr::null(),
                );
            }
            lw = (lw >> 1).max(1);
            lh = (lh >> 1).max(1);
        }
    } else {
        let (internal, format, type_) = gl_format_for(t.pixel_format);
        for level in 0..mips {
            if target == GL_TEXTURE_CUBE_MAP {
                for face in 0..6u32 {
                    gl::TexImage2D(
                        GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
                        level as i32,
                        internal,
                        lw,
                        lh,
                        0,
                        format,
                        type_,
                        std::ptr::null(),
                    );
                }
            } else {
                gl::TexImage2D(
                    target,
                    level as i32,
                    internal,
                    lw,
                    lh,
                    0,
                    format,
                    type_,
                    std::ptr::null(),
                );
            }
            lw = (lw >> 1).max(1);
            lh = (lh >> 1).max(1);
        }
    }
    t.gl_tex = tex;
    t.max_alloc_level = mips - 1;
    let err = gl::GetError();
    if err != 0 {
        log!(
            "[metal-gles] create_gl_texture error {err:#x} fmt={} {}x{} mips={mips}",
            t.pixel_format,
            w,
            h
        );
    }
    Ok(())
}

fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 0x1f {
        return sign | 0x7c00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let mant = (frac | 0x0080_0000) >> (1 - half_exp + 13);
        return sign | (mant as u16);
    }
    sign | ((half_exp as u16) << 10) | ((frac >> 13) as u16)
}

fn is_cube_texture(t: &TextureData) -> bool {
    // 3 was historically treated as cube by this backend (old Unity builds);
    // modern Metal uses 5 for MTLTextureTypeCube.
    t.texture_type == 3 || t.texture_type == 5
}

/// Compressed Metal formats mapped to GLES3 compressed internal formats.
/// Returns (internal format, block width, block height, bytes per block).
fn compressed_gl_format(pixel_format: u32) -> Option<(i32, u64, u64, u64)> {
    let (bw, bh, bpb) = compressed_block_geometry(pixel_format)?;
    let internal = match pixel_format {
        // ETC2 / EAC
        170 => 0x9274,
        171 => 0x9275,
        172 => 0x9276,
        173 => 0x9277,
        174 | 180 => 0x9278,
        175 | 181 => 0x9279,
        176 => 0x9270,
        177 => 0x9271,
        178 => 0x9272,
        179 => 0x9273,
        // ASTC sRGB (186..199), LDR (204..217), HDR (222..235). GLES has no
        // separate HDR ASTC internal format; decode as LDR RGBA.
        186..=199 => 0x93D0 + (pixel_format - 186) as i32,
        204..=217 => 0x93B0 + (pixel_format - 204) as i32,
        222..=235 => 0x93B0 + (pixel_format - 222) as i32,
        _ => return None,
    };
    Some((internal, bw, bh, bpb))
}

/// Returns (internal format for allocation, upload format, upload type).
fn gl_format_for(pixel_format: u32) -> (i32, u32, u32) {
    match pixel_format {
        1 => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE), // A8 expanded to RGBA
        10 => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE), // R8 expanded to RGBA
        // R16Unorm has no guaranteed GLES 3.0 sized format (R16 needs
        // EXT_texture_norm16, which many Android drivers lack). Expand to
        // RGBA8, preserving Metal's (r, 0, 0, 1) sample result.
        20 => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE),
        30 => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE), // RG8 approximated
        70 | 71 | 80 | 81 => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE),
        90 => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE),
        115 => (GL_RGBA16F, GL_RGBA, GL_HALF_FLOAT),
        _ => (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE),
    }
}

fn convert_region(
    pixel_format: u32,
    width: usize,
    height: usize,
    src: &[u8],
    src_stride: usize,
) -> Result<(Vec<u8>, usize, usize), String> {
    let bpp: usize = match pixel_format {
        1 | 10 => 1,
        20 => 2,
        115 => 8,
        _ => 4,
    };
    let needed = if height > 0 {
        src_stride.saturating_mul(height - 1) + width * bpp
    } else {
        0
    };
    if src.len() < needed {
        return Err(format!(
            "texture upload truncated: have {} need {needed} (fmt {pixel_format} {width}x{height} stride {src_stride})",
            src.len()
        ));
    }
    let mut out = Vec::with_capacity(width * height * bpp);
    match pixel_format {
        1 => {
            // A8 -> RGBA (0,0,0,a)
            for y in 0..height {
                let row = &src[y * src_stride..y * src_stride + width];
                for &a in row {
                    out.extend_from_slice(&[0, 0, 0, a]);
                }
            }
            Ok((out, width, height))
        }
        10 => {
            // R8 -> RGBA (r,r,r,255) so shaders using any component see it;
            // Metal R8 returns (r,0,0,1) but font masks in Unity sample A8,
            // only R8 height maps read .r. Keep (r,0,0,1) semantics.
            for y in 0..height {
                let row = &src[y * src_stride..y * src_stride + width];
                for &r in row {
                    out.extend_from_slice(&[r, 0, 0, 255]);
                }
            }
            Ok((out, width, height))
        }
        20 => {
            // R16Unorm -> RGBA8 (high byte is the 8-bit unorm value).
            for y in 0..height {
                let row = &src[y * src_stride..y * src_stride + width * 2];
                for px in row.chunks_exact(2) {
                    out.extend_from_slice(&[px[1], 0, 0, 255]);
                }
            }
            Ok((out, width, height))
        }
        80 | 81 => {
            // BGRA -> RGBA
            for y in 0..height {
                let row = &src[y * src_stride..y * src_stride + width * 4];
                for px in row.chunks_exact(4) {
                    out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            }
            Ok((out, width, height))
        }
        _ => {
            // RGBA8 / RGBA16Float and unknown formats passed through.
            let row_bytes = width * bpp;
            if src_stride == row_bytes {
                return Ok((src[..row_bytes * height].to_vec(), width, height));
            }
            for y in 0..height {
                let row = &src[y * src_stride..y * src_stride + row_bytes];
                out.extend_from_slice(row);
            }
            Ok((out, width, height))
        }
    }
}

/// GL objects for the Android direct present path: a tiny textured-quad
/// program that samples the guest drawable texture straight onto the window's
/// default framebuffer.
#[cfg(target_os = "android")]
pub struct DirectPresent {
    program: u32,
    vao: u32,
    vbo: u32,
    u_tex: i32,
    u_flip: i32,
}

#[cfg(target_os = "android")]
pub fn init_direct_present() -> Result<DirectPresent, String> {
    const VS: &str = "#version 300 es\n\
layout(location=0) in vec2 a_pos;\n\
out vec2 v_uv;\n\
uniform int u_flip;\n\
void main() {\n\
  vec2 uv = a_pos * 0.5 + 0.5;\n\
  v_uv = vec2(uv.x, u_flip != 0 ? 1.0 - uv.y : uv.y);\n\
  gl_Position = vec4(a_pos, 0.0, 1.0);\n\
}\n";
    const FS: &str = "#version 300 es\n\
precision mediump float;\n\
uniform sampler2D u_tex;\n\
in vec2 v_uv;\n\
out vec4 o_color;\n\
void main() { o_color = vec4(texture(u_tex, v_uv).rgb, 1.0); }\n";
    unsafe {
        let program = compile_program(VS, FS)?;
        let mut vao = 0u32;
        let mut vbo = 0u32;
        gl::GenVertexArrays(1, &mut vao);
        gl::GenBuffers(1, &mut vbo);
        gl::BindVertexArray(vao);
        gl::BindBuffer(gl::ARRAY_BUFFER, vbo);
        let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        gl::BufferData(
            gl::ARRAY_BUFFER,
            (verts.len() * 4) as _,
            verts.as_ptr() as *const _,
            gl::STATIC_DRAW,
        );
        gl::EnableVertexAttribArray(0);
        gl::VertexAttribPointer(0, 2, gl::FLOAT, gl::FALSE, 0, std::ptr::null());
        gl::BindVertexArray(0);
        gl::BindBuffer(gl::ARRAY_BUFFER, 0);
        let name = CString::new("u_tex").unwrap();
        let u_tex = gl::GetUniformLocation(program, name.as_ptr());
        let flip_name = CString::new("u_flip").unwrap();
        let u_flip = gl::GetUniformLocation(program, flip_name.as_ptr());
        Ok(DirectPresent {
            program,
            vao,
            vbo,
            u_tex,
            u_flip,
        })
    }
}

/// Draw the guest frame texture into the window back buffer. The texture is
/// GL-native (bottom-up), matching NDC y=-1..1, so no extra flip is needed.
#[cfg(target_os = "android")]
pub unsafe fn draw_direct_present(
    state: &DirectPresent,
    texture: u32,
    drawable: (i32, i32),
    viewport: (i32, i32, i32, i32),
    flip_y: bool,
) {
    gl::BindFramebuffer(gl::FRAMEBUFFER, 0);
    gl::Disable(gl::DEPTH_TEST);
    gl::Disable(gl::STENCIL_TEST);
    gl::Disable(gl::BLEND);
    gl::Disable(gl::SCISSOR_TEST);
    gl::Disable(gl::CULL_FACE);
    gl::ColorMask(gl::TRUE, gl::TRUE, gl::TRUE, gl::TRUE);
    gl::Viewport(0, 0, drawable.0, drawable.1);
    gl::ClearColor(0.0, 0.0, 0.0, 1.0);
    gl::Clear(gl::COLOR_BUFFER_BIT);
    gl::Viewport(viewport.0, viewport.1, viewport.2, viewport.3);

    gl::UseProgram(state.program);
    gl::ActiveTexture(gl::TEXTURE0);
    gl::BindTexture(gl::TEXTURE_2D, texture);
    gl::BindSampler(0, 0);
    // The drawable texture may carry sampler parameters meant for offscreen
    // rendering (e.g. mipmapped filters without mip chain); override them for
    // this draw and restore afterwards so guest state is unchanged.
    let mut old_min = 0i32;
    let mut old_mag = 0i32;
    let mut old_wrap_s = 0i32;
    let mut old_wrap_t = 0i32;
    gl::GetTexParameteriv(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, &mut old_min);
    gl::GetTexParameteriv(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, &mut old_mag);
    gl::GetTexParameteriv(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, &mut old_wrap_s);
    gl::GetTexParameteriv(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, &mut old_wrap_t);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
    gl::Uniform1i(state.u_tex, 0);
    gl::Uniform1i(state.u_flip, if flip_y { 1 } else { 0 });
    gl::BindVertexArray(state.vao);
    gl::DrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    gl::BindVertexArray(0);
    gl::BindTexture(gl::TEXTURE_2D, 0);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, old_min);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, old_mag);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, old_wrap_s);
    gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, old_wrap_t);
    gl::UseProgram(0);
}

unsafe fn compile_shader(source: &str, is_vertex: bool) -> Result<u32, String> {
    let shader = gl::CreateShader(if is_vertex {
        GL_VERTEX_SHADER
    } else {
        GL_FRAGMENT_SHADER
    });
    let c = CString::new(source).map_err(|_| "shader source contains NUL".to_string())?;
    let ptr = c.as_ptr();
    gl::ShaderSource(shader, 1, &ptr, std::ptr::null());
    gl::CompileShader(shader);
    let mut ok: i32 = 0;
    gl::GetShaderiv(shader, GL_COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut len: i32 = 0;
        gl::GetShaderiv(shader, GL_INFO_LOG_LENGTH, &mut len);
        let mut log_buf = vec![0u8; len.max(1) as usize];
        let mut written = 0i32;
        gl::GetShaderInfoLog(
            shader,
            log_buf.len() as i32,
            &mut written,
            log_buf.as_mut_ptr() as *mut _,
        );
        let msg = String::from_utf8_lossy(&log_buf[..written.max(0) as usize]).into_owned();
        gl::DeleteShader(shader);
        return Err(format!(
            "{} shader compile failed: {}",
            if is_vertex { "vertex" } else { "fragment" },
            msg
        ));
    }
    Ok(shader)
}

unsafe fn compile_program(vertex: &str, fragment: &str) -> Result<u32, String> {
    let vs =
        compile_shader(vertex, true).map_err(|e| format!("{e}\n---VERTEX GLSL---\n{vertex}"))?;
    let fs = compile_shader(fragment, false)
        .map_err(|e| format!("{e}\n---FRAGMENT GLSL---\n{fragment}"))?;
    let program = gl::CreateProgram();
    gl::AttachShader(program, vs);
    gl::AttachShader(program, fs);
    gl::LinkProgram(program);
    let mut ok: i32 = 0;
    gl::GetProgramiv(program, GL_LINK_STATUS, &mut ok);
    if ok == 0 {
        let mut len: i32 = 0;
        gl::GetProgramiv(program, GL_INFO_LOG_LENGTH, &mut len);
        let mut log_buf = vec![0u8; len.max(1) as usize];
        let mut written = 0i32;
        gl::GetProgramInfoLog(
            program,
            log_buf.len() as i32,
            &mut written,
            log_buf.as_mut_ptr() as *mut _,
        );
        let msg = String::from_utf8_lossy(&log_buf[..written.max(0) as usize]).into_owned();
        gl::DeleteShader(vs);
        gl::DeleteShader(fs);
        gl::DeleteProgram(program);
        return Err(format!(
            "program link failed: {msg}\n---VERTEX GLSL---\n{vertex}\n---FRAGMENT GLSL---\n{fragment}"
        ));
    }
    gl::DeleteShader(vs);
    gl::DeleteShader(fs);
    Ok(program)
}

unsafe fn resolve_uniforms(program: u32, stage: &TranslatedStage) -> Vec<UniformUpload> {
    let mut out = Vec::new();
    for b in &stage.buffers {
        let mut leaves = Vec::new();
        for leaf in &b.leaves {
            let full = format!("{}.{}", b.name, leaf.glsl_name);
            let c = CString::new(full.as_str()).unwrap_or_default();
            let mut loc = gl::GetUniformLocation(program, c.as_ptr());
            if loc < 0 {
                let alt = format!("{full}[0]");
                if let Ok(c2) = CString::new(alt) {
                    loc = gl::GetUniformLocation(program, c2.as_ptr());
                }
            }
            if loc >= 0 {
                leaves.push(UniformLeaf {
                    loc,
                    offset: leaf.offset,
                    ty: leaf.ty.clone(),
                    count: leaf.count,
                    array_stride: leaf.array_stride,
                });
            }
        }
        if !leaves.is_empty() {
            out.push(UniformUpload {
                binding: b.binding,
                leaves,
            });
        }
    }
    out
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h as u32) & 0x8000) << 16;
    let exp = ((h >> 10) & 0x1f) as i32;
    let mant = (h & 0x3ff) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = -14i32;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | (((exp + 112) as u32) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

fn to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}
fn to_i32_vec(bytes: &[u8]) -> Vec<i32> {
    bytes
        .chunks_exact(4)
        .map(|c| i32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}
fn to_u32_vec(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn color_blend_factor(f: u32) -> u32 {
    match f {
        0 => GL_ZERO,
        1 => GL_ONE,
        2 => GL_SRC_COLOR,
        3 => GL_ONE_MINUS_SRC_COLOR,
        4 => GL_SRC_ALPHA,
        5 => GL_ONE_MINUS_SRC_ALPHA,
        6 => GL_DST_COLOR,
        7 => GL_ONE_MINUS_DST_COLOR,
        8 => GL_DST_ALPHA,
        9 => GL_ONE_MINUS_DST_ALPHA,
        10 => GL_SRC_ALPHA_SATURATE,
        11 => GL_CONSTANT_COLOR,
        12 => GL_ONE_MINUS_CONSTANT_COLOR,
        13 => GL_CONSTANT_ALPHA,
        14 => GL_ONE_MINUS_CONSTANT_ALPHA,
        _ => GL_ONE,
    }
}

fn blend_operation(op: u32) -> u32 {
    match op {
        0 => GL_FUNC_ADD,
        1 => GL_FUNC_SUBTRACT,
        2 => GL_FUNC_REVERSE_SUBTRACT,
        3 => GL_MIN,
        4 => GL_MAX,
        _ => GL_FUNC_ADD,
    }
}

fn depth_compare(f: u32) -> u32 {
    match f {
        0 => GL_NEVER,
        1 => GL_LESS,
        2 => GL_EQUAL,
        3 => GL_LEQUAL,
        4 => GL_GREATER,
        5 => GL_NOTEQUAL,
        6 => GL_GEQUAL,
        _ => GL_ALWAYS,
    }
}

/// Map an MTLVertexFormat to (components, gl type, normalized, packed_rev).
fn vertex_format_info(format: u32) -> Option<(i32, u32, bool, bool)> {
    match format {
        1 => Some((2, GL_UNSIGNED_BYTE, false, false)),
        2 => Some((3, GL_UNSIGNED_BYTE, false, false)),
        3 => Some((4, GL_UNSIGNED_BYTE, false, false)),
        4 => Some((2, GL_BYTE, false, false)),
        5 => Some((3, GL_BYTE, false, false)),
        6 => Some((4, GL_BYTE, false, false)),
        7 => Some((2, GL_UNSIGNED_BYTE, true, false)),
        8 => Some((3, GL_UNSIGNED_BYTE, true, false)),
        9 => Some((4, GL_UNSIGNED_BYTE, true, false)),
        10 => Some((2, GL_BYTE, true, false)),
        11 => Some((3, GL_BYTE, true, false)),
        12 => Some((4, GL_BYTE, true, false)),
        13 => Some((2, GL_UNSIGNED_SHORT, false, false)),
        14 => Some((3, GL_UNSIGNED_SHORT, false, false)),
        15 => Some((4, GL_UNSIGNED_SHORT, false, false)),
        16 => Some((2, GL_SHORT, false, false)),
        17 => Some((3, GL_SHORT, false, false)),
        18 => Some((4, GL_SHORT, false, false)),
        19 => Some((2, GL_UNSIGNED_SHORT, true, false)),
        20 => Some((3, GL_UNSIGNED_SHORT, true, false)),
        21 => Some((4, GL_UNSIGNED_SHORT, true, false)),
        22 => Some((2, GL_SHORT, true, false)),
        23 => Some((3, GL_SHORT, true, false)),
        24 => Some((4, GL_SHORT, true, false)),
        25 => Some((2, GL_HALF_FLOAT, false, false)),
        26 => Some((3, GL_HALF_FLOAT, false, false)),
        27 => Some((4, GL_HALF_FLOAT, false, false)),
        28 => Some((1, GL_FLOAT, false, false)),
        29 => Some((2, GL_FLOAT, false, false)),
        30 => Some((3, GL_FLOAT, false, false)),
        31 => Some((4, GL_FLOAT, false, false)),
        32 => Some((1, GL_INT, false, false)),
        33 => Some((2, GL_INT, false, false)),
        34 => Some((3, GL_INT, false, false)),
        35 => Some((4, GL_INT, false, false)),
        36 => Some((1, GL_UNSIGNED_INT, false, false)),
        37 => Some((2, GL_UNSIGNED_INT, false, false)),
        38 => Some((3, GL_UNSIGNED_INT, false, false)),
        39 => Some((4, GL_UNSIGNED_INT, false, false)),
        40 | 41 => Some((4, GL_UNSIGNED_INT_2_10_10_10_REV, true, true)),
        42 => Some((4, GL_UNSIGNED_BYTE, true, false)),
        45 => Some((1, GL_UNSIGNED_BYTE, false, false)),
        46 => Some((1, GL_BYTE, false, false)),
        47 => Some((1, GL_UNSIGNED_BYTE, true, false)),
        48 => Some((1, GL_BYTE, true, false)),
        49 => Some((1, GL_UNSIGNED_SHORT, false, false)),
        50 => Some((1, GL_SHORT, false, false)),
        51 => Some((1, GL_UNSIGNED_SHORT, true, false)),
        52 => Some((1, GL_SHORT, true, false)),
        _ => None,
    }
}

// GL byte/short/int constants not defined above.
const GL_BYTE: u32 = 0x1400;
const GL_SHORT: u32 = 0x1402;
const GL_INT: u32 = 0x1404;

// ---------------------------------------------------------------------------
// Rendering

impl HostMetal {
    fn cleanup_released_buffers(&mut self) {
        let released = std::mem::take(&mut self.released_buffers);
        for token in released {
            if let Some(Obj::Buffer(b)) = self.objects.get_mut(&token) {
                if b.guest_ptr != 0 {
                    let (ptr, len) = (b.guest_ptr, b.length);
                    b.guest_ptr = 0;
                    b.length = 0;
                    self.free_shadow(ptr, len);
                }
            }
        }
    }

    /// Ensure the presentable texture for `drawable` exists and return its GL
    /// name and size. Used by the direct (no readback) present path.
    fn texture_present_info(&mut self, tex_token: u64) -> Option<(usize, usize, u32)> {
        let mut t = self.get_texture_clone(tex_token).ok()?;
        if t.gl_tex == 0 {
            unsafe {
                create_gl_texture(&mut t).ok()?;
            }
        }
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t.clone();
        }
        Some((t.width.max(1) as usize, t.height.max(1) as usize, t.gl_tex))
    }

    fn drawable_texture(&mut self, drawable: u64) -> Option<(usize, usize, u32)> {
        let tex_token = match self.objects.get(&drawable) {
            Some(Obj::Drawable(d)) => d.texture,
            _ => return None,
        };
        self.texture_present_info(tex_token)
    }

    unsafe fn read_drawable_frame(&mut self, drawable: u64) -> Option<(usize, usize, Vec<u8>)> {
        let tex_token = match self.objects.get(&drawable) {
            Some(Obj::Drawable(d)) => d.texture,
            _ => return None,
        };
        let t = self.get_texture_clone(tex_token).ok()?;
        let w = t.width.max(1) as usize;
        let h = t.height.max(1) as usize;
        let fbo = self.ensure_fbo(tex_token, 0, 0).ok()?;
        // Reuse the previous frame's allocation when possible: at high guest
        // render scales the frame is several megabytes and allocating two
        // fresh buffers per frame was a significant part of the frame time.
        let mut pixels = match self.latest_frame.take() {
            Some((old_w, old_h, buf)) if old_w == w && old_h == h && buf.len() == w * h * 4 => buf,
            _ => vec![0u8; w * h * 4],
        };
        gl::BindFramebuffer(GL_FRAMEBUFFER, fbo);
        gl::PixelStorei(GL_PACK_ALIGNMENT, 1);
        gl::Finish();
        gl::ReadPixels(
            0,
            0,
            w as i32,
            h as i32,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            pixels.as_mut_ptr() as *mut _,
        );
        // GL rows are bottom-up; present top-to-bottom (flip in place).
        let row = w * 4;
        for y in 0..h / 2 {
            let other = h - 1 - y;
            let (head, tail) = pixels.split_at_mut(other * row);
            let top = &mut head[y * row..(y + 1) * row];
            let bottom = &mut tail[..row];
            top.swap_with_slice(bottom);
        }
        Some((w, h, pixels))
    }

    fn commit_command_buffer(&mut self, cb_token: u64) -> Result<(), String> {
        if self.textrace {
            log!("[textrace] commit frame={}", self.frame_no);
        }
        let (presents, completed) = match self.objects.get_mut(&cb_token) {
            Some(Obj::CommandBuffer(cb)) => (
                std::mem::take(&mut cb.presents),
                std::mem::take(&mut cb.completed),
            ),
            _ => return Ok(()),
        };
        if self.tgt_trace && !self.tgt_draws.is_empty() {
            let mut items: Vec<_> = self.tgt_draws.drain().collect();
            items.sort();
            let desc: Vec<String> = items
                .iter()
                .map(|((w, h, scr), n)| {
                    format!("{w}x{h}{}:draws={n}", if *scr { "=SCREEN" } else { "" })
                })
                .collect();
            let sig = items
                .iter()
                .map(|((w, h, scr), _)| format!("{w}x{h}{}", if *scr { "S" } else { "" }))
                .collect::<Vec<_>>()
                .join(",");
            if sig != self.tgt_sig || self.frame_no % 600 == 0 {
                self.tgt_sig = sig;
                log!(
                    "[metal-gles] targets frame={} {}",
                    self.frame_no,
                    desc.join(" ")
                );
            }
        }
        if self.direct_present && presents.is_empty() && self.screen_tex != 0 {
            // Unity 2021.3 reuses one CAMetalDrawable and updates its texture
            // directly each frame without calling presentDrawable: again.
            // Present the screen texture on commit so the window keeps showing
            // the latest rendered frame.
            if let Some(texture) = self.texture_present_info(self.screen_tex) {
                self.latest_present_texture = Some(texture);
            }
        }
        for drawable in presents {
            if self.direct_present {
                if let Some(texture) = self.drawable_texture(drawable) {
                    self.latest_present_texture = Some(texture);
                }
                self.frame_no += 1;
                continue;
            }
            if let Some(frame) = unsafe { self.read_drawable_frame(drawable) } {
                if !self.frame_trace {
                    self.frame_no += 1;
                }
                if self.frame_trace {
                    self.frame_no += 1;
                    let (w, h, px) = &frame;
                    let nonblack = px
                        .chunks_exact(4)
                        .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
                        .count();
                    let alpha = px.chunks_exact(4).filter(|p| p[3] != 0).count();
                    let maxv = px.iter().copied().max().unwrap_or(0);
                    log!(
                        "[metal-gles] frame {} {}x{} draws={} nonblack={} alpha={} max={}",
                        self.frame_no,
                        w,
                        h,
                        self.frame_draws,
                        nonblack,
                        alpha,
                        maxv
                    );
                    if let Ok(path) = std::env::var("POMEHLE_ARM64_GLES_PPM") {
                        if nonblack > 1000 || self.frame_no % 60 == 0 {
                            let mut out = Vec::with_capacity(px.len() + 32);
                            out.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
                            for p in px.chunks_exact(4) {
                                out.extend_from_slice(&p[..3]);
                            }
                            let _ = std::fs::write(&path, out);
                        }
                    }
                }
                self.latest_frame = Some(frame);
                self.frame_draws = 0;
            }
        }
        self.completed_block_queue.extend(completed);
        self.cleanup_released_buffers();
        if self.textrace && std::env::var("POMEHLE_ARM64_MTL_TEXWATCH").as_deref() == Ok("1") {
            let toks: Vec<u64> = self
                .objects
                .iter()
                .filter_map(|(k, v)| match v {
                    Obj::Texture(t) if t.pixel_format == 70 && t.width == 256 && t.height == 16 => {
                        Some(*k)
                    }
                    _ => None,
                })
                .collect();
            for tok in toks {
                if let Ok(rb) = self.read_texture_region(
                    tok,
                    Region {
                        origin: [0, 0, 0],
                        size: [16, 1, 1],
                    },
                    64,
                ) {
                    let sig = rb.iter().fold(1469598103934665603u64, |h, b| {
                        (h ^ *b as u64).wrapping_mul(1099511628211)
                    });
                    let prev = self.texwatch_sigs.get(&tok).copied();
                    if prev != Some(sig) {
                        log!(
                            "[textrace] texwatch tok={tok:#x} sig={sig:x} prev={:x?} frame={}",
                            prev,
                            self.frame_no
                        );
                        self.texwatch_sigs.insert(tok, sig);
                    }
                }
            }
        }
        Ok(())
    }

    fn ensure_sampler_gl(&mut self, token: u64) -> u32 {
        let desc = match self.objects.get(&token) {
            Some(Obj::SamplerState(s)) => s.clone(),
            _ => return 0,
        };
        if desc.gl_sampler != 0 {
            return desc.gl_sampler;
        }
        unsafe {
            let mut gl_sampler = 0u32;
            gl::GenSamplers(1, &mut gl_sampler);
            if gl_sampler == 0 {
                return 0;
            }
            let mag = if desc.mag_filter == 0 {
                GL_NEAREST
            } else {
                GL_LINEAR
            };
            let min = match (desc.min_filter, desc.mip_filter) {
                (0, 0) => GL_NEAREST,
                (1, 0) => GL_LINEAR,
                (0, 1) => GL_NEAREST_MIPMAP_NEAREST,
                (0, 2) => GL_NEAREST_MIPMAP_LINEAR,
                (1, 1) => GL_LINEAR_MIPMAP_NEAREST,
                (1, 2) => GL_LINEAR_MIPMAP_LINEAR,
                _ => GL_LINEAR,
            };
            let wrap = |mode: u32| match mode {
                2 => GL_REPEAT,
                3 => GL_MIRRORED_REPEAT,
                1 => GL_CLAMP_TO_EDGE,
                _ => GL_CLAMP_TO_EDGE,
            };
            gl::SamplerParameteri(gl_sampler, GL_TEXTURE_MAG_FILTER, mag as i32);
            gl::SamplerParameteri(gl_sampler, GL_TEXTURE_MIN_FILTER, min as i32);
            gl::SamplerParameteri(gl_sampler, GL_TEXTURE_WRAP_S, wrap(desc.s_address) as i32);
            gl::SamplerParameteri(gl_sampler, GL_TEXTURE_WRAP_T, wrap(desc.t_address) as i32);
            gl::SamplerParameteri(gl_sampler, GL_TEXTURE_WRAP_R, wrap(desc.r_address) as i32);
            if let Some(Obj::SamplerState(s)) = self.objects.get_mut(&token) {
                s.gl_sampler = gl_sampler;
            }
            gl_sampler
        }
    }

    fn bind_stage_textures(
        &mut self,
        stage: &TranslatedStage,
        textures: &[u64; 16],
        samplers: &[u64; 16],
    ) {
        for tex in &stage.textures {
            let index = tex.index as usize;
            if index >= 16 {
                continue;
            }
            let token = textures[index];
            unsafe {
                gl::ActiveTexture(GL_TEXTURE0 + index as u32);
            }
            let gl_tex = if token != 0 {
                match self.ensure_texture_gl(token) {
                    Ok(t) => t,
                    Err(e) => {
                        if self.draw_log_budget > 0 {
                            self.draw_log_budget -= 1;
                            log!("[metal-gles] bind texture {token:#x} failed: {e}");
                        }
                        0
                    }
                }
            } else {
                0
            };
            if self.draw_trace && self.frame_draws <= 24 {
                log!(
                    "[metal-gles] bind texture stage_v={} index={index} token={token:#x} gl={gl_tex}",
                    stage.is_vertex
                );
            }
            unsafe {
                gl::BindTexture(GL_TEXTURE_2D, gl_tex);
            }
            let sampler_token = tex
                .sampler_indices
                .first()
                .and_then(|&s| samplers.get(s as usize).copied())
                .unwrap_or(0);
            let gl_sampler = if sampler_token != 0 {
                self.ensure_sampler_gl(sampler_token)
            } else {
                0
            };
            unsafe {
                gl::BindSampler(index as u32, gl_sampler);
            }
        }
    }

    fn upload_uniform_group(
        &self,
        uploads: &[UniformUpload],
        binds: &[(u64, u64); 16],
        mem: &Mem64,
    ) {
        for upload in uploads {
            let binding = upload.binding as usize;
            if binding >= 16 {
                continue;
            }
            let (buf_token, base_off) = binds[binding];
            if self.draw_trace && self.frame_draws <= 2 {
                log!(
                    "[metal-gles] uniforms binding={binding} buf={buf_token:#x} off={base_off} leaves={}",
                    upload.leaves.len()
                );
                for l in upload.leaves.iter().take(4) {
                    log!(
                        "[metal-gles]   leaf loc={} off={} ty={:?} count={} stride={}",
                        l.loc,
                        l.offset,
                        l.ty,
                        l.count,
                        l.array_stride
                    );
                }
            }
            if buf_token == 0 {
                continue;
            }
            for leaf in &upload.leaves {
                let loc = leaf.loc;
                if loc < 0 {
                    continue;
                }
                let elem_bytes = match &leaf.ty {
                    Ty::Scalar(_) => 4usize,
                    Ty::Vector(_, n) => *n as usize * 4,
                    Ty::Matrix(_, c, r) => {
                        let col = if *r == 3 { 16 } else { *r as usize * 4 };
                        col * (*c as usize)
                    }
                    _ => continue,
                };
                match &leaf.ty {
                    Ty::Scalar(Scalar::Half) => {
                        let n = leaf.count;
                        let bytes = match self.read_buffer_bytes(
                            buf_token,
                            base_off + leaf.offset as u64,
                            n * 2,
                            mem,
                        ) {
                            Some(b) => b,
                            None => continue,
                        };
                        let data: Vec<f32> = bytes
                            .chunks_exact(2)
                            .map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]])))
                            .collect();
                        unsafe {
                            gl::Uniform1fv(loc, n as i32, data.as_ptr());
                        }
                    }
                    Ty::Scalar(Scalar::Float) => {
                        let n = leaf.count;
                        let bytes = match self.read_buffer_bytes(
                            buf_token,
                            base_off + leaf.offset as u64,
                            n * 4,
                            mem,
                        ) {
                            Some(b) => b,
                            None => continue,
                        };
                        let data = to_f32_vec(&bytes);
                        unsafe {
                            gl::Uniform1fv(loc, n as i32, data.as_ptr());
                        }
                    }
                    Ty::Scalar(Scalar::Int) => {
                        let n = leaf.count;
                        let bytes = match self.read_buffer_bytes(
                            buf_token,
                            base_off + leaf.offset as u64,
                            n * 4,
                            mem,
                        ) {
                            Some(b) => b,
                            None => continue,
                        };
                        let data = to_i32_vec(&bytes);
                        unsafe {
                            gl::Uniform1iv(loc, n as i32, data.as_ptr());
                        }
                    }
                    Ty::Scalar(Scalar::Uint) => {
                        let n = leaf.count;
                        let bytes = match self.read_buffer_bytes(
                            buf_token,
                            base_off + leaf.offset as u64,
                            n * 4,
                            mem,
                        ) {
                            Some(b) => b,
                            None => continue,
                        };
                        let data = to_u32_vec(&bytes);
                        unsafe {
                            gl::Uniform1uiv(loc, n as i32, data.as_ptr());
                        }
                    }
                    Ty::Vector(Scalar::Half, comps) => {
                        let comps = *comps as usize;
                        let n = leaf.count;
                        let packed_len = n * comps * 2;
                        let bytes = if n == 1 || leaf.array_stride == comps * 2 {
                            match self.read_buffer_bytes(
                                buf_token,
                                base_off + leaf.offset as u64,
                                packed_len,
                                mem,
                            ) {
                                Some(b) => b,
                                None => continue,
                            }
                        } else {
                            let mut out = Vec::with_capacity(packed_len);
                            let mut ok = true;
                            for i in 0..n {
                                match self.read_buffer_bytes(
                                    buf_token,
                                    base_off + leaf.offset as u64 + (i * leaf.array_stride) as u64,
                                    comps * 2,
                                    mem,
                                ) {
                                    Some(b) => out.extend_from_slice(&b[..comps * 2]),
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                continue;
                            }
                            out
                        };
                        let data: Vec<f32> = bytes
                            .chunks_exact(2)
                            .map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]])))
                            .collect();
                        unsafe {
                            match comps {
                                2 => gl::Uniform2fv(loc, n as i32, data.as_ptr()),
                                3 => gl::Uniform3fv(loc, n as i32, data.as_ptr()),
                                4 => gl::Uniform4fv(loc, n as i32, data.as_ptr()),
                                _ => {}
                            }
                        }
                    }
                    Ty::Vector(Scalar::Float, comps) => {
                        let comps = *comps as usize;
                        let n = leaf.count;
                        let packed_len = n * comps * 4;
                        let bytes = if n == 1 || leaf.array_stride == comps * 4 {
                            match self.read_buffer_bytes(
                                buf_token,
                                base_off + leaf.offset as u64,
                                packed_len,
                                mem,
                            ) {
                                Some(b) => b,
                                None => continue,
                            }
                        } else {
                            let mut out = Vec::with_capacity(packed_len);
                            let mut ok = true;
                            for i in 0..n {
                                match self.read_buffer_bytes(
                                    buf_token,
                                    base_off + leaf.offset as u64 + (i * leaf.array_stride) as u64,
                                    comps * 4,
                                    mem,
                                ) {
                                    Some(b) => out.extend_from_slice(&b[..comps * 4]),
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                continue;
                            }
                            out
                        };
                        let data = to_f32_vec(&bytes);
                        unsafe {
                            match comps {
                                2 => gl::Uniform2fv(loc, n as i32, data.as_ptr()),
                                3 => gl::Uniform3fv(loc, n as i32, data.as_ptr()),
                                4 => gl::Uniform4fv(loc, n as i32, data.as_ptr()),
                                _ => {}
                            }
                        }
                    }
                    Ty::Vector(Scalar::Int, comps) => {
                        let comps = *comps as usize;
                        let n = leaf.count;
                        let bytes = match self.read_buffer_bytes(
                            buf_token,
                            base_off + leaf.offset as u64,
                            n * comps * 4,
                            mem,
                        ) {
                            Some(b) => b,
                            None => continue,
                        };
                        let data = to_i32_vec(&bytes);
                        unsafe {
                            match comps {
                                2 => gl::Uniform2iv(loc, n as i32, data.as_ptr()),
                                3 => gl::Uniform3iv(loc, n as i32, data.as_ptr()),
                                4 => gl::Uniform4iv(loc, n as i32, data.as_ptr()),
                                _ => {}
                            }
                        }
                    }
                    Ty::Vector(Scalar::Uint, comps) => {
                        let comps = *comps as usize;
                        let n = leaf.count;
                        let bytes = match self.read_buffer_bytes(
                            buf_token,
                            base_off + leaf.offset as u64,
                            n * comps * 4,
                            mem,
                        ) {
                            Some(b) => b,
                            None => continue,
                        };
                        let data = to_u32_vec(&bytes);
                        unsafe {
                            match comps {
                                2 => gl::Uniform2uiv(loc, n as i32, data.as_ptr()),
                                3 => gl::Uniform3uiv(loc, n as i32, data.as_ptr()),
                                4 => gl::Uniform4uiv(loc, n as i32, data.as_ptr()),
                                _ => {}
                            }
                        }
                    }
                    Ty::Matrix(Scalar::Float, c, r) | Ty::Matrix(Scalar::Half, c, r) => {
                        let half_cols = matches!(&leaf.ty, Ty::Matrix(Scalar::Half, _, _));
                        let cols = *c as usize;
                        let rows = *r as usize;
                        let col_stride = if half_cols {
                            if rows == 3 {
                                8
                            } else {
                                rows * 2
                            }
                        } else if rows == 3 {
                            16
                        } else {
                            rows * 4
                        };
                        let mat_stride = if leaf.array_stride != 0 {
                            leaf.array_stride
                        } else {
                            col_stride * cols
                        };
                        let n = leaf.count;
                        let mut floats = Vec::with_capacity(n * cols * rows);
                        let mut ok = true;
                        for m in 0..n {
                            for col in 0..cols {
                                match self.read_buffer_bytes(
                                    buf_token,
                                    base_off
                                        + leaf.offset as u64
                                        + (m * mat_stride + col * col_stride) as u64,
                                    rows * if half_cols { 2 } else { 4 },
                                    mem,
                                ) {
                                    Some(b) => {
                                        if half_cols {
                                            for c2 in b.chunks_exact(2) {
                                                floats.push(f16_to_f32(u16::from_le_bytes([
                                                    c2[0], c2[1],
                                                ])));
                                            }
                                        } else {
                                            floats.extend_from_slice(&to_f32_vec(&b));
                                        }
                                    }
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                break;
                            }
                        }
                        if !ok {
                            continue;
                        }
                        unsafe {
                            match (cols, rows) {
                                (2, 2) => {
                                    gl::UniformMatrix2fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (3, 3) => {
                                    gl::UniformMatrix3fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (4, 4) => {
                                    gl::UniformMatrix4fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (2, 3) => {
                                    gl::UniformMatrix2x3fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (3, 2) => {
                                    gl::UniformMatrix3x2fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (2, 4) => {
                                    gl::UniformMatrix2x4fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (4, 2) => {
                                    gl::UniformMatrix4x2fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (3, 4) => {
                                    gl::UniformMatrix3x4fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                (4, 3) => {
                                    gl::UniformMatrix4x3fv(loc, n as i32, GL_FALSE, floats.as_ptr())
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {
                        let _ = elem_bytes;
                    }
                }
            }
        }
    }

    unsafe fn apply_gl_state(&self, enc: &EncoderData, pipe: &PipelineState, target_h: u32) {
        // Viewport (Metal is top-left origin; GL is bottom-left).
        let vp = if enc.viewport_set {
            enc.viewport
        } else {
            [0.0, 0.0, enc.target_w as f64, enc.target_h as f64, 0.0, 1.0]
        };
        let vx = vp[0].round() as i32;
        let vy = (target_h as f64 - (vp[1] + vp[3])).round() as i32;
        let vw = vp[2].max(0.0).round() as i32;
        let vh = vp[3].max(0.0).round() as i32;
        gl::Viewport(vx, vy, vw, vh);

        if enc.scissor_set {
            gl::Enable(GL_SCISSOR_TEST);
            let sx = enc.scissor[0];
            let sy = (target_h as i32) - (enc.scissor[1] + enc.scissor[3]);
            gl::Scissor(sx, sy, enc.scissor[2].max(0), enc.scissor[3].max(0));
        } else {
            gl::Disable(GL_SCISSOR_TEST);
        }

        match enc.cull_mode {
            1 => {
                gl::Enable(GL_CULL_FACE);
                gl::CullFace(GL_FRONT);
            }
            2 => {
                gl::Enable(GL_CULL_FACE);
                gl::CullFace(GL_BACK);
            }
            _ => gl::Disable(GL_CULL_FACE),
        }
        gl::FrontFace(if enc.winding == 0 { GL_CW } else { GL_CCW });

        if enc.depth_bias.iter().any(|v| *v != 0.0) {
            gl::Enable(GL_POLYGON_OFFSET_FILL);
            gl::PolygonOffset(enc.depth_bias[1], enc.depth_bias[0]);
        } else {
            gl::Disable(GL_POLYGON_OFFSET_FILL);
        }

        if pipe.blend.enabled {
            gl::Enable(GL_BLEND);
            gl::BlendFuncSeparate(
                color_blend_factor(pipe.blend.src_rgb),
                color_blend_factor(pipe.blend.dst_rgb),
                color_blend_factor(pipe.blend.src_alpha),
                color_blend_factor(pipe.blend.dst_alpha),
            );
            gl::BlendEquationSeparate(
                blend_operation(pipe.blend.rgb_op),
                blend_operation(pipe.blend.alpha_op),
            );
        } else {
            gl::Disable(GL_BLEND);
        }
        let mask = pipe.blend.write_mask;
        gl::ColorMask(
            ((mask & 1) != 0) as u8,
            ((mask & 2) != 0) as u8,
            ((mask & 4) != 0) as u8,
            ((mask & 8) != 0) as u8,
        );

        let depth_active = pipe.depth_format != 0 && enc.has_depth && enc.depth_state != 0;
        if depth_active {
            if let Some(Obj::DepthStencilState(ds)) = self.objects.get(&enc.depth_state) {
                gl::Enable(GL_DEPTH_TEST);
                gl::DepthFunc(depth_compare(ds.compare));
                gl::DepthMask(ds.write as u8);
            }
        } else {
            gl::Disable(GL_DEPTH_TEST);
        }
    }

    unsafe fn draw_indexed(
        &mut self,
        mem: &Mem64,
        encoder_token: u64,
        args: &[u64],
        stack_sp: u64,
    ) -> Result<(), String> {
        let mut enc = match self.objects.remove(&encoder_token) {
            Some(Obj::Encoder(e)) => e,
            other => {
                if let Some(o) = other {
                    self.objects.insert(encoder_token, o);
                }
                return Ok(());
            }
        };
        let result = self.draw_indexed_inner(mem, &mut enc, args, stack_sp);
        self.objects.insert(encoder_token, Obj::Encoder(enc));
        result
    }

    fn vert_dump_draw(
        &mut self,
        mem: &Mem64,
        enc: &EncoderData,
        pipe: &PipelineState,
        combined: &[u8],
        attrs: &[(VertexAttrBinding, u64, u32)],
        idx16: &[u16],
        idx32: &[u32],
        eff_type: u64,
    ) {
        if self.vert_dump_times.is_empty() {
            return;
        }
        let start = *self
            .vert_dump_start
            .get_or_insert_with(std::time::Instant::now);
        let elapsed = start.elapsed().as_secs_f64();
        if let Some(f) = self.vert_dump_frame {
            if f != self.frame_no {
                log!("[vertdump] end frame={f}");
                self.vert_dump_frame = None;
                self.vert_dump_idx += 1;
                let pending: Vec<u64> = std::mem::take(&mut self.texdump_pending);
                for tok in pending {
                    if let Ok(t) = self.get_texture_clone(tok) {
                        let w = t.width;
                        let h = t.height;
                        let region = Region {
                            origin: [0, 0, 0],
                            size: [w as u64, h as u64, 1],
                        };
                        let a8 = t.pixel_format == 1;
                        let row = if a8 { w as usize } else { (w * 4) as usize };
                        match self.read_texture_region(tok, region, row) {
                            Ok(px) => {
                                let path = format!(
                                    "/tmp/pomehle_texdump_{tok:x}.{}",
                                    if a8 { "pgm" } else { "ppm" }
                                );
                                let mut out = Vec::with_capacity(32 + px.len());
                                if a8 {
                                    out.extend_from_slice(format!("P5\n{w} {h}\n255\n").as_bytes());
                                    for y in (0..h as usize).rev() {
                                        let o = y * row;
                                        out.extend_from_slice(&px[o..o + w as usize]);
                                    }
                                } else {
                                    out.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
                                    for y in (0..h as usize).rev() {
                                        for x in 0..w as usize {
                                            let o = (y * w as usize + x) * 4;
                                            out.push(px[o]);
                                            out.push(px[o + 1]);
                                            out.push(px[o + 2]);
                                        }
                                    }
                                }
                                let _ = std::fs::write(&path, out);
                                let sigfull = px.iter().fold(1469598103934665603u64, |h, b| {
                                    (h ^ *b as u64).wrapping_mul(1099511628211)
                                });
                                log!("[vertdump] texdump tok={tok:#x} {w}x{h} fmt={} fullsig={sigfull:x} -> {path}", t.pixel_format);
                            }
                            Err(e) => log!("[vertdump] texdump tok={tok:#x} failed: {e}"),
                        }
                    }
                }
            }
        }
        if self.vert_dump_frame.is_none() {
            if self.vert_dump_idx >= self.vert_dump_times.len() {
                return;
            }
            if elapsed < self.vert_dump_times[self.vert_dump_idx] {
                return;
            }
            self.vert_dump_frame = Some(self.frame_no);
            self.vert_dump_count = 0;
            log!(
                "[vertdump] begin frame={} tgt={}x{} at={:.1}",
                self.frame_no,
                enc.target_w,
                enc.target_h,
                elapsed
            );
        }
        if self.vert_dump_frame != Some(self.frame_no) || self.vert_dump_count >= 400 {
            return;
        }
        let draw_no = self.vert_dump_count;
        self.vert_dump_count += 1;
        let ft0 = enc.ft_textures.first().copied().unwrap_or(0);
        let texdump_draw: i64 = std::env::var("POMEHLE_ARM64_MTL_TEXDUMP")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(-1);
        if draw_no as i64 == texdump_draw || self.texdump_draws2.contains(&(draw_no as i64)) {
            for tok in enc.ft_textures.iter().copied().take(4) {
                if tok != 0 && !self.texdump_pending.contains(&tok) {
                    self.texdump_pending.push(tok);
                }
            }
        }
        log!(
            "[vertdump] d={draw_no} prim={} prog={} idx={} idx_type={} tgt={}x{} blend={} src={} dst={} op={} mask={:#x} vp_set={} sc_set={:?} tex0={:#x} attrs={}",
            self.draw_prim_hint,
            pipe.program,
            if eff_type == 0 { idx16.len() } else { idx32.len() },
            eff_type,
            enc.target_w,
            enc.target_h,
            pipe.blend.enabled,
            pipe.blend.src_rgb,
            pipe.blend.dst_rgb,
            pipe.blend.rgb_op,
            pipe.blend.write_mask,
            enc.viewport_set,
            enc.scissor_set,
            ft0,
            attrs.len()
        );
        for (attr, base, stride) in attrs {
            let sty = pipe
                .vertex
                .attributes
                .iter()
                .find(|a| a.index == attr.location)
                .map(|a| format!("{:?}", a.ty))
                .unwrap_or_default();
            let Some((size, gl_type, _norm, _rev)) = vertex_format_info(attr.format) else {
                continue;
            };
            if gl_type != GL_FLOAT || size < 2 || *stride == 0 {
                log!(
                    "[vertdump]   loc={} fmt={} size={} stride={} ty={} (non-float)",
                    attr.location,
                    attr.format,
                    size,
                    stride,
                    sty
                );
                continue;
            }
            let mut mins = [f32::MAX; 4];
            let mut maxs = [f32::MIN; 4];
            let mut n = 0u64;
            let mut first = [0f32; 4];
            let s = *stride as usize;
            let lim = if eff_type == 0 {
                idx16.len()
            } else {
                idx32.len()
            };
            let mut visit = |vid: u32,
                             mins: &mut [f32; 4],
                             maxs: &mut [f32; 4],
                             n: &mut u64,
                             first: &mut [f32; 4]| {
                let off = *base as usize + vid as usize * s + attr.offset as usize;
                if off + 4 * size as usize > combined.len() {
                    return;
                }
                for c in 0..size as usize {
                    let v = f32::from_le_bytes(
                        combined[off + c * 4..off + c * 4 + 4].try_into().unwrap(),
                    );
                    if *n == 0 {
                        first[c] = v;
                    }
                    if v.is_finite() && v.abs() < 1e7 {
                        if v < mins[c] {
                            mins[c] = v;
                        }
                        if v > maxs[c] {
                            maxs[c] = v;
                        }
                    }
                }
                *n += 1;
            };
            for i in 0..lim.min(4000) {
                let vid = if eff_type == 0 {
                    idx16[i] as u32
                } else {
                    idx32[i]
                };
                visit(vid, &mut mins, &mut maxs, &mut n, &mut first);
            }
            log!(
                "[vertdump]   loc={} fmt={} size={} stride={} off={} ty={} n={} bbox=({:.2},{:.2})-({:.2},{:.2}) first2=({:.2},{:.2})",
                attr.location, attr.format, size, stride, attr.offset, sty, n,
                mins[0], mins[1], maxs[0], maxs[1], first[0], first[1]
            );
        }
        for upload in &pipe.vertex_uniforms {
            let binding = upload.binding as usize;
            if binding >= 16 {
                continue;
            }
            let (tok, base_off) = enc.vb_binds[binding];
            if tok == 0 {
                continue;
            }
            for leaf in upload.leaves.iter().take(8) {
                let nbytes = if leaf.count > 1 {
                    (leaf.count * leaf.array_stride).min(64)
                } else {
                    64
                };
                let off = base_off + leaf.offset as u64;
                if let Some(bytes) = self.read_buffer_bytes(tok, off, nbytes, mem) {
                    let f: Vec<f32> = bytes
                        .chunks_exact(4)
                        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                        .collect();
                    let shown: Vec<String> = f.iter().take(16).map(|v| format!("{v:.5}")).collect();
                    log!(
                        "[vertdump]   U loc={} ty={:?} count={} [{}]",
                        leaf.loc,
                        leaf.ty,
                        leaf.count,
                        shown.join(" ")
                    );
                }
            }
        }
        for upload in &pipe.fragment_uniforms {
            let binding = upload.binding as usize;
            if binding >= 16 {
                continue;
            }
            let (tok, base_off) = enc.fb_binds[binding];
            log!(
                "[vertdump]   FU binding={binding} tok={tok:#x} off={base_off} leaves={}",
                upload.leaves.len()
            );
            if tok != 0 {
                for leaf in upload.leaves.iter().take(8) {
                    let nbytes: usize = 48;
                    if let Some(bytes) =
                        self.read_buffer_bytes(tok, base_off + leaf.offset as u64, nbytes, mem)
                    {
                        let hex: Vec<String> =
                            bytes.iter().take(32).map(|b| format!("{b:02x}")).collect();
                        log!(
                            "[vertdump]   FU leaf loc={} off={} ty={:?} count={} nb={} hex={}",
                            leaf.loc,
                            leaf.offset,
                            leaf.ty,
                            leaf.count,
                            bytes.len(),
                            hex.join("")
                        );
                    } else {
                        log!(
                            "[vertdump]   FU leaf loc={} off={} ty={:?} count={} (read failed)",
                            leaf.loc,
                            leaf.offset,
                            leaf.ty,
                            leaf.count
                        );
                    }
                }
            }
        }
        for (i, t) in pipe.fragment.textures.iter().enumerate() {
            let st = enc.ft_textures[t.index as usize];
            let smp = t
                .sampler_indices
                .first()
                .map(|&si| enc.ft_samplers[si as usize])
                .unwrap_or(0);
            let sd = match self.objects.get(&smp) {
                Some(Obj::SamplerState(d)) => format!(
                    "min={} mag={} mip={} s={} t={} r={}",
                    d.min_filter, d.mag_filter, d.mip_filter, d.s_address, d.t_address, d.r_address
                ),
                _ => "none".into(),
            };
            log!("[vertdump]   FT#{} name={} index={} tok={:#x} smp_tok={:#x} smp_idx={:?} desc={sd}", i, t.name, t.index, st, smp, t.sampler_indices);
        }
        let idx_count_hdr = if eff_type == 0 {
            idx16.len()
        } else {
            idx32.len()
        } as u32;
        if draw_no as i64 == self.vert_dump_quad_draw
            || self.vert_dump_quads2.contains(&(draw_no as i64))
            || (self.vert_dump_quad_idx != 0 && idx_count_hdr == self.vert_dump_quad_idx)
        {
            let find = |loc: u32| attrs.iter().find(|(a, _, _)| a.location == loc);
            let lim = if eff_type == 0 {
                idx16.len()
            } else {
                idx32.len()
            };
            for i in 0..lim.min(240) {
                let vid = if eff_type == 0 {
                    idx16[i] as u32
                } else {
                    idx32[i]
                };
                let mut parts = format!("[vertdump]   Q i={i} vid={vid}");
                if let Some((a, base, stride)) = find(0) {
                    let off = *base as usize + vid as usize * *stride as usize + a.offset as usize;
                    if off + 8 <= combined.len() {
                        let x = f32::from_le_bytes(combined[off..off + 4].try_into().unwrap());
                        let y = f32::from_le_bytes(combined[off + 4..off + 8].try_into().unwrap());
                        parts.push_str(&format!(" pos=({x:.1},{y:.1})"));
                    }
                }
                if let Some((a, base, stride)) = find(2) {
                    let off = *base as usize + vid as usize * *stride as usize + a.offset as usize;
                    if off + 8 <= combined.len() {
                        let u = f32::from_le_bytes(combined[off..off + 4].try_into().unwrap());
                        let v = f32::from_le_bytes(combined[off + 4..off + 8].try_into().unwrap());
                        parts.push_str(&format!(" uv=({u:.3},{v:.3})"));
                    }
                }
                if let Some((a, base, stride)) = find(1) {
                    let off = *base as usize + vid as usize * *stride as usize + a.offset as usize;
                    if off + 4 <= combined.len() && a.format == 9 {
                        parts.push_str(&format!(
                            " col=({},{},{},{})",
                            combined[off],
                            combined[off + 1],
                            combined[off + 2],
                            combined[off + 3]
                        ));
                    }
                }
                log!("{parts}");
            }
        }
    }

    unsafe fn draw_indexed_inner(
        &mut self,
        mem: &Mem64,
        enc: &mut EncoderData,
        args: &[u64],
        stack_sp: u64,
    ) -> Result<(), String> {
        let primitive = args.first().copied().unwrap_or(3);
        let index_count = args.get(1).copied().unwrap_or(0);
        let index_type = args.get(2).copied().unwrap_or(0);
        let index_buffer = args.get(3).copied().unwrap_or(0);
        let index_offset = args.get(4).copied().unwrap_or(0);
        let instance_count = args.get(5).copied().unwrap_or(1).max(1);
        let mut base_vertex = args.get(6).copied().unwrap_or(0);
        let mut base_instance = args.get(7).copied().unwrap_or(0);
        if stack_sp != 0 {
            // baseVertex/baseInstance are stack arguments beyond x7.
            if let Some(sb) = mem.read_bytes(stack_sp, 16) {
                if sb.len() == 16 {
                    base_vertex = u64::from_le_bytes(sb[0..8].try_into().unwrap());
                    base_instance = u64::from_le_bytes(sb[8..16].try_into().unwrap());
                }
            }
        }
        if index_count == 0 || enc.pipeline == 0 {
            return Ok(());
        }
        if self.tgt_trace {
            *self
                .tgt_draws
                .entry((
                    enc.target_w,
                    enc.target_h,
                    enc.target_tex == self.screen_tex,
                ))
                .or_insert(0) += 1;
        }
        if self.textrace {
            let tag = format!(
                "pre-draw p={primitive} n={index_count} tgt={:#x}",
                enc.target_tex
            );
            self.texwatch_probe(&tag);
        }
        self.draw_prim_hint = primitive;
        let mut pipe = match self.objects.remove(&enc.pipeline) {
            Some(Obj::RenderPipeline(p)) => p,
            other => {
                if let Some(o) = other {
                    self.objects.insert(enc.pipeline, o);
                }
                return Ok(());
            }
        };
        let res = (|| -> Result<(), String> {
            gl::UseProgram(pipe.program);
            self.apply_gl_state(enc, &pipe, enc.target_h);
            if self.draw_trace && self.frame_draws <= 2 {
                log!(
                    "[metal-gles] draw prim={primitive} count={index_count} type={index_type} base_v={base_vertex} inst={instance_count} idx_buf={index_buffer:#x} idx_off={index_offset} vp_set={} vp={:?} scissor={} cull={} blend={} mask={:#x} depth_fmt={} has_depth={} depth_state={:#x}",
                    enc.viewport_set, enc.viewport, enc.scissor_set, enc.cull_mode,
                    pipe.blend.enabled, pipe.blend.write_mask, pipe.depth_format,
                    enc.has_depth, enc.depth_state
                );
            }
            if self.vp_trace {
                let tw = enc.target_w.max(1) as f64;
                let th = enc.target_h.max(1) as f64;
                let full_vp = !enc.viewport_set
                    || ((enc.viewport[0]).abs() < 0.5
                        && (enc.viewport[1]).abs() < 0.5
                        && (enc.viewport[2] - tw).abs() < 0.5
                        && (enc.viewport[3] - th).abs() < 0.5);
                let full_sc = !enc.scissor_set
                    || enc.scissor == [0, 0, enc.target_w as i32, enc.target_h as i32];
                if !full_vp || !full_sc {
                    let key = format!(
                        "frame={} tgt={}x{} vp_set={} vp={:?} sc_set={} sc={:?} pipe={:#x} idx={}",
                        self.frame_no,
                        enc.target_w,
                        enc.target_h,
                        enc.viewport_set,
                        enc.viewport,
                        enc.scissor_set,
                        enc.scissor,
                        enc.pipeline,
                        index_count
                    );
                    if self.vp_seen.len() < 2000 && self.vp_seen.insert(key.clone()) {
                        log!("[metal-gles] partial-vp {key}");
                    }
                }
            }

            // Uniforms.
            self.upload_uniform_group(&pipe.vertex_uniforms, &enc.vb_binds, mem);
            self.upload_uniform_group(&pipe.fragment_uniforms, &enc.fb_binds, mem);

            // Textures & samplers.
            self.bind_stage_textures(&pipe.vertex, &enc.vt_textures, &enc.vt_samplers);
            self.bind_stage_textures(&pipe.fragment, &enc.ft_textures, &enc.ft_samplers);
            // Restore active texture to 0 so state is predictable.
            gl::ActiveTexture(GL_TEXTURE0);

            // Index data.
            let isize_bytes = if index_type == 0 { 2usize } else { 4usize };
            let raw_idx = self
                .read_buffer_bytes(
                    index_buffer,
                    index_offset,
                    index_count as usize * isize_bytes,
                    mem,
                )
                .unwrap_or_default();
            let mut indices16: Vec<u16> = Vec::new();
            let mut indices32: Vec<u32> = Vec::new();
            let mut max_index: u32 = 0;
            let mut effective_index_type = index_type;
            if raw_idx.len() < index_count as usize * isize_bytes {
                if self.draw_log_budget > 0 {
                    self.draw_log_budget -= 1;
                    log!(
                        "[metal-gles] draw skipped: index buffer {index_buffer:#x} unreadable (off={index_offset} count={index_count} type={index_type})"
                    );
                }
                return Ok(());
            }
            if index_type == 0 {
                for c in raw_idx[..index_count as usize * 2].chunks_exact(2) {
                    let v = u16::from_le_bytes(c.try_into().unwrap());
                    indices16.push(v);
                    max_index = max_index.max(v as u32);
                }
                if base_vertex != 0 {
                    // Promote to 32-bit indices with baseVertex added.
                    effective_index_type = 1;
                    for v in &indices16 {
                        indices32.push((*v as i64 + base_vertex as i64).max(0) as u32);
                    }
                    max_index = indices32.iter().copied().max().unwrap_or(0);
                }
            } else {
                for c in raw_idx[..index_count as usize * 4].chunks_exact(4) {
                    let mut v = u32::from_le_bytes(c.try_into().unwrap());
                    if base_vertex != 0 {
                        v = (v as i64 + base_vertex as i64).max(0) as u32;
                    }
                    indices32.push(v);
                    max_index = max_index.max(v);
                }
            }

            // Vertex buffers: upload one slice per distinct buffer index into
            // a concatenated streaming VBO.
            if self.default_vao == 0 {
                gl::GenVertexArrays(1, &mut self.default_vao);
            }
            gl::BindVertexArray(self.default_vao);
            for i in 0..16u32 {
                gl::DisableVertexAttribArray(i);
            }
            if self.stream_vbo == 0 {
                gl::GenBuffers(1, &mut self.stream_vbo);
            }
            if self.stream_ebo == 0 {
                gl::GenBuffers(1, &mut self.stream_ebo);
            }

            let mut combined: Vec<u8> = Vec::new();
            let mut slice_bases: HashMap<u32, (usize, u32)> = HashMap::new(); // buffer_index -> (base_off_in_combined, stride)
            let mut attr_bindings: Vec<(
                VertexAttrBinding,
                u64, /*slice base*/
                u32, /*stride*/
            )> = Vec::new();
            for attr in &pipe.attrs {
                if let Some(&(base, stride)) = slice_bases.get(&attr.buffer_index) {
                    attr_bindings.push((attr.clone(), base as u64, stride));
                    continue;
                }
                let bidx = attr.buffer_index as usize;
                if bidx >= 16 {
                    continue;
                }
                let (vb_token, vb_offset) = enc.vb_binds[bidx];
                if vb_token == 0 {
                    continue;
                }
                let layout = pipe
                    .layouts
                    .get(&attr.buffer_index)
                    .cloned()
                    .unwrap_or_default();
                let stride = if layout.stride != 0 { layout.stride } else { 0 };
                if stride == 0 {
                    continue;
                }
                let buffer_len = match self.objects.get(&vb_token) {
                    Some(Obj::Buffer(b)) => b.inline.as_ref().map(|v| v.len()).unwrap_or(b.length),
                    _ => 0,
                };
                let avail = buffer_len.saturating_sub(vb_offset as usize);
                let full_needed = (max_index as usize + 1).saturating_mul(stride as usize);
                let needed = full_needed.min(avail);
                if self.draw_trace && self.draw_log_budget > 0 && full_needed > avail {
                    self.draw_log_budget -= 1;
                    log!(
                        "[metal-gles] draw vb clamp: max_index={max_index} stride={stride} need={full_needed} avail={avail} vb={vb_token:#x} off={vb_offset}"
                    );
                }
                let mut bytes = self
                    .read_buffer_bytes(vb_token, vb_offset, needed, mem)
                    .unwrap_or_else(|| vec![0u8; needed]);
                if bytes.len() < needed {
                    bytes.resize(needed, 0);
                }
                let bytes = bytes[..needed.min(bytes.len())].to_vec();
                // Align to 4 bytes.
                while combined.len() % 4 != 0 {
                    combined.push(0);
                }
                let base = combined.len();
                combined.extend_from_slice(&bytes);
                slice_bases.insert(attr.buffer_index, (base, stride));
                attr_bindings.push((attr.clone(), base as u64, stride));
            }
            self.vert_dump_draw(
                mem,
                enc,
                &pipe,
                &combined,
                &attr_bindings,
                &indices16,
                &indices32,
                effective_index_type,
            );
            gl::BindBuffer(GL_ARRAY_BUFFER, self.stream_vbo);
            if !combined.is_empty() {
                gl::BufferData(
                    GL_ARRAY_BUFFER,
                    combined.len() as isize,
                    combined.as_ptr() as *const _,
                    GL_STREAM_DRAW,
                );
            }
            for (attr, base, stride) in &attr_bindings {
                let location = attr.location;
                if location >= 16 {
                    continue;
                }
                let Some((size, gl_type, normalized, packed_rev)) = vertex_format_info(attr.format)
                else {
                    if self.warned_vertex_formats.insert(attr.format) {
                        log!("[metal-gles] unsupported vertex format {}", attr.format);
                    }
                    continue;
                };
                let layout = pipe
                    .layouts
                    .get(&attr.buffer_index)
                    .cloned()
                    .unwrap_or_default();
                let offset = (*base + attr.offset as u64) as *const std::ffi::c_void;
                let shader_attr = pipe
                    .vertex
                    .attributes
                    .iter()
                    .find(|a| a.index == location)
                    .map(|a| a.ty.clone());
                let is_int_input = matches!(
                    shader_attr,
                    Some(Ty::Scalar(Scalar::Int))
                        | Some(Ty::Scalar(Scalar::Uint))
                        | Some(Ty::Vector(Scalar::Int, _))
                        | Some(Ty::Vector(Scalar::Uint, _))
                );
                if is_int_input && !normalized && !packed_rev {
                    gl::VertexAttribIPointer(location, size, gl_type, *stride as i32, offset);
                } else {
                    gl::VertexAttribPointer(
                        location,
                        size,
                        gl_type,
                        normalized as u8,
                        *stride as i32,
                        offset,
                    );
                }
                gl::EnableVertexAttribArray(location);
                let divisor = if layout.step_function == 0 {
                    layout.step_rate.max(1)
                } else {
                    0
                };
                gl::VertexAttribDivisor(location, divisor);
            }

            // Index buffer upload & draw.
            gl::BindBuffer(GL_ELEMENT_ARRAY_BUFFER, self.stream_ebo);
            let (idx_ptr, idx_gl_type) = if effective_index_type == 0 {
                gl::BufferData(
                    GL_ELEMENT_ARRAY_BUFFER,
                    (indices16.len() * 2) as isize,
                    indices16.as_ptr() as *const _,
                    GL_STREAM_DRAW,
                );
                (std::ptr::null(), GL_UNSIGNED_SHORT)
            } else {
                gl::BufferData(
                    GL_ELEMENT_ARRAY_BUFFER,
                    (indices32.len() * 4) as isize,
                    indices32.as_ptr() as *const _,
                    GL_STREAM_DRAW,
                );
                (std::ptr::null(), GL_UNSIGNED_INT)
            };
            let gl_prim = match primitive {
                0 => GL_POINTS,
                1 => GL_LINES,
                2 => GL_LINE_STRIP,
                3 => GL_TRIANGLES,
                4 => GL_TRIANGLE_STRIP,
                5 => GL_TRIANGLE_FAN,
                _ => GL_TRIANGLES,
            };
            let delivered_count = if effective_index_type == 0 {
                indices16.len() as i32
            } else {
                indices32.len() as i32
            };
            if instance_count > 1 || base_instance != 0 {
                gl::DrawElementsInstanced(
                    gl_prim,
                    delivered_count,
                    idx_gl_type,
                    idx_ptr,
                    instance_count as i32,
                );
            } else {
                gl::DrawElements(gl_prim, delivered_count, idx_gl_type, idx_ptr);
            }
            if self.textrace {
                self.texwatch_probe(&format!(
                    "post-draw p={primitive} n={delivered_count} prog={}",
                    pipe.program
                ));
            }
            if !self.pix_probes.is_empty() && self.vert_dump_frame == Some(self.frame_no) {
                let dno = self.vert_dump_count.saturating_sub(1);
                let mut parts: Vec<String> = Vec::new();
                for &(px, py) in &self.pix_probes {
                    let gy = enc.target_h as i32 - 1 - py;
                    let mut buf = [0u8; 4];
                    gl::ReadPixels(
                        px,
                        gy,
                        1,
                        1,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        buf.as_mut_ptr() as *mut _,
                    );
                    parts.push(format!(
                        "({px},{py})={:02x}{:02x}{:02x}{:02x}",
                        buf[0], buf[1], buf[2], buf[3]
                    ));
                }
                log!("[pixprobe] d={dno} {}", parts.join(" "));
            }
            if self.vert_dump_frame == Some(self.frame_no)
                && std::env::var("POMEHLE_ARM64_MTL_CAPDRAW").as_deref() == Ok("1")
            {
                let dno = self.vert_dump_count.saturating_sub(1);
                let (tw, th) = (enc.target_w as usize, enc.target_h as usize);
                if tw > 0 && th > 0 && tw <= 4096 && th <= 4096 {
                    let mut buf = vec![0u8; tw * th * 4];
                    gl::ReadPixels(
                        0,
                        0,
                        tw as i32,
                        th as i32,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        buf.as_mut_ptr() as *mut _,
                    );
                    let mut out = Vec::with_capacity(32 + tw * th * 3);
                    out.extend_from_slice(format!("P6\n{tw} {th}\n255\n").as_bytes());
                    for y in (0..th).rev() {
                        for x in 0..tw {
                            let o = (y * tw + x) * 4;
                            out.push(buf[o]);
                            out.push(buf[o + 1]);
                            out.push(buf[o + 2]);
                        }
                    }
                    let path = format!("/tmp/pomehle_cap_f{}_d{dno:02}.ppm", self.frame_no);
                    let _ = std::fs::write(&path, out);
                }
            }
            if self.trace || self.draw_trace {
                let err = gl::GetError();
                if err != 0 && self.draw_log_budget > 0 {
                    self.draw_log_budget -= 1;
                    log!(
                        "[metal-gles] draw GL error {err:#x} prim={primitive} count={index_count} type={index_type} inst={instance_count} program={}",
                        pipe.program
                    );
                }
            }
            let _ = (&mut pipe.attrs, &mut pipe.layouts);
            Ok(())
        })();
        self.objects.insert(enc.pipeline, Obj::RenderPipeline(pipe));
        res
    }
}
