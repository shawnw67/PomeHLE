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
    crate::gles64::with_es3_test_context(|| check_imports().unwrap());
}

fn check_imports() -> Result<(), String> {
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
    s.gles.enable_programmable();
    s.gles.enable_native_gles();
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
    call!("_objc_storeStrong", slot, 0);
    assert_eq!(send!(class, "setCurrentContext:", 0), 1);
    Ok(())
}
