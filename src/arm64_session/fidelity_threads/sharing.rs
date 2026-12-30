// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Mirror es3_sharing.inc. Channel messages transfer handles, never GPU data.
use super::*;

#[test]
#[ignore = "requires native ARM64 guest imports in a dedicated Android EGL process"]
fn native_eagl_sharing() {
    crate::gles64::with_es3_test_context(|| with_contexts(true, exchange).unwrap());
}

fn exchange(s: &mut Arm64Session, api: &Imports, [a, b]: [u64; 2], tid: u64) -> Result<(), String> {
    // A third context has an independent namespace, even with equal GLuints.
    let alloc = s.objc.intern_selector(&mut s.mem, "alloc")?;
    let init = s.objc.intern_selector(&mut s.mem, "initWithAPI:")?;
    let separate = s.call_guest(api.objc_msgSend, &[api.class, alloc])?;
    let separate = s.call_guest(api.objc_msgSend, &[separate, init, 3])?;
    assert_ne!(separate, 0);
    set_current_guest_tid(s.current_thread);
    NATIVE_SESSION_PTR.store(s, Ordering::Release);
    let set = |id: u64| assert_eq!(call!(api, objc_msgSend, api.class, api.set, id), 1);
    let row = |a: u32, b: u32, c: u32, d: u32| [a, b, c, d, call!(api, glGetError) as u32];
    let integer = |key: u32| {
        let mut value = 0u32;
        call!(api, glGetIntegerv, key, &raw mut value);
        value
    };
    let signal = || {
        let sync = call!(api, glFenceSync, gl::SYNC_GPU_COMMANDS_COMPLETE, 0);
        call!(api, glFlush);
        assert_ne!(sync, 0);
        sync
    };
    let wait = |sync: u64| {
        let valid = call!(api, glIsSync, sync) as u32;
        let status = call!(api, glClientWaitSync, sync, 0, 5_000_000_000u64) as u32;
        let ok = matches!(status, gl::ALREADY_SIGNALED | gl::CONDITION_SATISFIED);
        call!(api, glDeleteSync, sync);
        let result = row(
            valid,
            ok.into(),
            (status == gl::TIMEOUT_EXPIRED).into(),
            (status == gl::WAIT_FAILED).into(),
        );
        assert!(ok, "GPU wait failed {result:?}");
        result
    };
    let bytes = || {
        let p = call!(
            api,
            glMapBufferRange,
            gl::ARRAY_BUFFER,
            0,
            16,
            gl::MAP_READ_BIT
        ) as *const [u32; 4];
        assert!(!p.is_null());
        // SAFETY: this 16-byte mapping is live until the synchronous unmap.
        let [a, b, c, d] = unsafe { p.read_unaligned() };
        assert_ne!(call!(api, glUnmapBuffer, gl::ARRAY_BUFFER), 0);
        row(a, b, c, d)
    };
    let size = || {
        let mut n = 0u32;
        call!(
            api,
            glGetBufferParameteriv,
            gl::ARRAY_BUFFER,
            gl::BUFFER_SIZE,
            &raw mut n
        );
        n
    };

    set(a);
    let (mut buf, mut sampler) = (0u32, 0u32);
    let initial = [0x03020100u32, 0x07060504, 0x0b0a0908, 0x0f0e0d0c];
    call!(api, glGenBuffers, 1, &raw mut buf);
    call!(api, glBindBuffer, gl::ARRAY_BUFFER, buf);
    call!(
        api,
        glBufferData,
        gl::ARRAY_BUFFER,
        16,
        initial.as_ptr(),
        gl::DYNAMIC_DRAW
    );
    call!(api, glGenSamplers, 1, &raw mut sampler);
    call!(api, glBindSampler, 0, sampler);
    call!(
        api,
        glSamplerParameteri,
        sampler,
        gl::TEXTURE_MIN_FILTER,
        gl::NEAREST
    );
    let vs=c"#version 300 es\nuniform highp uint token;void main(){gl_Position=vec4(float(token),0.,0.,1.);}";
    let fs = c"#version 300 es\nprecision highp float;out vec4 c;void main(){c=vec4(1.);}";
    let program = call!(api, glCreateProgram);
    for (stage, source) in [(gl::VERTEX_SHADER, vs), (gl::FRAGMENT_SHADER, fs)] {
        let shader = call!(api, glCreateShader, stage);
        let p = source.as_ptr();
        call!(api, glShaderSource, shader, 1, &raw const p, 0);
        call!(api, glCompileShader, shader);
        call!(api, glAttachShader, program, shader);
        call!(api, glDeleteShader, shader);
    }
    let prop = |key: u32| {
        let mut n = 0u32;
        call!(api, glGetProgramiv, program, key, &raw mut n);
        n
    };
    call!(api, glLinkProgram, program);
    let linked = prop(gl::LINK_STATUS);
    call!(api, glUseProgram, program);
    let location = || call!(api, glGetUniformLocation, program, c"token".as_ptr()) as i32;
    let loc = location();
    call!(api, glUniform1ui, loc, 0x87654321u32);
    call!(api, glUseProgram, 0);
    let created = row(
        call!(api, glIsBuffer, buf) as u32,
        call!(api, glIsSampler, sampler) as u32,
        linked,
        (loc >= 0).into(),
    );
    let publish = signal();
    let bind = || {
        call!(api, glBindBuffer, gl::ARRAY_BUFFER, buf);
        call!(api, glBindSampler, 0, sampler);
        call!(api, glUseProgram, program);
    };
    let value = || {
        let mut v = 0u32;
        call!(api, glGetUniformuiv, program, loc, &raw mut v);
        v
    };
    let params = || {
        let mut filter = 0u32;
        call!(
            api,
            glGetSamplerParameteriv,
            sampler,
            gl::TEXTURE_MIN_FILTER,
            &raw mut filter
        );
        row(
            value(),
            filter,
            size(),
            (integer(gl::SAMPLER_BINDING) == sampler).into(),
        )
    };
    let is_program = || call!(api, glIsProgram, program) as u32;
    let timeout = Duration::from_secs(12);
    let (reply, recv) = channel();
    let (retire, done) = channel();
    let mut rows = std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            set_current_guest_tid(tid);
            set(b);
            let mut r = [[0u32; 5]; 16];
            r[1] = row(
                integer(gl::ARRAY_BUFFER_BINDING),
                integer(gl::SAMPLER_BINDING),
                integer(gl::CURRENT_PROGRAM),
                (call!(api, objc_msgSend, api.class, api.current) == b).into(),
            );
            r[2] = wait(publish);
            r[3] = row(
                call!(api, glIsBuffer, buf) as u32,
                call!(api, glIsSampler, sampler) as u32,
                is_program(),
                (location() == loc).into(),
            );
            bind();
            r[4] = bytes();
            r[5] = params();
            let update = [0x12345678u32, 0x98765432];
            call!(
                api,
                glBufferSubData,
                gl::ARRAY_BUFFER,
                4,
                8,
                update.as_ptr()
            );
            call!(
                api,
                glSamplerParameteri,
                sampler,
                gl::TEXTURE_MIN_FILTER,
                gl::LINEAR
            );
            call!(api, glUniform1ui, loc, 0xa1b2c3d4u32);
            r[6] = params();
            // A rejected bind must retain the live program and its error.
            let invalid = call!(api, glCreateProgram);
            call!(api, glUseProgram, invalid);
            assert_eq!(call!(api, glGetError), u64::from(gl::INVALID_OPERATION));
            assert_eq!(integer(gl::CURRENT_PROGRAM), program as u32);
            call!(api, glDeleteProgram, invalid);
            reply.send(signal()).unwrap();
            r[11] = wait(done.recv_timeout(timeout).unwrap());
            // Access the still-bound storage without reusing the deleted name.
            r[12] = row(
                (integer(gl::ARRAY_BUFFER_BINDING) == buf).into(),
                (integer(gl::SAMPLER_BINDING) == sampler).into(),
                (integer(gl::CURRENT_PROGRAM) == program as u32).into(),
                is_program(),
            );
            r[13] = bytes();
            r[14] = row(
                prop(gl::DELETE_STATUS),
                value(),
                size(),
                call!(api, glIsBuffer, buf) as u32,
            );
            call!(api, glUseProgram, 0);
            call!(api, glBindSampler, 0, 0);
            call!(api, glBindBuffer, gl::ARRAY_BUFFER, 0);
            r[15] = row(
                integer(gl::ARRAY_BUFFER_BINDING),
                integer(gl::SAMPLER_BINDING),
                integer(gl::CURRENT_PROGRAM),
                is_program(),
            );
            set(0);
            r
        });
        let reply = wait(recv.recv_timeout(timeout).unwrap());
        bind();
        let roundtrip = bytes();
        let changed = params();
        call!(api, glUseProgram, 0);
        call!(api, glDeleteBuffers, 1, &raw const buf);
        call!(api, glDeleteSamplers, 1, &raw const sampler);
        call!(api, glDeleteProgram, program);
        let deleted = row(
            integer(gl::ARRAY_BUFFER_BINDING),
            integer(gl::SAMPLER_BINDING),
            prop(gl::DELETE_STATUS),
            is_program(),
        );
        set(separate);
        assert_eq!(is_program(), 0, "another sharegroup leaked a program");
        assert_eq!(call!(api, glGetError), 0);
        set(a);
        retire.send(signal()).unwrap();
        let mut r = worker.join().unwrap();
        r[7..11].copy_from_slice(&[reply, roundtrip, changed, deleted]);
        r
    });
    assert_eq!(
        is_program(),
        0,
        "last unbind did not retire the shared name"
    );
    assert_eq!(call!(api, glGetError), 0);
    set(0);
    rows[0] = created;
    let names = [
        "created",
        "local",
        "publish",
        "visible",
        "initial",
        "params",
        "update",
        "reply",
        "roundtrip",
        "changed",
        "delete",
        "retire",
        "held",
        "contents",
        "pending",
        "released",
    ];
    for (tag, [a, b, c, d, e]) in names.into_iter().zip(rows) {
        println!("TRACE_IOS family=gles case=es3_sharing_{tag} value={a},{b},{c},{d},{e}");
    }
    assert_eq!(rows[10], [0, 0, 1, 1, 0], "program still held by peer");
    assert_eq!(rows[15], [0; 5], "objects released");
    Ok(())
}
