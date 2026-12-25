//! Shared Metal HLE descriptor data structures and pure-data ObjC selector
//! dispatchers used across the macOS Metal, GLES, and Vulkan ARM64 backends.

use crate::arm64_metal::MetalReply;

pub(crate) fn is_metal_layer_selector(selector: &str) -> bool {
    matches!(
        selector,
        "setDevice:"
            | "device"
            | "setPixelFormat:"
            | "pixelFormat"
            | "setFramebufferOnly:"
            | "framebufferOnly"
            | "setDrawableSize:"
            | "drawableSize"
            | "nextDrawable"
            | "setAllowsNextDrawableTimeout:"
            | "setMaximumDrawableCount:"
            | "setOpaque:"
    )
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TexDesc {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) depth: u32,
    pub(crate) mip_levels: u32,
    pub(crate) array_length: u32,
    pub(crate) sample_count: u32,
    pub(crate) pixel_format: u32,
    pub(crate) texture_type: u32,
    pub(crate) storage_mode: u32,
    pub(crate) usage: u32,
}

impl TexDesc {
    pub(crate) fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            depth: 0,
            mip_levels: 1,
            array_length: 1,
            sample_count: 1,
            pixel_format: 0,
            texture_type: 2,
            storage_mode: 0,
            usage: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DepthDesc {
    pub(crate) compare: u32,
    pub(crate) write: bool,
    pub(crate) front_stencil: u64,
    pub(crate) back_stencil: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StencilDesc {
    pub(crate) stencil_compare: u32,
    pub(crate) depth_stencil_pass: u32,
    pub(crate) stencil_failure: u32,
    pub(crate) read_mask: u32,
    pub(crate) write_mask: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct BlendState {
    pub(crate) enabled: bool,
    pub(crate) write_mask: u32,
    pub(crate) rgb_op: u32,
    pub(crate) alpha_op: u32,
    pub(crate) src_rgb: u32,
    pub(crate) src_alpha: u32,
    pub(crate) dst_rgb: u32,
    pub(crate) dst_alpha: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AttachmentData {
    pub(crate) kind: u8, // 0 color, 1 depth, 2 stencil
    pub(crate) texture: u64,
    pub(crate) resolve_texture: u64,
    pub(crate) level: u64,
    pub(crate) slice: u64,
    pub(crate) depth_plane: u64,
    pub(crate) load_action: u64,
    pub(crate) store_action: u64,
    pub(crate) clear_color: [f64; 4],
    pub(crate) clear_depth: f64,
    pub(crate) clear_stencil: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RenderPassData {
    pub(crate) color_array: u64,
    pub(crate) depth_attachment: u64,
    pub(crate) stencil_attachment: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineDescData {
    pub(crate) vertex_fn: u64,
    pub(crate) fragment_fn: u64,
    pub(crate) vertex_desc: u64,
    pub(crate) color_array: u64,
    pub(crate) depth_format: u32,
    pub(crate) stencil_format: u32,
    pub(crate) sample_count: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct VertexAttrDesc {
    pub(crate) format: u32,
    pub(crate) offset: u32,
    pub(crate) buffer_index: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct VertexLayoutDesc {
    pub(crate) stride: u32,
    pub(crate) step_function: u32,
    pub(crate) step_rate: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct VertexDescData {
    pub(crate) attributes: u64,
    pub(crate) layouts: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LayerData {
    pub(crate) device: u64,
    pub(crate) pixel_format: u32,
    pub(crate) framebuffer_only: bool,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) contents_scale: f64,
    pub(crate) current_drawable: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DrawableData {
    pub(crate) texture: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixel_format: u32,
}

#[inline]
fn scalar(x0: u64) -> Option<MetalReply> {
    Some(MetalReply {
        x0,
        ..Default::default()
    })
}

#[inline]
fn void() -> Option<MetalReply> {
    Some(MetalReply::default())
}

pub(crate) fn dispatch_tex_desc(d: &mut TexDesc, selector: &str, a0: u64) -> Option<MetalReply> {
    match selector {
        "setPixelFormat:" => {
            d.pixel_format = a0 as u32;
            void()
        }
        "pixelFormat" => scalar(d.pixel_format as u64),
        "setWidth:" => {
            d.width = a0 as u32;
            void()
        }
        "width" => scalar(d.width as u64),
        "setHeight:" => {
            d.height = a0 as u32;
            void()
        }
        "height" => scalar(d.height as u64),
        "setDepth:" => {
            d.depth = a0 as u32;
            void()
        }
        "depth" => scalar(d.depth as u64),
        "setMipmapLevelCount:" => {
            d.mip_levels = a0 as u32;
            void()
        }
        "mipmapLevelCount" => scalar(d.mip_levels as u64),
        "setArrayLength:" => {
            d.array_length = a0 as u32;
            void()
        }
        "arrayLength" => scalar(d.array_length as u64),
        "setSampleCount:" => {
            d.sample_count = a0 as u32;
            void()
        }
        "sampleCount" => scalar(d.sample_count as u64),
        "setTextureType:" => {
            d.texture_type = a0 as u32;
            void()
        }
        "textureType" => scalar(d.texture_type as u64),
        "setStorageMode:" | "setResourceOptions:" => {
            d.storage_mode = a0 as u32;
            void()
        }
        "storageMode" | "resourceOptions" => scalar(d.storage_mode as u64),
        "setUsage:" => {
            d.usage = a0 as u32;
            void()
        }
        "usage" => scalar(d.usage as u64),
        "setHazardTrackingMode:" | "setCpuCacheMode:" | "setLabel:" => void(),
        _ => None,
    }
}

pub(crate) fn dispatch_depth_desc(
    d: &mut DepthDesc,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "setDepthCompareFunction:" => {
            d.compare = a0 as u32;
            void()
        }
        "depthCompareFunction" => scalar(d.compare as u64),
        "setDepthWriteEnabled:" => {
            d.write = a0 != 0;
            void()
        }
        "depthWriteEnabled" => scalar(d.write as u64),
        "setFrontFaceStencil:" => {
            d.front_stencil = a0;
            void()
        }
        "frontFaceStencil" => scalar(d.front_stencil),
        "setBackFaceStencil:" => {
            d.back_stencil = a0;
            void()
        }
        "backFaceStencil" => scalar(d.back_stencil),
        "setLabel:" => void(),
        _ => None,
    }
}

pub(crate) fn dispatch_stencil_desc(
    s: &mut StencilDesc,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "setStencilCompareFunction:" => {
            s.stencil_compare = a0 as u32;
            void()
        }
        "stencilCompareFunction" => scalar(s.stencil_compare as u64),
        "setDepthStencilPassOperation:" => {
            s.depth_stencil_pass = a0 as u32;
            void()
        }
        "depthStencilPassOperation" => scalar(s.depth_stencil_pass as u64),
        "setStencilFailureOperation:" => {
            s.stencil_failure = a0 as u32;
            void()
        }
        "stencilFailureOperation" => scalar(s.stencil_failure as u64),
        "setDepthFailureOperation:" | "setLabel:" => void(),
        "depthFailureOperation" => scalar(0),
        "setReadMask:" => {
            s.read_mask = a0 as u32;
            void()
        }
        "readMask" => scalar(s.read_mask as u64),
        "setWriteMask:" => {
            s.write_mask = a0 as u32;
            void()
        }
        "writeMask" => scalar(s.write_mask as u64),
        _ => None,
    }
}

pub(crate) fn dispatch_attachment(
    att: &mut AttachmentData,
    selector: &str,
    a0: u64,
    vectors: &[[u64; 2]; 8],
) -> Option<MetalReply> {
    match selector {
        "setTexture:" => {
            att.texture = a0;
            void()
        }
        "texture" => scalar(att.texture),
        "setResolveTexture:" => {
            att.resolve_texture = a0;
            void()
        }
        "resolveTexture" => scalar(att.resolve_texture),
        "setLevel:" => {
            att.level = a0;
            void()
        }
        "level" => scalar(att.level),
        "setSlice:" => {
            att.slice = a0;
            void()
        }
        "slice" => scalar(att.slice),
        "setDepthPlane:" => {
            att.depth_plane = a0;
            void()
        }
        "depthPlane" => scalar(att.depth_plane),
        "setLoadAction:" => {
            att.load_action = a0;
            void()
        }
        "loadAction" => scalar(att.load_action),
        "setStoreAction:" => {
            att.store_action = a0;
            void()
        }
        "storeAction" => scalar(att.store_action),
        "setClearColor:" => {
            att.clear_color = [
                f64::from_bits(vectors[0][0]),
                f64::from_bits(vectors[1][0]),
                f64::from_bits(vectors[2][0]),
                f64::from_bits(vectors[3][0]),
            ];
            void()
        }
        "clearColor" => Some(MetalReply {
            vectors: [
                att.clear_color[0].to_bits(),
                att.clear_color[1].to_bits(),
                att.clear_color[2].to_bits(),
                att.clear_color[3].to_bits(),
            ],
            has_vectors: true,
            ..Default::default()
        }),
        "setClearDepth:" => {
            att.clear_depth = f64::from_bits(vectors[0][0]);
            void()
        }
        "clearDepth" => Some(MetalReply {
            vectors: [att.clear_depth.to_bits(), 0, 0, 0],
            has_vectors: true,
            ..Default::default()
        }),
        "setClearStencil:" => {
            att.clear_stencil = a0 as u32;
            void()
        }
        "clearStencil" => scalar(att.clear_stencil as u64),
        "setStoreActionOptions:"
        | "setResolveLevel:"
        | "setResolveSlice:"
        | "setResolveDepthPlane:" => void(),
        _ => None,
    }
}

pub(crate) fn dispatch_render_pass_desc(
    p: &mut RenderPassData,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "colorAttachments" => scalar(p.color_array),
        "setColorAttachments:" => {
            p.color_array = a0;
            void()
        }
        "depthAttachment" => scalar(p.depth_attachment),
        "setDepthAttachment:" => {
            p.depth_attachment = a0;
            void()
        }
        "stencilAttachment" => scalar(p.stencil_attachment),
        "setStencilAttachment:" => {
            p.stencil_attachment = a0;
            void()
        }
        _ => None,
    }
}

pub(crate) fn dispatch_pipeline_desc(
    p: &mut PipelineDescData,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "setVertexFunction:" => {
            p.vertex_fn = a0;
            void()
        }
        "vertexFunction" => scalar(p.vertex_fn),
        "setFragmentFunction:" => {
            p.fragment_fn = a0;
            void()
        }
        "fragmentFunction" => scalar(p.fragment_fn),
        "setVertexDescriptor:" => {
            p.vertex_desc = a0;
            void()
        }
        "vertexDescriptor" => scalar(p.vertex_desc),
        "colorAttachments" => scalar(p.color_array),
        "setColorAttachments:" => {
            p.color_array = a0;
            void()
        }
        "setDepthAttachmentPixelFormat:" => {
            p.depth_format = a0 as u32;
            void()
        }
        "depthAttachmentPixelFormat" => scalar(p.depth_format as u64),
        "setStencilAttachmentPixelFormat:" => {
            p.stencil_format = a0 as u32;
            void()
        }
        "stencilAttachmentPixelFormat" => scalar(p.stencil_format as u64),
        "setSampleCount:" | "setRasterSampleCount:" => {
            p.sample_count = a0 as u32;
            void()
        }
        "sampleCount" | "rasterSampleCount" => scalar(p.sample_count as u64),
        "setAlphaToCoverageEnabled:"
        | "setAlphaToOneEnabled:"
        | "setTessellationFactorScaleEnabled:"
        | "setLabel:" => void(),
        _ => None,
    }
}

pub(crate) fn dispatch_blend_state(
    b: &mut BlendState,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "setPixelFormat:" | "pixelFormat" => void(),
        "setWriteMask:" => {
            b.write_mask = a0 as u32;
            void()
        }
        "writeMask" => scalar(b.write_mask as u64),
        "setBlendingEnabled:" => {
            b.enabled = a0 != 0;
            void()
        }
        "isBlendingEnabled" | "blendingEnabled" => scalar(b.enabled as u64),
        "setRgbBlendOperation:" => {
            b.rgb_op = a0 as u32;
            void()
        }
        "rgbBlendOperation" => scalar(b.rgb_op as u64),
        "setAlphaBlendOperation:" => {
            b.alpha_op = a0 as u32;
            void()
        }
        "alphaBlendOperation" => scalar(b.alpha_op as u64),
        "setSourceRGBBlendFactor:" => {
            b.src_rgb = a0 as u32;
            void()
        }
        "sourceRGBBlendFactor" => scalar(b.src_rgb as u64),
        "setSourceAlphaBlendFactor:" => {
            b.src_alpha = a0 as u32;
            void()
        }
        "sourceAlphaBlendFactor" => scalar(b.src_alpha as u64),
        "setDestinationRGBBlendFactor:" => {
            b.dst_rgb = a0 as u32;
            void()
        }
        "destinationRGBBlendFactor" => scalar(b.dst_rgb as u64),
        "setDestinationAlphaBlendFactor:" => {
            b.dst_alpha = a0 as u32;
            void()
        }
        "destinationAlphaBlendFactor" => scalar(b.dst_alpha as u64),
        _ => None,
    }
}

pub(crate) fn dispatch_vertex_desc(
    v: &mut VertexDescData,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "attributes" => scalar(v.attributes),
        "layouts" => scalar(v.layouts),
        "setAttributes:" => {
            v.attributes = a0;
            void()
        }
        "setLayouts:" => {
            v.layouts = a0;
            void()
        }
        _ => None,
    }
}

pub(crate) fn dispatch_vertex_attr_desc(
    v: &mut VertexAttrDesc,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "setFormat:" => {
            v.format = a0 as u32;
            void()
        }
        "format" => scalar(v.format as u64),
        "setOffset:" => {
            v.offset = a0 as u32;
            void()
        }
        "offset" => scalar(v.offset as u64),
        "setBufferIndex:" => {
            v.buffer_index = a0 as u32;
            void()
        }
        "bufferIndex" => scalar(v.buffer_index as u64),
        _ => None,
    }
}

pub(crate) fn dispatch_vertex_layout_desc(
    v: &mut VertexLayoutDesc,
    selector: &str,
    a0: u64,
) -> Option<MetalReply> {
    match selector {
        "setStride:" => {
            v.stride = a0 as u32;
            void()
        }
        "stride" => scalar(v.stride as u64),
        "setStepFunction:" => {
            v.step_function = a0 as u32;
            void()
        }
        "stepFunction" => scalar(v.step_function as u64),
        "setStepRate:" => {
            v.step_rate = a0 as u32;
            void()
        }
        "stepRate" => scalar(v.step_rate as u64),
        _ => None,
    }
}
