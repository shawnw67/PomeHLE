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
    )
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

// Keep the field width, initial value and both ObjC selectors together.
// The match arms are compiled statically; no reflection or per-call allocation.
macro_rules! descriptor {
    ($(#[$attr:meta])* $name:ident, $dispatch:ident {
        $($field:ident : $ty:ident = $init:expr => $get:pat, $($set:literal)|+;)*
    } $(extra { $($extra:ident : $extent:ty = $val:expr;)* })?) => {
        $(#[$attr])*
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub(crate) struct $name {
            $(pub(crate) $field: $ty,)*
            $($(pub(crate) $extra: $extent,)*)?
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: $init,)* $($($extra: $val,)*)? }
            }
        }

        impl $name {
            fn get(&self, sel: &str) -> Option<u64> {
                match sel {
                    $($get => Some(self.$field as u64),)*
                    _ => None,
                }
            }
        }

        pub(crate) fn $dispatch(d: &mut $name, sel: &str, value: u64) -> Option<MetalReply> {
            match sel {
                $($($set)|+ => d.$field = descriptor!(@value $ty, value),)*
                _ => return scalar(d.get(sel)?),
            }
            void()
        }
    };
    (@value bool, $v:expr) => { $v != 0 };
    (@value $ty:ident, $v:expr) => { $v as $ty };
}

descriptor!(TexDesc, texture_field {
    width: u32 = 1 => "width", "setWidth:";
    height: u32 = 1 => "height", "setHeight:";
    depth: u32 = 1 => "depth", "setDepth:";
    mip_levels: u32 = 1 => "mipmapLevelCount", "setMipmapLevelCount:";
    array_length: u32 = 1 => "arrayLength", "setArrayLength:";
    sample_count: u32 = 1 => "sampleCount", "setSampleCount:";
    pixel_format: u32 = 70 => "pixelFormat", "setPixelFormat:";
    texture_type: u32 = 2 => "textureType", "setTextureType:";
    resource_options: u64 = 0 => "resourceOptions", "setResourceOptions:";
    usage: u32 = 0 => "usage", "setUsage:";
});

impl TexDesc {
    pub(crate) fn mip_count(width: u32, height: u32, depth: u32) -> u32 {
        u32::BITS - width.max(height).max(depth).max(1).leading_zeros()
    }

    // MTLResource.h defines these as views into the same options word.
    fn options_field(sel: &str) -> Option<(u32, u64)> {
        match sel {
            "cpuCacheMode" | "setCpuCacheMode:" => Some((0, 15)),
            "storageMode" | "setStorageMode:" => Some((4, 15)),
            "hazardTrackingMode" | "setHazardTrackingMode:" => Some((8, 3)),
            _ => None,
        }
    }

    pub(crate) fn property(&self, sel: &str) -> Option<u64> {
        if let Some((shift, mask)) = Self::options_field(sel) {
            return (!sel.ends_with(':')).then_some((self.resource_options >> shift) & mask);
        }
        self.get(sel)
    }
}

pub(crate) fn dispatch_tex_desc(d: &mut TexDesc, sel: &str, v: u64) -> Option<MetalReply> {
    if let Some((shift, mask)) = TexDesc::options_field(sel) {
        if !sel.ends_with(':') {
            return scalar(d.property(sel)?);
        }
        d.resource_options = (d.resource_options & !(mask << shift)) | ((v & mask) << shift);
        return void();
    }
    texture_field(d, sel, v)
}

descriptor!(DepthDesc, dispatch_depth_desc {
    compare: u32 = 7 => "depthCompareFunction", "setDepthCompareFunction:";
    write: bool = false => "isDepthWriteEnabled" | "depthWriteEnabled", "setDepthWriteEnabled:";
} extra {
    faces: [u64; 2] = [0; 2];
});

descriptor!(#[derive(Eq, Hash)] StencilDesc, dispatch_stencil_desc {
    stencil_compare: u32 = 7 => "stencilCompareFunction", "setStencilCompareFunction:";
    depth_stencil_pass: u32 = 0 => "depthStencilPassOperation", "setDepthStencilPassOperation:";
    depth_failure: u32 = 0 => "depthFailureOperation", "setDepthFailureOperation:";
    stencil_failure: u32 = 0 => "stencilFailureOperation", "setStencilFailureOperation:";
    read_mask: u32 = u32::MAX => "readMask", "setReadMask:";
    write_mask: u32 = u32::MAX => "writeMask", "setWriteMask:";
});

descriptor!(#[derive(Eq, Hash)] BlendState, dispatch_blend_state {
    pixel_format: u32 = 0 => "pixelFormat", "setPixelFormat:";
    enabled: bool = false => "isBlendingEnabled" | "blendingEnabled", "setBlendingEnabled:";
    write_mask: u32 = 15 => "writeMask", "setWriteMask:";
    rgb_op: u32 = 0 => "rgbBlendOperation", "setRgbBlendOperation:";
    alpha_op: u32 = 0 => "alphaBlendOperation", "setAlphaBlendOperation:";
    src_rgb: u32 = 1 => "sourceRGBBlendFactor", "setSourceRGBBlendFactor:";
    src_alpha: u32 = 1 => "sourceAlphaBlendFactor", "setSourceAlphaBlendFactor:";
    dst_rgb: u32 = 0 => "destinationRGBBlendFactor", "setDestinationRGBBlendFactor:";
    dst_alpha: u32 = 0 => "destinationAlphaBlendFactor", "setDestinationAlphaBlendFactor:";
});

descriptor!(AttachmentData, attachment_field {
    texture: u64 = 0 => "texture", "setTexture:";
    resolve_texture: u64 = 0 => "resolveTexture", "setResolveTexture:";
    level: u64 = 0 => "level", "setLevel:";
    slice: u64 = 0 => "slice", "setSlice:";
    depth_plane: u64 = 0 => "depthPlane", "setDepthPlane:";
    resolve_level: u64 = 0 => "resolveLevel", "setResolveLevel:";
    resolve_slice: u64 = 0 => "resolveSlice", "setResolveSlice:";
    resolve_depth_plane: u64 = 0 => "resolveDepthPlane", "setResolveDepthPlane:";
    load_action: u64 = 0 => "loadAction", "setLoadAction:";
    store_action: u64 = 0 => "storeAction", "setStoreAction:";
    store_options: u64 = 0 => "storeActionOptions", "setStoreActionOptions:";
    clear_stencil: u32 = 0 => "clearStencil", "setClearStencil:";
} extra {
    kind: u8 = 0;
    clear_color: [f64; 4] = [0.,0.,0.,1.];
    clear_depth: f64 = 1.;
});

pub(crate) fn dispatch_attachment(
    att: &mut AttachmentData,
    selector: &str,
    a0: u64,
    vectors: &[[u64; 2]; 8],
) -> Option<MetalReply> {
    match selector {
        "setClearColor:" => {
            att.clear_color = std::array::from_fn(|i| f64::from_bits(vectors[i][0]));
            void()
        }
        "clearColor" => Some(MetalReply {
            vectors: att.clear_color.map(f64::to_bits),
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
        _ => attachment_field(att, selector, a0),
    }
}

descriptor!(RenderPassData, dispatch_render_pass_desc {
    color_array: u64 = 0 => "colorAttachments", "setColorAttachments:";
    depth_attachment: u64 = 0 => "depthAttachment", "setDepthAttachment:";
    stencil_attachment: u64 = 0 => "stencilAttachment", "setStencilAttachment:";
});

descriptor!(PipelineDescData, dispatch_pipeline_desc {
    vertex_fn: u64 = 0 => "vertexFunction", "setVertexFunction:";
    fragment_fn: u64 = 0 => "fragmentFunction", "setFragmentFunction:";
    vertex_desc: u64 = 0 => "vertexDescriptor", "setVertexDescriptor:";
    color_array: u64 = 0 => "colorAttachments", "setColorAttachments:";
    depth_format: u32 = 0 => "depthAttachmentPixelFormat", "setDepthAttachmentPixelFormat:";
    stencil_format: u32 = 0 => "stencilAttachmentPixelFormat", "setStencilAttachmentPixelFormat:";
    sample_count: u32 = 1 => "sampleCount" | "rasterSampleCount", "setSampleCount:" | "setRasterSampleCount:";
    alpha_coverage: bool = false => "isAlphaToCoverageEnabled", "setAlphaToCoverageEnabled:";
    alpha_one: bool = false => "isAlphaToOneEnabled", "setAlphaToOneEnabled:";
    tessellation_scale: bool = false => "isTessellationFactorScaleEnabled", "setTessellationFactorScaleEnabled:";
});

descriptor!(VertexDescData, dispatch_vertex_desc {
    attributes: u64 = 0 => "attributes", "setAttributes:";
    layouts: u64 = 0 => "layouts", "setLayouts:";
});
descriptor!(VertexAttrDesc, dispatch_vertex_attr_desc {
    format: u32 = 0 => "format", "setFormat:";
    offset: u32 = 0 => "offset", "setOffset:";
    buffer_index: u32 = 0 => "bufferIndex", "setBufferIndex:";
});
descriptor!(VertexLayoutDesc, dispatch_vertex_layout_desc {
    stride: u32 = 0 => "stride", "setStride:";
    step_function: u32 = 1 => "stepFunction", "setStepFunction:";
    step_rate: u32 = 1 => "stepRate", "setStepRate:";
});
