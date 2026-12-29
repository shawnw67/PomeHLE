// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
use super::*;

#[test]
#[ignore = "requires Android EGL and a physical iPhone trace"]
fn fidelity_es3_context() {
    with_egl(3, || unsafe {
        gl::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_programmable();
        gles.enable_native_gles();
        crate::objc64::fidelity_eagl::capture(|name, [a, b, c, d], objc| {
            let mut call = |name, a, b| {
                gles.handle_in_context(objc, name, &[a, b, 0, 0, 0, 0, 0, 0], &[0.; 8], &[], &mut mem)
                    .unwrap()
            };
            let err = call("glGetError", 0, 0);
            println!("TRACE_IOS family=gles case=es3_context_{name} value={a},{b},{c},{d},{err}");
            if !matches!(name, "shared" | "switch") { return; }
            let has = |p: u64, part: &str| {
                u32::from(p != 0 && CStr::from_ptr(p as *const std::ffi::c_char).to_string_lossy().contains(part))
            };
            if name == "switch" {
                let version=has(call("glGetString",gl::VERSION.into(),0),"OpenGL ES 2.0");
                let sl=has(call("glGetString",gl::SHADING_LANGUAGE_VERSION.into(),0),"GLSL ES 1.00");
                let mut major=77i32;
                call("glGetIntegerv",gl::MAJOR_VERSION.into(),&raw mut major as u64);
                let err=call("glGetError",0,0);
                println!("TRACE_IOS family=gles case=es3_context_legacy value={major},{version},{sl},{c},{err}");
                return;
            }
        let (mut major, mut minor) = (-1i32, -1i32);
        call(
            "glGetIntegerv",
            gl::MAJOR_VERSION.into(),
            &raw mut major as u64,
        );
        call(
            "glGetIntegerv",
            gl::MINOR_VERSION.into(),
            &raw mut minor as u64,
        );
        let address = call("glGetString", gl::VERSION.into(), 0);
        let version = has(address, "OpenGL ES 3.0");
        let sl = has(
            call("glGetString", gl::SHADING_LANGUAGE_VERSION.into(), 0),
            "GLSL ES 3.00",
        );
        let err = call("glGetError", 0, 0);
        println!("TRACE_IOS family=gles case=es3_context_version value={major},{minor},{version},{sl},{err}");
        let (mut i, mut f, mut b) = (-1i64, -1f32, 255u8);
        call(
            "glGetInteger64v",
            gl::MINOR_VERSION.into(),
            &raw mut i as u64,
        );
        call("glGetFloatv", gl::MINOR_VERSION.into(), &raw mut f as u64);
        call("glGetBooleanv", gl::MINOR_VERSION.into(), &raw mut b as u64);
        let same = u32::from(address == call("glGetString", gl::VERSION.into(), 0));
        let err = call("glGetError", 0, 0);
        println!(
            "TRACE_IOS family=gles case=es3_context_typed value={},{},{b},{same},{err}",
            i as u32, f as u32
        );
        }).unwrap();
    });
}
