// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Mirror tests/metal_fidelity/es3_threads.inc through guest imports on two
// real host threads. The window borrows the session only while the worker is parked.
use super::*;
use crate::arm64_native::{call_native_guest_frame, set_current_guest_tid, NativeCallFrame};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use PomeHLE_gl_bindings::gles30 as gl;

#[test]
#[ignore = "owns the native guest session and Android EGL contexts"]
fn native_eagl_threads() {
    crate::gles64::with_es3_test_context(|| with_contexts(true, check_threads).unwrap());
}

#[test]
#[ignore = "owns the native guest session and Android EGL contexts"]
fn native_eagl_worker_present() {
    crate::gles64::with_es3_test_context(|| with_contexts(false, check_present).unwrap());
}

// Resolve all entry points before either thread starts rendering.
macro_rules! imports {
    ($($name:ident),* $(,)?) => {
        #[allow(non_snake_case)]
        struct Imports {
            class: u64,
            current: u64,
            set: u64,
            $($name: u64,)*
        }
        impl Imports {
            fn resolve(s: &mut Arm64Session) -> Result<Self, String> {
                Ok(Self {
                    class: s.objc.class_address("EAGLContext").unwrap(),
                    current: s.objc.intern_selector(&mut s.mem, "currentContext")?,
                    set: s.objc.intern_selector(&mut s.mem, "setCurrentContext:")?,
                    $($name: s.dyld.trampoline_for(concat!("_", stringify!($name)), &mut s.mem)?,)*
                })
            }
        }
    };
}

imports! {
    objc_msgSend, glGenTextures, glBindTexture, glTexStorage2D, glGenFramebuffers,
    glBindFramebuffer, glFramebufferTexture2D, glCheckFramebufferStatus,
    glCreateProgram, glCreateShader, glShaderSource, glCompileShader,
    glAttachShader, glDeleteShader, glLinkProgram, glGetProgramiv, glUseProgram,
    glGetUniformLocation, glViewport, glPixelStorei, glGetError, glUniform4fv,
    glDrawArrays, glFenceSync, glFlush, glIsSync, glGetSynciv, glWaitSync,
    glReadPixels, glFinish, glIsTexture, glGetIntegerv, glDeleteSync,
    glDeleteFramebuffers, glDeleteTextures, glDeleteProgram, glIsFramebuffer,
    glGenRenderbuffers, glBindRenderbuffer, glFramebufferRenderbuffer,
    glClearBufferfv, glDeleteRenderbuffers,
    glGenBuffers, glBindBuffer, glBufferData, glBufferSubData, glGetBufferParameteriv,
    glMapBufferRange, glUnmapBuffer, glIsBuffer, glDeleteBuffers,
    glGenSamplers, glBindSampler, glSamplerParameteri, glGetSamplerParameteriv,
    glIsSampler, glDeleteSamplers, glClientWaitSync, glIsProgram, glUniform1ui,
    glGetUniformuiv,
}

#[derive(Clone, Copy, Default)]
struct Objects {
    texture: u32,
    fb: u32,
    program: u32,
    color: i32,
    fence: u64,
}

type Rows = [[u32; 5]; 10];

macro_rules! call {
    ($api:ident,$name:ident $(, $arg:expr)* $(,)?) => {{
        let mut frame = NativeCallFrame::default();
        let args: &[u64] = &[$($arg as u64),*];
        frame.x[..args.len()].copy_from_slice(args);
        // SAFETY: all entries are live session trampolines. Arguments
        // fit x0..x7 and pointees are local to this synchronous call.
        unsafe { call_native_guest_frame($api.$name, &mut frame) };
        frame.x[0]
    }};
}

mod sharing;

fn render_lane(
    api: &Imports,
    i: usize,
    tid: u64,
    contexts: [u64; 2],
    tx: Sender<Objects>,
    rx: Receiver<Objects>,
) -> Rows {
    set_current_guest_tid(tid);
    let meet = |objects| {
        tx.send(objects).expect("other renderer stopped");
        rx.recv_timeout(Duration::from_secs(8))
            .expect("renderer rendezvous")
    };
    let current = || call!(api, objc_msgSend, api.class, api.current);
    let set = |ctx: u64| call!(api, objc_msgSend, api.class, api.set, ctx) as u32;
    let error = || call!(api, glGetError) as u32;
    let attach = |tex: u32| {
        call!(
            api,
            glFramebufferTexture2D,
            gl::FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::TEXTURE_2D,
            tex,
            0
        );
    };
    let pixel = || {
        let mut px = [0u8; 4];
        call!(
            api,
            glReadPixels,
            1,
            1,
            1,
            1,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            px.as_mut_ptr()
        );
        let [r, g, b, a] = px.map(u32::from);
        [r, g, b, a, error()]
    };
    let draw = |loc: i32, blue: bool| {
        let rgba = [
            u8::from(i == 0) as f32,
            u8::from(i == 1) as f32,
            u8::from(blue) as f32,
            1.0,
        ];
        call!(api, glUniform4fv, loc, 1, rgba.as_ptr());
        call!(api, glDrawArrays, gl::TRIANGLES, 0, 3);
    };
    let mut rows = [[0; 5]; 10];
    let mut me = Objects::default();
    let [a, b] = contexts;
    rows[0][0] = u32::from(current() == 0);
    rows[0][1] = set(a);
    assert_ne!(rows[0][1], 0, "lane {i} initial bind");
    rows[0][2] = u32::from(current() == a);
    call!(api, glGenTextures, 1, &raw mut me.texture);
    call!(api, glBindTexture, gl::TEXTURE_2D, me.texture);
    call!(api, glTexStorage2D, gl::TEXTURE_2D, 1, gl::RGBA8, 4, 4);
    call!(api, glGenFramebuffers, 1, &raw mut me.fb);
    call!(api, glBindFramebuffer, gl::FRAMEBUFFER, me.fb);
    attach(me.texture);
    rows[0][3] = u32::from(
        call!(api, glCheckFramebufferStatus, gl::FRAMEBUFFER) as u32 == gl::FRAMEBUFFER_COMPLETE,
    );
    let vs=c"#version 300 es\nvoid main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);}";
    let fs=c"#version 300 es\nprecision highp float;uniform vec4 color;out vec4 c;void main(){c=color;}";
    me.program = call!(api, glCreateProgram) as u32;
    for (stage, source) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)] {
        let shader = call!(api, glCreateShader, stage);
        let ptr = source.as_ptr();
        call!(api, glShaderSource, shader, 1, &raw const ptr, 0);
        call!(api, glCompileShader, shader);
        call!(api, glAttachShader, me.program, shader);
        call!(api, glDeleteShader, shader);
    }
    call!(api, glLinkProgram, me.program);
    let mut linked = 0i32;
    call!(
        api,
        glGetProgramiv,
        me.program,
        gl::LINK_STATUS,
        &raw mut linked
    );
    assert_ne!(linked, 0, "lane {i} link failed, error {}", error());
    call!(api, glUseProgram, me.program);
    me.color = call!(api, glGetUniformLocation, me.program, c"color".as_ptr()) as i32;
    call!(api, glViewport, 0, 0, 4, 4);
    call!(
        api,
        glPixelStorei,
        gl::UNPACK_ALIGNMENT,
        if i == 0 { 1 } else { 8 }
    );
    rows[0][4] = error();
    meet(me);
    for k in 0..16 {
        draw(me.color, k & 1 == 0);
    }
    me.fence = call!(api, glFenceSync, gl::SYNC_GPU_COMMANDS_COMPLETE, 0);
    call!(api, glFlush);
    let peer = meet(me);
    assert!(me.fence != 0 && peer.fence != 0);
    let (mut n, mut condition, mut kind) = (0u32, 0u32, 0u32);
    let valid = call!(api, glIsSync, peer.fence) as u32;
    call!(
        api,
        glGetSynciv,
        peer.fence,
        gl::SYNC_CONDITION,
        1,
        &raw mut n,
        &raw mut condition
    );
    call!(
        api,
        glGetSynciv,
        peer.fence,
        gl::OBJECT_TYPE,
        1,
        &raw mut n,
        &raw mut kind
    );
    call!(api, glWaitSync, peer.fence, 0, u64::MAX);
    rows[1] = [valid, condition, kind, n, error()];
    rows[2] = pixel();
    attach(peer.texture);
    rows[3] = pixel();
    attach(me.texture);
    call!(api, glFinish);
    rows[4][0] = call!(api, glIsTexture, peer.texture) as u32;
    rows[4][1] = u32::from(current() == a);
    rows[4][4] = error();
    if i == 0 {
        // Leave an error pending for the next thread to consume.
        call!(api, glPixelStorei, gl::UNPACK_ALIGNMENT, 3);
    }
    rows[4][2] = set(0);
    rows[4][3] = u32::from(current() == 0);
    meet(me);
    rows[5][0] = set(b);
    assert_ne!(rows[5][0], 0, "lane {i} rebind");
    rows[5][1] = u32::from(current() == b);
    let get = |name: u32| {
        let mut out = 0u32;
        call!(api, glGetIntegerv, name, &raw mut out);
        out
    };
    rows[5][2] = u32::from(get(gl::FRAMEBUFFER_BINDING) == peer.fb);
    rows[5][3] = u32::from(get(gl::TEXTURE_BINDING_2D) == peer.texture);
    rows[5][4] = error();
    let program = get(gl::CURRENT_PROGRAM);
    let align = get(gl::UNPACK_ALIGNMENT);
    let mut v = [0u32; 4];
    call!(api, glGetIntegerv, gl::VIEWPORT, v.as_mut_ptr());
    rows[6] = [
        u32::from(program == peer.program),
        align,
        v[2],
        v[3],
        error(),
    ];
    rows[7] = pixel();
    draw(peer.color, true);
    rows[8] = pixel();
    call!(api, glDeleteSync, peer.fence);
    call!(api, glDeleteFramebuffers, 1, &raw const peer.fb);
    call!(api, glDeleteTextures, 1, &raw const peer.texture);
    call!(api, glUseProgram, 0);
    call!(api, glDeleteProgram, peer.program);
    rows[9][0] = call!(api, glIsTexture, peer.texture) as u32;
    rows[9][1] = call!(api, glIsFramebuffer, peer.fb) as u32;
    rows[9][4] = error();
    rows[9][2] = set(0);
    rows[9][3] = u32::from(current() == 0);
    rows
}

fn with_contexts(
    shared: bool,
    run: fn(&mut Arm64Session, &Imports, [u64; 2], u64) -> Result<(), String>,
) -> Result<(), String> {
    struct Detach;
    impl Drop for Detach {
        fn drop(&mut self) {
            NATIVE_SESSION_PTR.store(std::ptr::null_mut(), Ordering::Release);
            set_current_guest_tid(0);
        }
    }
    let image = crate::mach_o64::tests::minimal_arm64_image(&[0xd65f_03c0]);
    let mut s = Box::new(Arm64Session::boot(&image)?);
    let _detach = Detach;
    crate::gles64::init_android_host_egl();
    s.gles.enable_programmable();
    s.gles.enable_native_gles();
    let api = Imports::resolve(&mut s)?;
    macro_rules! send {
        ($obj:expr, $sel:literal $(, $arg:expr)*) => {{
            let sel = s.objc.intern_selector(&mut s.mem, $sel)?;
            s.call_guest(api.objc_msgSend, &[$obj, sel, $($arg as u64),*])?
        }};
    }
    let a = send!(api.class, "alloc");
    let a = send!(a, "initWithAPI:", 3);
    let b = send!(api.class, "alloc");
    let b = if shared {
        let group = send!(a, "sharegroup");
        assert_ne!(group, 0);
        send!(b, "initWithAPI:sharegroup:", 3, group)
    } else {
        let ctx = send!(b, "initWithAPI:", 3);
        assert_ne!(send!(a, "sharegroup"), send!(ctx, "sharegroup"));
        ctx
    };
    assert!(a != 0 && b != 0 && a != b);
    let worker_tid = s.alloc_heap(4096, 16)?;
    assert!(s.current_thread != 0 && worker_tid != s.current_thread);
    run(&mut s, &api, [a, b], worker_tid)?;
    if let Some(error) = s.native_failure.get() {
        return Err(error.clone());
    }
    send!(a, "release");
    send!(b, "release");
    Ok(())
}

fn check_threads(
    s: &mut Arm64Session,
    api: &Imports,
    [a, b]: [u64; 2],
    worker_tid: u64,
) -> Result<(), String> {
    let main_tid = s.current_thread;
    let (left_tx, left_rx) = channel();
    let (right_tx, right_rx) = channel();
    NATIVE_SESSION_PTR.store(&mut *s, Ordering::Release);
    let lanes = std::thread::scope(|scope| {
        let worker =
            scope.spawn(move || render_lane(api, 1, worker_tid, [b, a], right_tx, left_rx));
        let main = render_lane(api, 0, main_tid, [a, b], left_tx, right_rx);
        [main, worker.join().unwrap()]
    });
    let tags = [
        "setup", "sync", "own", "peer", "release", "acquire", "state", "kept", "draw", "end",
    ];
    for (i, rows) in lanes.into_iter().enumerate() {
        for (tag, [a, b, c, d, e]) in tags.into_iter().zip(rows) {
            println!("TRACE_IOS family=gles case=es3_threads_{tag}_{i} value={a},{b},{c},{d},{e}");
        }
    }
    Ok(())
}

fn check_present(
    s: &mut Arm64Session,
    api: &Imports,
    [window, renderer]: [u64; 2],
    tid: u64,
) -> Result<(), String> {
    s.set_screen_size((32, 32));
    let layer_class = s.objc.class_address("CAEAGLLayer").unwrap();
    let new = s.objc.intern_selector(&mut s.mem, "new")?;
    let release = s.objc.intern_selector(&mut s.mem, "release")?;
    let layer = s.call_guest(api.objc_msgSend, &[layer_class, new])?;
    assert_ne!(layer, 0);
    let storage = s
        .objc
        .intern_selector(&mut s.mem, "renderbufferStorage:fromDrawable:")?;
    let present = s.objc.intern_selector(&mut s.mem, "presentRenderbuffer:")?;
    let before = crate::gles64::Gles64::worker_egl_counts();
    let (ready, receive) = channel::<()>();
    let (resume, wait) = channel::<()>();
    let timeout = Duration::from_secs(8);
    let frames = [[255u8, 0, 0, 255], [0, 255, 0, 255]];
    let pixel = || {
        let mut px = [0u8; 4];
        call!(
            api,
            glReadPixels,
            16,
            16,
            1,
            1,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            px.as_mut_ptr()
        );
        assert_eq!(call!(api, glGetError), 0);
        px
    };
    std::thread::scope(move |scope| {
        NATIVE_SESSION_PTR.store(s, Ordering::Release);
        assert_eq!(call!(api, objc_msgSend, api.class, api.set, window), 1);
        let worker = scope.spawn(move || {
            set_current_guest_tid(tid);
            let pause = || {
                ready.send(()).unwrap();
                wait.recv_timeout(timeout).expect("window stalled");
            };
            assert_eq!(call!(api, objc_msgSend, api.class, api.set, renderer), 1);
            let (mut rb, mut fb) = (0u32, 0u32);
            call!(api, glGenRenderbuffers, 1, &raw mut rb);
            call!(api, glBindRenderbuffer, gl::RENDERBUFFER, rb);
            pause();
            assert_eq!(
                call!(
                    api,
                    objc_msgSend,
                    renderer,
                    storage,
                    gl::RENDERBUFFER,
                    layer
                ),
                1
            );
            call!(api, glGenFramebuffers, 1, &raw mut fb);
            call!(api, glBindFramebuffer, gl::FRAMEBUFFER, fb);
            call!(
                api,
                glFramebufferRenderbuffer,
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::RENDERBUFFER,
                rb
            );
            assert_eq!(
                call!(api, glCheckFramebufferStatus, gl::FRAMEBUFFER) as u32,
                gl::FRAMEBUFFER_COMPLETE
            );
            for color in frames {
                let rgba = color.map(|v| f32::from(v) / 255.0);
                call!(api, glClearBufferfv, gl::COLOR, 0, rgba.as_ptr());
                // Leave the GPU work pending. Presentation must make it visible.
                pause();
                assert_eq!(
                    call!(api, objc_msgSend, renderer, present, gl::RENDERBUFFER),
                    1
                );
                // Start the next frame before the window has consumed this one.
                // A published frame must not alias guest-writable storage.
                let next = [1f32, 1., 0., 1.];
                call!(api, glClearBufferfv, gl::COLOR, 0, next.as_ptr());
                call!(api, glFinish);
                pause();
                assert_eq!(call!(api, objc_msgSend, api.class, api.current), renderer);
                assert_eq!(pixel(), [255, 255, 0, 255], "worker framebuffer changed");
            }
            call!(api, glDeleteFramebuffers, 1, &raw const fb);
            call!(api, glDeleteRenderbuffers, 1, &raw const rb);
            assert_eq!(call!(api, objc_msgSend, api.class, api.set, 0), 1);
        });
        // The window context has a different sharegroup. Interleave its GL
        // calls between the worker's GL and both of its EAGL selectors.
        let park = || receive.recv_timeout(timeout).expect("worker stalled");
        park();
        call!(api, glPixelStorei, gl::UNPACK_ALIGNMENT, 8);
        resume.send(()).unwrap();
        for color in frames {
            park();
            let blue = [0f32, 0., 1., 1.];
            call!(api, glClearBufferfv, gl::COLOR, 0, blue.as_ptr());
            assert_eq!(pixel(), [0, 0, 255, 255]);
            resume.send(()).unwrap();
            park();
            // The renderer stays current on the waiting worker until the
            // window has finished reading. No trampoline can run meanwhile.
            s.with_native_session_lock(|s| {
                assert!(s.gles.take_presented());
                assert!(s.gles.blit_to_window((32, 32), (0, 0, 32, 32)));
                assert!(!s.gles.take_presented());
            });
            NATIVE_SESSION_PTR.store(s, Ordering::Release);
            assert_eq!(call!(api, objc_msgSend, api.class, api.current), window);
            assert_eq!(pixel(), color, "window did not receive worker frame");
            let mut align = 0u32;
            call!(api, glGetIntegerv, gl::UNPACK_ALIGNMENT, &raw mut align);
            assert_eq!(align, 8);
            resume.send(()).unwrap();
        }
        worker.join().unwrap();
        assert_eq!(call!(api, objc_msgSend, api.class, api.set, 0), 1);
        call!(api, objc_msgSend, layer, release);
    });
    let after = crate::gles64::Gles64::worker_egl_counts();
    let [created, destroyed, surfaces, released] = std::array::from_fn(|i| after[i] - before[i]);
    assert_eq!(created, destroyed);
    assert_eq!(surfaces, released);
    assert_eq!(
        created, 0,
        "explicit EAGL bindings created a fallback context"
    );
    println!("worker present red/green, fallback contexts {created}/{destroyed}, pbuffers {surfaces}/{released}");
    Ok(())
}
