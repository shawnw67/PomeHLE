// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
#[path = "es1_extra.rs"]
mod es1_extra;
#[path = "es2_extra.rs"]
mod es2_extra;
#[path = "es3_compressed.rs"]
mod es3_compressed;
#[path = "es3_context.rs"]
mod es3_context;
#[path = "es3_draw.rs"]
mod es3_draw;
#[path = "es3_feedback.rs"]
mod es3_feedback;
#[path = "es3_layers.rs"]
mod es3_layers;
#[path = "es3_msaa.rs"]
mod es3_msaa;
#[path = "es3_transfer.rs"]
mod es3_transfer;
#[path = "es3_uniforms.rs"]
mod es3_uniforms;
#[path = "es3_values.rs"]
mod es3_values;
use super::{Gles64, Mem64};
use std::cell::RefCell;
use std::ffi::{c_void, CStr, CString};
use PomeHLE_gl_bindings::gles30 as gl;
type Handle = *mut c_void;
#[link(name = "EGL")]
extern "C" {
    fn eglGetDisplay(id: Handle) -> Handle;
    fn eglInitialize(d: Handle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglChooseConfig(
        d: Handle,
        attrs: *const i32,
        config: *mut Handle,
        size: i32,
        count: *mut i32,
    ) -> u32;
    fn eglCreatePbufferSurface(d: Handle, config: Handle, attrs: *const i32) -> Handle;
    fn eglCreateContext(d: Handle, config: Handle, shared: Handle, attrs: *const i32) -> Handle;
    fn eglMakeCurrent(d: Handle, draw: Handle, read: Handle, ctx: Handle) -> u32;
    fn eglGetProcAddress(name: *const i8) -> *const c_void;
    fn eglTerminate(d: Handle) -> u32;
    fn eglDestroyContext(d: Handle, ctx: Handle) -> u32;
    fn eglDestroySurface(d: Handle, surf: Handle) -> u32;
}
// Both APIs exercise the same EXT calls with a non-default FBO.
fn verify_discard(gles: &mut Gles64, mem: &mut Mem64, api: u8) {
    let mut call = |name: &str, args: &[u64]| {
        let mut regs = [0; 8];
        regs[..args.len()].copy_from_slice(args);
        gles.handle(name, &regs, &[1., 0., 1., 1., 0., 0., 0., 0.], &[], mem)
            .unwrap()
    };
    call("glClearColor", &[]);
    call("glClear", &[gl::COLOR_BUFFER_BIT as u64]);
    for (tag, target, count, token) in [
        ("depth", 0x8d40, 1, 0x8d00u32),
        ("empty", 0x8d40, 0, 0),
        ("count", 0x8d40, -1, 0x8d00),
        ("target", 0xffff, 1, 0x8d00),
        ("attachment", 0x8d40, 1, 0xffff),
        ("default_token", 0x8d40, 1, 0x1800),
    ] {
        let ptr = if count == 0 {
            0
        } else {
            &raw const token as u64
        };
        call("glDiscardFramebufferEXT", &[target, count as u64, ptr]);
        let err = call("glGetError", &[]);
        println!("TRACE_IOS family=gles case=es{api}_extra_discard_{tag} value=0,0,0,0,{err}");
        if tag == "depth" {
            // Only sample color after discarding depth.
            let mut rgba = [0u8; 4];
            call(
                "glReadPixels",
                &[0, 0, 1, 1, 0x1908, 0x1401, rgba.as_mut_ptr() as u64],
            );
            let err = call("glGetError", &[]);
            let [r, g, b, a] = rgba;
            println!("TRACE_IOS family=gles case=es{api}_extra_discard_color_kept value={r},{g},{b},{a},{err}");
        }
    }
    let err = call("glGetError", &[]);
    println!("TRACE_IOS family=gles case=es{api}_extra_discard_error_cleared value=0,0,0,0,{err}");
    assert_eq!(err, 0);
    assert!(gles
        .unknown
        .iter()
        .all(|name| name != "glDiscardFramebufferEXT"));
}

unsafe fn exercise() {
    let mut mem = Mem64::new_native();
    let mut gl = Gles64::new(&mut mem).unwrap();
    gl.enable_programmable();
    gl.enable_native_gles();
    gl.resize(32, 32);
    let ctx = RefCell::new((gl, mem));
    let call = |name: &str, regs: &[u64], floats: &[f32], stack: &[u64]| {
        let mut x = [0; 8];
        let mut v = [0.; 8];
        x[..regs.len()].copy_from_slice(regs);
        v[..floats.len()].copy_from_slice(floats);
        let (gl, mem) = &mut *ctx.borrow_mut();
        gl.handle(name, &x, &v, stack, mem).unwrap()
    };
    let g = |name: &str, regs: &[u64]| call(name, regs, &[], &[]);
    for what in [gl::VERSION, gl::RENDERER] {
        println!(
            "{}",
            CStr::from_ptr(g("glGetString", &[what as u64]) as *const std::ffi::c_char)
                .to_string_lossy()
        );
    }
    let mut rb = 0u32;
    let mut fb = 0u32;
    g("glGenRenderbuffers", &[1, (&mut rb as *mut u32) as u64]);
    g("glBindRenderbuffer", &[0x8d41, rb as u64]);
    assert!(ctx.borrow_mut().0.bind_present_renderbuffer());
    g("glGenFramebuffers", &[1, (&mut fb as *mut u32) as u64]);
    g("glBindFramebuffer", &[0x8d40, fb as u64]);
    g(
        "glFramebufferRenderbuffer",
        &[0x8d40, 0x8ce0, 0x8d41, rb as u64],
    );
    assert_eq!(g("glCheckFramebufferStatus", &[0x8d40]), 0x8cd5);
    g("glViewport", &[0, 0, 32, 32]);
    let mut texture = 0u32;
    g("glGenTextures", &[1, (&mut texture as *mut u32) as u64]);
    g("glBindTexture", &[0xde1, texture as u64]);
    let texel = [7u8, 8, 9, 255];
    call(
        "glTexImage2D",
        &[0xde1, 0, 0x1908, 1, 1, 0, 0x1908, 0x1401],
        &[],
        &[texel.as_ptr() as u64],
    );
    assert_eq!(g("glGetError", &[]), 0);
    // Three 12-byte rows, with 8-byte alignment and no final padding.
    let mut data = [0u8; 44];
    for y in 0..3 {
        for x in 0..3 {
            let at = y * 16 + 4 * x;
            data[at..at + 4].copy_from_slice(&[11, 22, 33 + y as u8, 255]);
        }
    }
    let mut pbo = 0u32;
    g("glGenBuffers", &[1, (&mut pbo as *mut u32) as u64]);
    g("glPixelStorei", &[gl::UNPACK_ALIGNMENT as u64, 8]);
    // The ninth argument is a byte offset with a pixel unpack buffer.
    // Neither image nor subimage may dereference it on the host CPU.
    g("glBindBuffer", &[0x88ec, pbo as u64]);
    g("glBufferData", &[0x88ec, 44, data.as_ptr() as u64, 0x88e4]);
    for fmt in [0x1906, 0x1909, 0x190a] {
        call(
            "glTexImage2D",
            &[0xde1, 0, fmt, 2, 2, 0, fmt, 0x1401],
            &[],
            &[4],
        );
        assert_eq!(g("glGetError", &[]), 0);
        call(
            "glTexSubImage2D",
            &[0xde1, 0, 0, 0, 1, 1, fmt, 0x1401],
            &[],
            &[12],
        );
        assert_eq!(g("glGetError", &[]), 0);
    }
    g("glBindBuffer", &[0x88ec, 0]);
    let read = |expected| {
        let mut pixel = [0u8; 4];
        g(
            "glReadPixels",
            &[2, 2, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr() as u64],
        );
        assert_eq!(g("glGetError", &[]), 0);
        assert_eq!(pixel, expected);
    };
    for (cpu, buffer, internal) in [
        (false, false, 0x1908),
        (false, true, 0x8058),
        (true, false, 0x1908),
        (true, true, 0x1908),
    ] {
        ctx.borrow_mut()
            .0
            .programmable
            .as_mut()
            .unwrap()
            .native_bgra = cpu.then_some(false);
        let src = data.as_ptr() as u64;
        let ptr = if buffer {
            g("glBindBuffer", &[0x88ec, pbo as u64]);
            g("glBufferData", &[0x88ec, 44, src, 0x88e4]);
            0
        } else {
            src
        };
        call(
            "glTexImage2D",
            &[0xde1, 0, internal, 3, 3, 0, 0x80e1, 0x1401],
            &[],
            &[ptr],
        );
        assert_eq!(g("glGetError", &[]), 0);
        g(
            "glFramebufferTexture2D",
            &[0x8d40, 0x8ce0, 0xde1, texture as u64, 0],
        );
        assert_eq!(g("glCheckFramebufferStatus", &[0x8d40]), 0x8cd5);
        read([35, 22, 11, 255]);
        call("glClearColor", &[], &[0., 0., 0., 1.], &[]);
        g("glClear", &[0x4000]);
        read([0, 0, 0, 255]);
        call(
            "glTexSubImage2D",
            &[0xde1, 0, 0, 0, 3, 3, 0x80e1, 0x1401],
            &[],
            &[ptr],
        );
        read([35, 22, 11, 255]);
        println!("PASS BGRA image + subimage aligned rows, cpu={cpu} PBO={buffer} internal={internal:#x} RGBA=[35,22,11,255]");
        g("glBindBuffer", &[0x88ec, 0]);
    }
    ctx.borrow_mut()
        .0
        .programmable
        .as_mut()
        .unwrap()
        .native_bgra = None;
    g("glPixelStorei", &[gl::UNPACK_ALIGNMENT as u64, 4]);
    g(
        "glFramebufferRenderbuffer",
        &[0x8d40, 0x8ce0, 0x8d41, rb as u64],
    );
    let mut spare = 0u32;
    g("glGenRenderbuffers", &[1, (&mut spare as *mut u32) as u64]);
    g("glBindRenderbuffer", &[0x8d41, spare as u64]);
    assert!(ctx.borrow_mut().0.bind_present_renderbuffer());
    // A zero block represents transparent black for RGBA, opaque black for RGB.
    let mut pvrtc = [0u8; 40];
    g("glPixelStorei", &[gl::UNPACK_SKIP_PIXELS as u64, 2]);
    g(
        "glCompressedTexImage2D",
        &[0xde1, 0, 0x8c02, 8, 8, 0, 32, pvrtc.as_ptr() as u64],
    );
    assert_eq!(g("glGetError", &[]), 0);
    g(
        "glFramebufferTexture2D",
        &[0x8d40, 0x8ce0, 0xde1, texture as u64, 0],
    );
    read([0, 0, 0, 0]);
    pvrtc[..8].fill(0xff);
    g("glBindBuffer", &[0x88ec, pbo as u64]);
    g("glBufferData", &[0x88ec, 40, pvrtc.as_ptr() as u64, 0x88e4]);
    g(
        "glCompressedTexImage2D",
        &[0xde1, 0, 0x8c00, 8, 8, 0, 32, 8],
    );
    let mut binding = 0i32;
    g(
        "glGetIntegerv",
        &[0x88ef, (&mut binding as *mut i32) as u64],
    );
    assert_eq!(binding as u32, pbo);
    g("glBindBuffer", &[0x88ec, 0]);
    g(
        "glFramebufferTexture2D",
        &[0x8d40, 0x8ce0, 0xde1, texture as u64, 0],
    );
    read([0, 0, 0, 255]);
    g(
        "glFramebufferRenderbuffer",
        &[0x8d40, 0x8ce0, 0x8d41, rb as u64],
    );
    let mut skip = 0i32;
    g(
        "glGetIntegerv",
        &[
            gl::UNPACK_SKIP_PIXELS as u64,
            (&mut skip as *mut i32) as u64,
        ],
    );
    assert_eq!(skip, 2);
    g("glPixelStorei", &[gl::UNPACK_SKIP_PIXELS as u64, 0]);
    assert_eq!(g("glGetError", &[]), 0);
    println!(
        "PASS PVRTC 4bpp RGBA client alpha=0, RGB PBO offset 8 alpha=255, unpack state restored"
    );
    let verts = [-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0];
    let cases = [
        (100,"attribute vec2 xy;void main(){gl_Position=vec4(xy,0.,1.);}","precision mediump float;void main(){gl_FragColor=vec4(1.,0.,0.,1.);}",[255u8,0,0,255]),
        (300,"#version 300 es\nin vec2 xy;void main(){gl_Position=vec4(xy,0.,1.);}","#version 300 es\nprecision mediump float;out vec4 pixel;void main(){pixel=vec4(0.,1.,0.,1.);}",[0u8,255,0,255])];
    for (version, vs, fs, color) in cases {
        let program = g("glCreateProgram", &[]);
        assert_ne!(program, 0);
        for (kind, source) in [(0x8b31, vs), (0x8b30, fs)] {
            let text = CString::new(source).unwrap();
            let ptr = text.as_ptr();
            let sh = g("glCreateShader", &[kind]);
            g("glShaderSource", &[sh, 1, (&ptr as *const _) as u64, 0]);
            g("glCompileShader", &[sh]);
            let mut ok = 0i32;
            g("glGetShaderiv", &[sh, 0x8b81, (&mut ok as *mut i32) as u64]);
            assert_eq!(ok, 1);
            g("glAttachShader", &[program, sh]);
            g("glDeleteShader", &[sh]);
        }
        g("glBindAttribLocation", &[program, 0, c"xy".as_ptr() as u64]);
        g("glLinkProgram", &[program]);
        g("glUseProgram", &[program]);
        g(
            "glVertexAttribPointer",
            &[0, 2, 0x1406, 0, 0, verts.as_ptr() as u64],
        );
        g("glEnableVertexAttribArray", &[0]);
        call("glClearColor", &[], &[0., 0., 1., 1.], &[]);
        g("glClear", &[0x4000]);
        g("glDrawArrays", &[4, 0, 3]);
        assert_eq!(g("glGetError", &[]), 0);
        g("glEnable", &[0xc11]);
        g("glBindRenderbuffer", &[0x8d41, rb as u64]);
        assert!(ctx.borrow_mut().0.mark_presented());
        let attachment = gl::COLOR_ATTACHMENT0;
        g(
            "glDiscardFramebufferEXT",
            &[0x8d40, 1, &raw const attachment as u64],
        );
        assert_eq!(g("glGetError", &[]), 0);
        g("glBindRenderbuffer", &[0x8d41, spare as u64]);
        assert!(ctx.borrow_mut().0.blit_to_window((32, 32), (0, 0, 32, 32)));
        assert_eq!(g("glIsEnabled", &[0xc11]), 1);
        g("glDisable", &[0xc11]);
        let mut binding = 0i32;
        g(
            "glGetIntegerv",
            &[0x8ca6, (&mut binding as *mut i32) as u64],
        );
        assert_eq!(binding as u32, fb);
        g("glBindFramebuffer", &[0x8ca8, 0]);
        let mut pixel = [0u8; 4];
        g(
            "glReadPixels",
            &[16, 16, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr() as u64],
        );
        assert_eq!(g("glGetError", &[]), 0);
        assert_eq!(pixel, color);
        println!("PASS GLSL ES {version} RGBA={pixel:?} framebuffer restored={binding} present-selected={rb} spare={spare}");
        g("glBindFramebuffer", &[0x8d40, fb as u64]);
        g("glDeleteProgram", &[program]);
    }
}
#[test]
#[ignore = "requires Android EGL and a native ES1 driver"]
fn es1_pixel_readback() {
    with_egl(1, || unsafe {
        crate::gles::gles11_raw::load_with(|name| {
            eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast())
        });
        crate::gles::gles1_native::check_pixel_alignment();
    });
}

#[test]
#[ignore = "requires Android EGL and an ES3 driver"]
fn gles_hardware_readback() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        exercise();
    });
}

#[test]
#[ignore = "requires Android EGL and an ES3 driver"]
fn gles_client_vertex_readback() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.resize(32, 32);
        let ctx = RefCell::new((gles, mem));
        let g = |name: &str, regs: &[u64]| {
            let mut args = [0; 8];
            args[..regs.len()].copy_from_slice(regs);
            let (gles, mem) = &mut *ctx.borrow_mut();
            gles.handle(name, &args, &[0.; 8], &[], mem).unwrap()
        };
        let program = g("glCreateProgram", &[]);
        for (kind, text) in [
            (
                0x8b31,
                c"attribute vec2 xy;void main(){gl_Position=vec4(xy,0.,1.);}",
            ),
            (
                0x8b30,
                c"precision mediump float;void main(){gl_FragColor=vec4(1.,0.,1.,1.);}",
            ),
        ] {
            let shader = g("glCreateShader", &[kind]);
            let source = [text.as_ptr()];
            g("glShaderSource", &[shader, 1, source.as_ptr() as u64, 0]);
            g("glCompileShader", &[shader]);
            g("glAttachShader", &[program, shader]);
            g("glDeleteShader", &[shader]);
        }
        g("glBindAttribLocation", &[program, 1, c"xy".as_ptr() as u64]);
        g("glLinkProgram", &[program]);
        let mut linked = 0i32;
        g(
            "glGetProgramiv",
            &[program, 0x8b82, (&raw mut linked) as u64],
        );
        assert_eq!(linked, 1);
        g("glUseProgram", &[program]);
        g("glViewport", &[0, 0, 32, 32]);

        let check_array = |ptr: u64, binding: u32, stride: u32| {
            let mut out = [123u64, u64::MAX, 456];
            g(
                "glGetVertexAttribPointerv",
                &[1, 0x8645, out.as_mut_ptr().add(1) as u64],
            );
            assert_eq!(out, [123, ptr, 456]);
            let mut binding_out = [123u32, u32::MAX, 456];
            g(
                "glGetVertexAttribiv",
                &[1, 0x889f, binding_out.as_mut_ptr().add(1) as u64],
            );
            assert_eq!(binding_out, [123, binding, 456]);
            let mut stride_out = [123f32, -1., 456.];
            g(
                "glGetVertexAttribfv",
                &[1, 0x8624, stride_out.as_mut_ptr().add(1) as u64],
            );
            assert_eq!(stride_out, [123., stride as f32, 456.]);
            assert_eq!(g("glGetError", &[]), 0);
        };
        let mut vbo = 0u32;
        let mut vao = 0u32;
        g("glGenBuffers", &[1, (&raw mut vbo) as u64]);
        g("glGenVertexArraysOES", &[1, (&raw mut vao) as u64]);
        assert_ne!(vbo, 0);
        assert_ne!(vao, 0);
        let zeroes = [0u8; 64];
        g("glBindBuffer", &[0x8892, vbo as u64]);
        g(
            "glBufferData",
            &[0x8892, 64, zeroes.as_ptr() as u64, 0x88e4],
        );
        g("glVertexAttribPointer", &[1, 2, 0x1406, 0, 8, 4]);
        check_array(4, vbo, 8);

        // The center is covered only by vertices 1..=3. Either ignoring first
        // or applying it twice selects a degenerate triangle.
        let verts = [
            [99f32, -1., -1.],
            [99., -1., -1.],
            [99., 3., -1.],
            [99., -1., 3.],
            [99., -1., 3.],
        ];
        let ptr = verts.as_ptr().cast::<f32>().add(1) as u64;
        g("glBindBuffer", &[0x8892, 0]);
        g("glVertexAttribPointer", &[1, 2, 0x1406, 0, 12, ptr]);
        check_array(ptr, 0, 12); // The attribute is still disabled.
        g("glVertexAttribPointer", &[1, 2, 0xffff, 0, 8, ptr + 12]);
        assert_eq!(g("glGetError", &[]), 0x500);
        g(
            "glVertexAttribPointer",
            &[u32::MAX as u64, 2, 0x1406, 0, 8, ptr + 12],
        );
        assert_eq!(g("glGetError", &[]), 0x501);
        check_array(ptr, 0, 12);
        g("glEnableVertexAttribArray", &[1]);

        g("glBindVertexArrayOES", &[vao as u64]);
        g("glBindBuffer", &[0x8892, vbo as u64]);
        g("glVertexAttribPointer", &[1, 2, 0x1406, 0, 8, 16]);
        g("glBindBuffer", &[0x8892, 0]);
        g("glVertexAttribPointer", &[1, 2, 0x1406, 0, 12, ptr]);
        assert_eq!(g("glGetError", &[]), 0x502); // Client arrays require VAO zero.
        check_array(16, vbo, 8);
        g("glBindVertexArrayOES", &[0]);
        g("glBindBuffer", &[0x8892, vbo as u64]);
        check_array(ptr, 0, 12);

        g("glClear", &[0x4000]);
        assert_eq!(g("glGetError", &[]), 0);
        g("glEnable", &[0xffff]); // Drawing must not consume this error.
        g("glDrawArrays", &[4, 1, 3]);
        assert_eq!(g("glGetError", &[]), 0x500);
        assert_eq!(g("glGetError", &[]), 0);
        let mut pixel = [0xa5a5a5a5u32; 3];
        g(
            "glReadPixels",
            &[
                16,
                16,
                1,
                1,
                0x1908,
                0x1401,
                pixel.as_mut_ptr().add(1) as u64,
            ],
        );
        assert_eq!(
            pixel,
            [
                0xa5a5a5a5,
                u32::from_ne_bytes([255, 0, 255, 255]),
                0xa5a5a5a5
            ]
        );
        let mut binding = 0u32;
        g("glGetIntegerv", &[0x8894, (&raw mut binding) as u64]);
        assert_eq!(binding, vbo);
        check_array(ptr, 0, 12);
        g("glBindVertexArrayOES", &[vao as u64]);
        check_array(16, vbo, 8);
        g("glBindVertexArrayOES", &[0]);
        g("glDisableVertexAttribArray", &[1]);
        g("glDeleteVertexArraysOES", &[1, (&raw const vao) as u64]);
        g("glDeleteBuffers", &[1, (&raw const vbo) as u64]);
        g("glUseProgram", &[0]);
        g("glDeleteProgram", &[program]);
        assert_eq!(g("glGetError", &[]), 0);
        println!(
            "PASS ES2 client vertices first=1 pixel={:?}, VAO/VBO and errors intact",
            pixel[1].to_ne_bytes()
        );
    });
}

#[test]
#[ignore = "requires Android EGL"]
fn gles_client_vertex_bounds() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let base = 0x5_6000_0000;
        mem.map_zeroed_range(base, 0x10000).unwrap();
        let end = base + 0x10000;
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        gles.trace_gl = true;
        let mut call = |name: &str, words: &[u64]| {
            let mut args = [0; 8];
            args[..words.len()].copy_from_slice(words);
            gles.handle(name, &args, &[0.; 8], &[0], &mut mem)
        };
        for (name, key, bytes) in [
            ("glGetVertexAttribPointerv", 0x8645, 8),
            ("glGetVertexAttribfv", 0x8626, 16),
            ("glGetVertexAttribiv", 0x8624, 4),
        ] {
            call(name, &[1, key, end - bytes]).unwrap();
            assert!(call(name, &[1, key, end - bytes + 1]).is_err());
        }
        call("glEnable", &[0xffff]).unwrap();
        call(
            "glTexImage2D",
            &[0x0de1, 0, 0x1908, 1, 1, 0, 0x1908, 0x1401],
        )
        .unwrap();
        assert_eq!(call("glGetError", &[]).unwrap(), 0x500);
        assert_eq!(call("glGetError", &[]).unwrap(), 0);
        // VBO-backed attributes still allow a client-memory index list.
        let mut vbo = 0u32;
        gl::GenBuffers(1, &mut vbo);
        gl::BindBuffer(gl::ARRAY_BUFFER, vbo);
        gl::BufferData(gl::ARRAY_BUFFER, 64, std::ptr::null(), gl::STATIC_DRAW);
        call("glVertexAttribPointer", &[1, 2, 0x1406, 0, 8, 0]).unwrap();
        call("glEnableVertexAttribArray", &[1]).unwrap();
        assert!(call("glDrawElements", &[4, 2, 0x1403, end - 2]).is_err());
        gl::BindBuffer(gl::ARRAY_BUFFER, 0);
        gl::DeleteBuffers(1, &vbo);
        // The last item ends after its final component, without stride padding.
        call("glVertexAttribPointer", &[1, 2, 0x1406, 0, 12, end - 44]).unwrap();
        call("glEnableVertexAttribArray", &[1]).unwrap();
        let indices = [1u16, 2, 3, 4];
        let ptr = indices.as_ptr() as u64;
        let check = |name: &str, words: &[u64]| gles.client_arrays.check_draw(&mem, name, words);
        assert!(check("glDrawArrays", &[4, 1, 3]).unwrap());
        assert!(check("glDrawArrays", &[4, 2, 3]).is_err());
        assert!(check("glDrawRangeElements", &[4, 1, 3, 3, 0x1403, ptr]).unwrap());
        assert!(check("glDrawRangeElements", &[4, 1, 4, 4, 0x1403, ptr]).is_err());
        assert!(check("glDrawElements", &[4, 2, 0x1403, end - 2]).is_err());
        gl::VertexAttribDivisor(1, 2);
        assert!(check("glDrawArraysInstanced", &[4, 0, 5, 8]).unwrap());
        assert!(check("glDrawArraysInstanced", &[4, 0, 5, 9]).is_err());
        gl::DisableVertexAttribArray(1);
        assert!(check("glDrawArrays", &[4, 0, 5]).unwrap());
        gl::VertexAttribDivisor(1, 0);
        gl::EnableVertexAttribArray(1);
        let mut ebo = 0u32;
        gl::GenBuffers(1, &mut ebo);
        gl::BindBuffer(gl::ELEMENT_ARRAY_BUFFER, ebo);
        gl::BufferData(
            gl::ELEMENT_ARRAY_BUFFER,
            8,
            indices.as_ptr().cast(),
            gl::STATIC_DRAW,
        );
        assert!(check("glDrawElements", &[4, 3, 0x1403, 0]).unwrap());
        assert_eq!(gl::GetError(), 0);
        let mapped = gl::MapBufferRange(gl::ELEMENT_ARRAY_BUFFER, 0, 8, gl::MAP_READ_BIT);
        assert!(!mapped.is_null());
        // The API rejects an already-mapped buffer. This must not unwind the guest.
        let draw = [4, 3, 0x1403, 0, 0, 0, 0, 0];
        gles.handle("glDrawElements", &draw, &[0.; 8], &[], &mut mem)
            .unwrap();
        assert_eq!(gl::GetError(), gl::INVALID_OPERATION);
        assert_ne!(gl::UnmapBuffer(gl::ELEMENT_ARRAY_BUFFER), 0);
        gl::DeleteBuffers(1, &ebo);
        assert_eq!(gl::GetError(), 0);
    });
}

#[cfg(target_arch = "aarch64")]
pub(crate) fn with_es3_test_context(run: impl FnOnce()) {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        run();
    });
}

fn with_egl(version: i32, run: impl FnOnce()) {
    use std::ptr::null_mut as null;
    unsafe {
        let d = eglGetDisplay(null());
        assert_ne!(eglInitialize(d, null(), null()), 0);
        let mut cfg = null();
        let mut count = 0;
        let bit = match version {
            1 => 1,
            2 => 4,
            3 => 0x40,
            _ => panic!("unsupported EGL version"),
        };
        assert_ne!(
            eglChooseConfig(
                d,
                [0x3033, 1, 0x3040, bit, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3038]
                    .as_ptr(),
                &mut cfg,
                1,
                &mut count
            ),
            0
        );
        assert_eq!(count, 1);
        let surface = eglCreatePbufferSurface(d, cfg, [0x3057, 32, 0x3056, 32, 0x3038].as_ptr());
        let ctx = eglCreateContext(d, cfg, null(), [0x3098, version, 0x3038].as_ptr());
        assert!(!surface.is_null() && !ctx.is_null());
        assert_ne!(eglMakeCurrent(d, surface, surface, ctx), 0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
        eglMakeCurrent(d, null(), null(), null());
        eglDestroyContext(d, ctx);
        eglDestroySurface(d, surface);
        eglTerminate(d);
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }
}

/// Use two fresh contexts. Sample state via the driver in both runs, so a
/// missing guest getter cannot hide a missing setter (or vice versa).
#[test]
#[ignore = "requires Android EGL and a native ES1 driver"]
fn fidelity_gles_es1() {
    use crate::gles::gles11_raw as es;
    let run = |guest: bool| {
        let mut samples = Vec::new();
        with_egl(1, || unsafe {
            es::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
            let mut mem = Mem64::new_native();
            let mut gles = Gles64::new(&mut mem).unwrap();
            gles.enable_native_gles();
            gles.resize(32, 32);
            macro_rules! invoke {
                ($id:ident($($arg:expr),*), [$($int:expr),*], [$($float:expr),*] $(, $stack:expr)?) => {
                    if guest {
                        let mut x = [0; 8];
                        let mut v = [0.; 8];
                        let regs: &[u64] = &[$($int as u64),*];
                        let floats: &[f32] = &[$($float),*];
                        x[..regs.len()].copy_from_slice(regs);
                        v[..floats.len()].copy_from_slice(floats);
                        gles.handle(concat!("gl",stringify!($id)), &x, &v, &[$($stack as u64)?], &mut mem).unwrap();
                    } else {
                        es::$id($($arg),*);
                    }
                }
            }
            macro_rules! sample {
                ($name:literal, $values:expr) => {
                    samples.push(($name, format!("{:?}", $values), es::GetError()))
                };
            }
            let floats = |pname| {
                let mut data = [0f32; 4];
                es::GetFloatv(pname, data.as_mut_ptr());
                data
            };
            let ints = |pname| {
                let mut data = [0i32; 4];
                es::GetIntegerv(pname, data.as_mut_ptr());
                data
            };
            invoke!(Viewport(2, 4, 12, 18), [2, 4, 12, 18], []);
            sample!("Viewport", ints(0xba2));
            invoke!(ClearColor(1., 0., 0.5, 1.), [], [1., 0., 0.5, 1.]);
            sample!("ClearColor", floats(0xc22));
            invoke!(Clear(0x4000), [0x4000], []);
            let mut pixel = [0u8; 4];
            es::ReadPixels(0, 0, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast());
            sample!("Clear", pixel);
            pixel.fill(0);
            invoke!(
                ReadPixels(0, 0, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().cast()),
                [0, 0, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr()],
                []
            );
            sample!("ReadPixels", pixel);

            let mut buffer = 0;
            let mut size = -1;
            es::GenBuffers(1, &mut buffer);
            es::BindBuffer(0x8892, buffer);
            es::BufferData(0x8892, 48, std::ptr::null(), 0x88e4);
            invoke!(
                GetBufferParameteriv(0x8892, 0x8764, &mut size),
                [0x8892, 0x8764, &mut size as *mut i32],
                []
            );
            sample!("GetBufferParameteriv", size);
            es::DeleteBuffers(1, &buffer);

            es::ClipPlanef(0x3000, [1f32, -1., 0., 1.].as_ptr());
            let mut plane = [0f32; 4];
            invoke!(
                GetClipPlanef(0x3000, plane.as_mut_ptr()),
                [0x3000, plane.as_mut_ptr()],
                []
            );
            sample!("GetClipPlanef", plane);
            let mut fixed = [0i32; 4];
            invoke!(
                GetClipPlanex(0x3000, fixed.as_mut_ptr()),
                [0x3000, fixed.as_mut_ptr()],
                []
            );
            sample!("GetClipPlanex", fixed);

            invoke!(LogicOp(0x150a), [0x150a], []);
            sample!("LogicOp", ints(0xbf0));
            invoke!(Normal3f(1., 0., 0.), [], [1., 0., 0.]);
            sample!("Normal3f", floats(0xb02));
            invoke!(
                MultiTexCoord4f(0x84c0, 0.5, 1., 2., 3.),
                [0x84c0],
                [0.5, 1., 2., 3.]
            );
            sample!("MultiTexCoord4f", floats(0xb03));
            invoke!(PointParameterf(0x8126, 2.), [0x8126], [2.]);
            sample!("PointParameterf", floats(0x8126));
            let factors = [1f32, 2., 3.];
            invoke!(
                PointParameterfv(0x8129, factors.as_ptr()),
                [0x8129, factors.as_ptr()],
                []
            );
            sample!("PointParameterfv", floats(0x8129));
            invoke!(SampleCoverage(0.25, 1), [1], [0.25]);
            sample!("SampleCoverage", (floats(0x80aa), ints(0x80ab)));

            // An invalid target must reach the driver and produce a GL error.
            let bytes = [0u8; 8];
            invoke!(
                CompressedTexSubImage2D(0xffff, 0, 0, 0, 4, 4, 0x83f0, 8, bytes.as_ptr().cast()),
                [0xffff, 0, 0, 0, 4, 4, 0x83f0, 8],
                [],
                bytes.as_ptr()
            );
            sample!("CompressedTexSubImage2D", ());

            invoke!(ColorMask(0, 1, 0, 1), [0, 1, 0, 1], []);
            sample!("ColorMask", ints(0xc23));
            if guest {
                assert!(gles.bind_present_renderbuffer());
                gles.blit_to_window((32, 32), (0, 0, 32, 32));
            }
            sample!("ColorMaskAfterPresent", ints(0xc23));
        });
        samples
    };
    let native = run(false);
    let guest = run(true);
    for ((case, reference, error), (other, value, actual)) in native.iter().zip(&guest) {
        assert_eq!(case, other);
        println!("TRACE_GLES case={case} native={reference} err={error:#x} guest={value} err={actual:#x} match={}", (reference,error)==(value,actual));
    }
    assert_eq!(native, guest);
}

#[test]
#[ignore = "requires Android EGL and a native ES1 driver"]
fn es1_guest_transfer_bounds() {
    use crate::gles::gles11_raw as es;
    with_egl(1, || unsafe {
        es::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_native_gles();
        // Width 1, height 2 and PACK_ALIGNMENT 8 touch exactly
        // 12 bytes. The second call would overrun the mapped page.
        let base = 0x5_6100_0000;
        mem.map_zeroed_range(base, 0x10000).unwrap();
        let end = base + 0x10000;
        es::PixelStorei(0x0d05, 8);
        // GL_MAX_VIEWPORT_DIMS writes two GLint components.
        let mut dims = [0i32; 2];
        es::GetIntegerv(0x0d3a, dims.as_mut_ptr());
        let mut query = [0x0d3a, end - 8, 0, 0, 0, 0, 0, 0];
        gles.handle("glGetIntegerv", &query, &[0.; 8], &[], &mut mem)
            .unwrap();
        assert_eq!(mem.read_u32(end - 8), Some(dims[0] as u32));
        assert_eq!(mem.read_u32(end - 4), Some(dims[1] as u32));
        query[1] = end - 4;
        assert!(gles
            .handle("glGetIntegerv", &query, &[0.; 8], &[], &mut mem)
            .is_err());
        println!("TRACE_BOUNDS MAX_VIEWPORT_DIMS={dims:?} span=8 short_rejected=true");
        let mut args = [0, 0, 1, 2, 0x1908, 0x1401, end - 12, 0];
        gles.handle("glReadPixels", &args, &[0.; 8], &[], &mut mem)
            .unwrap();
        args[6] += 1;
        assert!(gles
            .handle("glReadPixels", &args, &[0.; 8], &[], &mut mem)
            .is_err());
        let args = [0xffff, 0, 0, 0, 4, 4, 0x83f0, 8];
        assert!(gles
            .handle("glCompressedTexSubImage2D", &args, &[0.; 8], &[], &mut mem)
            .is_err());
        assert!(gles
            .handle(
                "glCompressedTexSubImage2D",
                &args,
                &[0.; 8],
                &[end - 7],
                &mut mem
            )
            .is_err());
        assert_eq!(es::GetError(), 0);
    });
}

#[test]
#[ignore = "requires Android EGL and a native ES1 driver"]
fn es1_guest_string_errors() {
    use crate::gles::gles11_raw as es;
    with_egl(1, || {
        es::load_with(|name| unsafe {
            eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast())
        });
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_native_gles();
        let mut query = |name, key| {
            let mut args = [0; 8];
            args[0] = key;
            gles.handle(name, &args, &[0.; 8], &[], &mut mem).unwrap()
        };
        let version = query("glGetString", 0x1f02);
        assert_ne!(version, 0);
        assert_eq!(query("glGetError", 0), 0);
        assert_eq!(query("glGetString", 0xffff), 0);
        assert_eq!(query("glGetString", 0x1f02), version);
        assert_eq!(query("glGetError", 0), 0x0500);
        assert_eq!(query("glGetError", 0), 0);
    });
}

/// Paired with tests/metal_fidelity/gles_probe.inc. Every call, including
/// getters and error consumption, goes through the guest dispatch surface.
#[test]
#[ignore = "requires Android EGL and an iPhone reference trace"]
fn fidelity_gles_ios() {
    use crate::gles::gles11_raw as es;
    for api in [1, 2] {
        with_egl(api, || unsafe {
            let load =
                |name: &'static str| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast());
            if api == 1 {
                es::load_with(load);
            } else {
                gl::load_with(load);
            }
            let mut mem = Mem64::new_native();
            let mut gles = Gles64::new(&mut mem).unwrap();
            if api == 2 {
                gles.enable_programmable();
            }
            gles.enable_native_gles();
            gles.resize(32, 32);
            let mut missing = false;
            macro_rules! call {
                ($name:expr, [$($x:expr),*] $(,[$($v:expr),*])? $(; $extra:expr)?) => {{
                    let ints:&[u64]=&[$($x as u64),*];
                    let floats:&[f32]=&[$($($v),*)?];
                    let mut x=[0;8];
                    let mut v=[0.;8];
                    x[..ints.len()].copy_from_slice(ints);
                    v[..floats.len()].copy_from_slice(floats);
                    gles.handle($name,&x,&v,&[$($extra as u64)?],&mut mem).unwrap_or_else(|_|{missing=true;0})
                }}
            }
            macro_rules! sample {
                ($name:ident,$data:expr) => {{
                    let values = $data;
                    let err = call!("glGetError", []);
                    let result = if std::mem::take(&mut missing) {
                        "missing".to_owned()
                    } else {
                        format!(
                            "{},{},{},{},{}",
                            values[0], values[1], values[2], values[3], err
                        )
                    };
                    println!(
                        "TRACE_IOS family=gles case=es{}_{} value={}",
                        api,
                        stringify!($name),
                        result
                    );
                }};
            }
            macro_rules! one {
                ($name:ident,$value:expr) => {
                    sample!($name, [$value as u32, 0, 0, 0])
                };
            }
            macro_rules! ints {
                ($name:ident,$key:expr) => {{
                    let mut out = [0u32; 16];
                    call!("glGetIntegerv", [$key, out.as_mut_ptr()]);
                    sample!($name, out);
                }};
            }
            macro_rules! floats {
                ($name:ident,$key:expr) => {{
                    let mut out = [0f32; 16];
                    call!("glGetFloatv", [$key, out.as_mut_ptr()]);
                    sample!($name, out.map(|x| (x * 65536.) as i32 as u32));
                }};
            }
            one!(invalid_string, (call!("glGetString", [0xffff]) == 0));
            one!(error_consumed, call!("glGetError", []));
            call!("glViewport", [2, 4, 12, 18]);
            ints!(viewport, 0xba2);
            call!("glViewport", [0, 0, -1i32, 1]);
            one!(bad_viewport, 0);
            ints!(viewport_retained, 0xba2);
            call!("glEnable", [0xffff]);
            one!(bad_enable, 0);
            call!("glPixelStorei", [0xcf5, 3]);
            one!(bad_alignment, 0);
            ints!(unpack, 0xcf5);
            call!("glSampleCoverage", [1], [0.25]);
            floats!(coverage, 0x80aa);
            ints!(invert, 0x80ab);
            call!("glDepthRangef", [], [1., 0.]);
            floats!(range, 0xb70);
            call!("glActiveTexture", [0x84c1]);
            ints!(active, 0x84e0);
            call!("glActiveTexture", [0x84c0]);
            call!("glColorMask", [0, 1, 0, 1]);
            let mut bv = [0u8; 4];
            call!("glGetBooleanv", [0xc23, bv.as_mut_ptr()]);
            sample!(mask, bv);
            call!("glColorMask", [1, 1, 1, 1]);
            call!("glEnable", [0xc11]);
            one!(scissor_enabled, call!("glIsEnabled", [0xc11]));
            call!("glScissor", [1, 0, 1, 1]);
            ints!(scissor, 0xc10);
            let mut buffer = 0u32;
            call!("glGenBuffers", [1, &mut buffer as *mut u32]);
            call!("glBindBuffer", [0x8892, buffer]);
            call!("glBufferData", [0x8892, 48, 0, 0x88e4]);
            let mut size = -1i32;
            call!(
                "glGetBufferParameteriv",
                [0x8892, 0x8764, &mut size as *mut i32]
            );
            one!(buffer_size, size);
            call!("glDeleteBuffers", [1, &buffer as *const u32]);
            ints!(buffer_deleted, 0x8894);
            let mut tex = 0u32;
            let mut fb = 0u32;
            let src = [
                11u8, 22, 33, 255, 44, 55, 66, 255, 77, 88, 99, 255, 0, 0, 0, 255,
            ];
            call!("glGenTextures", [1, &mut tex as *mut u32]);
            call!("glBindTexture", [0xde1, tex]);
            call!("glTexImage2D",[0xde1,0,0x1908,2,2,0,0x1908,0x1401]; src.as_ptr());
            let fbo = |core, oes| if api == 1 { oes } else { core };
            call!(
                fbo("glGenFramebuffers", "glGenFramebuffersOES"),
                [1, &mut fb as *mut u32]
            );
            call!(
                fbo("glBindFramebuffer", "glBindFramebufferOES"),
                [0x8d40, fb]
            );
            call!(
                fbo("glFramebufferTexture2D", "glFramebufferTexture2DOES"),
                [0x8d40, 0x8ce0, 0xde1, tex, 0]
            );
            one!(
                framebuffer,
                call!(
                    fbo("glCheckFramebufferStatus", "glCheckFramebufferStatusOES"),
                    [0x8d40]
                )
            );
            call!("glClearColor", [], [1., 0., 0.5, 1.]);
            floats!(clear_color, 0xc22);
            call!("glClearColor", [], [1., 0., 1., 1.]);
            call!("glClear", [0x4000]);
            let mut pixel = [0xa5u8; 12];
            call!("glPixelStorei", [0xd05, 8]);
            call!(
                "glReadPixels",
                [0, 0, 1, 2, 0x1908, 0x1401, pixel.as_mut_ptr()]
            );
            sample!(source, pixel);
            sample!(padding, &pixel[4..]);
            sample!(row2, &pixel[8..]);
            call!(
                "glReadPixels",
                [1, 0, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr()]
            );
            sample!(clear, pixel);
            call!(
                fbo("glDeleteFramebuffers", "glDeleteFramebuffersOES"),
                [1, &fb as *const u32]
            );
            call!("glDeleteTextures", [1, &tex as *const u32]);
            ints!(texture_deleted, 0x8069);
            if api == 1 {
                call!("glNormal3f", [], [1., 0., 0.]);
                floats!(normal, 0xb02);
                call!("glMultiTexCoord4f", [0x84c0], [0.5, 1., 2., 3.]);
                floats!(texcoord, 0xb03);
                call!("glPointParameterf", [0x8126], [2.]);
                floats!(point_min, 0x8126);
                let factors = [1f32, 2., 3.];
                call!("glPointParameterfv", [0x8129, factors.as_ptr()]);
                floats!(attenuation, 0x8129);
                call!("glLogicOp", [0x150a]);
                ints!(logic_op, 0xbf0);
                let plane = [1f32, -1., 0., 1.];
                call!("glClipPlanef", [0x3000, plane.as_ptr()]);
                let mut equation = [0u32; 4];
                call!("glGetClipPlanex", [0x3000, equation.as_mut_ptr()]);
                sample!(clip, equation);
                call!("glColor4x", [16384, 32768, 49152, 65536]);
                floats!(color_fixed, 0xb00);
                call!("glMatrixMode", [0x1700]);
                call!("glPushMatrix", []);
                ints!(stack_push, 0xba3);
                call!("glPopMatrix", []);
                call!("glPopMatrix", []);
                one!(underflow, 0);
                ints!(stack_pop, 0xba3);
            }

            call!("glScissor", [0, 0, -1i32, 1]);
            one!(bad_scissor, 0);
            ints!(scissor_retained, 0xc10);
            call!("glDisable", [0xc11]);
            one!(scissor_off, call!("glIsEnabled", [0xc11]));
            call!("glEnable", [0xbe2]);
            one!(blend_enabled, call!("glIsEnabled", [0xbe2]));
            call!("glBlendFunc", [0x302, 0x303]);
            ints!(blend_source, if api == 1 { 0xbe1 } else { 0x80c9 });
            ints!(blend_dest, if api == 1 { 0xbe0 } else { 0x80c8 });
            call!("glDepthFunc", [0x206]);
            ints!(depth_func, 0xb74);
            call!("glDepthMask", [0]);
            ints!(depth_write, 0xb72);
            call!("glClearDepthf", [], [0.25]);
            floats!(depth_clear, 0xb73);
            call!("glPolygonOffset", [], [2.5, -1.25]);
            floats!(offset_factor, 0x8038);
            floats!(offset_units, 0x2a00);
            call!("glCullFace", [0x404]);
            ints!(cull_mode, 0xb45);
            call!("glFrontFace", [0x900]);
            ints!(winding, 0xb46);
            call!("glFrontFace", [0xffff]);
            one!(bad_winding, 0);
            ints!(winding_retained, 0xb46);
            call!("glActiveTexture", [0xffff]);
            one!(bad_unit, 0);
            ints!(unit_retained, 0x84e0);

            call!("glGenBuffers", [1, &mut buffer as *mut u32]);
            call!("glBindBuffer", [0x8893, buffer]);
            one!(element_bound, call!("glIsBuffer", [buffer]));
            call!("glBufferData", [0x8893, src.len(), src.as_ptr(), 0x88e8]);
            size = -1;
            call!(
                "glGetBufferParameteriv",
                [0x8893, 0x8765, &mut size as *mut i32]
            );
            one!(element_usage, size);
            call!("glDeleteBuffers", [1, &buffer as *const u32]);
            one!(element_deleted, call!("glIsBuffer", [buffer]));
            ints!(element_binding, 0x8895);

            call!("glGenTextures", [1, &mut tex as *mut u32]);
            call!("glBindTexture", [0xde1, tex]);
            one!(texture_bound, call!("glIsTexture", [tex]));
            call!("glTexParameteri", [0xde1, 0x2801, 0x2600]);
            size = -1;
            call!(
                "glGetTexParameteriv",
                [0xde1, 0x2801, &mut size as *mut i32]
            );
            one!(min_filter, size);
            call!("glTexParameteri", [0xde1, 0x2802, 0x812f]);
            size = -1;
            call!(
                "glGetTexParameteriv",
                [0xde1, 0x2802, &mut size as *mut i32]
            );
            one!(wrap_s, size);
            call!("glTexParameteri", [0xde1, 0x2800, 0x2700]);
            one!(bad_mag, 0);
            size = -1;
            call!(
                "glGetTexParameteriv",
                [0xde1, 0x2800, &mut size as *mut i32]
            );
            one!(mag_retained, size);
            call!("glActiveTexture", [0x84c1]);
            ints!(other_binding, 0x8069);
            call!("glActiveTexture", [0x84c0]);

            call!("glTexImage2D",[0xde1,0,0x1908,2,2,0,0x1908,0x1401]; src.as_ptr());
            call!(
                fbo("glGenFramebuffers", "glGenFramebuffersOES"),
                [1, &mut fb as *mut u32]
            );
            call!(
                fbo("glBindFramebuffer", "glBindFramebufferOES"),
                [0x8d40, fb]
            );
            call!(
                fbo("glFramebufferTexture2D", "glFramebufferTexture2DOES"),
                [0x8d40, 0x8ce0, 0xde1, tex, 0]
            );
            one!(
                mask_framebuffer,
                call!(
                    fbo("glCheckFramebufferStatus", "glCheckFramebufferStatusOES"),
                    [0x8d40]
                )
            );
            call!("glColorMask", [1, 0, 1, 0]);
            call!("glClearColor", [], [1., 0., 1., 0.]);
            call!("glClear", [0x4000]);
            pixel.fill(0xa5);
            call!(
                "glReadPixels",
                [0, 0, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr()]
            );
            sample!(masked_clear, pixel);
            call!("glColorMask", [1, 1, 1, 1]);
            call!("glEnable", [0xc11]);
            call!("glScissor", [0, 1, 2, 1]);
            call!("glClearColor", [], [0., 1., 0., 1.]);
            call!("glClear", [0x4000]);
            pixel.fill(0xa5);
            call!(
                "glReadPixels",
                [0, 0, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr()]
            );
            sample!(scissor_outside, pixel);
            pixel.fill(0xa5);
            call!(
                "glReadPixels",
                [0, 1, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr()]
            );
            sample!(scissor_inside, pixel);
            call!(
                fbo("glDeleteFramebuffers", "glDeleteFramebuffersOES"),
                [1, &fb as *const u32]
            );
            call!("glDeleteTextures", [1, &tex as *const u32]);
            one!(is_texture_after_delete, call!("glIsTexture", [tex]));

            if api == 1 {
                call!("glMatrixMode", [0x1701]);
                call!("glLoadIdentity", []);
                call!("glTranslatef", [], [2., -1., 3.]);
                call!("glScalef", [], [2., 4., 8.]);
                let mut projection = [0u32; 16];
                call!("glGetFixedv", [0xba7, projection.as_mut_ptr()]);
                sample!(projection_x, projection);
                projection.fill(0);
                call!("glGetFixedv", [0xba7, projection.as_mut_ptr()]);
                sample!(projection_origin, &projection[12..]);
                call!("glClientActiveTexture", [0x84c1]);
                ints!(client_active, 0x84e1);
                call!("glEnableClientState", [0x8078]);
                one!(client_array_on, call!("glIsEnabled", [0x8078]));
                call!("glClientActiveTexture", [0x84c0]);
                one!(client_array_other, call!("glIsEnabled", [0x8078]));
                call!("glClientActiveTexture", [0x84c1]);
                call!("glDisableClientState", [0x8078]);
                one!(client_array_off, call!("glIsEnabled", [0x8078]));
                call!("glAlphaFunc", [0x204], [0.5]);
                ints!(alpha_test_func, 0xbc1);
            } else {
                call!("glBlendFuncSeparate", [1, 0, 0x304, 0x305]);
                ints!(blend_src_alpha, 0x80cb);
                ints!(blend_dst_alpha, 0x80ca);
                call!("glBlendEquationSeparate", [0x800a, 0x800b]);
                ints!(equation_rgb, 0x8009);
                ints!(equation_alpha, 0x883d);
                call!("glVertexAttrib4f", [2], [1., -1., 0.5, 2.]);
                let mut attr = [0f32; 4];
                call!("glGetVertexAttribfv", [2, 0x8626, attr.as_mut_ptr()]);
                sample!(attrib_value, attr.map(|x| (x * 65536.) as i32 as u32));
            }

            // Compare pointer identity locally. A guest address is never a trace value.
            let vertices = [0f32; 16];
            macro_rules! ptr_case {
                ($tag:ident, $key:expr, $expected:expr) => {{
                    let mut out = [0x1234usize, vertices.as_ptr() as usize, 0x5678];
                    let dst = out.as_mut_ptr().add(1);
                    if api == 1 {
                        call!("glGetPointerv", [$key, dst]);
                    } else {
                        call!("glGetVertexAttribPointerv", [3, $key, dst]);
                    }
                    sample!(
                        $tag,
                        [
                            (out[1] == $expected as usize) as u32,
                            (out[0] == 0x1234) as u32,
                            (out[2] == 0x5678) as u32,
                            0,
                        ]
                    );
                }};
            }
            macro_rules! attr_case {
                ($tag:ident, $key:expr, $expected:expr) => {{
                    let mut out = [123u32, u32::MAX, 456];
                    call!("glGetVertexAttribiv", [3, $key, out.as_mut_ptr().add(1)]);
                    sample!(
                        $tag,
                        [
                            (out[1] == $expected as u32) as u32,
                            (out[0] == 123) as u32,
                            (out[2] == 456) as u32,
                            0,
                        ]
                    );
                }};
            }
            call!("glGenBuffers", [1, &mut buffer as *mut u32]);
            call!("glBindBuffer", [0x8892, buffer]);
            call!("glBufferData", [0x8892, 64, vertices.as_ptr(), 0x88e4]);
            one!(array_storage, call!("glIsBuffer", [buffer]));
            if api == 1 {
                call!("glVertexPointer", [2, 0x1402, 8, 4]);
                ptr_case!(vertex_offset, 0x808e, 4);
                call!("glClientActiveTexture", [0x84c1]);
                call!("glTexCoordPointer", [2, 0x1406, 16, 8]);
                ptr_case!(texcoord_offset, 0x8092, 8);
                call!("glClientActiveTexture", [0x84c0]);
                call!("glTexCoordPointer", [2, 0x1406, 16, 16]);
                ptr_case!(texcoord_offset_zero_unit, 0x8092, 16);
                call!("glClientActiveTexture", [0xffff]);
                one!(bad_client_unit, 0);
                ints!(client_unit_retained, 0x84e1);
                ptr_case!(texcoord_retained, 0x8092, 16);
                call!("glClientActiveTexture", [0x84c1]);
                ptr_case!(texcoord_restored, 0x8092, 8);
                call!("glBindBuffer", [0x8892, 0]);
                ptr_case!(vertex_unbound, 0x808e, 4);
                call!("glVertexPointer", [3, 0x1406, 16, vertices.as_ptr().add(1)]);
                ptr_case!(vertex_client, 0x808e, vertices.as_ptr().add(1));
                call!("glVertexPointer", [1, 0x1406, 16, vertices.as_ptr().add(2)]);
                one!(bad_vertex_size, 0);
                ptr_case!(vertex_retained, 0x808e, vertices.as_ptr().add(1));
                call!("glNormalPointer", [0x1406, 16, vertices.as_ptr().add(3)]);
                ptr_case!(normal_client, 0x808f, vertices.as_ptr().add(3));
                call!("glColorPointer", [4, 0x1406, 16, vertices.as_ptr().add(4)]);
                ptr_case!(color_client, 0x8090, vertices.as_ptr().add(4));
                ptr_case!(bad_pointer_key, 0xffff, vertices.as_ptr());
                call!("glColor4x", [65536, 0, 32768, 16384]);
                let mut color = [123u32, 0, 0, 0, 0, 456];
                call!("glGetFixedv", [0xb00, color.as_mut_ptr().add(1)]);
                sample!(color_roundtrip, &color[1..]);
                one!(color_guards, (color[0] == 123 && color[5] == 456));
            } else {
                call!("glVertexAttribPointer", [3, 2, 0x1402, 1, 8, 4]);
                ptr_case!(attrib_offset, 0x8645, 4);
                call!("glBindBuffer", [0x8892, 0]);
                ptr_case!(attrib_unbound, 0x8645, 4);
                attr_case!(attrib_vbo, 0x889f, buffer);
                call!(
                    "glVertexAttribPointer",
                    [3, 3, 0x1406, 0, 16, vertices.as_ptr().add(1)]
                );
                ptr_case!(attrib_client, 0x8645, vertices.as_ptr().add(1));
                attr_case!(attrib_client_binding, 0x889f, 0);
                attr_case!(attrib_client_size, 0x8623, 3);
                attr_case!(attrib_client_type, 0x8625, 0x1406);
                attr_case!(attrib_client_stride, 0x8624, 16);
                attr_case!(attrib_client_normalized, 0x886a, 0);
                call!(
                    "glVertexAttribPointer",
                    [3, 5, 0x1406, 0, 16, vertices.as_ptr().add(2)]
                );
                one!(bad_attrib_size, 0);
                ptr_case!(attrib_retained, 0x8645, vertices.as_ptr().add(1));
                ptr_case!(bad_pointer_key, 0xffff, vertices.as_ptr());
                call!("glBindBuffer", [0x8892, buffer]);
                call!("glVertexAttribPointer", [3, 2, 0x1402, 1, 8, 12]);
                ptr_case!(attrib_rebound, 0x8645, 12);
                attr_case!(attrib_rebound_binding, 0x889f, buffer);
                call!("glBindBuffer", [0x8892, 0]);

                let shader = call!("glCreateShader", [0x8b31]);
                let parts = [
                    c"void main(){!".as_ptr(),
                    c"gl_Position=vec4(1.0);}".as_ptr(),
                ];
                let lengths = [12i32, -1];
                call!(
                    "glShaderSource",
                    [shader, 2, parts.as_ptr(), lengths.as_ptr()]
                );
                one!(shader_created, call!("glIsShader", [shader]));
                let mut code = [0x5au8; 10];
                let mut written = [123i32, -1, 456];
                call!(
                    "glGetShaderSource",
                    [
                        shader,
                        8,
                        written.as_mut_ptr().add(1),
                        code.as_mut_ptr().add(1)
                    ]
                );
                sample!(
                    shader_prefix,
                    [
                        written[1] as u32,
                        (&code[1..9] == b"void ma\0") as u32,
                        (code[0] == 0x5a && code[9] == 0x5a) as u32,
                        (written[0] == 123 && written[2] == 456) as u32,
                    ]
                );
                call!("glCompileShader", [shader]);
                let mut compiled = [123i32, -1, 456];
                call!(
                    "glGetShaderiv",
                    [shader, 0x8b81, compiled.as_mut_ptr().add(1)]
                );
                one!(shader_compiled, (compiled == [123, 1, 456]));
                call!("glDeleteShader", [shader]);
                one!(shader_deleted, call!("glIsShader", [shader]));
            }
            call!("glDeleteBuffers", [1, &buffer as *const u32]);
            one!(array_released, call!("glIsBuffer", [buffer]));

            if api == 2 {
                call!("glDisable", [0xbe2]);
                call!("glDisable", [0xc11]);
                call!("glDisable", [0xb44]);
                call!("glColorMask", [1, 1, 1, 1]);
                call!("glPixelStorei", [0xd05, 4]);
                call!("glViewport", [0, 0, 4, 4]);
                call!("glClearColor", [], [0., 0., 0., 1.]);
                call!("glGenTextures", [1, &raw mut tex]);
                call!("glBindTexture", [0xde1, tex]);
                call!("glTexParameteri", [0xde1, 0x2801, 0x2600]);
                call!("glTexImage2D", [0xde1, 0, 0x1908, 4, 4, 0, 0x1908, 0x1401]; 0);
                call!("glGenFramebuffers", [1, &raw mut fb]);
                call!("glBindFramebuffer", [0x8d40, fb]);
                call!("glFramebufferTexture2D", [0x8d40, 0x8ce0, 0xde1, tex, 0]);
                let mut ready = [0i32; 4];
                ready[3] = (call!("glCheckFramebufferStatus", [0x8d40]) == 0x8cd5) as i32;
                let program = call!("glCreateProgram", []);
                let sources = [
                    c"attribute vec2 xy;void main(){gl_Position=vec4(xy,0.,1.);}",
                    c"precision mediump float;void main(){gl_FragColor=vec4(1.,0.,1.,1.);}",
                ];
                for (i, source) in sources.iter().enumerate() {
                    let part = call!("glCreateShader", [if i == 0 { 0x8b31 } else { 0x8b30 }]);
                    let text = [source.as_ptr()];
                    call!("glShaderSource", [part, 1, text.as_ptr(), 0]);
                    call!("glCompileShader", [part]);
                    call!("glGetShaderiv", [part, 0x8b81, ready.as_mut_ptr().add(i)]);
                    call!("glAttachShader", [program, part]);
                    call!("glDeleteShader", [part]);
                }
                call!("glBindAttribLocation", [program, 3, c"xy".as_ptr()]);
                call!("glLinkProgram", [program]);
                call!(
                    "glGetProgramiv",
                    [program, 0x8b82, ready.as_mut_ptr().add(2)]
                );
                sample!(draw_ready, ready);
                assert_eq!(ready, [1; 4], "GLES draw setup failed");
                call!("glUseProgram", [program]);

                // Only vertices 1,2,3 cover the center. Either off-by-one is degenerate.
                let points = [
                    [99f32, -1., -1.],
                    [99., -1., -1.],
                    [99., 3., -1.],
                    [99., -1., 3.],
                    [99., -1., 3.],
                ];
                let ptr = points.as_ptr().cast::<f32>().add(1);
                let indices = [0u16, 1, 2, 3, 0];
                let mut ebo = 0u32;
                call!("glGenBuffers", [1, &raw mut buffer]);
                call!("glBindBuffer", [0x8892, buffer]);
                call!(
                    "glBufferData",
                    [
                        0x8892,
                        std::mem::size_of_val(&points),
                        points.as_ptr(),
                        0x88e4
                    ]
                );
                call!("glVertexAttribPointer", [3, 2, 0x1406, 0, 12, 16]);
                call!("glBindBuffer", [0x8892, 0]);
                call!("glVertexAttribPointer", [3, 2, 0x1406, 0, 12, ptr]);
                call!("glEnableVertexAttribArray", [3]);
                call!("glBindBuffer", [0x8892, buffer]);
                call!("glBindBuffer", [0x8893, 0]);
                macro_rules! draw_pixel {
                    ($tag:ident) => {{
                        pixel.fill(0xa5);
                        call!(
                            "glReadPixels",
                            [2, 2, 1, 1, 0x1908, 0x1401, pixel.as_mut_ptr().add(4)]
                        );
                        sample!($tag, &pixel[4..8]);
                        assert_eq!((pixel[3], pixel[8]), (0xa5, 0xa5), "GLES readback bounds");
                    }};
                }
                call!("glClear", [0x4000]);
                draw_pixel!(draw_clear);
                call!("glEnable", [0xffff]);
                call!("glDrawArrays", [4, 1, 3]);
                one!(draw_pending_error, call!("glGetError", []));
                draw_pixel!(draw_client_first);
                ptr_case!(draw_client_pointer, 0x8645, ptr);
                attr_case!(draw_client_binding, 0x889f, 0);

                call!("glClear", [0x4000]);
                call!("glDrawElements", [4, 3, 0x1403, indices.as_ptr().add(1)]);
                draw_pixel!(draw_client_indices);
                ptr_case!(draw_index_pointer, 0x8645, ptr);

                call!("glGenBuffers", [1, &raw mut ebo]);
                call!("glBindBuffer", [0x8893, ebo]);
                call!(
                    "glBufferData",
                    [
                        0x8893,
                        std::mem::size_of_val(&indices),
                        indices.as_ptr(),
                        0x88e4
                    ]
                );
                call!("glClear", [0x4000]);
                call!("glDrawElements", [4, 3, 0x1403, 2]);
                draw_pixel!(draw_ebo);
                ptr_case!(draw_ebo_pointer, 0x8645, ptr);
                let mut bindings = [0u32; 2];
                call!("glGetIntegerv", [0x8894, bindings.as_mut_ptr()]);
                call!("glGetIntegerv", [0x8895, bindings.as_mut_ptr().add(1)]);
                sample!(
                    draw_bindings,
                    [
                        (bindings[0] == buffer) as u32,
                        (bindings[1] == ebo) as u32,
                        0,
                        0
                    ]
                );

                call!("glBindBuffer", [0x8892, buffer]);
                call!("glVertexAttribPointer", [3, 2, 0x1406, 0, 12, 16]);
                call!("glBindBuffer", [0x8892, 0]);
                call!("glClear", [0x4000]);
                call!("glDrawArrays", [4, 0, 3]);
                draw_pixel!(draw_vbo);
                ptr_case!(draw_vbo_pointer, 0x8645, 16);
                attr_case!(draw_vbo_binding, 0x889f, buffer);
                call!("glDisableVertexAttribArray", [3]);
                call!("glBindBuffer", [0x8893, 0]);
                call!("glDeleteBuffers", [1, &raw const ebo]);
                call!("glDeleteBuffers", [1, &raw const buffer]);
                call!("glUseProgram", [0]);
                call!("glDeleteProgram", [program]);
                call!("glBindFramebuffer", [0x8d40, 0]);
                call!("glDeleteFramebuffers", [1, &raw const fb]);
                call!("glDeleteTextures", [1, &raw const tex]);
                one!(draw_cleanup, call!("glGetError", []));
            }
        });
    }
}
