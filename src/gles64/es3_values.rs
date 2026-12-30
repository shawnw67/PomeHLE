// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_values() {
    with_es3_test_context(|| {
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);
        // On Darwin AArch64, integer arguments after a float still take
        // the next integer register (e.g. stencil in x2, depth in s0).
        macro_rules! call {
            ($name:ident $(,$arg:expr)* $(; $float:expr)?) => {{
                let args:&[u64]=&[$($arg as u64),*];
                let mut x=[0;8];
                x[..args.len()].copy_from_slice(args);
                let fp:&[f32]=&[$($float)?];
                let mut v=[0.;8];
                v[..fp.len()].copy_from_slice(fp);
                gles.handle(stringify!($name),&x,&v,&[],&mut mem).unwrap()
            }};
        }
        macro_rules! obs {
            ($tag:ident,$a:expr,$b:expr,$c:expr,$d:expr) => {{
                let [a, b, c, d] = [$a as u32, $b as u32, $c as u32, $d as u32];
                let err = call!(glGetError);
                println!(
                    "TRACE_IOS family=gles case=es3_values_{} value={a},{b},{c},{d},{err}",
                    stringify!($tag)
                );
            }};
        }
        let mut sampler = 0u32;
        call!(glGenSamplers, 1, &raw mut sampler);
        call!(glBindSampler, 1, sampler);
        let hi = 6.25f32;
        call!(glSamplerParameterf,sampler,gl::TEXTURE_MIN_LOD;-2.75);
        call!(
            glSamplerParameterfv,
            sampler,
            gl::TEXTURE_MAX_LOD,
            &raw const hi
        );
        let mut lod = [0f32; 2];
        call!(
            glGetSamplerParameterfv,
            sampler,
            gl::TEXTURE_MIN_LOD,
            &raw mut lod[0]
        );
        call!(
            glGetSamplerParameterfv,
            sampler,
            gl::TEXTURE_MAX_LOD,
            &raw mut lod[1]
        );
        obs!(
            lod,
            lod[0].to_bits(),
            lod[1].to_bits(),
            call!(glIsSampler, sampler),
            0
        );
        let wrap = gl::MIRRORED_REPEAT as i32;
        call!(
            glSamplerParameteriv,
            sampler,
            gl::TEXTURE_WRAP_R,
            &raw const wrap
        );
        call!(glSamplerParameterf,sampler,gl::TEXTURE_MAG_FILTER;gl::NEAREST as f32);
        let mut state = [0f32; 2];
        call!(
            glGetSamplerParameterfv,
            sampler,
            gl::TEXTURE_WRAP_R,
            &raw mut state[0]
        );
        call!(
            glGetSamplerParameterfv,
            sampler,
            gl::TEXTURE_MAG_FILTER,
            &raw mut state[1]
        );
        obs!(
            sampler,
            state[0] == wrap as f32,
            state[1] == gl::NEAREST as f32,
            0,
            0
        );

        let (mut fb, mut rb) = (0u32, [0u32; 2]);
        call!(glGenFramebuffers, 1, &raw mut fb);
        call!(glBindFramebuffer, gl::FRAMEBUFFER, fb);
        call!(glGenRenderbuffers, 2, rb.as_mut_ptr());
        for (id, format, point) in [
            (rb[0], gl::RGBA8I, gl::COLOR_ATTACHMENT0),
            (rb[1], gl::DEPTH24_STENCIL8, gl::DEPTH_STENCIL_ATTACHMENT),
        ] {
            call!(glBindRenderbuffer, gl::RENDERBUFFER, id);
            call!(glRenderbufferStorage, gl::RENDERBUFFER, format, 4, 4);
            call!(
                glFramebufferRenderbuffer,
                gl::FRAMEBUFFER,
                point,
                gl::RENDERBUFFER,
                id
            );
        }
        call!(glViewport, 0, 0, 4, 4);
        let status = call!(glCheckFramebufferStatus, gl::FRAMEBUFFER);
        obs!(framebuffer, status, 0, 0, 0);
        assert_eq!(status as u32, gl::FRAMEBUFFER_COMPLETE);
        macro_rules! pixel {
            ($tag:ident) => {{
                let mut px = [0i32; 4];
                call!(
                    glReadPixels,
                    1,
                    1,
                    1,
                    1,
                    gl::RGBA_INTEGER,
                    gl::INT,
                    px.as_mut_ptr()
                );
                obs!($tag, px[0], px[1], px[2], px[3]);
            }};
        }
        let initial = [-128i32, 65, -1, 42];
        call!(glClearBufferiv, gl::COLOR, 0, initial.as_ptr());
        pixel!(signed_clear);
        let vs = cr"#version 300 es
void main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);}";
        let fs = cr"#version 300 es
layout(location=0) out highp ivec4 c;void main(){c=ivec4(-7,19,-99,127);}";
        let p = call!(glCreateProgram);
        for (stage, src) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)] {
            let sh = call!(glCreateShader, stage);
            let ptr = src.as_ptr();
            call!(glShaderSource, sh, 1, &raw const ptr, 0);
            call!(glCompileShader, sh);
            call!(glAttachShader, p, sh);
            call!(glDeleteShader, sh);
        }
        call!(glLinkProgram, p);
        let mut linked = 0i32;
        call!(glGetProgramiv, p, gl::LINK_STATUS, &raw mut linked);
        obs!(link, linked, 0, 0, 0);
        assert_eq!(linked, 1);
        call!(glUseProgram, p);
        call!(glEnable, gl::DEPTH_TEST);
        call!(glDepthFunc, gl::LESS);
        call!(glEnable, gl::STENCIL_TEST);
        call!(glStencilFunc, gl::EQUAL, 75, 255);
        call!(glClearBufferfi,gl::DEPTH_STENCIL,0,75;0.25);
        call!(glDrawArrays, gl::TRIANGLES, 0, 3);
        pixel!(depth_reject);
        call!(glClearBufferfi,gl::DEPTH_STENCIL,0,76;0.75);
        call!(glDrawArrays, gl::TRIANGLES, 0, 3);
        pixel!(stencil_reject);
        call!(glClearBufferfi,gl::DEPTH_STENCIL,0,75;0.75);
        call!(glDrawArrays, gl::TRIANGLES, 0, 3);
        pixel!(pass);
        call!(glClearBufferfi,gl::DEPTH_STENCIL,1,75;0.25);
        pixel!(bad_index);
        call!(glUseProgram, 0);
        call!(glDeleteProgram, p);
        call!(glDeleteFramebuffers, 1, &raw const fb);
        call!(glDeleteRenderbuffers, 2, rb.as_ptr());
        call!(glDeleteSamplers, 1, &raw const sampler);
        obs!(
            cleanup,
            call!(glIsProgram, p),
            call!(glIsFramebuffer, fb),
            call!(glIsRenderbuffer, rb[1]),
            call!(glIsSampler, sampler)
        );
    });
}
