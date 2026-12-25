//! Vulkan device/command plumbing for the portable Metal backend.
//!
//! Only the subset of Vulkan needed by the Metal object model is used:
//! graphics pipelines with dynamic viewport/scissor/depth-bias/blend/stencil
//! state, 96 fixed descriptor bindings (16 vertex UBOs, 16 fragment UBOs,
//! 16+16 sampled images, 16+16 samplers), offscreen render passes and a
//! host-visible bump allocator for per-draw vertex/index/uniform data.

use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::c_char;
use std::ptr;

use ash::vk::{self, Handle};
use ash::{Device, Entry, Instance};
use naga::back::spv;
use naga::front::glsl;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{AddressSpace, ShaderStage, TypeInner};

use super::{
    CompiledShader, DepthDesc, EncoderData, PipelineState, SamplerDesc, StencilDesc, TextureData,
    DESC_BINDING_COUNT, FBUF_BASE, FSAMP_BASE, FTEX_BASE, VBUF_BASE, VSAMP_BASE, VTEX_BASE,
};
use crate::arm64_msl::{Scalar, TranslatedStage, Ty};

#[derive(Clone, Debug)]
pub struct ReflectedLeaf {
    pub name: String,
    pub offset: u32,
    pub array_stride: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ReflectedBlock {
    pub leaves: Vec<ReflectedLeaf>,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderPassKey {
    pub color_format: i32,
    pub color_load: i32,
    pub color_store: i32,
    pub depth_format: i32,
    pub depth_load: i32,
    pub depth_store: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    pipeline_token: u64,
    render_pass: u64,
    cull_mode: u32,
    winding: u32,
    depth_test: bool,
    depth_write: bool,
    depth_compare: u32,
    depth_bias: bool,
    stencil_test: bool,
    stencil_front: [u32; 6],
    stencil_back: [u32; 6],
    topology: i32,
    blend_enabled: bool,
    write_mask: u32,
    src_rgb: u32,
    dst_rgb: u32,
    rgb_op: u32,
    src_alpha: u32,
    dst_alpha: u32,
    alpha_op: u32,
}

#[derive(Clone, Copy, Default)]
pub struct StageTexture {
    pub image_binding: u32,
    pub sampler_binding: u32,
    pub view: u64,
    pub sampler: u64,
}

pub struct DrawCall<'a> {
    pub cmd: u64,
    pub render_pass: u64,
    pub color_format: vk::Format,
    pub depth_format: vk::Format,
    pub pipeline: &'a PipelineState,
    pub encoder: &'a EncoderData,
    pub depth_state: Option<&'a DepthDesc>,
    pub front_stencil: Option<&'a StencilDesc>,
    pub back_stencil: Option<&'a StencilDesc>,
    pub vertex_binds: &'a [(u32, vk::Buffer, u64)],
    pub ubo_binds: &'a [(u32, vk::Buffer, u64, u64)],
    pub textures: &'a [StageTexture],
    pub index_bind: Option<(vk::Buffer, u64)>,
    pub index32: bool,
    pub index_count: u32,
    pub instance_count: u32,
    pub vertex_offset: i32,
    pub base_instance: u32,
    pub primitive: u32,
}

pub struct BeginPass {
    pub cmd: u64,
    pub render_pass: u64,
    pub color_format: i32,
    pub depth_format: i32,
}

struct RenderPassEntry {
    render_pass: vk::RenderPass,
    color_format: vk::Format,
    depth_format: vk::Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FramebufferKey {
    render_pass: u64,
    color_view: u64,
    depth_view: u64,
}

struct DynBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    ptr: *mut u8,
    size: u64,
}

/// One in-flight submission slot. Each slot owns its command pool, descriptor
/// pool and bump-allocated dynamic buffer so frame N+1 can be recorded while
/// frame N is still executing on the GPU.
struct FrameSlot {
    command_pool: vk::CommandPool,
    descriptor_pool: vk::DescriptorPool,
    dyn_buf: DynBuffer,
    dyn_offset: u64,
    retired_buffers: Vec<DynBuffer>,
    fence: vk::Fence,
    in_use: bool,
    completed_blocks: Vec<u64>,
}

const FRAME_SLOTS: usize = 2;

pub struct DynAlloc {
    pub buffer: vk::Buffer,
    pub offset: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SamplerKey {
    min_filter: u32,
    mag_filter: u32,
    mip_filter: u32,
    address_u: u32,
    address_v: u32,
    address_w: u32,
    compare: u32,
    anisotropy: u32,
}

struct VkSwapchainState {
    surface_loader: ash::khr::surface::Instance,
    swapchain_loader: ash::khr::swapchain::Device,
    surface: vk::SurfaceKHR,
    swapchain: vk::SwapchainKHR,
    format: vk::Format,
    extent: vk::Extent2D,
    images: Vec<vk::Image>,
    image_available: vk::Semaphore,
    render_finished: vk::Semaphore,
    present_cmd: vk::CommandBuffer,
    present_fence: vk::Fence,
}

pub struct VkState {
    pub device_name: String,
    pub backend_name: String,
    pub validation_enabled: bool,
    _entry: Entry,
    instance: Instance,
    debug: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    physical_device: vk::PhysicalDevice,
    queue_family: u32,
    device: Device,
    queue: vk::Queue,
    scratch_pool: vk::CommandPool,
    frame_slots: Vec<FrameSlot>,
    cur_slot: usize,
    slot_prepared: bool,
    ready_blocks: Vec<u64>,
    descriptor_set_layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    ubo_align: u64,
    render_passes: HashMap<RenderPassKey, RenderPassEntry>,
    framebuffers: HashMap<FramebufferKey, vk::Framebuffer>,
    pipelines: HashMap<PipelineKey, vk::Pipeline>,
    samplers: HashMap<SamplerKey, vk::Sampler>,
    dummy_image: vk::Image,
    dummy_view: vk::ImageView,
    dummy_memory: vk::DeviceMemory,
    default_sampler: vk::Sampler,
    warned_vertex_formats: std::collections::HashSet<u32>,
    depth_bias_clamp_supported: bool,
    swapchain_supported: bool,
    swapchain: Option<VkSwapchainState>,
    // Lightweight profiling counters (drained by HostMetal when
    // POMEHLE_ARM64_VK_PROFILE=1).
    stat_desc_allocs: std::cell::Cell<u64>,
    stat_upload_bytes: std::cell::Cell<u64>,
    stat_staging_allocs: std::cell::Cell<u64>,
    stat_cmd_allocs: std::cell::Cell<u64>,
    stat_dyn_bytes: std::cell::Cell<u64>,
}

unsafe extern "system" fn vulkan_debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    kind: vk::DebugUtilsMessageTypeFlagsEXT,
    callback_data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _user_data: *mut c_void,
) -> vk::Bool32 {
    if callback_data.is_null() {
        return vk::FALSE;
    }
    let data = &*callback_data;
    let message = if data.p_message.is_null() {
        String::from("<null>")
    } else {
        CStr::from_ptr(data.p_message)
            .to_string_lossy()
            .into_owned()
    };
    let level = if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
        "ERROR"
    } else if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING) {
        "WARN"
    } else {
        "INFO"
    };
    log!(
        "[vulkan-validation][{level}] kind={:#x} msg={message}",
        kind.as_raw()
    );
    vk::FALSE
}

fn float_compare_op(compare: u32) -> vk::CompareOp {
    match compare {
        0 => vk::CompareOp::NEVER,
        1 => vk::CompareOp::LESS,
        2 => vk::CompareOp::EQUAL,
        3 => vk::CompareOp::LESS_OR_EQUAL,
        4 => vk::CompareOp::GREATER,
        5 => vk::CompareOp::NOT_EQUAL,
        6 => vk::CompareOp::GREATER_OR_EQUAL,
        _ => vk::CompareOp::ALWAYS,
    }
}

fn stencil_op(op: u32) -> vk::StencilOp {
    match op {
        0 => vk::StencilOp::KEEP,
        1 => vk::StencilOp::ZERO,
        2 => vk::StencilOp::REPLACE,
        3 => vk::StencilOp::INCREMENT_AND_CLAMP,
        4 => vk::StencilOp::DECREMENT_AND_CLAMP,
        5 => vk::StencilOp::INVERT,
        6 => vk::StencilOp::INCREMENT_AND_WRAP,
        7 => vk::StencilOp::DECREMENT_AND_WRAP,
        _ => vk::StencilOp::KEEP,
    }
}

fn blend_factor(f: u32) -> vk::BlendFactor {
    match f {
        0 => vk::BlendFactor::ZERO,
        1 => vk::BlendFactor::ONE,
        2 => vk::BlendFactor::SRC_COLOR,
        3 => vk::BlendFactor::ONE_MINUS_SRC_COLOR,
        4 => vk::BlendFactor::SRC_ALPHA,
        5 => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        6 => vk::BlendFactor::DST_COLOR,
        7 => vk::BlendFactor::ONE_MINUS_DST_COLOR,
        8 => vk::BlendFactor::DST_ALPHA,
        9 => vk::BlendFactor::ONE_MINUS_DST_ALPHA,
        10 => vk::BlendFactor::SRC_ALPHA_SATURATE,
        11 => vk::BlendFactor::CONSTANT_COLOR,
        12 => vk::BlendFactor::ONE_MINUS_CONSTANT_COLOR,
        13 => vk::BlendFactor::CONSTANT_ALPHA,
        14 => vk::BlendFactor::ONE_MINUS_CONSTANT_ALPHA,
        _ => vk::BlendFactor::ONE,
    }
}

fn blend_op(op: u32) -> vk::BlendOp {
    match op {
        0 => vk::BlendOp::ADD,
        1 => vk::BlendOp::SUBTRACT,
        2 => vk::BlendOp::REVERSE_SUBTRACT,
        3 => vk::BlendOp::MIN,
        4 => vk::BlendOp::MAX,
        _ => vk::BlendOp::ADD,
    }
}

pub struct PixelFormatInfo {
    pub format: vk::Format,
    pub swizzle: vk::ComponentMapping,
    pub aspect: vk::ImageAspectFlags,
    pub is_depth: bool,
    pub bpp: u32,
}

pub fn vk_format_for_pixel_format(pf: u32) -> PixelFormatInfo {
    let identity = vk::ComponentMapping {
        r: vk::ComponentSwizzle::IDENTITY,
        g: vk::ComponentSwizzle::IDENTITY,
        b: vk::ComponentSwizzle::IDENTITY,
        a: vk::ComponentSwizzle::IDENTITY,
    };
    let color = vk::ImageAspectFlags::COLOR;
    let depth = vk::ImageAspectFlags::DEPTH;
    let depth_stencil = vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL;
    match pf {
        1 => PixelFormatInfo {
            // MTLPixelFormatA8Unorm samples as (0, 0, 0, alpha). Expand it to
            // RGBA8 on upload instead of relying on VkImageView component
            // swizzles, which MoltenVK does not apply reliably to R8 images.
            format: vk::Format::R8G8B8A8_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 4,
        },
        10 => PixelFormatInfo {
            format: vk::Format::R8_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 1,
        },
        20 => PixelFormatInfo {
            format: vk::Format::R16_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 2,
        },
        30 => PixelFormatInfo {
            format: vk::Format::R8G8_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 2,
        },
        70 => PixelFormatInfo {
            format: vk::Format::R8G8B8A8_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 4,
        },
        71 => PixelFormatInfo {
            format: vk::Format::R8G8B8A8_SRGB,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 4,
        },
        80 => PixelFormatInfo {
            format: vk::Format::B8G8R8A8_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 4,
        },
        81 => PixelFormatInfo {
            format: vk::Format::B8G8R8A8_SRGB,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 4,
        },
        // Verified against the macOS Metal headers:
        // MTLPixelFormatDepth16Unorm = 250, Depth32Float = 252,
        // Stencil8 = 253, Depth32Float_Stencil8 = 260.
        250 => PixelFormatInfo {
            format: vk::Format::D16_UNORM,
            swizzle: identity,
            aspect: depth,
            is_depth: true,
            bpp: 2,
        },
        252 => PixelFormatInfo {
            format: vk::Format::D32_SFLOAT,
            swizzle: identity,
            aspect: depth,
            is_depth: true,
            bpp: 4,
        },
        253 => PixelFormatInfo {
            format: vk::Format::S8_UINT,
            swizzle: identity,
            aspect: vk::ImageAspectFlags::STENCIL,
            is_depth: true,
            bpp: 1,
        },
        260 => PixelFormatInfo {
            format: vk::Format::D32_SFLOAT_S8_UINT,
            swizzle: identity,
            aspect: depth_stencil,
            is_depth: true,
            bpp: 4,
        },
        _ => PixelFormatInfo {
            format: vk::Format::R8G8B8A8_UNORM,
            swizzle: identity,
            aspect: color,
            is_depth: false,
            bpp: 4,
        },
    }
}

fn color_space_has_stencil(format: vk::Format) -> bool {
    matches!(
        format,
        vk::Format::D32_SFLOAT_S8_UINT | vk::Format::D24_UNORM_S8_UINT | vk::Format::S8_UINT
    )
}

fn vk_vertex_format(format: u32) -> Option<vk::Format> {
    use vk::Format as F;
    match format {
        1 => Some(F::R8G8_USCALED),
        2 => Some(F::R8G8B8_USCALED),
        3 => Some(F::R8G8B8A8_USCALED),
        4 => Some(F::R8G8_SSCALED),
        5 => Some(F::R8G8B8_SSCALED),
        6 => Some(F::R8G8B8A8_SSCALED),
        7 => Some(F::R8G8_UNORM),
        8 => Some(F::R8G8B8_UNORM),
        9 => Some(F::R8G8B8A8_UNORM),
        10 => Some(F::R8G8_SNORM),
        11 => Some(F::R8G8B8_SNORM),
        12 => Some(F::R8G8B8A8_SNORM),
        13 => Some(F::R16G16_USCALED),
        14 => Some(F::R16G16B16_USCALED),
        15 => Some(F::R16G16B16A16_USCALED),
        16 => Some(F::R16G16_SSCALED),
        17 => Some(F::R16G16B16_SSCALED),
        18 => Some(F::R16G16B16A16_SSCALED),
        19 => Some(F::R16G16_UNORM),
        20 => Some(F::R16G16B16_UNORM),
        21 => Some(F::R16G16B16A16_UNORM),
        22 => Some(F::R16G16_SNORM),
        23 => Some(F::R16G16B16_SNORM),
        24 => Some(F::R16G16B16A16_SNORM),
        25 => Some(F::R16G16_SFLOAT),
        26 => Some(F::R16G16B16_SFLOAT),
        27 => Some(F::R16G16B16A16_SFLOAT),
        28 => Some(F::R32_SFLOAT),
        29 => Some(F::R32G32_SFLOAT),
        30 => Some(F::R32G32B32_SFLOAT),
        31 => Some(F::R32G32B32A32_SFLOAT),
        32 => Some(F::R32_SINT),
        33 => Some(F::R32G32_SINT),
        34 => Some(F::R32G32B32_SINT),
        35 => Some(F::R32G32B32A32_SINT),
        36 => Some(F::R32_UINT),
        37 => Some(F::R32G32_UINT),
        38 => Some(F::R32G32B32_UINT),
        39 => Some(F::R32G32B32A32_UINT),
        40 => Some(F::A2B10G10R10_UNORM_PACK32),
        41 => Some(F::A2B10G10R10_SNORM_PACK32),
        42 => Some(F::B8G8R8A8_UNORM),
        45 => Some(F::R8_USCALED),
        46 => Some(F::R8_SSCALED),
        47 => Some(F::R8_UNORM),
        48 => Some(F::R8_SNORM),
        49 => Some(F::R16_USCALED),
        50 => Some(F::R16_SSCALED),
        51 => Some(F::R16_UNORM),
        52 => Some(F::R16_SNORM),
        _ => None,
    }
}

fn align_up(value: u64, align: u64) -> u64 {
    let align = align.max(1);
    (value + align - 1) / align * align
}

fn parse_glsl(glsl_src: &str, is_vertex: bool) -> Result<naga::Module, String> {
    let mut frontend = glsl::Frontend::default();
    let stage = if is_vertex {
        ShaderStage::Vertex
    } else {
        ShaderStage::Fragment
    };
    let module = frontend
        .parse(&glsl::Options::from(stage), glsl_src)
        .map_err(|e| {
            let detail = e
                .errors
                .first()
                .map(|x| format!("{:?}", x.kind))
                .unwrap_or_else(|| "unknown".to_string());
            format!("naga GLSL parse failed: {detail}")
        })?;
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .map_err(|e| format!("naga validation failed: {e:?}"))?;
    Ok(module)
}

fn collect_reflected_member(
    module: &naga::Module,
    ty_handle: naga::Handle<naga::Type>,
    path: &str,
    base_offset: u32,
    out: &mut Vec<ReflectedLeaf>,
    maybe_prefix: bool,
) {
    let Some(ty) = module.types.get_handle(ty_handle).ok() else {
        return;
    };
    match &ty.inner {
        TypeInner::Struct { members, .. } => {
            for member in members {
                let raw_name = member.name.clone().unwrap_or_default();
                let full_path = if path.is_empty() {
                    raw_name
                } else {
                    format!("{path}.{raw_name}")
                };
                collect_reflected_member(
                    module,
                    member.ty,
                    &full_path,
                    base_offset + member.offset,
                    out,
                    false,
                );
            }
        }
        TypeInner::Array { base, size, stride } => {
            let array_len = match size {
                naga::ArraySize::Constant(len) => len.get(),
                naga::ArraySize::Pending(_) | naga::ArraySize::Dynamic => 0,
            };
            let base_ty = module.types.get_handle(*base).ok();
            let is_struct = matches!(base_ty.map(|t| &t.inner), Some(TypeInner::Struct { .. }));
            if is_struct && array_len > 0 {
                let name_without_brackets = path.split('[').next().unwrap_or(path);
                for i in 0..array_len {
                    let elem_path = format!("{name_without_brackets}[{i}]");
                    collect_reflected_member(
                        module,
                        *base,
                        &elem_path,
                        base_offset + i * *stride,
                        out,
                        false,
                    );
                }
            } else {
                out.push(ReflectedLeaf {
                    name: path.to_string(),
                    offset: base_offset,
                    array_stride: *stride,
                });
            }
        }
        _ => {
            out.push(ReflectedLeaf {
                name: path.to_string(),
                offset: base_offset,
                array_stride: 0,
            });
        }
    }
    let _ = maybe_prefix;
}

fn sorted_stage_textures(stage: &TranslatedStage) -> Vec<u32> {
    let mut out: Vec<u32> = stage.textures.iter().map(|t| t.index).collect();
    out.sort_unstable();
    out.dedup();
    out
}

impl VkState {
    pub fn new(validation: bool) -> Result<Self, String> {
        unsafe {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                if std::env::var("VK_ICD_FILENAMES").is_err()
                    && std::env::var("VK_DRIVER_FILES").is_err()
                    && std::path::Path::new("/opt/homebrew/etc/vulkan/icd.d/MoltenVK_icd.json")
                        .exists()
                {
                    std::env::set_var(
                        "VK_ICD_FILENAMES",
                        "/opt/homebrew/etc/vulkan/icd.d/MoltenVK_icd.json",
                    );
                }
                if validation
                    && std::env::var("VK_LAYER_PATH").is_err()
                    && std::path::Path::new("/opt/homebrew/share/vulkan/explicit_layer.d").exists()
                {
                    std::env::set_var(
                        "VK_LAYER_PATH",
                        "/opt/homebrew/share/vulkan/explicit_layer.d",
                    );
                }
            }
            let entry = load_vulkan_entry()?;
            let inst_exts = entry
                .enumerate_instance_extension_properties(None)
                .unwrap_or_default();
            let has_inst_ext = |name: &str| {
                inst_exts.iter().any(|e| {
                    e.extension_name_as_c_str().ok()
                        == CStr::from_bytes_with_nul(name.as_bytes()).ok()
                })
            };
            let mut extension_names: Vec<CString> = Vec::new();
            let mut flags = vk::InstanceCreateFlags::empty();
            if has_inst_ext("VK_KHR_portability_enumeration\0")
                && has_inst_ext("VK_KHR_get_physical_device_properties2\0")
            {
                extension_names.push(CString::new("VK_KHR_portability_enumeration").unwrap());
                flags |= vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR;
            }
            if has_inst_ext("VK_KHR_surface\0") {
                extension_names.push(CString::new("VK_KHR_surface").unwrap());
                for surface_ext in [
                    "VK_KHR_android_surface\0",
                    "VK_EXT_metal_surface\0",
                    "VK_MVK_macos_surface\0",
                ] {
                    if has_inst_ext(surface_ext) {
                        let name = &surface_ext[..surface_ext.len() - 1];
                        extension_names.push(CString::new(name).unwrap());
                    }
                }
            }
            let mut layers: Vec<CString> = Vec::new();
            let mut validation_enabled = false;
            if validation {
                let available_layers = entry
                    .enumerate_instance_layer_properties()
                    .unwrap_or_default();
                let has_validation = available_layers
                    .iter()
                    .any(|l| l.layer_name_as_c_str().ok() == Some(c"VK_LAYER_KHRONOS_validation"));
                if has_validation {
                    layers.push(CString::new("VK_LAYER_KHRONOS_validation").unwrap());
                    validation_enabled = true;
                } else {
                    log!("[metal-vulkan] validation layer VK_LAYER_KHRONOS_validation not found");
                }
            }
            let has_debug_utils = has_inst_ext("VK_EXT_debug_utils\0");
            if validation_enabled && has_debug_utils {
                extension_names.push(CString::new("VK_EXT_debug_utils").unwrap());
            }
            let app_name = CString::new("PomeHLE").unwrap();
            let engine_name = CString::new("PomeHLE").unwrap();
            let app_info = vk::ApplicationInfo {
                p_application_name: app_name.as_ptr(),
                application_version: 1,
                p_engine_name: engine_name.as_ptr(),
                engine_version: 1,
                api_version: vk::make_api_version(0, 1, 1, 0),
                ..Default::default()
            };
            let ext_ptrs: Vec<*const c_char> = extension_names.iter().map(|s| s.as_ptr()).collect();
            let layer_ptrs: Vec<*const c_char> = layers.iter().map(|s| s.as_ptr()).collect();
            let instance_info = vk::InstanceCreateInfo {
                flags,
                p_application_info: &app_info,
                enabled_layer_count: layer_ptrs.len() as u32,
                pp_enabled_layer_names: layer_ptrs.as_ptr(),
                enabled_extension_count: ext_ptrs.len() as u32,
                pp_enabled_extension_names: ext_ptrs.as_ptr(),
                ..Default::default()
            };
            let instance = entry
                .create_instance(&instance_info, None)
                .map_err(|e| format!("vkCreateInstance failed: {e:?}"))?;

            let mut debug = None;
            if validation_enabled && has_debug_utils {
                let du = ash::ext::debug_utils::Instance::new(&entry, &instance);
                let ci = vk::DebugUtilsMessengerCreateInfoEXT {
                    message_severity: vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                        | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
                    message_type: vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                        | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                        | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
                    pfn_user_callback: Some(vulkan_debug_callback),
                    ..Default::default()
                };
                match du.create_debug_utils_messenger(&ci, None) {
                    Ok(m) => debug = Some((du, m)),
                    Err(e) => log!("[metal-vulkan] debug utils messenger failed: {e:?}"),
                }
            }

            let physical_devices = instance
                .enumerate_physical_devices()
                .map_err(|e| format!("vkEnumeratePhysicalDevices failed: {e:?}"))?;
            if physical_devices.is_empty() {
                return Err("no Vulkan physical device".to_string());
            }
            let mut chosen = None;
            for &pd in &physical_devices {
                let families = instance.get_physical_device_queue_family_properties(pd);
                if let Some((index, _)) = families
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                {
                    chosen = Some((pd, index as u32));
                    break;
                }
            }
            let (physical_device, queue_family) =
                chosen.ok_or_else(|| "no Vulkan graphics queue family".to_string())?;

            let props = instance.get_physical_device_properties(physical_device);
            let device_name = CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned();
            let api_version = props.api_version;
            if api_version < vk::make_api_version(0, 1, 1, 0) {
                return Err(format!(
                    "Vulkan 1.1 required, device reports {}.{}.{}",
                    vk::api_version_major(api_version),
                    vk::api_version_minor(api_version),
                    vk::api_version_patch(api_version)
                ));
            }
            let mem_props = instance.get_physical_device_memory_properties(physical_device);

            let device_exts = instance
                .enumerate_device_extension_properties(physical_device)
                .unwrap_or_default();
            let mut device_ext_names: Vec<CString> = Vec::new();
            if device_exts
                .iter()
                .any(|e| e.extension_name_as_c_str().ok() == Some(c"VK_KHR_portability_subset"))
            {
                device_ext_names.push(CString::new("VK_KHR_portability_subset").unwrap());
            }
            let swapchain_supported = device_exts
                .iter()
                .any(|e| e.extension_name_as_c_str().ok() == Some(c"VK_KHR_swapchain"));
            if swapchain_supported {
                device_ext_names.push(CString::new("VK_KHR_swapchain").unwrap());
            }
            let device_ext_ptrs: Vec<*const c_char> =
                device_ext_names.iter().map(|s| s.as_ptr()).collect();
            let supported_features = instance.get_physical_device_features(physical_device);
            let mut enabled_features = vk::PhysicalDeviceFeatures::default();
            if supported_features.depth_bias_clamp == vk::TRUE {
                enabled_features.depth_bias_clamp = vk::TRUE;
            }
            if supported_features.sampler_anisotropy == vk::TRUE {
                enabled_features.sampler_anisotropy = vk::TRUE;
            }
            let depth_bias_clamp_supported = supported_features.depth_bias_clamp == vk::TRUE;
            let priorities = [1.0f32];
            let queue_info = vk::DeviceQueueCreateInfo {
                queue_family_index: queue_family,
                queue_count: 1,
                p_queue_priorities: priorities.as_ptr(),
                ..Default::default()
            };
            let device_info = vk::DeviceCreateInfo {
                queue_create_info_count: 1,
                p_queue_create_infos: &queue_info,
                enabled_extension_count: device_ext_ptrs.len() as u32,
                pp_enabled_extension_names: device_ext_ptrs.as_ptr(),
                p_enabled_features: &enabled_features,
                ..Default::default()
            };
            let device = instance
                .create_device(physical_device, &device_info, None)
                .map_err(|e| format!("vkCreateDevice failed: {e:?}"))?;
            let queue = device.get_device_queue(queue_family, 0);

            let command_pool = device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo {
                        flags: vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER,
                        queue_family_index: queue_family,
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateCommandPool failed: {e:?}"))?;

            let mut layout_bindings = Vec::with_capacity(DESC_BINDING_COUNT);
            for b in 0..DESC_BINDING_COUNT as u32 {
                let descriptor_type = if b < 32 {
                    vk::DescriptorType::UNIFORM_BUFFER
                } else if b < 64 {
                    vk::DescriptorType::SAMPLED_IMAGE
                } else {
                    vk::DescriptorType::SAMPLER
                };
                let stage_flags = match b {
                    0..16 | 32..48 | 64..80 => vk::ShaderStageFlags::VERTEX,
                    _ => vk::ShaderStageFlags::FRAGMENT,
                };
                layout_bindings.push(vk::DescriptorSetLayoutBinding {
                    binding: b,
                    descriptor_type,
                    descriptor_count: 1,
                    stage_flags,
                    ..Default::default()
                });
            }
            let descriptor_set_layout = device
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo {
                        binding_count: layout_bindings.len() as u32,
                        p_bindings: layout_bindings.as_ptr(),
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateDescriptorSetLayout failed: {e:?}"))?;
            let pipeline_layout = device
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo {
                        set_layout_count: 1,
                        p_set_layouts: &descriptor_set_layout,
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreatePipelineLayout failed: {e:?}"))?;
            let limits = instance
                .get_physical_device_properties(physical_device)
                .limits;
            let ubo_align = limits.min_uniform_buffer_offset_alignment.max(1) as u64;

            let mut state = Self {
                device_name,
                backend_name: if cfg!(target_os = "macos") {
                    "MoltenVK".to_string()
                } else {
                    "Vulkan".to_string()
                },
                validation_enabled,
                _entry: entry,
                instance,
                debug,
                physical_device,
                queue_family,
                device,
                queue,
                scratch_pool: command_pool,
                frame_slots: Vec::new(),
                cur_slot: 0,
                slot_prepared: false,
                ready_blocks: Vec::new(),
                descriptor_set_layout,
                pipeline_layout,
                mem_props,
                ubo_align,
                render_passes: HashMap::new(),
                framebuffers: HashMap::new(),
                pipelines: HashMap::new(),
                samplers: HashMap::new(),
                dummy_image: vk::Image::null(),
                dummy_view: vk::ImageView::null(),
                dummy_memory: vk::DeviceMemory::null(),
                default_sampler: vk::Sampler::null(),
                warned_vertex_formats: std::collections::HashSet::new(),
                depth_bias_clamp_supported,
                swapchain_supported,
                swapchain: None,
                stat_desc_allocs: std::cell::Cell::new(0),
                stat_upload_bytes: std::cell::Cell::new(0),
                stat_staging_allocs: std::cell::Cell::new(0),
                stat_cmd_allocs: std::cell::Cell::new(0),
                stat_dyn_bytes: std::cell::Cell::new(0),
            };
            for _ in 0..FRAME_SLOTS {
                let cp = state
                    .device
                    .create_command_pool(
                        &vk::CommandPoolCreateInfo {
                            flags: vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER,
                            queue_family_index: queue_family,
                            ..Default::default()
                        },
                        None,
                    )
                    .map_err(|e| format!("vkCreateCommandPool(frame) failed: {e:?}"))?;
                let dp = state.create_descriptor_pool()?;
                let dyn_buf = state.create_dyn_buffer(16 * 1024 * 1024)?;
                let fence = state
                    .device
                    .create_fence(&vk::FenceCreateInfo::default(), None)
                    .map_err(|e| format!("vkCreateFence(frame) failed: {e:?}"))?;
                state.frame_slots.push(FrameSlot {
                    command_pool: cp,
                    descriptor_pool: dp,
                    dyn_buf,
                    dyn_offset: 0,
                    retired_buffers: Vec::new(),
                    fence,
                    in_use: false,
                    completed_blocks: Vec::new(),
                });
            }
            state.create_dummy_resources()?;
            Ok(state)
        }
    }

    fn create_descriptor_pool(&self) -> Result<vk::DescriptorPool, String> {
        const MAX_SETS: u32 = 2048;
        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: MAX_SETS * 32,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: MAX_SETS * 32,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: MAX_SETS * 32,
            },
        ];
        unsafe {
            self.device
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo {
                        max_sets: MAX_SETS,
                        pool_size_count: pool_sizes.len() as u32,
                        p_pool_sizes: pool_sizes.as_ptr(),
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateDescriptorPool failed: {e:?}"))
        }
    }

    unsafe fn create_dyn_buffer(&self, size: u64) -> Result<DynBuffer, String> {
        let buffer = self
            .device
            .create_buffer(
                &vk::BufferCreateInfo {
                    size,
                    usage: vk::BufferUsageFlags::VERTEX_BUFFER
                        | vk::BufferUsageFlags::INDEX_BUFFER
                        | vk::BufferUsageFlags::UNIFORM_BUFFER
                        | vk::BufferUsageFlags::TRANSFER_SRC
                        | vk::BufferUsageFlags::TRANSFER_DST,
                    sharing_mode: vk::SharingMode::EXCLUSIVE,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("vkCreateBuffer(dyn) failed: {e:?}"))?;
        let req = self.device.get_buffer_memory_requirements(buffer);
        let memory_type = self
            .find_memory_type(
                req.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )
            .ok_or("no host-visible memory type for dynamic buffer")?;
        let memory = self
            .device
            .allocate_memory(
                &vk::MemoryAllocateInfo {
                    allocation_size: req.size.max(size),
                    memory_type_index: memory_type,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("vkAllocateMemory(dyn) failed: {e:?}"))?;
        self.device
            .bind_buffer_memory(buffer, memory, 0)
            .map_err(|e| format!("vkBindBufferMemory(dyn) failed: {e:?}"))?;
        let raw = self
            .device
            .map_memory(memory, 0, req.size.max(size), vk::MemoryMapFlags::empty())
            .map_err(|e| format!("vkMapMemory(dyn) failed: {e:?}"))? as *mut u8;
        Ok(DynBuffer {
            buffer,
            memory,
            ptr: raw,
            size: req.size.max(size),
        })
    }

    fn find_memory_type(&self, type_bits: u32, props: vk::MemoryPropertyFlags) -> Option<u32> {
        for i in 0..self.mem_props.memory_type_count {
            let mt = &self.mem_props.memory_types[i as usize];
            if type_bits & (1 << i) != 0 && mt.property_flags.contains(props) {
                return Some(i);
            }
        }
        None
    }

    unsafe fn create_dummy_resources(&mut self) -> Result<(), String> {
        // 1x1 opaque white RGBA texture used when a stage texture is unbound.
        let image = self
            .device
            .create_image(
                &vk::ImageCreateInfo {
                    image_type: vk::ImageType::TYPE_2D,
                    format: vk::Format::R8G8B8A8_UNORM,
                    extent: vk::Extent3D {
                        width: 1,
                        height: 1,
                        depth: 1,
                    },
                    mip_levels: 1,
                    array_layers: 1,
                    samples: vk::SampleCountFlags::TYPE_1,
                    tiling: vk::ImageTiling::OPTIMAL,
                    usage: vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                    sharing_mode: vk::SharingMode::EXCLUSIVE,
                    initial_layout: vk::ImageLayout::UNDEFINED,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("dummy image: {e:?}"))?;
        let req = self.device.get_image_memory_requirements(image);
        let mt = self
            .find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .or_else(|| {
                self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())
            })
            .ok_or("dummy image: no memory type")?;
        let memory = self
            .device
            .allocate_memory(
                &vk::MemoryAllocateInfo {
                    allocation_size: req.size,
                    memory_type_index: mt,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("dummy image memory: {e:?}"))?;
        self.device
            .bind_image_memory(image, memory, 0)
            .map_err(|e| format!("dummy image bind: {e:?}"))?;
        let view = self
            .device
            .create_image_view(
                &vk::ImageViewCreateInfo {
                    image,
                    view_type: vk::ImageViewType::TYPE_2D,
                    format: vk::Format::R8G8B8A8_UNORM,
                    components: vk::ComponentMapping::default(),
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("dummy image view: {e:?}"))?;
        let sampler = self
            .device
            .create_sampler(
                &vk::SamplerCreateInfo {
                    mag_filter: vk::Filter::NEAREST,
                    min_filter: vk::Filter::NEAREST,
                    mipmap_mode: vk::SamplerMipmapMode::NEAREST,
                    address_mode_u: vk::SamplerAddressMode::CLAMP_TO_EDGE,
                    address_mode_v: vk::SamplerAddressMode::CLAMP_TO_EDGE,
                    address_mode_w: vk::SamplerAddressMode::CLAMP_TO_EDGE,
                    max_lod: 0.0,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("default sampler: {e:?}"))?;

        let staging = self
            .device
            .create_buffer(
                &vk::BufferCreateInfo {
                    size: 4,
                    usage: vk::BufferUsageFlags::TRANSFER_SRC,
                    sharing_mode: vk::SharingMode::EXCLUSIVE,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("dummy staging: {e:?}"))?;
        let sreq = self.device.get_buffer_memory_requirements(staging);
        let smt = self
            .find_memory_type(
                sreq.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )
            .ok_or("dummy staging memory")?;
        let smem = self
            .device
            .allocate_memory(
                &vk::MemoryAllocateInfo {
                    allocation_size: sreq.size,
                    memory_type_index: smt,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("dummy staging memory: {e:?}"))?;
        self.device
            .bind_buffer_memory(staging, smem, 0)
            .map_err(|e| format!("dummy staging bind: {e:?}"))?;
        let ptr = self
            .device
            .map_memory(smem, 0, sreq.size, vk::MemoryMapFlags::empty())
            .map_err(|e| format!("dummy staging map: {e:?}"))? as *mut u8;
        ptr::copy_nonoverlapping([255u8, 255, 255, 255].as_ptr(), ptr, 4);
        self.device.unmap_memory(smem);

        self.one_shot(|cmd| {
            let barrier = vk::ImageMemoryBarrier {
                src_access_mask: vk::AccessFlags::empty(),
                dst_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                old_layout: vk::ImageLayout::UNDEFINED,
                new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                image,
                subresource_range: vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                ..Default::default()
            };
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
            let region = vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D {
                    width: 1,
                    height: 1,
                    depth: 1,
                },
            };
            self.device.cmd_copy_buffer_to_image(
                cmd,
                staging,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
            );
            let barrier2 = vk::ImageMemoryBarrier {
                src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                dst_access_mask: vk::AccessFlags::SHADER_READ,
                old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                image,
                subresource_range: vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                ..Default::default()
            };
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier2],
            );
        })?;
        self.device.destroy_buffer(staging, None);
        self.device.free_memory(smem, None);

        self.dummy_image = image;
        self.dummy_view = view;
        self.dummy_memory = memory;
        self.default_sampler = sampler;
        Ok(())
    }

    pub fn dummy_view(&self) -> u64 {
        self.dummy_view.as_raw()
    }

    pub fn default_sampler(&self) -> u64 {
        self.default_sampler.as_raw()
    }

    pub fn compile_stage(&self, stage: &TranslatedStage) -> Result<Vec<u32>, String> {
        let module = parse_glsl(&stage.glsl, stage.is_vertex)?;
        let info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .map_err(|e| format!("naga validation failed: {e:?}"))?;
        // Do NOT set ADJUST_COORDINATE_SPACE: the Metal GLSL already keeps the
        // Metal [0,1] depth range and Y-up NDC; a negative-height viewport
        // handles the Y flip at rasterization time.
        let options = spv::Options {
            lang_version: (1, 0),
            flags: spv::WriterFlags::empty(),
            fake_missing_bindings: true,
            ..Default::default()
        };
        spv::write_vec(&module, &info, &options, None)
            .map_err(|e| format!("naga SPIR-V write failed: {e:?}"))
    }

    pub fn reflect_uniform_blocks(&self, stage: &TranslatedStage) -> HashMap<u32, ReflectedBlock> {
        let mut result = HashMap::new();
        let Ok(module) = parse_glsl(&stage.glsl, stage.is_vertex) else {
            return result;
        };
        for (_handle, var) in module.global_variables.iter() {
            if var.space != AddressSpace::Uniform {
                continue;
            }
            let Some(binding) = var.binding else {
                continue;
            };
            if binding.group != 0 {
                continue;
            }
            let global_binding = binding.binding;
            let metal_binding = if stage.is_vertex {
                global_binding
            } else {
                global_binding.saturating_sub(16)
            };
            let Some(var_ty) = module.types.get_handle(var.ty).ok() else {
                continue;
            };
            let TypeInner::Struct { members, span } = &var_ty.inner else {
                continue;
            };
            let mut block = ReflectedBlock {
                leaves: Vec::new(),
                size: *span,
            };
            for member in members {
                // The outer wrapper member is the block instance itself
                // ("VGlobals"); leaves in `TranslatedStage` use paths relative
                // to it (e.g. "hlslcc_mtx4x4unity_ObjectToWorld").
                collect_reflected_member(
                    &module,
                    member.ty,
                    "",
                    member.offset,
                    &mut block.leaves,
                    true,
                );
            }
            result.insert(metal_binding, block);
        }
        result
    }

    pub fn get_or_create_sampler(&mut self, desc: &SamplerDesc) -> Result<u64, String> {
        let key = SamplerKey {
            min_filter: desc.min_filter,
            mag_filter: desc.mag_filter,
            mip_filter: desc.mip_filter,
            address_u: desc.s_address,
            address_v: desc.t_address,
            address_w: desc.r_address,
            compare: desc.compare_func,
            anisotropy: desc.max_anisotropy.min(16),
        };
        if let Some(&s) = self.samplers.get(&key) {
            return Ok(s.as_raw());
        }
        let filter = |f: u32| {
            if f == 0 {
                vk::Filter::NEAREST
            } else {
                vk::Filter::LINEAR
            }
        };
        let address = |mode: u32| match mode {
            2 => vk::SamplerAddressMode::REPEAT,
            3 => vk::SamplerAddressMode::MIRRORED_REPEAT,
            4 | 5 => vk::SamplerAddressMode::CLAMP_TO_BORDER,
            _ => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        };
        let mipmap_mode = if desc.mip_filter == 2 {
            vk::SamplerMipmapMode::LINEAR
        } else {
            vk::SamplerMipmapMode::NEAREST
        };
        let (min_lod, max_lod) = if desc.mip_filter == 0
            || desc.min_filter == 0 && desc.mag_filter == 0 && desc.mip_filter == 0
        {
            (0.0, 0.0)
        } else if desc.mip_filter == 0 {
            (0.0, 0.0)
        } else {
            (0.0, 1000.0)
        };
        let compare_enable = desc.compare_func != 0;
        let ci = vk::SamplerCreateInfo {
            mag_filter: filter(desc.mag_filter),
            min_filter: filter(desc.min_filter),
            mipmap_mode,
            address_mode_u: address(desc.s_address),
            address_mode_v: address(desc.t_address),
            address_mode_w: address(desc.r_address),
            mip_lod_bias: 0.0,
            anisotropy_enable: if key.anisotropy > 1 {
                vk::TRUE
            } else {
                vk::FALSE
            },
            max_anisotropy: key.anisotropy.max(1) as f32,
            compare_enable: if compare_enable { vk::TRUE } else { vk::FALSE },
            compare_op: float_compare_op(desc.compare_func.saturating_sub(1)),
            min_lod,
            max_lod,
            border_color: vk::BorderColor::FLOAT_TRANSPARENT_BLACK,
            unnormalized_coordinates: vk::FALSE,
            ..Default::default()
        };
        let sampler = unsafe {
            self.device
                .create_sampler(&ci, None)
                .map_err(|e| format!("vkCreateSampler failed: {e:?}"))?
        };
        self.samplers.insert(key, sampler);
        Ok(sampler.as_raw())
    }

    pub fn ensure_texture(&mut self, t: &mut TextureData) -> Result<(), String> {
        if t.vk_image != 0 {
            return Ok(());
        }
        let pf = vk_format_for_pixel_format(t.pixel_format);
        let width = t.width.max(1);
        let height = t.height.max(1);
        let max_mips = 32 - width.max(height).leading_zeros();
        let mip_levels = t.mip_levels.max(1).min(max_mips.max(1));
        let (view_type, extent_depth, layers) = match t.texture_type {
            5 => (vk::ImageViewType::CUBE, 1, 6 * t.array_length.max(1)),
            6 => (vk::ImageViewType::CUBE_ARRAY, 1, 6 * t.array_length.max(1)),
            3 => (vk::ImageViewType::TYPE_2D_ARRAY, 1, t.array_length.max(1)),
            7 => (vk::ImageViewType::TYPE_3D, t.depth.max(1), 1),
            _ => {
                let layers = t.array_length.max(1);
                if layers > 1 {
                    (vk::ImageViewType::TYPE_2D_ARRAY, 1, layers)
                } else {
                    (vk::ImageViewType::TYPE_2D, 1, 1)
                }
            }
        };
        let usage = if pf.is_depth {
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC
        } else {
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC
        };
        unsafe {
            let is_3d = matches!(t.texture_type, 7);
            let image_flags = if matches!(t.texture_type, 5 | 6) {
                vk::ImageCreateFlags::CUBE_COMPATIBLE
            } else {
                vk::ImageCreateFlags::empty()
            };
            let image = self
                .device
                .create_image(
                    &vk::ImageCreateInfo {
                        flags: image_flags,
                        image_type: if is_3d {
                            vk::ImageType::TYPE_3D
                        } else {
                            vk::ImageType::TYPE_2D
                        },
                        format: pf.format,
                        extent: vk::Extent3D {
                            width,
                            height,
                            depth: extent_depth,
                        },
                        mip_levels,
                        array_layers: layers,
                        samples: vk::SampleCountFlags::TYPE_1,
                        tiling: vk::ImageTiling::OPTIMAL,
                        usage,
                        sharing_mode: vk::SharingMode::EXCLUSIVE,
                        initial_layout: vk::ImageLayout::UNDEFINED,
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateImage failed: {e:?}"))?;
            let req = self.device.get_image_memory_requirements(image);
            let mt = self
                .find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
                .or_else(|| {
                    self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())
                })
                .ok_or("vkAllocateMemory(image): no memory type")?;
            let memory = self
                .device
                .allocate_memory(
                    &vk::MemoryAllocateInfo {
                        allocation_size: req.size,
                        memory_type_index: mt,
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkAllocateMemory(image) failed: {e:?}"))?;
            self.device
                .bind_image_memory(image, memory, 0)
                .map_err(|e| format!("vkBindImageMemory failed: {e:?}"))?;
            let view = self
                .device
                .create_image_view(
                    &vk::ImageViewCreateInfo {
                        image,
                        view_type,
                        format: pf.format,
                        components: pf.swizzle,
                        subresource_range: vk::ImageSubresourceRange {
                            aspect_mask: pf.aspect,
                            base_mip_level: 0,
                            level_count: mip_levels,
                            base_array_layer: 0,
                            layer_count: layers,
                        },
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateImageView failed: {e:?}"))?;
            t.vk_image = image.as_raw();
            t.vk_view = view.as_raw();
            t.vk_memory = memory.as_raw();
            t.vk_format = pf.format.as_raw();
            t.vk_layout = vk::ImageLayout::UNDEFINED.as_raw();
            t.vk_aspect = pf.aspect.as_raw();
            t.vk_layers = layers;
            t.vk_is_depth = pf.is_depth;
            t.mip_levels = mip_levels;
        }
        Ok(())
    }

    unsafe fn one_shot<F: FnOnce(vk::CommandBuffer)>(&self, f: F) -> Result<(), String> {
        self.stat_cmd_allocs.set(self.stat_cmd_allocs.get() + 1);
        self.stat_staging_allocs
            .set(self.stat_staging_allocs.get() + 1);
        let cmd = self
            .device
            .allocate_command_buffers(&vk::CommandBufferAllocateInfo {
                command_pool: self.scratch_pool,
                level: vk::CommandBufferLevel::PRIMARY,
                command_buffer_count: 1,
                ..Default::default()
            })
            .map_err(|e| format!("allocate one_shot cmd failed: {e:?}"))?[0];
        self.device
            .begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo {
                    flags: vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT,
                    ..Default::default()
                },
            )
            .map_err(|e| format!("begin one_shot cmd failed: {e:?}"))?;
        f(cmd);
        self.device
            .end_command_buffer(cmd)
            .map_err(|e| format!("end one_shot cmd failed: {e:?}"))?;
        let fence = self
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)
            .map_err(|e| format!("one_shot fence failed: {e:?}"))?;
        let submit = vk::SubmitInfo {
            command_buffer_count: 1,
            p_command_buffers: &cmd,
            ..Default::default()
        };
        let res = self
            .device
            .queue_submit(self.queue, &[submit], fence)
            .map_err(|e| format!("one_shot submit failed: {e:?}"));
        if res.is_ok() {
            let _ = self.device.wait_for_fences(&[fence], true, 5_000_000_000);
        }
        self.device.destroy_fence(fence, None);
        self.device.free_command_buffers(self.scratch_pool, &[cmd]);
        res
    }

    unsafe fn create_staging_buffer(
        &self,
        size: u64,
    ) -> Result<(vk::Buffer, vk::DeviceMemory, *mut u8), String> {
        self.stat_staging_allocs
            .set(self.stat_staging_allocs.get() + 1);
        let size = size.max(4);
        let buffer = self
            .device
            .create_buffer(
                &vk::BufferCreateInfo {
                    size,
                    usage: vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
                    sharing_mode: vk::SharingMode::EXCLUSIVE,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("staging buffer: {e:?}"))?;
        let req = self.device.get_buffer_memory_requirements(buffer);
        let mt = self
            .find_memory_type(
                req.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )
            .ok_or("staging: no host-visible memory type")?;
        let memory = self
            .device
            .allocate_memory(
                &vk::MemoryAllocateInfo {
                    allocation_size: req.size,
                    memory_type_index: mt,
                    ..Default::default()
                },
                None,
            )
            .map_err(|e| format!("staging memory: {e:?}"))?;
        self.device
            .bind_buffer_memory(buffer, memory, 0)
            .map_err(|e| format!("staging bind: {e:?}"))?;
        let ptr = self
            .device
            .map_memory(memory, 0, req.size, vk::MemoryMapFlags::empty())
            .map_err(|e| format!("staging map: {e:?}"))? as *mut u8;
        Ok((buffer, memory, ptr))
    }

    pub fn upload_texture_region(
        &mut self,
        t: &mut TextureData,
        slice: u32,
        level: u32,
        region: super::Region,
        pixels: &[u8],
        bytes_per_row: usize,
    ) -> Result<(), String> {
        self.stat_upload_bytes
            .set(self.stat_upload_bytes.get() + pixels.len() as u64);
        self.ensure_texture(t)?;
        let pf = vk_format_for_pixel_format(t.pixel_format);
        if pf.is_depth {
            return Ok(());
        }
        let w = region.size[0].max(1) as usize;
        let h = region.size[1].max(1) as usize;
        let bpp = pf.bpp as usize;
        let tight_row = w * bpp;
        let mut tight = vec![0u8; tight_row * h];
        if t.pixel_format == 1 {
            // A8Unorm source -> (0, 0, 0, a) RGBA8.
            let src_row = if bytes_per_row == 0 { w } else { bytes_per_row };
            for y in 0..h {
                let src_start = y * src_row;
                if src_start >= pixels.len() {
                    break;
                }
                let row_avail = (pixels.len() - src_start).min(src_row);
                for x in 0..w.min(row_avail) {
                    let a = pixels[src_start + x];
                    let d = y * tight_row + x * 4;
                    tight[d..d + 4].copy_from_slice(&[0, 0, 0, a]);
                }
            }
        } else {
            let src_row = if bytes_per_row == 0 {
                tight_row
            } else {
                bytes_per_row
            };
            for y in 0..h {
                let src_start = y * src_row;
                if src_start >= pixels.len() {
                    break;
                }
                let n = tight_row.min(pixels.len() - src_start);
                tight[y * tight_row..y * tight_row + n]
                    .copy_from_slice(&pixels[src_start..src_start + n]);
            }
        }
        let extent = vk::Extent3D {
            width: region.size[0].max(1) as u32,
            height: region.size[1].max(1) as u32,
            depth: 1,
        };
        let level = level.min(t.mip_levels.saturating_sub(1));
        let image = vk::Image::from_raw(t.vk_image);
        let aspect = vk::ImageAspectFlags::from_raw(t.vk_aspect);
        // Put every subresource of a freshly created image into
        // SHADER_READ_ONLY_OPTIMAL once, so sampling an array/cube/mip chain
        // never hits an UNDEFINED layout on slices that were not uploaded yet.
        if t.vk_layout == vk::ImageLayout::UNDEFINED.as_raw() {
            unsafe {
                self.one_shot(|cmd| {
                    let init = vk::ImageMemoryBarrier {
                        src_access_mask: vk::AccessFlags::empty(),
                        dst_access_mask: vk::AccessFlags::SHADER_READ
                            | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                        old_layout: vk::ImageLayout::UNDEFINED,
                        new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                        src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                        dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                        image,
                        subresource_range: vk::ImageSubresourceRange {
                            aspect_mask: aspect,
                            base_mip_level: 0,
                            level_count: t.mip_levels.max(1),
                            base_array_layer: 0,
                            layer_count: t.vk_layers.max(1),
                        },
                        ..Default::default()
                    };
                    self.device.cmd_pipeline_barrier(
                        cmd,
                        vk::PipelineStageFlags::TOP_OF_PIPE,
                        vk::PipelineStageFlags::FRAGMENT_SHADER
                            | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                        vk::DependencyFlags::empty(),
                        &[],
                        &[],
                        &[init],
                    );
                })?;
            }
            t.vk_layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw();
        }
        let old_layout = vk::ImageLayout::from_raw(t.vk_layout);
        let (buffer, memory, ptr) = unsafe { self.create_staging_buffer(tight.len() as u64)? };
        unsafe {
            ptr::copy_nonoverlapping(tight.as_ptr(), ptr, tight.len());
            self.device.unmap_memory(memory);
        }
        let guard = StagingCleanup {
            device: &self.device,
            buffer,
            memory,
        };
        let base_layer = match t.texture_type {
            5 | 6 => (slice % 6) + (slice / 6) * 6,
            _ => slice.min(t.vk_layers.saturating_sub(1)),
        };
        let layer_count = if t.texture_type == 7 { 1 } else { 1 };
        let z_extent = if t.texture_type == 7 {
            region.size[2].max(1) as u32
        } else {
            1
        };
        unsafe {
            self.one_shot(|cmd| {
                let barrier = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                        | vk::AccessFlags::TRANSFER_WRITE,
                    dst_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                    old_layout,
                    new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        base_mip_level: level,
                        level_count: 1,
                        base_array_layer: base_layer,
                        layer_count,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TOP_OF_PIPE
                        | vk::PipelineStageFlags::TRANSFER
                        | vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier],
                );
                let copy = vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: aspect,
                        mip_level: level,
                        base_array_layer: base_layer,
                        layer_count,
                    },
                    image_offset: vk::Offset3D {
                        x: region.origin[0] as i32,
                        y: region.origin[1] as i32,
                        z: region.origin[2] as i32,
                    },
                    image_extent: vk::Extent3D {
                        width: extent.width,
                        height: extent.height,
                        depth: z_extent.min(extent.depth),
                    },
                };
                self.device.cmd_copy_buffer_to_image(
                    cmd,
                    buffer,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[copy],
                );
                let barrier2 = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                    dst_access_mask: vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                    old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        base_mip_level: level,
                        level_count: 1,
                        base_array_layer: base_layer,
                        layer_count,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier2],
                );
            })?;
        }
        drop(guard);
        t.vk_layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw();
        Ok(())
    }

    pub fn read_texture_region(
        &mut self,
        t: &mut TextureData,
        region: super::Region,
        row: usize,
        out: &mut [u8],
    ) -> Result<(), String> {
        self.ensure_texture(t)?;
        let pf = vk_format_for_pixel_format(t.pixel_format);
        let bpp = pf.bpp as usize;
        let tex_w = t.width.max(1) as usize;
        let tex_h = t.height.max(1) as usize;
        let staging_size = (tex_w * tex_h * bpp) as u64;
        let image = vk::Image::from_raw(t.vk_image);
        let aspect = vk::ImageAspectFlags::from_raw(t.vk_aspect);
        let old_layout = vk::ImageLayout::from_raw(t.vk_layout);
        let (buffer, memory, ptr) = unsafe { self.create_staging_buffer(staging_size)? };
        let guard = StagingCleanup {
            device: &self.device,
            buffer,
            memory,
        };
        unsafe {
            self.one_shot(|cmd| {
                let barrier = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                        | vk::AccessFlags::TRANSFER_WRITE,
                    dst_access_mask: vk::AccessFlags::TRANSFER_READ,
                    old_layout,
                    new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TOP_OF_PIPE
                        | vk::PipelineStageFlags::TRANSFER
                        | vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier],
                );
                let copy = vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: aspect,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D {
                        width: tex_w as u32,
                        height: tex_h as u32,
                        depth: 1,
                    },
                };
                self.device.cmd_copy_image_to_buffer(
                    cmd,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer,
                    &[copy],
                );
                let restore = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::TRANSFER_READ,
                    dst_access_mask: vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                    old_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[restore],
                );
            })?;
            let raw = std::slice::from_raw_parts(ptr, tex_w * tex_h * bpp);
            let x0 = (region.origin[0] as usize).min(tex_w);
            let y0 = (region.origin[1] as usize).min(tex_h);
            let w = (region.size[0].max(1) as usize).min(tex_w.saturating_sub(x0));
            let h = (region.size[1].max(1) as usize).min(tex_h.saturating_sub(y0));
            for y in 0..h {
                let dst_start = y * row;
                if dst_start >= out.len() {
                    break;
                }
                let copy_len = (w * bpp).min(out.len() - dst_start);
                let src_start = ((y0 + y) * tex_w + x0) * bpp;
                if src_start + copy_len <= raw.len() {
                    out[dst_start..dst_start + copy_len]
                        .copy_from_slice(&raw[src_start..src_start + copy_len]);
                }
            }
            self.device.unmap_memory(memory);
        }
        drop(guard);
        t.vk_layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw();
        Ok(())
    }

    pub fn read_texture_rgba_top_down(
        &mut self,
        t: &mut TextureData,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        self.ensure_texture(t)?;
        let w = width.max(1) as usize;
        let h = height.max(1) as usize;
        let size = (w * h * 4) as u64;
        let image = vk::Image::from_raw(t.vk_image);
        let aspect = vk::ImageAspectFlags::from_raw(t.vk_aspect);
        let old_layout = vk::ImageLayout::from_raw(t.vk_layout);
        let (buffer, memory, ptr) = unsafe { self.create_staging_buffer(size)? };
        let guard = StagingCleanup {
            device: &self.device,
            buffer,
            memory,
        };
        unsafe {
            self.one_shot(|cmd| {
                let barrier = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                        | vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::TRANSFER_WRITE,
                    dst_access_mask: vk::AccessFlags::TRANSFER_READ,
                    old_layout,
                    new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                        | vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier],
                );
                let copy = vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: aspect,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D {
                        width: w as u32,
                        height: h as u32,
                        depth: 1,
                    },
                };
                self.device.cmd_copy_image_to_buffer(
                    cmd,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer,
                    &[copy],
                );
                let restore = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::TRANSFER_READ,
                    dst_access_mask: vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                    old_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    new_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: aspect,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[restore],
                );
            })?;
            let raw = std::slice::from_raw_parts(ptr, w * h * 4);
            let mut out = raw.to_vec();
            self.device.unmap_memory(memory);
            if t.pixel_format == 80 || t.pixel_format == 81 {
                for px in out.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
            drop(guard);
            t.vk_layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw();
            Ok(out)
        }
    }

    pub fn begin_render_pass(
        &mut self,
        key: &RenderPassKey,
        color_tex: &TextureData,
        depth_tex: Option<&TextureData>,
        clear_color: [f32; 4],
        clear_depth: f32,
        clear_stencil: u32,
        width: u32,
        height: u32,
    ) -> Result<BeginPass, String> {
        unsafe {
            self.ensure_slot_ready()?;
        }
        let cmd_pool = self.frame_slots[self.cur_slot].command_pool;
        unsafe {
            let entry = self.get_or_create_render_pass(key)?;
            self.stat_cmd_allocs.set(self.stat_cmd_allocs.get() + 1);
            let cmd = self
                .device
                .allocate_command_buffers(&vk::CommandBufferAllocateInfo {
                    command_pool: cmd_pool,
                    level: vk::CommandBufferLevel::PRIMARY,
                    command_buffer_count: 1,
                    ..Default::default()
                })
                .map_err(|e| format!("allocate render cmd failed: {e:?}"))?[0];
            self.device
                .begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo {
                        flags: vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT,
                        ..Default::default()
                    },
                )
                .map_err(|e| format!("begin render cmd failed: {e:?}"))?;

            // Color attachment layout barrier.
            let color_aspect = vk::ImageAspectFlags::from_raw(color_tex.vk_aspect);
            let color_image = vk::Image::from_raw(color_tex.vk_image);
            let color_old = vk::ImageLayout::from_raw(color_tex.vk_layout);
            let color_barrier = vk::ImageMemoryBarrier {
                src_access_mask: vk::AccessFlags::SHADER_READ
                    | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                    | vk::AccessFlags::TRANSFER_WRITE,
                dst_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                    | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                old_layout: color_old,
                new_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                image: color_image,
                subresource_range: vk::ImageSubresourceRange {
                    aspect_mask: color_aspect,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                ..Default::default()
            };
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE
                    | vk::PipelineStageFlags::TRANSFER
                    | vk::PipelineStageFlags::FRAGMENT_SHADER
                    | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT | vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[color_barrier],
            );

            let mut attachment_views = vec![vk::ImageView::from_raw(color_tex.vk_view)];
            if let Some(dtex) = depth_tex {
                let d_aspect = vk::ImageAspectFlags::from_raw(dtex.vk_aspect);
                let d_image = vk::Image::from_raw(dtex.vk_image);
                let d_old = vk::ImageLayout::from_raw(dtex.vk_layout);
                let d_barrier = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE
                        | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ,
                    dst_access_mask: vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE
                        | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ,
                    old_layout: d_old,
                    new_layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image: d_image,
                    subresource_range: vk::ImageSubresourceRange {
                        aspect_mask: d_aspect,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TOP_OF_PIPE
                        | vk::PipelineStageFlags::TRANSFER
                        | vk::PipelineStageFlags::FRAGMENT_SHADER
                        | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS,
                    vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                        | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS
                        | vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[d_barrier],
                );
                attachment_views.push(vk::ImageView::from_raw(dtex.vk_view));
            }

            let fb_key = FramebufferKey {
                render_pass: entry.render_pass.as_raw(),
                color_view: color_tex.vk_view,
                depth_view: depth_tex.map(|d| d.vk_view).unwrap_or(0),
            };
            let framebuffer = if let Some(&fb) = self.framebuffers.get(&fb_key) {
                fb
            } else {
                let fb = self
                    .device
                    .create_framebuffer(
                        &vk::FramebufferCreateInfo {
                            render_pass: entry.render_pass,
                            attachment_count: attachment_views.len() as u32,
                            p_attachments: attachment_views.as_ptr(),
                            width: width.max(1),
                            height: height.max(1),
                            layers: 1,
                            ..Default::default()
                        },
                        None,
                    )
                    .map_err(|e| format!("vkCreateFramebuffer failed: {e:?}"))?;
                self.framebuffers.insert(fb_key, fb);
                fb
            };

            let mut clear_values = vec![vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: clear_color,
                },
            }];
            if depth_tex.is_some() {
                clear_values.push(vk::ClearValue {
                    depth_stencil: vk::ClearDepthStencilValue {
                        depth: clear_depth,
                        stencil: clear_stencil,
                    },
                });
            }
            let render_area = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent: vk::Extent2D {
                    width: width.max(1),
                    height: height.max(1),
                },
            };
            let pass_info = vk::RenderPassBeginInfo {
                render_pass: entry.render_pass,
                framebuffer,
                render_area,
                clear_value_count: clear_values.len() as u32,
                p_clear_values: clear_values.as_ptr(),
                ..Default::default()
            };
            self.device
                .cmd_begin_render_pass(cmd, &pass_info, vk::SubpassContents::INLINE);

            Ok(BeginPass {
                cmd: cmd.as_raw(),
                render_pass: entry.render_pass.as_raw(),
                color_format: entry.color_format.as_raw(),
                depth_format: entry.depth_format.as_raw(),
            })
        }
    }

    pub fn render_pass_layouts(&self, key: &RenderPassKey) -> (i32, i32) {
        let depth_final = if key.depth_format != vk::Format::UNDEFINED.as_raw() {
            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL.as_raw()
        } else {
            vk::ImageLayout::UNDEFINED.as_raw()
        };
        (
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw(),
            depth_final,
        )
    }

    pub fn end_render_pass_raw(&self, cmd_raw: u64) {
        unsafe {
            let cmd = vk::CommandBuffer::from_raw(cmd_raw);
            self.device.cmd_end_render_pass(cmd);
        }
    }

    pub fn end_command_buffer_raw(&self, cmd_raw: u64) {
        unsafe {
            let cmd = vk::CommandBuffer::from_raw(cmd_raw);
            let _ = self.device.end_command_buffer(cmd);
        }
    }

    pub unsafe fn get_or_create_render_pass(
        &mut self,
        key: &RenderPassKey,
    ) -> Result<RenderPassEntry, String> {
        if let Some(e) = self.render_passes.get(key) {
            return Ok(RenderPassEntry {
                render_pass: e.render_pass,
                color_format: e.color_format,
                depth_format: e.depth_format,
            });
        }
        let color_format = vk::Format::from_raw(key.color_format);
        let color_load = if key.color_load == 2 {
            vk::AttachmentLoadOp::CLEAR
        } else {
            vk::AttachmentLoadOp::LOAD
        };
        let mut attachments = vec![vk::AttachmentDescription {
            flags: vk::AttachmentDescriptionFlags::empty(),
            format: color_format,
            samples: vk::SampleCountFlags::TYPE_1,
            load_op: color_load,
            store_op: vk::AttachmentStoreOp::STORE,
            stencil_load_op: vk::AttachmentLoadOp::DONT_CARE,
            stencil_store_op: vk::AttachmentStoreOp::DONT_CARE,
            initial_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            final_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        }];
        let has_depth = key.depth_format != vk::Format::UNDEFINED.as_raw() && key.depth_format != 0;
        let depth_format = if has_depth {
            vk::Format::from_raw(key.depth_format)
        } else {
            vk::Format::UNDEFINED
        };
        if has_depth {
            let depth_load = if key.depth_load == 2 {
                vk::AttachmentLoadOp::CLEAR
            } else {
                vk::AttachmentLoadOp::LOAD
            };
            let has_stencil = color_space_has_stencil(depth_format);
            attachments.push(vk::AttachmentDescription {
                flags: vk::AttachmentDescriptionFlags::empty(),
                format: depth_format,
                samples: vk::SampleCountFlags::TYPE_1,
                load_op: depth_load,
                store_op: vk::AttachmentStoreOp::STORE,
                stencil_load_op: if has_stencil {
                    depth_load
                } else {
                    vk::AttachmentLoadOp::DONT_CARE
                },
                stencil_store_op: if has_stencil {
                    vk::AttachmentStoreOp::STORE
                } else {
                    vk::AttachmentStoreOp::DONT_CARE
                },
                initial_layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                final_layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            });
        }
        let color_ref = vk::AttachmentReference {
            attachment: 0,
            layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        };
        let depth_ref = vk::AttachmentReference {
            attachment: 1,
            layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
        };
        let mut subpass = vk::SubpassDescription {
            pipeline_bind_point: vk::PipelineBindPoint::GRAPHICS,
            color_attachment_count: 1,
            p_color_attachments: &color_ref,
            ..Default::default()
        };
        if has_depth {
            subpass.p_depth_stencil_attachment = &depth_ref;
        }
        let dependency = vk::SubpassDependency {
            src_subpass: vk::SUBPASS_EXTERNAL,
            dst_subpass: 0,
            src_stage_mask: vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS,
            dst_stage_mask: vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS,
            src_access_mask: vk::AccessFlags::empty(),
            dst_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
            dependency_flags: vk::DependencyFlags::empty(),
            ..Default::default()
        };
        let ci = vk::RenderPassCreateInfo {
            attachment_count: attachments.len() as u32,
            p_attachments: attachments.as_ptr(),
            subpass_count: 1,
            p_subpasses: &subpass,
            dependency_count: 1,
            p_dependencies: &dependency,
            ..Default::default()
        };
        let render_pass = self
            .device
            .create_render_pass(&ci, None)
            .map_err(|e| format!("vkCreateRenderPass failed: {e:?}"))?;
        let entry = RenderPassEntry {
            render_pass,
            color_format,
            depth_format,
        };
        self.render_passes.insert(
            *key,
            RenderPassEntry {
                render_pass,
                color_format,
                depth_format,
            },
        );
        Ok(entry)
    }

    pub fn instance_handle(&self) -> vk::Instance {
        self.instance.handle()
    }

    pub fn has_swapchain(&self) -> bool {
        self.swapchain.is_some()
    }

    pub fn attach_surface(
        &mut self,
        surface: vk::SurfaceKHR,
        drawable_size: (u32, u32),
    ) -> Result<(), String> {
        if !self.swapchain_supported {
            return Err("VK_KHR_swapchain not supported on this device".to_string());
        }
        unsafe {
            let surface_loader = ash::khr::surface::Instance::new(&self._entry, &self.instance);
            let supported = surface_loader
                .get_physical_device_surface_support(
                    self.physical_device,
                    self.queue_family,
                    surface,
                )
                .map_err(|e| format!("vkGetPhysicalDeviceSurfaceSupportKHR failed: {e:?}"))?;
            if !supported {
                return Err("graphics queue family does not support presentation".to_string());
            }
            let swapchain_loader = ash::khr::swapchain::Device::new(&self.instance, &self.device);
            let image_available = self
                .device
                .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
                .map_err(|e| format!("vkCreateSemaphore(image_available) failed: {e:?}"))?;
            let render_finished = self
                .device
                .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
                .map_err(|e| format!("vkCreateSemaphore(render_finished) failed: {e:?}"))?;
            let present_fence = self
                .device
                .create_fence(
                    &vk::FenceCreateInfo {
                        flags: vk::FenceCreateFlags::SIGNALED,
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateFence(present) failed: {e:?}"))?;
            let present_cmd = self
                .device
                .allocate_command_buffers(&vk::CommandBufferAllocateInfo {
                    command_pool: self.scratch_pool,
                    level: vk::CommandBufferLevel::PRIMARY,
                    command_buffer_count: 1,
                    ..Default::default()
                })
                .map_err(|e| format!("vkAllocateCommandBuffers(present) failed: {e:?}"))?[0];

            self.swapchain = Some(VkSwapchainState {
                surface_loader,
                swapchain_loader,
                surface,
                swapchain: vk::SwapchainKHR::null(),
                format: vk::Format::R8G8B8A8_UNORM,
                extent: vk::Extent2D {
                    width: drawable_size.0.max(1),
                    height: drawable_size.1.max(1),
                },
                images: Vec::new(),
                image_available,
                render_finished,
                present_cmd,
                present_fence,
            });
            self.recreate_swapchain(drawable_size)?;
            if let Some(sc) = self.swapchain.as_ref() {
                log!(
                    "[metal-vulkan] swapchain initialized: {}x{} fmt={} images={}",
                    sc.extent.width,
                    sc.extent.height,
                    sc.format.as_raw(),
                    sc.images.len()
                );
            }
            Ok(())
        }
    }

    fn recreate_swapchain(&mut self, drawable_size: (u32, u32)) -> Result<(), String> {
        let Some(sc) = self.swapchain.as_mut() else {
            return Ok(());
        };
        unsafe {
            let _ = self.device.device_wait_idle();
            let caps = sc
                .surface_loader
                .get_physical_device_surface_capabilities(self.physical_device, sc.surface)
                .map_err(|e| format!("vkGetPhysicalDeviceSurfaceCapabilitiesKHR failed: {e:?}"))?;

            let extent = if caps.current_extent.width != u32::MAX
                && caps.current_extent.height != u32::MAX
            {
                caps.current_extent
            } else {
                vk::Extent2D {
                    width: drawable_size
                        .0
                        .clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                    height: drawable_size
                        .1
                        .clamp(caps.min_image_extent.height, caps.max_image_extent.height),
                }
            };
            if extent.width == 0 || extent.height == 0 {
                if sc.swapchain != vk::SwapchainKHR::null() {
                    sc.swapchain_loader.destroy_swapchain(sc.swapchain, None);
                    sc.swapchain = vk::SwapchainKHR::null();
                    sc.images.clear();
                }
                return Ok(());
            }

            let formats = sc
                .surface_loader
                .get_physical_device_surface_formats(self.physical_device, sc.surface)
                .map_err(|e| format!("vkGetPhysicalDeviceSurfaceFormatsKHR failed: {e:?}"))?;
            let chosen_format = formats
                .iter()
                .copied()
                .find(|f| {
                    f.format == vk::Format::R8G8B8A8_UNORM
                        && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
                })
                .or_else(|| {
                    formats.iter().copied().find(|f| {
                        f.format == vk::Format::B8G8R8A8_UNORM
                            && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
                    })
                })
                .or_else(|| formats.first().copied())
                .ok_or("no Vulkan surface formats available")?;

            let mut min_image_count = caps.min_image_count + 1;
            if caps.max_image_count > 0 && min_image_count > caps.max_image_count {
                min_image_count = caps.max_image_count;
            }
            let pre_transform = if caps
                .supported_transforms
                .contains(vk::SurfaceTransformFlagsKHR::IDENTITY)
            {
                vk::SurfaceTransformFlagsKHR::IDENTITY
            } else {
                caps.current_transform
            };
            let composite_alpha = if caps
                .supported_composite_alpha
                .contains(vk::CompositeAlphaFlagsKHR::OPAQUE)
            {
                vk::CompositeAlphaFlagsKHR::OPAQUE
            } else if caps
                .supported_composite_alpha
                .contains(vk::CompositeAlphaFlagsKHR::INHERIT)
            {
                vk::CompositeAlphaFlagsKHR::INHERIT
            } else {
                vk::CompositeAlphaFlagsKHR::from_raw(
                    1u32 << caps.supported_composite_alpha.as_raw().trailing_zeros(),
                )
            };

            let old_swapchain = sc.swapchain;
            let ci = vk::SwapchainCreateInfoKHR {
                surface: sc.surface,
                min_image_count,
                image_format: chosen_format.format,
                image_color_space: chosen_format.color_space,
                image_extent: extent,
                image_array_layers: 1,
                image_usage: vk::ImageUsageFlags::COLOR_ATTACHMENT
                    | vk::ImageUsageFlags::TRANSFER_DST,
                image_sharing_mode: vk::SharingMode::EXCLUSIVE,
                pre_transform,
                composite_alpha,
                present_mode: vk::PresentModeKHR::FIFO,
                clipped: vk::TRUE,
                old_swapchain,
                ..Default::default()
            };
            let new_swapchain = sc
                .swapchain_loader
                .create_swapchain(&ci, None)
                .map_err(|e| format!("vkCreateSwapchainKHR failed: {e:?}"))?;
            if old_swapchain != vk::SwapchainKHR::null() {
                sc.swapchain_loader.destroy_swapchain(old_swapchain, None);
            }
            sc.swapchain = new_swapchain;
            sc.format = chosen_format.format;
            sc.extent = extent;
            sc.images = sc
                .swapchain_loader
                .get_swapchain_images(new_swapchain)
                .map_err(|e| format!("vkGetSwapchainImagesKHR failed: {e:?}"))?;
            Ok(())
        }
    }

    pub fn present_image(
        &mut self,
        src_image: vk::Image,
        src_layout: vk::ImageLayout,
        src_size: (u32, u32),
        drawable_size: (u32, u32),
        viewport: (i32, i32, i32, i32),
    ) -> Result<(), String> {
        if src_image == vk::Image::null() || src_size.0 == 0 || src_size.1 == 0 {
            return Ok(());
        }
        if self.swapchain.is_none() {
            return Ok(());
        }
        if self.swapchain.as_ref().unwrap().swapchain == vk::SwapchainKHR::null() {
            self.recreate_swapchain(drawable_size)?;
            if self.swapchain.as_ref().unwrap().swapchain == vk::SwapchainKHR::null() {
                return Ok(());
            }
        }
        unsafe {
            let (present_fence, image_available, render_finished, present_cmd) = {
                let sc = self.swapchain.as_ref().unwrap();
                (
                    sc.present_fence,
                    sc.image_available,
                    sc.render_finished,
                    sc.present_cmd,
                )
            };
            self.device
                .wait_for_fences(&[present_fence], true, u64::MAX)
                .map_err(|e| format!("vkWaitForFences(present) failed: {e:?}"))?;

            let acquired = {
                let sc = self.swapchain.as_ref().unwrap();
                sc.swapchain_loader.acquire_next_image(
                    sc.swapchain,
                    u64::MAX,
                    image_available,
                    vk::Fence::null(),
                )
            };
            let (image_index, acquire_suboptimal) = match acquired {
                Ok(pair) => pair,
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                    self.recreate_swapchain(drawable_size)?;
                    let sc = self.swapchain.as_ref().unwrap();
                    if sc.swapchain == vk::SwapchainKHR::null() {
                        return Ok(());
                    }
                    match sc.swapchain_loader.acquire_next_image(
                        sc.swapchain,
                        u64::MAX,
                        image_available,
                        vk::Fence::null(),
                    ) {
                        Ok(pair) => pair,
                        Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => return Ok(()),
                        Err(e) => return Err(format!("vkAcquireNextImageKHR retry failed: {e:?}")),
                    }
                }
                Err(e) => return Err(format!("vkAcquireNextImageKHR failed: {e:?}")),
            };

            let (dst_image, swap_extent) = {
                let sc = self.swapchain.as_ref().unwrap();
                (sc.images[image_index as usize], sc.extent)
            };

            self.device
                .reset_fences(&[present_fence])
                .map_err(|e| format!("vkResetFences(present) failed: {e:?}"))?;
            self.device
                .reset_command_buffer(present_cmd, vk::CommandBufferResetFlags::empty())
                .map_err(|e| format!("vkResetCommandBuffer(present) failed: {e:?}"))?;
            self.device
                .begin_command_buffer(
                    present_cmd,
                    &vk::CommandBufferBeginInfo {
                        flags: vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT,
                        ..Default::default()
                    },
                )
                .map_err(|e| format!("vkBeginCommandBuffer(present) failed: {e:?}"))?;

            let color_range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            let pre_barriers = [
                vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                        | vk::AccessFlags::MEMORY_WRITE,
                    dst_access_mask: vk::AccessFlags::TRANSFER_READ,
                    old_layout: src_layout,
                    new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image: src_image,
                    subresource_range: color_range,
                    ..Default::default()
                },
                vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::empty(),
                    dst_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                    old_layout: vk::ImageLayout::UNDEFINED,
                    new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image: dst_image,
                    subresource_range: color_range,
                    ..Default::default()
                },
            ];
            self.device.cmd_pipeline_barrier(
                present_cmd,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &pre_barriers,
            );

            let sw = swap_extent.width as i32;
            let sh = swap_extent.height as i32;
            let dw = drawable_size.0.max(1) as i32;
            let dh = drawable_size.1.max(1) as i32;
            let (vx, vy, vw, vh) = viewport;
            // Convert GL bottom-up viewport into Vulkan top-down coordinates
            // and scale to the swapchain extent if SDL's reported drawable
            // size differs from the surface's currentExtent.
            let dst_x0 = (vx as i64 * sw as i64 / dw as i64).clamp(0, sw as i64) as i32;
            let dst_x1 = ((vx + vw) as i64 * sw as i64 / dw as i64).clamp(0, sw as i64) as i32;
            let top_y0 = dh - (vy + vh);
            let top_y1 = dh - vy;
            let dst_y0 = (top_y0 as i64 * sh as i64 / dh as i64).clamp(0, sh as i64) as i32;
            let dst_y1 = (top_y1 as i64 * sh as i64 / dh as i64).clamp(0, sh as i64) as i32;

            if dst_x0 > 0 || dst_y0 > 0 || dst_x1 < sw || dst_y1 < sh {
                let black = vk::ClearColorValue {
                    float32: [0.0, 0.0, 0.0, 1.0],
                };
                self.device.cmd_clear_color_image(
                    present_cmd,
                    dst_image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &black,
                    &[color_range],
                );
                let clear_barrier = vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                    dst_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                    old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    new_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image: dst_image,
                    subresource_range: color_range,
                    ..Default::default()
                };
                self.device.cmd_pipeline_barrier(
                    present_cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[clear_barrier],
                );
            }

            if dst_x1 > dst_x0 && dst_y1 > dst_y0 {
                let region = vk::ImageBlit {
                    src_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    src_offsets: [
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: src_size.0 as i32,
                            y: src_size.1 as i32,
                            z: 1,
                        },
                    ],
                    dst_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    dst_offsets: [
                        vk::Offset3D {
                            x: dst_x0,
                            y: dst_y0,
                            z: 0,
                        },
                        vk::Offset3D {
                            x: dst_x1,
                            y: dst_y1,
                            z: 1,
                        },
                    ],
                };
                self.device.cmd_blit_image(
                    present_cmd,
                    src_image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    dst_image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                    vk::Filter::LINEAR,
                );
            }

            let mut post_barriers = Vec::with_capacity(2);
            post_barriers.push(vk::ImageMemoryBarrier {
                src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
                dst_access_mask: vk::AccessFlags::empty(),
                old_layout: vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                new_layout: vk::ImageLayout::PRESENT_SRC_KHR,
                src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                image: dst_image,
                subresource_range: color_range,
                ..Default::default()
            });
            if src_layout != vk::ImageLayout::UNDEFINED
                && src_layout != vk::ImageLayout::PREINITIALIZED
            {
                post_barriers.push(vk::ImageMemoryBarrier {
                    src_access_mask: vk::AccessFlags::TRANSFER_READ,
                    dst_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                        | vk::AccessFlags::SHADER_READ,
                    old_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    new_layout: src_layout,
                    src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
                    image: src_image,
                    subresource_range: color_range,
                    ..Default::default()
                });
            }
            self.device.cmd_pipeline_barrier(
                present_cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::ALL_GRAPHICS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &post_barriers,
            );

            self.device
                .end_command_buffer(present_cmd)
                .map_err(|e| format!("vkEndCommandBuffer(present) failed: {e:?}"))?;

            let wait_stages = [vk::PipelineStageFlags::TRANSFER];
            let wait_sems = [image_available];
            let sig_sems = [render_finished];
            let cmds = [present_cmd];
            let submit = vk::SubmitInfo {
                wait_semaphore_count: 1,
                p_wait_semaphores: wait_sems.as_ptr(),
                p_wait_dst_stage_mask: wait_stages.as_ptr(),
                command_buffer_count: 1,
                p_command_buffers: cmds.as_ptr(),
                signal_semaphore_count: 1,
                p_signal_semaphores: sig_sems.as_ptr(),
                ..Default::default()
            };
            self.device
                .queue_submit(self.queue, &[submit], present_fence)
                .map_err(|e| format!("vkQueueSubmit(present) failed: {e:?}"))?;

            let present_res = {
                let sc = self.swapchain.as_ref().unwrap();
                let swapchains = [sc.swapchain];
                let indices = [image_index];
                let pi = vk::PresentInfoKHR {
                    wait_semaphore_count: 1,
                    p_wait_semaphores: sig_sems.as_ptr(),
                    swapchain_count: 1,
                    p_swapchains: swapchains.as_ptr(),
                    p_image_indices: indices.as_ptr(),
                    ..Default::default()
                };
                sc.swapchain_loader.queue_present(self.queue, &pi)
            };
            match present_res {
                Ok(suboptimal) => {
                    if suboptimal || acquire_suboptimal {
                        let _ = self.recreate_swapchain(drawable_size);
                    }
                }
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                    let _ = self.recreate_swapchain(drawable_size);
                }
                Err(e) => return Err(format!("vkQueuePresentKHR failed: {e:?}")),
            }
            Ok(())
        }
    }

    pub unsafe fn destroy_texture(&mut self, t: &TextureData) {
        if t.vk_image == 0 {
            return;
        }
        if t.vk_view != 0 {
            self.device
                .destroy_image_view(vk::ImageView::from_raw(t.vk_view), None);
        }
        let image = vk::Image::from_raw(t.vk_image);
        self.device.destroy_image(image, None);
        if t.vk_memory != 0 {
            self.device
                .free_memory(vk::DeviceMemory::from_raw(t.vk_memory), None);
        }
    }

    pub fn take_profile_counters(&mut self) -> (u64, u64, u64, u64, u64) {
        (
            self.stat_desc_allocs.replace(0),
            self.stat_upload_bytes.replace(0),
            self.stat_staging_allocs.replace(0),
            self.stat_cmd_allocs.replace(0),
            self.stat_dyn_bytes.replace(0),
        )
    }

    pub fn debug_state(&self) -> String {
        let slots: Vec<String> = self
            .frame_slots
            .iter()
            .map(|s| {
                format!(
                    "off={} size={}MB use={} retired={}",
                    s.dyn_offset,
                    s.dyn_buf.size / (1024 * 1024),
                    s.in_use,
                    s.retired_buffers.len()
                )
            })
            .collect();
        format!(
            "cur={} prep={} [{}] pipe={} fbuf={} pass={} samp={}",
            self.cur_slot,
            self.slot_prepared,
            slots.join(" | "),
            self.pipelines.len(),
            self.framebuffers.len(),
            self.render_passes.len(),
            self.samplers.len(),
        )
    }

    /// Wait for the current slot's previous submission and reset its
    /// command/descriptor/dynamic allocations so it can record a new frame.
    pub unsafe fn ensure_slot_ready(&mut self) -> Result<(), String> {
        if self.slot_prepared {
            return Ok(());
        }
        let cur = self.cur_slot;
        self.wait_slot(cur)?;
        let slot = &mut self.frame_slots[cur];
        self.device
            .reset_command_pool(slot.command_pool, vk::CommandPoolResetFlags::empty())
            .map_err(|e| format!("vkResetCommandPool failed: {e:?}"))?;
        self.device
            .reset_descriptor_pool(slot.descriptor_pool, vk::DescriptorPoolResetFlags::empty())
            .map_err(|e| format!("vkResetDescriptorPool failed: {e:?}"))?;
        slot.dyn_offset = 0;
        for old in slot.retired_buffers.drain(..) {
            self.device.unmap_memory(old.memory);
            self.device.destroy_buffer(old.buffer, None);
            self.device.free_memory(old.memory, None);
        }
        self.slot_prepared = true;
        Ok(())
    }

    /// Submit the current slot without waiting for the GPU; returns the slot
    /// index so the caller can wait on it later (presentation/readback).
    pub unsafe fn submit_async(
        &mut self,
        cmds: &[vk::CommandBuffer],
        completed_blocks: Vec<u64>,
    ) -> Result<usize, String> {
        if cmds.is_empty() {
            return Ok(usize::MAX);
        }
        let cur = self.cur_slot;
        let fence = self.frame_slots[cur].fence;
        self.device
            .reset_fences(&[fence])
            .map_err(|e| format!("vkResetFences failed: {e:?}"))?;
        self.frame_slots[cur].completed_blocks = completed_blocks;
        let submit = vk::SubmitInfo {
            command_buffer_count: cmds.len() as u32,
            p_command_buffers: cmds.as_ptr(),
            ..Default::default()
        };
        if let Err(e) = self.device.queue_submit(self.queue, &[submit], fence) {
            self.frame_slots[cur].completed_blocks.clear();
            return Err(format!("vkQueueSubmit failed: {e:?}"));
        }
        self.frame_slots[cur].in_use = true;
        self.cur_slot = (cur + 1) % FRAME_SLOTS;
        self.slot_prepared = false;
        Ok(cur)
    }

    pub unsafe fn wait_slot(&mut self, idx: usize) -> Result<(), String> {
        if idx >= self.frame_slots.len() || !self.frame_slots[idx].in_use {
            return Ok(());
        }
        let fence = self.frame_slots[idx].fence;
        self.device
            .wait_for_fences(&[fence], true, u64::MAX)
            .map_err(|e| format!("vkWaitForFences failed: {e:?}"))?;
        self.frame_slots[idx].in_use = false;
        let blocks = std::mem::take(&mut self.frame_slots[idx].completed_blocks);
        self.ready_blocks.extend(blocks);
        Ok(())
    }

    pub fn poll_completed_blocks(&mut self) -> Vec<u64> {
        for i in 0..self.frame_slots.len() {
            if !self.frame_slots[i].in_use {
                continue;
            }
            let fence = self.frame_slots[i].fence;
            let signaled = unsafe { self.device.get_fence_status(fence).unwrap_or(false) };
            if signaled {
                unsafe {
                    let _ = self.wait_slot(i);
                }
            }
        }
        std::mem::take(&mut self.ready_blocks)
    }

    pub unsafe fn wait_all_submitted(&mut self) {
        for i in 0..self.frame_slots.len() {
            let _ = self.wait_slot(i);
        }
    }

    pub fn ubo_align(&self) -> u64 {
        self.ubo_align.max(16)
    }

    pub unsafe fn alloc_dyn_mut(
        &mut self,
        len: usize,
        align: u64,
    ) -> Result<(vk::Buffer, u64, &mut [u8]), String> {
        let needed = len as u64;
        let align = align.max(1);
        let cur = self.cur_slot;
        let cur_size = self.frame_slots[cur].dyn_buf.size;
        let mut offset = align_up(self.frame_slots[cur].dyn_offset, align);
        if offset + needed > cur_size {
            let new_size = (cur_size * 2).max(offset + needed + 1024 * 1024);
            let new_buf = self.create_dyn_buffer(new_size)?;
            let slot = &mut self.frame_slots[cur];
            let old = std::mem::replace(&mut slot.dyn_buf, new_buf);
            slot.retired_buffers.push(old);
            slot.dyn_offset = 0;
            offset = 0;
        }
        let slot = &mut self.frame_slots[cur];
        slot.dyn_offset = offset + needed;
        if len > 0 {
            self.stat_dyn_bytes.set(self.stat_dyn_bytes.get() + needed);
        }
        let slice = std::slice::from_raw_parts_mut(slot.dyn_buf.ptr.add(offset as usize), len);
        Ok((slot.dyn_buf.buffer, offset, slice))
    }

    pub unsafe fn alloc_dyn(&mut self, bytes: &[u8], align: u64) -> Result<DynAlloc, String> {
        let (buffer, offset, dst) = self.alloc_dyn_mut(bytes.len(), align)?;
        if !bytes.is_empty() {
            dst.copy_from_slice(bytes);
        }
        Ok(DynAlloc { buffer, offset })
    }

    pub fn record_draw(&mut self, call: DrawCall<'_>) -> Result<(), String> {
        unsafe {
            let enc = call.encoder;
            if enc.vk_cmd == 0 || !enc.pass_active {
                return Ok(());
            }
            let cmd = vk::CommandBuffer::from_raw(call.cmd);
            let pipe = call.pipeline;

            // Compute viewport and scissor.
            let vp = if enc.viewport_set {
                enc.viewport
            } else {
                [0.0, 0.0, enc.target_w as f64, enc.target_h as f64, 0.0, 1.0]
            };
            let vp_w = vp[2].max(0.0);
            let vp_h = vp[3].max(0.0);
            if vp_w < 1.0 || vp_h < 1.0 {
                return Ok(());
            }
            // Negative-height viewport flips Y to match Metal's top-left
            // origin.
            let viewport = vk::Viewport {
                x: vp[0] as f32,
                y: (vp[1] + vp_h) as f32,
                width: vp_w as f32,
                height: -(vp_h as f32),
                min_depth: vp[4].clamp(0.0, 1.0) as f32,
                max_depth: vp[5].clamp(0.0, 1.0) as f32,
            };
            let sci = if enc.scissor_set {
                enc.scissor
            } else {
                [0, 0, enc.target_w as i32, enc.target_h as i32]
            };
            let sx = sci[0].max(0);
            let sy = sci[1].max(0);
            let sw = sci[2].max(0).min(enc.target_w as i32 - sx).max(0);
            let sh = sci[3].max(0).min(enc.target_h as i32 - sy).max(0);
            if sw == 0 || sh == 0 {
                return Ok(());
            }
            let scissor = vk::Rect2D {
                offset: vk::Offset2D { x: sx, y: sy },
                extent: vk::Extent2D {
                    width: sw as u32,
                    height: sh as u32,
                },
            };

            let depth_state = call.depth_state;
            let depth_active = call.depth_format != vk::Format::UNDEFINED
                && enc.has_depth
                && depth_state.is_some()
                && pipe.depth_format != 0;
            let depth_write = depth_active && depth_state.map(|d| d.write).unwrap_or(false);
            let depth_compare = depth_state.map(|d| d.compare).unwrap_or(7);
            let stencil_active = call.depth_format != vk::Format::UNDEFINED
                && enc.has_depth
                && pipe.stencil_format != 0
                && (call.front_stencil.is_some() || call.back_stencil.is_some());
            let front_fields = call
                .front_stencil
                .map(|s| {
                    [
                        s.stencil_compare,
                        s.depth_stencil_pass,
                        s.stencil_failure,
                        s.read_mask,
                        s.write_mask,
                        0,
                    ]
                })
                .unwrap_or([7, 0, 0, 0, 0, 0]);
            let back_fields = call
                .back_stencil
                .map(|s| {
                    [
                        s.stencil_compare,
                        s.depth_stencil_pass,
                        s.stencil_failure,
                        s.read_mask,
                        s.write_mask,
                        0,
                    ]
                })
                .unwrap_or([7, 0, 0, 0, 0, 0]);

            let topology = match call.primitive {
                0 => vk::PrimitiveTopology::POINT_LIST,
                1 => vk::PrimitiveTopology::LINE_LIST,
                2 => vk::PrimitiveTopology::LINE_STRIP,
                4 => vk::PrimitiveTopology::TRIANGLE_STRIP,
                _ => vk::PrimitiveTopology::TRIANGLE_LIST,
            };
            let key = PipelineKey {
                pipeline_token: enc.pipeline,
                render_pass: call.render_pass,
                cull_mode: enc.cull_mode,
                winding: enc.winding,
                depth_test: depth_active,
                depth_write,
                depth_compare,
                depth_bias: enc.depth_bias.iter().any(|v| *v != 0.0),
                stencil_test: stencil_active,
                stencil_front: front_fields,
                stencil_back: back_fields,
                topology: topology.as_raw(),
                blend_enabled: pipe.blend.enabled,
                write_mask: pipe.blend.write_mask,
                src_rgb: pipe.blend.src_rgb,
                dst_rgb: pipe.blend.dst_rgb,
                rgb_op: pipe.blend.rgb_op,
                src_alpha: pipe.blend.src_alpha,
                dst_alpha: pipe.blend.dst_alpha,
                alpha_op: pipe.blend.alpha_op,
            };
            let pipeline = if let Some(&p) = self.pipelines.get(&key) {
                p
            } else {
                let p = self.build_graphics_pipeline(
                    &key,
                    &call,
                    depth_active,
                    depth_write,
                    depth_compare,
                    stencil_active,
                    topology,
                )?;
                self.pipelines.insert(key, p);
                p
            };

            // Descriptor set update using zero-allocation stack arrays.
            self.stat_desc_allocs.set(self.stat_desc_allocs.get() + 1);
            let desc_pool = self.frame_slots[self.cur_slot].descriptor_pool;
            let set = self
                .device
                .allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo {
                    descriptor_pool: desc_pool,
                    descriptor_set_count: 1,
                    p_set_layouts: &self.descriptor_set_layout,
                    ..Default::default()
                })
                .map_err(|e| format!("vkAllocateDescriptorSets failed: {e:?}"))?[0];

            let mut buf_infos = [vk::DescriptorBufferInfo::default(); 32];
            let mut img_infos = [vk::DescriptorImageInfo::default(); 32];
            let mut smp_infos = [vk::DescriptorImageInfo::default(); 32];
            let mut writes = [vk::WriteDescriptorSet::default(); 96];
            let mut n_buf = 0usize;
            let mut n_img = 0usize;
            let mut n_smp = 0usize;
            let mut n_writes = 0usize;

            for &(binding, buffer, offset, size) in call.ubo_binds {
                if n_buf >= buf_infos.len() {
                    break;
                }
                buf_infos[n_buf] = vk::DescriptorBufferInfo {
                    buffer,
                    offset,
                    range: size,
                };
                writes[n_writes] = vk::WriteDescriptorSet {
                    dst_set: set,
                    dst_binding: binding,
                    dst_array_element: 0,
                    descriptor_count: 1,
                    descriptor_type: vk::DescriptorType::UNIFORM_BUFFER,
                    p_image_info: ptr::null(),
                    p_buffer_info: &buf_infos[n_buf] as *const _,
                    p_texel_buffer_view: ptr::null(),
                    ..Default::default()
                };
                n_buf += 1;
                n_writes += 1;
            }
            let mut seen_images = 0u128;
            let mut seen_samplers = 0u128;
            for tex in call.textures {
                let ibit = 1u128.checked_shl(tex.image_binding).unwrap_or(0);
                if ibit != 0 && (seen_images & ibit) == 0 && n_img < img_infos.len() {
                    seen_images |= ibit;
                    img_infos[n_img] = vk::DescriptorImageInfo {
                        sampler: vk::Sampler::null(),
                        image_view: vk::ImageView::from_raw(tex.view),
                        image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    };
                    writes[n_writes] = vk::WriteDescriptorSet {
                        dst_set: set,
                        dst_binding: tex.image_binding,
                        dst_array_element: 0,
                        descriptor_count: 1,
                        descriptor_type: vk::DescriptorType::SAMPLED_IMAGE,
                        p_image_info: &img_infos[n_img] as *const _,
                        p_buffer_info: ptr::null(),
                        p_texel_buffer_view: ptr::null(),
                        ..Default::default()
                    };
                    n_img += 1;
                    n_writes += 1;
                }
                let sbit = 1u128.checked_shl(tex.sampler_binding).unwrap_or(0);
                if sbit != 0 && (seen_samplers & sbit) == 0 && n_smp < smp_infos.len() {
                    seen_samplers |= sbit;
                    smp_infos[n_smp] = vk::DescriptorImageInfo {
                        sampler: vk::Sampler::from_raw(tex.sampler),
                        image_view: vk::ImageView::null(),
                        image_layout: vk::ImageLayout::UNDEFINED,
                    };
                    writes[n_writes] = vk::WriteDescriptorSet {
                        dst_set: set,
                        dst_binding: tex.sampler_binding,
                        dst_array_element: 0,
                        descriptor_count: 1,
                        descriptor_type: vk::DescriptorType::SAMPLER,
                        p_image_info: &smp_infos[n_smp] as *const _,
                        p_buffer_info: ptr::null(),
                        p_texel_buffer_view: ptr::null(),
                        ..Default::default()
                    };
                    n_smp += 1;
                    n_writes += 1;
                }
            }
            if n_writes > 0 {
                self.device.update_descriptor_sets(&writes[..n_writes], &[]);
            }

            // Record commands.
            self.device.cmd_set_viewport(cmd, 0, &[viewport]);
            self.device.cmd_set_scissor(cmd, 0, &[scissor]);
            self.device
                .cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            self.device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline_layout,
                0,
                &[set],
                &[],
            );
            self.device.cmd_set_blend_constants(cmd, &enc.blend_color);
            self.device.cmd_set_stencil_reference(
                cmd,
                vk::StencilFaceFlags::FRONT_AND_BACK,
                enc.stencil_ref,
            );
            // Metal: setDepthBias(constant, slopeScale, clamp); Vulkan order is
            // (constantFactor, clamp, slopeFactor).
            let depth_bias_clamp = if self.depth_bias_clamp_supported {
                enc.depth_bias[2]
            } else {
                0.0
            };
            self.device.cmd_set_depth_bias(
                cmd,
                enc.depth_bias[0],
                depth_bias_clamp,
                enc.depth_bias[1],
            );
            for &(buffer_index, buffer, offset) in call.vertex_binds {
                self.device
                    .cmd_bind_vertex_buffers(cmd, buffer_index, &[buffer], &[offset]);
            }
            if let Some((buffer, offset)) = call.index_bind {
                let index_type = if call.index32 {
                    vk::IndexType::UINT32
                } else {
                    vk::IndexType::UINT16
                };
                self.device
                    .cmd_bind_index_buffer(cmd, buffer, offset, index_type);
                self.device.cmd_draw_indexed(
                    cmd,
                    call.index_count,
                    call.instance_count.max(1),
                    0,
                    call.vertex_offset,
                    call.base_instance,
                );
            }
            Ok(())
        }
    }

    unsafe fn build_graphics_pipeline(
        &mut self,
        key: &PipelineKey,
        call: &DrawCall<'_>,
        depth_active: bool,
        depth_write: bool,
        depth_compare: u32,
        stencil_active: bool,
        topology: vk::PrimitiveTopology,
    ) -> Result<vk::Pipeline, String> {
        let pipe = call.pipeline;
        let make_module = |spv_words: &[u32]| -> Result<vk::ShaderModule, String> {
            self.device
                .create_shader_module(
                    &vk::ShaderModuleCreateInfo {
                        code_size: spv_words.len() * 4,
                        p_code: spv_words.as_ptr(),
                        ..Default::default()
                    },
                    None,
                )
                .map_err(|e| format!("vkCreateShaderModule failed: {e:?}"))
        };
        let vs_module = make_module(&pipe.vertex.spv)?;
        let fs_module = make_module(&pipe.fragment.spv)?;
        let entry_vs = CString::new("main").unwrap();
        let entry_fs = CString::new("main").unwrap();
        let stages = [
            vk::PipelineShaderStageCreateInfo {
                stage: vk::ShaderStageFlags::VERTEX,
                module: vs_module,
                p_name: entry_vs.as_ptr(),
                ..Default::default()
            },
            vk::PipelineShaderStageCreateInfo {
                stage: vk::ShaderStageFlags::FRAGMENT,
                module: fs_module,
                p_name: entry_fs.as_ptr(),
                ..Default::default()
            },
        ];

        let mut attr_descs: Vec<vk::VertexInputAttributeDescription> = Vec::new();
        for attr in &pipe.attrs {
            let Some(format) = vk_vertex_format(attr.format) else {
                if self.warned_vertex_formats.insert(attr.format) {
                    log!("[metal-vulkan] unsupported vertex format {}", attr.format);
                }
                continue;
            };
            let layout = pipe
                .layouts
                .get(&attr.buffer_index)
                .cloned()
                .unwrap_or_default();
            if layout.stride == 0 {
                continue;
            }
            attr_descs.push(vk::VertexInputAttributeDescription {
                location: attr.location,
                binding: attr.buffer_index,
                format,
                offset: attr.offset,
            });
        }
        attr_descs.sort_by_key(|a| a.location);
        let mut binding_descs: Vec<vk::VertexInputBindingDescription> = Vec::new();
        for attr in &pipe.attrs {
            if binding_descs.iter().any(|b| b.binding == attr.buffer_index) {
                continue;
            }
            let layout = pipe
                .layouts
                .get(&attr.buffer_index)
                .cloned()
                .unwrap_or_default();
            if layout.stride == 0 || vk_vertex_format(attr.format).is_none() {
                continue;
            }
            let input_rate = if layout.step_function == 2 {
                vk::VertexInputRate::INSTANCE
            } else {
                vk::VertexInputRate::VERTEX
            };
            binding_descs.push(vk::VertexInputBindingDescription {
                binding: attr.buffer_index,
                stride: layout.stride,
                input_rate,
            });
        }
        binding_descs.sort_by_key(|b| b.binding);
        let vertex_input = vk::PipelineVertexInputStateCreateInfo {
            vertex_binding_description_count: binding_descs.len() as u32,
            p_vertex_binding_descriptions: binding_descs.as_ptr(),
            vertex_attribute_description_count: attr_descs.len() as u32,
            p_vertex_attribute_descriptions: attr_descs.as_ptr(),
            ..Default::default()
        };
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo {
            topology,
            primitive_restart_enable: vk::FALSE,
            ..Default::default()
        };
        let viewport_state = vk::PipelineViewportStateCreateInfo {
            viewport_count: 1,
            scissor_count: 1,
            ..Default::default()
        };
        let cull_mode = match key.cull_mode {
            1 => vk::CullModeFlags::FRONT,
            2 => vk::CullModeFlags::BACK,
            _ => vk::CullModeFlags::NONE,
        };
        let front_face = if key.winding == 0 {
            vk::FrontFace::CLOCKWISE
        } else {
            vk::FrontFace::COUNTER_CLOCKWISE
        };
        let rasterization = vk::PipelineRasterizationStateCreateInfo {
            depth_clamp_enable: vk::FALSE,
            rasterizer_discard_enable: vk::FALSE,
            polygon_mode: vk::PolygonMode::FILL,
            cull_mode,
            front_face,
            depth_bias_enable: if key.depth_bias { vk::TRUE } else { vk::FALSE },
            depth_bias_constant_factor: 0.0,
            depth_bias_clamp: 0.0,
            depth_bias_slope_factor: 0.0,
            line_width: 1.0,
            ..Default::default()
        };
        let multisample = vk::PipelineMultisampleStateCreateInfo {
            rasterization_samples: vk::SampleCountFlags::TYPE_1,
            sample_shading_enable: vk::FALSE,
            min_sample_shading: 1.0,
            p_sample_mask: ptr::null(),
            alpha_to_coverage_enable: vk::FALSE,
            alpha_to_one_enable: vk::FALSE,
            ..Default::default()
        };
        let mut stencil_front = vk::StencilOpState::default();
        let mut stencil_back = vk::StencilOpState::default();
        if stencil_active {
            let f = key.stencil_front;
            stencil_front = vk::StencilOpState {
                fail_op: stencil_op(f[2]),
                pass_op: stencil_op(f[1]),
                depth_fail_op: stencil_op(f[1]),
                compare_op: float_compare_op(f[0]),
                compare_mask: f[3],
                write_mask: f[4],
                reference: 0,
            };
            let b = key.stencil_back;
            stencil_back = vk::StencilOpState {
                fail_op: stencil_op(b[2]),
                pass_op: stencil_op(b[1]),
                depth_fail_op: stencil_op(b[1]),
                compare_op: float_compare_op(b[0]),
                compare_mask: b[3],
                write_mask: b[4],
                reference: 0,
            };
        }
        let has_depth = call.depth_format != vk::Format::UNDEFINED;
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo {
            depth_test_enable: if depth_active { vk::TRUE } else { vk::FALSE },
            depth_write_enable: if depth_write { vk::TRUE } else { vk::FALSE },
            depth_compare_op: float_compare_op(depth_compare),
            depth_bounds_test_enable: vk::FALSE,
            stencil_test_enable: if stencil_active { vk::TRUE } else { vk::FALSE },
            front: stencil_front,
            back: stencil_back,
            min_depth_bounds: 0.0,
            max_depth_bounds: 1.0,
            ..Default::default()
        };
        let write_mask = vk::ColorComponentFlags::from_raw(key.write_mask & 0xf);
        let blend_attachment = vk::PipelineColorBlendAttachmentState {
            blend_enable: if key.blend_enabled {
                vk::TRUE
            } else {
                vk::FALSE
            },
            src_color_blend_factor: blend_factor(key.src_rgb),
            dst_color_blend_factor: blend_factor(key.dst_rgb),
            color_blend_op: blend_op(key.rgb_op),
            src_alpha_blend_factor: blend_factor(key.src_alpha),
            dst_alpha_blend_factor: blend_factor(key.dst_alpha),
            alpha_blend_op: blend_op(key.alpha_op),
            color_write_mask: write_mask,
        };
        let color_blend = vk::PipelineColorBlendStateCreateInfo {
            logic_op_enable: vk::FALSE,
            logic_op: vk::LogicOp::COPY,
            attachment_count: 1,
            p_attachments: &blend_attachment,
            blend_constants: [0.0; 4],
            ..Default::default()
        };
        let dynamic_states = [
            vk::DynamicState::VIEWPORT,
            vk::DynamicState::SCISSOR,
            vk::DynamicState::DEPTH_BIAS,
            vk::DynamicState::BLEND_CONSTANTS,
            vk::DynamicState::STENCIL_REFERENCE,
        ];
        let dynamic_state = vk::PipelineDynamicStateCreateInfo {
            dynamic_state_count: dynamic_states.len() as u32,
            p_dynamic_states: dynamic_states.as_ptr(),
            ..Default::default()
        };
        let depth_format = call.depth_format;
        let stencil_format = if stencil_active && has_depth {
            depth_format
        } else {
            vk::Format::UNDEFINED
        };
        let ci = vk::GraphicsPipelineCreateInfo {
            stage_count: stages.len() as u32,
            p_stages: stages.as_ptr(),
            p_vertex_input_state: &vertex_input,
            p_input_assembly_state: &input_assembly,
            p_tessellation_state: ptr::null(),
            p_viewport_state: &viewport_state,
            p_rasterization_state: &rasterization,
            p_multisample_state: &multisample,
            p_depth_stencil_state: &depth_stencil,
            p_color_blend_state: &color_blend,
            p_dynamic_state: &dynamic_state,
            layout: self.pipeline_layout,
            render_pass: vk::RenderPass::from_raw(call.render_pass),
            subpass: 0,
            base_pipeline_handle: vk::Pipeline::null(),
            base_pipeline_index: -1,
            ..Default::default()
        };
        let result = self
            .device
            .create_graphics_pipelines(vk::PipelineCache::null(), &[ci], None);
        let pipeline = match result {
            Ok(mut v) => v.remove(0),
            Err((mut v, res)) => {
                self.device.destroy_shader_module(vs_module, None);
                self.device.destroy_shader_module(fs_module, None);
                if let Some(p) = v.pop() {
                    if p != vk::Pipeline::null() {
                        self.device.destroy_pipeline(p, None);
                    }
                }
                return Err(format!(
                    "vkCreateGraphicsPipelines failed: {res:?} (depth_fmt={:#x} stencil_fmt={:#x} color_fmt={:#x})",
                    depth_format.as_raw(),
                    stencil_format.as_raw(),
                    call.color_format.as_raw()
                ));
            }
        };
        self.device.destroy_shader_module(vs_module, None);
        self.device.destroy_shader_module(fs_module, None);
        Ok(pipeline)
    }

    #[allow(dead_code)]
    fn stage_bindings(stage: &TranslatedStage, is_vertex: bool) -> Vec<(u32, u32)> {
        let base_img = if is_vertex { VTEX_BASE } else { FTEX_BASE };
        let base_samp = if is_vertex { VSAMP_BASE } else { FSAMP_BASE };
        sorted_stage_textures(stage)
            .into_iter()
            .map(|idx| (base_img + idx, base_samp + idx))
            .collect()
    }

    #[allow(dead_code)]
    fn ubo_binding(&self, is_vertex: bool, binding: u32) -> u32 {
        if is_vertex {
            VBUF_BASE + binding
        } else {
            FBUF_BASE + binding
        }
    }
}

struct StagingCleanup<'a> {
    device: &'a Device,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
}

impl Drop for StagingCleanup<'_> {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_buffer(self.buffer, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

unsafe fn load_vulkan_entry() -> Result<Entry, String> {
    match Entry::load() {
        Ok(e) => Ok(e),
        Err(first_err) => {
            let mut candidates: Vec<&str> = Vec::new();
            #[cfg(target_os = "macos")]
            {
                candidates.extend([
                    "/opt/homebrew/lib/libvulkan.dylib",
                    "/opt/homebrew/lib/libvulkan.1.dylib",
                    "/usr/local/lib/libvulkan.dylib",
                    "/usr/local/lib/libMoltenVK.dylib",
                ]);
            }
            #[cfg(target_os = "android")]
            {
                candidates.extend(["libvulkan.so", "/system/lib64/libvulkan.so"]);
            }
            for path in candidates {
                if let Ok(e) = Entry::load_from(path) {
                    log!("[metal-vulkan] loaded Vulkan from {path}");
                    return Ok(e);
                }
            }
            Err(format!("cannot load Vulkan loader: {first_err:?}"))
        }
    }
}

// Keep imports used by generic helper functions referenced from parent.
#[allow(dead_code)]
fn _unused(_s: Scalar, _t: Ty, _c: &CompiledShader) {}
