// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone ES3 trace"]
fn fidelity_es3_uniforms() {
    with_es3_test_context(|| {
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);
        macro_rules! call {
            ($name:ident $(,$arg:expr)* $(,)?) => {{
                let args: &[u64]=&[$($arg as u64),*];
                let mut x=[0;8];
                x[..args.len()].copy_from_slice(args);
                gles.handle(stringify!($name), &x, &[0.;8], &[], &mut mem).unwrap()
            }};
        }
        macro_rules! obs {
            ($tag:ident,$data:expr) => {{
                let [a, b, c, d] = $data.map(|v| v as u32);
                let err = call!(glGetError);
                println!(
                    "TRACE_IOS family=gles case=es3_uniforms_{} value={a},{b},{c},{d},{err}",
                    stringify!($tag)
                );
            }};
        }
        let (mut fb, mut tex) = (0u32, 0u32);
        call!(glGenTextures, 1, &raw mut tex);
        call!(glBindTexture, gl::TEXTURE_2D, tex);
        call!(glTexStorage2D, gl::TEXTURE_2D, 1, gl::RGBA8, 4, 4);
        call!(glGenFramebuffers, 1, &raw mut fb);
        call!(glBindFramebuffer, gl::FRAMEBUFFER, fb);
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
        call!(glDisable, gl::DITHER);
        call!(glViewport, 0, 0, 4, 4);
        let vs = cr"#version 300 es
precision highp float;
precision highp int;
uniform mat2x3 a;
uniform mat2x4 b;
uniform mat3x2 c;
uniform mat3x4 d;
uniform mat4x2 e;
uniform mat4x3 f;
uniform uint x;
uniform uvec2 y;
uniform uvec3 z;
layout(location=3) in ivec4 iv;
layout(location=4) in uvec4 uv;
flat out highp uvec3 rgb;
void main(){
    int i=gl_VertexID;
    gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);
    uint m=uint(a[1][2]+b[1][3]+c[2][1]+d[2][3]+e[3][1]+f[3][2]);
    rgb=uvec3(m, x+y.x+y.y+z.x+z.y+z.z, uint(iv.z)+uv.y+uv.z);
}";
        let fs = cr"#version 300 es
precision highp float;
flat in highp uvec3 rgb;
layout(location=0) out vec4 color;
void main() { color=vec4(vec3(rgb),255.0)/255.0; }";
        let p = call!(glCreateProgram);
        let mut status = [0i32; 4];
        for (i, (stage, src)) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)]
            .into_iter()
            .enumerate()
        {
            let sh = call!(glCreateShader, stage);
            let ptr = src.as_ptr();
            call!(glShaderSource, sh, 1, &raw const ptr, 0);
            call!(glCompileShader, sh);
            call!(glGetShaderiv, sh, gl::COMPILE_STATUS, &raw mut status[i]);
            call!(glAttachShader, p, sh);
            call!(glDeleteShader, sh);
        }
        call!(
            glProgramParameteri,
            p,
            gl::PROGRAM_BINARY_RETRIEVABLE_HINT,
            gl::TRUE
        );
        call!(glLinkProgram, p);
        call!(glGetProgramiv, p, gl::LINK_STATUS, &raw mut status[2]);
        call!(glGetProgramiv, p, gl::ACTIVE_UNIFORMS, &raw mut status[3]);
        obs!(program, status);
        assert_eq!(status[..3], [1; 3]);
        call!(glUseProgram, p);
        macro_rules! location {
            ($field:expr) => {{
                let loc = call!(glGetUniformLocation, p, $field.as_ptr()) as i32;
                assert!(loc >= 0, "missing uniform {:?} in linked program", $field);
                loc
            }};
        }
        // Match the column-major packed readback from es3_uniforms.inc.
        let values = std::array::from_fn::<_, 12, _>(|i| (i + 1) as f32);
        macro_rules! matrix {
            ($tag:ident,$field:expr,$setter:ident) => {{
                let loc = location!($field);
                call!($setter, loc, 1, gl::FALSE, values.as_ptr());
                let mut result = [0f32; 16];
                call!(glGetUniformfv, p, loc, result.as_mut_ptr());
                let mut packed = [0u32; 4];
                for (j, v) in result.into_iter().enumerate() {
                    let n = if v == (v as u8) as f32 { v as u32 } else { 255 };
                    packed[j / 4] |= n << (8 * (j % 4));
                }
                obs!($tag, packed);
            }};
        }
        matrix!(m23, c"a", glUniformMatrix2x3fv);
        matrix!(m24, c"b", glUniformMatrix2x4fv);
        matrix!(m32, c"c", glUniformMatrix3x2fv);
        matrix!(m34, c"d", glUniformMatrix3x4fv);
        matrix!(m42, c"e", glUniformMatrix4x2fv);
        matrix!(m43, c"f", glUniformMatrix4x3fv);
        let (x, y, z) = (location!(c"x"), location!(c"y"), location!(c"z"));
        macro_rules! read {
            ($tag:ident,$loc:expr) => {{
                let mut u = [0u32; 4];
                call!(glGetUniformuiv, p, $loc, u.as_mut_ptr());
                obs!($tag, u);
            }};
        }
        call!(glUniform1ui, x, u32::MAX);
        read!(u1, x);
        call!(glUniform2ui, y, 0x80000000u32, 17);
        read!(u2, y);
        call!(glUniform3ui, z, 21, 0x80000001u32, 0xfffffffeu32);
        read!(u3, z);
        let vector = [1u32, 2, 3, 4, 5, 6];
        call!(glUniform1uiv, x, 1, vector.as_ptr());
        read!(u1v, x);
        call!(glUniform2uiv, y, 1, vector[1..].as_ptr());
        read!(u2v, y);
        call!(glUniform3uiv, z, 1, vector[3..].as_ptr());
        read!(u3v, z);
        call!(glUniform2ui, x, 42, 43);
        read!(wrong_size, x);
        call!(glUniform1ui, -1i32, 44);
        read!(inactive, x);
        let mut iv = [0i32; 4];
        call!(glVertexAttribI4i, 3, -1i32, -300i32, 5, 6);
        call!(
            glGetVertexAttribIiv,
            3,
            gl::CURRENT_VERTEX_ATTRIB,
            iv.as_mut_ptr()
        );
        obs!(i4, iv);
        let si = [-2i32, 19, 7, -4];
        call!(glVertexAttribI4iv, 3, si.as_ptr());
        call!(
            glGetVertexAttribIiv,
            3,
            gl::CURRENT_VERTEX_ATTRIB,
            iv.as_mut_ptr()
        );
        obs!(i4v, iv);
        let ui = [u32::MAX, 8, 9, 0x80000001];
        let mut uv = [0u32; 4];
        call!(glVertexAttribI4uiv, 4, ui.as_ptr());
        call!(
            glGetVertexAttribIuiv,
            4,
            gl::CURRENT_VERTEX_ATTRIB,
            uv.as_mut_ptr()
        );
        obs!(u4v, uv);
        call!(glDrawArrays, gl::TRIANGLES, 0, 3);
        let mut px = [0u8; 4];
        call!(
            glReadPixels,
            1,
            1,
            1,
            1,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            px.as_mut_ptr()
        );
        obs!(pixel, px);
        let (mut formats, mut capacity, mut hint) = (0i32, 0i32, 0i32);
        call!(
            glGetIntegerv,
            gl::NUM_PROGRAM_BINARY_FORMATS,
            &raw mut formats
        );
        call!(
            glGetProgramiv,
            p,
            gl::PROGRAM_BINARY_LENGTH,
            &raw mut capacity
        );
        call!(
            glGetProgramiv,
            p,
            gl::PROGRAM_BINARY_RETRIEVABLE_HINT,
            &raw mut hint
        );
        obs!(
            binary_support,
            [i32::from(formats > 0), i32::from(capacity > 0), hint, 0]
        );
        let (mut linked, mut active, mut initial) = (0u32, 0u32, u32::MAX);
        let mut loc = -1i32;
        if formats > 0 && capacity > 0 {
            assert!(capacity < 64 << 20);
            let mut binary = vec![0u8; capacity as usize + 1];
            binary[capacity as usize] = 0xa5;
            let (mut written, mut format) = (0i32, 0u32);
            call!(
                glGetProgramBinary,
                p,
                capacity,
                &raw mut written,
                &raw mut format,
                binary.as_mut_ptr()
            );
            assert!((1..=capacity).contains(&written));
            assert_eq!(binary[capacity as usize], 0xa5);
            let copy = call!(glCreateProgram);
            call!(glProgramBinary, copy, format, binary.as_ptr(), written);
            call!(glGetProgramiv, copy, gl::LINK_STATUS, &raw mut linked);
            if linked != 0 {
                call!(glGetProgramiv, copy, gl::ACTIVE_UNIFORMS, &raw mut active);
                loc = call!(glGetUniformLocation, copy, c"x".as_ptr()) as i32;
                if loc >= 0 {
                    call!(glGetUniformuiv, copy, loc, &raw mut initial);
                }
            }
            call!(glDeleteProgram, copy);
        }
        obs!(
            binary_restore,
            [linked, active, u32::from(loc >= 0), initial]
        );
        call!(glUseProgram, 0);
        call!(glDeleteProgram, p);
        call!(glDeleteFramebuffers, 1, &raw const fb);
        call!(glDeleteTextures, 1, &raw const tex);
        obs!(
            cleanup,
            [
                call!(glIsProgram, p),
                call!(glIsFramebuffer, fb),
                call!(glIsTexture, tex),
                0
            ]
        );
    });
}
