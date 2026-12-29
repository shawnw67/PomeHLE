// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_feedback() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);
        macro_rules! call {
            ($name:ident $(,$arg:expr)* $(,)?) => {{
                let args:&[u64]=&[$($arg as u64),*];
                let mut x=[0;8];
                x[..args.len()].copy_from_slice(args);
                gles.handle(stringify!($name), &x, &[0.;8], &[], &mut mem).unwrap()
            }};
        }
        macro_rules! obs {
            ($tag:ident,$a:expr,$b:expr,$c:expr,$d:expr $(,)?) => {{
                let [a, b, c, d] = [$a as u32, $b as u32, $c as u32, $d as u32];
                let err = call!(glGetError);
                println!(
                    "TRACE_IOS family=gles case=es3_feedback_{} value={a},{b},{c},{d},{err}",
                    stringify!($tag)
                );
            }};
        }
        let (mut fb, mut tex, mut buf, mut tf, mut q) = (0u32, 0u32, [0u32; 2], 0u32, 0u32);
        call!(glDisable, gl::DITHER);
        call!(glViewport, 0, 0, 4, 4);
        call!(glGenFramebuffers, 1, &raw mut fb);
        call!(glBindFramebuffer, gl::FRAMEBUFFER, fb);
        call!(glGenTextures, 1, &raw mut tex);
        call!(glBindTexture, gl::TEXTURE_2D, tex);
        call!(glTexStorage2D, gl::TEXTURE_2D, 1, gl::RGBA8, 4, 4);
        call!(
            glFramebufferTexture2D,
            gl::FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::TEXTURE_2D,
            tex,
            0
        );
        assert_eq!(
            call!(glCheckFramebufferStatus, gl::FRAMEBUFFER) as u32,
            gl::FRAMEBUFFER_COMPLETE
        );
        let vs=c"#version 300 es\nlayout(std140) uniform Params { uvec4 seed; uvec4 delta; };flat out highp uvec4 rec;void main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);gl_PointSize=1.0;rec=seed+uint(i)*delta;}";
        let fs=c"#version 300 es\nprecision highp float;flat in highp uvec4 rec;layout(location=0) out vec4 c;void main(){c=vec4(rec)/255.0;}";
        let mut m = [0i32; 4];
        let p = call!(glCreateProgram);
        for (i, (stage, src)) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)]
            .into_iter()
            .enumerate()
        {
            let sh = call!(glCreateShader, stage);
            let ptr = src.as_ptr();
            call!(glShaderSource, sh, 1, &raw const ptr, 0);
            call!(glCompileShader, sh);
            call!(glGetShaderiv, sh, gl::COMPILE_STATUS, &raw mut m[i]);
            call!(glAttachShader, p, sh);
            call!(glDeleteShader, sh);
        }
        let varying = c"rec".as_ptr();
        call!(
            glTransformFeedbackVaryings,
            p,
            1,
            &raw const varying,
            gl::INTERLEAVED_ATTRIBS
        );
        call!(glLinkProgram, p);
        call!(glGetProgramiv, p, gl::LINK_STATUS, &raw mut m[2]);
        call!(
            glGetProgramiv,
            p,
            gl::TRANSFORM_FEEDBACK_VARYINGS,
            &raw mut m[3]
        );
        obs!(shaders, m[0], m[1], m[2], m[3]);
        assert_eq!(m[..3], [1; 3]);
        call!(glUseProgram, p);
        let block = call!(glGetUniformBlockIndex, p, c"Params".as_ptr()) as u32;
        for (i, key) in [
            gl::UNIFORM_BLOCK_DATA_SIZE,
            gl::UNIFORM_BLOCK_ACTIVE_UNIFORMS,
            gl::UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER,
            gl::UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER,
        ]
        .into_iter()
        .enumerate()
        {
            call!(glGetActiveUniformBlockiv, p, block, key, &raw mut m[i]);
        }
        obs!(block, m[0], m[1], m[2], m[3]);
        let mut name = [0u8; 32];
        let mut len = 0i32;
        call!(
            glGetActiveUniformBlockName,
            p,
            block,
            name.len(),
            &raw mut len,
            name.as_mut_ptr()
        );
        let missing = call!(glGetUniformBlockIndex, p, c"Missing".as_ptr()) as u32;
        obs!(
            block_name,
            len,
            name.starts_with(b"Params\0"),
            block != u32::MAX,
            missing == u32::MAX
        );
        let fields = [c"seed".as_ptr(), c"delta".as_ptr()];
        let mut indices = [u32::MAX; 2];
        call!(
            glGetUniformIndices,
            p,
            2,
            fields.as_ptr(),
            indices.as_mut_ptr()
        );
        call!(
            glGetActiveUniformsiv,
            p,
            2,
            indices.as_ptr(),
            gl::UNIFORM_OFFSET,
            m.as_mut_ptr()
        );
        call!(
            glGetActiveUniformsiv,
            p,
            2,
            indices.as_ptr(),
            gl::UNIFORM_TYPE,
            &raw mut m[2]
        );
        obs!(fields, m[0], m[1], m[2], m[3]);
        let values = [17u32, 33, 65, 255, 1, 2, 3, 0];
        let ub = gl::UNIFORM_BUFFER;
        call!(glGenBuffers, 2, buf.as_mut_ptr());
        call!(glBindBuffer, ub, buf[0]);
        call!(glBufferData, ub, 32, values.as_ptr(), gl::DYNAMIC_DRAW);
        call!(glBindBufferRange, ub, 2, buf[0], 0, 32);
        call!(glUniformBlockBinding, p, block, 2);
        call!(
            glGetActiveUniformBlockiv,
            p,
            block,
            gl::UNIFORM_BLOCK_BINDING,
            &raw mut m[0]
        );
        call!(
            glGetIntegeri_v,
            gl::UNIFORM_BUFFER_BINDING,
            2,
            &raw mut m[1]
        );
        call!(glGetIntegeri_v, gl::UNIFORM_BUFFER_START, 2, &raw mut m[2]);
        call!(glGetIntegeri_v, gl::UNIFORM_BUFFER_SIZE, 2, &raw mut m[3]);
        obs!(ubo_binding, m[0], m[1] as u32 == buf[0], m[2], m[3]);
        let mut ty = 0u32;
        call!(
            glGetTransformFeedbackVarying,
            p,
            0,
            name.len(),
            &raw mut len,
            &raw mut m[0],
            &raw mut ty,
            name.as_mut_ptr()
        );
        obs!(varying, len, name.starts_with(b"rec\0"), m[0], ty);

        // Mirror the paused capture in es3_feedback.inc. The two vertices
        // must land inside bytes 16..48, between the guard words.
        let mut data = [0u32; 48];
        let bytes = std::mem::size_of_val(&data);
        data[3] = 713;
        data[12] = 827;
        let target = gl::TRANSFORM_FEEDBACK_BUFFER;
        call!(glGenTransformFeedbacks, 1, &raw mut tf);
        call!(glBindTransformFeedback, gl::TRANSFORM_FEEDBACK, tf);
        call!(glBindBuffer, target, buf[1]);
        call!(glBufferData, target, bytes, data.as_ptr(), gl::DYNAMIC_READ);
        call!(glBindBufferRange, target, 0, buf[1], 16, 32);
        call!(
            glGetIntegeri_v,
            gl::TRANSFORM_FEEDBACK_BUFFER_BINDING,
            0,
            &raw mut m[0]
        );
        call!(
            glGetIntegeri_v,
            gl::TRANSFORM_FEEDBACK_BUFFER_START,
            0,
            &raw mut m[1]
        );
        call!(
            glGetIntegeri_v,
            gl::TRANSFORM_FEEDBACK_BUFFER_SIZE,
            0,
            &raw mut m[2]
        );
        obs!(
            range,
            m[0] as u32 == buf[1],
            m[1],
            m[2],
            call!(glIsTransformFeedback, tf)
        );
        call!(glGenQueries, 1, &raw mut q);
        let written = gl::TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN;
        call!(glEnable, gl::RASTERIZER_DISCARD);
        call!(glBeginQuery, written, q);
        call!(glBeginTransformFeedback, gl::POINTS);
        macro_rules! state {
            ($tag:ident) => {{
                call!(glGetIntegerv, gl::TRANSFORM_FEEDBACK_ACTIVE, &raw mut m[0]);
                call!(glGetIntegerv, gl::TRANSFORM_FEEDBACK_PAUSED, &raw mut m[1]);
                call!(glGetQueryiv, written, gl::CURRENT_QUERY, &raw mut m[2]);
                obs!(
                    $tag,
                    m[0],
                    m[1],
                    m[2] as u32 == q,
                    call!(glIsEnabled, gl::RASTERIZER_DISCARD)
                );
            }};
        }
        state!(active);
        call!(glDrawArrays, gl::POINTS, 0, 1);
        call!(glPauseTransformFeedback);
        state!(paused);
        call!(glDrawArrays, gl::POINTS, 1, 2);
        call!(glResumeTransformFeedback);
        state!(resumed);
        call!(glDrawArrays, gl::POINTS, 3, 1);
        call!(glEndTransformFeedback);
        call!(glEndQuery, written);
        call!(glDisable, gl::RASTERIZER_DISCARD);
        let (mut count, mut ready) = (0u32, 0u32);
        call!(glGetQueryObjectuiv, q, gl::QUERY_RESULT, &raw mut count);
        call!(
            glGetQueryObjectuiv,
            q,
            gl::QUERY_RESULT_AVAILABLE,
            &raw mut ready
        );
        call!(glGetIntegerv, gl::TRANSFORM_FEEDBACK_ACTIVE, &raw mut m[0]);
        call!(glGetIntegerv, gl::TRANSFORM_FEEDBACK_PAUSED, &raw mut m[1]);
        obs!(finished, count, ready, m[0], m[1]);
        let map = call!(glMapBufferRange, target, 0, bytes, gl::MAP_READ_BIT) as *const u8;
        assert!(!map.is_null());
        std::ptr::copy_nonoverlapping(map, data.as_mut_ptr().cast::<u8>(), bytes);
        let ok = call!(glUnmapBuffer, target);
        obs!(first, data[4], data[5], data[6], data[7]);
        obs!(second, data[8], data[9], data[10], data[11]);
        obs!(guards, data[3], data[12], ok, 0);

        // Single, split, pause/resume and paused draw sequences. Offsets
        // and capacities count 16-byte vertices, not individual components.
        let cases = [
            ("single0", 0, 0, 1, 2),
            ("single3", 0, 3, 1, 6),
            ("split00", 1, 0, 1, 6),
            ("split01", 1, 1, 1, 6),
            ("split03", 1, 3, 1, 6),
            ("pause03", 2, 3, 1, 6),
            ("gap03", 3, 3, 1, 6),
            ("gap01", 3, 1, 1, 6),
            ("gap00", 3, 0, 1, 6),
            ("gap03_short", 3, 3, 1, 2),
            ("gap03_zero", 3, 3, 0, 6),
            ("gap03_zero_short", 3, 3, 0, 2),
        ];
        call!(glEnable, gl::RASTERIZER_DISCARD);
        for (label, mode, first, start, capacity) in cases {
            let mut slots = [[0u32; 4]; 12];
            let bytes = std::mem::size_of_val(&slots);
            call!(
                glBufferData,
                target,
                bytes,
                slots.as_ptr(),
                gl::DYNAMIC_READ
            );
            call!(
                glBindBufferRange,
                target,
                0,
                buf[1],
                start * 16,
                capacity * 16
            );
            call!(glBeginQuery, written, q);
            call!(glBeginTransformFeedback, gl::POINTS);
            if mode == 0 {
                call!(glDrawArrays, gl::POINTS, first, 2);
            } else {
                call!(glDrawArrays, gl::POINTS, 0, 1);
                if mode >= 2 {
                    call!(glPauseTransformFeedback);
                    if mode == 3 {
                        call!(glDrawArrays, gl::POINTS, 1, 2);
                    }
                    call!(glResumeTransformFeedback);
                }
                call!(glDrawArrays, gl::POINTS, first, 1);
            }
            call!(glEndTransformFeedback);
            call!(glEndQuery, written);
            let mut total = 0u32;
            call!(glGetQueryObjectuiv, q, gl::QUERY_RESULT, &raw mut total);
            let mapped = call!(glMapBufferRange, target, 0, bytes, gl::MAP_READ_BIT) as *const u8;
            assert!(!mapped.is_null());
            std::ptr::copy_nonoverlapping(mapped, slots.as_mut_ptr().cast::<u8>(), bytes);
            let unmapped = call!(glUnmapBuffer, target);
            let mut packed = [0u32; 4];
            let mut mask = 0u32;
            let mut guards = 1u32;
            for (j, [r, g, b, a]) in slots.into_iter().enumerate() {
                if r | g | b | a == 0 {
                    continue;
                }
                mask |= 1u32 << j;
                if !(start..start + capacity).contains(&j) {
                    guards = 0;
                }
                if (start..start + 4).contains(&j) {
                    packed[j - start] = r | (g << 8) | (b << 16) | (a << 24);
                }
            }
            let [p0, p1, p2, p3] = packed;
            let err = call!(glGetError);
            println!("TRACE_IOS family=gles case=es3_feedback_matrix_{label}_data value={p0},{p1},{p2},{p3},{err}");
            let err = call!(glGetError);
            println!("TRACE_IOS family=gles case=es3_feedback_matrix_{label}_meta value={total},{mask},{guards},{unmapped},{err}");
        }
        call!(glDisable, gl::RASTERIZER_DISCARD);

        let updated = [31u32, 81, 147, 255, 0, 0, 0, 0];
        call!(glBufferSubData, ub, 0, 32, updated.as_ptr());
        call!(glDrawArrays, gl::TRIANGLES, 0, 3);
        let mut pixel = [0u8; 4];
        call!(
            glReadPixels,
            1,
            1,
            1,
            1,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            pixel.as_mut_ptr()
        );
        obs!(pixel, pixel[0], pixel[1], pixel[2], pixel[3]);
        call!(glDeleteQueries, 1, &raw const q);
        call!(glDeleteTransformFeedbacks, 1, &raw const tf);
        call!(glDeleteBuffers, 2, buf.as_ptr());
        call!(glDeleteTextures, 1, &raw const tex);
        call!(glDeleteFramebuffers, 1, &raw const fb);
        call!(glUseProgram, 0);
        call!(glDeleteProgram, p);
        obs!(
            cleanup,
            call!(glIsProgram, p),
            call!(glIsQuery, q),
            call!(glIsTransformFeedback, tf),
            call!(glIsBuffer, buf[0])
        );
        assert!(gles.unknown.is_empty(), "{:?}", gles.unknown);
    });
}
