// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Exercise the native imports a game calls, including ARC storage and the
// ninth and tenth arguments of a 3D upload on the Darwin stack.
use super::*;
use PomeHLE_gl_bindings::gles30 as gl;

#[test]
#[ignore = "owns the native guest session and an Android EGL context"]
fn native_eagl_imports() {
    crate::gles64::with_es3_test_context(|| with_session(check_imports).unwrap());
}

#[test]
#[ignore = "owns the native guest session and an Android EGL context"]
fn native_eagl_present() {
    crate::gles64::with_es3_test_context(|| with_session(check_present).unwrap());
}

#[test]
#[ignore = "requires an isolated Android EGL process"]
fn native_eagl_worker_cleanup() {
    use crate::gles64::Gles64;
    crate::gles64::with_es3_test_context(|| {
        crate::gles64::init_android_host_egl();
        let before = Gles64::worker_egl_counts();
        for _ in 0..8 {
            std::thread::spawn(|| {
                let mut mem = crate::mem64::Mem64::new_native();
                let mut gl_state = Gles64::new(&mut mem).unwrap();
                gl_state.enable_programmable();
                gl_state.enable_native_gles();
                for _ in 0..2 {
                    gl_state.begin_frame().unwrap();
                    let mut value = 0;
                    unsafe {
                        gl::GetIntegerv(gl::UNPACK_ALIGNMENT, &mut value);
                    }
                    assert_eq!(value, 4);
                }
            })
            .join()
            .unwrap();
        }
        let after = Gles64::worker_egl_counts();
        let delta = std::array::from_fn::<_, 4, _>(|i| after[i] - before[i]);
        println!("worker EGL allocations and releases {delta:?}");
        assert_eq!(delta, [8, 8, delta[2], delta[2]]);
    });
}

fn with_session(probe: fn(&mut Arm64Session) -> Result<(), String>) -> Result<(), String> {
    struct Detach;
    impl Drop for Detach {
        fn drop(&mut self) {
            NATIVE_SESSION_PTR.store(std::ptr::null_mut(), Ordering::Release);
            crate::arm64_native::set_current_guest_tid(0);
        }
    }
    let image = crate::mach_o64::tests::minimal_arm64_image(&[0xd65f_03c0]);
    let mut s = Arm64Session::boot(&image)?;
    let _detach = Detach;
    crate::gles64::init_android_host_egl();
    s.gles.enable_programmable();
    s.gles.enable_native_gles();
    probe(&mut s)
}

fn check_imports(s: &mut Arm64Session) -> Result<(), String> {
    let class = s.objc.class_address("EAGLContext").unwrap();
    let msg = s.dyld.trampoline_for("_objc_msgSend", &mut s.mem)?;
    macro_rules! send {
        ($obj:expr, $sel:literal $(, $arg:expr)*) => {{
            let sel = s.objc.intern_selector(&mut s.mem, $sel)?;
            s.call_guest(msg, &[$obj, sel, $($arg as u64),*])?
        }};
    }
    macro_rules! call {
        ($name:literal $(, $arg:expr)*) => {{
            let pc = s.dyld.trampoline_for($name, &mut s.mem)?;
            s.call_guest(pc, &[$($arg as u64),*])?
        }};
    }
    let slot = STACK_BASE + 256;
    let out = slot + 16;
    let a = send!(class, "alloc");
    let a = send!(a, "initWithAPI:", 3, 0xdead_beefu64);
    let b = send!(class, "alloc");
    let b = send!(b, "initWithAPI:", 2);
    assert_ne!(a, 0);
    assert_ne!(b, 0);
    s.mem.write_u64(slot, 0).unwrap();
    call!("_objc_storeStrong", slot, a);
    call!("_objc_release", a);
    let stored = s.mem.read_u64(slot).unwrap();
    assert_eq!(stored, a);
    assert_eq!(send!(class, "setCurrentContext:", b), 1);
    s.mem.write_u64(out, 77).unwrap();
    call!("_glGetIntegerv", gl::MAJOR_VERSION, out);
    assert_eq!(s.mem.read_u64(out), Some(77));
    assert_eq!(send!(class, "setCurrentContext:", stored), 1);
    assert_eq!(send!(class, "currentContext"), a);
    assert_eq!(send!(a, "API"), 3);
    assert_eq!(call!("_glGetError"), 0);
    call!("_glGetIntegerv", gl::MAJOR_VERSION, out);
    assert_eq!(s.mem.read_u64(out), Some(3));
    let ptr = call!("_glGetString", gl::VERSION);
    assert!(read_cstr(&s.mem, ptr)?.starts_with("OpenGL ES 3.0"));
    assert_eq!(send!(class, "setCurrentContext:", b), 1);
    assert_eq!(call!("_glGetError"), gl::INVALID_ENUM as u64);
    assert_eq!(call!("_glGetError"), 0);
    assert_eq!(send!(class, "setCurrentContext:", a), 1);

    let group = send!(a, "sharegroup");
    let shared = send!(class, "alloc");
    let shared = send!(shared, "initWithAPI:sharegroup:", 3, group);
    let other = send!(class, "alloc");
    let other = send!(other, "initWithAPI:", 3);
    macro_rules! generate {
        ($name:literal) => {{
            call!($name, 1, out);
            s.mem.read_u32(out).unwrap()
        }};
    }
    let tex = generate!("_glGenTextures");
    call!("_glBindTexture", gl::TEXTURE_2D, tex);
    let buf = generate!("_glGenBuffers");
    call!("_glBindBuffer", gl::UNIFORM_BUFFER, buf);
    call!("_glBufferData", gl::UNIFORM_BUFFER, 256, 0, gl::STATIC_DRAW);
    call!("_glBindBufferBase", gl::UNIFORM_BUFFER, 1, buf);
    let sampler = generate!("_glGenSamplers");
    call!("_glBindSampler", 0, sampler);
    let vao = generate!("_glGenVertexArrays");
    call!("_glBindVertexArray", vao);
    let tf = generate!("_glGenTransformFeedbacks");
    call!("_glBindTransformFeedback", gl::TRANSFORM_FEEDBACK, tf);
    let q = generate!("_glGenQueries");
    call!("_glBeginQuery", gl::ANY_SAMPLES_PASSED, q);
    call!("_glEndQuery", gl::ANY_SAMPLES_PASSED);
    call!("_glPixelStorei", gl::UNPACK_ALIGNMENT, 1);
    let fence = call!("_glFenceSync", gl::SYNC_GPU_COMMANDS_COMPLETE, 0);
    call!("_glFinish");
    assert_eq!(call!("_glGetError"), 0);
    for (i, ctx) in [a, shared, other, a].into_iter().enumerate() {
        assert_ne!(ctx, 0);
        assert_eq!(send!(class, "setCurrentContext:", ctx), 1);
        let t = call!("_glIsTexture", tex);
        let u = call!("_glIsBuffer", buf);
        let v = call!("_glIsSampler", sampler);
        let w = call!("_glIsSync", fence);
        let err = call!("_glGetError");
        println!("TRACE_IOS family=gles case=es3_scope_objects_{i} value={t},{u},{v},{w},{err}");
        let t = call!("_glIsVertexArray", vao);
        let u = call!("_glIsTransformFeedback", tf);
        let v = call!("_glIsQuery", q);
        let err = call!("_glGetError");
        println!("TRACE_IOS family=gles case=es3_scope_containers_{i} value={t},{u},{v},0,{err}");
        call!("_glGetIntegerv", gl::UNPACK_ALIGNMENT, out);
        let align = s.mem.read_u32(out).unwrap();
        call!("_glGetIntegerv", gl::TEXTURE_BINDING_2D, out);
        let bound = u32::from(s.mem.read_u32(out) == Some(tex));
        call!("_glGetIntegeri_v", gl::UNIFORM_BUFFER_BINDING, 1, out);
        let base = u32::from(s.mem.read_u32(out) == Some(buf));
        s.mem.write_u64(out, u64::MAX).unwrap();
        call!("_glGetInteger64i_v", gl::UNIFORM_BUFFER_SIZE, 1, out);
        let size = s.mem.read_u64(out).unwrap() as u32;
        let err = call!("_glGetError");
        println!("TRACE_IOS family=gles case=es3_scope_state_{i} value={align},{bound},{base},{size},{err}");
    }
    call!("_glDeleteSync", fence);
    call!("_glPixelStorei", gl::UNPACK_ALIGNMENT, 4);

    let target = gl::TEXTURE_2D_ARRAY;
    let pixels = out + 32;
    s.mem
        .write_bytes(pixels, &std::array::from_fn::<u8, 256, _>(|i| i as u8))
        .unwrap();
    call!("_glGenTextures", 1, out);
    let texture = s.mem.read_u32(out).unwrap();
    call!("_glBindTexture", target, texture);
    for (key, n) in [
        (gl::UNPACK_ROW_LENGTH, 4),
        (gl::UNPACK_IMAGE_HEIGHT, 4),
        (gl::UNPACK_SKIP_IMAGES, 1),
        (gl::UNPACK_SKIP_PIXELS, 1),
    ] {
        call!("_glPixelStorei", key, n);
    }
    let pc = s.dyld.trampoline_for("_glTexImage3D", &mut s.mem)?;
    let mut stack = [0; 16];
    stack[0] = gl::UNSIGNED_BYTE as u64;
    stack[1] = pixels + 8;
    s.call_guest_with_stack(
        pc,
        &[
            target as u64,
            0,
            gl::RGBA8 as u64,
            2,
            2,
            3,
            0,
            gl::RGBA as u64,
        ],
        &stack,
    )?;
    assert_eq!(call!("_glGetError"), 0);
    call!("_glGenFramebuffers", 1, out);
    let fb = s.mem.read_u32(out).unwrap();
    call!("_glBindFramebuffer", gl::FRAMEBUFFER, fb);
    call!(
        "_glFramebufferTextureLayer",
        gl::FRAMEBUFFER,
        gl::COLOR_ATTACHMENT0,
        texture,
        0,
        1
    );
    call!(
        "_glReadPixels",
        0,
        0,
        1,
        1,
        gl::RGBA,
        gl::UNSIGNED_BYTE,
        out
    );
    assert_eq!(call!("_glGetError"), 0);
    // iPhone es3_layers_array_image_client_h4_s1, second layer.
    assert_eq!(s.mem.read_bytes(out, 4).unwrap(), [108, 109, 110, 111]);
    // Attach the shared image to a new, context-local FBO. Reuse neither
    // the original readback bytes nor its framebuffer binding.
    call!("_glFinish");
    assert_eq!(send!(class, "setCurrentContext:", shared), 1);
    call!("_glGetIntegerv", gl::FRAMEBUFFER_BINDING, out);
    assert_eq!(s.mem.read_u32(out), Some(0));
    let second = generate!("_glGenFramebuffers");
    call!("_glBindFramebuffer", gl::FRAMEBUFFER, second);
    call!(
        "_glFramebufferTextureLayer",
        gl::FRAMEBUFFER,
        gl::COLOR_ATTACHMENT0,
        texture,
        0,
        1
    );
    s.mem.write_u32(out, 0).unwrap();
    call!(
        "_glReadPixels",
        0,
        0,
        1,
        1,
        gl::RGBA,
        gl::UNSIGNED_BYTE,
        out
    );
    assert_eq!(call!("_glGetError"), 0);
    assert_eq!(s.mem.read_bytes(out, 4).unwrap(), [108, 109, 110, 111]);
    assert_eq!(send!(class, "setCurrentContext:", other), 1);
    assert_eq!(call!("_glIsTexture", texture), 0);
    assert_eq!(send!(class, "setCurrentContext:", a), 1);
    call!("_glGetIntegerv", gl::FRAMEBUFFER_BINDING, out);
    assert_eq!(s.mem.read_u32(out), Some(fb));
    println!("EAGL shared pixel readback and framebuffer restore passed");
    call!("_objc_storeStrong", slot, 0);
    assert_eq!(send!(class, "setCurrentContext:", 0), 1);
    Ok(())
}

// The window consumes a frame after the game has changed EAGL contexts.
// Both contexts use independent namespaces, even if the GL names coincide.
fn check_present(s: &mut Arm64Session) -> Result<(), String> {
    s.set_screen_size((32, 32));
    let class = s.objc.class_address("EAGLContext").unwrap();
    let layer_class = s.objc.class_address("CAEAGLLayer").unwrap();
    let out = STACK_BASE + 256;
    macro_rules! call {
        ($name:literal $(, $arg:expr)*) => {{
            let pc = s.dyld.trampoline_for($name, &mut s.mem)?;
            s.call_guest(pc, &[$($arg as u64),*])?
        }};
    }
    macro_rules! send {
        ($obj:expr, $sel:literal $(, $arg:expr)*) => {{
            let sel = s.objc.intern_selector(&mut s.mem, $sel)?;
            call!("_objc_msgSend", $obj, sel $(, $arg)*)
        }};
    }
    macro_rules! pixel {
        () => {{
            s.mem.write_u32(out, 0).unwrap();
            call!(
                "_glReadPixels",
                16,
                16,
                1,
                1,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                out
            );
            assert_eq!(call!("_glGetError"), 0);
            s.mem.read_u32(out).unwrap().to_le_bytes()
        }};
    }

    let a = send!(class, "alloc");
    let a = send!(a, "initWithAPI:", 3);
    let b = send!(class, "alloc");
    let b = send!(b, "initWithAPI:", 3);
    assert_ne!(a, 0);
    assert_ne!(b, 0);
    assert_ne!(send!(a, "sharegroup"), send!(b, "sharegroup"));
    for (owner, next, channel) in [(a, b, 0), (b, a, 1)] {
        assert_eq!(send!(class, "setCurrentContext:", owner), 1);
        let layer = send!(layer_class, "new");
        assert_ne!(layer, 0);
        call!("_glGenRenderbuffers", 1, out);
        let rb = s.mem.read_u32(out).unwrap();
        call!("_glBindRenderbuffer", gl::RENDERBUFFER, rb);
        assert_eq!(
            send!(
                owner,
                "renderbufferStorage:fromDrawable:",
                gl::RENDERBUFFER,
                layer
            ),
            1
        );
        call!("_glGenFramebuffers", 1, out);
        let fb = s.mem.read_u32(out).unwrap();
        call!("_glBindFramebuffer", gl::FRAMEBUFFER, fb);
        call!(
            "_glFramebufferRenderbuffer",
            gl::FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::RENDERBUFFER,
            rb
        );
        assert_eq!(
            call!("_glCheckFramebufferStatus", gl::FRAMEBUFFER),
            gl::FRAMEBUFFER_COMPLETE as u64
        );
        let mut color = [0.0_f32, 0.0, 0.0, 1.0];
        color[channel] = 1.0;
        call!("_glClearBufferfv", gl::COLOR, 0, color.as_ptr());
        let expected = color.map(|v| (v * 255.0) as u8);
        assert_eq!(pixel!(), expected);
        assert_eq!(send!(owner, "presentRenderbuffer:", gl::RENDERBUFFER), 1);

        call!("_glPixelStorei", gl::PACK_SKIP_ROWS, 1);
        assert!(!s.gles.draw_diagnostics(true).contains("present_px="));
        call!("_glGetIntegerv", gl::PACK_SKIP_ROWS, out);
        assert_eq!(s.mem.read_u32(out), Some(1));
        call!("_glPixelStorei", gl::PACK_SKIP_ROWS, 0);
        // Test both a pure context switch and guest reuse before the switch.
        if channel == 1 {
            let yellow = [1.0_f32, 1., 0., 1.];
            call!("_glClearBufferfv", gl::COLOR, 0, yellow.as_ptr());
            assert_eq!(pixel!(), [255, 255, 0, 255]);
        }
        assert_eq!(send!(class, "setCurrentContext:", next), 1);
        call!("_glBindFramebuffer", gl::FRAMEBUFFER, 0);
        let blue = [0.0_f32, 0.0, 1.0, 1.0];
        call!("_glClearBufferfv", gl::COLOR, 0, blue.as_ptr());
        assert_eq!(pixel!(), [0, 0, 255, 255]);
        call!("_glEnable", gl::SCISSOR_TEST);
        call!("_glScissor", 0, 0, 1, 1);
        assert!(s.gles.take_presented());
        assert!(s.gles.blit_to_window((32, 32), (0, 0, 32, 32)));
        assert_eq!(send!(class, "currentContext"), next);
        assert_eq!(call!("_glIsEnabled", gl::SCISSOR_TEST), 1);
        for binding in [gl::READ_FRAMEBUFFER_BINDING, gl::DRAW_FRAMEBUFFER_BINDING] {
            s.mem.write_u32(out, u32::MAX).unwrap();
            call!("_glGetIntegerv", binding, out);
            assert_eq!(s.mem.read_u32(out), Some(0));
        }
        assert_eq!(
            pixel!(),
            expected,
            "window lost the presenting context's frame"
        );
        call!("_glDisable", gl::SCISSOR_TEST);
        assert!(!s.gles.take_presented());
        assert_eq!(send!(class, "setCurrentContext:", owner), 1);
        call!("_glGetIntegerv", gl::FRAMEBUFFER_BINDING, out);
        assert_eq!(s.mem.read_u32(out), Some(fb));
        assert_eq!(
            pixel!(),
            if channel == 0 {
                expected
            } else {
                [255, 255, 0, 255]
            }
        );
    }
    assert_eq!(send!(class, "setCurrentContext:", 0), 1);
    println!("EAGL deferred presentation across independent contexts passed in both directions");
    Ok(())
}

// Exercise the imports with both programmable EAGL profiles in one session.
#[test]
#[ignore = "owns the native guest session and an Android EGL context"]
fn native_eagl_queries() {
    crate::gles64::with_es3_test_context(|| with_session(check_queries).unwrap());
}

fn check_queries(s: &mut Arm64Session) -> Result<(), String> {
    macro_rules! call {
        ($name:literal $(, $arg:expr)*) => {{
            let pc = s.dyld.trampoline_for($name, &mut s.mem)?;
            s.call_guest(pc, &[$($arg as u64),*])?
        }};
    }
    macro_rules! send {
        ($obj:expr, $sel:literal $(, $arg:expr)*) => {{
            let sel = s.objc.intern_selector(&mut s.mem, $sel)?;
            call!("_objc_msgSend", $obj, sel $(, $arg)*)
        }};
    }
    let keys = [
        gl::NUM_EXTENSIONS,
        gl::MAX_3D_TEXTURE_SIZE,
        gl::MAX_ARRAY_TEXTURE_LAYERS,
        gl::MAX_UNIFORM_BUFFER_BINDINGS,
        gl::MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS,
        gl::UNIFORM_BUFFER_BINDING,
        gl::TRANSFORM_FEEDBACK_BINDING,
        gl::TRANSFORM_FEEDBACK_ACTIVE,
        gl::TRANSFORM_FEEDBACK_PAUSED,
        gl::SAMPLER_BINDING,
        gl::PIXEL_PACK_BUFFER_BINDING,
        gl::COPY_READ_BUFFER_BINDING,
        gl::RASTERIZER_DISCARD,
        gl::MAX_DRAW_BUFFERS,
        gl::MAX_SAMPLES,
        gl::VERTEX_ARRAY_BINDING,
        gl::MAX_TEXTURE_LOD_BIAS,
        gl::MAX_COLOR_ATTACHMENTS,
    ];
    let class = s.objc.class_address("EAGLContext").unwrap();
    let out = STACK_BASE + 256;
    for api in [2, 3] {
        let obj = send!(class, "alloc");
        let ctx = send!(obj, "initWithAPI:", api);
        assert_ne!(ctx, 0);
        assert_eq!(send!(class, "setCurrentContext:", ctx), 1);
        for (i, key) in keys.into_iter().enumerate() {
            s.mem.write_u32(out, u32::MAX).unwrap();
            call!("_glGetIntegerv", key, out);
            let n = s.mem.read_u32(out).unwrap() as i32;
            let ei = call!("_glGetError");
            s.mem.write_u32(out, (-1f32).to_bits()).unwrap();
            call!("_glGetFloatv", key, out);
            let f = f32::from_bits(s.mem.read_u32(out).unwrap());
            let ef = call!("_glGetError");
            s.mem.write_u8(out, 255).unwrap();
            call!("_glGetBooleanv", key, out);
            let b = s.mem.read_u8(out).unwrap();
            let err = call!("_glGetError");
            let fields = (ei << 16) | ef;
            let single = api == 2 && key == gl::MAX_COLOR_ATTACHMENTS;
            let n = if single {
                n as u32
            } else if n < 0 {
                2
            } else {
                u32::from(n > 0)
            };
            let f = if single {
                f as i32 as u32
            } else if f < 0. {
                2
            } else {
                u32::from(f > 0.)
            };
            println!("TRACE_IOS family=gles case=es3_queries_api{api}_{i:02} value={n},{f},{b},{fields},{err}");
            if matches!(key, gl::MAX_COLOR_ATTACHMENTS | gl::MAX_TEXTURE_LOD_BIAS) {
                s.mem.write_u64(out, u64::MAX).unwrap();
                call!("_glGetInteger64v", key, out);
                let wide = s.mem.read_u64(out).unwrap() as i64;
                let negative = u32::from(wide < 0);
                let value = if single {
                    wide as u32
                } else {
                    u32::from(wide > 0)
                };
                let err = call!("_glGetError");
                println!("TRACE_IOS family=gles case=es3_queries_wide{api}_{i:02} value={value},{negative},0,0,{err}");
            }
        }
        send!(ctx, "release");
    }
    call!("_glGetIntegerv", gl::NUM_EXTENSIONS, out);
    let count = s.mem.read_u32(out).unwrap();
    let first = call!("_glGetStringi", gl::EXTENSIONS, 0);
    let last = call!("_glGetStringi", gl::EXTENSIONS, count.wrapping_sub(1));
    // SAFETY: Only pass non-null strings from glGetStringi on this live
    // native context. Extension text is stable but pointer identity need not be.
    unsafe fn same_extension(a: u64, b: u64) -> bool {
        use std::ffi::CStr;
        if a == 0 || b == 0 {
            return false;
        }
        let a = unsafe { CStr::from_ptr(a as *const _) };
        !a.is_empty() && a == unsafe { CStr::from_ptr(b as *const _) }
    }
    let again = call!("_glGetStringi", gl::EXTENSIONS, 0);
    let same = unsafe { same_extension(first, again) };
    let err = call!("_glGetError");
    println!(
        "TRACE_IOS family=gles case=es3_queries_indexed value={},{},{},{},{err}",
        u32::from(count > 0),
        u32::from(first != 0),
        u32::from(last != 0),
        u32::from(same)
    );
    for (name, key, index, valid) in [
        ("index_end", gl::EXTENSIONS, count, false),
        ("index_name", gl::VENDOR, 0, false),
        ("recover", gl::EXTENSIONS, 0, true),
    ] {
        let ptr = call!("_glGetStringi", key, index);
        let cmp = u32::from(if valid {
            unsafe { same_extension(first, ptr) }
        } else {
            ptr == 0
        });
        let err = call!("_glGetError");
        println!("TRACE_IOS family=gles case=es3_queries_{name} value={cmp},0,0,0,{err}");
    }
    assert_eq!(send!(class, "setCurrentContext:", 0), 1);
    Ok(())
}
