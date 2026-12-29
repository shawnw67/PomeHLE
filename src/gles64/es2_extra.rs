// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[test]
#[ignore = "requires Android EGL and an iPhone reference trace"]
fn fidelity_es2_extra() {
    with_egl(2, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);
        macro_rules! call {
            ($name:ident, [$($x:expr),*] $(,[$($v:expr),*])? $(; $extra:expr)?) => {{
                let ints:&[u64]=&[$($x as u64),*];
                let floats:&[f32]=&[$($($v),*)?];
                let mut x=[0;8];
                let mut v=[0.;8];
                x[..ints.len()].copy_from_slice(ints);
                v[..floats.len()].copy_from_slice(floats);
                gles.handle(stringify!($name),&x,&v,&[$($extra as u64)?],&mut mem).unwrap()
            }}
        }
        macro_rules! report {
            ($tag:expr,$a:expr,$b:expr,$c:expr,$d:expr) => {{
                let values = [$a as u32, $b as u32, $c as u32, $d as u32];
                let err = call!(glGetError, []);
                println!(
                    "TRACE_IOS family=gles case=es2_extra_{} value={},{},{},{},{}",
                    $tag, values[0], values[1], values[2], values[3], err
                );
            }};
        }
        macro_rules! draw {
            ($tag:expr) => {{
                let mut p = [1u8, 0, 0, 0, 0, 2];
                call!(glDrawArrays, [gl::TRIANGLES, 0, 3]);
                call!(
                    glReadPixels,
                    [
                        2,
                        2,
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

        let tex = gl::TEXTURE_2D;
        let fbo = gl::FRAMEBUFFER;
        let rbo = gl::RENDERBUFFER;
        let byte = gl::UNSIGNED_BYTE;
        call!(glDisable, [gl::DITHER]);
        call!(glViewport, [0, 0, 4, 4]);
        let mut textures = [0u32; 2];
        let (mut fb, mut depth, mut vbo) = (0u32, 0u32, 0u32);
        call!(glGenTextures, [2, textures.as_mut_ptr()]);
        call!(glBindTexture, [tex, textures[0]]);
        call!(glTexImage2D,[tex,0,gl::RGBA,4,4,0,gl::RGBA,byte];0);
        call!(glGenFramebuffers, [1, &raw mut fb]);
        call!(glBindFramebuffer, [fbo, fb]);
        call!(
            glFramebufferTexture2D,
            [fbo, gl::COLOR_ATTACHMENT0, tex, textures[0], 0]
        );
        call!(glGenRenderbuffers, [1, &raw mut depth]);
        call!(glBindRenderbuffer, [rbo, depth]);
        call!(glRenderbufferStorage, [rbo, gl::DEPTH_COMPONENT16, 4, 4]);
        call!(
            glFramebufferRenderbuffer,
            [fbo, gl::DEPTH_ATTACHMENT, rbo, depth]
        );
        let mut meta = [0i32; 4];
        let obj = gl::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME;
        call!(
            glGetFramebufferAttachmentParameteriv,
            [fbo, gl::COLOR_ATTACHMENT0, obj, &raw mut meta[0]]
        );
        call!(
            glGetFramebufferAttachmentParameteriv,
            [fbo, gl::DEPTH_ATTACHMENT, obj, &raw mut meta[1]]
        );
        call!(
            glGetRenderbufferParameteriv,
            [rbo, gl::RENDERBUFFER_WIDTH, &raw mut meta[2]]
        );
        call!(
            glGetRenderbufferParameteriv,
            [rbo, gl::RENDERBUFFER_HEIGHT, &raw mut meta[3]]
        );
        report!(
            "attachments",
            meta[0] as u32 == textures[0],
            meta[1] as u32 == depth,
            meta[2],
            meta[3]
        );

        let program = call!(glCreateProgram, []);
        let mut ready = [0i32; 4];
        ready[3] =
            (call!(glCheckFramebufferStatus, [fbo]) == gl::FRAMEBUFFER_COMPLETE as u64) as i32;
        for (i,(kind,src)) in [
            (gl::VERTEX_SHADER,c"attribute vec2 p;uniform mat2 m;uniform float z;void main(){gl_Position=vec4(m*p,z,1.);}"),
            (gl::FRAGMENT_SHADER,c"precision mediump float;uniform sampler2D s;uniform vec2 uv;uniform vec4 tint;void main(){gl_FragColor=texture2D(s,uv)*tint;}")
        ].into_iter().enumerate(){
            let shader=call!(glCreateShader,[kind]);
            let src=src.as_ptr();
            call!(glShaderSource,[shader,1,&raw const src,0]);
            call!(glCompileShader,[shader]);
            call!(glGetShaderiv,[shader,gl::COMPILE_STATUS,&raw mut ready[i]]);
            call!(glAttachShader,[program,shader]);
            call!(glDeleteShader,[shader]);
        }
        call!(glBindAttribLocation, [program, 1, c"p".as_ptr()]);
        call!(glLinkProgram, [program]);
        call!(
            glGetProgramiv,
            [program, gl::LINK_STATUS, &raw mut ready[2]]
        );
        report!("ready", ready[0], ready[1], ready[2], ready[3]);
        assert_eq!(ready, [1; 4]);
        call!(glUseProgram, [program]);
        let tri = [-1f32, -1., 3., -1., -1., 3.];
        call!(glGenBuffers, [1, &raw mut vbo]);
        call!(glBindBuffer, [gl::ARRAY_BUFFER, vbo]);
        call!(
            glBufferData,
            [
                gl::ARRAY_BUFFER,
                std::mem::size_of_val(&tri),
                tri.as_ptr(),
                gl::STATIC_DRAW
            ]
        );
        call!(glVertexAttribPointer, [1, 2, gl::FLOAT, 0, 0, 0]);
        call!(glEnableVertexAttribArray, [1]);
        let [m, z, s, uv, tint, absent] = [c"m", c"z", c"s", c"uv", c"tint", c"absent"]
            .map(|name| call!(glGetUniformLocation, [program, name.as_ptr()]) as i32);
        report!(
            "uniforms",
            m >= 0 && z >= 0,
            s >= 0 && uv >= 0,
            tint >= 0,
            absent == -1
        );
        let matrix = [1f32, 2., 3., 4.];
        let identity = [1f32, 0., 0., 1.];
        let white = [1f32; 4];
        let mut out = [9f32, 0., 0., 0., 0., 8.];
        call!(glUniformMatrix2fv, [m, 1, 0, matrix.as_ptr()]);
        call!(glGetUniformfv, [program, m, &raw mut out[1]]);
        report!("matrix", out[1], out[2], out[3], out[4]);
        call!(glUniformMatrix2fv, [m, 1, 0, identity.as_ptr()]);
        call!(glUniform1i, [s, 1]);
        let mut sampler = [7i32, -1, 9];
        call!(glGetUniformiv, [program, s, &raw mut sampler[1]]);
        report!(
            "guards",
            out[0] == 9. && out[5] == 8.,
            sampler[0] == 7,
            sampler[1],
            sampler[2] == 9
        );
        call!(glUniform4f, [tint], [1., 0.5, 0.25, 0.]);
        call!(glUniform2f, [tint], [1., 1.]);
        report!("wrong_shape", 0, 0, 0, 0);
        call!(glUniform4f, [-1i32], [0., 0., 0., 0.]);
        call!(glGetUniformfv, [program, tint, &raw mut out[1]]);
        report!(
            "tint_retained",
            out[1] * 4.,
            out[2] * 4.,
            out[3] * 4.,
            out[4] * 4.
        );
        call!(glUniform4fv, [tint, 1, white.as_ptr()]);
        call!(glActiveTexture, [gl::TEXTURE1]);
        call!(glBindTexture, [tex, textures[1]]);
        call!(glTexParameteri, [tex, gl::TEXTURE_MIN_FILTER, gl::NEAREST]);
        call!(glTexParameteri, [tex, gl::TEXTURE_MAG_FILTER, gl::NEAREST]);
        call!(glPixelStorei, [gl::UNPACK_ALIGNMENT, 8]);
        let texels = [
            17u8, 33, 55, 77, 91, 115, 132, 198, 43, 83, 127, 171, 187, 211, 245, 255,
        ];
        let patch = [211u8, 19, 97, 233];
        const ALPHA: u32 = 0x1906;
        const LUMINANCE: u32 = 0x1909;
        const LA: u32 = 0x190a;
        for (tag, fmt) in [
            ("alpha", ALPHA),
            ("luminance", LUMINANCE),
            ("la", LA),
            ("rgb", gl::RGB),
            ("rgba", gl::RGBA),
        ] {
            call!(glTexImage2D,[tex,0,fmt,2,2,0,fmt,byte];texels.as_ptr());
            call!(glUniform2f, [uv], [0.75, 0.75]);
            draw!(format_args!("{tag}_row"));
            call!(glTexSubImage2D,[tex,0,0,0,1,1,fmt,byte];patch.as_ptr());
            call!(glUniform2f, [uv], [0.25, 0.25]);
            draw!(format_args!("{tag}_patch"));
            call!(glUniform2f, [uv], [0.25, 0.75]);
            draw!(format_args!("{tag}_retained"));
        }
        call!(glGetIntegerv, [gl::UNPACK_ALIGNMENT, &raw mut meta[0]]);
        report!("unpack", meta[0], 0, 0, 0);
        call!(glTexImage2D,[tex,0,gl::RGBA,2,2,0,ALPHA,byte];texels.as_ptr());
        report!("mixed_format", 0, 0, 0, 0);
        draw!("mixed_retained");
        call!(glTexImage2D,[tex,0,LUMINANCE,2,2,1,LUMINANCE,byte];texels.as_ptr());
        report!("nonzero_border", 0, 0, 0, 0);
        draw!("border_retained");
        call!(glTexImage2D,[tex,0,LA,2,2,0,LA,byte];0);
        call!(glTexSubImage2D,[tex,0,0,0,2,2,LA,byte];texels.as_ptr());
        let error = call!(glGetError, []);
        report!("allocate_then_write", error, 0, 0, 0);
        if error == 0 {
            draw!("allocated_pixel");
        } else {
            report!("allocated_pixel", 0, 0, 0, error);
        }
        call!(glClearColor, [], [0., 1., 0., 1.]);
        call!(glClear, [gl::COLOR_BUFFER_BIT]);
        call!(glCopyTexImage2D, [tex, 0, gl::RGBA, 0, 0, 2, 2, 0]);
        call!(glGenerateMipmap, [tex]);
        call!(glClearColor, [], [0., 0., 1., 1.]);
        call!(glClear, [gl::COLOR_BUFFER_BIT]);
        call!(glCopyTexSubImage2D, [tex, 0, 1, 0, 0, 0, 1, 1]);
        let coord = [0.75f32, 0.25];
        call!(glUniform2fv, [uv, 1, coord.as_ptr()]);
        draw!("copy_patch");
        call!(glUniform2f, [uv], [0.25, 0.25]);
        draw!("copy_original");
        call!(glEnable, [gl::BLEND]);
        call!(glBlendFuncSeparate, [gl::ONE, gl::ONE, gl::ZERO, gl::ONE]);
        call!(glClearColor, [], [1., 0., 0., 0.]);
        call!(glClear, [gl::COLOR_BUFFER_BIT]);
        draw!("blend_add");
        call!(
            glBlendEquationSeparate,
            [gl::FUNC_REVERSE_SUBTRACT, gl::FUNC_ADD]
        );
        draw!("blend_reverse");
        call!(glDisable, [gl::BLEND]);
        call!(glEnable, [gl::DEPTH_TEST]);
        call!(glClearDepthf, [], [0.5]);
        call!(glClear, [gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT]);
        call!(glUniform1f, [z], [0.5]);
        draw!("depth_fail");
        call!(glUniform1f, [z], [-0.5]);
        draw!("depth_pass");
        call!(glUniform2fv, [uv, 1, coord.as_ptr()]);
        draw!("depth_equal_blocked");
        call!(glDepthFunc, [gl::LEQUAL]);
        draw!("depth_equal_pass");
        verify_discard(&mut gles, &mut mem, 2);
        call!(glUseProgram, [0]);
        call!(glDeleteProgram, [program]);
        call!(glDeleteBuffers, [1, &raw const vbo]);
        call!(glDeleteFramebuffers, [1, &raw const fb]);
        call!(glDeleteRenderbuffers, [1, &raw const depth]);
        call!(glDeleteTextures, [2, textures.as_ptr()]);
        report!("cleanup", 0, 0, 0, 0);
    });
}
