//! Portable Metal-to-Vulkan rendering backend for the ARM64 host.
//!
//! Implements the Metal object model used by Unity's Metal-only iOS builds on
//! top of a small subset of Vulkan 1.1 (MoltenVK on macOS, native Vulkan on
//! Android). Shaders are translated from MSL to GLSL 450 by `arm64_msl` and
//! compiled to SPIR-V in-process with `naga` (pure Rust, no C++ toolchain).
//!
//! Rendering happens in recorded Vulkan command buffers: each Metal command
//! buffer owns VkCommandBuffers created at encoder creation and submitted on
//! `commit`. The drawable texture is an offscreen VkImage; on commit it is
//! read back to RGBA pixels for the existing host window (or, on Android,
//! exposed to the GL direct-present path when available).

use ash::vk::{self, Handle};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use crate::arm64_metal::MetalReply;
use crate::arm64_metal_common::{
    dispatch_attachment, dispatch_blend_state, dispatch_depth_desc, dispatch_pipeline_desc,
    dispatch_render_pass_desc, dispatch_stencil_desc, dispatch_tex_desc, dispatch_vertex_attr_desc,
    dispatch_vertex_desc, dispatch_vertex_layout_desc, is_metal_layer_selector, AttachmentData,
    BlendState, DepthDesc, DrawableData, LayerData, PipelineDescData, RenderPassData, StencilDesc,
    TexDesc, VertexAttrDesc, VertexDescData, VertexLayoutDesc,
};
use crate::arm64_msl::{sanitize_glsl_path, translate_msl, Dialect, Scalar, TranslatedStage, Ty};
use crate::mem64::Mem64;
use crate::objc64::Objc64Runtime;

use self::vk_state::{DrawCall, ReflectedBlock, RenderPassKey, StageTexture, VkState};

#[cfg(target_os = "android")]
pub mod ahb;
mod vk_state;

const HANDLE_BASE: u64 = 0x50_0000_0000;
const SHADOW_BASE: u64 = 0xa_0000_0000;

/// Descriptor binding layout (set 0):
///   0..16   vertex uniform buffers (`buffer(N)` in the vertex shader)
///   16..32  fragment uniform buffers
///   32..48  vertex sampled images
///   48..64  fragment sampled images
///   64..80  vertex samplers
///   80..96  fragment samplers
const VBUF_BASE: u32 = 0;
const FBUF_BASE: u32 = 16;
const VTEX_BASE: u32 = 32;
const FTEX_BASE: u32 = 48;
const VSAMP_BASE: u32 = 64;
const FSAMP_BASE: u32 = 80;
const DESC_BINDING_COUNT: usize = 96;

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
    vk_image: u64,
    vk_view: u64,
    vk_memory: u64,
    vk_format: i32,
    vk_layout: i32,
    vk_aspect: u32,
    vk_layers: u32,
    vk_is_depth: bool,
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
            vk_image: 0,
            vk_view: 0,
            vk_memory: 0,
            vk_format: 0,
            vk_layout: vk::ImageLayout::UNDEFINED.as_raw(),
            vk_aspect: vk::ImageAspectFlags::COLOR.as_raw(),
            vk_layers: 1,
            vk_is_depth: false,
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
    vk_sampler: u64,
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
            vk_sampler: 0,
        }
    }
}

/// Reusable offscreen drawable textures for the CPU-readback path (and for
/// Android devices without AHB import support). Rotating a small pool avoids
/// allocating/freeing a full-screen VkImage every frame.
struct DrawableTexPool {
    width: u32,
    height: u32,
    format: u32,
    tokens: Vec<u64>,
    next: usize,
}

/// Android zero-copy drawable pool: each slot is one AHardwareBuffer imported
/// as both a Vulkan image (rendered by this backend) and a GLES texture
/// (sampled by DirectPresent).
#[cfg(target_os = "android")]
struct AhbPool {
    width: u32,
    height: u32,
    format: u32,
    slots: Vec<(u64, crate::arm64_metal_vulkan::ahb::AhbSlot)>,
    next: usize,
}

#[derive(Clone, Debug)]
struct CommandBufferData {
    presents: Vec<u64>,
    completed: Vec<u64>,
    encoders: Vec<u64>,
}

impl CommandBufferData {
    fn new() -> Self {
        Self {
            presents: Vec::new(),
            completed: Vec::new(),
            encoders: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct UniformUpload {
    binding: u32,
    leaves: Vec<crate::arm64_msl::UniformLeaf>,
}

#[derive(Clone, Debug)]
struct VertexAttrBinding {
    location: u32,
    format: u32,
    offset: u32,
    buffer_index: u32,
}

#[derive(Clone, Copy, Debug)]
enum UboOp {
    /// Direct byte copy (already coalesced across adjacent matching fields).
    CopyBytes {
        src_off: usize,
        dst_off: usize,
        len: usize,
    },
    /// Convert IEEE 754 binary16 scalars to f32.
    HalfToFloat {
        src_off: usize,
        dst_off: usize,
        count: usize,
        src_stride: usize,
        dst_stride: usize,
    },
    /// Convert 1-byte Metal booleans to 4-byte std140 u32.
    BoolToU32 {
        src_off: usize,
        dst_off: usize,
        count: usize,
        src_stride: usize,
        dst_stride: usize,
    },
}

/// Precompiled uniform-block copy plan for one Metal buffer binding.
#[derive(Clone, Debug)]
struct UboPlan {
    binding: u32,
    block_size: usize,
    max_src: usize,
    ops: Vec<UboOp>,
}

impl UboPlan {
    fn write_into(&self, src: &[u8], dst: &mut [u8]) {
        if let [UboOp::CopyBytes {
            src_off: 0,
            dst_off: 0,
            len,
        }] = self.ops.as_slice()
        {
            if *len == dst.len() && *len <= src.len() {
                dst.copy_from_slice(&src[..*len]);
                return;
            }
        }
        dst.fill(0);
        for &op in &self.ops {
            match op {
                UboOp::CopyBytes {
                    src_off,
                    dst_off,
                    len,
                } => {
                    if src_off + len <= src.len() && dst_off + len <= dst.len() {
                        dst[dst_off..dst_off + len].copy_from_slice(&src[src_off..src_off + len]);
                    } else if src_off < src.len() && dst_off < dst.len() {
                        let avail = (src.len() - src_off).min(dst.len() - dst_off).min(len);
                        dst[dst_off..dst_off + avail]
                            .copy_from_slice(&src[src_off..src_off + avail]);
                    }
                }
                UboOp::HalfToFloat {
                    src_off,
                    dst_off,
                    count,
                    src_stride,
                    dst_stride,
                } => {
                    for i in 0..count {
                        let s = src_off + i * src_stride;
                        let d = dst_off + i * dst_stride;
                        write_u32_f32(dst, d, f16_to_f32(read_src_u16(src, s)));
                    }
                }
                UboOp::BoolToU32 {
                    src_off,
                    dst_off,
                    count,
                    src_stride,
                    dst_stride,
                } => {
                    for i in 0..count {
                        let s = src_off + i * src_stride;
                        let d = dst_off + i * dst_stride;
                        let v = u32::from(s < src.len() && src[s] != 0);
                        write_u32(dst, d, v);
                    }
                }
            }
        }
    }
}

/// One shader stage translated and compiled to SPIR-V.
#[derive(Clone, Debug)]
struct CompiledShader {
    stage: TranslatedStage,
    spv: Vec<u32>,
    /// Precompiled UBO copy plans (zero per-draw reflection/string lookup).
    ubo_plans: Vec<UboPlan>,
    /// Pre-sorted, deduplicated texture slot indices (<16) for this stage.
    tex_indices: Vec<u32>,
}

#[derive(Clone, Debug)]
struct PipelineState {
    vertex: CompiledShader,
    fragment: CompiledShader,
    attrs: Vec<VertexAttrBinding>,
    layouts: HashMap<u32, VertexLayoutDesc>,
    blend: BlendState,
    depth_format: u32,
    stencil_format: u32,
    sample_count: u32,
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
    vk_cmd: u64,
    vk_render_pass: u64,
    vk_color_format: i32,
    vk_depth_format: i32,
    pass_active: bool,
    ended: bool,
    /// Buffers created by `setVertexBytes:` / `setFragmentBytes:` that belong
    /// to this encoder and can be dropped once the command buffer is committed.
    internal_buffers: Vec<u64>,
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
            vk_cmd: 0,
            vk_render_pass: 0,
            vk_color_format: 0,
            vk_depth_format: 0,
            pass_active: false,
            ended: false,
            internal_buffers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct LibraryData {
    shader: CompiledShader,
}

#[derive(Clone, Debug)]
struct FunctionData {
    shader: CompiledShader,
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
    RenderPipeline(Arc<PipelineState>),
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
    direct_present: bool,
    latest_present_texture: Option<(usize, usize, u32)>,
    /// (width, height, GL texture, submission slot) of the frame submitted
    /// most recently; presented one frame later so GPU work overlaps the
    /// next guest CPU tick.
    pending_present: Option<(usize, usize, u32, usize)>,
    completed_block_queue: Vec<u64>,
    object_refs: HashMap<u64, u32>,
    released_objects: Vec<u64>,
    /// Stack of per-pool autoreleased tokens; the bottom entry is a fallback
    /// root pool for hosts that drain counters instead of balancing pushes.
    autorelease_pools: Vec<Vec<u64>>,
    dbg_pool_push: u64,
    dbg_pool_pop: u64,
    dbg_autoreleased: u64,
    dbg_buf_created: u64,
    dbg_retained: u64,
    dbg_released: u64,
    /// Last frame number in which each buffer was created or touched/bound.
    /// Buffers that stop being used are reclaimed after a size-dependent idle
    /// grace period, even if the guest's retain count never reaches zero.
    buffer_last_use: HashMap<u64, u64>,
    /// Last frame in which frame-scoped Metal objects (command buffers,
    /// render pass descriptors, attachments, arrays) were messaged.
    transient_last_use: HashMap<u64, u64>,
    pending_texture_destroy: Vec<(u64, TextureData)>,
    dbg_objc_stats: String,
    device_token: u64,
    frame_draws: u64,
    frame_no: u64,
    shader_counter: u32,
    draw_log_budget: u32,
    screen_tex: u64,
    unknown_selectors: HashSet<String>,
    warned_formats: HashSet<u32>,
    warned_vertex_formats: HashSet<u32>,
    vk: Option<VkState>,
    drawable_pool: Option<DrawableTexPool>,
    #[cfg(target_os = "android")]
    ahb_pool: Option<AhbPool>,
    #[cfg(target_os = "android")]
    ahb_failed: bool,
    // Phase-1 profiling (POMEHLE_ARM64_VK_PROFILE=1), reported every 5 s.
    prof: bool,
    prof_start: Instant,
    prof_frames: u64,
    prof_draws: u64,
    prof_encode: f64,
    prof_submit: f64,
    prof_readback: f64,
    prof_desc_allocs: u64,
    prof_upload_bytes: u64,
    prof_staging_allocs: u64,
    prof_cmd_allocs: u64,
    prof_dyn_bytes: u64,
}

impl HostMetal {
    pub fn try_new() -> Result<Self, String> {
        let trace = std::env::var("POMEHLE_ARM64_METAL_TRACE").as_deref() == Ok("1");
        let textrace = std::env::var("POMEHLE_ARM64_MTL_TEXTRACE").as_deref() == Ok("1");
        let draw_trace = std::env::var("POMEHLE_ARM64_METAL_DRAW_TRACE").as_deref() == Ok("1");
        let frame_trace = std::env::var("POMEHLE_ARM64_METAL_FRAMES").as_deref() == Ok("1");
        let dump_shaders = std::env::var("POMEHLE_ARM64_VK_DUMP_SHADERS").as_deref() == Ok("1")
            || std::env::var("POMEHLE_ARM64_GLES_DUMP_SHADERS").as_deref() == Ok("1");
        // Vulkan validation is on by default on macOS (development harness),
        // and opt-in on Android (`POMEHLE_ARM64_VK_VALIDATION=1`).
        let validation = match std::env::var("POMEHLE_ARM64_VK_VALIDATION").ok().as_deref() {
            Some("0") => false,
            Some("1") => true,
            _ => cfg!(all(target_os = "macos", target_arch = "aarch64")),
        };
        let vk = VkState::new(validation)?;
        log!(
            "[metal-vulkan] initialized: {} ({}) validation={}",
            vk.device_name,
            vk.backend_name,
            vk.validation_enabled
        );
        Ok(Self {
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
            pending_present: None,
            completed_block_queue: Vec::new(),
            object_refs: HashMap::new(),
            released_objects: Vec::new(),
            autorelease_pools: vec![Vec::new()],
            dbg_pool_push: 0,
            dbg_pool_pop: 0,
            dbg_autoreleased: 0,
            dbg_buf_created: 0,
            dbg_retained: 0,
            dbg_released: 0,
            buffer_last_use: HashMap::new(),
            transient_last_use: HashMap::new(),
            pending_texture_destroy: Vec::new(),
            dbg_objc_stats: String::new(),
            device_token: 0,
            frame_draws: 0,
            frame_no: 0,
            shader_counter: 0,
            draw_log_budget: 40,
            screen_tex: 0,
            unknown_selectors: HashSet::new(),
            warned_formats: HashSet::new(),
            warned_vertex_formats: HashSet::new(),
            vk: Some(vk),
            drawable_pool: None,
            #[cfg(target_os = "android")]
            ahb_pool: None,
            #[cfg(target_os = "android")]
            ahb_failed: false,
            prof: std::env::var("POMEHLE_ARM64_VK_PROFILE").as_deref() == Ok("1"),
            prof_start: Instant::now(),
            prof_frames: 0,
            prof_draws: 0,
            prof_encode: 0.0,
            prof_submit: 0.0,
            prof_readback: 0.0,
            prof_desc_allocs: 0,
            prof_upload_bytes: 0,
            prof_staging_allocs: 0,
            prof_cmd_allocs: 0,
            prof_dyn_bytes: 0,
        })
    }

    pub fn new_disabled() -> Self {
        Self {
            enabled: false,
            trace: false,
            textrace: false,
            draw_trace: false,
            frame_trace: false,
            dump_shaders: false,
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
            pending_present: None,
            completed_block_queue: Vec::new(),
            object_refs: HashMap::new(),
            released_objects: Vec::new(),
            autorelease_pools: vec![Vec::new()],
            dbg_pool_push: 0,
            dbg_pool_pop: 0,
            dbg_autoreleased: 0,
            dbg_buf_created: 0,
            dbg_retained: 0,
            dbg_released: 0,
            buffer_last_use: HashMap::new(),
            transient_last_use: HashMap::new(),
            pending_texture_destroy: Vec::new(),
            dbg_objc_stats: String::new(),
            device_token: 0,
            frame_draws: 0,
            frame_no: 0,
            shader_counter: 0,
            draw_log_budget: 0,
            screen_tex: 0,
            unknown_selectors: HashSet::new(),
            warned_formats: HashSet::new(),
            warned_vertex_formats: HashSet::new(),
            vk: None,
            drawable_pool: None,
            #[cfg(target_os = "android")]
            ahb_pool: None,
            #[cfg(target_os = "android")]
            ahb_failed: true,
            prof: false,
            prof_start: Instant::now(),
            prof_frames: 0,
            prof_draws: 0,
            prof_encode: 0.0,
            prof_submit: 0.0,
            prof_readback: 0.0,
            prof_desc_allocs: 0,
            prof_upload_bytes: 0,
            prof_staging_allocs: 0,
            prof_cmd_allocs: 0,
            prof_dyn_bytes: 0,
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
        let transient = matches!(
            obj,
            Obj::CommandBuffer(_)
                | Obj::RenderPassDesc(_)
                | Obj::Attachment(_)
                | Obj::ObjectArray(_)
                | Obj::Encoder(_)
                | Obj::PipelineColorAttachment(_)
        );
        self.objects.insert(token, obj);
        if transient {
            self.transient_last_use.insert(token, self.frame_no);
        }
        token
    }

    fn debug_object_counts(&self) -> String {
        let mut counts: HashMap<&'static str, usize> = HashMap::new();
        for obj in self.objects.values() {
            let kind = match obj {
                Obj::Class { .. } => "Class",
                Obj::Unknown => "Unknown",
                Obj::Device => "Device",
                Obj::CommandQueue => "CommandQueue",
                Obj::CommandBuffer(_) => "CommandBuffer",
                Obj::Buffer(b) => {
                    if b.inline.is_some() {
                        "BufferInline"
                    } else {
                        "Buffer"
                    }
                }
                Obj::Texture(_) => "Texture",
                Obj::TexDesc(_) => "TexDesc",
                Obj::Library(_) => "Library",
                Obj::Function(_) => "Function",
                Obj::CompileOptions => "CompileOptions",
                Obj::RenderPipelineDesc(_) => "PipelineDesc",
                Obj::RenderPipeline(_) => "Pipeline",
                Obj::PipelineColorAttachment(_) => "ColorAttachment",
                Obj::DepthStencilDesc(_) => "DepthStencilDesc",
                Obj::DepthStencilState(_) => "DepthStencilState",
                Obj::StencilDesc(_) => "StencilDesc",
                Obj::SamplerDesc(_) => "SamplerDesc",
                Obj::SamplerState(_) => "SamplerState",
                Obj::RenderPassDesc(_) => "RenderPassDesc",
                Obj::Attachment(_) => "Attachment",
                Obj::ObjectArray(_) => "ObjectArray",
                Obj::VertexDesc(_) => "VertexDesc",
                Obj::VertexAttrDesc(_) => "VertexAttrDesc",
                Obj::VertexLayoutDesc(_) => "VertexLayoutDesc",
                Obj::Layer(_) => "Layer",
                Obj::Drawable(_) => "Drawable",
                Obj::Encoder(_) => "Encoder",
            };
            *counts.entry(kind).or_insert(0) += 1;
        }
        let mut items: Vec<(&str, usize)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1));
        let list = items
            .into_iter()
            .take(8)
            .map(|(k, n)| format!("{k}={n}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "{list} ar[push={} pop={} ae={} bc={} r={} rel={}]",
            self.dbg_pool_push,
            self.dbg_pool_pop,
            self.dbg_autoreleased,
            self.dbg_buf_created,
            self.dbg_retained,
            self.dbg_released
        )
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
                for _ in 0..8u8 {
                    let att = self.new_obj(Obj::Attachment(AttachmentData {
                        kind: 0,
                        clear_color: [0.0, 0.0, 0.0, 1.0],
                        ..Default::default()
                    }));
                    colors.push(att);
                }
                for &att in &colors {
                    self.object_refs.insert(att, 1);
                }
                let color_array = self.new_obj(Obj::ObjectArray(colors));
                self.object_refs.insert(color_array, 1);
                let depth = self.new_obj(Obj::Attachment(AttachmentData {
                    kind: 1,
                    clear_depth: 1.0,
                    ..Default::default()
                }));
                self.object_refs.insert(depth, 1);
                let stencil = self.new_obj(Obj::Attachment(AttachmentData {
                    kind: 2,
                    ..Default::default()
                }));
                self.object_refs.insert(stencil, 1);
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
            log!("[metal-vulkan] resolve class {name} -> {token:#x}");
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
            log!("[metal-vulkan] alloc {name} -> {token:?}");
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

    fn drawable_texture(&mut self, width: u32, height: u32, format: u32) -> u64 {
        if let Some(pool) = &mut self.drawable_pool {
            if pool.width == width
                && pool.height == height
                && pool.format == format
                && !pool.tokens.is_empty()
            {
                let idx = pool.next % pool.tokens.len();
                pool.next = (idx + 1) % pool.tokens.len();
                return pool.tokens[idx];
            }
        }
        let make = |this: &mut Self| {
            this.new_obj(Obj::Texture(TextureData::from_desc(&TexDesc {
                width,
                height,
                mip_levels: 1,
                array_length: 1,
                sample_count: 1,
                pixel_format: format,
                texture_type: 2,
                storage_mode: 0,
                usage: 5,
                ..TexDesc::new()
            })))
        };
        let first = make(self);
        let second = make(self);
        self.drawable_pool = Some(DrawableTexPool {
            width,
            height,
            format,
            tokens: vec![first, second],
            next: 1,
        });
        first
    }

    #[cfg(target_os = "android")]
    fn ensure_ahb_pool(&mut self, width: u32, height: u32, format: u32) -> bool {
        if let Some(pool) = &self.ahb_pool {
            if pool.width == width && pool.height == height && pool.format == format {
                return true;
            }
        }
        if self.ahb_failed {
            return false;
        }
        let Some(vk) = self.vk.as_ref() else {
            return false;
        };
        if !vk.ahb_supported() {
            self.ahb_failed = true;
            log!(
                "[metal-vulkan] AHB direct present unsupported on this device; using CPU readback"
            );
            return false;
        }
        let mut raw_slots = Vec::new();
        // Three slots: one being presented through GLES, one in flight on
        // the Vulkan queue, one recording during the next guest tick.
        for _ in 0..3 {
            match crate::arm64_metal_vulkan::ahb::AhbSlot::new(vk, width, height) {
                Ok(slot) => raw_slots.push(slot),
                Err(e) => {
                    log!("[metal-vulkan] AHB direct present unavailable ({e}); using CPU readback");
                    self.ahb_failed = true;
                    return false;
                }
            }
        }
        let mut slots = Vec::new();
        for slot in raw_slots {
            let mut t = TextureData::from_desc(&TexDesc {
                width,
                height,
                mip_levels: 1,
                array_length: 1,
                sample_count: 1,
                pixel_format: format,
                texture_type: 2,
                storage_mode: 0,
                usage: 5,
                ..TexDesc::new()
            });
            t.vk_image = slot.vk_image.as_raw();
            t.vk_view = slot.vk_view.as_raw();
            t.vk_memory = slot.vk_memory.as_raw();
            // AHB is allocated as R8G8B8A8_UNORM; the shader output is RGBA
            // so this also matches DirectPresent's RGBA sampling.
            t.vk_format = vk::Format::R8G8B8A8_UNORM.as_raw();
            t.vk_layout = vk::ImageLayout::UNDEFINED.as_raw();
            t.vk_aspect = vk::ImageAspectFlags::COLOR.as_raw();
            t.vk_layers = 1;
            t.vk_is_depth = false;
            let token = self.new_obj(Obj::Texture(t));
            slots.push((token, slot));
        }
        log!(
            "[metal-vulkan] AHB direct present enabled: {} slots {}x{} fmt=RGBA8",
            slots.len(),
            width,
            height
        );
        self.ahb_pool = Some(AhbPool {
            width,
            height,
            format,
            slots,
            next: 1,
        });
        true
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

    /// AHardwareBuffer-backed GL textures are sampled top-down by GLES, so
    /// DirectPresent must flip V once.
    pub fn frame_texture_flip_y(&self) -> bool {
        self.latest_present_texture.is_some()
    }

    pub fn autorelease_pool_push(&mut self) {
        self.dbg_pool_push += 1;
        self.autorelease_pools.push(Vec::new());
    }

    pub fn autorelease_pool_pop(&mut self) {
        self.dbg_pool_pop += 1;
        if self.autorelease_pools.len() <= 1 {
            return;
        }
        if let Some(tokens) = self.autorelease_pools.pop() {
            for token in tokens {
                self.release_host_object(token);
            }
        }
    }

    fn is_pooled_texture(&self, token: u64) -> bool {
        if token == self.screen_tex {
            return true;
        }
        if let Some(pool) = &self.drawable_pool {
            if pool.tokens.contains(&token) {
                return true;
            }
        }
        #[cfg(target_os = "android")]
        if let Some(pool) = &self.ahb_pool {
            if pool.slots.iter().any(|(t, _)| *t == token) {
                return true;
            }
        }
        false
    }

    fn retain_host_token(&mut self, token: u64) {
        if token == 0 || !self.tracks_refcount(token) {
            return;
        }
        let count = self.object_refs.get(&token).copied().unwrap_or(0);
        if count == 0 {
            self.released_objects.retain(|t| *t != token);
            self.object_refs.insert(token, 1);
        } else {
            self.object_refs.insert(token, count.saturating_add(1));
        }
    }

    fn tracks_refcount(&self, token: u64) -> bool {
        if self.is_pooled_texture(token) {
            return false;
        }
        matches!(
            self.objects.get(&token),
            Some(Obj::Buffer(_))
                | Some(Obj::Texture(_))
                | Some(Obj::TexDesc(_))
                | Some(Obj::RenderPipelineDesc(_))
                | Some(Obj::PipelineColorAttachment(_))
                | Some(Obj::DepthStencilDesc(_))
                | Some(Obj::StencilDesc(_))
                | Some(Obj::SamplerDesc(_))
                | Some(Obj::RenderPassDesc(_))
                | Some(Obj::Attachment(_))
                | Some(Obj::ObjectArray(_))
                | Some(Obj::VertexDesc(_))
                | Some(Obj::VertexAttrDesc(_))
                | Some(Obj::VertexLayoutDesc(_))
                | Some(Obj::Drawable(_))
                | Some(Obj::Encoder(_))
                | Some(Obj::CommandBuffer(_))
                | Some(Obj::CompileOptions)
        )
    }

    fn release_host_object(&mut self, token: u64) {
        if token == 0 || !self.tracks_refcount(token) {
            return;
        }
        self.dbg_released += 1;
        let count = self.object_refs.get(&token).copied().unwrap_or(0);
        if count > 1 {
            self.object_refs.insert(token, count - 1);
        } else if count > 0 {
            self.object_refs.insert(token, 0);
            if !self.released_objects.contains(&token) {
                self.released_objects.push(token);
            }
        }
    }

    fn drop_host_token(&mut self, token: u64) {
        if token == 0 {
            return;
        }
        let Some(obj) = self.objects.remove(&token) else {
            return;
        };
        self.object_refs.remove(&token);
        self.host_objects.remove(&token);
        match obj {
            Obj::Buffer(data) => {
                self.buffer_last_use.remove(&token);
                self.free_shadow(data.guest_ptr, data.length);
            }
            Obj::Texture(t) => {
                if !self.is_pooled_texture(token) && t.vk_image != 0 {
                    self.pending_texture_destroy.push((self.frame_no, t));
                }
            }
            Obj::Attachment(d) => {
                self.release_host_object(d.texture);
                self.release_host_object(d.resolve_texture);
            }

            Obj::Encoder(e) => {
                for &tok in e.vt_textures.iter().chain(e.ft_textures.iter()) {
                    if tok != 0 {
                        self.release_host_object(tok);
                    }
                }
                for child in e.internal_buffers {
                    self.drop_host_token(child);
                }
            }
            Obj::RenderPassDesc(pass) => {
                self.drop_host_token(pass.color_array);
                self.drop_host_token(pass.depth_attachment);
                self.drop_host_token(pass.stencil_attachment);
            }
            Obj::ObjectArray(items) => {
                for item in items {
                    if matches!(
                        self.objects.get(&item),
                        Some(Obj::Attachment(_)) | Some(Obj::PipelineColorAttachment(_))
                    ) && self.object_refs.get(&item).copied().unwrap_or(1) <= 1
                    {
                        self.drop_host_token(item);
                    }
                }
            }
            Obj::CommandBuffer(cb) => {
                for enc in cb.encoders {
                    if let Some(Obj::Encoder(e)) = self.objects.remove(&enc) {
                        for &tok in e.vt_textures.iter().chain(e.ft_textures.iter()) {
                            if tok != 0 {
                                self.release_host_object(tok);
                            }
                        }
                        for child in e.internal_buffers {
                            self.drop_host_token(child);
                        }
                    }
                    self.object_refs.remove(&enc);
                }
            }
            _ => {}
        }
    }

    pub fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
        self.latest_frame.take()
    }

    pub fn take_completed_blocks(&mut self) -> Vec<u64> {
        if let Some(vk) = self.vk.as_mut() {
            let ready = vk.poll_completed_blocks();
            self.completed_block_queue.extend(ready);
        }
        std::mem::take(&mut self.completed_block_queue)
    }

    fn wait_until_completed(&mut self) {
        if let Some(vk) = self.vk.as_mut() {
            unsafe {
                vk.wait_all_submitted();
            }
            let ready = vk.poll_completed_blocks();
            self.completed_block_queue.extend(ready);
        }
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
                .ok_or_else(|| "metal-vulkan shadow recycle: fill failed".to_string())?;
            return Ok(base);
        }
        let base = self.shadow_next;
        mem.map_zeroed_range(base, size)
            .map_err(|e| format!("metal-vulkan shadow map: {e}"))?;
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

    /// Zero-copy view of a guest Metal buffer when backed by native memory or
    /// inline bytes (falls back to owned copy only for non-native Mem64).
    fn read_buffer_slice<'a>(
        objects: &'a HashMap<u64, Obj>,
        token: u64,
        offset: u64,
        len: usize,
        mem: &'a Mem64,
    ) -> Option<Cow<'a, [u8]>> {
        let Obj::Buffer(data) = objects.get(&token)? else {
            return None;
        };
        let start = offset as usize;
        if let Some(inline) = &data.inline {
            if start >= inline.len() {
                return None;
            }
            let n = len.min(inline.len() - start);
            return Some(Cow::Borrowed(&inline[start..start + n]));
        }
        if data.guest_ptr == 0 || start >= data.length {
            return None;
        }
        let n = len.min(data.length - start);
        let addr = data.guest_ptr + offset;
        if let Some(slice) = mem.native_slice(addr, n) {
            return Some(Cow::Borrowed(slice));
        }
        mem.read_bytes(addr, n).map(Cow::Owned)
    }

    fn read_buffer_bytes(
        &self,
        token: u64,
        offset: u64,
        len: usize,
        mem: &Mem64,
    ) -> Option<Vec<u8>> {
        let slice = Self::read_buffer_slice(&self.objects, token, offset, len, mem)?;
        let mut out = slice.into_owned();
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
                "[metal-vulkan] {actual:#x} ({kind}) {selector} args={:x?} v0={:#x} v1={:#x}",
                &args[..args.len().min(6)],
                vectors[0][0],
                vectors[1][0]
            );
        }
        if self.prof && selector != "commit" {
            let started = Instant::now();
            let result = self.dispatch_host(objc, mem, actual, selector, args, vectors, stack_sp);
            self.prof_encode += started.elapsed().as_secs_f64() * 1000.0;
            return Some(result);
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
        if matches!(
            self.objects.get(&receiver),
            Some(Obj::CommandBuffer(_))
                | Some(Obj::RenderPassDesc(_))
                | Some(Obj::Attachment(_))
                | Some(Obj::ObjectArray(_))
                | Some(Obj::Encoder(_))
                | Some(Obj::PipelineColorAttachment(_))
        ) {
            self.transient_last_use.insert(receiver, self.frame_no);
        }

        // ---- object lifetime / generic NSObject selectors ----
        match selector {
            "retain" => {
                self.dbg_retained += 1;
                if self.tracks_refcount(receiver) {
                    let count = self.object_refs.get(&receiver).copied().unwrap_or(0);
                    if count == 0 {
                        if let Some(pos) = self.released_objects.iter().position(|b| *b == receiver)
                        {
                            self.released_objects.remove(pos);
                        }
                        self.object_refs.insert(receiver, 1);
                    } else {
                        self.object_refs.insert(receiver, count.saturating_add(1));
                    }
                }
                return reply(receiver);
            }
            "release" => {
                self.release_host_object(receiver);
                return reply(0);
            }
            "autorelease" => {
                self.dbg_autoreleased += 1;
                if self.tracks_refcount(receiver) {
                    self.autorelease_pools
                        .last_mut()
                        .expect("root pool exists")
                        .push(receiver);
                }
                return reply(receiver);
            }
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
                        log!("[metal-vulkan] unimplemented class selector +[{name} {selector}]");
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
                log!("[metal-vulkan] message {selector} to unimplemented object {receiver:#x}");
            }
            return reply(0);
        }

        if selector == "init" || selector == "new" {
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
                    self.object_refs.insert(token, 1);
                    self.buffer_last_use.insert(token, self.frame_no);
                    self.dbg_buf_created += 1;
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
                    self.object_refs.insert(token, 1);
                    self.buffer_last_use.insert(token, self.frame_no);
                    self.dbg_buf_created += 1;
                    return reply(token);
                }
                "newTextureWithDescriptor:" => {
                    let desc = match self.objects.get(&a0) {
                        Some(Obj::TexDesc(d)) => d.clone(),
                        _ => return Err("newTextureWithDescriptor: bad descriptor".into()),
                    };
                    let token = self.new_obj(Obj::Texture(TextureData::from_desc(&desc)));
                    if !self.is_pooled_texture(token) {
                        self.object_refs.insert(token, 1);
                    }
                    if self.textrace || self.trace || self.draw_trace {
                        log!(
                            "[metal-vulkan] newTexture {token:#x} {}x{} fmt={} mips={} array={} samples={} type={}",
                            desc.width, desc.height, desc.pixel_format, desc.mip_levels,
                            desc.array_length, desc.sample_count, desc.texture_type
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
                    log!("[metal-vulkan] newLibraryWithData unsupported");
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
                    let text = "PomeHLE Vulkan";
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
                    self.dbg_objc_stats = objc.debug_stats();
                    self.commit_command_buffer(receiver, mem.mapped_pages())?;
                    return reply(0);
                }
                "waitUntilCompleted" => {
                    self.wait_until_completed();
                    return reply(0);
                }
                "waitUntilScheduled" => return reply(0),
                "renderCommandEncoderWithDescriptor:" => {
                    return self.create_render_encoder(mem, receiver, a0);
                }
                "blitCommandEncoder" => {
                    let token = self.new_obj(Obj::Encoder(EncoderData::new(receiver, 0, 0, 0)));
                    if let Some(Obj::CommandBuffer(cb)) = self.objects.get_mut(&receiver) {
                        cb.encoders.push(token);
                    }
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
                        self.buffer_last_use.insert(receiver, self.frame_no);
                        return reply(b.guest_ptr);
                    }
                }
                "length" => {
                    if let Some(Obj::Buffer(b)) = self.objects.get(&receiver) {
                        return reply(b.length as u64);
                    }
                }
                "didModifyRange:" => {
                    self.buffer_last_use.insert(receiver, self.frame_no);
                    return reply(0);
                }
                "storageMode" => return reply(0),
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
                    let shader = match self.objects.get(&receiver) {
                        Some(Obj::Library(lib)) => lib.shader.clone(),
                        _ => return reply(0),
                    };
                    let token = self.new_obj(Obj::Function(FunctionData { shader, name }));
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
                    let mut old = 0;
                    if let Some(Obj::ObjectArray(items)) = self.objects.get_mut(&receiver) {
                        let index = a1 as usize;
                        if index < 64 {
                            if items.len() <= index {
                                items.resize(index + 1, 0);
                            }
                            old = items[index];
                            items[index] = a0;
                        }
                    }
                    if old != a0 {
                        self.retain_host_token(a0);
                        self.release_host_object(old);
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
            log!("[metal-vulkan] unimplemented selector {selector} on {kind} ({receiver:#x})");
        }
        Ok(MetalReply::default())
    }
}

impl HostMetal {
    fn dispatch_descriptor(
        &mut self,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
        _mem: &mut Mem64,
    ) -> Result<Option<MetalReply>, String> {
        let a0 = args.first().copied().unwrap_or(0);
        // Handle refcounted attachment texture setters before taking a single
        // mutable borrow of self.objects.
        if matches!(selector, "setTexture:" | "setResolveTexture:") {
            if let Some(Obj::Attachment(d)) = self.objects.get_mut(&receiver) {
                let slot = if selector == "setTexture:" {
                    &mut d.texture
                } else {
                    &mut d.resolve_texture
                };
                let old = *slot;
                *slot = a0;
                if old != a0 {
                    self.retain_host_token(a0);
                    self.release_host_object(old);
                }
                return Ok(Some(MetalReply::default()));
            }
        }
        let scalar = |x0: u64| {
            Some(MetalReply {
                x0,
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
                    "maxAnisotropy" => scalar(s.max_anisotropy as u64),
                    "setCompareFunction:" => {
                        s.compare_func = a0 as u32;
                        Some(MetalReply::default())
                    }
                    "compareFunction" => scalar(s.compare_func as u64),
                    "setLabel:" | "setLodMinClamp:" | "setLodMaxClamp:" | "setBorderColor:" => {
                        Some(MetalReply::default())
                    }
                    _ => None,
                },
                Obj::DepthStencilDesc(d) => dispatch_depth_desc(d, selector, a0),
                Obj::DepthStencilState(_) => {
                    if selector == "setLabel:" {
                        Some(MetalReply::default())
                    } else {
                        None
                    }
                }
                Obj::StencilDesc(s) => dispatch_stencil_desc(s, selector, a0),
                Obj::Attachment(att) => dispatch_attachment(att, selector, a0, vectors),
                Obj::RenderPassDesc(p) => dispatch_render_pass_desc(p, selector, a0),
                Obj::RenderPipelineDesc(p) => dispatch_pipeline_desc(p, selector, a0),
                Obj::PipelineColorAttachment(b) => dispatch_blend_state(b, selector, a0),
                Obj::VertexDesc(v) => dispatch_vertex_desc(v, selector, a0),
                Obj::VertexAttrDesc(v) => dispatch_vertex_attr_desc(v, selector, a0),
                Obj::VertexLayoutDesc(v) => dispatch_vertex_layout_desc(v, selector, a0),
                Obj::Buffer(_) => match selector {
                    "setLabel:" | "didModifyRange:" => Some(MetalReply::default()),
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
            #[cfg(target_os = "android")]
            let mut used_ahb = None;
            #[cfg(target_os = "android")]
            if self.direct_present && self.ensure_ahb_pool(width, height, format) {
                if let Some(pool) = self.ahb_pool.as_mut() {
                    if !pool.slots.is_empty() {
                        let idx = pool.next % pool.slots.len();
                        pool.next = (idx + 1) % pool.slots.len();
                        used_ahb = Some(pool.slots[idx].0);
                    }
                }
            }
            #[cfg(target_os = "android")]
            let tex = match used_ahb {
                Some(t) => t,
                None => self.drawable_texture(width, height, format),
            };
            #[cfg(not(target_os = "android"))]
            let tex = self.drawable_texture(width, height, format);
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
                log!(
                    "[metal-vulkan] nextDrawable {receiver:#x} -> {drawable:#x} tex={tex:#x} {width}x{height} fmt={format}"
                );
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
            | "setOpaque:"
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

    fn get_texture_clone(&self, token: u64) -> Result<TextureData, String> {
        match self.objects.get(&token) {
            Some(Obj::Texture(t)) => Ok(t.clone()),
            _ => Err(format!("texture token {token:#x} missing")),
        }
    }

    fn ensure_texture_token(&mut self, token: u64) -> Result<(), String> {
        let mut t = self.get_texture_clone(token)?;
        if t.vk_image == 0 {
            if let Some(vk) = self.vk.as_mut() {
                vk.ensure_texture(&mut t)?;
            }
            if let Some(Obj::Texture(slot)) = self.objects.get_mut(&token) {
                *slot = t;
            }
        }
        Ok(())
    }

    fn ensure_texture_view(&mut self, token: u64) -> Result<(u64, i32), String> {
        self.ensure_texture_token(token)?;
        let t = self.get_texture_clone(token)?;
        Ok((t.vk_view, t.vk_format))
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
            "textureType" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.texture_type as u64);
                }
            }
            "sampleCount" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.sample_count as u64);
                }
            }
            "storageMode" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.storage_mode as u64);
                }
            }
            "pixelFormat" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.pixel_format as u64);
                }
            }
            "width" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.width as u64);
                }
            }
            "height" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.height as u64);
                }
            }
            "mipmapLevelCount" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.mip_levels as u64);
                }
            }
            "arrayLength" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.vk_layers.max(1) as u64);
                }
            }
            "replaceRegion:mipmapLevel:withBytes:bytesPerRow:" => {
                let region = read_region(mem, a0)?;
                let row = a3 as usize;
                let rows = region.size[1].max(1) as usize;
                let len = row.saturating_mul(rows);
                let pixels = mem
                    .read_bytes(a2, len)
                    .ok_or_else(|| format!("replaceRegion: unreadable {len} bytes at {a2:#x}"))?;
                self.upload_region(receiver, 0, a1 as u32, region, &pixels, row)?;
                return reply(0);
            }
            "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:" => {
                let region = read_region(mem, a0)?;
                let row = a4 as usize;
                let rows = region.size[1].max(1) as usize;
                let len = row.saturating_mul(rows);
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
            "width" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.width as u64);
                }
            }
            "height" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.height as u64);
                }
            }
            "mipmapLevelCount" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.mip_levels as u64);
                }
            }
            "arrayLength" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.array_length as u64);
                }
            }
            "pixelFormat" => {
                if let Some(Obj::Texture(t)) = self.objects.get(&receiver) {
                    return reply(t.pixel_format as u64);
                }
            }
            _ => {}
        }
        let _ = (a5, stack_sp);
        self.unimplemented(selector, receiver)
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
        let vk = self.vk.as_mut().ok_or("vulkan not initialized")?;
        vk.upload_texture_region(&mut t, slice, level, region, pixels, bytes_per_row)?;
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t;
        }
        Ok(())
    }

    fn read_texture_region(
        &mut self,
        tex_token: u64,
        region: Region,
        row: usize,
    ) -> Result<Vec<u8>, String> {
        let mut t = self.get_texture_clone(tex_token)?;
        let w = region.size[0].max(1) as usize;
        let h = region.size[1].max(1) as usize;
        let mut out = vec![0u8; row * h];
        let vk = self.vk.as_mut().ok_or("vulkan not initialized")?;
        vk.read_texture_region(&mut t, region, row, &mut out)?;
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t;
        }
        let _ = w;
        Ok(out)
    }

    unsafe fn create_library(&mut self, source: &str) -> Result<MetalReply, String> {
        let shader = self.compile_shader(source)?;
        let token = self.new_obj(Obj::Library(LibraryData { shader }));
        Ok(MetalReply {
            x0: token,
            ..Default::default()
        })
    }

    unsafe fn compile_shader(&mut self, source: &str) -> Result<CompiledShader, String> {
        let index = self.shader_counter;
        let stage = translate_msl(source, false, Dialect::Vulkan450)
            .map_err(|e| format!("MSL→Vulkan GLSL failed (shader {index}): {e}"))?;
        let spv = self
            .vk
            .as_ref()
            .ok_or("vulkan not initialized")?
            .compile_stage(&stage)?;
        self.shader_counter = self.shader_counter.wrapping_add(1);
        if self.dump_shaders {
            let dir = std::path::Path::new("/tmp/pme_shaders");
            let _ = std::fs::create_dir_all(dir);
            let ext = if stage.is_vertex { "vert" } else { "frag" };
            let _ = std::fs::write(dir.join(format!("vk-{index}.{ext}.glsl")), &stage.glsl);
            let bytes: Vec<u8> = spv.iter().flat_map(|w| w.to_le_bytes()).collect();
            let _ = std::fs::write(dir.join(format!("vk-{index}.{ext}.spv")), bytes);
        }
        if self.trace {
            log!(
                "[metal-vulkan] compiled shader #{index} vertex={} spv_words={} buffers={} textures={} attrs={} varyings={}",
                stage.is_vertex,
                spv.len(),
                stage.buffers.len(),
                stage.textures.len(),
                stage.attributes.len(),
                stage.varyings.len()
            );
        }
        let blocks = self
            .vk
            .as_ref()
            .map(|vk| vk.reflect_uniform_blocks(&stage))
            .unwrap_or_default();
        let ubo_plans = compile_ubo_plans(&stage, &blocks);
        let mut tex_indices: Vec<u32> = stage
            .textures
            .iter()
            .map(|t| t.index)
            .filter(|&i| i < 16)
            .collect();
        tex_indices.sort_unstable();
        tex_indices.dedup();
        Ok(CompiledShader {
            stage,
            spv,
            ubo_plans,
            tex_indices,
        })
    }

    unsafe fn create_pipeline(&mut self, desc_token: u64) -> Result<u64, String> {
        let desc = match self.objects.get(&desc_token) {
            Some(Obj::RenderPipelineDesc(d)) => d.clone(),
            _ => return Err("newRenderPipelineState: bad descriptor".into()),
        };
        let vertex = match self.objects.get(&desc.vertex_fn) {
            Some(Obj::Function(f)) => f.shader.clone(),
            _ => return Err("render pipeline: missing vertex function".into()),
        };
        let fragment = match self.objects.get(&desc.fragment_fn) {
            Some(Obj::Function(f)) => f.shader.clone(),
            _ => return Err("render pipeline: missing fragment function".into()),
        };
        let mut attrs = Vec::new();
        let mut layouts = HashMap::new();
        if let Some(Obj::VertexDesc(vd)) = self.objects.get(&desc.vertex_desc) {
            let attribute_array = vd.attributes;
            let layout_array = vd.layouts;
            if let Some(Obj::ObjectArray(items)) = self.objects.get(&attribute_array) {
                for (loc, token) in items.iter().enumerate() {
                    let Some(Obj::VertexAttrDesc(attr)) = self.objects.get(token) else {
                        continue;
                    };
                    if attr.format == 0 {
                        continue;
                    }
                    attrs.push(VertexAttrBinding {
                        location: loc as u32,
                        format: attr.format,
                        offset: attr.offset,
                        buffer_index: attr.buffer_index,
                    });
                }
            }
            if let Some(Obj::ObjectArray(items)) = self.objects.get(&layout_array) {
                for (index, token) in items.iter().enumerate() {
                    let Some(Obj::VertexLayoutDesc(layout)) = self.objects.get(token) else {
                        continue;
                    };
                    layouts.insert(index as u32, layout.clone());
                }
            }
        }
        let mut blend = BlendState::default();
        if let Some(Obj::ObjectArray(items)) = self.objects.get(&desc.color_array) {
            if let Some(&first) = items.first() {
                if let Some(Obj::PipelineColorAttachment(b)) = self.objects.get(&first) {
                    blend = b.clone();
                }
            }
        }
        if blend.write_mask == 0 {
            blend.write_mask = 0xf;
        }
        let state = PipelineState {
            vertex,
            fragment,
            attrs,
            layouts,
            blend,
            depth_format: desc.depth_format,
            stencil_format: desc.stencil_format,
            sample_count: desc.sample_count.max(1),
        };
        let token = self.new_obj(Obj::RenderPipeline(Arc::new(state)));
        if self.trace {
            log!("[metal-vulkan] created pipeline state {token:#x} desc={desc_token:#x}");
        }
        Ok(token)
    }

    unsafe fn create_render_encoder(
        &mut self,
        _mem: &mut Mem64,
        cb_token: u64,
        pass_token: u64,
    ) -> Result<MetalReply, String> {
        let pass = match self.objects.get(&pass_token) {
            Some(Obj::RenderPassDesc(p)) => p.clone(),
            _ => return Err("renderCommandEncoderWithDescriptor: bad descriptor".into()),
        };
        // Color attachment 0.
        let mut color_att = AttachmentData::default();
        if let Some(Obj::ObjectArray(colors)) = self.objects.get(&pass.color_array) {
            if let Some(&att_token) = colors.first() {
                if let Some(Obj::Attachment(a)) = self.objects.get(&att_token) {
                    color_att = a.clone();
                }
            }
        }
        if color_att.texture == 0 {
            log!("[metal-vulkan] render encoder with no color attachment texture");
            let token = self.new_obj(Obj::Encoder(EncoderData::new(cb_token, 0, 0, 0)));
            if let Some(Obj::CommandBuffer(cb)) = self.objects.get_mut(&cb_token) {
                cb.encoders.push(token);
            }
            return Ok(MetalReply {
                x0: token,
                ..Default::default()
            });
        }
        self.ensure_texture_token(color_att.texture)?;
        let color_tex = self.get_texture_clone(color_att.texture)?;
        let target_w = color_tex.width;
        let target_h = color_tex.height;

        let mut depth_att = AttachmentData::default();
        let mut depth_tex_token = 0u64;
        if let Some(Obj::Attachment(a)) = self.objects.get(&pass.depth_attachment) {
            depth_att = a.clone();
            depth_tex_token = a.texture;
        }
        if depth_tex_token == 0 {
            if let Some(Obj::Attachment(a)) = self.objects.get(&pass.stencil_attachment) {
                if a.texture != 0 {
                    depth_att = a.clone();
                    depth_tex_token = a.texture;
                }
            }
        }
        let mut has_depth = false;
        if depth_tex_token != 0 {
            self.ensure_texture_token(depth_tex_token)?;
            has_depth = true;
        }

        let key = RenderPassKey {
            color_format: color_tex.vk_format,
            color_load: map_load_op(color_att.load_action),
            color_store: map_store_op(color_att.store_action),
            depth_format: if has_depth {
                let dtex = self.get_texture_clone(depth_tex_token)?;
                dtex.vk_format
            } else {
                vk::Format::UNDEFINED.as_raw()
            },
            depth_load: map_load_op(depth_att.load_action),
            depth_store: map_store_op(depth_att.store_action),
        };
        let mut clear_color = [
            color_att.clear_color[0] as f32,
            color_att.clear_color[1] as f32,
            color_att.clear_color[2] as f32,
            color_att.clear_color[3] as f32,
        ];
        if color_att.load_action == 0 {
            clear_color = [0.0; 4];
        }
        let clear_depth = depth_att.clear_depth as f32;
        let clear_stencil = depth_att.clear_stencil;

        let depth_tex_opt = if has_depth {
            Some(self.get_texture_clone(depth_tex_token)?)
        } else {
            None
        };
        let vk = self.vk.as_mut().ok_or("vulkan not initialized")?;
        let bp = vk.begin_render_pass(
            &key,
            &color_tex,
            depth_tex_opt.as_ref(),
            clear_color,
            clear_depth,
            clear_stencil,
            target_w,
            target_h,
        )?;
        let cmd = bp.cmd;

        // Update tracked layouts on the texture objects (final layouts after
        // pass).
        let (color_final, depth_final) = vk.render_pass_layouts(&key);
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&color_att.texture) {
            slot.vk_layout = color_final;
        }
        if has_depth {
            if let Some(Obj::Texture(slot)) = self.objects.get_mut(&depth_tex_token) {
                slot.vk_layout = depth_final;
            }
        }

        let mut enc = EncoderData::new(cb_token, color_att.texture, target_w, target_h);
        enc.has_depth = has_depth;
        enc.vk_cmd = cmd;
        enc.vk_render_pass = bp.render_pass;
        enc.vk_color_format = bp.color_format;
        enc.vk_depth_format = bp.depth_format;
        enc.pass_active = true;
        let token = self.new_obj(Obj::Encoder(enc));
        if let Some(Obj::CommandBuffer(cb)) = self.objects.get_mut(&cb_token) {
            cb.encoders.push(token);
        }
        if self.trace {
            log!(
                "[metal-vulkan] render encoder {token:#x} cb={cb_token:#x} target={:#x} {}x{} depth={has_depth} cmd={cmd:#x}",
                color_att.texture, target_w, target_h
            );
        }
        Ok(MetalReply {
            x0: token,
            ..Default::default()
        })
    }

    fn end_render_encoder(&mut self, receiver: u64) {
        let (cmd, ended, pass_active) = match self.objects.get(&receiver) {
            Some(Obj::Encoder(e)) => (e.vk_cmd, e.ended, e.pass_active),
            _ => return,
        };
        if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
            if e.pass_active {
                e.pass_active = false;
            }
            e.ended = true;
        }
        if cmd != 0 && !ended {
            if let Some(vk) = self.vk.as_mut() {
                unsafe {
                    if pass_active {
                        vk.end_render_pass_raw(cmd);
                    }
                    vk.end_command_buffer_raw(cmd);
                }
            }
            if self.trace && pass_active {
                log!("[metal-vulkan] ended encoder {receiver:#x} cmd={cmd:#x}");
            }
        }
    }

    unsafe fn dispatch_encoder(
        &mut self,
        _objc: &mut Objc64Runtime,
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
        let reply = |x0: u64| {
            Ok(MetalReply {
                x0,
                ..Default::default()
            })
        };
        // Blit-only encoders have no active render pass; only a few selectors
        // matter.
        let is_blit = match self.objects.get(&receiver) {
            Some(Obj::Encoder(e)) => e.target_tex == 0,
            _ => return reply(0),
        };
        if is_blit {
            match selector {
                "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:" =>
                {
                    let src_buf = a0;
                    if matches!(self.objects.get(&src_buf), Some(Obj::Buffer(_))) {
                        self.buffer_last_use.insert(src_buf, self.frame_no);
                    }
                    let src_off = a1;
                    let bpr = a2 as usize;
                    let size_ptr = a4;
                    let dest_tex = args.get(5).copied().unwrap_or(0);
                    let mut words = [0u64; 6];
                    if stack_sp != 0 {
                        if let Some(bytes) = mem.read_bytes(stack_sp, 48) {
                            for (i, w) in words.iter_mut().enumerate() {
                                *w = u64::from_le_bytes(
                                    bytes[i * 8..i * 8 + 8].try_into().unwrap(),
                                );
                            }
                        }
                    }
                    let dest_slice = words[0] as u32;
                    let dest_level = words[1] as u32;
                    let origin_ptr = words[2];
                    let region = if origin_ptr != 0 {
                        let origin = mem
                            .read_bytes(origin_ptr, 24)
                            .map(|b| {
                                [
                                    u64::from_le_bytes(b[0..8].try_into().unwrap()),
                                    u64::from_le_bytes(b[8..16].try_into().unwrap()),
                                    u64::from_le_bytes(b[16..24].try_into().unwrap()),
                                ]
                            })
                            .unwrap_or([0, 0, 0]);
                        let size = if size_ptr != 0 {
                            mem.read_bytes(size_ptr, 24)
                                .map(|b| {
                                    [
                                        u64::from_le_bytes(b[0..8].try_into().unwrap()),
                                        u64::from_le_bytes(b[8..16].try_into().unwrap()),
                                        u64::from_le_bytes(b[16..24].try_into().unwrap()),
                                    ]
                                })
                                .unwrap_or([1, 1, 1])
                        } else {
                            [1, 1, 1]
                        };
                        Region {
                            origin,
                            size,
                            depth: 1,
                        }
                    } else {
                        let size = if size_ptr != 0 {
                            mem.read_bytes(size_ptr, 24)
                                .map(|b| {
                                    [
                                        u64::from_le_bytes(b[0..8].try_into().unwrap()),
                                        u64::from_le_bytes(b[8..16].try_into().unwrap()),
                                        u64::from_le_bytes(b[16..24].try_into().unwrap()),
                                    ]
                                })
                                .unwrap_or([1, 1, 1])
                        } else {
                            [1, 1, 1]
                        };
                        Region {
                            origin: [0, 0, 0],
                            size,
                            depth: 1,
                        }
                    };
                    let w = region.size[0].max(1) as usize;
                    let h = region.size[1].max(1) as usize;
                    let row = if bpr == 0 { w * 4 } else { bpr };
                    let len = row.saturating_mul(h);
                    let pixels = self
                        .read_buffer_bytes(src_buf, src_off, len, mem)
                        .unwrap_or_default();
                    if pixels.len() >= len && len > 0 {
                        self.upload_region(dest_tex, dest_slice, dest_level, region, &pixels, row)?;
                    }
                    return reply(0);
                }
                "fillBuffer:range:value:" => return reply(0),
                "generateMipmapsForTexture:" => return reply(0),
                "endEncoding" => {
                    self.end_render_encoder(receiver);
                    return reply(0);
                }
                _ => return reply(0),
            }
        }
        match selector {
            "setVertexBuffer:offset:atIndex:" => {
                self.set_buffer_bind(receiver, true, a0, a1, a2);
                return reply(0);
            }
            "setFragmentBuffer:offset:atIndex:" => {
                self.set_buffer_bind(receiver, false, a0, a1, a2);
                return reply(0);
            }
            "setVertexBufferOffset:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    let idx = a1 as usize;
                    if idx < 16 {
                        e.vb_binds[idx].1 = a0;
                    }
                }
                return reply(0);
            }
            "setVertexBufferOffset:attributeStride:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    let idx = a2 as usize;
                    if idx < 16 {
                        e.vb_binds[idx].1 = a0;
                    }
                }
                return reply(0);
            }
            "setFragmentBufferOffset:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    let idx = a1 as usize;
                    if idx < 16 {
                        e.fb_binds[idx].1 = a0;
                    }
                }
                return reply(0);
            }
            "setVertexBuffer:attributeStride:offset:atIndex:" => {
                self.set_buffer_bind(receiver, true, a0, a2, a3);
                return reply(0);
            }
            "setVertexBytes:length:atIndex:" | "setFragmentBytes:length:atIndex:" => {
                let token = self.create_internal_buffer(
                    mem.read_bytes(a0, a1 as usize).unwrap_or_default(),
                );
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.internal_buffers.push(token);
                }
                self.set_buffer_bind(receiver, selector.starts_with("setVertex"), token, 0, a2);
                return reply(0);
            }
            "setVertexTexture:atIndex:" => {
                let old = if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if (a1 as usize) < 16 {
                        let old = e.vt_textures[a1 as usize];
                        e.vt_textures[a1 as usize] = a0;
                        old
                    } else {
                        0
                    }
                } else {
                    0
                };
                if old != a0 {
                    self.retain_host_token(a0);
                    self.release_host_object(old);
                }
                return reply(0);
            }
            "setFragmentTexture:atIndex:" => {
                let old = if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if (a1 as usize) < 16 {
                        let old = e.ft_textures[a1 as usize];
                        e.ft_textures[a1 as usize] = a0;
                        old
                    } else {
                        0
                    }
                } else {
                    0
                };
                if old != a0 {
                    self.retain_host_token(a0);
                    self.release_host_object(old);
                }
                return reply(0);
            }
            "setVertexTextures:withRange:" | "setFragmentTextures:withRange:" => {
                // Metal takes a C array of object pointers here, not an
                // NSArray.
                let is_vertex = selector.starts_with("setVertex");
                let first = a1 as usize;
                let count = (a2 as usize).min(16usize.saturating_sub(first));
                let raw = mem.read_bytes(a0, count * 8).unwrap_or_default();
                let mut old_tokens = Vec::new();
                let mut new_tokens = Vec::new();
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    for i in 0..(count.min(raw.len() / 8)) {
                        let tok = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
                        let slot = if is_vertex {
                            &mut e.vt_textures[first + i]
                        } else {
                            &mut e.ft_textures[first + i]
                        };
                        if *slot != tok {
                            old_tokens.push(*slot);
                            new_tokens.push(tok);
                            *slot = tok;
                        }
                    }
                }
                for old in old_tokens {
                    self.release_host_object(old);
                }
                for tok in new_tokens {
                    self.retain_host_token(tok);
                }
                return reply(0);
            }
            "setVertexSamplerState:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if (a1 as usize) < 16 {
                        e.vt_samplers[a1 as usize] = a0;
                    }
                }
                return reply(0);
            }
            "setFragmentSamplerState:atIndex:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if (a1 as usize) < 16 {
                        e.ft_samplers[a1 as usize] = a0;
                    }
                }
                return reply(0);
            }
            "setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:"
            | "setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:" => {
                let is_vertex = selector.starts_with("setVertex");
                let idx = a3 as usize;
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    if idx < 16 {
                        if is_vertex {
                            e.vt_samplers[idx] = a0;
                        } else {
                            e.ft_samplers[idx] = a0;
                        }
                    }
                }
                return reply(0);
            }
            "setVertexSamplerStates:withRange:" | "setFragmentSamplerStates:withRange:" => {
                let is_vertex = selector.starts_with("setVertex");
                let first = a1 as usize;
                let count = (a2 as usize).min(16usize.saturating_sub(first));
                let raw = mem.read_bytes(a0, count * 8).unwrap_or_default();
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    for i in 0..(count.min(raw.len() / 8)) {
                        let tok = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
                        if is_vertex {
                            e.vt_samplers[first + i] = tok;
                        } else {
                            e.ft_samplers[first + i] = tok;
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
            "setStencilReferenceValue:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.stencil_ref = a0 as u32;
                }
                return reply(0);
            }
            "setStencilFrontReferenceValue:backReferenceValue:" => {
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
                        f32::from_bits(a0 as u32),
                        f32::from_bits(a1 as u32),
                        f32::from_bits(a2 as u32),
                    ];
                }
                return reply(0);
            }
            "setBlendColorRed:green:blue:alpha:" => {
                if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                    e.blend_color = [
                        f32::from_bits(a0 as u32),
                        f32::from_bits(a1 as u32),
                        f32::from_bits(a2 as u32),
                        f32::from_bits(a3 as u32),
                    ];
                }
                return reply(0);
            }
            "setViewport:" => {
                let ptr = if a0 != 0 {
                    a0
                } else {
                    let words = vectors;
                    let _ = words;
                    0
                };
                if ptr != 0 {
                    if let Some(bytes) = mem.read_bytes(ptr, 48) {
                        let mut vp = [0f64; 6];
                        for (i, v) in vp.iter_mut().enumerate() {
                            *v = f64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
                        }
                        if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                            e.viewport = vp;
                            e.viewport_set = true;
                        }
                    }
                } else {
                    // Passed as four doubles in vector registers.
                    let vp = [
                        f64::from_bits(vectors[0][0]),
                        f64::from_bits(vectors[0][1]),
                        f64::from_bits(vectors[1][0]),
                        f64::from_bits(vectors[1][1]),
                        f64::from_bits(vectors[2][0]),
                        f64::from_bits(vectors[2][1]),
                    ];
                    if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                        e.viewport = vp;
                        e.viewport_set = true;
                    }
                }
                return reply(0);
            }
            "setScissorRect:" => {
                if let Some(bytes) = mem.read_bytes(a0, 32) {
                    let mut r = [0i32; 4];
                    for (i, v) in r.iter_mut().enumerate() {
                        *v = i32::from_le_bytes(bytes[i * 8..i * 8 + 4].try_into().unwrap());
                    }
                    if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
                        e.scissor = r;
                        e.scissor_set = true;
                    }
                }
                return reply(0);
            }
            "setDepthClipMode:" => return reply(0),
            "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:" => {
                self.draw_indexed(mem, receiver, args, stack_sp, false)?;
                return reply(0);
            }
            "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:" => {
                self.draw_indexed(mem, receiver, args, stack_sp, false)?;
                return reply(0);
            }
            "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:baseVertex:baseInstance:" => {
                self.draw_indexed(mem, receiver, args, stack_sp, true)?;
                return reply(0);
            }
            "drawPrimitives:vertexStart:vertexCount:instanceCount:" => {
                if self.draw_log_budget > 0 {
                    self.draw_log_budget -= 1;
                    log!("[metal-vulkan] non-indexed draw not implemented");
                }
                return reply(0);
            }
            "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:" => {
                if self.draw_log_budget > 0 {
                    self.draw_log_budget -= 1;
                    log!("[metal-vulkan] blit copyFromTexture not implemented yet");
                }
                return reply(0);
            }
            "popDebugGroup" | "pushDebugGroup:" => return reply(0),
            "endEncoding" => {
                self.end_render_encoder(receiver);
                return reply(0);
            }
            _ => {}
        }
        let _ = a4;
        self.unimplemented(selector, receiver)
    }

    fn set_buffer_bind(
        &mut self,
        receiver: u64,
        vertex: bool,
        token: u64,
        offset: u64,
        index: u64,
    ) {
        if let Some(Obj::Buffer(_)) = self.objects.get(&token) {
            self.buffer_last_use.insert(token, self.frame_no);
        }
        if let Some(Obj::Encoder(e)) = self.objects.get_mut(&receiver) {
            let idx = index as usize;
            if idx < 16 {
                if vertex {
                    e.vb_binds[idx] = (token, offset);
                } else {
                    e.fb_binds[idx] = (token, offset);
                }
            }
        }
    }

    fn cleanup_released_objects(&mut self) {
        let released = std::mem::take(&mut self.released_objects);
        for token in released {
            if self.object_refs.get(&token).copied().unwrap_or(0) != 0 {
                continue;
            }
            self.drop_host_token(token);
        }
        // Reclaim host-side buffers that stopped being touched. Unity's Metal
        // path creates short-lived uniform buffers whose retain count drifts
        // upward, and occasional 4 MB staging buffers; without idle reclamation
        // RSS grows unbounded even though the GPU workload is constant.
        let frame = self.frame_no;
        let mut evict = Vec::new();
        for (&token, &last_use) in &self.buffer_last_use {
            let len = match self.objects.get(&token) {
                Some(Obj::Buffer(b)) => b.length,
                _ => {
                    evict.push(token);
                    continue;
                }
            };
            let age = frame.wrapping_sub(last_use);
            let limit = if len >= (1 << 20) { 12 } else { 120 };
            if age > limit {
                evict.push(token);
            }
        }
        for token in evict {
            self.buffer_last_use.remove(&token);
            self.drop_host_token(token);
        }
        // Frame-scoped Metal objects are created once per frame by Unity's
        // Metal plug-in. Guest retain/release messages are balanced except for
        // the initial ownership, which the guest never releases, so reclaim
        // objects that have not been touched for several frames and are not
        // referenced by a live render-pass descriptor.
        let mut protected: HashSet<u64> = HashSet::new();
        for obj in self.objects.values() {
            if let Obj::RenderPassDesc(pass) = obj {
                protected.insert(pass.color_array);
                protected.insert(pass.depth_attachment);
                protected.insert(pass.stencil_attachment);
                if let Some(Obj::ObjectArray(items)) = self.objects.get(&pass.color_array) {
                    protected.extend(items.iter().copied());
                }
            }
        }
        let mut transient_evict = Vec::new();
        let transient_keys: Vec<u64> = self.transient_last_use.keys().copied().collect();
        for token in transient_keys {
            let live = matches!(
                self.objects.get(&token),
                Some(Obj::CommandBuffer(_))
                    | Some(Obj::RenderPassDesc(_))
                    | Some(Obj::Attachment(_))
                    | Some(Obj::ObjectArray(_))
                    | Some(Obj::Encoder(_))
                    | Some(Obj::PipelineColorAttachment(_))
            );
            if !live {
                transient_evict.push(token);
                continue;
            }
            let last_use = self.transient_last_use.get(&token).copied().unwrap_or(0);
            let age = frame.wrapping_sub(last_use);
            if age > 8 && !protected.contains(&token) {
                transient_evict.push(token);
            }
        }
        for token in transient_evict {
            self.transient_last_use.remove(&token);
            self.drop_host_token(token);
        }
        if !self.pending_texture_destroy.is_empty() {
            let mut keep = Vec::new();
            let mut ready = Vec::new();
            for (dropped_frame, t) in self.pending_texture_destroy.drain(..) {
                if frame.wrapping_sub(dropped_frame) >= 6 {
                    ready.push(t);
                } else {
                    keep.push((dropped_frame, t));
                }
            }
            self.pending_texture_destroy = keep;
            if let Some(vk) = self.vk.as_mut() {
                for t in &ready {
                    unsafe {
                        vk.destroy_texture(t);
                    }
                }
            }
        }
    }

    unsafe fn commit_command_buffer(
        &mut self,
        cb_token: u64,
        mem_pages: usize,
    ) -> Result<(), String> {
        let (presents, completed, encoders) = match self.objects.get(&cb_token) {
            Some(Obj::CommandBuffer(cb)) => (
                cb.presents.clone(),
                cb.completed.clone(),
                cb.encoders.clone(),
            ),
            _ => return Ok(()),
        };
        // End any encoder that is still recording.
        for &enc in &encoders {
            self.end_render_encoder(enc);
        }
        let mut cmds = Vec::new();
        for &enc in &encoders {
            if let Some(Obj::Encoder(e)) = self.objects.remove(&enc) {
                if e.vk_cmd != 0 {
                    cmds.push(vk::CommandBuffer::from_raw(e.vk_cmd));
                }
                // Release textures retained by this encoder's bindings.
                for &tok in e.vt_textures.iter().chain(e.ft_textures.iter()) {
                    self.release_host_object(tok);
                }
                // Drop per-encoder `setVertexBytes:`/`setFragmentBytes:`
                // buffers;
                // their data has already been copied into the frame slot's
                // dynamic staging ring.
                for token in e.internal_buffers {
                    self.objects.remove(&token);
                }
            }
        }
        let mut submit_ms = 0.0f64;
        let mut readback_ms = 0.0f64;
        let mut submitted_slot = usize::MAX;
        if let Some(vk) = self.vk.as_mut() {
            if !cmds.is_empty() {
                let t0 = Instant::now();
                // Submit asynchronously on the frame-ring slot; the fence is
                // waited later (presentation/readback or slot reuse).
                submitted_slot = vk.submit_async(&cmds, completed.clone())?;
                submit_ms = t0.elapsed().as_secs_f64() * 1000.0;
            }
        }
        if let Some(Obj::CommandBuffer(cb)) = self.objects.get_mut(&cb_token) {
            cb.encoders.clear();
        }
        let commit_draws = self.frame_draws;
        self.frame_draws = 0;
        self.frame_no = self.frame_no.wrapping_add(1);
        if !presents.is_empty() {
            // Android zero-copy path: present the GL texture backed by the
            // AHB that Vulkan just rendered into (no CPU readback at all).
            #[cfg(target_os = "android")]
            let mut direct_tex: Option<(usize, usize, u32)> = None;
            #[cfg(target_os = "android")]
            if self.direct_present {
                if let Some(pool) = &self.ahb_pool {
                    for &drawable in &presents {
                        if let Some(Obj::Drawable(d)) = self.objects.get(&drawable) {
                            if let Some((_, slot)) =
                                pool.slots.iter().find(|(tok, _)| *tok == d.texture)
                            {
                                direct_tex =
                                    Some((d.width as usize, d.height as usize, slot.gl_texture));
                                break;
                            }
                        }
                    }
                }
            }
            #[cfg(target_os = "android")]
            let did_direct = direct_tex.is_some();
            #[cfg(not(target_os = "android"))]
            let did_direct = false;
            #[cfg(target_os = "android")]
            if let Some((w, h, gl_tex)) = direct_tex {
                // Double-buffered presentation: show the previous frame while
                // the frame just submitted renders on the GPU.
                if self.latest_present_texture.is_none() && self.pending_present.is_none() {
                    if submitted_slot != usize::MAX {
                        let t0 = Instant::now();
                        if let Some(vk) = self.vk.as_mut() {
                            vk.wait_slot(submitted_slot)?;
                        }
                        submit_ms += t0.elapsed().as_secs_f64() * 1000.0;
                    }
                    self.latest_present_texture = Some((w, h, gl_tex));
                } else {
                    if let Some((pw, ph, pgl, pslot)) = self.pending_present.take() {
                        if pslot != usize::MAX {
                            let t0 = Instant::now();
                            if let Some(vk) = self.vk.as_mut() {
                                vk.wait_slot(pslot)?;
                            }
                            submit_ms += t0.elapsed().as_secs_f64() * 1000.0;
                        }
                        self.latest_present_texture = Some((pw, ph, pgl));
                    }
                    self.pending_present = Some((w, h, gl_tex, submitted_slot));
                }
            }
            if !did_direct {
                // CPU readback needs the rendered image complete first.
                if submitted_slot != usize::MAX {
                    let t0 = Instant::now();
                    if let Some(vk) = self.vk.as_mut() {
                        vk.wait_slot(submitted_slot)?;
                    }
                    submit_ms += t0.elapsed().as_secs_f64() * 1000.0;
                }
                let t0 = Instant::now();
                let mut first_frame: Option<(usize, usize, Vec<u8>)> = None;
                for &drawable in &presents {
                    if let Some((w, h, rgba)) = self.read_drawable_frame(drawable) {
                        if first_frame.is_none() {
                            first_frame = Some((w, h, rgba));
                        }
                    }
                }
                readback_ms = t0.elapsed().as_secs_f64() * 1000.0;
                if let Some(frame) = first_frame {
                    self.latest_frame = Some(frame);
                    self.latest_present_texture = None;
                }
            }
        }
        if cmds.is_empty() {
            self.completed_block_queue.extend(completed);
        }
        self.cleanup_released_objects();
        if self.prof {
            self.prof_frames += 1;
            self.prof_draws += commit_draws;
            self.prof_submit += submit_ms;
            self.prof_readback += readback_ms;
            if let Some(vk) = self.vk.as_mut() {
                let (desc, upload, staging, cmds, dynb) = vk.take_profile_counters();
                self.prof_desc_allocs += desc;
                self.prof_upload_bytes += upload;
                self.prof_staging_allocs += staging;
                self.prof_cmd_allocs += cmds;
                self.prof_dyn_bytes += dynb;
            }
            let elapsed = self.prof_start.elapsed().as_secs_f64();
            if elapsed >= 5.0 {
                let n = self.prof_frames.max(1) as f64;
                if let Some(vk) = self.vk.as_ref() {
                    log!(
                        "[metal-vulkan] debug: pages={} objects={} [{}] {} objc[{}] pending_tex_destroy={}",
                        mem_pages,
                        self.objects.len(),
                        self.debug_object_counts(),
                        vk.debug_state(),
                        self.dbg_objc_stats,
                        self.pending_texture_destroy.len()
                    );
                }
                log!(
                    "[metal-vulkan] profile: {:.1} frames/s; per frame: encode={:.2}ms submit_wait={:.2}ms readback={:.2}ms draws={:.1} desc={:.1} upload={:.0}KB staging={:.1} cmds={:.1} dyn={:.0}KB",
                    n / elapsed,
                    self.prof_encode / n,
                    self.prof_submit / n,
                    self.prof_readback / n,
                    self.prof_draws as f64 / n,
                    self.prof_desc_allocs as f64 / n,
                    self.prof_upload_bytes as f64 / n / 1024.0,
                    self.prof_staging_allocs as f64 / n,
                    self.prof_cmd_allocs as f64 / n,
                    self.prof_dyn_bytes as f64 / n / 1024.0
                );
                self.prof_start = Instant::now();
                self.prof_frames = 0;
                self.prof_draws = 0;
                self.prof_encode = 0.0;
                self.prof_submit = 0.0;
                self.prof_readback = 0.0;
                self.prof_desc_allocs = 0;
                self.prof_upload_bytes = 0;
                self.prof_staging_allocs = 0;
                self.prof_cmd_allocs = 0;
                self.prof_dyn_bytes = 0;
                if let Some(vk) = self.vk.as_mut() {
                    vk.take_profile_counters();
                }
            }
        }
        Ok(())
    }

    fn read_drawable_frame(&mut self, drawable: u64) -> Option<(usize, usize, Vec<u8>)> {
        let (tex_token, width, height) = match self.objects.get(&drawable) {
            Some(Obj::Drawable(d)) => (d.texture, d.width, d.height),
            _ => return None,
        };
        if tex_token == 0 {
            return None;
        }
        let mut t = self.get_texture_clone(tex_token).ok()?;
        let vk = self.vk.as_mut()?;
        let rgba = vk.read_texture_rgba_top_down(&mut t, width, height).ok()?;
        if let Some(Obj::Texture(slot)) = self.objects.get_mut(&tex_token) {
            *slot = t;
        }
        Some((width as usize, height as usize, rgba))
    }
}

#[derive(Clone, Copy, Debug)]
struct Region {
    origin: [u64; 3],
    size: [u64; 3],
    depth: u32,
}

fn read_region(mem: &Mem64, ptr: u64) -> Result<Region, String> {
    let bytes = mem
        .read_bytes(ptr, 48)
        .ok_or_else(|| format!("unreadable MTLRegion at {ptr:#x}"))?;
    let mut vals = [0u64; 6];
    for (i, v) in vals.iter_mut().enumerate() {
        *v = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
    }
    Ok(Region {
        origin: [vals[0], vals[1], vals[2]],
        size: [vals[3], vals[4], vals[5]],
        depth: 1,
    })
}

fn map_load_op(action: u64) -> i32 {
    // Metal: 0 = DontCare, 1 = Load, 2 = Clear. Preserve contents on DontCare
    // (matches the GLES backend, which never clears unless action == Clear).
    if action == 2 {
        vk::AttachmentLoadOp::CLEAR.as_raw()
    } else {
        vk::AttachmentLoadOp::LOAD.as_raw()
    }
}

fn map_store_op(_action: u64) -> i32 {
    // The GLES backend always keeps attachment contents; do the same here.
    vk::AttachmentStoreOp::STORE.as_raw()
}
impl HostMetal {
    unsafe fn draw_indexed(
        &mut self,
        mem: &Mem64,
        encoder_token: u64,
        args: &[u64],
        stack_sp: u64,
        has_base_args: bool,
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
        let result = self.draw_indexed_inner(mem, &mut enc, args, stack_sp, has_base_args);
        self.objects.insert(encoder_token, Obj::Encoder(enc));
        result
    }

    unsafe fn draw_indexed_inner(
        &mut self,
        mem: &Mem64,
        enc: &mut EncoderData,
        args: &[u64],
        stack_sp: u64,
        has_base_args: bool,
    ) -> Result<(), String> {
        let primitive = args.first().copied().unwrap_or(3);
        let index_count = args.get(1).copied().unwrap_or(0) as u32;
        let index_type = args.get(2).copied().unwrap_or(0);
        let index_buffer = args.get(3).copied().unwrap_or(0);
        let index_offset = args.get(4).copied().unwrap_or(0);
        let instance_count = if args.len() > 5 {
            args[5].max(1) as u32
        } else {
            1
        };
        let mut base_vertex: u64 = 0;
        let mut base_instance: u32 = 0;
        if has_base_args {
            if args.len() > 6 {
                base_vertex = args[6];
            }
            if args.len() > 7 {
                base_instance = args[7] as u32;
            }
            if stack_sp != 0 {
                if let Some(sb) = mem.read_bytes(stack_sp, 16) {
                    if sb.len() == 16 {
                        base_vertex = u64::from_le_bytes(sb[0..8].try_into().unwrap());
                        base_instance = u32::from_le_bytes(sb[8..12].try_into().unwrap());
                    }
                }
            }
        }
        if index_count == 0 || enc.pipeline == 0 || enc.vk_cmd == 0 || !enc.pass_active {
            return Ok(());
        }
        let pipe = match self.objects.get(&enc.pipeline) {
            Some(Obj::RenderPipeline(p)) => Arc::clone(p),
            _ => return Ok(()),
        };
        let depth_state = match self.objects.get(&enc.depth_state) {
            Some(Obj::DepthStencilState(d)) => Some(*d),
            _ => None,
        };
        let front_stencil = depth_state.and_then(|ds| {
            if ds.front_stencil != 0 {
                if let Some(Obj::StencilDesc(s)) = self.objects.get(&ds.front_stencil) {
                    return Some(*s);
                }
            }
            None
        });
        let back_stencil = depth_state.and_then(|ds| {
            if ds.back_stencil != 0 {
                if let Some(Obj::StencilDesc(s)) = self.objects.get(&ds.back_stencil) {
                    return Some(*s);
                }
            }
            None
        });
        let color_format = match self.objects.get(&enc.target_tex) {
            Some(Obj::Texture(t)) => vk::Format::from_raw(t.vk_format),
            _ => return Err(format!("unknown texture token {:#x}", enc.target_tex)),
        };
        let depth_format = if enc.vk_depth_format != 0 {
            vk::Format::from_raw(enc.vk_depth_format)
        } else {
            vk::Format::UNDEFINED
        };

        // ----- resolve textures & samplers before mutably borrowing vk -----
        let mut textures = [StageTexture::default(); 32];
        let mut tex_count = 0usize;
        for &idx in &pipe.vertex.tex_indices {
            if tex_count >= textures.len() {
                break;
            }
            let view = self.texture_view_or_dummy(enc.vt_textures[idx as usize]);
            let sampler = self.sampler_or_default(enc.vt_samplers[idx as usize]);
            textures[tex_count] = StageTexture {
                image_binding: VTEX_BASE + idx,
                sampler_binding: VSAMP_BASE + idx,
                view,
                sampler,
            };
            tex_count += 1;
        }
        for &idx in &pipe.fragment.tex_indices {
            if tex_count >= textures.len() {
                break;
            }
            let view = self.texture_view_or_dummy(enc.ft_textures[idx as usize]);
            let sampler = self.sampler_or_default(enc.ft_samplers[idx as usize]);
            textures[tex_count] = StageTexture {
                image_binding: FTEX_BASE + idx,
                sampler_binding: FSAMP_BASE + idx,
                view,
                sampler,
            };
            tex_count += 1;
        }

        // ----- indices: zero-copy scan + direct stage into dyn_buf -----
        let isize_bytes = if index_type == 0 { 2usize } else { 4usize };
        let req_idx_bytes = index_count as usize * isize_bytes;
        let Some(raw_idx) = Self::read_buffer_slice(
            &self.objects,
            index_buffer,
            index_offset,
            req_idx_bytes,
            mem,
        ) else {
            if self.draw_log_budget > 0 {
                self.draw_log_budget -= 1;
                log!(
                    "[metal-vulkan] draw skipped: index buffer {index_buffer:#x} unreadable (off={index_offset} count={index_count} type={index_type})"
                );
            }
            return Ok(());
        };
        if raw_idx.len() < req_idx_bytes {
            if self.draw_log_budget > 0 {
                self.draw_log_budget -= 1;
                log!(
                    "[metal-vulkan] draw skipped: index buffer {index_buffer:#x} truncated (off={index_offset} count={index_count} type={index_type})"
                );
            }
            return Ok(());
        }
        let idx_slice = &raw_idx[..req_idx_bytes];
        let mut max_index: u32 = 0;
        if index_type == 0 {
            for c in idx_slice.chunks_exact(2) {
                let v = u16::from_le_bytes([c[0], c[1]]) as u32;
                if v > max_index {
                    max_index = v;
                }
            }
        } else {
            for c in idx_slice.chunks_exact(4) {
                let v = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                if v > max_index {
                    max_index = v;
                }
            }
        }
        let max_vertex = (max_index as i64 + base_vertex as i64).max(0) as usize;
        let is_fan = primitive == 5;
        let fan_buf: Vec<u8>;
        let (final_idx_bytes, final_index_count): (&[u8], u32) = if is_fan && index_count >= 3 {
            let tri_count = (index_count as usize - 2) * 3;
            let mut out = Vec::with_capacity(tri_count * isize_bytes);
            if index_type == 0 {
                let first = &idx_slice[0..2];
                for i in 1..(index_count as usize - 1) {
                    out.extend_from_slice(first);
                    out.extend_from_slice(&idx_slice[i * 2..i * 2 + 2]);
                    out.extend_from_slice(&idx_slice[(i + 1) * 2..(i + 1) * 2 + 2]);
                }
            } else {
                let first = &idx_slice[0..4];
                for i in 1..(index_count as usize - 1) {
                    out.extend_from_slice(first);
                    out.extend_from_slice(&idx_slice[i * 4..i * 4 + 4]);
                    out.extend_from_slice(&idx_slice[(i + 1) * 4..(i + 1) * 4 + 4]);
                }
            }
            fan_buf = out;
            (&fan_buf, tri_count as u32)
        } else {
            (idx_slice, index_count)
        };
        if final_index_count == 0 {
            return Ok(());
        }

        // Split borrow: `self.vk` and `self.objects` are independent fields, so
        // we can stream directly from guest RAM into the Vulkan dynamic staging
        // buffer with ZERO intermediate heap allocations!
        let vk = self.vk.as_mut().ok_or("vulkan not initialized")?;
        let idx_alloc = vk.alloc_dyn(final_idx_bytes, 4)?;

        // ----- vertex buffers: zero-copy direct stream into dyn_buf -----
        let mut vb_seen = [false; 16];
        let mut vertex_binds = [(0u32, vk::Buffer::null(), 0u64); 16];
        let mut vb_count = 0usize;
        for attr in &pipe.attrs {
            let bidx = attr.buffer_index as usize;
            if bidx >= 16 || vb_seen[bidx] {
                continue;
            }
            vb_seen[bidx] = true;
            let (vb_token, vb_offset) = enc.vb_binds[bidx];
            if vb_token == 0 {
                continue;
            }
            let stride = pipe
                .layouts
                .get(&attr.buffer_index)
                .map(|l| l.stride)
                .unwrap_or(0);
            if stride == 0 {
                continue;
            }
            let Some(Obj::Buffer(buf_data)) = self.objects.get(&vb_token) else {
                continue;
            };
            let buffer_len = buf_data
                .inline
                .as_ref()
                .map(|v| v.len())
                .unwrap_or(buf_data.length);
            let avail = buffer_len.saturating_sub(vb_offset as usize);
            let needed = (max_vertex + 1).saturating_mul(stride as usize).min(avail);
            if needed == 0 {
                continue;
            }
            let (vk_buf, vk_off, dst) = vk.alloc_dyn_mut(needed, 4)?;
            let start = vb_offset as usize;
            if let Some(inline) = &buf_data.inline {
                let n = needed.min(inline.len().saturating_sub(start));
                dst[..n].copy_from_slice(&inline[start..start + n]);
                if n < needed {
                    dst[n..].fill(0);
                }
            } else if buf_data.guest_ptr != 0 {
                let addr = buf_data.guest_ptr + vb_offset;
                if let Some(src) = mem.native_slice(addr, needed) {
                    dst.copy_from_slice(src);
                } else if mem.read_into(addr, dst).is_none() {
                    dst.fill(0);
                }
            } else {
                dst.fill(0);
            }
            vertex_binds[vb_count] = (attr.buffer_index, vk_buf, vk_off);
            vb_count += 1;
        }

        // ----- uniforms: precompiled UboPlan straight into dyn_buf -----
        let ubo_align = vk.ubo_align();
        let mut ubo_binds = [(0u32, vk::Buffer::null(), 0u64, 0u64); 32];
        let mut ubo_count = 0usize;
        for (plans, base, binds) in [
            (&pipe.vertex.ubo_plans, VBUF_BASE, &enc.vb_binds),
            (&pipe.fragment.ubo_plans, FBUF_BASE, &enc.fb_binds),
        ] {
            for plan in plans {
                if ubo_count >= ubo_binds.len() {
                    break;
                }
                let (buf_token, base_off) = binds[plan.binding as usize];
                let (vk_buf, vk_off, dst) = vk.alloc_dyn_mut(plan.block_size, ubo_align)?;
                let mut wrote = false;
                if buf_token != 0 {
                    if let Some(Obj::Buffer(b)) = self.objects.get(&buf_token) {
                        let start = base_off as usize;
                        if let Some(inline) = &b.inline {
                            if start < inline.len() {
                                let n = plan.max_src.min(inline.len() - start);
                                plan.write_into(&inline[start..start + n], dst);
                                wrote = true;
                            }
                        } else if b.guest_ptr != 0 && start < b.length {
                            let n = plan.max_src.min(b.length - start);
                            let addr = b.guest_ptr + base_off;
                            if let Some(src) = mem.native_slice(addr, n) {
                                plan.write_into(src, dst);
                                wrote = true;
                            } else if let Some(owned) = mem.read_bytes(addr, n) {
                                plan.write_into(&owned, dst);
                                wrote = true;
                            }
                        }
                    }
                }
                if !wrote {
                    dst.fill(0);
                }
                ubo_binds[ubo_count] =
                    (base + plan.binding, vk_buf, vk_off, plan.block_size as u64);
                ubo_count += 1;
            }
        }

        self.frame_draws += 1;
        let call = DrawCall {
            cmd: enc.vk_cmd,
            render_pass: enc.vk_render_pass,
            color_format,
            depth_format,
            pipeline: &pipe,
            encoder: enc,
            depth_state: depth_state.as_ref(),
            front_stencil: front_stencil.as_ref(),
            back_stencil: back_stencil.as_ref(),
            vertex_binds: &vertex_binds[..vb_count],
            ubo_binds: &ubo_binds[..ubo_count],
            textures: &textures[..tex_count],
            index_bind: Some((idx_alloc.buffer, idx_alloc.offset)),
            index32: index_type != 0,
            index_count: final_index_count,
            instance_count,
            vertex_offset: base_vertex as i32,
            base_instance,
            primitive: primitive as u32,
        };
        if let Err(e) = vk.record_draw(call) {
            if self.draw_log_budget > 0 {
                self.draw_log_budget -= 1;
                log!("[metal-vulkan] record_draw failed: {e}");
            }
        }
        Ok(())
    }

    fn texture_view_or_dummy(&mut self, token: u64) -> u64 {
        if token != 0 {
            if self.ensure_texture_token(token).is_ok() {
                if let Some(Obj::Texture(t)) = self.objects.get(&token) {
                    if t.vk_view != 0 {
                        return t.vk_view;
                    }
                }
            }
        }
        self.vk.as_ref().map(|v| v.dummy_view()).unwrap_or(0)
    }

    fn sampler_or_default(&mut self, token: u64) -> u64 {
        if token != 0 {
            let desc = match self.objects.get(&token) {
                Some(Obj::SamplerState(s)) => {
                    if s.vk_sampler != 0 {
                        return s.vk_sampler;
                    }
                    s.clone()
                }
                _ => return self.vk.as_ref().map(|v| v.default_sampler()).unwrap_or(0),
            };
            if let Some(vk) = self.vk.as_mut() {
                if let Ok(raw) = vk.get_or_create_sampler(&desc) {
                    if let Some(Obj::SamplerState(s)) = self.objects.get_mut(&token) {
                        s.vk_sampler = raw;
                    }
                    return raw;
                }
            }
        }
        self.vk.as_ref().map(|v| v.default_sampler()).unwrap_or(0)
    }
}

fn scalar_size(s: &Scalar) -> usize {
    match s {
        Scalar::Half => 2,
        Scalar::Bool => 1,
        _ => 4,
    }
}

fn leaf_metal_end(leaf: &crate::arm64_msl::UniformLeaf) -> usize {
    let elem = match &leaf.ty {
        Ty::Scalar(s) => scalar_size(s),
        Ty::Vector(s, n) => scalar_size(s) * *n as usize,
        Ty::Matrix(s, c, r) => {
            let col = match s {
                Scalar::Half => {
                    if *r == 3 {
                        8
                    } else {
                        *r as usize * 2
                    }
                }
                _ => {
                    if *r == 3 {
                        16
                    } else {
                        *r as usize * 4
                    }
                }
            };
            col * *c as usize
        }
        _ => 4,
    };
    let count = leaf.count.max(1);
    let stride = if count > 1 {
        leaf.array_stride.max(elem)
    } else {
        elem
    };
    leaf.offset + stride * count
}

fn write_u32_f32(dst: &mut [u8], offset: usize, value: f32) {
    if offset + 4 <= dst.len() {
        dst[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn write_u32(dst: &mut [u8], offset: usize, value: u32) {
    if offset + 4 <= dst.len() {
        dst[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn read_src_u16(src: &[u8], offset: usize) -> u16 {
    if offset + 2 <= src.len() {
        u16::from_le_bytes([src[offset], src[offset + 1]])
    } else {
        0
    }
}

fn read_src_u32(src: &[u8], offset: usize) -> u32 {
    if offset + 4 <= src.len() {
        u32::from_le_bytes(src[offset..offset + 4].try_into().unwrap())
    } else {
        0
    }
}

fn write_component(dst: &mut [u8], dst_off: usize, src: &[u8], src_off: usize, scalar: &Scalar) {
    match scalar {
        Scalar::Half => {
            let bits = read_src_u16(src, src_off);
            write_u32_f32(dst, dst_off, f16_to_f32(bits));
        }
        Scalar::Bool => {
            let v = if src_off < src.len() && src[src_off] != 0 {
                1u32
            } else {
                0u32
            };
            write_u32(dst, dst_off, v);
        }
        Scalar::Int | Scalar::Uint | Scalar::Float => {
            write_u32(dst, dst_off, read_src_u32(src, src_off));
        }
    }
}

fn push_ubo_op(ops: &mut Vec<UboOp>, op: UboOp) {
    if let (
        Some(UboOp::CopyBytes {
            src_off: ps,
            dst_off: pd,
            len: pl,
        }),
        UboOp::CopyBytes {
            src_off,
            dst_off,
            len,
        },
    ) = (ops.last_mut(), op)
    {
        if *ps + *pl == src_off && *pd + *pl == dst_off {
            *pl += len;
            return;
        }
    }
    ops.push(op);
}

fn compile_ubo_plan_for_block(
    binding: u32,
    block: &ReflectedBlock,
    leaves: &[crate::arm64_msl::UniformLeaf],
) -> UboPlan {
    let mut max_src = block.size as usize;
    let mut ops = Vec::new();
    for leaf in leaves {
        max_src = max_src.max(leaf_metal_end(leaf));
        let name = sanitize_glsl_path(&leaf.glsl_name);
        let Some(refl) = block.leaves.iter().find(|r| r.name == name) else {
            continue;
        };
        let dst_base = refl.offset as usize;
        let count = leaf.count.max(1);
        match &leaf.ty {
            Ty::Scalar(scalar) => {
                let src_elem = scalar_size(scalar);
                let src_stride = if count > 1 {
                    leaf.array_stride.max(src_elem)
                } else {
                    0
                };
                let dst_stride = if count > 1 {
                    refl.array_stride.max(4) as usize
                } else {
                    0
                };
                match scalar {
                    Scalar::Half => ops.push(UboOp::HalfToFloat {
                        src_off: leaf.offset,
                        dst_off: dst_base,
                        count,
                        src_stride,
                        dst_stride,
                    }),
                    Scalar::Bool => ops.push(UboOp::BoolToU32 {
                        src_off: leaf.offset,
                        dst_off: dst_base,
                        count,
                        src_stride,
                        dst_stride,
                    }),
                    _ => {
                        for i in 0..count {
                            push_ubo_op(
                                &mut ops,
                                UboOp::CopyBytes {
                                    src_off: leaf.offset + i * src_stride,
                                    dst_off: dst_base + i * dst_stride,
                                    len: 4,
                                },
                            );
                        }
                    }
                }
            }
            Ty::Vector(scalar, comps) => {
                let comps = *comps as usize;
                let src_comp = scalar_size(scalar);
                let src_elem = src_comp * comps;
                let src_stride = if count > 1 {
                    leaf.array_stride.max(src_elem)
                } else {
                    0
                };
                let dst_elem = comps * 4;
                let dst_stride = if count > 1 {
                    refl.array_stride.max(dst_elem as u32) as usize
                } else {
                    0
                };
                match scalar {
                    Scalar::Half => {
                        for i in 0..count {
                            ops.push(UboOp::HalfToFloat {
                                src_off: leaf.offset + i * src_stride,
                                dst_off: dst_base + i * dst_stride,
                                count: comps,
                                src_stride: 2,
                                dst_stride: 4,
                            });
                        }
                    }
                    Scalar::Bool => {
                        for i in 0..count {
                            ops.push(UboOp::BoolToU32 {
                                src_off: leaf.offset + i * src_stride,
                                dst_off: dst_base + i * dst_stride,
                                count: comps,
                                src_stride: 1,
                                dst_stride: 4,
                            });
                        }
                    }
                    _ => {
                        for i in 0..count {
                            push_ubo_op(
                                &mut ops,
                                UboOp::CopyBytes {
                                    src_off: leaf.offset + i * src_stride,
                                    dst_off: dst_base + i * dst_stride,
                                    len: dst_elem,
                                },
                            );
                        }
                    }
                }
            }
            Ty::Matrix(scalar, cols, rows) => {
                let cols = *cols as usize;
                let rows = *rows as usize;
                let is_half = matches!(scalar, Scalar::Half);
                let src_comp = scalar_size(scalar);
                let src_col = if is_half {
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
                let src_mat_stride = if count > 1 {
                    leaf.array_stride.max(src_col * cols)
                } else {
                    0
                };
                let dst_col = 16;
                let dst_mat_stride = if count > 1 {
                    refl.array_stride.max((dst_col * cols) as u32) as usize
                } else {
                    0
                };
                for m in 0..count {
                    for col in 0..cols {
                        let s = leaf.offset + m * src_mat_stride + col * src_col;
                        let d = dst_base + m * dst_mat_stride + col * dst_col;
                        match scalar {
                            Scalar::Half => ops.push(UboOp::HalfToFloat {
                                src_off: s,
                                dst_off: d,
                                count: rows,
                                src_stride: 2,
                                dst_stride: 4,
                            }),
                            Scalar::Bool => ops.push(UboOp::BoolToU32 {
                                src_off: s,
                                dst_off: d,
                                count: rows,
                                src_stride: 1,
                                dst_stride: 4,
                            }),
                            _ => push_ubo_op(
                                &mut ops,
                                UboOp::CopyBytes {
                                    src_off: s,
                                    dst_off: d,
                                    len: rows * 4,
                                },
                            ),
                        }
                    }
                }
            }
            _ => {}
        }
    }
    UboPlan {
        binding,
        block_size: (block.size as usize).max(16),
        max_src,
        ops,
    }
}

fn compile_ubo_plans(
    stage: &TranslatedStage,
    blocks: &HashMap<u32, ReflectedBlock>,
) -> Vec<UboPlan> {
    let mut plans = Vec::new();
    for bb in &stage.buffers {
        if bb.binding >= 16 {
            continue;
        }
        let Some(block) = blocks.get(&bb.binding) else {
            continue;
        };
        plans.push(compile_ubo_plan_for_block(bb.binding, block, &bb.leaves));
    }
    plans
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = (bits as u32 & 0x8000) << 16;
    let exp = (bits >> 10) & 0x1f;
    let mant = (bits & 0x3ff) as u32;
    let out = if exp == 0 {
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
    f32::from_bits(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arm64_metal_vulkan::vk_state::{ReflectedBlock, ReflectedLeaf};
    use crate::arm64_msl::{Scalar, Ty, UniformLeaf};
    use std::time::Instant;

    #[test]
    fn bench_vulkan_hot_path() {
        // Realistic Unity/Terraria 24-leaf uniform block (matrices + vec4 +
        // float).
        let mut leaves = Vec::new();
        let mut refl_leaves = Vec::new();
        let mut off = 0usize;
        for i in 0..4 {
            let name = format!("_mtl_u.unity_Matrix_{i}");
            leaves.push(UniformLeaf {
                glsl_name: name.clone(),
                offset: off,
                ty: Ty::Matrix(Scalar::Float, 4, 4),
                count: 1,
                array_stride: 0,
                is_matrix: true,
            });
            refl_leaves.push(ReflectedLeaf {
                name: sanitize_glsl_path(&name),
                offset: off as u32,
                array_stride: 0,
            });
            off += 64;
        }
        for i in 0..12 {
            let name = format!("_mtl_u.unity_Color_{i}");
            leaves.push(UniformLeaf {
                glsl_name: name.clone(),
                offset: off,
                ty: Ty::Vector(Scalar::Float, 4),
                count: 1,
                array_stride: 0,
                is_matrix: false,
            });
            refl_leaves.push(ReflectedLeaf {
                name: sanitize_glsl_path(&name),
                offset: off as u32,
                array_stride: 0,
            });
            off += 16;
        }
        for i in 0..8 {
            let name = format!("_mtl_u.unity_Param_{i}");
            leaves.push(UniformLeaf {
                glsl_name: name.clone(),
                offset: off,
                ty: Ty::Scalar(Scalar::Float),
                count: 1,
                array_stride: 0,
                is_matrix: false,
            });
            refl_leaves.push(ReflectedLeaf {
                name: sanitize_glsl_path(&name),
                offset: off as u32,
                array_stride: 0,
            });
            off += 4;
        }
        let block = ReflectedBlock {
            size: off as u32,
            leaves: refl_leaves,
        };
        let plan = compile_ubo_plan_for_block(0, &block, &leaves);
        assert_eq!(
            plan.ops.len(),
            1,
            "expected 24 contiguous leaves to coalesce into 1 memcpy"
        );
        let src = vec![0x3fu8; off];
        let mut dst = vec![0u8; plan.block_size];
        let iters = 10_000usize;
        let t0 = Instant::now();
        let mut checksum = 0u64;
        for _ in 0..iters {
            plan.write_into(&src, &mut dst);
            checksum = checksum.wrapping_add(std::hint::black_box(dst[0]) as u64);
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(dst, src);
        eprintln!(
            "[bench] OPTIMIZED UboPlan::write_into x{iters}: {elapsed_ms:.3} ms ({:.3} us/draw, ops={}, checksum={checksum})",
            elapsed_ms * 1000.0 / iters as f64,
            plan.ops.len()
        );
    }
}
