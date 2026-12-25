//! Host Metal bridge for the experimental ARM64 backend (macOS arm64 only).
//!
//! Unity's Metal-only iOS builds cannot fall back to OpenGL ES. Instead of
//! emulating Metal commands, this module maps the guest's Objective-C Metal
//! classes/objects onto the real host Metal framework (the host and guest
//! share Apple Silicon's unified memory architecture, but not their address
//! spaces). Guest pointers are explicitly copied across the Mem64 boundary.
//!
//! Everything is gated behind the ARM64 experimental mode; set
//! `POMEHLE_ARM64_HOST_METAL=0` to disable the bridge for diagnostics.

use std::collections::{HashMap, HashSet};

use crate::mem64::Mem64;
use crate::objc64::Objc64Runtime;

/// Block geometry `(width, height, bytes_per_block)` for Metal compressed
/// pixel formats. Metal's `MTLRegion` is always expressed in pixels, including
/// for compressed textures, so the guest byte span of a `replaceRegion:` call
/// must be computed in whole blocks rather than pixel rows.
pub(crate) fn compressed_block_geometry(pixel_format: u32) -> Option<(u64, u64, u64)> {
    // ETC2 / EAC (4x4 blocks). Values from MTLPixelFormat.h.
    match pixel_format {
        170 | 172 | 174 | 176 | 180 | 181 | 182 | 183 => Some((4, 4, 8)),
        178 | 179 => Some((4, 4, 16)),
        _ => {
            // ASTC: sRGB, LDR and HDR families share block dimensions and
            // 16-byte blocks; only the enum numbers differ.
            let dims = match pixel_format {
                186 | 204 | 222 => (4, 4),
                187 | 205 | 223 => (5, 4),
                188 | 206 | 224 => (5, 5),
                189 | 207 | 225 => (6, 5),
                190 | 208 | 226 => (6, 6),
                192 | 210 | 228 => (8, 5),
                193 | 211 | 229 => (8, 6),
                194 | 212 | 230 => (8, 8),
                195 | 213 | 231 => (10, 5),
                196 | 214 | 232 => (10, 6),
                197 | 215 | 233 => (10, 8),
                198 | 216 | 234 => (10, 10),
                199 | 217 | 235 => (12, 10),
                200 | 218 | 236 => (12, 12),
                _ => return None,
            };
            Some((dims.0, dims.1, 16))
        }
    }
}

/// Guest bytes consumed by a texture upload for `region_size = [w, h, depth]`.
pub(crate) fn region_upload_len(
    pixel_format: u32,
    region_size: [u64; 3],
    bytes_per_row: u64,
    bytes_per_image: Option<u64>,
) -> usize {
    let depth = region_size[2].max(1) as usize;
    let row_bytes = bytes_per_row as usize;
    let (rows, slice_bytes) = match compressed_block_geometry(pixel_format) {
        Some((_, block_h, _)) => {
            let blocks_h = (region_size[1].max(1) + block_h - 1) / block_h;
            let bytes = row_bytes.saturating_mul(blocks_h as usize);
            (blocks_h as usize, bytes)
        }
        None => {
            let rows = region_size[1].max(1) as usize;
            (rows, row_bytes.saturating_mul(rows))
        }
    };
    let _ = rows;
    if depth <= 1 {
        slice_bytes
    } else {
        let image_bytes = bytes_per_image.unwrap_or(slice_bytes as u64) as usize;
        image_bytes
            .saturating_mul(depth - 1)
            .saturating_add(slice_bytes)
    }
}

/// Reply from a host Metal call. Most methods return a scalar in x0, but
/// CGFloat/CGSize/CGRect return in d0..d3 and MTLSize uses the indirect sret
/// pointer in x8.
#[derive(Default, Clone)]
pub struct MetalReply {
    pub x0: u64,
    pub vectors: [u64; 4],
    pub has_vectors: bool,
    pub sret: Option<Vec<u8>>,
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod imp {
    use super::*;

    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::OnceLock;

    type Id = *mut c_void;

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn object_getClass(obj: Id) -> Id;
        fn class_getName(cls: Id) -> *const c_char;
    }

    #[link(name = "Metal", kind = "framework")]
    extern "C" {
        fn MTLCreateSystemDefaultDevice() -> Id;
    }

    extern "C" {
        fn PomeHLE_metal_blit_copy_from_buffer(
            msg_send_addr: u64,
            receiver: u64,
            selector: u64,
            source_buffer: u64,
            source_offset: u64,
            source_bytes_per_row: u64,
            source_bytes_per_image: u64,
            source_size: *const u64,
            to_texture: u64,
            destination_slice: u64,
            destination_level: u64,
            destination_origin: *const u64,
            options: u64,
        ) -> u64;

        fn PomeHLE_metal_blit_copy_from_texture_to_buffer(
            msg_send_addr: u64,
            receiver: u64,
            selector: u64,
            source_texture: u64,
            source_slice: u64,
            source_level: u64,
            source_origin: *const u64,
            source_size: *const u64,
            to_buffer: u64,
            destination_offset: u64,
            destination_bytes_per_row: u64,
            destination_bytes_per_image: u64,
        ) -> u64;
    }

    fn msg_send_addr() -> usize {
        static ADDR: OnceLock<usize> = OnceLock::new();
        *ADDR.get_or_init(|| unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                b"objc_msgSend\0".as_ptr() as *const libc::c_char,
            ) as usize
        })
    }

    unsafe fn host_sel(name: &str) -> u64 {
        let c = CString::new(name).unwrap_or_default();
        sel_registerName(c.as_ptr()) as u64
    }

    unsafe fn host_class(name: &str) -> u64 {
        let Some(c) = CString::new(name).ok() else {
            return 0;
        };
        objc_getClass(c.as_ptr()) as u64
    }

    // Typed objc_msgSend helpers. AArch64 passes integer/pointer args in
    // x0..x7 and floating-point args in d0..d7 independently.
    unsafe fn send_u0(obj: u64, sel: u64) -> u64 {
        let f: extern "C" fn(u64, u64) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel)
    }
    unsafe fn send_u1(obj: u64, sel: u64, a: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel, a)
    }
    unsafe fn send_u2(obj: u64, sel: u64, a: u64, b: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, u64) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b)
    }
    unsafe fn send_u3(obj: u64, sel: u64, a: u64, b: u64, c: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c)
    }
    unsafe fn send_u4(obj: u64, sel: u64, a: u64, b: u64, c: u64, d: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d)
    }
    unsafe fn send_u5(obj: u64, sel: u64, a: u64, b: u64, c: u64, d: u64, e: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, u64, u64, u64, u64) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d, e)
    }
    unsafe fn send_u6(obj: u64, sel: u64, a: u64, b: u64, c: u64, d: u64, e: u64, g: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d, e, g)
    }
    unsafe fn send_f1(obj: u64, sel: u64, a: f64) -> u64 {
        let f: extern "C" fn(u64, u64, f64) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel, a)
    }
    unsafe fn send_f2(obj: u64, sel: u64, a: f64, b: f64) -> u64 {
        let f: extern "C" fn(u64, u64, f64, f64) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b)
    }
    unsafe fn send_f4(obj: u64, sel: u64, a: f64, b: f64, c: f64, d: f64) -> u64 {
        let f: extern "C" fn(u64, u64, f64, f64, f64, f64) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d)
    }
    unsafe fn send_f6(obj: u64, sel: u64, a: f64, b: f64, c: f64, d: f64, e: f64, g: f64) -> u64 {
        let f: extern "C" fn(u64, u64, f64, f64, f64, f64, f64, f64) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d, e, g)
    }
    unsafe fn send_viewport(obj: u64, sel: u64, viewport: &[f64; 6]) {
        // MTLViewport is six doubles and is passed indirectly by pointer in
        // the Apple arm64 ABI; sending it in d0-d5 leaves x2 undefined.
        let f: extern "C" fn(u64, u64, *const [f64; 6]) = std::mem::transmute(msg_send_addr());
        f(obj, sel, viewport as *const [f64; 6]);
    }
    unsafe fn send_f32x3(obj: u64, sel: u64, a: f32, b: f32, c: f32) -> u64 {
        let f: extern "C" fn(u64, u64, f32, f32, f32) -> u64 = std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c)
    }
    unsafe fn send_f32x4(obj: u64, sel: u64, a: f32, b: f32, c: f32, d: f32) -> u64 {
        let f: extern "C" fn(u64, u64, f32, f32, f32, f32) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d)
    }
    unsafe fn send_u1_f32x2_u1(obj: u64, sel: u64, a: u64, b: f32, c: f32, d: u64) -> u64 {
        let f: extern "C" fn(u64, u64, u64, f32, f32, u64) -> u64 =
            std::mem::transmute(msg_send_addr());
        f(obj, sel, a, b, c, d)
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct MtlRegion {
        origin: [u64; 3],
        size: [u64; 3],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct MtlScissorRect {
        x: u64,
        y: u64,
        width: u64,
        height: u64,
    }

    unsafe fn send_replace_region(
        tex: u64,
        sel: u64,
        region: MtlRegion,
        level: u64,
        bytes: *const u8,
        row: u64,
    ) {
        // MTLRegion is 48 bytes: Apple's arm64 ABI passes it indirectly as
        // a pointer in x2 (matching the Objective-C method convention).
        let f: extern "C" fn(u64, u64, *const MtlRegion, u64, *const u8, u64) =
            std::mem::transmute(msg_send_addr());
        f(tex, sel, &region, level, bytes, row);
    }

    unsafe fn send_replace_region_slice(
        tex: u64,
        sel: u64,
        region: MtlRegion,
        level: u64,
        slice: u64,
        bytes: *const u8,
        row: u64,
        image: u64,
    ) {
        let f: extern "C" fn(u64, u64, *const MtlRegion, u64, u64, *const u8, u64, u64) =
            std::mem::transmute(msg_send_addr());
        f(tex, sel, &region, level, slice, bytes, row, image);
    }

    unsafe fn send_get_bytes_region(
        tex: u64,
        _sel: u64,
        out: *mut u8,
        row: u64,
        region: MtlRegion,
        level: u64,
    ) -> Result<(), String> {
        // getBytes:bytesPerRow:fromRegion:mipmapLevel:, guarded against host
        // NSException (e.g. Metal validation errors) unwinding into Rust.
        extern "C" {
            fn pomehle_objc_get_bytes_guarded(
                tex: *mut std::ffi::c_void,
                out: *mut u8,
                bytes_per_row: u64,
                region_ptr: *const MtlRegion,
                level: u64,
                err: *mut c_char,
                err_len: usize,
            ) -> i32;
        }
        let mut err = [0i8; 512];
        let rc = pomehle_objc_get_bytes_guarded(
            tex as *mut std::ffi::c_void,
            out,
            row,
            &region as *const MtlRegion,
            level,
            err.as_mut_ptr(),
            err.len(),
        );
        if rc == 0 {
            Ok(())
        } else {
            let msg = CStr::from_ptr(err.as_ptr()).to_string_lossy().into_owned();
            Err(format!("getBytes exception: {msg}"))
        }
    }

    unsafe fn send_scissor(enc: u64, sel: u64, rect: MtlScissorRect) {
        let f: extern "C" fn(u64, u64, *const MtlScissorRect) =
            std::mem::transmute(msg_send_addr());
        f(enc, sel, &rect);
    }

    unsafe fn is_kind_of(obj: u64, class_name: &str) -> bool {
        if obj == 0 {
            return false;
        }
        let cls = host_class(class_name);
        if cls == 0 {
            return false;
        }
        let sel = host_sel("isKindOfClass:");
        send_u1(obj, sel, cls) != 0
    }

    fn class_name_of(obj: u64) -> String {
        unsafe {
            let cls = object_getClass(obj as Id);
            if cls.is_null() {
                return String::new();
            }
            let name = class_getName(cls);
            if name.is_null() {
                return String::new();
            }
            CStr::from_ptr(name).to_string_lossy().into_owned()
        }
    }

    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }

    #[derive(Clone, Copy, Default)]
    struct LayerState {
        device: u64,
        pixel_format: u64,
        width: u64,
        height: u64,
        contents_scale: f64,
        framebuffer_only: bool,
        current_drawable: u64,
    }

    #[derive(Clone)]
    struct DrawableState {
        texture: u64,
        width: usize,
        height: usize,
        pixel_format: u64,
    }

    #[derive(Clone, Copy)]
    struct BufferShadow {
        guest_ptr: u64,
        length: usize,
    }

    pub struct HostMetal {
        enabled: bool,
        trace: bool,
        draw_trace: bool,
        frame_trace: bool,
        frame_draws: u32,
        frame_no: u64,
        dbg_vb_buf: u64,
        dbg_vb_off: u64,
        dbg_fb_buf: u64,
        dbg_fb_off: u64,
        dbg_vb1_buf: u64,
        dbg_vb1_off: u64,
        dbg_single_ftex: bool,
        dbg_pipe: u64,
        dbg_tex: [u64; 3],
        dbg_sync_draw: bool,
        sync_draw: bool,
        // Bindings of the current render encoder, maintained so every draw
        // can refresh the host-side copy of the guest shadow buffers it reads
        // (guest writes only reach the shadow until we copy them across).
        vb_binds: [(u64, u64); 8],
        fb_binds: [(u64, u64); 8],
        dbg_draws: Vec<(u32, u64, u64, u64, [u64; 3], bool)>,
        dbg_hashes: Vec<(u32, u64, u64, u64)>,
        pub(crate) host_objects: HashSet<u64>,
        host_classes: HashSet<u64>,
        refcounts: HashMap<u64, u32>,
        buffers: HashMap<u64, BufferShadow>,
        layers: HashMap<u64, LayerState>,
        layer_alias: HashMap<u64, u64>,
        drawables: HashMap<u64, DrawableState>,
        current_drawable: Option<u64>,
        command_presents: HashMap<u64, u64>,
        temps: Vec<Vec<u8>>,
        shadow_next: u64,
        shadow_ranges: Vec<(u64, u64)>,
        shadow_free: Vec<(u64, u64)>,
        frame_buffers: HashSet<u64>,
        released_buffers: Vec<u64>,
        completed_blocks: HashMap<u64, Vec<u64>>,
        completed_block_queue: Vec<u64>,
        pending_buffer_readbacks: Vec<u64>,
        command_readbacks: HashMap<u64, Vec<u64>>,
        pub(crate) latest_frame: Option<(usize, usize, Vec<u8>)>,
        class_cametal_layer: u64,
        class_nsstring: u64,
        class_nsobject: u64,
    }

    impl HostMetal {
        pub fn new() -> Self {
            let enabled = std::env::var("POMEHLE_ARM64_HOST_METAL").as_deref() != Ok("0");
            let trace = std::env::var("POMEHLE_ARM64_METAL_TRACE").as_deref() == Ok("1");
            let frame_trace = std::env::var("POMEHLE_ARM64_METAL_FRAMES").as_deref() == Ok("1");
            let draw_trace = std::env::var("POMEHLE_ARM64_METAL_DRAW_TRACE").as_deref() == Ok("1");
            unsafe {
                let class_cametal_layer = host_class("CAMetalLayer");
                let class_nsstring = host_class("NSString");
                let class_nsobject = host_class("NSObject");
                Self {
                    enabled,
                    trace,
                    draw_trace,
                    frame_trace,
                    frame_draws: 0,
                    frame_no: 0,
                    dbg_vb_buf: 0,
                    dbg_vb_off: 0,
                    dbg_fb_buf: 0,
                    dbg_fb_off: 0,
                    dbg_vb1_buf: 0,
                    dbg_vb1_off: 0,
                    dbg_single_ftex: false,
                    dbg_pipe: 0,
                    dbg_tex: [0; 3],
                    dbg_sync_draw: std::env::var("POMEHLE_ARM64_METAL_SYNC_DRAW").as_deref()
                        == Ok("1"),
                    sync_draw: std::env::var("POMEHLE_ARM64_METAL_NO_SYNC_DRAW").as_deref()
                        != Ok("1"),
                    vb_binds: [(0, 0); 8],
                    fb_binds: [(0, 0); 8],
                    dbg_draws: Vec::new(),
                    dbg_hashes: Vec::new(),
                    host_objects: HashSet::new(),
                    host_classes: HashSet::new(),
                    refcounts: HashMap::new(),
                    buffers: HashMap::new(),
                    layers: HashMap::new(),
                    layer_alias: HashMap::new(),
                    drawables: HashMap::new(),
                    current_drawable: None,
                    command_presents: HashMap::new(),
                    temps: Vec::new(),
                    // Well above the ARM64 guest's images, ObjC arena and heap,
                    // while staying within 36-bit VA space on macOS & Android.
                    shadow_next: 0xa_0000_0000,
                    shadow_ranges: Vec::new(),
                    shadow_free: Vec::new(),
                    frame_buffers: HashSet::new(),
                    released_buffers: Vec::new(),
                    completed_blocks: HashMap::new(),
                    completed_block_queue: Vec::new(),
                    pending_buffer_readbacks: Vec::new(),
                    command_readbacks: HashMap::new(),
                    latest_frame: None,
                    class_cametal_layer,
                    class_nsstring,
                    class_nsobject,
                }
            }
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
            let cls = unsafe { host_class(name) };
            if cls == 0 {
                return None;
            }
            self.host_classes.insert(cls);
            self.host_objects.insert(cls);
            if self.trace {
                eprintln!("[metal] resolve class {name} -> host {cls:#x}");
            }
            Some(cls)
        }

        pub fn create_default_device(&mut self) -> u64 {
            if !self.enabled {
                return 0;
            }
            let device = unsafe { MTLCreateSystemDefaultDevice() as u64 };
            if device != 0 {
                self.host_objects.insert(device);
                if self.trace {
                    let name = unsafe { self.host_string_to_owned(device, "name") };
                    eprintln!(
                        "[metal] MTLCreateSystemDefaultDevice -> {device:#x} ({})",
                        name.unwrap_or_default()
                    );
                }
            }
            device
        }

        /// Handle the C entry points `objc_alloc(class)` / `objc_alloc_init`
        /// for host-backed Metal classes. Guest-side `objc64::alloc_for_class`
        /// only knows its own classes, so without this `[MTLSamplerDescriptor
        /// alloc]`
        /// (which clang lowers to `objc_alloc`) fails before reaching
        /// objc_msgSend.
        pub fn alloc_host_class(&mut self, class: u64, init: bool) -> Option<u64> {
            if !self.enabled || !self.host_classes.contains(&class) {
                return None;
            }
            let allocated = unsafe { send_u0(class, host_sel("alloc")) };
            if allocated == 0 {
                return Some(0);
            }
            let object = if init {
                unsafe { send_u0(allocated, host_sel("init")) }
            } else {
                allocated
            };
            if object != 0 {
                self.host_objects.insert(object);
            }
            Some(object)
        }

        pub fn is_host_receiver(&self, receiver: u64) -> bool {
            self.enabled && self.host_objects.contains(&receiver)
        }

        pub fn system_framework_is_hosted(&self, path: &str) -> bool {
            self.enabled
                && (path.starts_with("/System/Library/Frameworks/")
                    || path.starts_with("/usr/lib/"))
        }

        pub fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
            self.latest_frame.clone()
        }

        pub fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
            self.latest_frame
                .as_ref()
                .map(|(w, h, pixels)| (*w, *h, pixels.as_slice()))
        }

        pub fn set_direct_present(&mut self, _on: bool) {}

        pub fn frame_texture(&self) -> Option<(usize, usize, u32)> {
            None
        }
        pub fn frame_texture_flip_y(&self) -> bool {
            false
        }

        unsafe fn host_string_to_owned(&mut self, obj: u64, sel_name: &str) -> Option<String> {
            let string = if sel_name == "name" && is_kind_of(obj, "NSString") {
                obj
            } else {
                let sel = host_sel(sel_name);
                send_u0(obj, sel)
            };
            if string == 0 {
                return None;
            }
            let ptr = send_u0(string, host_sel("UTF8String"));
            if ptr == 0 {
                return None;
            }
            CStr::from_ptr(ptr as *const c_char)
                .to_str()
                .ok()
                .map(str::to_string)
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
                    .ok_or_else(|| "metal shadow recycle: fill failed".to_string())?;
                return Ok(base);
            }
            let base = self.shadow_next;
            mem.map_zeroed_range(base, size)
                .map_err(|e| format!("metal shadow map: {e}"))?;
            self.shadow_next = self.shadow_next.wrapping_add(size);
            self.shadow_ranges.push((base, size));
            Ok(base)
        }

        unsafe fn guest_string_to_host(
            &mut self,
            objc: &mut Objc64Runtime,
            mem: &mut Mem64,
            ptr: u64,
        ) -> u64 {
            if ptr == 0 {
                return 0;
            }
            if self.host_objects.contains(&ptr) && is_kind_of(ptr, "NSString") {
                return ptr;
            }
            if let Ok(Some(mut text)) = objc.read_string_object(mem, ptr) {
                // Guest strings occasionally carry a trailing NUL in their
                // explicit length (Unity's shader sources do). init methods
                // that take C strings would truncate or reject them.
                while text.ends_with('\0') {
                    text.pop();
                }
                let cls = self.class_nsstring;
                if cls == 0 {
                    return 0;
                }
                let allocated = send_u0(cls, host_sel("alloc"));
                if allocated == 0 {
                    return 0;
                }
                if text.as_bytes().contains(&0) {
                    let bytes = text.as_bytes();
                    return send_u3(
                        allocated,
                        host_sel("initWithBytes:length:encoding:"),
                        bytes.as_ptr() as u64,
                        bytes.len() as u64,
                        4, // NSUTF8StringEncoding
                    );
                }
                let c = match CString::new(text) {
                    Ok(c) => c,
                    Err(_) => return 0,
                };
                return send_u1(
                    allocated,
                    host_sel("initWithUTF8String:"),
                    c.as_ptr() as u64,
                );
            }
            0
        }

        unsafe fn guest_dictionary_to_host(
            &mut self,
            objc: &mut Objc64Runtime,
            mem: &mut Mem64,
            ptr: u64,
        ) -> u64 {
            if ptr == 0 {
                return 0;
            }
            if self.host_objects.contains(&ptr) && is_kind_of(ptr, "NSDictionary") {
                return ptr;
            }
            let class = host_class("NSMutableDictionary");
            if class == 0 {
                return 0;
            }
            let allocated = send_u0(class, host_sel("alloc"));
            if allocated == 0 {
                return 0;
            }
            let dictionary = send_u0(allocated, host_sel("init"));
            if dictionary == 0 {
                return 0;
            }
            for (key, value) in objc.dictionary_entries(ptr) {
                let key = self.guest_string_to_host(objc, mem, key);
                let value = self.guest_string_to_host(objc, mem, value);
                if key != 0 && value != 0 {
                    send_u2(dictionary, host_sel("setObject:forKey:"), value, key);
                }
            }
            self.host_objects.insert(dictionary);
            dictionary
        }

        unsafe fn maybe_guest_string_result(
            &mut self,
            objc: &mut Objc64Runtime,
            mem: &mut Mem64,
            result: u64,
        ) -> Result<u64, String> {
            if result == 0 || !is_kind_of(result, "NSString") {
                return Ok(result);
            }
            let ptr = send_u0(result, host_sel("UTF8String"));
            if ptr == 0 {
                return Ok(0);
            }
            let text = CStr::from_ptr(ptr as *const c_char)
                .to_string_lossy()
                .into_owned();
            let guest = objc.alloc_string(mem, &text)?;
            // Host NSString is temporary/autoreleased; do not expose it.
            Ok(guest)
        }

        fn object_like_result(selector: &str) -> bool {
            selector.starts_with("new")
                || selector.starts_with("alloc")
                || selector.starts_with("init")
                || selector.starts_with("copy")
                || selector.starts_with("mutableCopy")
                || selector.starts_with("retain")
                || selector.starts_with("autorelease")
                || selector.starts_with("object")
                || selector == "texture"
                || selector.starts_with("texture2DDescriptor")
                || selector.starts_with("renderCommandEncoder")
                || selector.starts_with("blitCommandEncoder")
                || selector.starts_with("computeCommandEncoder")
                || selector.starts_with("parallelRenderCommandEncoder")
                || selector.starts_with("commandBuffer")
                || selector.starts_with("nextDrawable")
                || selector.starts_with("current")
                || selector.starts_with("vertex")
                || selector.starts_with("fragment")
                || selector.starts_with("colorAttachments")
                || selector.starts_with("depthAttachment")
                || selector.starts_with("stencilAttachment")
                || selector.starts_with("resolveTexture")
                || selector.starts_with("function")
                || selector.starts_with("name")
                || selector.starts_with("label")
                || selector.starts_with("error")
                || selector.starts_with("description")
                || selector.starts_with("localizedDescription")
                || selector.starts_with("attributes")
                || selector.starts_with("layouts")
                || selector.starts_with("renderPassDescriptor")
                || selector.starts_with("layer")
                || selector.starts_with("device")
                || selector.starts_with("commandQueue")
                || selector.starts_with("samplerState")
                || selector.starts_with("depthStencilState")
                || selector.starts_with("renderPipelineState")
                || selector.starts_with("functionWithName")
                || selector.starts_with("newFunctionWithName")
        }

        fn trace_call(&self, receiver: u64, selector: &str, args: &[u64], vectors: &[[u64; 2]; 8]) {
            if self.draw_trace
                && std::path::Path::new("/tmp/pomehle_metal_trace").exists()
                && (selector.starts_with("draw")
                    || selector.starts_with("setRenderPipelineState")
                    || selector.starts_with("setFragmentTexture")
                    || selector.starts_with("setVertexTexture")
                    || selector.starts_with("setFragmentSamplerState")
                    || selector.starts_with("setVertexSamplerState")
                    || selector.starts_with("setSamplerState")
                    || selector.starts_with("setVertexBuffer")
                    || selector.starts_with("setFragmentBuffer")
                    || selector.starts_with("setVertexBytes")
                    || selector.starts_with("setFragmentBytes")
                    || selector.starts_with("setViewport")
                    || selector.starts_with("setScissorRect")
                    || selector.starts_with("setCullMode")
                    || selector.starts_with("setFrontFacing")
                    || selector.starts_with("setDepthStencilState")
                    || selector.starts_with("setBlend"))
            {
                eprintln!(
                    "[mtl-draw] {receiver:#x} {selector} args={:x?}",
                    &args[..args.len().min(5)]
                );
            }
            if self.trace {
                eprintln!(
                    "[metal] {receiver:#x} {selector} args={:x?} v0={:#x} v1={:#x}",
                    &args[..args.len().min(6)],
                    vectors[0][0],
                    vectors[1][0]
                );
            }
        }

        unsafe fn create_drawable_texture(
            &mut self,
            device: u64,
            width: usize,
            height: usize,
            pixel_format: u64,
        ) -> Result<u64, String> {
            let desc_cls = host_class("MTLTextureDescriptor");
            if desc_cls == 0 {
                return Err("MTLTextureDescriptor not available on host".into());
            }
            let desc = send_u4(
                desc_cls,
                host_sel("texture2DDescriptorWithPixelFormat:width:height:mipmapped:"),
                pixel_format,
                width as u64,
                height as u64,
                0,
            );
            if desc == 0 {
                return Err("host texture descriptor nil".into());
            }
            self.host_objects.insert(desc);
            // Shared storage, shader read + render target usage.
            send_u1(desc, host_sel("setStorageMode:"), 0);
            send_u1(desc, host_sel("setUsage:"), 0x5);
            let tex = send_u1(device, host_sel("newTextureWithDescriptor:"), desc);
            if tex == 0 {
                return Err("host newTextureWithDescriptor returned nil".into());
            }
            self.host_objects.insert(tex);
            Ok(tex)
        }

        unsafe fn next_drawable(&mut self, mem: &mut Mem64, layer: u64) -> Result<u64, String> {
            let state = *self.layers.get(&layer).unwrap_or(&LayerState::default());
            if state.current_drawable != 0 {
                if let Some(d) = self.drawables.get(&state.current_drawable) {
                    if d.width as u64 == state.width && d.height as u64 == state.height {
                        return Ok(state.current_drawable);
                    }
                }
            }
            let width = if state.width != 0 {
                state.width as usize
            } else {
                480
            };
            let height = if state.height != 0 {
                state.height as usize
            } else {
                320
            };
            let pixel_format = if state.pixel_format != 0 {
                state.pixel_format
            } else {
                80 // MTLPixelFormatBGRA8Unorm
            };
            let device = if state.device != 0 {
                state.device
            } else {
                self.create_default_device()
            };
            if device == 0 {
                return Err("CAMetalLayer nextDrawable: no Metal device".into());
            }
            let texture = self.create_drawable_texture(device, width, height, pixel_format)?;
            // A real host NSObject as an opaque drawable token.
            let obj = send_u0(self.class_nsobject, host_sel("alloc"));
            let token = if obj != 0 {
                send_u0(obj, host_sel("init"))
            } else {
                0
            };
            if token == 0 {
                return Err("could not allocate drawable token".into());
            }
            self.host_objects.insert(token);
            self.drawables.insert(
                token,
                DrawableState {
                    texture,
                    width,
                    height,
                    pixel_format,
                },
            );
            if let Some(layer_state) = self.layers.get_mut(&layer) {
                layer_state.current_drawable = token;
            }
            self.current_drawable = Some(token);
            if self.trace {
                eprintln!(
                    "[metal] nextDrawable layer={layer:#x} -> token={token:#x} tex={texture:#x} {width}x{height} fmt={pixel_format}"
                );
            }
            let _ = mem;
            Ok(token)
        }

        unsafe fn readback_texture(&mut self, drawable: u64) -> Option<(usize, usize, Vec<u8>)> {
            let state = self.drawables.get(&drawable)?.clone();
            let row = state.width.checked_mul(4)?;
            let len = row.checked_mul(state.height)?;
            let mut pixels = vec![0u8; len];
            let region = MtlRegion {
                origin: [0, 0, 0],
                size: [state.width as u64, state.height as u64, 1],
            };
            if self.trace {
                eprintln!("[metal] readback getBytes begin");
            }
            match send_get_bytes_region(
                state.texture,
                host_sel("getBytes:bytesPerRow:fromRegion:mipmapLevel:"),
                pixels.as_mut_ptr(),
                row as u64,
                region,
                0,
            ) {
                Ok(()) => {}
                Err(msg) => {
                    eprintln!("[metal] {msg}");
                    return None;
                }
            }
            if self.trace {
                eprintln!("[metal] readback getBytes done");
            }
            // BGRA8 (80 / 81 sRGB) -> RGBA; RGBA8 (70 / 71) needs no swizzle.
            if state.pixel_format == 80 || state.pixel_format == 81 {
                for px in pixels.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
            if self.trace {
                let nonblack = pixels
                    .chunks_exact(4)
                    .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
                    .count();
                let alpha = pixels.chunks_exact(4).filter(|p| p[3] != 0).count();
                let maxv = pixels.iter().copied().max().unwrap_or(0);
                eprintln!(
                    "[metal] readback drawable={drawable:#x} {}x{} fmt={} nonblack={nonblack} alpha={alpha} max={maxv}",
                    state.width, state.height, state.pixel_format
                );
            }
            Some((state.width, state.height, pixels))
        }

        unsafe fn sync_buffer_now(&self, buffer: u64, mem: &Mem64) {
            let Some(shadow) = self.buffers.get(&buffer) else {
                return;
            };
            let contents = send_u0(buffer, host_sel("contents"));
            if contents == 0 {
                return;
            }
            if let Some(bytes) = mem.read_bytes(shadow.guest_ptr, shadow.length) {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), contents as *mut u8, bytes.len());
            }
        }

        unsafe fn sync_buffer_slice(&self, mem: &Mem64, buffer: u64, off: u64, len: usize) {
            let Some(shadow) = self.buffers.get(&buffer) else {
                return;
            };
            let off = off as usize;
            if off >= shadow.length || len == 0 {
                return;
            }
            let n = len.min(shadow.length - off);
            let contents = send_u0(buffer, host_sel("contents"));
            if contents == 0 {
                return;
            }
            if let Some(bytes) = mem.read_bytes(shadow.guest_ptr.wrapping_add(off as u64), n) {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), (contents as *mut u8).add(off), n);
            }
        }

        /// Copy a host MTLBuffer's contents back into the guest-visible
        /// shadow after a GPU blit has written into it (texture readback).
        unsafe fn sync_buffer_from_host(&self, buffer: u64, mem: &mut Mem64) {
            let Some(shadow) = self.buffers.get(&buffer) else {
                return;
            };
            let contents = send_u0(buffer, host_sel("contents"));
            if contents == 0 {
                return;
            }
            let bytes = std::slice::from_raw_parts(contents as *const u8, shadow.length);
            let _ = mem.write_bytes(shadow.guest_ptr, bytes);
        }

        /// Copy the guest shadow of every buffer bound to the encoder (and,
        /// for indexed draws, the current slice of the index buffer) into the
        /// matching host MTLBuffer. Unity writes dynamic vertex/index data
        /// into buffers it created earlier in the same frame; those writes
        /// only exist in the shadow until commit, so a draw must refresh the
        /// slices it is about to read or the GPU samples stale memory.
        unsafe fn sync_draw_slices(&self, mem: &Mem64, index: Option<(u64, u64, usize)>) {
            for &(buffer, off) in self.vb_binds.iter().chain(self.fb_binds.iter()) {
                if buffer == 0 {
                    continue;
                }
                let Some(shadow) = self.buffers.get(&buffer) else {
                    continue;
                };
                let off_us = off as usize;
                if off_us >= shadow.length {
                    continue;
                }
                let remain = shadow.length - off_us;
                // Small per-frame buffers are copied whole; multi-megabyte
                // ring buffers only around the bound offset where the
                // per-draw constants live.
                let len = if shadow.length <= 262144 {
                    remain
                } else {
                    remain.min(16384)
                };
                self.sync_buffer_slice(mem, buffer, off, len);
            }
            if let Some((buffer, off, len)) = index {
                let Some(shadow) = self.buffers.get(&buffer) else {
                    return;
                };
                let off_us = off as usize;
                if off_us < shadow.length {
                    self.sync_buffer_slice(mem, buffer, off, len.min(shadow.length - off_us));
                }
            }
        }

        fn flush_draw_debug(&mut self, mem: &Mem64, frame_no: u64, draws: u32) {
            let trace_ok =
                self.draw_trace && std::path::Path::new("/tmp/pomehle_metal_trace").exists();
            if trace_ok {
                let mut muts = 0;
                for &(d, buf, off, hash) in &self.dbg_hashes {
                    if let Some(sh) = self.buffers.get(&buf) {
                        if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(off), 192) {
                            if fnv1a(&b) != hash {
                                muts += 1;
                                if muts <= 12 {
                                    eprintln!(
                                        "[mtl-mut] f={frame_no} draw={d} buf={buf:#x} off={off:#x}"
                                    );
                                }
                            }
                        }
                    }
                }
                let mut line = format!("[mtl-fdraw] f={frame_no} n={draws} muts={muts}:");
                for &(d, pipe, ic, _t0, tex, single) in &self.dbg_draws {
                    line.push_str(&format!(
                        " #{}:{:03x}:{}:{}:{}:{}",
                        d,
                        pipe & 0xfffff,
                        ic,
                        if single { 1 } else { 0 },
                        tex[0] & 0xfffff,
                        tex[1] & 0xfffff
                    ));
                }
                eprintln!("{line}");
            }
            self.dbg_draws.clear();
            self.dbg_hashes.clear();
        }

        fn sync_buffers(&mut self, mem: &Mem64) {
            let bt = self.buffer_trace_enabled();
            let used: Vec<u64> = self.frame_buffers.drain().collect();
            for buffer in used {
                let Some(shadow) = self.buffers.get(&buffer) else {
                    if bt {
                        eprintln!("[mtl-buf] sync MISSING buf={buffer:#x}");
                    }
                    continue;
                };
                let sync_trace = bt && !self.trace;
                let mut sync_head = [0u8; 0];
                let mut sync_nz = 0usize;
                let mut sync_head_vec: Vec<u8> = Vec::new();
                if sync_trace {
                    if let Some(bytes) = mem.read_bytes(shadow.guest_ptr, shadow.length.min(64)) {
                        sync_nz = mem
                            .read_bytes(shadow.guest_ptr, shadow.length)
                            .map(|b| b.iter().filter(|&&x| x != 0).count())
                            .unwrap_or(0);
                        sync_head_vec = bytes;
                    }
                }
                if bt && !self.trace {
                    eprintln!(
                        "[mtl-buf] sync buf={buffer:#x} len={} released={} nz={} head={:02x?}",
                        shadow.length,
                        self.released_buffers.contains(&buffer),
                        sync_nz,
                        sync_head_vec
                    );
                } else if bt {
                    eprintln!(
                        "[mtl-buf] sync buf={buffer:#x} len={} released={}",
                        shadow.length,
                        self.released_buffers.contains(&buffer)
                    );
                }
                let contents = unsafe { send_u0(buffer, host_sel("contents")) };
                if contents == 0 {
                    continue;
                }
                if let Some(bytes) = mem.read_bytes(shadow.guest_ptr, shadow.length) {
                    if self.trace {
                        let nonzero = bytes.iter().filter(|&&b| b != 0).count();
                        let head: Vec<u8> = bytes.iter().take(16).copied().collect();
                        let offsets: Vec<usize> = bytes
                            .iter()
                            .enumerate()
                            .filter(|(_, &b)| b != 0)
                            .map(|(i, _)| i)
                            .take(48)
                            .collect();
                        eprintln!(
                            "[metal] sync buffer {buffer:#x} len={} nonzero={nonzero} head={head:02x?} offsets={offsets:?}",
                            bytes.len()
                        );
                    }
                    if self.trace && bytes.len() > 1_000_000 && bytes.iter().any(|&b| b != 0) {
                        static DUMPS: std::sync::atomic::AtomicUsize =
                            std::sync::atomic::AtomicUsize::new(0);
                        if DUMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 6 {
                            eprintln!(
                                "[metal] dump buffer {buffer:#x} first352={:02x?}",
                                &bytes[..bytes.len().min(352)]
                            );
                            if bytes.len() >= 0x10810 {
                                eprintln!(
                                    "[metal] dump buffer {buffer:#x} idx@10800={:02x?}",
                                    &bytes[0x10800..0x10810]
                                );
                            }
                        }
                    }
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr(),
                            contents as *mut u8,
                            bytes.len(),
                        );
                    }
                }
            }
        }

        fn buffer_trace_enabled(&self) -> bool {
            self.draw_trace && std::path::Path::new("/tmp/pomehle_metal_trace").exists()
        }

        fn finalize_released_buffers(&mut self) {
            let released = std::mem::take(&mut self.released_buffers);
            for buffer in released {
                if self.buffer_trace_enabled() {
                    eprintln!("[mtl-buf] finalize release buf={buffer:#x}");
                }
                self.release_host_object(buffer);
                unsafe {
                    send_u0(buffer, host_sel("release"));
                }
            }
        }

        fn note_buffer_release(&mut self, receiver: u64) -> bool {
            if !self.buffers.contains_key(&receiver) {
                return false;
            }
            let in_frame = self.frame_buffers.contains(&receiver);
            if self.buffer_trace_enabled() {
                let len = self.buffers.get(&receiver).map(|b| b.length).unwrap_or(0);
                eprintln!(
                    "[mtl-buf] defer release buf={receiver:#x} len={len} in_frame={in_frame}"
                );
            }
            if !self.released_buffers.contains(&receiver) {
                self.released_buffers.push(receiver);
            }
            true
        }

        fn release_host_object(&mut self, receiver: u64) {
            self.refcounts.remove(&receiver);
            self.frame_buffers.remove(&receiver);
            self.released_buffers.retain(|b| *b != receiver);
            if let Some(shadow) = self.buffers.remove(&receiver) {
                let size = ((shadow.length.max(1) + 4095) / 4096 * 4096) as u64;
                self.shadow_free.push((shadow.guest_ptr, size));
            }
            self.completed_blocks.remove(&receiver);
            self.drawables.remove(&receiver);
            if self.current_drawable == Some(receiver) {
                self.current_drawable = None;
            }
            let mut dead_layers = Vec::new();
            for (layer, state) in &self.layers {
                if state.current_drawable == receiver {
                    dead_layers.push(*layer);
                }
            }
            for layer in dead_layers {
                if let Some(state) = self.layers.get_mut(&layer) {
                    state.current_drawable = 0;
                }
            }
            self.host_objects.remove(&receiver);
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
            if selector.starts_with("draw") {
                self.frame_draws += 1;
                if let Ok(spec) = std::fs::read_to_string("/tmp/pomehle_metal_skip") {
                    let idx = self.frame_draws as u64;
                    let mut skip = false;
                    for part in spec.split(',') {
                        let part = part.trim();
                        if part.is_empty() {
                            continue;
                        }
                        if let Some((a, b)) = part.split_once('-') {
                            if let (Ok(a), Ok(b)) =
                                (a.trim().parse::<u64>(), b.trim().parse::<u64>())
                            {
                                if idx >= a && idx <= b {
                                    skip = true;
                                }
                            }
                        } else if let Ok(a) = part.parse::<u64>() {
                            if idx == a {
                                skip = true;
                            }
                        }
                    }
                    if skip {
                        if self.draw_trace {
                            eprintln!("[mtl-skip] draw {idx} {selector}");
                        }
                        return Some(Ok(MetalReply::default()));
                    }
                }
            }
            let mut actual_receiver = receiver;
            if !self.host_objects.contains(&receiver) {
                // A stub/imported Metal class resolved before our bridge was
                // consulted, or a guest CAEAGLLayer that Unity now uses as a
                // Metal layer.
                if let Some(name) = objc.class_name_for_address(receiver) {
                    if objc.object_class(receiver).is_none() {
                        if let Some(cls) = self.resolve_class(name) {
                            actual_receiver = cls;
                        }
                    }
                }
                if actual_receiver == receiver {
                    if let Some(class_name) = objc.object_class(receiver) {
                        if class_name == "CAEAGLLayer"
                            && crate::arm64_metal_common::is_metal_layer_selector(selector)
                        {
                            // Adopt the guest layer object as a host
                            // CAMetalLayer.
                            let cls = self.class_cametal_layer;
                            if cls != 0 {
                                let layer = send_u0(cls, host_sel("layer"));
                                if layer != 0 {
                                    self.host_objects.insert(layer);
                                    self.layers.entry(layer).or_default();
                                    self.layers.insert(receiver, LayerState::default());
                                    // Redirect future selectors on the guest
                                    // object to this host layer by aliasing its
                                    // address too.
                                    self.layers.entry(receiver).or_default();
                                    actual_receiver = layer;
                                    // Remember that the guest object owns the
                                    // host layer via the current-drawable slot
                                    // is not suitable; use a mapping below.
                                    let st = *self
                                        .layers
                                        .get(&receiver)
                                        .unwrap_or(&LayerState::default());
                                    self.layers.insert(layer, st);
                                    // Also alias messages on the guest object:
                                    self.host_objects.insert(receiver);
                                    self.drawables.remove(&receiver);
                                    // Use an explicit layer alias map.
                                    self.layer_alias.insert(receiver, layer);
                                }
                            } else {
                                return Some(Err(
                                    "guest CAEAGLLayer used as CAMetalLayer but host CAMetalLayer is unavailable"
                                        .into(),
                                ));
                            }
                        }
                    }
                }
            } else if let Some(&layer) = self.layer_alias.get(&receiver) {
                actual_receiver = layer;
            }
            if !self.host_objects.contains(&actual_receiver) {
                return None;
            }
            self.trace_call(actual_receiver, selector, args, vectors);
            Some(self.dispatch_host(
                objc,
                mem,
                actual_receiver,
                selector,
                args,
                vectors,
                stack_sp,
            ))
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
            let reply = |x0: u64| {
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
            if selector == "setFragmentTexture:atIndex:" {
                self.dbg_single_ftex = true;
                let idx = a1 as usize;
                if idx < 3 {
                    self.dbg_tex[idx] = a0;
                }
            }
            if selector == "setRenderPipelineState:" {
                self.dbg_pipe = a0;
            }

            match selector {
                "setVertexBuffer:offset:atIndex:" => {
                    if self.buffers.contains_key(&a0) {
                        self.frame_buffers.insert(a0);
                    }
                    if (a2 as usize) < self.vb_binds.len() {
                        self.vb_binds[a2 as usize] = (a0, a1);
                    }
                    if a2 == 0 {
                        self.dbg_vb_buf = a0;
                        self.dbg_vb_off = a1;
                    }
                    if a2 == 1 {
                        self.dbg_vb1_buf = a0;
                        self.dbg_vb1_off = a1;
                    }
                }
                "setVertexBuffer:offset:attributeStride:atIndex:" => {
                    if self.buffers.contains_key(&a0) {
                        self.frame_buffers.insert(a0);
                    }
                    if (a3 as usize) < self.vb_binds.len() {
                        self.vb_binds[a3 as usize] = (a0, a1);
                    }
                    if a3 == 0 {
                        self.dbg_vb_buf = a0;
                        self.dbg_vb_off = a1;
                    }
                    if a3 == 1 {
                        self.dbg_vb1_buf = a0;
                        self.dbg_vb1_off = a1;
                    }
                }
                "setFragmentBuffer:offset:atIndex:" => {
                    if self.buffers.contains_key(&a0) {
                        self.frame_buffers.insert(a0);
                    }
                    if (a2 as usize) < self.fb_binds.len() {
                        self.fb_binds[a2 as usize] = (a0, a1);
                    }
                    if a2 == 0 {
                        self.dbg_fb_buf = a0;
                        self.dbg_fb_off = a1;
                    }
                }
                "setFragmentBuffer:offset:attributeStride:atIndex:" => {
                    if self.buffers.contains_key(&a0) {
                        self.frame_buffers.insert(a0);
                    }
                    if (a3 as usize) < self.fb_binds.len() {
                        self.fb_binds[a3 as usize] = (a0, a1);
                    }
                    if a3 == 0 {
                        self.dbg_fb_buf = a0;
                        self.dbg_fb_off = a1;
                    }
                }
                "setBuffer:offset:atIndex:" => {
                    if self.buffers.contains_key(&a0) {
                        self.frame_buffers.insert(a0);
                    }
                    if (a2 as usize) < self.vb_binds.len() {
                        self.vb_binds[a2 as usize] = (a0, a1);
                        self.fb_binds[a2 as usize] = (a0, a1);
                    }
                    if a2 == 0 {
                        self.dbg_vb_buf = a0;
                        self.dbg_vb_off = a1;
                        self.dbg_fb_buf = a0;
                        self.dbg_fb_off = a1;
                    }
                }
                "setBuffer:offset:attributeStride:atIndex:" => {
                    if self.buffers.contains_key(&a0) {
                        self.frame_buffers.insert(a0);
                    }
                    if (a3 as usize) < self.vb_binds.len() {
                        self.vb_binds[a3 as usize] = (a0, a1);
                        self.fb_binds[a3 as usize] = (a0, a1);
                    }
                    if a3 == 0 {
                        self.dbg_vb_buf = a0;
                        self.dbg_vb_off = a1;
                        self.dbg_fb_buf = a0;
                        self.dbg_fb_off = a1;
                    }
                }
                "setVertexBufferOffset:atIndex:" => {
                    if (a1 as usize) < self.vb_binds.len() {
                        self.vb_binds[a1 as usize].1 = a0;
                    }
                    if a1 == 0 {
                        self.dbg_vb_off = a0;
                    }
                    if a1 == 1 {
                        self.dbg_vb1_off = a0;
                    }
                }
                "setFragmentBufferOffset:atIndex:" => {
                    if (a1 as usize) < self.fb_binds.len() {
                        self.fb_binds[a1 as usize].1 = a0;
                    }
                    if a1 == 0 {
                        self.dbg_fb_off = a0;
                    }
                }
                "setVertexBufferOffset:attributeStride:atIndex:" => {
                    if (a2 as usize) < self.vb_binds.len() {
                        self.vb_binds[a2 as usize].1 = a0;
                    }
                    if a2 == 0 {
                        self.dbg_vb_off = a0;
                    }
                    if a2 == 1 {
                        self.dbg_vb1_off = a0;
                    }
                }
                "setFragmentBufferOffset:attributeStride:atIndex:" => {
                    if (a2 as usize) < self.fb_binds.len() {
                        self.fb_binds[a2 as usize].1 = a0;
                    }
                    if a2 == 0 {
                        self.dbg_fb_off = a0;
                    }
                }
                "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:"
                | "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:baseVertex:baseInstance:" => {
                    // args: primitiveType, indexCount, indexType, indexBuffer,
                    // ...
                    if self.buffers.contains_key(&a3) {
                        self.frame_buffers.insert(a3);
                    }
                    let was_single = self.dbg_single_ftex;
                    self.dbg_single_ftex = false;
                    if self.draw_trace
                        && std::path::Path::new("/tmp/pomehle_metal_trace").exists()
                        && (was_single || a1 == 0x78)
                    {
                        if let Some(sh) = self.buffers.get(&self.dbg_vb_buf).copied() {
                            let fb = mem
                                .read_bytes(sh.guest_ptr.wrapping_add(self.dbg_fb_off), 64)
                                .unwrap_or_default();
                            let fb_f: Vec<f32> = fb
                                .chunks_exact(4)
                                .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                                .collect();
                            let vb = mem
                                .read_bytes(sh.guest_ptr.wrapping_add(self.dbg_vb_off), 192)
                                .unwrap_or_default();
                            let vb_f: Vec<f32> = vb
                                .chunks_exact(4)
                                .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                                .collect();
                            let vb1 = self
                                .buffers
                                .get(&self.dbg_vb1_buf)
                                .copied()
                                .map(|s1| {
                                    let b = mem
                                        .read_bytes(s1.guest_ptr.wrapping_add(self.dbg_vb1_off), 128)
                                        .unwrap_or_default();
                                    (s1.length, b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<f32>>())
                                });
                            eprintln!(
                                "[mtl-state] draw {} ic={} single={} pipe={:#x} tex0={:#x} vb0={:#x} off={:#x} len={} fb0={:#x} off={:#x} fb_f={:?} vb0_f={:?} vb1={:?}",
                                self.frame_draws, a1, was_single, self.dbg_pipe, self.dbg_tex[0], self.dbg_vb_buf, self.dbg_vb_off, sh.length, self.dbg_fb_buf, self.dbg_fb_off, fb_f, vb_f, vb1
                            );
                        }
                    }
                    if self.draw_trace
                        && a1 == 0xb4
                        && std::path::Path::new("/tmp/pomehle_metal_trace").exists()
                    {
                        if let Some(sh) = self.buffers.get(&self.dbg_vb1_buf).copied() {
                            let off = self.dbg_vb1_off;
                            let total = sh.length.saturating_sub(off as usize).min(1280);
                            if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(off), total) {
                                let mut verts = Vec::new();
                                for c in b.chunks_exact(20).take(60) {
                                    let x = f32::from_le_bytes(c[0..4].try_into().unwrap());
                                    let y = f32::from_le_bytes(c[4..8].try_into().unwrap());
                                    let u = f32::from_le_bytes(c[12..16].try_into().unwrap());
                                    let v = f32::from_le_bytes(c[16..20].try_into().unwrap());
                                    verts.push(format!("({x:.1},{y:.1},c={:02x}{:02x}{:02x}{:02x},uv={u:.4},{v:.4})", c[8], c[9], c[10], c[11]));
                                }
                                eprintln!("[mtl-dust] vb1 buf={:#x} off={:#x} len={} verts={}", self.dbg_vb1_buf, off, sh.length, verts.join(" "));
                            }
                        }
                        if let Some(sh) = self.buffers.get(&a3).copied() {
                            let n = (a1 as usize) * 2;
                            if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(a4), n) {
                                let idx: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes(c.try_into().unwrap())).collect();
                                eprintln!("[mtl-dust] idx buf={:#x} off={:#x} len={} idx={idx:?}", a3, a4, sh.length);
                            }
                        }
                        for &(name, buf, off) in &[("vb0", self.dbg_vb_buf, self.dbg_vb_off), ("fb0", self.dbg_fb_buf, self.dbg_fb_off)] {
                            if let Some(sh) = self.buffers.get(&buf).copied() {
                                if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(off), 128) {
                                    let fs: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                                    eprintln!("[mtl-dust] {name} buf={buf:#x} off={off:#x} len={} f={fs:?}", sh.length);
                                }
                            }
                        }
                    }
                    if self.draw_trace && std::path::Path::new("/tmp/pomehle_metal_trace").exists() {
                        let mut info = String::new();
                        if let Some(sh) = self.buffers.get(&self.dbg_vb1_buf).copied() {
                            let off = self.dbg_vb1_off as usize;
                            let remain = sh.length.saturating_sub(off);
                            if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(off as u64), remain.min(24000)) {
                                let n = b.len() / 20;
                                let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                                let (mut u0, mut u1, mut v0, mut v1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                                let mut bad = 0u32;
                                let mut far: Vec<String> = Vec::new();
                                for (vi, c) in b.chunks_exact(20).enumerate() {
                                    let x = f32::from_le_bytes(c[0..4].try_into().unwrap());
                                    let y = f32::from_le_bytes(c[4..8].try_into().unwrap());
                                    let u = f32::from_le_bytes(c[12..16].try_into().unwrap());
                                    let v = f32::from_le_bytes(c[16..20].try_into().unwrap());
                                    if !x.is_finite() || !y.is_finite() || !u.is_finite() || !v.is_finite() {
                                        bad += 1;
                                        continue;
                                    }
                                    if far.len() < 6 && (x.abs() > 1.0e6 || y.abs() > 1.0e6) {
                                        far.push(format!("v{vi}:{:02x?}", &c[..20]));
                                    }
                                    x0 = x0.min(x); x1 = x1.max(x); y0 = y0.min(y); y1 = y1.max(y);
                                    u0 = u0.min(u); u1 = u1.max(u); v0 = v0.min(v); v1 = v1.max(v);
                                }
                                info.push_str(&format!(" vb1={:#x} nv={n} bad={bad} x=[{x0:.0},{x1:.0}] y=[{y0:.0},{y1:.0}] u=[{u0:.3},{u1:.3}] v=[{v0:.3},{v1:.3}]", self.dbg_vb1_buf, ));
                                {
                                    let mut quads: Vec<String> = Vec::new();
                                    for c in b.chunks_exact(20).collect::<Vec<_>>().chunks(4).take(80) {
                                        if c.len() < 4 { break; }
                                        let g = |k: usize, o: usize| f32::from_le_bytes(c[k][o..o + 4].try_into().unwrap());
                                        let (x0, y0) = (g(0, 0), g(0, 4));
                                        let (x1, y1) = (g(2, 0), g(2, 4));
                                        let (u0, v0) = (g(0, 12), g(0, 16));
                                        let (u1, v1) = (g(2, 12), g(2, 16));
                                        quads.push(format!("{}[{:.0},{:.0} h{:.0},{:.0} uv{:.3},{:.3}-{:.3},{:.3}]", quads.len(), (x0 + x1) * 0.5, (y0 + y1) * 0.5, (x1 - x0) * 0.5, (y1 - y0) * 0.5, u0, v0, u1, v1));
                                    }
                                    info.push_str(&format!(" quads={}", quads.join(" ")));
                                }
                                if !far.is_empty() {
                                    info.push_str(&format!(" far={}", far.join(" ")));
                                    for &(name, buf, off) in &[("v0full", self.dbg_vb_buf, self.dbg_vb_off), ("f0full", self.dbg_fb_buf, self.dbg_fb_off)] {
                                        if let Some(sh) = self.buffers.get(&buf).copied() {
                                            if let Some(bb) = mem.read_bytes(sh.guest_ptr.wrapping_add(off), 128) {
                                                let fs: Vec<f32> = bb.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                                                info.push_str(&format!(" {name}={fs:?}"));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(sh) = self.buffers.get(&a3).copied() {
                            let nb = (a1 as usize) * 2;
                            if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(a4), nb.min(4096)) {
                                let mut maxi = 0u16;
                                for c in b.chunks_exact(2) {
                                    maxi = maxi.max(u16::from_le_bytes(c.try_into().unwrap()));
                                }
                                info.push_str(&format!(" imax={maxi}"));
                            }
                        }
                        for &(name, buf, off) in &[("v0", self.dbg_vb_buf, self.dbg_vb_off), ("f0", self.dbg_fb_buf, self.dbg_fb_off)] {
                            if let Some(sh) = self.buffers.get(&buf).copied() {
                                if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(off), 32) {
                                    let f: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                                    info.push_str(&format!(" {name}=[{:.5},{:.5},{:.5},{:.5}|{:.5},{:.5},{:.5},{:.5}]", f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]));
                                }
                            }
                        }
                        eprintln!("[mtl-bbox] draw={} ic={} pipe={:#x} t={:#x},{:#x},{:#x}{}", self.frame_draws, a1, self.dbg_pipe, self.dbg_tex[0], self.dbg_tex[1], self.dbg_tex[2], info);
                    }
                    self.dbg_draws.push((self.frame_draws, self.dbg_pipe, a1, self.dbg_tex[0], self.dbg_tex, was_single));
                    // Hash the buffer slices this draw reads, to detect
                    // same-frame mutation between draw and commit.
                    if let Some(sh) = self.buffers.get(&self.dbg_vb_buf) {
                        if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(self.dbg_vb_off), 192) {
                            self.dbg_hashes.push((self.frame_draws, self.dbg_vb_buf, self.dbg_vb_off, fnv1a(&b)));
                        }
                    }
                    if let Some(sh) = self.buffers.get(&self.dbg_vb1_buf) {
                        let off = self.dbg_vb1_off;
                        if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(off), 192) {
                            self.dbg_hashes.push((self.frame_draws, self.dbg_vb1_buf, off, fnv1a(&b)));
                        }
                    }
                    if let Some(sh) = self.buffers.get(&a3) {
                        if let Some(b) = mem.read_bytes(sh.guest_ptr.wrapping_add(a4), 64) {
                            self.dbg_hashes.push((self.frame_draws, a3, a4, fnv1a(&b)));
                        }
                    }
                    if self.dbg_sync_draw {
                        self.sync_buffer_slice(mem, self.dbg_vb_buf, self.dbg_vb_off, 192);
                        self.sync_buffer_slice(mem, self.dbg_fb_buf, self.dbg_fb_off, 64);
                        if let Some(sh) = self.buffers.get(&self.dbg_vb1_buf) {
                            let remain = sh.length.saturating_sub(self.dbg_vb1_off as usize).min(65536);
                            self.sync_buffer_slice(mem, self.dbg_vb1_buf, self.dbg_vb1_off, remain);
                        }
                        let ilen = (a1 as usize).saturating_mul(2).min(65536);
                        self.sync_buffer_slice(mem, a3, a4, ilen);
                    } else if self.sync_draw {
                        self.sync_draw_slices(
                            mem,
                            Some((a3, a4, (a1 as usize).saturating_mul(2))),
                        );
                    }
                    // Some guest vertex batches contain garbage coordinates
                    // (Terraria's dust quads blow up to ±1e8, which paints the
                    // whole screen in solid tile colours). Drop any triangle
                    // that references a vertex with non-finite or absurd
                    // coordinates instead of letting it cover the screen.
                    if selector
                        == "drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:"
                        && a0 == 3
                    {
                        let (vb_buf, vb_off) = self.vb_binds.get(1).copied().unwrap_or((0, 0));
                        let icount = (a1 as usize).min(65536);
                        let isize = if a2 == 0 { 2usize } else { 4usize };
                        let mut healed = false;
                        if let (Some(vsh), Some(ish)) = (
                            self.buffers.get(&vb_buf).copied(),
                            self.buffers.get(&a3).copied(),
                        ) {
                            if icount >= 3 && ish.length >= (a4 as usize).saturating_add(icount * isize) {
                                if let Some(ib) = mem.read_bytes(ish.guest_ptr.wrapping_add(a4), icount * isize) {
                                    let idx: Vec<u32> = if isize == 2 {
                                        ib.chunks_exact(2)
                                            .map(|c| u16::from_le_bytes(c.try_into().unwrap()) as u32)
                                            .collect()
                                    } else {
                                        ib.chunks_exact(4)
                                            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                                            .collect()
                                    };
                                    let bad_vid = |vid: u32| -> bool {
                                        let off = (vb_off as usize).saturating_add((vid as usize).saturating_mul(20));
                                        if off + 20 > vsh.length {
                                            return true;
                                        }
                                        match mem.read_bytes(vsh.guest_ptr.wrapping_add(off as u64), 8) {
                                            Some(b) => {
                                                let x = f32::from_le_bytes(b[0..4].try_into().unwrap());
                                                let y = f32::from_le_bytes(b[4..8].try_into().unwrap());
                                                !(x.is_finite() && y.is_finite() && x.abs() <= 1.0e6 && y.abs() <= 1.0e6)
                                            }
                                            None => true,
                                        }
                                    };
                                    let any_bad = idx.iter().any(|&v| bad_vid(v));
                                    if self.draw_trace
                                        && std::path::Path::new("/tmp/pomehle_metal_trace").exists()
                                        && (any_bad || icount >= 30)
                                    {
                                        let far_count = (0..(vsh.length / 20))
                                            .filter(|&vi| {
                                                let off = (vb_off as usize).saturating_add(vi * 20);
                                                if off + 20 > vsh.length {
                                                    return false;
                                                }
                                                match mem.read_bytes(vsh.guest_ptr.wrapping_add(off as u64), 8) {
                                                    Some(b) => {
                                                        let x = f32::from_le_bytes(b[0..4].try_into().unwrap());
                                                        let y = f32::from_le_bytes(b[4..8].try_into().unwrap());
                                                        !(x.is_finite() && y.is_finite() && x.abs() <= 1.0e6 && y.abs() <= 1.0e6)
                                                    }
                                                    None => true,
                                                }
                                            })
                                            .count();
                                        if any_bad || far_count > 0 {
                                            let bad_n = idx.iter().filter(|&&v| bad_vid(v)).count();
                                            eprintln!(
                                                "[mtl-heal-map] draw={} ic={} vb={vb_buf:#x}+{vb_off} shlen={} nv={} far_verts={} bad_idx={} any_bad={}",
                                                self.frame_draws, a1, vsh.length, vsh.length / 20, far_count, bad_n, any_bad
                                            );
                                        }
                                    }
                                    if any_bad {
                                        let mut kept: Vec<u32> = Vec::with_capacity(idx.len());
                                        for tri in idx.chunks_exact(3) {
                                            if !bad_vid(tri[0]) && !bad_vid(tri[1]) && !bad_vid(tri[2]) {
                                                kept.extend_from_slice(tri);
                                            }
                                        }
                                        if self.trace || self.draw_trace {
                                            eprintln!(
                                                "[mtl-heal] dropping {} of {} indices (vb={vb_buf:#x} idx={a3:#x})",
                                                idx.len() - kept.len(),
                                                idx.len()
                                            );
                                        }
                                        if kept.is_empty() {
                                            return reply(0);
                                        }
                                        let dev = send_u0(receiver, host_sel("device"));
                                        if dev != 0 {
                                            let bytes: Vec<u8> = if isize == 2 {
                                                kept.iter().flat_map(|v| (*v as u16).to_le_bytes()).collect()
                                            } else {
                                                kept.iter().flat_map(|v| v.to_le_bytes()).collect()
                                            };
                                            let hb = send_u2(
                                                dev,
                                                host_sel("newBufferWithLength:options:"),
                                                bytes.len() as u64,
                                                0,
                                            );
                                            if hb != 0 {
                                                let content = send_u0(hb, host_sel("contents"));
                                                if content != 0 {
                                                    unsafe {
                                                        std::ptr::copy_nonoverlapping(
                                                            bytes.as_ptr(),
                                                            content as *mut u8,
                                                            bytes.len(),
                                                        );
                                                    }
                                                }
                                                send_u6(receiver, host_sel(selector), a0, kept.len() as u64, a2, hb, 0, a5);
                                                send_u0(hb, host_sel("release"));
                                                healed = true;
                                            }
                                        }
                                        if healed {
                                            return reply(0);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            let receiver_is_metal_layer = is_kind_of(receiver, "CAMetalLayer");
            if crate::arm64_metal_common::is_metal_layer_selector(selector)
                && receiver_is_metal_layer
            {
                self.layers.entry(receiver).or_default();
            }

            // --- CAMetalLayer configuration -----------------------------
            // These selectors also exist on other Metal objects (notably
            // `pixelFormat`/`setPixelFormat:` on MTLTextureDescriptor and
            // MTLRenderPipelineColorAttachmentDescriptor). They must only be
            // intercepted for actual CAMetalLayer receivers, otherwise the
            // descriptor silently keeps MTLPixelFormatInvalid (0) and every
            // draw renders nothing.
            if receiver_is_metal_layer && selector == "nextDrawable" {
                let token = self.next_drawable(mem, receiver)?;
                return reply(token);
            }
            if receiver_is_metal_layer && selector == "drawableSize" {
                let state = self.layers.get(&receiver).copied().unwrap_or_default();
                return Ok(MetalReply {
                    x0: 0,
                    vectors: [
                        (state.width as f64).to_bits(),
                        (state.height as f64).to_bits(),
                        0,
                        0,
                    ],
                    has_vectors: true,
                    sret: None,
                });
            }
            if receiver_is_metal_layer && selector == "setDrawableSize:" {
                let w = f64::from_bits(vectors[0][0]);
                let h = f64::from_bits(vectors[1][0]);
                if let Some(state) = self.layers.get_mut(&receiver) {
                    state.width = w.max(1.0) as u64;
                    state.height = h.max(1.0) as u64;
                }
                return reply(0);
            }
            if receiver_is_metal_layer && selector == "contentsScale" {
                let state = self.layers.get(&receiver).copied().unwrap_or_default();
                let scale = if state.contents_scale > 0.0 {
                    state.contents_scale
                } else {
                    1.0
                };
                return Ok(MetalReply {
                    vectors: [scale.to_bits(), 0, 0, 0],
                    has_vectors: true,
                    ..Default::default()
                });
            }
            if receiver_is_metal_layer
                && (selector == "setContentsScale:" || selector == "setRasterizationScale:")
            {
                let scale = f64::from_bits(vectors[0][0]);
                if let Some(state) = self.layers.get_mut(&receiver) {
                    state.contents_scale = scale;
                }
                return reply(0);
            }
            if receiver_is_metal_layer && selector == "setDevice:" {
                if let Some(state) = self.layers.get_mut(&receiver) {
                    state.device = a0;
                }
                return reply(0);
            }
            if receiver_is_metal_layer && selector == "device" {
                let state = self.layers.get(&receiver).copied().unwrap_or_default();
                if state.device != 0 {
                    return reply(state.device);
                }
            }
            if receiver_is_metal_layer && selector == "setPixelFormat:" {
                if let Some(state) = self.layers.get_mut(&receiver) {
                    state.pixel_format = a0;
                }
                return reply(0);
            }
            if receiver_is_metal_layer && selector == "pixelFormat" {
                let state = self.layers.get(&receiver).copied().unwrap_or_default();
                return reply(state.pixel_format);
            }
            if receiver_is_metal_layer && selector == "setFramebufferOnly:" {
                if let Some(state) = self.layers.get_mut(&receiver) {
                    state.framebuffer_only = a0 != 0;
                }
                return reply(0);
            }
            if receiver_is_metal_layer && (selector == "setFrame:" || selector == "setBounds:") {
                // CGRect is an HFA of four doubles in d0..d3. The host layer
                // is not attached to an NSView; keep accepting the call.
                return reply(0);
            }
            if selector == "frame" || selector == "bounds" {
                let state = self.layers.get(&receiver).copied().unwrap_or_default();
                let w = state.width as f64;
                let h = state.height as f64;
                return Ok(MetalReply {
                    vectors: [0, 0, w.to_bits(), h.to_bits()],
                    has_vectors: true,
                    ..Default::default()
                });
            }
            if matches!(
                selector,
                "setOpaque:"
                    | "setAllowsNextDrawableTimeout:"
                    | "setMaximumDrawableCount:"
                    | "setNeedsDisplay"
                    | "display"
                    | "setMasksToBounds:"
                    | "setContentsGravity:"
                    | "setNeedsLayout"
            ) {
                return reply(0);
            }

            // --- Drawable token -----------------------------------------
            if let Some(drawable) = self.drawables.get(&receiver).cloned() {
                match selector {
                    "texture" => return reply(drawable.texture),
                    "label" => return reply(0),
                    "addPresentedHandler:" | "addPresentedHandler" => return reply(0),
                    "addPresentedHandler:afterMinimumDuration:" => return reply(0),
                    _ => {}
                }
            }

            // --- MTLCommandBuffer ----------------------------------------
            if selector == "presentDrawable:" || selector == "presentDrawable:atTime:" {
                // The drawable is presented by our own readback path in commit.
                self.command_presents.insert(receiver, a0);
                return reply(0);
            }
            if selector == "presentDrawable:afterMinimumDuration:" {
                self.command_presents.insert(receiver, a0);
                return reply(0);
            }
            if selector == "addCompletedHandler:" {
                if a0 != 0 {
                    self.completed_blocks.entry(receiver).or_default().push(a0);
                }
                return reply(0);
            }
            if selector == "addScheduledHandler:" {
                if self.trace {
                    eprintln!(
                        "[metal] ignoring {selector} on command buffer {receiver:#x} block={a0:#x}"
                    );
                }
                return reply(0);
            }
            if selector == "waitUntilCompleted" || selector == "waitUntilScheduled" {
                send_u0(receiver, host_sel(selector));
                if selector == "waitUntilCompleted" {
                    if let Some(buffers) = self.command_readbacks.remove(&receiver) {
                        for buffer in buffers {
                            self.sync_buffer_from_host(buffer, mem);
                        }
                    }
                }
                return reply(0);
            }
            if selector == "commit" {
                self.flush_draw_debug(mem, self.frame_no + 1, self.frame_draws);
                self.sync_buffers(mem);
                if self.trace {
                    eprintln!("[metal] commit host-call begin");
                }
                let sel = host_sel("commit");
                send_u0(receiver, sel);
                if self.trace {
                    eprintln!("[metal] commit host-call done");
                }
                let pending_readbacks = std::mem::take(&mut self.pending_buffer_readbacks);
                if !pending_readbacks.is_empty() {
                    self.command_readbacks
                        .entry(receiver)
                        .or_default()
                        .extend(pending_readbacks);
                }
                let drawable = self.command_presents.remove(&receiver);
                let has_completed_blocks = self
                    .completed_blocks
                    .get(&receiver)
                    .map_or(false, |blocks| !blocks.is_empty());
                let has_readbacks = self
                    .command_readbacks
                    .get(&receiver)
                    .map_or(false, |buffers| !buffers.is_empty());
                if drawable.is_some() || has_completed_blocks || has_readbacks {
                    // Wait for GPU completion before reading back the drawable.
                    if self.trace {
                        eprintln!("[metal] commit wait begin");
                    }
                    send_u0(receiver, host_sel("waitUntilCompleted"));
                    if self.trace {
                        eprintln!("[metal] commit wait done");
                    }
                }
                if let Some(buffers) = self.command_readbacks.remove(&receiver) {
                    for buffer in buffers {
                        self.sync_buffer_from_host(buffer, mem);
                    }
                }
                if let Some(blocks) = self.completed_blocks.remove(&receiver) {
                    self.completed_block_queue.extend(blocks);
                }
                if let Some(drawable) = drawable {
                    if let Some(frame) = self.readback_texture(drawable) {
                        if self.frame_trace {
                            self.frame_no += 1;
                            let (w, h, px) = &frame;
                            let nonblack = px
                                .chunks_exact(4)
                                .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
                                .count();
                            let alpha = px.chunks_exact(4).filter(|p| p[3] != 0).count();
                            let maxv = px.iter().copied().max().unwrap_or(0);
                            eprintln!(
                                "[metal] frame {} {}x{} draws={} nonblack={} alpha={} max={}",
                                self.frame_no, w, h, self.frame_draws, nonblack, alpha, maxv
                            );
                            if let Ok(path) = std::env::var("POMEHLE_ARM64_METAL_PPM") {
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
                    if self.current_drawable == Some(drawable) {
                        self.current_drawable = None;
                    }
                    for state in self.layers.values_mut() {
                        if state.current_drawable == drawable {
                            state.current_drawable = 0;
                        }
                    }
                }
                self.temps.clear();
                self.finalize_released_buffers();
                return reply(0);
            }

            // --- Strings --------------------------------------------------
            if selector == "setPreprocessorMacros:" {
                let dictionary = self.guest_dictionary_to_host(objc, mem, a0);
                send_u1(receiver, host_sel(selector), dictionary);
                return reply(0);
            }
            if selector == "setLabel:" {
                let label = self.guest_string_to_host(objc, mem, a0);
                send_u1(receiver, host_sel(selector), label);
                return reply(0);
            }
            if selector == "pushDebugGroup:" {
                let label = self.guest_string_to_host(objc, mem, a0);
                if label != 0 {
                    send_u1(receiver, host_sel(selector), label);
                }
                return reply(0);
            }
            if selector == "conformsToProtocol:" {
                // The argument is a guest `Protocol*` pointer from the
                // UnityFramework image, not a host Protocol object. All host
                // Metal objects adopt their Metal protocols.
                return reply(1);
            }
            if selector == "newLibraryWithSource:options:error:" {
                let source = self.guest_string_to_host(objc, mem, a0);
                if source == 0 {
                    let raw = mem.read_bytes(a0, 64).unwrap_or_default();
                    let parsed = objc.read_string_object(mem, a0);
                    let preview = parsed.as_ref().ok().and_then(|o| o.as_ref()).map(|s| {
                        format!(
                            "len={} head={:?}",
                            s.len(),
                            s.chars().take(40).collect::<String>()
                        )
                    });
                    return Err(format!(
                        "newLibraryWithSource: could not convert source string at {a0:#x} raw={raw:02x?} parsed={parsed:?} preview={preview:?}"
                    ));
                }
                let mut host_error: u64 = 0;
                let f: extern "C" fn(u64, u64, u64, u64, *mut u64) -> u64 =
                    std::mem::transmute(msg_send_addr());
                let lib = f(
                    receiver,
                    host_sel(selector),
                    source,
                    a1,
                    &mut host_error as *mut u64,
                );
                if self.trace {
                    let ptr = send_u0(source, host_sel("UTF8String"));
                    if ptr != 0 {
                        let text = CStr::from_ptr(ptr as *const c_char)
                            .to_string_lossy()
                            .into_owned();
                        eprintln!(
                            "[metal] shader source ({} bytes): {}",
                            text.len(),
                            text.chars().take(1200).collect::<String>()
                        );
                    }
                }
                if lib == 0 {
                    let desc = if host_error != 0 {
                        self.host_string_to_owned(host_error, "localizedDescription")
                            .or_else(|| self.host_string_to_owned(host_error, "description"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    return Err(format!("host Metal shader compile failed: {desc}"));
                }
                self.host_objects.insert(lib);
                return reply(lib);
            }
            if selector == "newFunctionWithName:" {
                let name = self.guest_string_to_host(objc, mem, a0);
                if name == 0 {
                    return Err(format!("newFunctionWithName: bad string {a0:#x}"));
                }
                let ret = send_u1(receiver, host_sel(selector), name);
                if ret == 0 {
                    return Err(format!(
                        "newFunctionWithName returned nil for guest string {a0:#x}"
                    ));
                }
                self.host_objects.insert(ret);
                return reply(ret);
            }
            if selector == "setLabel:" || selector == "setName:" {
                let name = self.guest_string_to_host(objc, mem, a0);
                if name != 0 {
                    send_u1(receiver, host_sel(selector), name);
                }
                return reply(0);
            }
            if selector == "UTF8String" && is_kind_of(receiver, "NSString") {
                let ptr = send_u0(receiver, host_sel("UTF8String"));
                if ptr == 0 {
                    return reply(0);
                }
                let bytes = CStr::from_ptr(ptr as *const c_char).to_bytes();
                let guest = self.alloc_shadow(mem, bytes.len() + 1)?;
                mem.write_bytes(guest, bytes)
                    .ok_or("could not write UTF8String shadow")?;
                mem.write_bytes(guest + bytes.len() as u64, &[0])
                    .ok_or("could not terminate UTF8String shadow")?;
                return reply(guest);
            }

            // --- Buffers --------------------------------------------------
            if selector == "newBufferWithLength:options:" {
                let length = a0 as usize;
                let buffer = send_u2(receiver, host_sel(selector), a0, a1);
                if buffer != 0 {
                    self.host_objects.insert(buffer);
                    self.refcounts.insert(buffer, 1);
                    let guest = self.alloc_shadow(mem, length)?;
                    self.buffers.insert(
                        buffer,
                        BufferShadow {
                            guest_ptr: guest,
                            length,
                        },
                    );
                    if self.trace || self.buffer_trace_enabled() {
                        eprintln!(
                            "[metal] newBufferWithLength {length} -> host {buffer:#x} shadow {guest:#x}"
                        );
                    }
                }
                return reply(buffer);
            }
            if selector == "newBufferWithBytes:length:options:" {
                let length = a1 as usize;
                let guest_bytes = mem.read_bytes(a0, length).unwrap_or_default();
                let buffer = if guest_bytes.is_empty() && length != 0 {
                    0
                } else {
                    send_u3(
                        receiver,
                        host_sel(selector),
                        guest_bytes.as_ptr() as u64,
                        a1,
                        a2,
                    )
                };
                if buffer != 0 {
                    self.host_objects.insert(buffer);
                    self.refcounts.insert(buffer, 1);
                    let guest = self.alloc_shadow(mem, length)?;
                    mem.write_bytes(guest, &guest_bytes)
                        .ok_or("could not copy newBufferWithBytes shadow")?;
                    self.buffers.insert(
                        buffer,
                        BufferShadow {
                            guest_ptr: guest,
                            length,
                        },
                    );
                    if self.trace || self.buffer_trace_enabled() {
                        eprintln!(
                            "[metal] newBufferWithBytes {length} -> host {buffer:#x} shadow {guest:#x}"
                        );
                    }
                }
                return reply(buffer);
            }
            if selector == "contents" {
                if let Some(shadow) = self.buffers.get(&receiver) {
                    if self.buffer_trace_enabled() {
                        eprintln!(
                            "[mtl-buf] contents buf={receiver:#x} -> shadow={:#x} len={}",
                            shadow.guest_ptr, shadow.length
                        );
                    }
                    return reply(shadow.guest_ptr);
                }
                let contents = send_u0(receiver, host_sel(selector));
                if self.trace {
                    eprintln!(
                        "[metal] contents on untracked buffer {receiver:#x} -> host {contents:#x} (guest cannot access)"
                    );
                }
                return reply(0);
            }
            if selector == "didModifyRange:" {
                return reply(0);
            }

            // --- Textures ------------------------------------------------
            if selector == "texture2DDescriptorWithPixelFormat:width:height:mipmapped:" {
                let ret = send_u4(receiver, host_sel(selector), a0, a1, a2, a3);
                if ret != 0 {
                    self.host_objects.insert(ret);
                    if self.trace || self.draw_trace {
                        eprintln!("[metal-tex] descriptor {ret:#x} fmt={a0} {a1}x{a2} mip={a3}");
                    }
                }
                return reply(ret);
            }
            if selector == "newTextureWithDescriptor:offset:bytesPerRow:" {
                let ret = send_u3(receiver, host_sel(selector), a0, a1, a2);
                if self.trace || self.draw_trace {
                    let w = if ret != 0 {
                        send_u0(ret, host_sel("width"))
                    } else {
                        0
                    };
                    let h = if ret != 0 {
                        send_u0(ret, host_sel("height"))
                    } else {
                        0
                    };
                    eprintln!(
                        "[metal-tex] newTextureFromBuffer buf={receiver:#x} desc={a0:#x} off={a1} bpr={a2} -> {ret:#x} {w}x{h}"
                    );
                }
                if ret != 0 {
                    self.host_objects.insert(ret);
                }
                return reply(ret);
            }
            if selector == "newTextureWithDescriptor:" {
                let ret = send_u1(receiver, host_sel(selector), a0);
                if ret != 0 {
                    self.host_objects.insert(ret);
                    if self.trace || self.draw_trace {
                        let w = send_u0(ret, host_sel("width"));
                        let h = send_u0(ret, host_sel("height"));
                        let pf = send_u0(ret, host_sel("pixelFormat"));
                        let mips = send_u0(ret, host_sel("mipmapLevelCount"));
                        let sm = send_u0(ret, host_sel("storageMode"));
                        let usage = send_u0(ret, host_sel("usage"));
                        let arr = send_u0(ret, host_sel("arrayLength"));
                        eprintln!(
                            "[metal-tex] newTexture {ret:#x} {w}x{h} fmt={pf} mips={mips} storage={sm} usage={usage} array={arr}"
                        );
                    }
                }
                return reply(ret);
            }
            if selector == "replaceRegion:mipmapLevel:withBytes:bytesPerRow:" {
                let bytes = mem.read_bytes(a0, 48).unwrap_or_default();
                if bytes.len() < 48 {
                    return Err("replaceRegion: could not read guest MTLRegion".into());
                }
                let mut origin = [0u64; 3];
                let mut size = [0u64; 3];
                for i in 0..3 {
                    origin[i] = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
                    size[i] = u64::from_le_bytes(bytes[24 + i * 8..32 + i * 8].try_into().unwrap());
                }
                let region = MtlRegion { origin, size };
                let row = a3 as usize;
                let pf = send_u0(receiver, host_sel("pixelFormat")) as u32;
                let len = region_upload_len(pf, size, a3, None);
                let pixels = mem.read_bytes(a2, len).unwrap_or_default();
                if pixels.len() < len {
                    return Err(format!(
                        "replaceRegion: could not read {len} guest bytes at {a2:#x} fmt={pf} origin={origin:?} size={size:?} row={row}"
                    ));
                }
                if self.trace || self.draw_trace {
                    let nonzero = pixels.iter().filter(|&&b| b != 0).count();
                    eprintln!(
                        "[metal-tex] replaceRegion tex={receiver:#x} origin={origin:?} size={size:?} row={row} len={len} nonzero={nonzero}"
                    );
                }
                self.temps.push(pixels);
                let ptr = self.temps.last().unwrap().as_ptr();
                send_replace_region(receiver, host_sel(selector), region, a1, ptr, row as u64);
                return reply(0);
            }
            if selector == "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:" {
                let bytes = mem.read_bytes(a0, 48).unwrap_or_default();
                if bytes.len() < 48 {
                    return Err("replaceRegion(slice): could not read guest MTLRegion".into());
                }
                let mut origin = [0u64; 3];
                let mut size = [0u64; 3];
                for i in 0..3 {
                    origin[i] = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
                    size[i] = u64::from_le_bytes(bytes[24 + i * 8..32 + i * 8].try_into().unwrap());
                }
                let region = MtlRegion { origin, size };
                let row = a4 as usize;
                let pf = send_u0(receiver, host_sel("pixelFormat")) as u32;
                let len = region_upload_len(pf, size, a4, Some(a5));
                let pixels = mem.read_bytes(a3, len).unwrap_or_default();
                if pixels.len() < len {
                    return Err(format!(
                        "replaceRegion(slice): could not read {len} guest bytes at {a3:#x} fmt={pf} origin={origin:?} size={size:?} row={row} image={a5}"
                    ));
                }
                if self.trace || self.draw_trace {
                    let nonzero = pixels.iter().filter(|&&b| b != 0).count();
                    let head: Vec<u8> = pixels.iter().take(16).copied().collect();
                    eprintln!(
                        "[metal] replaceRegion slice tex={receiver:#x} origin={origin:?} size={size:?} row={row} image={a5} len={} nonzero={nonzero} head={head:02x?}",
                        pixels.len()
                    );
                }
                self.temps.push(pixels);
                let ptr = self.temps.last().unwrap().as_ptr();
                send_replace_region_slice(
                    receiver,
                    host_sel(selector),
                    region,
                    a1,
                    a2,
                    ptr,
                    row as u64,
                    a5,
                );
                return reply(0);
            }
            if selector == "getBytes:bytesPerRow:fromRegion:mipmapLevel:" {
                let row = a1 as usize;
                let bytes = mem.read_bytes(a2, 48).unwrap_or_default();
                if bytes.len() < 48 {
                    return Err("getBytes: could not read guest MTLRegion".into());
                }
                let mut origin = [0u64; 3];
                let mut size = [0u64; 3];
                for i in 0..3 {
                    origin[i] = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
                    size[i] = u64::from_le_bytes(bytes[24 + i * 8..32 + i * 8].try_into().unwrap());
                }
                let region = MtlRegion { origin, size };
                let len = row.saturating_mul(size[1].max(1) as usize);
                let mut pixels = vec![0u8; len];
                send_get_bytes_region(
                    receiver,
                    host_sel(selector),
                    pixels.as_mut_ptr(),
                    row as u64,
                    region,
                    a3,
                )?;
                let _ = mem.write_bytes(a0, &pixels);
                return reply(0);
            }
            if selector == "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:" {
                let row = a1 as usize;
                let bytes = mem.read_bytes(a3, 48).unwrap_or_default();
                if bytes.len() < 48 {
                    return Err("getBytes(image): could not read guest MTLRegion".into());
                }
                let mut origin = [0u64; 3];
                let mut size = [0u64; 3];
                for i in 0..3 {
                    origin[i] = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
                    size[i] = u64::from_le_bytes(bytes[24 + i * 8..32 + i * 8].try_into().unwrap());
                }
                let region = MtlRegion { origin, size };
                let len = row.saturating_mul(size[1].max(1) as usize);
                let mut pixels = vec![0u8; len];
                let f: extern "C" fn(u64, u64, *mut u8, u64, u64, MtlRegion, u64) =
                    std::mem::transmute(msg_send_addr());
                f(
                    receiver,
                    host_sel(selector),
                    pixels.as_mut_ptr(),
                    row as u64,
                    a2,
                    region,
                    a4,
                );
                let _ = mem.write_bytes(a0, &pixels);
                return reply(0);
            }

            // --- Blit copies ---------------------------------------------
            if selector
                == "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:"
            {
                let origin_bytes = if a3 != 0 {
                    mem.read_bytes(a3, 24).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let size_bytes = if a4 != 0 {
                    mem.read_bytes(a4, 24).unwrap_or_default()
                } else {
                    Vec::new()
                };
                if origin_bytes.len() != 24 || size_bytes.len() != 24 {
                    return Err(format!(
                        "copyFromTexture: could not read guest MTLOrigin/MTLSize at {a3:#x}/{a4:#x}"
                    ));
                }
                let mut source_origin = [0u64; 3];
                let mut source_size = [0u64; 3];
                for index in 0..3 {
                    source_origin[index] = u64::from_le_bytes(
                        origin_bytes[index * 8..index * 8 + 8]
                            .try_into()
                            .unwrap(),
                    );
                    source_size[index] = u64::from_le_bytes(
                        size_bytes[index * 8..index * 8 + 8]
                            .try_into()
                            .unwrap(),
                    );
                }
                // destinationOffset, destinationBytesPerRow and
                // destinationBytesPerImage are stack arguments beyond x2..x7.
                let stack_bytes = mem.read_bytes(stack_sp, 24).unwrap_or_default();
                if stack_bytes.len() != 24 {
                    return Err(format!(
                        "copyFromTexture: could not read guest stack args at {stack_sp:#x}"
                    ));
                }
                let mut stack_words = [0u64; 3];
                for index in 0..3 {
                    stack_words[index] = u64::from_le_bytes(
                        stack_bytes[index * 8..index * 8 + 8]
                            .try_into()
                            .unwrap(),
                    );
                }
                let destination_offset = stack_words[0];
                let destination_bytes_per_row = stack_words[1];
                let destination_bytes_per_image = stack_words[2];
                if self.trace || self.draw_trace {
                    eprintln!(
                        "[metal] copyFromTexture tex={a0:#x} slice={a1} level={a2} origin={source_origin:?} size={source_size:?} buf={a5:#x} off={destination_offset} bpr={destination_bytes_per_row} bpi={destination_bytes_per_image} sp={stack_sp:#x}"
                    );
                }
                let ret = PomeHLE_metal_blit_copy_from_texture_to_buffer(
                    msg_send_addr() as u64,
                    receiver,
                    host_sel(selector),
                    a0,
                    a1,
                    a2,
                    source_origin.as_ptr(),
                    source_size.as_ptr(),
                    a5,
                    destination_offset,
                    destination_bytes_per_row,
                    destination_bytes_per_image,
                );
                if a5 != 0 && self.buffers.contains_key(&a5) {
                    self.pending_buffer_readbacks.push(a5);
                }
                return reply(ret);
            }
            if selector
                == "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:"
            {
                // The guest buffer's current contents live in its shadow until
                // commit; blit encoders read the host MTLBuffer directly.
                self.sync_buffer_now(a0, mem);

                let source_size_bytes = if a4 != 0 {
                    mem.read_bytes(a4, 24).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let mut source_size = [0u64; 3];
                if source_size_bytes.len() == 24 {
                    for index in 0..3 {
                        source_size[index] = u64::from_le_bytes(
                            source_size_bytes[index * 8..index * 8 + 8]
                                .try_into()
                                .unwrap(),
                        );
                    }
                } else {
                    return Err(format!(
                        "copyFromBuffer: could not read guest MTLSize at {a4:#x}"
                    ));
                }

                // destinationSlice, destinationLevel, destinationOrigin
                // pointer and options are stack arguments beyond x2..x7.
                let stack_bytes = mem.read_bytes(stack_sp, 32).unwrap_or_default();
                if stack_bytes.len() != 32 {
                    return Err(format!(
                        "copyFromBuffer: could not read guest stack args at {stack_sp:#x}"
                    ));
                }
                let mut stack_words = [0u64; 4];
                for index in 0..4 {
                    stack_words[index] = u64::from_le_bytes(
                        stack_bytes[index * 8..index * 8 + 8]
                            .try_into()
                            .unwrap(),
                    );
                }
                let destination_slice = stack_words[0];
                let destination_level = stack_words[1];
                let destination_origin_ptr = stack_words[2];
                let options = stack_words[3];

                let origin_bytes = if destination_origin_ptr != 0 {
                    mem.read_bytes(destination_origin_ptr, 24).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let mut destination_origin = [0u64; 3];
                if origin_bytes.len() == 24 {
                    for index in 0..3 {
                        destination_origin[index] = u64::from_le_bytes(
                            origin_bytes[index * 8..index * 8 + 8]
                                .try_into()
                                .unwrap(),
                        );
                    }
                } else if destination_origin_ptr != 0 {
                    return Err(format!(
                        "copyFromBuffer: could not read guest MTLOrigin at {destination_origin_ptr:#x}"
                    ));
                }

                if self.trace || self.draw_trace {
                    eprintln!(
                        "[metal] copyFromBuffer buf={a0:#x} off={a1:#x} bpr={a2} bpi={a3} size={source_size:?} tex={a5:#x} slice={destination_slice} level={destination_level} origin={destination_origin:?} opts={options} sp={stack_sp:#x}"
                    );
                }

                let ret = PomeHLE_metal_blit_copy_from_buffer(
                    msg_send_addr() as u64,
                    receiver,
                    host_sel(selector),
                    a0,
                    a1,
                    a2,
                    a3,
                    source_size.as_ptr(),
                    a5,
                    destination_slice,
                    destination_level,
                    destination_origin.as_ptr(),
                    options,
                );
                return reply(ret);
            }

            // --- Resource arrays -----------------------------------------
            // The guest passes plain C arrays of object pointers in its own
            // memory. Those entries are opaque host object handles produced by
            // this bridge, so copy them into a host-side buffer before calling
            // the real Metal command encoder. Passing the guest address
            // straight through makes the AGX driver dereference guest memory.
            if matches!(
                selector,
                "setVertexTextures:withRange:"
                    | "setFragmentTextures:withRange:"
                    | "setTextures:withRange:"
                    | "setVertexSamplerStates:withRange:"
                    | "setFragmentSamplerStates:withRange:"
                    | "setSamplerStates:withRange:"
            ) {
                let count = a2 as usize;
                let mut bytes = vec![0u8; count.saturating_mul(8)];
                if a0 != 0 && count != 0 {
                    let raw = mem.read_bytes(a0, count * 8).unwrap_or_default();
                    for index in 0..count {
                        if raw.len() < (index + 1) * 8 {
                            break;
                        }
                        let value =
                            u64::from_le_bytes(raw[index * 8..index * 8 + 8].try_into().unwrap());
                        let mapped = if value == 0 || self.host_objects.contains(&value) {
                            value
                        } else {
                            if self.trace
                                || (self.draw_trace
                                    && std::path::Path::new("/tmp/pomehle_metal_trace").exists())
                            {
                                eprintln!(
                                    "[metal] {selector} untracked resource {value:#x} at {index}"
                                );
                            }
                            0
                        };
                        bytes[index * 8..index * 8 + 8].copy_from_slice(&mapped.to_le_bytes());
                    }
                }
                if selector == "setFragmentTextures:withRange:" {
                    for index in 0..count.min(3) {
                        if bytes.len() >= (index + 1) * 8 {
                            let v = u64::from_le_bytes(
                                bytes[index * 8..index * 8 + 8].try_into().unwrap(),
                            );
                            let dst = a1 as usize + index;
                            if dst < 3 {
                                self.dbg_tex[dst] = v;
                            }
                        }
                    }
                }
                if self.draw_trace
                    && std::path::Path::new("/tmp/pomehle_metal_trace").exists()
                    && (selector.contains("Textures") || selector.contains("SamplerStates"))
                {
                    let mapped: Vec<u64> = bytes
                        .chunks_exact(8)
                        .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
                        .collect();
                    eprintln!("[mtl-map] {selector} loc={a1} count={a2} -> {mapped:x?}");
                }
                self.temps.push(bytes);
                let ptr = if count != 0 {
                    self.temps.last().unwrap().as_ptr() as u64
                } else {
                    0
                };
                let ret = send_u3(receiver, host_sel(selector), ptr, a1, a2);
                return reply(ret);
            }
            if matches!(
                selector,
                "setVertexBuffers:offsets:withRange:"
                    | "setFragmentBuffers:offsets:withRange:"
                    | "setBuffers:offsets:withRange:"
            ) {
                let location = a2;
                let count = a3 as usize;
                let mut buffers = vec![0u8; count.saturating_mul(8)];
                if a0 != 0 && count != 0 {
                    let raw = mem.read_bytes(a0, count * 8).unwrap_or_default();
                    for index in 0..count {
                        if raw.len() < (index + 1) * 8 {
                            break;
                        }
                        let value =
                            u64::from_le_bytes(raw[index * 8..index * 8 + 8].try_into().unwrap());
                        let mapped = if value == 0 || self.host_objects.contains(&value) {
                            if self.buffers.contains_key(&value) {
                                self.frame_buffers.insert(value);
                            }
                            value
                        } else {
                            if self.trace {
                                eprintln!(
                                    "[metal] {selector} untracked buffer {value:#x} at {index}"
                                );
                            }
                            0
                        };
                        buffers[index * 8..index * 8 + 8].copy_from_slice(&mapped.to_le_bytes());
                    }
                }
                let offsets = if a1 != 0 && count != 0 {
                    let mut bytes = mem.read_bytes(a1, count * 8).unwrap_or_default();
                    bytes.resize(count * 8, 0);
                    bytes
                } else {
                    vec![0u8; count.saturating_mul(8)]
                };
                self.temps.push(buffers);
                let buffers_ptr = if count != 0 {
                    self.temps.last().unwrap().as_ptr() as u64
                } else {
                    0
                };
                self.temps.push(offsets);
                let offsets_ptr = if count != 0 {
                    self.temps.last().unwrap().as_ptr() as u64
                } else {
                    0
                };
                let ret = send_u4(
                    receiver,
                    host_sel(selector),
                    buffers_ptr,
                    offsets_ptr,
                    location,
                    a3,
                );
                return reply(ret);
            }

            // --- Byte uploads --------------------------------------------
            if matches!(
                selector,
                "setVertexBytes:length:atIndex:"
                    | "setFragmentBytes:length:atIndex:"
                    | "setComputeBytes:length:atIndex:"
                    | "setBytes:length:atIndex:"
            ) {
                let length = a1 as usize;
                let bytes = mem.read_bytes(a0, length).unwrap_or_default();
                if bytes.len() < length {
                    return Err(format!(
                        "setBytes: could not read {length} guest bytes at {a0:#x}"
                    ));
                }
                self.temps.push(bytes);
                let ptr = self.temps.last().unwrap().as_ptr() as u64;
                let ret = send_u3(receiver, host_sel(selector), ptr, a1, a2);
                return reply(ret);
            }

            // --- Struct / floating-point argument methods ----------------
            if selector == "setClearColor:" {
                if self.trace {
                    eprintln!(
                        "[metal] setClearColor d0={:#x} d1={:#x} d2={:#x} d3={:#x}",
                        vectors[0][0], vectors[1][0], vectors[2][0], vectors[3][0]
                    );
                }
                send_f4(
                    receiver,
                    host_sel(selector),
                    f64::from_bits(vectors[0][0]),
                    f64::from_bits(vectors[1][0]),
                    f64::from_bits(vectors[2][0]),
                    f64::from_bits(vectors[3][0]),
                );
                return reply(0);
            }
            if selector == "setViewport:" {
                // MTLViewport is six doubles. The Apple arm64 ABI passes an
                // aggregate larger than 4 HFA slots indirectly: x0 points at
                // the guest struct, while d0..d7 only hold unrelated live
                // values. Reading the vector registers here produced a
                // zero-width viewport and therefore no visible geometry.
                let mut viewport = [
                    f64::from_bits(vectors[0][0]),
                    f64::from_bits(vectors[1][0]),
                    f64::from_bits(vectors[2][0]),
                    f64::from_bits(vectors[3][0]),
                    f64::from_bits(vectors[4][0]),
                    f64::from_bits(vectors[5][0]),
                ];
                if a0 != 0 {
                    if let Some(bytes) = mem.read_bytes(a0, 48) {
                        if bytes.len() == 48 {
                            let mut from_mem = [0.0f64; 6];
                            let mut ok = true;
                            for (index, slot) in from_mem.iter_mut().enumerate() {
                                *slot = f64::from_le_bytes(
                                    bytes[index * 8..index * 8 + 8].try_into().unwrap(),
                                );
                            }
                            // Only adopt the pointed-to struct when it looks
                            // like a real viewport (sane width/height).
                            if from_mem[2].is_finite()
                                && from_mem[3].is_finite()
                                && from_mem[2] > 0.0
                                && from_mem[3] > 0.0
                            {
                                viewport = from_mem;
                            } else {
                                ok = false;
                            }
                            let _ = ok;
                        }
                    }
                }
                if self.trace {
                    eprintln!("[metal] setViewport values={viewport:?} ptr={a0:#x}");
                }
                send_viewport(receiver, host_sel(selector), &viewport);
                return reply(0);
            }
            if selector == "setScissorRect:" {
                let bytes = mem.read_bytes(a0, 32).unwrap_or_default();
                if bytes.len() < 32 {
                    return Err("setScissorRect: could not read guest MTLScissorRect".into());
                }
                let rect = MtlScissorRect {
                    x: u64::from_le_bytes(bytes[0..8].try_into().unwrap()),
                    y: u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
                    width: u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
                    height: u64::from_le_bytes(bytes[24..32].try_into().unwrap()),
                };
                send_scissor(receiver, host_sel(selector), rect);
                return reply(0);
            }
            if selector == "setBlendColorRed:green:blue:alpha:" {
                send_f32x4(
                    receiver,
                    host_sel(selector),
                    f32::from_bits(vectors[0][0] as u32),
                    f32::from_bits(vectors[1][0] as u32),
                    f32::from_bits(vectors[2][0] as u32),
                    f32::from_bits(vectors[3][0] as u32),
                );
                return reply(0);
            }
            if selector == "setDepthBias:slopeScale:clamp:" {
                send_f32x3(
                    receiver,
                    host_sel(selector),
                    f32::from_bits(vectors[0][0] as u32),
                    f32::from_bits(vectors[1][0] as u32),
                    f32::from_bits(vectors[2][0] as u32),
                );
                return reply(0);
            }
            if selector == "setTessellationFactorScale:" {
                let f: extern "C" fn(u64, u64, f32) -> u64 = std::mem::transmute(msg_send_addr());
                f(
                    receiver,
                    host_sel(selector),
                    f32::from_bits(vectors[0][0] as u32),
                );
                return reply(0);
            }
            if selector == "setSamplerState:lodMinClamp:lodMaxClamp:atIndex:"
                || selector == "setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:"
                || selector == "setSamplerState:lodMinClamp:lodMaxClamp:atIndex:lodMaxClamp:"
            {
                let ret = send_u1_f32x2_u1(
                    receiver,
                    host_sel(selector),
                    a0,
                    f32::from_bits(vectors[0][0] as u32),
                    f32::from_bits(vectors[1][0] as u32),
                    a1,
                );
                return reply(ret);
            }

            // --- Pipelines ------------------------------------------------
            if selector == "newRenderPipelineStateWithDescriptor:error:" {
                if self.trace || self.draw_trace {
                    let arr = send_u0(a0, host_sel("colorAttachments"));
                    let att = if arr != 0 {
                        send_u1(arr, host_sel("objectAtIndexedSubscript:"), 0)
                    } else {
                        0
                    };
                    let pf = if att != 0 {
                        send_u0(att, host_sel("pixelFormat"))
                    } else {
                        u64::MAX
                    };
                    eprintln!("[metal] pipeline descriptor colorAtt[0].pixelFormat={pf}");
                    let vd = send_u0(a0, host_sel("vertexDescriptor"));
                    if vd != 0 {
                        let arr = send_u0(vd, host_sel("attributes"));
                        eprintln!("[metal] pipeline vertexDescriptor={vd:#x} attributes={arr:#x}");
                        for index in 0..8u64 {
                            let att = send_u1(arr, host_sel("objectAtIndexedSubscript:"), index);
                            if att != 0 {
                                let fmt = send_u0(att, host_sel("format"));
                                let off = send_u0(att, host_sel("offset"));
                                let bi = send_u0(att, host_sel("bufferIndex"));
                                eprintln!(
                                    "[metal]   attr{index} fmt={fmt} off={off} bufferIndex={bi}"
                                );
                            } else {
                                eprintln!("[metal]   attr{index} = nil");
                            }
                        }
                        let layouts = send_u0(vd, host_sel("layouts"));
                        let lay = send_u1(layouts, host_sel("objectAtIndexedSubscript:"), 1);
                        eprintln!(
                            "[metal]   layout1 stride={} step={} rate={}",
                            send_u0(lay, host_sel("stride")),
                            send_u0(lay, host_sel("stepFunction")),
                            send_u0(lay, host_sel("stepRate"))
                        );
                    }
                }
                let mut host_error: u64 = 0;
                let f: extern "C" fn(u64, u64, u64, *mut u64) -> u64 =
                    std::mem::transmute(msg_send_addr());
                let state = f(
                    receiver,
                    host_sel(selector),
                    a0,
                    &mut host_error as *mut u64,
                );
                if state == 0 {
                    let desc = if host_error != 0 {
                        self.host_string_to_owned(host_error, "localizedDescription")
                            .or_else(|| self.host_string_to_owned(host_error, "description"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    return Err(format!("newRenderPipelineState failed: {desc}"));
                }
                self.host_objects.insert(state);
                if self.trace || self.draw_trace {
                    eprintln!("[metal] pipeline created {state:#x}");
                }
                return reply(state);
            }
            if selector == "newRenderPipelineStateWithDescriptor:options:reflection:error:" {
                let mut host_error: u64 = 0;
                let mut reflection: u64 = 0;
                let f: extern "C" fn(u64, u64, u64, u64, *mut u64, *mut u64) -> u64 =
                    std::mem::transmute(msg_send_addr());
                let state = f(
                    receiver,
                    host_sel(selector),
                    a0,
                    a1,
                    &mut reflection as *mut u64,
                    &mut host_error as *mut u64,
                );
                if state == 0 {
                    let desc = if host_error != 0 {
                        self.host_string_to_owned(host_error, "localizedDescription")
                            .or_else(|| self.host_string_to_owned(host_error, "description"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    return Err(format!("newRenderPipelineState(options) failed: {desc}"));
                }
                self.host_objects.insert(state);
                if reflection != 0 {
                    self.host_objects.insert(reflection);
                }
                if a2 != 0 {
                    let _ = mem.write_bytes(a2, &reflection.to_le_bytes());
                }
                return reply(state);
            }
            if selector == "newComputePipelineStateWithDescriptor:error:" {
                let mut host_error: u64 = 0;
                let f: extern "C" fn(u64, u64, u64, *mut u64) -> u64 =
                    std::mem::transmute(msg_send_addr());
                let state = f(
                    receiver,
                    host_sel(selector),
                    a0,
                    &mut host_error as *mut u64,
                );
                if state == 0 {
                    let desc = if host_error != 0 {
                        self.host_string_to_owned(host_error, "localizedDescription")
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    return Err(format!("newComputePipelineState failed: {desc}"));
                }
                self.host_objects.insert(state);
                return reply(state);
            }

            // --- Unsupported out-pointer selectors with guest pointers --
            if selector == "newLibraryWithData:error:" {
                if self.trace {
                    eprintln!("[metal] newLibraryWithData on {} unsupported", receiver);
                }
                return reply(0);
            }

            // --- MTLSize / FP returns -------------------------------------
            if selector == "maxThreadsPerThreadgroup" {
                // MTLSize returned indirectly through x8.
                let size = [1024u64, 1024, 1024];
                let mut bytes = Vec::with_capacity(24);
                for value in size {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                return Ok(MetalReply {
                    x0: 0,
                    sret: Some(bytes),
                    ..Default::default()
                });
            }

            // --- Generic forwarding --------------------------------------
            if selector == "retain" {
                if !self.host_classes.contains(&receiver) {
                    if self.released_buffers.contains(&receiver) {
                        self.released_buffers.retain(|b| *b != receiver);
                        self.refcounts.insert(receiver, 1);
                    } else {
                        let count = self.refcounts.entry(receiver).or_insert(1);
                        if *count > 0 {
                            *count = count.saturating_add(1);
                        }
                    }
                    send_u0(receiver, host_sel(selector));
                }
                return reply(receiver);
            }
            if selector == "release" {
                if !self.host_classes.contains(&receiver) {
                    let current = *self.refcounts.get(&receiver).unwrap_or(&1);
                    if current == 0 {
                        return reply(0);
                    }
                    if current > 1 {
                        self.refcounts.insert(receiver, current - 1);
                        send_u0(receiver, host_sel(selector));
                    } else if self.note_buffer_release(receiver) {
                        self.refcounts.insert(receiver, 0);
                    } else {
                        self.release_host_object(receiver);
                        send_u0(receiver, host_sel(selector));
                    }
                }
                return reply(0);
            }
            if selector == "autorelease" {
                // No host autorelease pool is active; leaking is safer than
                // sending an autoreleased object into an unknown pool.
                return reply(receiver);
            }

            if self.draw_trace {
                let interesting = [
                    "Texture",
                    "texture",
                    "copy",
                    "Copy",
                    "replace",
                    "Blit",
                    "IOSurface",
                    "resolve",
                    "Resolve",
                    "Capture",
                    "synchronize",
                    "RenderPass",
                    "Encoder",
                    "encoder",
                ];
                if interesting.iter().any(|k| selector.contains(k))
                    && !matches!(
                        selector,
                        "setFragmentTextures:withRange:"
                            | "setVertexTextures:withRange:"
                            | "setTextures:withRange:"
                            | "setFragmentTexture:atIndex:"
                            | "setVertexTexture:atIndex:"
                            | "texture2DDescriptorWithPixelFormat:width:height:mipmapped:"
                            | "newTextureWithDescriptor:"
                            | "newTextureWithDescriptor:offset:bytesPerRow:"
                            | "replaceRegion:mipmapLevel:withBytes:bytesPerRow:"
                            | "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:"
                            | "getBytes:bytesPerRow:fromRegion:mipmapLevel:"
                            | "renderCommandEncoderWithDescriptor:"
                            | "setTexture:"
                            | "setResolveTexture:"
                            | "texture" | "supportsTextureSampleCount:"
                    )
                {
                    eprintln!(
                        "[metal-generic] {selector} recv={receiver:#x} args={:x?}",
                        &args[..args.len().min(6)]
                    );
                }
            }
            let ret = match args.len() {
                0 => send_u0(receiver, host_sel(selector)),
                1 => send_u1(receiver, host_sel(selector), a0),
                2 => send_u2(receiver, host_sel(selector), a0, a1),
                3 => send_u3(receiver, host_sel(selector), a0, a1, a2),
                4 => send_u4(receiver, host_sel(selector), a0, a1, a2, a3),
                5 => send_u5(receiver, host_sel(selector), a0, a1, a2, a3, a4),
                _ => send_u6(receiver, host_sel(selector), a0, a1, a2, a3, a4, a5),
            };
            // Some selectors consume floating-point arguments without our
            // explicit handlers (e.g. scalar CGFloat properties). Redo the
            // common FP returns/arguments when vectors were supplied.
            let mut ret = ret;
            if selector == "recommendedMaxWorkingSetSize"
                || selector == "maxBufferLength"
                || selector == "maxThreadgroupMemoryLength"
            {
                // NSUInteger returns arrive in x0 already.
            }
            if Self::object_like_result(selector) && ret != 0 {
                if is_kind_of(ret, "NSString") {
                    ret = self.maybe_guest_string_result(objc, mem, ret)?;
                } else {
                    self.host_objects.insert(ret);
                }
            }
            reply(ret)
        }

        pub fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
            self.latest_frame.take()
        }

        pub fn take_completed_blocks(&mut self) -> Vec<u64> {
            std::mem::take(&mut self.completed_block_queue)
        }
    }
}

/// Common interface between the Metal HLE backends. Implemented by the
/// native macOS Metal host, the portable Metal→GL(ES) host and the portable
/// Metal→Vulkan host so `HostMetal` can select any of them at runtime.
pub trait MetalBackend {
    fn resolve_class(&mut self, name: &str) -> Option<u64>;
    fn create_default_device(&mut self) -> u64;
    fn alloc_host_class(&mut self, class: u64, init: bool) -> Option<u64>;
    fn is_host_receiver(&self, receiver: u64) -> bool;
    fn system_framework_is_hosted(&self, path: &str) -> bool;
    fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)>;
    fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])>;
    fn set_direct_present(&mut self, on: bool);
    fn frame_texture(&self) -> Option<(usize, usize, u32)>;
    /// Whether the direct-present texture is top-down (Vulkan AHB) and must
    /// be flipped by the host present shader.
    fn frame_texture_flip_y(&self) -> bool {
        false
    }
    /// Objective-C autorelease pool hooks used by HLE `_objc_autoreleasePool*`
    /// calls so host Metal objects are not leaked when a pool drains.
    fn autorelease_pool_push(&mut self) {}
    fn autorelease_pool_pop(&mut self) {}
    unsafe fn try_dispatch(
        &mut self,
        objc: &mut Objc64Runtime,
        mem: &mut Mem64,
        receiver: u64,
        selector: &str,
        args: &[u64],
        vectors: &[[u64; 2]; 8],
        stack_sp: u64,
    ) -> Option<Result<MetalReply, String>>;
    fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)>;
    fn take_completed_blocks(&mut self) -> Vec<u64>;
}

#[cfg(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
))]
mod portable_dispatch {
    use super::*;

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    impl MetalBackend for super::imp::HostMetal {
        fn resolve_class(&mut self, name: &str) -> Option<u64> {
            super::imp::HostMetal::resolve_class(self, name)
        }
        fn create_default_device(&mut self) -> u64 {
            super::imp::HostMetal::create_default_device(self)
        }
        fn alloc_host_class(&mut self, class: u64, init: bool) -> Option<u64> {
            super::imp::HostMetal::alloc_host_class(self, class, init)
        }
        fn is_host_receiver(&self, receiver: u64) -> bool {
            super::imp::HostMetal::is_host_receiver(self, receiver)
        }
        fn system_framework_is_hosted(&self, path: &str) -> bool {
            super::imp::HostMetal::system_framework_is_hosted(self, path)
        }
        fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
            super::imp::HostMetal::frame_snapshot(self)
        }
        fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
            super::imp::HostMetal::frame_snapshot_ref(self)
        }
        fn set_direct_present(&mut self, on: bool) {
            super::imp::HostMetal::set_direct_present(self, on)
        }
        fn frame_texture(&self) -> Option<(usize, usize, u32)> {
            super::imp::HostMetal::frame_texture(self)
        }
        unsafe fn try_dispatch(
            &mut self,
            objc: &mut Objc64Runtime,
            mem: &mut Mem64,
            receiver: u64,
            selector: &str,
            args: &[u64],
            vectors: &[[u64; 2]; 8],
            stack_sp: u64,
        ) -> Option<Result<MetalReply, String>> {
            super::imp::HostMetal::try_dispatch(
                self, objc, mem, receiver, selector, args, vectors, stack_sp,
            )
        }
        fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
            super::imp::HostMetal::take_present(self)
        }
        fn take_completed_blocks(&mut self) -> Vec<u64> {
            super::imp::HostMetal::take_completed_blocks(self)
        }
    }

    impl MetalBackend for crate::arm64_metal_gles::HostMetal {
        fn resolve_class(&mut self, name: &str) -> Option<u64> {
            crate::arm64_metal_gles::HostMetal::resolve_class(self, name)
        }
        fn create_default_device(&mut self) -> u64 {
            crate::arm64_metal_gles::HostMetal::create_default_device(self)
        }
        fn alloc_host_class(&mut self, class: u64, init: bool) -> Option<u64> {
            crate::arm64_metal_gles::HostMetal::alloc_host_class(self, class, init)
        }
        fn is_host_receiver(&self, receiver: u64) -> bool {
            crate::arm64_metal_gles::HostMetal::is_host_receiver(self, receiver)
        }
        fn system_framework_is_hosted(&self, path: &str) -> bool {
            crate::arm64_metal_gles::HostMetal::system_framework_is_hosted(self, path)
        }
        fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
            crate::arm64_metal_gles::HostMetal::frame_snapshot(self)
        }
        fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
            crate::arm64_metal_gles::HostMetal::frame_snapshot_ref(self)
        }
        fn set_direct_present(&mut self, on: bool) {
            crate::arm64_metal_gles::HostMetal::set_direct_present(self, on)
        }
        fn frame_texture(&self) -> Option<(usize, usize, u32)> {
            crate::arm64_metal_gles::HostMetal::frame_texture(self)
        }
        unsafe fn try_dispatch(
            &mut self,
            objc: &mut Objc64Runtime,
            mem: &mut Mem64,
            receiver: u64,
            selector: &str,
            args: &[u64],
            vectors: &[[u64; 2]; 8],
            stack_sp: u64,
        ) -> Option<Result<MetalReply, String>> {
            crate::arm64_metal_gles::HostMetal::try_dispatch(
                self, objc, mem, receiver, selector, args, vectors, stack_sp,
            )
        }
        fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
            crate::arm64_metal_gles::HostMetal::take_present(self)
        }
        fn take_completed_blocks(&mut self) -> Vec<u64> {
            crate::arm64_metal_gles::HostMetal::take_completed_blocks(self)
        }
    }

    impl MetalBackend for crate::arm64_metal_vulkan::HostMetal {
        fn resolve_class(&mut self, name: &str) -> Option<u64> {
            crate::arm64_metal_vulkan::HostMetal::resolve_class(self, name)
        }
        fn create_default_device(&mut self) -> u64 {
            crate::arm64_metal_vulkan::HostMetal::create_default_device(self)
        }
        fn alloc_host_class(&mut self, class: u64, init: bool) -> Option<u64> {
            crate::arm64_metal_vulkan::HostMetal::alloc_host_class(self, class, init)
        }
        fn is_host_receiver(&self, receiver: u64) -> bool {
            crate::arm64_metal_vulkan::HostMetal::is_host_receiver(self, receiver)
        }
        fn system_framework_is_hosted(&self, path: &str) -> bool {
            crate::arm64_metal_vulkan::HostMetal::system_framework_is_hosted(self, path)
        }
        fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
            crate::arm64_metal_vulkan::HostMetal::frame_snapshot(self)
        }
        fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
            crate::arm64_metal_vulkan::HostMetal::frame_snapshot_ref(self)
        }
        fn set_direct_present(&mut self, on: bool) {
            crate::arm64_metal_vulkan::HostMetal::set_direct_present(self, on)
        }
        fn frame_texture(&self) -> Option<(usize, usize, u32)> {
            crate::arm64_metal_vulkan::HostMetal::frame_texture(self)
        }
        fn frame_texture_flip_y(&self) -> bool {
            crate::arm64_metal_vulkan::HostMetal::frame_texture_flip_y(self)
        }
        fn autorelease_pool_push(&mut self) {
            crate::arm64_metal_vulkan::HostMetal::autorelease_pool_push(self)
        }
        fn autorelease_pool_pop(&mut self) {
            crate::arm64_metal_vulkan::HostMetal::autorelease_pool_pop(self)
        }
        unsafe fn try_dispatch(
            &mut self,
            objc: &mut Objc64Runtime,
            mem: &mut Mem64,
            receiver: u64,
            selector: &str,
            args: &[u64],
            vectors: &[[u64; 2]; 8],
            stack_sp: u64,
        ) -> Option<Result<MetalReply, String>> {
            crate::arm64_metal_vulkan::HostMetal::try_dispatch(
                self, objc, mem, receiver, selector, args, vectors, stack_sp,
            )
        }
        fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
            crate::arm64_metal_vulkan::HostMetal::take_present(self)
        }
        fn take_completed_blocks(&mut self) -> Vec<u64> {
            crate::arm64_metal_vulkan::HostMetal::take_completed_blocks(self)
        }
    }

    fn backend_choice() -> &'static str {
        match std::env::var("POMEHLE_ARM64_METAL_BACKEND")
            .ok()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "gles" | "gl" | "1" => "gles",
            "vulkan" | "vk" => "vulkan",
            "metal" | "native" => "metal",
            _ => {
                if cfg!(target_os = "android") {
                    "gles"
                } else {
                    "metal"
                }
            }
        }
    }

    pub struct HostMetal {
        backend: Box<dyn MetalBackend>,
        kind: &'static str,
    }

    impl HostMetal {
        pub fn new() -> Self {
            let choice = backend_choice();
            let (backend, kind): (Box<dyn MetalBackend>, &'static str) = match choice {
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                "metal" => (Box::new(super::imp::HostMetal::new()), "native-metal"),
                "vulkan" => match crate::arm64_metal_vulkan::HostMetal::try_new() {
                    Ok(b) => (Box::new(b), "vulkan"),
                    Err(e) => {
                        log!(
                            "[arm64-metal] Vulkan backend unavailable ({e}); falling back to GLES"
                        );
                        (
                            Box::new(crate::arm64_metal_gles::HostMetal::new()),
                            "gles-fallback",
                        )
                    }
                },
                _ => (Box::new(crate::arm64_metal_gles::HostMetal::new()), "gles"),
            };
            log!("[arm64-metal] backend selected: {kind}");
            Self { backend, kind }
        }
        pub fn kind(&self) -> &'static str {
            self.kind
        }
        pub fn resolve_class(&mut self, name: &str) -> Option<u64> {
            self.backend.resolve_class(name)
        }
        pub fn create_default_device(&mut self) -> u64 {
            self.backend.create_default_device()
        }
        pub fn alloc_host_class(&mut self, class: u64, init: bool) -> Option<u64> {
            self.backend.alloc_host_class(class, init)
        }
        pub fn is_host_receiver(&self, receiver: u64) -> bool {
            self.backend.is_host_receiver(receiver)
        }
        pub fn system_framework_is_hosted(&self, path: &str) -> bool {
            self.backend.system_framework_is_hosted(path)
        }
        pub fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
            self.backend.frame_snapshot()
        }
        pub fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
            self.backend.frame_snapshot_ref()
        }
        pub fn set_direct_present(&mut self, on: bool) {
            self.backend.set_direct_present(on)
        }
        pub fn frame_texture(&self) -> Option<(usize, usize, u32)> {
            self.backend.frame_texture()
        }
        pub fn frame_texture_flip_y(&self) -> bool {
            self.backend.frame_texture_flip_y()
        }
        pub fn autorelease_pool_push(&mut self) {
            self.backend.autorelease_pool_push()
        }
        pub fn autorelease_pool_pop(&mut self) {
            self.backend.autorelease_pool_pop()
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
            self.backend
                .try_dispatch(objc, mem, receiver, selector, args, vectors, stack_sp)
        }
        pub fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
            self.backend.take_present()
        }
        pub fn take_completed_blocks(&mut self) -> Vec<u64> {
            self.backend.take_completed_blocks()
        }
    }

    /// True when any portable (non-native-Metal) backend is selected, so the
    /// window must load a GL context for direct present / shim glue.
    pub fn portable_selected() -> bool {
        matches!(backend_choice(), "gles" | "vulkan")
    }

    #[cfg(target_os = "android")]
    pub fn portable_backend_selected() -> bool {
        // Android always creates the GL context: it is used both by the GLES
        // backend and by the CPU-readback present path of the Vulkan backend.
        true
    }
}

#[cfg(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
))]
pub use portable_dispatch::portable_selected as portable_backend_selected;
#[cfg(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
))]
pub use portable_dispatch::HostMetal;
#[cfg(not(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
)))]
mod stub {
    use super::*;

    pub struct HostMetal;

    impl HostMetal {
        pub fn new() -> Self {
            Self
        }
        pub fn resolve_class(&mut self, _name: &str) -> Option<u64> {
            None
        }
        pub fn create_default_device(&mut self) -> u64 {
            0
        }
        pub fn alloc_host_class(&mut self, _class: u64, _init: bool) -> Option<u64> {
            None
        }
        pub fn is_host_receiver(&self, _receiver: u64) -> bool {
            false
        }
        pub fn system_framework_is_hosted(&self, _path: &str) -> bool {
            false
        }
        pub fn frame_snapshot(&self) -> Option<(usize, usize, Vec<u8>)> {
            None
        }
        pub fn frame_snapshot_ref(&self) -> Option<(usize, usize, &[u8])> {
            None
        }
        pub fn set_direct_present(&mut self, _on: bool) {}
        pub fn frame_texture(&self) -> Option<(usize, usize, u32)> {
            None
        }
        pub fn frame_texture_flip_y(&self) -> bool {
            false
        }
        pub unsafe fn try_dispatch(
            &mut self,
            _objc: &mut Objc64Runtime,
            _mem: &mut Mem64,
            _receiver: u64,
            _selector: &str,
            _args: &[u64],
            _vectors: &[[u64; 2]; 8],
            _stack_sp: u64,
        ) -> Option<Result<MetalReply, String>> {
            None
        }
        pub fn take_present(&mut self) -> Option<(usize, usize, Vec<u8>)> {
            None
        }
        pub fn take_completed_blocks(&mut self) -> Vec<u64> {
            Vec::new()
        }
    }
}

#[cfg(not(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
)))]
pub use stub::HostMetal;

#[cfg(not(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
)))]
pub fn portable_backend_selected() -> bool {
    false
}
