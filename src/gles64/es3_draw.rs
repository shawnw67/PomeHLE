// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_draw() {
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
                    "TRACE_IOS family=gles case=es3_draw_{} value={a},{b},{c},{d},{err}",
                    stringify!($tag)
                );
            }};
        }
        macro_rules! pixel {
            ($tag:ident,$x:expr,$attachment:expr,$fmt:expr,$ty:expr,$word:ty) => {{
                let mut p: [$word; 6] = [7, 0, 0, 0, 0, 9];
                call!(glReadBuffer, $attachment);
                call!(glReadPixels, $x, 1, 1, 1, $fmt, $ty, &raw mut p[1]);
                assert_eq!((p[0], p[5]), (7, 9));
                obs!($tag, p[1], p[2], p[3], p[4]);
            }};
            ($tag:ident,$x:expr) => {
                pixel!(
                    $tag,
                    $x,
                    gl::COLOR_ATTACHMENT0,
                    gl::RGBA,
                    gl::UNSIGNED_BYTE,
                    u8
                )
            };
            ($tag:ident,$x:expr,uint) => {
                pixel!(
                    $tag,
                    $x,
                    gl::COLOR_ATTACHMENT1,
                    gl::RGBA_INTEGER,
                    gl::UNSIGNED_INT,
                    u32
                )
            };
        }
        let fbo = gl::FRAMEBUFFER;
        let t = gl::TEXTURE_2D;
        let mut fb = [0u32; 2];
        let mut tex = [0u32; 4];
        let mut buf = [0u32; 3];
        let (mut vao, mut sampler) = (0u32, 0u32);
        let outputs = [gl::COLOR_ATTACHMENT0, gl::COLOR_ATTACHMENT1];
        call!(glDisable, gl::DITHER);
        call!(glViewport, 0, 0, 4, 4);
        call!(glGenFramebuffers, 2, fb.as_mut_ptr());
        call!(glBindFramebuffer, fbo, fb[0]);
        call!(glGenTextures, 4, tex.as_mut_ptr());
        for (i, format) in [gl::RGBA8, gl::RGBA8UI].into_iter().enumerate() {
            call!(glBindTexture, t, tex[i]);
            call!(glTexStorage2D, t, 1, format, 4, 4);
            call!(glFramebufferTexture2D, fbo, outputs[i], t, tex[i], 0);
        }
        call!(glDrawBuffers, 2, outputs.as_ptr());
        let mut m = [7i32, 0, 0, 0, 0, 9];
        for i in 0..2 {
            call!(
                glGetFramebufferAttachmentParameteriv,
                fbo,
                outputs[i],
                gl::FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE,
                &raw mut m[1 + i]
            );
        }
        let status = call!(glCheckFramebufferStatus, fbo) as u32;
        obs!(fbo, status, m[1], m[2], call!(glIsFramebuffer, fb[0]));
        assert_eq!(status, gl::FRAMEBUFFER_COMPLETE);
        call!(glGetIntegerv, gl::DRAW_BUFFER0, &raw mut m[1]);
        call!(glGetIntegerv, gl::DRAW_BUFFER1, &raw mut m[2]);
        call!(glGetIntegerv, gl::DRAW_BUFFER2, &raw mut m[3]);
        call!(glGetIntegerv, gl::READ_BUFFER, &raw mut m[4]);
        obs!(mrt, m[1], m[2], m[3], m[4]);
        let green = [0f32, 1., 0., 1.];
        let clear = [5u32, 11, 17, 23];
        call!(glClearBufferfv, gl::COLOR, 0, green.as_ptr());
        call!(glClearBufferuiv, gl::COLOR, 1, clear.as_ptr());
        pixel!(clear_normalized, 1);
        pixel!(clear_uint, 2, uint);
        let invalid = [gl::COLOR_ATTACHMENT0; 2];
        call!(glDrawBuffers, 2, invalid.as_ptr());
        obs!(bad_outputs);
        call!(glGetIntegerv, gl::DRAW_BUFFER0, &raw mut m[1]);
        call!(glGetIntegerv, gl::DRAW_BUFFER1, &raw mut m[2]);
        obs!(retained, m[1], m[2], 0, 0);
        call!(glDrawBuffers, 2, outputs.as_ptr());

        // Two instances cover disjoint halves. Read both attachments to
        // distinguish a broken divisor from a broken sampler binding.
        let vs=c"#version 300 es\nlayout(location=0) in ivec2 pos; layout(location=1) in uvec4 tint;flat out highp uvec4 v;void main(){gl_Position=vec4(float(pos.x)*0.5+float(gl_InstanceID)-0.5,float(pos.y),0.,1.);v=tint;}";
        let fs=c"#version 300 es\nprecision highp float; precision highp int;flat in highp uvec4 v; uniform highp usampler2D tex; uniform uvec4 bias;layout(location=0) out vec4 c; layout(location=1) out uvec4 u;void main(){c=vec4(v)/255.;u=texture(tex,vec2(1.25,0.5))+bias;}";
        let prog = call!(glCreateProgram);
        for (i, (stage, source)) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)]
            .into_iter()
            .enumerate()
        {
            let shader = call!(glCreateShader, stage);
            let ptr = source.as_ptr();
            call!(glShaderSource, shader, 1, &raw const ptr, 0);
            call!(glCompileShader, shader);
            call!(glGetShaderiv, shader, gl::COMPILE_STATUS, &raw mut m[1 + i]);
            call!(glAttachShader, prog, shader);
            call!(glDeleteShader, shader);
        }
        call!(glLinkProgram, prog);
        call!(glGetProgramiv, prog, gl::LINK_STATUS, &raw mut m[3]);
        let output = call!(glGetFragDataLocation, prog, c"u".as_ptr());
        obs!(shaders, m[1], m[2], m[3], output);
        assert_eq!(m[1..4], [1; 3]);
        call!(glUseProgram, prog);
        let bias = call!(glGetUniformLocation, prog, c"bias".as_ptr());
        let sampler_loc = call!(glGetUniformLocation, prog, c"tex".as_ptr());
        call!(glUniform1i, sampler_loc, 0);
        call!(glUniform4ui, bias, 1, 2, 3, 4);
        let mut out = [7u32, 0, 0, 0, 0, 9];
        call!(glGetUniformuiv, prog, bias, &raw mut out[1]);
        assert_eq!((out[0], out[5]), (7, 9));
        obs!(uniform, out[1], out[2], out[3], out[4]);

        let pixels = [9u8, 19, 29, 39, 51, 61, 71, 81];
        call!(glBindTexture, t, tex[2]);
        call!(glTexStorage2D, t, 1, gl::RGBA8UI, 2, 1);
        call!(glTexSubImage2D,t,0,0,0,2,1,gl::RGBA_INTEGER,gl::UNSIGNED_BYTE; pixels.as_ptr());
        call!(
            glGetTexParameteriv,
            t,
            gl::TEXTURE_IMMUTABLE_FORMAT,
            &raw mut m[1]
        );
        call!(
            glGetTexParameteriv,
            t,
            gl::TEXTURE_IMMUTABLE_LEVELS,
            &raw mut m[2]
        );
        obs!(immutable, m[1], m[2], 0, 0);
        call!(glTexStorage2D, t, 1, gl::RGBA8UI, 2, 1);
        obs!(redefine);
        call!(glGenSamplers, 1, &raw mut sampler);
        call!(glBindSampler, 0, sampler);
        call!(
            glSamplerParameteri,
            sampler,
            gl::TEXTURE_MIN_FILTER,
            gl::NEAREST
        );
        call!(
            glSamplerParameteri,
            sampler,
            gl::TEXTURE_MAG_FILTER,
            gl::NEAREST
        );
        call!(glSamplerParameteri, sampler, gl::TEXTURE_WRAP_S, gl::REPEAT);
        call!(glGetIntegerv, gl::SAMPLER_BINDING, &raw mut m[1]);
        call!(
            glGetSamplerParameteriv,
            sampler,
            gl::TEXTURE_MIN_FILTER,
            &raw mut m[2]
        );
        call!(
            glGetSamplerParameteriv,
            sampler,
            gl::TEXTURE_WRAP_S,
            &raw mut m[3]
        );
        obs!(
            sampler,
            m[1] as u32 == sampler,
            m[2],
            m[3],
            call!(glIsSampler, sampler)
        );
        call!(
            glSamplerParameteri,
            sampler,
            gl::TEXTURE_MAG_FILTER,
            gl::LINEAR_MIPMAP_LINEAR
        );
        obs!(bad_sampler);
        call!(
            glGetSamplerParameteriv,
            sampler,
            gl::TEXTURE_MAG_FILTER,
            &raw mut m[1]
        );
        obs!(sampler_retained, m[1], 0, 0, 0);

        let quad = [-1i16, -1, 1, -1, -1, 1, 1, 1];
        let colors = [7u8, 7, 7, 7, 255, 0, 0, 255, 0, 0, 255, 255];
        let indices = [3u16, 0, 1, 2, 3];
        call!(glGenVertexArrays, 1, &raw mut vao);
        call!(glBindVertexArray, vao);
        call!(glGenBuffers, 3, buf.as_mut_ptr());
        call!(glBindBuffer, gl::ARRAY_BUFFER, buf[0]);
        call!(
            glBufferData,
            gl::ARRAY_BUFFER,
            std::mem::size_of_val(&quad),
            quad.as_ptr(),
            gl::STATIC_DRAW
        );
        call!(glVertexAttribIPointer, 0, 2, gl::SHORT, 0, 0);
        call!(glEnableVertexAttribArray, 0);
        call!(glBindBuffer, gl::ARRAY_BUFFER, buf[1]);
        call!(
            glBufferData,
            gl::ARRAY_BUFFER,
            std::mem::size_of_val(&colors),
            colors.as_ptr(),
            gl::STATIC_DRAW
        );
        call!(glVertexAttribIPointer, 1, 4, gl::UNSIGNED_BYTE, 4, 4);
        call!(glEnableVertexAttribArray, 1);
        call!(glVertexAttribDivisor, 1, 1);
        call!(glBindBuffer, gl::ELEMENT_ARRAY_BUFFER, buf[2]);
        call!(
            glBufferData,
            gl::ELEMENT_ARRAY_BUFFER,
            std::mem::size_of_val(&indices),
            indices.as_ptr(),
            gl::STATIC_DRAW
        );
        call!(
            glGetVertexAttribIiv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_INTEGER,
            &raw mut m[1]
        );
        call!(
            glGetVertexAttribiv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_DIVISOR,
            &raw mut m[2]
        );
        call!(
            glGetVertexAttribiv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_STRIDE,
            &raw mut m[3]
        );
        let mut ptr = std::ptr::null_mut::<c_void>();
        call!(
            glGetVertexAttribPointerv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_POINTER,
            &raw mut ptr
        );
        obs!(attrib, m[1], m[2], m[3], ptr as usize == 4);
        call!(glBindVertexArray, 0);
        call!(
            glGetVertexAttribiv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_ENABLED,
            &raw mut m[1]
        );
        call!(
            glGetVertexAttribiv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_DIVISOR,
            &raw mut m[2]
        );
        call!(
            glGetIntegerv,
            gl::ELEMENT_ARRAY_BUFFER_BINDING,
            &raw mut m[3]
        );
        obs!(default_vao, m[1], m[2], m[3], 0);
        call!(glBindVertexArray, vao);
        call!(glGetIntegerv, gl::VERTEX_ARRAY_BINDING, &raw mut m[1]);
        call!(
            glGetIntegerv,
            gl::ELEMENT_ARRAY_BUFFER_BINDING,
            &raw mut m[2]
        );
        call!(
            glGetVertexAttribiv,
            1,
            gl::VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,
            &raw mut m[3]
        );
        obs!(
            rebound,
            m[1] as u32 == vao,
            m[2] as u32 == buf[2],
            m[3] as u32 == buf[1],
            call!(glIsVertexArray, vao)
        );
        call!(glVertexAttribI4ui, 3, 0x80000001u32, 0xffffffffu32, 19, 7);
        call!(
            glGetVertexAttribIuiv,
            3,
            gl::CURRENT_VERTEX_ATTRIB,
            &raw mut out[1]
        );
        assert_eq!((out[0], out[5]), (7, 9));
        obs!(integer_value, out[1], out[2], out[3], out[4]);
        call!(glDrawArraysInstanced, gl::TRIANGLE_STRIP, 0, 4, 2);
        pixel!(arrays_left, 0);
        pixel!(arrays_right, 3);
        pixel!(arrays_integer, 0, uint);
        call!(glVertexAttribDivisor, 1, 2);
        call!(
            glSamplerParameteri,
            sampler,
            gl::TEXTURE_WRAP_S,
            gl::CLAMP_TO_EDGE
        );
        call!(
            glDrawElementsInstanced,
            gl::TRIANGLE_STRIP,
            4,
            gl::UNSIGNED_SHORT,
            2,
            2
        );
        pixel!(elements_left, 0);
        pixel!(elements_right, 3);
        pixel!(elements_integer, 3, uint);
        call!(glDrawBuffers, 1, outputs.as_ptr());
        call!(glClearBufferfv, gl::COLOR, 0, green.as_ptr());
        call!(glClearBufferuiv, gl::COLOR, 1, clear.as_ptr());
        pixel!(mask_clear, 0);
        pixel!(mask_preserve, 0, uint);
        call!(glDrawBuffers, 2, outputs.as_ptr());
        call!(glUniform4uiv, bias, 1, clear.as_ptr());
        call!(
            glDrawRangeElements,
            gl::TRIANGLE_STRIP,
            0,
            3,
            4,
            gl::UNSIGNED_SHORT,
            2
        );
        pixel!(range_left, 0);
        pixel!(range_right, 3);
        pixel!(range_integer, 0, uint);
        call!(glGetIntegerv, gl::READ_BUFFER, &raw mut m[1]);
        obs!(read_buffer, m[1], 0, 0, 0);
        call!(glReadBuffer, gl::COLOR_ATTACHMENT0);
        call!(glBindFramebuffer, gl::DRAW_FRAMEBUFFER, fb[1]);
        call!(glBindTexture, t, tex[3]);
        call!(glTexStorage2D, t, 1, gl::RGBA8, 4, 4);
        call!(
            glFramebufferTexture2D,
            gl::DRAW_FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            t,
            tex[3],
            0
        );
        call!(glGetIntegerv, gl::READ_FRAMEBUFFER_BINDING, &raw mut m[1]);
        call!(glGetIntegerv, gl::DRAW_FRAMEBUFFER_BINDING, &raw mut m[2]);
        let status = call!(glCheckFramebufferStatus, gl::DRAW_FRAMEBUFFER);
        obs!(split, m[1] as u32 == fb[0], m[2] as u32 == fb[1], status, 0);
        assert_eq!((m[0], m[5]), (7, 9));
        // Darwin arm64 places both 32-bit stack arguments in one word.
        let spill = u64::from(gl::COLOR_BUFFER_BIT) | (u64::from(gl::NEAREST) << 32);
        call!(glBlitFramebuffer,0,0,4,4,4,0,0,4;spill);
        call!(glBindFramebuffer, gl::READ_FRAMEBUFFER, fb[1]);
        pixel!(blit_flip, 0);
        call!(glBindVertexArray, 0);
        call!(glBindSampler, 0, 0);
        call!(glUseProgram, 0);
        call!(glDeleteProgram, prog);
        call!(glDeleteSamplers, 1, &raw const sampler);
        call!(glDeleteVertexArrays, 1, &raw const vao);
        call!(glDeleteBuffers, 3, buf.as_ptr());
        call!(glDeleteFramebuffers, 2, fb.as_ptr());
        call!(glDeleteTextures, 4, tex.as_ptr());
        obs!(cleanup);
    });
}
