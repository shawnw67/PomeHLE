// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use PomeHLE_gl_bindings::gles30 as es;

use super::stack_arg;

/// The caller owns a current ES3 context with guest addresses mapped 1:1.
pub(super) unsafe fn dispatch(
    name: &str,
    args: &[u64],
    floats: &[f32],
    stack: &[u64],
) -> Option<u64> {
    if args.len() < 8 || floats.len() < 8 {
        return None;
    }
    let _unpack = match name {
        "glTexImage3D" => ImageUnpack::adjust(args[4] as i32, args[5] as i32),
        "glTexSubImage3D" => ImageUnpack::adjust(args[6] as i32, args[7] as i32),
        _ => None,
    };
    Some(include!(concat!(env!("OUT_DIR"), "/gles_dispatch.rs")))
}

// iPhone ES3 uses IMAGE_HEIGHT to locate the first image, then
// advances by the upload height. Fold the initial skip into rows so the
// driver still handles row pitch, alignment, client addresses and PBOs.
struct ImageUnpack {
    image_height: i32,
    skip_images: i32,
    skip_rows: i32,
}

impl ImageUnpack {
    fn first_row(image_height: i32, skip_images: i32, skip_rows: i32, height: i32) -> Option<i32> {
        // Never widen the caller's source span. Zero is the GL default.
        if image_height <= height {
            return None;
        }
        skip_images
            .checked_mul(image_height)?
            .checked_add(skip_rows)
    }

    unsafe fn adjust(height: i32, depth: i32) -> Option<Self> {
        if height <= 0 || depth <= 1 {
            return None;
        }
        let mut image_height = 0;
        es::GetIntegerv(es::UNPACK_IMAGE_HEIGHT, &mut image_height);
        if image_height <= height {
            return None;
        }
        let (mut skip_images, mut skip_rows) = (0, 0);
        es::GetIntegerv(es::UNPACK_SKIP_IMAGES, &mut skip_images);
        es::GetIntegerv(es::UNPACK_SKIP_ROWS, &mut skip_rows);
        let start = Self::first_row(image_height, skip_images, skip_rows, height)?;
        es::PixelStorei(es::UNPACK_IMAGE_HEIGHT, 0);
        if skip_images != 0 {
            es::PixelStorei(es::UNPACK_SKIP_IMAGES, 0);
            es::PixelStorei(es::UNPACK_SKIP_ROWS, start);
        }
        Some(Self {
            image_height,
            skip_images,
            skip_rows,
        })
    }
}

impl Drop for ImageUnpack {
    fn drop(&mut self) {
        unsafe {
            es::PixelStorei(es::UNPACK_IMAGE_HEIGHT, self.image_height);
            if self.skip_images != 0 {
                es::PixelStorei(es::UNPACK_SKIP_IMAGES, self.skip_images);
                es::PixelStorei(es::UNPACK_SKIP_ROWS, self.skip_rows);
            }
        }
    }
}

#[test]
fn padded_image_keeps_first_row_without_growing_the_read_span() {
    let row = ImageUnpack::first_row;
    assert_eq!(row(0, 1, 0, 2), None);
    assert_eq!(row(1, 1, 0, 2), None);
    assert_eq!(row(2, 1, 0, 2), None);
    assert_eq!(row(4, 0, 3, 2), Some(3));
    assert_eq!(row(4, 2, 3, 2), Some(11));
    assert_eq!(row(i32::MAX, 2, 0, 2), None);
    assert_eq!(row(i32::MAX, 1, 1, 2), None);
}

pub(super) unsafe fn draw_info(name: &str, args: &[u64]) -> String {
    let (mut fb, mut prog, mut abo, mut ebo, mut tex) = (0, 0, 0, 0, 0);
    es::GetIntegerv(es::FRAMEBUFFER_BINDING, &mut fb);
    es::GetIntegerv(es::CURRENT_PROGRAM, &mut prog);
    es::GetIntegerv(es::ARRAY_BUFFER_BINDING, &mut abo);
    es::GetIntegerv(es::ELEMENT_ARRAY_BUFFER_BINDING, &mut ebo);
    es::GetIntegerv(es::TEXTURE_BINDING_2D, &mut tex);
    let mut act = 0;
    es::GetIntegerv(0x84e0, &mut act); // ACTIVE_TEXTURE
    es::ActiveTexture(es::TEXTURE0);
    let mut tex0 = 0;
    es::GetIntegerv(es::TEXTURE_BINDING_2D, &mut tex0);
    es::ActiveTexture(act as u32);
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    format!(
        "{name}({:#x},{:#x},{:#x},{:#x}) fb={fb} pr={prog} abo={abo} ebo={ebo} tex={tex} tex0={tex0} act={}",
        a(0), a(1), a(2), a(3),
        act - es::TEXTURE0 as i32
    )
}

pub(super) unsafe fn compile_status(shader: u32) -> (bool, String) {
    let mut status = 0;
    es::GetShaderiv(shader, es::COMPILE_STATUS, &mut status);
    if status != 0 {
        return (true, String::new());
    }
    (false, shader_log(shader, false))
}

pub(super) unsafe fn link_status(program: u32) -> (bool, String) {
    let mut status = 0;
    es::GetProgramiv(program, es::LINK_STATUS, &mut status);
    if status != 0 {
        return (true, String::new());
    }
    (false, shader_log(program, true))
}

unsafe fn shader_log(obj: u32, program: bool) -> String {
    let mut len = 0;
    if program {
        es::GetProgramiv(obj, es::INFO_LOG_LENGTH, &mut len);
    } else {
        es::GetShaderiv(obj, es::INFO_LOG_LENGTH, &mut len);
    }
    let size = len.clamp(64, 16384) as usize;
    let mut buf = vec![0u8; size];
    let mut written = 0;
    if program {
        es::GetProgramInfoLog(obj, size as i32, &mut written, buf.as_mut_ptr().cast());
    } else {
        es::GetShaderInfoLog(obj, size as i32, &mut written, buf.as_mut_ptr().cast());
    }
    let n = (written.max(0) as usize).min(size);
    String::from_utf8_lossy(&buf[..n]).trim().to_owned()
}

unsafe fn read_bound_range<T>(
    target: u32,
    offset: u64,
    len: usize,
    inspect: impl FnOnce(&[u8]) -> T,
) -> Option<T> {
    let mapped = es::MapBufferRange(target, offset as isize, len as isize, es::MAP_READ_BIT);
    if mapped.is_null() {
        return None;
    }
    let result = inspect(std::slice::from_raw_parts(mapped.cast::<u8>(), len));
    (es::UnmapBuffer(target) != 0).then_some(result)
}

pub(super) struct UnpackBuffer(u32);

impl UnpackBuffer {
    pub(super) unsafe fn current() -> Self {
        let mut buffer = 0;
        es::GetIntegerv(es::PIXEL_UNPACK_BUFFER_BINDING, &mut buffer);
        Self(buffer as u32)
    }

    pub(super) fn bound(&self) -> bool {
        self.0 != 0
    }

    pub(super) unsafe fn convert<T>(
        &self,
        offset: u64,
        len: usize,
        convert: impl FnOnce(&[u8]) -> T,
    ) -> Option<T> {
        debug_assert!(self.bound());
        read_bound_range(es::PIXEL_UNPACK_BUFFER, offset, len, convert)
    }

    pub(super) unsafe fn with_client<T>(&self, upload: impl FnOnce() -> T) -> T {
        if !self.bound() {
            return upload();
        }
        es::BindBuffer(es::PIXEL_UNPACK_BUFFER, 0);
        let result = upload();
        es::BindBuffer(es::PIXEL_UNPACK_BUFFER, self.0);
        result
    }
}

/// A decoded CPU image is tightly packed, independent of guest unpack state.
pub(super) unsafe fn upload_rgba(args: &[u64], rgba: &[u32]) {
    let keys = [
        es::UNPACK_ALIGNMENT,
        es::UNPACK_ROW_LENGTH,
        es::UNPACK_SKIP_ROWS,
        es::UNPACK_SKIP_PIXELS,
    ];
    let mut saved = [0; 4];
    for (i, key) in keys.iter().enumerate() {
        es::GetIntegerv(*key, &mut saved[i]);
        es::PixelStorei(*key, if i == 0 { 4 } else { 0 });
    }
    es::TexImage2D(
        args[0] as u32,
        args[1] as i32,
        es::RGBA as i32,
        args[3] as i32,
        args[4] as i32,
        args[5] as i32,
        es::RGBA,
        es::UNSIGNED_BYTE,
        rgba.as_ptr().cast(),
    );
    for (key, value) in keys.into_iter().zip(saved) {
        es::PixelStorei(key, value);
    }
}

#[derive(Default)]
pub(super) struct Drawable {
    read_fb: u32,
    snapshot: Snapshot,
    staged: bool,
    pub(super) native_bgra: Option<bool>,
    size: (i32, i32),
    video_fb: u32,
    video_tex: u32,
    video_size: (u32, u32),
    video_gen: u64,
}

// Reused for asynchronous presentation only. The producer owns both GL
// objects. The reader can attach the renderbuffer to its own private FBO.
// Their lifetime is bounded by the owning EGL context / share group.
#[derive(Default)]
struct Snapshot {
    fb: u32,
    rb: u32,
    size: (i32, i32),
    ready: usize,
    consumed: usize,
}

impl Snapshot {
    unsafe fn signal(slot: &mut usize) {
        if *slot != 0 {
            es::DeleteSync(*slot as _);
        }
        *slot = es::FenceSync(es::SYNC_GPU_COMMANDS_COMPLETE, 0) as usize;
        if *slot != 0 {
            es::Flush();
        } else {
            // Do not hand off unsynchronized storage if a fence cannot be allocated.
            es::Finish();
        }
    }

    unsafe fn wait(slot: &mut usize) {
        let sync = std::mem::take(slot);
        if sync != 0 {
            es::WaitSync(sync as _, 0, u64::MAX);
            es::DeleteSync(sync as _);
        }
    }

    unsafe fn copy(&mut self, source: u32, (w, h): (i32, i32)) -> bool {
        Self::wait(&mut self.consumed);
        if self.fb == 0 {
            es::GenFramebuffers(1, &mut self.fb);
        }
        if self.rb == 0 {
            es::GenRenderbuffers(1, &mut self.rb);
        }
        if self.fb == 0 || self.rb == 0 {
            return false;
        }
        let draw = integer(es::DRAW_FRAMEBUFFER_BINDING);
        es::BindFramebuffer(es::DRAW_FRAMEBUFFER, self.fb);
        if self.size != (w, h) {
            let rb = integer(es::RENDERBUFFER_BINDING);
            es::BindRenderbuffer(es::RENDERBUFFER, self.rb);
            es::RenderbufferStorage(es::RENDERBUFFER, es::RGBA8, w, h);
            let allocated = Drawable::bound_size() == (w, h);
            es::BindRenderbuffer(es::RENDERBUFFER, rb as u32);
            es::FramebufferRenderbuffer(
                es::DRAW_FRAMEBUFFER,
                es::COLOR_ATTACHMENT0,
                es::RENDERBUFFER,
                self.rb,
            );
            if !allocated
                || es::CheckFramebufferStatus(es::DRAW_FRAMEBUFFER) != es::FRAMEBUFFER_COMPLETE
            {
                es::BindFramebuffer(es::DRAW_FRAMEBUFFER, draw as u32);
                return false;
            }
            self.size = (w, h);
        }
        let read = integer(es::READ_FRAMEBUFFER_BINDING);
        es::BindFramebuffer(es::READ_FRAMEBUFFER, source);
        let scissor = es::IsEnabled(es::SCISSOR_TEST) != 0;
        if scissor {
            es::Disable(es::SCISSOR_TEST);
        }
        es::BlitFramebuffer(0, 0, w, h, 0, 0, w, h, es::COLOR_BUFFER_BIT, es::NEAREST);
        if scissor {
            es::Enable(es::SCISSOR_TEST);
        }
        es::BindFramebuffer(es::READ_FRAMEBUFFER, read as u32);
        es::BindFramebuffer(es::DRAW_FRAMEBUFFER, draw as u32);
        Self::signal(&mut self.ready);
        true
    }
}

impl Drawable {
    unsafe fn supports_ext_bgra() -> bool {
        let mut count = 0;
        es::GetIntegerv(es::NUM_EXTENSIONS, &mut count);
        (0..count).any(|i| {
            let ptr = es::GetStringi(es::EXTENSIONS, i as u32);
            !ptr.is_null()
                && std::ffi::CStr::from_ptr(ptr.cast()) == c"GL_EXT_texture_format_BGRA8888"
        })
    }

    pub(super) unsafe fn bgra_upload(
        &mut self,
        name: &str,
        args: &[u64],
        floats: &[f32],
        stack: &[u64],
        mem: &super::Mem64,
    ) -> Result<u64, String> {
        use crate::gles::pixel_transfer::{Direction, Transfer};
        let sub = name == "glTexSubImage2D";
        let mut regs = [0; 8];
        regs.copy_from_slice(&args[..8]);
        let mut ptr = *stack.first().ok_or("missing BGRA pointer")?;
        let converted;
        if *self
            .native_bgra
            .get_or_insert_with(|| Self::supports_ext_bgra())
        {
            // EXT drivers require BGRA/BGRA even when Apple's upload uses RGBA/BGRA.
            // Leave both client pointers and unpack buffer offsets untouched.
            if !sub {
                regs[2] = super::GL_BGRA_EXT as u64;
            }
        } else {
            let state = Transfer::client(Direction::Unpack2D, true, |key| {
                let mut value = 0;
                es::GetIntegerv(key, &mut value);
                value
            });
            let pbo = UnpackBuffer::current();
            let i = if sub { 4 } else { 3 };
            let (w, h) = (args[i] as i32, args[i + 1] as i32);
            if w > 0 && h > 0 && (ptr != 0 || pbo.bound()) {
                converted = if pbo.bound() {
                    let layout = state
                        .layout(w, h, 1, super::GL_BGRA_EXT, es::UNSIGNED_BYTE)
                        .ok_or("invalid BGRA layout")?;
                    let Some(data) =
                        pbo.convert(ptr, layout.len, |bytes| layout.bgra_to_rgba(bytes))
                    else {
                        return Ok(0);
                    };
                    data.ok_or("could not convert BGRA unpack buffer")?
                } else {
                    super::convert_bgra(mem, state, ptr, w, h)?
                };
                ptr = converted.as_ptr() as u64;
            }
            if !sub && regs[2] as u32 == super::GL_BGRA_EXT {
                regs[2] = es::RGBA as u64;
            }
            regs[6] = es::RGBA as u64;
            return pbo
                .with_client(|| dispatch(name, &regs, floats, &[ptr]))
                .ok_or_else(|| format!("invalid {name} arguments"));
        }
        dispatch(name, &regs, floats, &[ptr]).ok_or_else(|| format!("invalid {name} arguments"))
    }

    unsafe fn bound_size() -> (i32, i32) {
        let (mut w, mut h) = (0, 0);
        es::GetRenderbufferParameteriv(es::RENDERBUFFER, es::RENDERBUFFER_WIDTH, &mut w);
        es::GetRenderbufferParameteriv(es::RENDERBUFFER, es::RENDERBUFFER_HEIGHT, &mut h);
        (w, h)
    }

    pub(super) unsafe fn allocate(&mut self, w: i32, h: i32) -> bool {
        let mut rb = 0;
        es::GetIntegerv(es::RENDERBUFFER_BINDING, &mut rb);
        if rb == 0 || w <= 0 || h <= 0 {
            return false;
        }
        es::RenderbufferStorage(es::RENDERBUFFER, es::RGBA8, w, h);
        Self::bound_size() == (w, h)
    }

    // Capture the renderbuffer bound at presentRenderbuffer:, independently
    // of allocation order or subsequent guest framebuffer bindings.
    pub(super) unsafe fn select_presented(&mut self, worker: bool) -> bool {
        let mut rb = 0;
        es::GetIntegerv(es::RENDERBUFFER_BINDING, &mut rb);
        if rb == 0 {
            return false;
        }
        let (w, h) = Self::bound_size();
        if w <= 0 || h <= 0 {
            return false;
        }
        if !self.attach(rb as u32, (w, h)) {
            return false;
        }
        self.staged = false;
        !worker || self.stage()
    }

    pub(super) unsafe fn stage(&mut self) -> bool {
        if !self.staged {
            self.staged = self.snapshot.copy(self.read_fb, self.size);
        }
        self.staged
    }

    pub(super) fn staged(&self) -> bool {
        self.staged
    }

    pub(super) unsafe fn present_shared(
        &mut self,
        reader: &mut Self,
        viewport: (i32, i32, i32, i32),
    ) -> bool {
        if !self.staged {
            return false;
        }
        Snapshot::wait(&mut self.snapshot.ready);
        // A resize, resume or context switch may have changed the reader.
        Snapshot::wait(&mut self.snapshot.consumed);
        if !reader.attach(self.snapshot.rb, self.size) {
            return false;
        }
        let shown = reader.present(viewport);
        Snapshot::signal(&mut self.snapshot.consumed);
        shown
    }

    fn source(&self) -> u32 {
        if self.staged {
            self.snapshot.fb
        } else {
            self.read_fb
        }
    }

    unsafe fn attach(&mut self, rb: u32, size: (i32, i32)) -> bool {
        let mut prev = 0;
        es::GetIntegerv(es::READ_FRAMEBUFFER_BINDING, &mut prev);
        if self.read_fb == 0 {
            es::GenFramebuffers(1, &mut self.read_fb);
        }
        if self.read_fb == 0 {
            return false;
        }
        es::BindFramebuffer(es::READ_FRAMEBUFFER, self.read_fb);
        es::FramebufferRenderbuffer(
            es::READ_FRAMEBUFFER,
            es::COLOR_ATTACHMENT0,
            es::RENDERBUFFER,
            rb,
        );
        let ok = es::CheckFramebufferStatus(es::READ_FRAMEBUFFER) == es::FRAMEBUFFER_COMPLETE;
        es::BindFramebuffer(es::READ_FRAMEBUFFER, prev as u32);
        if ok {
            self.size = size;
        }
        ok
    }

    pub(super) unsafe fn trace_summary(&self) -> String {
        let mut read = 0;
        es::GetIntegerv(es::READ_FRAMEBUFFER_BINDING, &mut read);
        if self.read_fb == 0
            || integer(es::PIXEL_PACK_BUFFER_BINDING) != 0
            || integer(es::PACK_SKIP_ROWS) != 0
            || integer(es::PACK_SKIP_PIXELS) != 0
        {
            // A diagnostic pixel is a four-byte client buffer, never a PBO
            // offset or a subrectangle in guest pack storage.
            return String::new();
        }
        es::BindFramebuffer(es::READ_FRAMEBUFFER, self.source());
        let (sw, sh) = self.size;
        let mut samples = Vec::new();
        for (fx, fy) in [
            (0.5, 0.5),
            (0.25, 0.25),
            (0.75, 0.25),
            (0.25, 0.75),
            (0.75, 0.75),
        ] {
            let mut px = [0u8; 4];
            let x = ((sw as f32) * fx) as i32;
            let y = ((sh as f32) * fy) as i32;
            es::ReadPixels(
                x,
                y,
                1,
                1,
                es::RGBA,
                es::UNSIGNED_BYTE,
                px.as_mut_ptr() as *mut _,
            );
            samples.push(format!("{:02x}{:02x}{:02x}", px[0], px[1], px[2]));
        }
        es::BindFramebuffer(es::READ_FRAMEBUFFER, read as u32);
        let mut host_fb = 0;
        let mut prog = 0;
        es::GetIntegerv(es::FRAMEBUFFER_BINDING, &mut host_fb);
        es::GetIntegerv(es::CURRENT_PROGRAM, &mut prog);
        format!(
            "present_px=[{}] host_fbo={host_fb} cur_prog={prog} size={sw}x{sh}",
            samples.join(",")
        )
    }

    pub(super) unsafe fn present(&self, (x, y, w, h): (i32, i32, i32, i32)) -> bool {
        let (sw, sh) = self.size;
        if sw == 0 || sh == 0 || w <= 0 || h <= 0 {
            return false;
        }
        let (mut read, mut draw) = (0, 0);
        es::GetIntegerv(es::READ_FRAMEBUFFER_BINDING, &mut read);
        es::GetIntegerv(es::DRAW_FRAMEBUFFER_BINDING, &mut draw);
        let scissor = es::IsEnabled(es::SCISSOR_TEST) != 0;
        if scissor {
            es::Disable(es::SCISSOR_TEST);
        }
        es::BindFramebuffer(es::READ_FRAMEBUFFER, self.source());
        es::BindFramebuffer(es::DRAW_FRAMEBUFFER, 0);
        let mut mask = [0; 4];
        es::GetBooleanv(es::COLOR_WRITEMASK, mask.as_mut_ptr());
        es::ColorMask(1, 1, 1, 1);
        es::ClearBufferfv(es::COLOR, 0, [0.0, 0.0, 0.0, 1.0].as_ptr());
        es::ColorMask(mask[0], mask[1], mask[2], mask[3]);
        es::BlitFramebuffer(
            0,
            0,
            sw,
            sh,
            x,
            y,
            x + w,
            y + h,
            es::COLOR_BUFFER_BIT,
            es::LINEAR,
        );
        es::BindFramebuffer(es::READ_FRAMEBUFFER, read as u32);
        es::BindFramebuffer(es::DRAW_FRAMEBUFFER, draw as u32);
        if scissor {
            es::Enable(es::SCISSOR_TEST);
        }
        true
    }

    pub(super) unsafe fn present_rgba(
        &mut self,
        viewport: (i32, i32, i32, i32),
        pixels: &[u8],
        w: u32,
        h: u32,
        generation: u64,
    ) {
        if w == 0 || h == 0 || pixels.len() < (w as usize) * (h as usize) * 4 {
            return;
        }
        let (mut read, mut draw, mut prev_tex) = (0, 0, 0);
        es::GetIntegerv(es::READ_FRAMEBUFFER_BINDING, &mut read);
        es::GetIntegerv(es::DRAW_FRAMEBUFFER_BINDING, &mut draw);
        es::GetIntegerv(es::TEXTURE_BINDING_2D, &mut prev_tex);
        let scissor = es::IsEnabled(es::SCISSOR_TEST) != 0;
        let mut mask = [0; 4];
        es::GetBooleanv(es::COLOR_WRITEMASK, mask.as_mut_ptr());

        if self.video_tex == 0 {
            es::GenTextures(1, &mut self.video_tex);
        }
        if self.video_fb == 0 {
            es::GenFramebuffers(1, &mut self.video_fb);
        }
        if self.video_tex == 0 || self.video_fb == 0 {
            return;
        }

        if generation != self.video_gen || self.video_size != (w, h) {
            let mut prev_pbo = 0;
            es::GetIntegerv(es::PIXEL_UNPACK_BUFFER_BINDING, &mut prev_pbo);
            if prev_pbo != 0 {
                es::BindBuffer(es::PIXEL_UNPACK_BUFFER, 0);
            }
            let keys = [
                es::UNPACK_ALIGNMENT,
                es::UNPACK_ROW_LENGTH,
                es::UNPACK_SKIP_ROWS,
                es::UNPACK_SKIP_PIXELS,
            ];
            let mut saved_unpack = [0; 4];
            for (i, key) in keys.iter().enumerate() {
                es::GetIntegerv(*key, &mut saved_unpack[i]);
                es::PixelStorei(*key, if i == 0 { 4 } else { 0 });
            }
            es::BindTexture(es::TEXTURE_2D, self.video_tex);
            if self.video_size != (w, h) {
                es::TexParameteri(es::TEXTURE_2D, es::TEXTURE_MIN_FILTER, es::LINEAR as i32);
                es::TexParameteri(es::TEXTURE_2D, es::TEXTURE_MAG_FILTER, es::LINEAR as i32);
                es::TexParameteri(es::TEXTURE_2D, es::TEXTURE_WRAP_S, es::CLAMP_TO_EDGE as i32);
                es::TexParameteri(es::TEXTURE_2D, es::TEXTURE_WRAP_T, es::CLAMP_TO_EDGE as i32);
                es::TexImage2D(
                    es::TEXTURE_2D,
                    0,
                    es::RGBA8 as i32,
                    w as i32,
                    h as i32,
                    0,
                    es::RGBA,
                    es::UNSIGNED_BYTE,
                    pixels.as_ptr().cast(),
                );
                es::BindFramebuffer(es::READ_FRAMEBUFFER, self.video_fb);
                es::FramebufferTexture2D(
                    es::READ_FRAMEBUFFER,
                    es::COLOR_ATTACHMENT0,
                    es::TEXTURE_2D,
                    self.video_tex,
                    0,
                );
                self.video_size = (w, h);
            } else {
                es::TexSubImage2D(
                    es::TEXTURE_2D,
                    0,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    es::RGBA,
                    es::UNSIGNED_BYTE,
                    pixels.as_ptr().cast(),
                );
            }
            self.video_gen = generation;
            for (key, value) in keys.into_iter().zip(saved_unpack) {
                es::PixelStorei(key, value);
            }
            if prev_pbo != 0 {
                es::BindBuffer(es::PIXEL_UNPACK_BUFFER, prev_pbo as u32);
            }
            es::BindTexture(es::TEXTURE_2D, prev_tex as u32);
        }

        if scissor {
            es::Disable(es::SCISSOR_TEST);
        }
        es::BindFramebuffer(es::READ_FRAMEBUFFER, self.video_fb);
        es::BindFramebuffer(es::DRAW_FRAMEBUFFER, 0);
        es::ColorMask(1, 1, 1, 1);
        es::ClearBufferfv(es::COLOR, 0, [0.0, 0.0, 0.0, 1.0].as_ptr());

        let (dx, dy, dw, dh) = super::aspect_fit_viewport(viewport, w, h);
        // Flip Y: MovieDecoder outputs top-down RGBA while GLES framebuffers are bottom-up.
        es::BlitFramebuffer(
            0,
            h as i32,
            w as i32,
            0,
            dx,
            dy,
            dx + dw,
            dy + dh,
            es::COLOR_BUFFER_BIT,
            es::LINEAR,
        );

        es::ColorMask(mask[0], mask[1], mask[2], mask[3]);
        es::BindFramebuffer(es::READ_FRAMEBUFFER, read as u32);
        es::BindFramebuffer(es::DRAW_FRAMEBUFFER, draw as u32);
        if scissor {
            es::Enable(es::SCISSOR_TEST);
        }
    }
}

#[test]
fn darwin_packed_gles_arguments() {
    // glBlitFramebuffer: mask and filter share a single stack slot.
    let words = [0x2601_00004000, 0x6_abcdef01];
    assert_eq!(stack_arg(&words, 0, 4), Some(0x4000));
    assert_eq!(stack_arg(&words, 4, 4), Some(0x2601));
    assert_eq!(stack_arg(&words, 8, 8), Some(0x6_abcdef01));
    assert_eq!(stack_arg(&words, 16, 8), None);
    assert_eq!(stack_arg(&words, 4, 8), None);
}

// GLES accepts client arrays on the default VAO. With the native 1:1 address
// space, let GL own every attribute, including validation, errors and queries.
// Keep only a conservative list of indices that may need bounds checks, never
// a second copy of the pointer, VAO or vertex format.
#[derive(Default)]
pub(super) struct ClientArrays {
    candidates: Vec<u32>,
}

unsafe fn integer(key: u32) -> i32 {
    let mut value = 0;
    es::GetIntegerv(key, &mut value);
    value
}

unsafe fn attribute(index: u32, key: u32) -> i32 {
    let mut value = 0;
    es::GetVertexAttribiv(index, key, &mut value);
    value
}

impl ClientArrays {
    pub(super) unsafe fn note_pointer(&mut self, index: u32) {
        if !self.candidates.contains(&index)
            && integer(es::ARRAY_BUFFER_BINDING) == 0
            && index < integer(es::MAX_VERTEX_ATTRIBS) as u32
        {
            self.candidates.push(index);
        }
    }

    /// False means GL already rejected the buffer access and the guest
    /// must be able to query its error instead of losing the whole session.
    pub(super) unsafe fn check_draw(
        &self,
        mem: &super::Mem64,
        name: &str,
        args: &[u64],
    ) -> Result<bool, String> {
        let instances = match name {
            "glDrawArraysInstanced" => args[3] as i32,
            "glDrawElementsInstanced" => args[4] as i32,
            _ => 1,
        };
        if instances <= 0 {
            return Ok(true);
        }
        let mut clients = self
            .candidates
            .iter()
            .copied()
            .filter(|&index| {
                attribute(index, es::VERTEX_ATTRIB_ARRAY_ENABLED) != 0
                    && attribute(index, es::VERTEX_ATTRIB_ARRAY_BUFFER_BINDING) == 0
            })
            .peekable();
        let (first, last) = match vertex_range(mem, name, args, clients.peek().is_some())? {
            VertexRange::DriverRejected => return Ok(false),
            VertexRange::NoClientVertices => return Ok(true),
            VertexRange::Bounds(first, last) => (first, last),
        };
        for index in clients {
            let divisor = attribute(index, es::VERTEX_ATTRIB_ARRAY_DIVISOR) as u32;
            let (first, last) = if divisor == 0 {
                (first, last)
            } else {
                (0, (instances as u32 - 1) / divisor)
            };
            let mut ptr = std::ptr::null_mut();
            es::GetVertexAttribPointerv(index, es::VERTEX_ATTRIB_ARRAY_POINTER, &raw mut ptr);
            let size = attribute(index, es::VERTEX_ATTRIB_ARRAY_SIZE) as u32;
            const GL_HALF_FLOAT_OES: u32 = 0x8d61;
            let packed = match attribute(index, es::VERTEX_ATTRIB_ARRAY_TYPE) as u32 {
                es::BYTE | es::UNSIGNED_BYTE => size,
                es::SHORT | es::UNSIGNED_SHORT | es::HALF_FLOAT | GL_HALF_FLOAT_OES => size * 2,
                es::INT_2_10_10_10_REV | es::UNSIGNED_INT_2_10_10_10_REV => 4,
                _ => size * 4,
            };
            let stride = attribute(index, es::VERTEX_ATTRIB_ARRAY_STRIDE) as u32;
            let stride = u64::from(if stride == 0 { packed } else { stride });
            let len = u64::from(last - first) * stride + u64::from(packed);
            if !(ptr as u64)
                .checked_add(u64::from(first) * stride)
                .is_some_and(|p| mem.is_native() && mem.native_contains(p, len as usize))
            {
                return Err(format!(
                    "unmapped {name} attribute {index}, vertices {first}..={last}"
                ));
            }
        }
        Ok(true)
    }
}

enum VertexRange {
    NoClientVertices,
    Bounds(u32, u32),
    DriverRejected,
}

// Validate client indices even when all attributes live in buffers.
// Only scan the indices or map an EBO when CPU vertex data depends on them.
unsafe fn vertex_range(
    mem: &super::Mem64,
    name: &str,
    args: &[u64],
    has_client_vertices: bool,
) -> Result<VertexRange, String> {
    use VertexRange::*;
    if matches!(name, "glDrawArrays" | "glDrawArraysInstanced") {
        let first = args[1] as i32;
        let count = args[2] as i32;
        return Ok(if has_client_vertices && first >= 0 && count > 0 {
            Bounds(first as u32, first as u32 + count as u32 - 1)
        } else {
            NoClientVertices
        });
    }
    let base = if name == "glDrawRangeElements" { 3 } else { 1 };
    let count = args[base] as i32;
    if count <= 0 {
        return Ok(NoClientVertices);
    }
    let size = match args[base + 1] as u32 {
        es::UNSIGNED_BYTE => 1,
        es::UNSIGNED_SHORT => 2,
        es::UNSIGNED_INT => 4,
        _ => return Ok(NoClientVertices),
    };
    let ptr = args[base + 2];
    let len = count as usize * size;
    let client_indices = integer(es::ELEMENT_ARRAY_BUFFER_BINDING) == 0;
    if client_indices && !(mem.is_native() && mem.native_contains(ptr, len)) {
        return Err(format!("unmapped {name} indices at {ptr:#x} ({len} bytes)"));
    }
    if !has_client_vertices {
        return Ok(NoClientVertices);
    }
    let restart = es::IsEnabled(es::PRIMITIVE_RESTART_FIXED_INDEX) != 0;
    let scan = |bytes: &[u8]| match index_range(bytes, size, restart) {
        Some((lo, hi)) => Bounds(lo, hi),
        None => NoClientVertices,
    };
    if client_indices {
        let bytes = mem
            .native_slice(ptr, len)
            .ok_or("unmapped client indices")?;
        Ok(scan(bytes))
    } else {
        Ok(read_bound_range(es::ELEMENT_ARRAY_BUFFER, ptr, len, scan).unwrap_or(DriverRejected))
    }
}

fn index_range(bytes: &[u8], size: usize, restart: bool) -> Option<(u32, u32)> {
    let marker = u32::MAX >> (32 - size * 8);
    let (mut first, mut last) = (u32::MAX, 0);
    for chunk in bytes.chunks_exact(size) {
        let value = match chunk {
            [a] => u32::from(*a),
            [a, b] => u16::from_le_bytes([*a, *b]) as u32,
            [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]),
            _ => unreachable!(),
        };
        if !restart || value != marker {
            first = first.min(value);
            last = last.max(value);
        }
    }
    (first <= last).then_some((first, last))
}

#[test]
fn index_range_respects_restart_and_unsigned_elements() {
    assert_eq!(index_range(&[255, 4, 3], 1, true), Some((3, 4)));
    assert_eq!(index_range(&[255, 255], 2, true), None);
    assert_eq!(index_range(&[2, 1, 3, 0], 2, false), Some((3, 258)));
    assert_eq!(index_range(&[255; 4], 4, false), Some((u32::MAX, u32::MAX)));
    assert_eq!(index_range(&[255; 4], 4, true), None);
}
