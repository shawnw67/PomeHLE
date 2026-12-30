// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Three ETC2 layers sampled into a single RGBA8 row. Mirror es3_compressed.inc.
use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_compressed() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);

        macro_rules! call {
            ($id:ident, [$($arg:expr),* $(,)?] $(; $($word:expr),+ )?) => {{
                let args:&[u64] = &[$($arg as u64),*];
                let mut regs=[0;8];
                regs[..args.len()].copy_from_slice(args);
                let stack:&[u64]=&[$($($word as u64),+)?];
                gles.handle(stringify!($id),&regs,&[0.;8],stack,&mut mem).unwrap()
            }};
        }
        // Identical ETC2 subblocks, individual mode, selector zero. Even
        // the bad imageSize calls have enough client and PBO storage.
        let mut blocks = [[0u8; 8]; 10];
        for (block, rgb) in blocks[1..9].iter_mut().zip([
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 0],
            [0, 0, 255],
            [255, 0, 0],
            [0, 255, 0],
            [255, 0, 255],
        ]) {
            block[..3].copy_from_slice(&rgb);
        }
        let vs=c"#version 300 es\nvoid main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);}";
        let fs=c"#version 300 es\nprecision highp float;uniform highp sampler2DArray t;out vec4 c;void main(){c=texelFetch(t,ivec3(1,1,int(gl_FragCoord.x)),0);}";
        let program = call!(glCreateProgram, []);
        for (stage, src) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)] {
            let shader = call!(glCreateShader, [stage]);
            let ptr = src.as_ptr();
            call!(glShaderSource, [shader, 1, &raw const ptr, 0]);
            call!(glCompileShader, [shader]);
            call!(glAttachShader, [program, shader]);
            call!(glDeleteShader, [shader]);
        }
        call!(glLinkProgram, [program]);
        let mut linked = 0i32;
        call!(glGetProgramiv, [program, gl::LINK_STATUS, &raw mut linked]);
        assert_ne!(linked, 0);
        call!(glUseProgram, [program]);
        call!(glDisable, [gl::DITHER]);
        call!(glViewport, [0, 0, 3, 1]);
        let (mut target, mut fb, mut unpack) = (0u32, 0u32, 0u32);
        call!(glGenTextures, [1, &raw mut target]);
        call!(glBindTexture, [gl::TEXTURE_2D, target]);
        call!(glTexStorage2D, [gl::TEXTURE_2D, 1, gl::RGBA8, 3, 1]);
        call!(glGenFramebuffers, [1, &raw mut fb]);
        call!(glBindFramebuffer, [gl::FRAMEBUFFER, fb]);
        call!(
            glFramebufferTexture2D,
            [
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                target,
                0
            ]
        );
        assert_eq!(
            call!(glCheckFramebufferStatus, [gl::FRAMEBUFFER]) as u32,
            gl::FRAMEBUFFER_COMPLETE
        );
        call!(glGenBuffers, [1, &raw mut unpack]);
        call!(glBindBuffer, [gl::PIXEL_UNPACK_BUFFER, unpack]);
        call!(
            glBufferData,
            [
                gl::PIXEL_UNPACK_BUFFER,
                std::mem::size_of_val(&blocks),
                blocks.as_ptr(),
                gl::STATIC_DRAW
            ]
        );
        let array = gl::TEXTURE_2D_ARRAY;
        let fmt = gl::COMPRESSED_RGB8_ETC2;
        for (route, buffer) in [("client", 0), ("pbo", unpack)] {
            let mut tex = 0u32;
            call!(glGenTextures, [1, &raw mut tex]);
            call!(glBindTexture, [array, tex]);
            call!(
                glTexParameteri,
                [array, gl::TEXTURE_MIN_FILTER, gl::NEAREST]
            );
            call!(
                glTexParameteri,
                [array, gl::TEXTURE_MAG_FILTER, gl::NEAREST]
            );
            call!(glBindBuffer, [gl::PIXEL_UNPACK_BUFFER, buffer]);
            assert_eq!(call!(glGetError, []), 0);
            for (name, sub, index, size) in [
                ("image", false, 1, 24u64),
                ("bad_image", false, 5, 32),
                ("sub", true, 4, 8),
                ("bad_sub", true, 5, 16),
            ] {
                assert!(index * 8 + size as usize <= std::mem::size_of_val(&blocks));
                let ptr = if buffer == 0 {
                    blocks[index].as_ptr() as u64
                } else {
                    (index * 8) as u64
                };
                if sub {
                    // Darwin packs GLenum and GLsizei consecutively after x7.
                    let tail = u64::from(fmt) | (size << 32);
                    call!(glCompressedTexSubImage3D,[array,0,0,0,1,4,4,1];tail,ptr);
                } else {
                    call!(glCompressedTexImage3D,[array,0,fmt,4,4,3,0,size];ptr);
                }
                let upload = call!(glGetError, []);
                call!(glDrawArrays, [gl::TRIANGLES, 0, 3]);
                let mut pixels = [0u32; 3];
                call!(
                    glReadPixels,
                    [0, 0, 3, 1, gl::RGBA, gl::UNSIGNED_BYTE, pixels.as_mut_ptr()]
                );
                let [a, b, c] = pixels;
                let err = call!(glGetError, []);
                println!("TRACE_IOS family=gles case=es3_compressed_{route}_{name} value={a},{b},{c},{upload},{err}");
            }
            call!(glDeleteTextures, [1, &raw const tex]);
        }
        call!(glDeleteBuffers, [1, &raw const unpack]);
        call!(glDeleteFramebuffers, [1, &raw const fb]);
        call!(glDeleteTextures, [1, &raw const target]);
        call!(glUseProgram, [0]);
        call!(glDeleteProgram, [program]);
        assert!(gles.unknown.is_empty(), "{:?}", gles.unknown);
    });
}
