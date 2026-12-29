// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_transfer() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);

        // Model eight integer registers. Additional arguments use the Darwin
        // packed stack layout, including adjacent 32-bit format/type enums.
        macro_rules! call {
            ($id:ident, [$($arg:expr),*] $(; $($word:expr),+ )?) => {{
                let args: &[u64] = &[$($arg as u64),*];
                let mut regs = [0;8];
                regs[..args.len()].copy_from_slice(args);
                let stack: &[u64]=&[$($($word as u64),+)?];
                gles.handle(stringify!($id), &regs, &[0.;8], stack, &mut mem).unwrap()
            }};
        }
        macro_rules! report {
            ($tag:ident, $a:expr, $b:expr, $c:expr, $d:expr) => {{
                let [a, b, c, d] = [$a as u32, $b as u32, $c as u32, $d as u32];
                let err = call!(glGetError, []);
                println!(
                    "TRACE_IOS family=gles case=es3_transfer_{} value={a},{b},{c},{d},{err}",
                    stringify!($tag)
                );
            }};
        }
        macro_rules! pixel {
            ($tag:ident, $x:expr, $y:expr) => {{
                let mut p = [1u8, 0, 0, 0, 0, 2];
                call!(
                    glReadPixels,
                    [
                        $x,
                        $y,
                        1,
                        1,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        p.as_mut_ptr().add(1)
                    ]
                );
                report!($tag, p[1], p[2], p[3], p[4]);
                assert_eq!((p[0], p[5]), (1, 2));
            }};
        }
        macro_rules! layer {
            ($texture:expr,$z:expr) => {
                call!(
                    glFramebufferTextureLayer,
                    [gl::FRAMEBUFFER, gl::COLOR_ATTACHMENT0, $texture, 0, $z]
                )
            };
        }
        let (rd, wr) = (gl::COPY_READ_BUFFER, gl::COPY_WRITE_BUFFER);
        let (unpack, pack) = (gl::PIXEL_UNPACK_BUFFER, gl::PIXEL_PACK_BUFFER);
        let (array, volume) = (gl::TEXTURE_2D_ARRAY, gl::TEXTURE_3D);
        let rgba_byte = gl::RGBA as u64 | ((gl::UNSIGNED_BYTE as u64) << 32);
        let src = std::array::from_fn::<u8, 176, _>(|i| (11 + i) as u8);
        let blank = [0xccu8; 176];
        let mut buf = [0u32; 2];
        let mut textures = [0u32; 2];
        let mut fb = 0u32;
        let mut v = [0i32; 4];
        call!(glGenBuffers, [2, buf.as_mut_ptr()]);
        call!(glBindBuffer, [rd, buf[0]]);
        call!(glBufferData, [rd, src.len(), src.as_ptr(), gl::STATIC_DRAW]);
        call!(glBindBuffer, [wr, buf[1]]);
        call!(
            glBufferData,
            [wr, blank.len(), blank.as_ptr(), gl::DYNAMIC_COPY]
        );
        call!(glGetBufferParameteriv, [rd, gl::BUFFER_SIZE, &raw mut v[0]]);
        call!(
            glGetBufferParameteriv,
            [wr, gl::BUFFER_USAGE, &raw mut v[1]]
        );
        report!(
            setup,
            call!(glIsBuffer, [buf[0]]),
            call!(glIsBuffer, [buf[1]]),
            v[0],
            v[1]
        );
        call!(glCopyBufferSubData, [rd, wr, 8, 16, 32]);
        report!(copy, 0, 0, 0, 0);

        let out = call!(
            glMapBufferRange,
            [wr, 24, 16, gl::MAP_WRITE_BIT | gl::MAP_FLUSH_EXPLICIT_BIT]
        ) as *mut u8;
        assert!(!out.is_null());
        let mut queried = std::ptr::null_mut::<c_void>();
        call!(
            glGetBufferPointerv,
            [wr, gl::BUFFER_MAP_POINTER, &raw mut queried]
        );
        call!(
            glGetBufferParameteriv,
            [wr, gl::BUFFER_MAPPED, &raw mut v[0]]
        );
        call!(
            glGetBufferParameteriv,
            [wr, gl::BUFFER_ACCESS_FLAGS, &raw mut v[1]]
        );
        report!(
            mapped_info,
            !out.is_null(),
            queried == out.cast::<c_void>(),
            v[0],
            v[1]
        );
        let mut extent = [71i64, 0, 0, 83];
        call!(
            glGetBufferParameteri64v,
            [wr, gl::BUFFER_MAP_OFFSET, &raw mut extent[1]]
        );
        call!(
            glGetBufferParameteri64v,
            [wr, gl::BUFFER_MAP_LENGTH, &raw mut extent[2]]
        );
        report!(mapped_size, extent[0], extent[1], extent[2], extent[3]);
        for i in 0..16 {
            out.add(i).write((0x90 + i) as u8);
        }
        // Flush offsets are relative to the mapped range.
        call!(glFlushMappedBufferRange, [wr, 0, 8]);
        call!(glFlushMappedBufferRange, [wr, 8, 8]);
        report!(map_write, 0, 0, 0, 0);
        let ok = call!(glUnmapBuffer, [wr]);
        call!(
            glGetBufferPointerv,
            [wr, gl::BUFFER_MAP_POINTER, &raw mut queried]
        );
        call!(
            glGetBufferParameteriv,
            [wr, gl::BUFFER_MAPPED, &raw mut v[0]]
        );
        call!(
            glGetBufferParameteriv,
            [wr, gl::BUFFER_MAP_LENGTH, &raw mut v[1]]
        );
        report!(unmapped, ok, queried.is_null(), v[0], v[1]);
        let input = call!(glMapBufferRange, [wr, 12, 40, gl::MAP_READ_BIT]) as *const u8;
        assert!(!input.is_null());
        let bytes = std::slice::from_raw_parts(input, 40);
        report!(copy_prefix, bytes[0], bytes[4], bytes[11], bytes[12]);
        report!(copy_mid, bytes[16], bytes[17], bytes[18], bytes[19]);
        report!(copy_suffix, bytes[27], bytes[28], bytes[35], bytes[36]);
        report!(unmap_read, call!(glUnmapBuffer, [wr]), 0, 0, 0);
        call!(glFlushMappedBufferRange, [wr, 0, 4]);
        report!(flush_unmapped, 0, 0, 0, 0);
        let out = call!(
            glMapBufferRange,
            [wr, 4, 4, gl::MAP_READ_BIT | gl::MAP_FLUSH_EXPLICIT_BIT]
        ) as *mut u8;
        report!(map_bad_flags, out.is_null(), 0, 0, 0);
        if !out.is_null() {
            call!(glUnmapBuffer, [wr]);
        }
        let out = call!(glMapBufferRange, [wr, 172, 8, gl::MAP_READ_BIT]) as *mut u8;
        report!(map_bad_bounds, out.is_null(), 0, 0, 0);
        if !out.is_null() {
            call!(glUnmapBuffer, [wr]);
        }
        call!(glCopyBufferSubData, [rd, rd, 0, 4, 8]);
        report!(overlap, 0, 0, 0, 0);
        call!(glCopyBufferSubData, [rd, wr, 0, 172, 8]);
        report!(copy_bad_bounds, 0, 0, 0, 0);
        call!(glGetBufferParameteriv, [wr, gl::BUFFER_SIZE, &raw mut v[0]]);
        call!(
            glGetBufferParameteriv,
            [wr, gl::BUFFER_MAPPED, &raw mut v[1]]
        );
        report!(after_errors, v[0], v[1], 0, 0);

        call!(glGenTextures, [2, textures.as_mut_ptr()]);
        call!(glBindTexture, [array, textures[0]]);
        call!(glTexStorage3D, [array, 1, gl::RGBA8, 2, 2, 2]);
        call!(
            glGetTexParameteriv,
            [array, gl::TEXTURE_IMMUTABLE_FORMAT, &raw mut v[0]]
        );
        call!(
            glGetTexParameteriv,
            [array, gl::TEXTURE_IMMUTABLE_LEVELS, &raw mut v[1]]
        );
        report!(tex_alloc, v[0], v[1], 0, 0);
        call!(glBindBuffer, [unpack, buf[0]]);
        call!(glPixelStorei, [gl::UNPACK_ALIGNMENT, 8]);
        call!(glPixelStorei, [gl::UNPACK_ROW_LENGTH, 4]);
        call!(glPixelStorei, [gl::UNPACK_IMAGE_HEIGHT, 3]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_IMAGES, 1]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_ROWS, 1]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_PIXELS, 1]);
        call!(glGetIntegerv, [gl::UNPACK_IMAGE_HEIGHT, &raw mut v[0]]);
        call!(glGetIntegerv, [gl::UNPACK_ROW_LENGTH, &raw mut v[1]]);
        call!(glGetIntegerv, [gl::UNPACK_SKIP_IMAGES, &raw mut v[2]]);
        call!(
            glGetIntegerv,
            [gl::PIXEL_UNPACK_BUFFER_BINDING, &raw mut v[3]]
        );
        report!(unpack_query, v[0], v[1], v[2], v[3] as u32 == buf[0]);
        // First texel of each layer starts at byte 84 and 132 respectively.
        call!(glTexSubImage3D, [array,0,0,0,0,2,2,2];rgba_byte, 16);
        report!(array_upload, 0, 0, 0, 0);
        call!(glPixelStorei, [gl::UNPACK_ALIGNMENT, 4]);
        call!(glPixelStorei, [gl::UNPACK_ROW_LENGTH, 0]);
        call!(glPixelStorei, [gl::UNPACK_IMAGE_HEIGHT, 0]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_IMAGES, 0]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_ROWS, 0]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_PIXELS, 0]);
        call!(glGenFramebuffers, [1, &raw mut fb]);
        call!(glBindFramebuffer, [gl::FRAMEBUFFER, fb]);
        layer!(textures[0], 0);
        pixel!(layer0, 0, 0);
        pixel!(layer0_corner, 1, 1);
        layer!(textures[0], 1);
        call!(
            glGetFramebufferAttachmentParameteriv,
            [
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER,
                &raw mut v[0]
            ]
        );
        call!(
            glGetFramebufferAttachmentParameteriv,
            [
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,
                &raw mut v[1]
            ]
        );
        report!(
            layer1_info,
            v[0],
            v[1] as u32 == textures[0],
            call!(glCheckFramebufferStatus, [gl::FRAMEBUFFER]),
            0
        );
        pixel!(layer1, 0, 0);
        pixel!(layer1_corner, 1, 1);
        call!(glTexSubImage3D, [array,0,1,1,1,1,1,1];rgba_byte, 24);
        report!(sub_update, 0, 0, 0, 0);
        call!(glBindBuffer, [unpack, 0]);
        pixel!(sub_pixel, 1, 1);
        layer!(textures[0], 0);
        pixel!(layer0_preserved, 1, 1);

        call!(glBindBuffer, [pack, buf[1]]);
        call!(
            glBufferData,
            [pack, blank.len(), blank.as_ptr(), gl::STREAM_READ]
        );
        call!(glPixelStorei, [gl::PACK_ALIGNMENT, 8]);
        call!(glPixelStorei, [gl::PACK_ROW_LENGTH, 5]);
        call!(glPixelStorei, [gl::PACK_SKIP_ROWS, 1]);
        call!(glPixelStorei, [gl::PACK_SKIP_PIXELS, 1]);
        call!(glGetIntegerv, [gl::PACK_ALIGNMENT, &raw mut v[0]]);
        call!(glGetIntegerv, [gl::PACK_ROW_LENGTH, &raw mut v[1]]);
        call!(glGetIntegerv, [gl::PACK_SKIP_ROWS, &raw mut v[2]]);
        call!(glGetIntegerv, [gl::PACK_SKIP_PIXELS, &raw mut v[3]]);
        report!(pack_setup, v[0], v[1], v[2], v[3]);
        // Byte offset 8, row stride 24, one skipped row and pixel.
        call!(glReadPixels, [0, 0, 2, 2, gl::RGBA, gl::UNSIGNED_BYTE, 8]);
        report!(pack_read, 0, 0, 0, 0);
        let input = call!(glMapBufferRange, [pack, 0, blank.len(), gl::MAP_READ_BIT]) as *const u8;
        assert!(!input.is_null());
        let bytes = std::slice::from_raw_parts(input, blank.len());
        report!(pack_border, bytes[8], bytes[35], bytes[44], bytes[68]);
        report!(pack_first, bytes[36], bytes[37], bytes[38], bytes[39]);
        report!(pack_last, bytes[64], bytes[65], bytes[66], bytes[67]);
        report!(pack_unmap, call!(glUnmapBuffer, [pack]), 0, 0, 0);
        call!(glPixelStorei, [gl::PACK_ALIGNMENT, 4]);
        call!(glPixelStorei, [gl::PACK_ROW_LENGTH, 0]);
        call!(glPixelStorei, [gl::PACK_SKIP_ROWS, 0]);
        call!(glPixelStorei, [gl::PACK_SKIP_PIXELS, 0]);
        call!(glReadPixels, [0, 0, 1, 1, gl::RGBA, gl::UNSIGNED_BYTE, 176]);
        report!(pack_overrun, 0, 0, 0, 0);
        call!(glBindBuffer, [pack, 0]);
        call!(glTexImage3D, [array,0,gl::RGBA8,2,2,2,0,gl::RGBA];gl::UNSIGNED_BYTE, 0);
        report!(immutable_resize, 0, 0, 0, 0);
        call!(
            glGetIntegerv,
            [gl::PIXEL_PACK_BUFFER_BINDING, &raw mut v[0]]
        );
        call!(
            glGetIntegerv,
            [gl::PIXEL_UNPACK_BUFFER_BINDING, &raw mut v[1]]
        );
        report!(release, v[0], v[1], 0, 0);

        call!(glBindTexture, [volume, textures[1]]);
        call!(glTexImage3D, [volume,0,gl::RGBA8,2,2,2,0,gl::RGBA];gl::UNSIGNED_BYTE, src.as_ptr());
        report!(volume_image, 0, 0, 0, 0);
        layer!(textures[1], 1);
        pixel!(volume_top, 0, 0);
        layer!(textures[0], 0);
        call!(glCopyTexSubImage3D, [volume,0,1,1,1,0,0,1];1);
        report!(volume_copy, 0, 0, 0, 0);
        layer!(textures[1], 1);
        pixel!(volume_patch, 1, 1);
        layer!(textures[1], 0);
        pixel!(volume_old, 1, 1);
        call!(glDeleteFramebuffers, [1, &raw mut fb]);
        call!(glDeleteTextures, [2, textures.as_mut_ptr()]);
        call!(glDeleteBuffers, [2, buf.as_mut_ptr()]);
        report!(cleanup, 0, 0, 0, 0);
        assert!(gles.unknown.is_empty(), "{:?}", gles.unknown);
    });
}
