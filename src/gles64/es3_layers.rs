// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_layers() {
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
        macro_rules! layer {
            ($texture:expr,$z:expr) => {
                call!(
                    glFramebufferTextureLayer,
                    [gl::FRAMEBUFFER, gl::COLOR_ATTACHMENT0, $texture, 0, $z]
                )
            };
        }
        let unpack = gl::PIXEL_UNPACK_BUFFER;
        let (array, volume) = (gl::TEXTURE_2D_ARRAY, gl::TEXTURE_3D);
        let rgba_byte = gl::RGBA as u64 | ((gl::UNSIGNED_BYTE as u64) << 32);
        let (mut buf, mut fb) = (0u32, 0u32);
        call!(glGenBuffers, [1, &raw mut buf]);
        call!(glGenFramebuffers, [1, &raw mut fb]);
        call!(glBindFramebuffer, [gl::FRAMEBUFFER, fb]);
        // Separate the first-image offset from the stride between successive layers.
        // Base 8 + 4 skipped bytes. Even at 4 rows per layer and one skipped
        // layer, the final 4-byte pixel ends at byte 228 (exclusive).
        let labels = std::array::from_fn::<u8, 256, _>(|i| i as u8);
        call!(glBindBuffer, [unpack, buf]);
        call!(
            glBufferData,
            [unpack, labels.len(), labels.as_ptr(), gl::STATIC_DRAW]
        );
        call!(glBindBuffer, [unpack, 0]);
        call!(glPixelStorei, [gl::UNPACK_ALIGNMENT, 8]);
        call!(glPixelStorei, [gl::UNPACK_ROW_LENGTH, 4]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_ROWS, 0]);
        call!(glPixelStorei, [gl::UNPACK_SKIP_PIXELS, 1]);
        for (shape, target) in [("array", array), ("3d", volume)] {
            for mode in ["image", "sub"] {
                let mut tex = 0u32;
                call!(glGenTextures, [1, &raw mut tex]);
                call!(glBindTexture, [target, tex]);
                if mode == "sub" {
                    call!(glTexStorage3D, [target, 1, gl::RGBA8, 2, 2, 3]);
                }
                for (route, buffer, address) in [
                    ("client", 0, labels.as_ptr().add(8) as u64),
                    ("pbo", buf, 8),
                ] {
                    call!(glBindBuffer, [unpack, buffer]);
                    for (image_rows, skip) in [(2, 0), (2, 1), (4, 0), (4, 1)] {
                        call!(glPixelStorei, [gl::UNPACK_IMAGE_HEIGHT, image_rows]);
                        call!(glPixelStorei, [gl::UNPACK_SKIP_IMAGES, skip]);
                        if mode == "sub" {
                            call!(glTexSubImage3D,[target,0,0,0,0,2,2,3]; rgba_byte, address);
                        } else {
                            call!(glTexImage3D,[target,0,gl::RGBA8,2,2,3,0,gl::RGBA]; gl::UNSIGNED_BYTE, address);
                        }
                        for (key, expected) in [
                            (gl::UNPACK_IMAGE_HEIGHT, image_rows),
                            (gl::UNPACK_SKIP_IMAGES, skip),
                            (gl::UNPACK_SKIP_ROWS, 0),
                            (gl::UNPACK_SKIP_PIXELS, 1),
                            (gl::UNPACK_ROW_LENGTH, 4),
                            (gl::UNPACK_ALIGNMENT, 8),
                        ] {
                            let mut current = -1i32;
                            call!(glGetIntegerv, [key, &raw mut current]);
                            assert_eq!(current, expected, "unpack state {key:#x}");
                        }
                        let mut samples = [[0u8; 4]; 4];
                        for (k, data) in samples.iter_mut().enumerate() {
                            layer!(tex, k.min(2));
                            let xy = (k == 3) as u32;
                            call!(
                                glReadPixels,
                                [xy, xy, 1, 1, gl::RGBA, gl::UNSIGNED_BYTE, data.as_mut_ptr()]
                            );
                        }
                        let [a, b, c, d] = samples.map(|p| p[0]);
                        let err = call!(glGetError, []);
                        println!("TRACE_IOS family=gles case=es3_layers_{shape}_{mode}_{route}_h{image_rows}_s{skip} value={a},{b},{c},{d},{err}");
                    }
                }
                call!(glBindBuffer, [unpack, 0]);
                call!(glDeleteTextures, [1, &raw const tex]);
            }
        }
        call!(glDeleteFramebuffers, [1, &raw mut fb]);
        call!(glDeleteBuffers, [1, &raw mut buf]);
        assert!(gles.unknown.is_empty(), "{:?}", gles.unknown);
    });
}
