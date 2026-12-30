// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_msaa() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);

        macro_rules! call {
            ($name:ident $(,$arg:expr)* $(,)? $(; $spill:expr)?) => {{
                let args: &[u64] = &[$($arg as u64),*];
                let mut x = [0; 8];
                x[..args.len()].copy_from_slice(args);
                gles.handle(stringify!($name), &x, &[0.; 8], &[$($spill as u64)?], &mut mem)
                    .unwrap()
            }};
        }
        macro_rules! obs {
            ($tag:ident) => {
                obs!($tag, 0, 0, 0, 0)
            };
            ($tag:ident,$a:expr,$b:expr,$c:expr,$d:expr $(,)?) => {{
                let [a, b, c, d] = [$a as u32, $b as u32, $c as u32, $d as u32];
                let err = call!(glGetError);
                println!(
                    "TRACE_IOS family=gles case=es3_msaa_{} value={a},{b},{c},{d},{err}",
                    stringify!($tag)
                );
            }};
        }
        let (mut n, mut maximum, mut counts) = (0i32, 0i32, [0i32; 17]);
        call!(glGetIntegerv, gl::MAX_SAMPLES, &raw mut maximum);
        call!(
            glGetInternalformativ,
            gl::RENDERBUFFER,
            gl::RGBA8,
            gl::NUM_SAMPLE_COUNTS,
            1,
            &raw mut n
        );
        call!(
            glGetInternalformativ,
            gl::RENDERBUFFER,
            gl::RGBA8,
            gl::SAMPLES,
            16,
            counts.as_mut_ptr()
        );
        let list = &counts[..n.clamp(0, 16) as usize];
        let valid = n > 0
            && list.iter().all(|&v| v > 0 && v <= maximum)
            && list.windows(2).all(|v| v[0] > v[1]);
        obs!(list, maximum >= 4, counts[0] >= 4, valid, counts[16] == 0);
        let (mut fb, mut rb) = ([0u32; 2], [0u32; 2]);
        call!(glGenFramebuffers, 2, fb.as_mut_ptr());
        call!(glGenRenderbuffers, 2, rb.as_mut_ptr());
        let mut status = [0u32; 2];
        let mut samples = [0i32; 2];
        for i in 0..2 {
            call!(glBindFramebuffer, gl::FRAMEBUFFER, fb[i]);
            call!(glBindRenderbuffer, gl::RENDERBUFFER, rb[i]);
            call!(
                glRenderbufferStorageMultisample,
                gl::RENDERBUFFER,
                if i == 0 { 4 } else { 0 },
                gl::RGBA8,
                4,
                4
            );
            call!(
                glGetRenderbufferParameteriv,
                gl::RENDERBUFFER,
                gl::RENDERBUFFER_SAMPLES,
                &raw mut samples[i]
            );
            call!(
                glFramebufferRenderbuffer,
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::RENDERBUFFER,
                rb[i]
            );
            status[i] = call!(glCheckFramebufferStatus, gl::FRAMEBUFFER) as u32;
        }
        obs!(storage, samples[0] >= 4, samples[1], status[0], status[1]);
        call!(glBindFramebuffer, gl::FRAMEBUFFER, fb[0]);
        call!(glDisable, gl::DITHER);
        let color = gl::COLOR_ATTACHMENT0;
        let red = [1f32, 0., 0., 1.];
        let green = [0f32, 1., 0., 1.];
        call!(
            glInvalidateFramebuffer,
            gl::FRAMEBUFFER,
            1,
            &raw const color
        );
        call!(glClearBufferfv, gl::COLOR, 0, red.as_ptr());
        let (mut active, mut buffers) = (0i32, 0i32);
        call!(glGetIntegerv, gl::SAMPLES, &raw mut active);
        call!(glGetIntegerv, gl::SAMPLE_BUFFERS, &raw mut buffers);
        obs!(full, active == samples[0], buffers, 0, 0);
        call!(
            glInvalidateSubFramebuffer,
            gl::DRAW_FRAMEBUFFER,
            1,
            &raw const color,
            2,
            0,
            2,
            4
        );
        call!(glClearBufferfv, gl::COLOR, 0, red.as_ptr());
        call!(glEnable, gl::SCISSOR_TEST);
        call!(glScissor, 2, 0, 2, 4);
        call!(glClearBufferfv, gl::COLOR, 0, green.as_ptr());
        call!(glDisable, gl::SCISSOR_TEST);
        obs!(
            sub,
            call!(glCheckFramebufferStatus, gl::FRAMEBUFFER),
            call!(glIsEnabled, gl::SCISSOR_TEST),
            0,
            0
        );
        call!(glBindFramebuffer, gl::DRAW_FRAMEBUFFER, fb[1]);
        let spill = u64::from(gl::COLOR_BUFFER_BIT) | (u64::from(gl::NEAREST) << 32);
        call!(glBlitFramebuffer,0,0,4,4,0,0,4,4;spill);
        let (mut read, mut draw) = (0i32, 0i32);
        call!(glGetIntegerv, gl::READ_FRAMEBUFFER_BINDING, &raw mut read);
        call!(glGetIntegerv, gl::DRAW_FRAMEBUFFER_BINDING, &raw mut draw);
        obs!(blit, read as u32 == fb[0], draw as u32 == fb[1], 0, 0);
        call!(glBindFramebuffer, gl::READ_FRAMEBUFFER, fb[1]);
        for (x, tag) in [(1, "left"), (3, "right")] {
            let mut px = [0u8; 4];
            call!(
                glReadPixels,
                x,
                1,
                1,
                1,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                px.as_mut_ptr()
            );
            let [r, g, b, a] = px;
            let err = call!(glGetError);
            println!("TRACE_IOS family=gles case=es3_msaa_{tag} value={r},{g},{b},{a},{err}");
        }
        call!(glBindFramebuffer, gl::FRAMEBUFFER, 0);
        call!(glDeleteRenderbuffers, 2, rb.as_ptr());
        call!(glDeleteFramebuffers, 2, fb.as_ptr());
        call!(glGetIntegerv, gl::READ_FRAMEBUFFER_BINDING, &raw mut read);
        call!(glGetIntegerv, gl::DRAW_FRAMEBUFFER_BINDING, &raw mut draw);
        obs!(
            restore,
            read,
            draw,
            call!(glIsFramebuffer, fb[0]),
            call!(glIsRenderbuffer, rb[1])
        );
    });
}
