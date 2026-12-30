/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Native hardware OpenGL ES pass-through for 64-bit ARM64 guest apps.
//!
//! On Android this dispatches guest `gl*` calls directly to native OpenGL ES
//! 1.1 or 3.0 (including ES 2.0 shaders), and on macOS directly to hardware
//! OpenGL 2.1 compatibility profile (`PomeHLE_gl_bindings::gl21compat`).
//! Because 64-bit native execution maps guest memory 1:1 into the host address
//! space, vertex/index/texture pointers pass straight to the GPU driver with
//! zero software rasterization and zero CPU readback.

#[cfg(all(test, target_os = "android"))]
mod gpu_tests;
#[cfg(all(test, target_arch = "aarch64", target_os = "android"))]
pub(crate) use gpu_tests::with_es3_test_context;
mod profile;
#[cfg(any(target_os = "android", test))]
mod programmable;
use crate::gles::util::fixed_to_float as fixed_to_f32;
use crate::mem64::Mem64;
use std::ffi::c_void;

#[cfg(all(not(target_os = "android"), target_os = "macos"))]
use PomeHLE_gl_bindings::gl21compat as gl;
#[cfg(target_os = "android")]
use PomeHLE_gl_bindings::gles11 as gl;

// Native mappings must stay above the 4 GiB Mach-O __PAGEZERO guard.
const STRING_ARENA_BASE: u64 = 0x5_1000_0000;
const STRING_ARENA_SIZE: u64 = 0x1_0000;

const GL_COLOR_ATTACHMENT0_OES: u32 = 0x8ce0;
const GL_FRAMEBUFFER_OES: u32 = 0x8d40;
const GL_RENDERBUFFER_OES: u32 = 0x8d41;
const GL_RENDERBUFFER_WIDTH_OES: u32 = 0x8d42;
const GL_RENDERBUFFER_HEIGHT_OES: u32 = 0x8d43;
const GL_FRAMEBUFFER_COMPLETE_OES: u32 = 0x8cd5;
const GL_BGRA_EXT: u32 = 0x80e1;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_TEXTURE0: u32 = 0x84c0;
const GL_BLEND: u32 = 0x0be2;
const GL_DEPTH_TEST: u32 = 0x0b71;
const GL_SCISSOR_TEST: u32 = 0x0c11;
const GL_CULL_FACE: u32 = 0x0b44;
const GL_ALPHA_TEST: u32 = 0x0bc0;
const GL_MODELVIEW: u32 = 0x1700;
const GL_PROJECTION: u32 = 0x1701;
const GL_VERTEX_ARRAY: u32 = 0x8074;
const GL_NORMAL_ARRAY: u32 = 0x8075;
const GL_COLOR_ARRAY: u32 = 0x8076;
const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const GL_TEXTURE_ENV: u32 = 0x2300;
const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
const GL_MODULATE: u32 = 0x2100;
const GL_REPLACE: u32 = 0x1e01;
const GL_LINEAR: i32 = 0x2601;
const GL_CLAMP_TO_EDGE: i32 = 0x812f;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_TRIANGLE_STRIP: u32 = 0x0005;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_FLOAT: u32 = 0x1406;

const GL_VERTEX_ARRAY_POINTER: u32 = 0x808e;
const GL_NORMAL_ARRAY_POINTER: u32 = 0x808f;
const GL_COLOR_ARRAY_POINTER: u32 = 0x8090;
const GL_TEXTURE_COORD_ARRAY_POINTER: u32 = 0x8092;

#[derive(Clone, Copy)]
struct ClientPtr {
    size: i32,
    kind: u32,
    stride: i32,
    ptr: u64,
    vbo: u32,
}

impl Default for ClientPtr {
    fn default() -> Self {
        Self {
            size: 4,
            kind: GL_FLOAT,
            stride: 0,
            ptr: 0,
            vbo: 0,
        }
    }
}

pub struct Gles64 {
    native_ready: bool,
    #[cfg(target_os = "macos")]
    compat: crate::gles::gles1_on_gl2::GLES1OnGL2State,
    color_mask: [u8; 4],
    #[cfg(target_os = "android")]
    programmable: Option<programmable::Drawable>,
    #[cfg(target_os = "android")]
    client_arrays: programmable::ClientArrays,
    #[cfg(target_os = "android")]
    contexts: android_host_egl::Contexts,
    #[cfg(target_os = "android")]
    active_guest: u64,
    #[cfg(target_os = "android")]
    presented_by: u64,
    #[cfg(target_os = "android")]
    saved_state: std::collections::HashMap<u64, profile::LocalState>,
    bound_framebuffer: u32,
    bound_renderbuffer: u32,
    bound_array_buffer: u32,
    bound_element_buffer: u32,
    bound_texture: [u32; 8],
    active_texture_unit: usize,
    client_active_unit: usize,
    matrix_mode: u32,
    viewport: (i32, i32, i32, i32),
    clear_color: [f32; 4],
    current_color: [f32; 4],
    tex_env_mode: u32,
    texture_2d_enabled: [bool; 8],
    blend_enabled: bool,
    depth_test_enabled: bool,
    scissor_enabled: bool,
    cull_face_enabled: bool,
    alpha_test_enabled: bool,
    vertex_array_enabled: bool,
    texcoord_array_enabled: [bool; 8],
    color_array_enabled: bool,
    normal_array_enabled: bool,
    vertex_ptr: ClientPtr,
    normal_ptr: u64,
    color_ptr: u64,
    texcoord_ptr: [ClientPtr; 8],
    present_fb: u32,
    present_rb: u32,
    present_tex: u32,
    present_size: (u32, u32),
    video_tex: u32,
    video_size: (u32, u32),
    video_gen: u64,
    renderbuffer_size: (i32, i32),
    presented: bool,
    trace_gl: bool,
    call_counts: std::collections::HashMap<String, u64>,
    recent_draws: Vec<String>,
    draw_calls_total: u64,
    shaders_compiled_ok: u64,
    programs_linked_ok: u64,
    es1_strings: [u64; 5],
    version_strings: [[u64; 2]; 2],
    pending_invalid_enum: bool,
    pending_invalid_value: bool,
    pub first_draw: Option<String>,
    pub calls: usize,
    pub unknown: Vec<String>,
}

fn aspect_fit_viewport(
    (x, y, w, h): (i32, i32, i32, i32),
    vw: u32,
    vh: u32,
) -> (i32, i32, i32, i32) {
    if w <= 0 || h <= 0 || vw == 0 || vh == 0 {
        return (x, y, w, h);
    }
    let vp_aspect = f64::from(w) / f64::from(h);
    let vid_aspect = f64::from(vw) / f64::from(vh);
    if (vp_aspect - vid_aspect).abs() < 0.005 {
        return (x, y, w, h);
    }
    if vid_aspect > vp_aspect {
        let fit_h = ((f64::from(w) / vid_aspect).round() as i32).clamp(1, h);
        let dy = y + (h - fit_h) / 2;
        (x, dy, w, fit_h)
    } else {
        let fit_w = ((f64::from(h) * vid_aspect).round() as i32).clamp(1, w);
        let dx = x + (w - fit_w) / 2;
        (dx, y, fit_w, h)
    }
}

fn convert_bgra(
    mem: &Mem64,
    state: crate::gles::pixel_transfer::Transfer,
    ptr: u64,
    w: i32,
    h: i32,
) -> Result<Vec<u8>, String> {
    let layout = state
        .layout(w, h, 1, GL_BGRA_EXT, GL_UNSIGNED_BYTE)
        .ok_or("invalid BGRA layout")?;
    let source = mem
        .native_slice(ptr, layout.len)
        .ok_or_else(|| format!("unmapped BGRA source {ptr:#x} ({} bytes)", layout.len))?;
    layout
        .bgra_to_rgba(source)
        .ok_or_else(|| "BGRA conversion failed".to_owned())
}

#[cfg(target_os = "android")]
mod android_host_egl {
    use std::cell::Cell;
    #[cfg(test)]
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::OnceLock;

    const EGL_CONFIG_ID: u32 = 0x3028;
    const EGL_CONTEXT_CLIENT_VERSION: u32 = 0x3098;
    const EGL_NONE: u32 = 0x3038;
    const EGL_WIDTH: u32 = 0x3057;
    const EGL_HEIGHT: u32 = 0x3056;

    struct Fns {
        get_current_ctx: extern "C" fn() -> *mut std::ffi::c_void,
        make_current: extern "C" fn(
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
        ) -> u32,
        create_context: extern "C" fn(
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
            *const u32,
        ) -> *mut std::ffi::c_void,
        create_pbuffer: extern "C" fn(
            *mut std::ffi::c_void,
            *mut std::ffi::c_void,
            *const u32,
        ) -> *mut std::ffi::c_void,
        query_context:
            extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void, u32, *mut u32) -> u32,
        choose_config: extern "C" fn(
            *mut std::ffi::c_void,
            *const u32,
            *mut *mut std::ffi::c_void,
            u32,
            *mut u32,
        ) -> u32,
        get_error: extern "C" fn() -> u32,
    }

    struct HostHandles {
        fns: Fns,
        display: usize,
        context: usize,
        config: usize,
    }

    static HOST: OnceLock<HostHandles> = OnceLock::new();

    // Worker fallbacks support GL calls made before a guest selects EAGL.
    // The guest context itself belongs to the session and may migrate.
    struct Worker {
        context: Cell<usize>,
        surface: Cell<usize>,
    }

    thread_local! {
        static WORKER: Worker = const { Worker {
            context: Cell::new(0),
            surface: Cell::new(0),
        } };
        // Restore the window context only on the thread it came from.
        static BASE: Cell<usize> = const { Cell::new(0) };
    }

    #[cfg(test)]
    static WORKER_COUNTS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

    #[cfg(test)]
    impl super::Gles64 {
        pub(crate) fn worker_egl_counts() -> [usize; 4] {
            WORKER_COUNTS
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed))
        }
    }

    unsafe fn sym(name: &[u8]) -> usize {
        unsafe {
            let h = libc::dlopen(c"libEGL.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if h.is_null() {
                return 0;
            }
            libc::dlsym(h, name.as_ptr() as *const std::ffi::c_char) as usize
        }
    }

    pub fn init() {
        if HOST.get().is_some() {
            return;
        }
        unsafe {
            let gc = sym(b"eglGetCurrentContext\0");
            let mc = sym(b"eglMakeCurrent\0");
            let cc = sym(b"eglCreateContext\0");
            let cp = sym(b"eglCreatePbufferSurface\0");
            let qc = sym(b"eglQueryContext\0");
            let chc = sym(b"eglChooseConfig\0");
            let ge = sym(b"eglGetError\0");
            let gd = sym(b"eglGetCurrentDisplay\0");
            if gc == 0 || mc == 0 || cc == 0 || cp == 0 || qc == 0 || chc == 0 || ge == 0 || gd == 0
            {
                log!("[arm64-gles] missing libEGL symbols for shared worker contexts");
                return;
            }
            let get_current_ctx: extern "C" fn() -> *mut std::ffi::c_void = std::mem::transmute(gc);
            let make_current: extern "C" fn(
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
            ) -> u32 = std::mem::transmute(mc);
            let create_context: extern "C" fn(
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
                *const u32,
            ) -> *mut std::ffi::c_void = std::mem::transmute(cc);
            let create_pbuffer: extern "C" fn(
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
                *const u32,
            ) -> *mut std::ffi::c_void = std::mem::transmute(cp);
            let query_context: extern "C" fn(
                *mut std::ffi::c_void,
                *mut std::ffi::c_void,
                u32,
                *mut u32,
            ) -> u32 = std::mem::transmute(qc);
            let choose_config: extern "C" fn(
                *mut std::ffi::c_void,
                *const u32,
                *mut *mut std::ffi::c_void,
                u32,
                *mut u32,
            ) -> u32 = std::mem::transmute(chc);
            let get_error: extern "C" fn() -> u32 = std::mem::transmute(ge);
            let get_current_display: extern "C" fn() -> *mut std::ffi::c_void =
                std::mem::transmute(gd);

            let context = get_current_ctx() as usize;
            let display = get_current_display() as usize;
            if context == 0 || display == 0 {
                log!("[arm64-gles] main EGL context/display not current at init");
                return;
            }
            let mut config_id = 0u32;
            let mut config: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut num = 0u32;
            if query_context(
                display as *mut _,
                context as *mut _,
                EGL_CONFIG_ID,
                &mut config_id,
            ) != 0
            {
                let attrs = [EGL_CONFIG_ID, config_id, EGL_NONE];
                choose_config(display as *mut _, attrs.as_ptr(), &mut config, 1, &mut num);
            }
            if num == 0 || config.is_null() {
                log!(
                    "[arm64-gles] WARN could not resolve EGLConfig from main context err={:#x}",
                    get_error()
                );
                return;
            }
            let _ = HOST.set(HostHandles {
                fns: Fns {
                    get_current_ctx,
                    make_current,
                    create_context,
                    create_pbuffer,
                    query_context,
                    choose_config,
                    get_error,
                },
                display,
                context,
                config: config as usize,
            });
            log!("[arm64-gles] main EGL context registered for shared worker contexts ctx={context:#x}");
        }
    }

    pub fn current_context() -> usize {
        HOST.get()
            .map_or(0, |host| (host.fns.get_current_ctx)() as usize)
    }

    // EGL surfaces belong to the window or worker. Only the context changes.
    #[link(name = "EGL")]
    extern "C" {
        fn eglGetCurrentSurface(which: i32) -> *mut std::ffi::c_void;
        fn eglDestroySurface(display: *mut std::ffi::c_void, surface: *mut std::ffi::c_void)
            -> u32;
        fn eglDestroyContext(display: *mut std::ffi::c_void, ctx: *mut std::ffi::c_void) -> u32;
    }
    thread_local! {
        static SELECTED: Cell<usize> = const { Cell::new(0) };
    }

    fn select(h: &HostHandles, ctx: usize) -> bool {
        let current = current_context();
        if current == ctx {
            return true;
        }
        if ctx == 0 {
            let null = std::ptr::null_mut();
            return (h.fns.make_current)(h.display as *mut _, null, null, null) != 0;
        }
        if current == 0 {
            return WORKER.with(|worker| worker.bind(h, ctx));
        }
        unsafe {
            (h.fns.make_current)(
                h.display as *mut _,
                eglGetCurrentSurface(0x3059),
                eglGetCurrentSurface(0x305a),
                ctx as *mut _,
            ) != 0
        }
    }

    pub(super) fn on_window_thread() -> bool {
        HOST.get()
            .is_none_or(|h| BASE.get() == h.context || current_context() == h.context)
    }

    pub(super) struct GuestContext {
        handle: usize,
        group: u64,
        program: u32,
    }
    impl GuestContext {
        fn create(h: &HostHandles, group: u64, share: usize) -> Option<Self> {
            let attrs = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            let handle = (h.fns.create_context)(
                h.display as *mut _,
                h.config as *mut _,
                share as *mut _,
                attrs.as_ptr(),
            ) as usize;
            (handle != 0).then(|| Self {
                handle,
                group,
                program: 0,
            })
        }
    }
    impl Drop for GuestContext {
        fn drop(&mut self) {
            if let Some(h) = HOST.get() {
                if SELECTED.get() == self.handle {
                    SELECTED.set(0);
                }
                unsafe {
                    eglDestroyContext(h.display as *mut _, self.handle as *mut _);
                }
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Contexts {
        guests: std::collections::HashMap<u64, GuestContext>,
        // Only required when the producer is still current on another thread.
        reader: Option<(GuestContext, super::programmable::Drawable)>,
    }
    impl Contexts {
        // ES 3.0 D.1.3: a program name remains valid in the whole sharegroup
        // while any context uses it, including one bound to another thread.
        pub(super) fn program_in_use(&self, id: u64, program: u32) -> bool {
            program != 0
                && self.guests.get(&id).is_some_and(|owner| {
                    self.guests
                        .values()
                        .any(|c| c.group == owner.group && c.program == program)
                })
        }

        pub(super) fn used_program(&mut self, id: u64, requested: u32) {
            use PomeHLE_gl_bindings::gles30 as es;
            let Some(ctx) = self.guests.get_mut(&id) else {
                return;
            };
            if ctx.program != requested {
                // UseProgram can fail (e.g. during transform feedback). Read
                // the resulting binding without stealing the guest's GL error.
                let mut actual = 0;
                // SAFETY: immediately follows dispatch on the same current EGL context.
                unsafe { es::GetIntegerv(es::CURRENT_PROGRAM, &mut actual) };
                ctx.program = actual as u32;
            }
        }

        pub(super) fn current(&self, id: u64) -> bool {
            if id == 0 {
                return SELECTED.get() == 0;
            }
            self.guests
                .get(&id)
                .is_some_and(|c| c.handle == current_context())
        }

        // The guest binding (SELECTED) must survive the window's temporary
        // EGL switch. Never look up an FBO by name in a different context.
        pub(super) unsafe fn present(
            &mut self,
            id: u64,
            frame: &mut super::programmable::Drawable,
            viewport: (i32, i32, i32, i32),
        ) -> bool {
            if self.current(id) {
                return frame.present(viewport);
            }
            let (Some(h), Some(owner)) = (HOST.get(), self.guests.get(&id)) else {
                return false;
            };
            let previous = current_context();
            if previous == 0 {
                return false;
            }
            let ok = if !frame.staged() {
                if !select(h, owner.handle) {
                    return false;
                }
                frame.present(viewport)
            } else {
                // A renderbuffer is shared, but its FBO and bindings are not.
                // Don't steal an EGL context that is current on the producer.
                if self
                    .reader
                    .as_ref()
                    .is_none_or(|(ctx, _)| ctx.group != owner.group)
                {
                    let Some(ctx) = GuestContext::create(h, owner.group, owner.handle) else {
                        return false;
                    };
                    self.reader = Some((ctx, Default::default()));
                }
                let (ctx, reader) = self.reader.as_mut().unwrap();
                if !select(h, ctx.handle) {
                    return false;
                }
                frame.present_shared(reader, viewport)
            };
            select(h, previous) && ok
        }

        pub(super) fn bind(&mut self, id: u64, group: u64) -> bool {
            let Some(h) = HOST.get() else { return id == 0 };
            // Preserve the prior window or fallback, including no context on
            // a fresh pthread. Binding a guest needs no extra shared context.
            let base = if SELECTED.get() == 0 {
                if id == 0 {
                    return true;
                }
                current_context()
            } else {
                BASE.get()
            };
            let ctx = if id == 0 {
                base
            } else if let Some(existing) = self.guests.get(&id) {
                existing.handle
            } else {
                let share = self
                    .guests
                    .values()
                    .find(|c| c.group == group)
                    .map_or(0, |c| c.handle);
                let Some(guest) = GuestContext::create(h, group, share) else {
                    return false;
                };
                let handle = guest.handle;
                self.guests.insert(id, guest);
                handle
            };
            if !select(h, ctx) {
                return false;
            }
            BASE.set(base);
            SELECTED.set(if id == 0 { 0 } else { ctx });
            true
        }
    }

    pub fn selected_is_current() -> bool {
        let ctx = SELECTED.get();
        ctx != 0 && current_context() == ctx
    }

    pub fn ensure() -> Result<(), String> {
        let Some(h) = HOST.get() else { return Ok(()) };
        let ctx = SELECTED.get();
        if ctx == 0 {
            ensure_worker(h)?;
        } else if !select(h, ctx) {
            return Err(format!(
                "Could not restore EGL context: {:#x}",
                (h.fns.get_error)()
            ));
        }
        Ok(())
    }

    impl Worker {
        // When no surface is current, try surfaceless rendering first. A
        // driver requiring a pbuffer still needs only one per worker thread.
        fn bind(&self, h: &HostHandles, ctx: usize) -> bool {
            let bind = |surface: usize| {
                (h.fns.make_current)(
                    h.display as *mut _,
                    surface as *mut _,
                    surface as *mut _,
                    ctx as *mut _,
                ) != 0
            };
            let surface = self.surface.get();
            if surface != 0 {
                return bind(surface);
            }
            if bind(0) {
                return true;
            }
            // Don't retry ownership or context-loss failures as surface errors.
            const EGL_BAD_MATCH: u32 = 0x3009;
            const EGL_BAD_SURFACE: u32 = 0x300d;
            let error = (h.fns.get_error)();
            if !matches!(error, EGL_BAD_MATCH | EGL_BAD_SURFACE) {
                log!("[arm64-gles] worker bind failed err={error:#x}");
                return false;
            }
            let attrs = [EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE];
            let surface =
                (h.fns.create_pbuffer)(h.display as *mut _, h.config as *mut _, attrs.as_ptr())
                    as usize;
            if surface == 0 {
                return false;
            }
            self.surface.set(surface);
            #[cfg(test)]
            WORKER_COUNTS[2].fetch_add(1, Ordering::Relaxed);
            bind(surface)
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            let Some(h) = HOST.get() else { return };
            let ctx = self.context.get();
            let surface = self.surface.get();
            let current = current_context();
            // Unbind on this thread only. Guest EGL handles stay owned by
            // Contexts, even when a pthread exits with its guest still bound.
            if current != 0
                && current != h.context
                && (current == ctx || SELECTED.try_with(Cell::get).ok() == Some(current))
            {
                let _ = select(h, 0);
            }
            if surface != 0 {
                if unsafe { eglDestroySurface(h.display as *mut _, surface as *mut _) } == 0 {
                    log!("[arm64-gles] worker pbuffer cleanup failed");
                } else {
                    #[cfg(test)]
                    WORKER_COUNTS[3].fetch_add(1, Ordering::Relaxed);
                }
            }
            if ctx != 0 {
                if unsafe { eglDestroyContext(h.display as *mut _, ctx as *mut _) } == 0 {
                    log!("[arm64-gles] worker fallback cleanup failed");
                } else {
                    #[cfg(test)]
                    WORKER_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    fn ensure_worker(h: &HostHandles) -> Result<(), String> {
        let current = current_context();
        if current == h.context {
            return Ok(());
        }
        WORKER.with(|worker| {
            let mut ctx = worker.context.get();
            if ctx == 0 {
                let attrs = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
                ctx = (h.fns.create_context)(
                    h.display as *mut _,
                    h.config as *mut _,
                    h.context as *mut _,
                    attrs.as_ptr(),
                ) as usize;
                if ctx == 0 {
                    return Err(format!(
                        "Could not create worker EGL context: {:#x}",
                        (h.fns.get_error)()
                    ));
                }
                worker.context.set(ctx);
                #[cfg(test)]
                WORKER_COUNTS[0].fetch_add(1, Ordering::Relaxed);
            }
            if current == ctx || worker.bind(h, ctx) {
                Ok(())
            } else {
                Err("Could not bind worker EGL context".to_owned())
            }
        })
    }
}

#[cfg(target_os = "android")]
pub(crate) fn init_android_host_egl() {
    android_host_egl::init();
}

#[cfg(target_os = "android")]
pub(crate) fn selected_egl_is_current() -> bool {
    android_host_egl::selected_is_current()
}

impl Gles64 {
    pub fn new(mem: &mut Mem64) -> Result<Self, String> {
        mem.map_zeroed_range(STRING_ARENA_BASE, STRING_ARENA_SIZE)
            .map_err(|e| format!("Could not map GLES string arena: {e}"))?;
        // ES1 returns context-owned static strings. Do not exhaust guest
        // memory when a game polls capabilities on every frame.
        let strings = [
            c"Imagination Technologies",
            c"PowerVR SGX 543",
            c"OpenGL ES-CM 1.1",
            c"GL_OES_framebuffer_object GL_OES_texture_npot GL_EXT_texture_format_BGRA8888 GL_EXT_discard_framebuffer",
            c"GL_OES_framebuffer_object GL_OES_texture_npot GL_EXT_texture_format_BGRA8888 GL_EXT_discard_framebuffer GL_OES_blend_subtract GL_OES_blend_equation_separate GL_OES_blend_func_separate",
        ];
        let mut es1_strings = [0; 5];
        let mut address = STRING_ARENA_BASE;
        for (slot, text) in es1_strings.iter_mut().zip(strings) {
            let bytes = text.to_bytes_with_nul();
            mem.write_bytes(address, bytes)
                .ok_or("Could not write GLES string")?;
            *slot = address;
            address += bytes.len() as u64;
        }
        let mut version_strings = [[0; 2]; 2];
        for (slot, text) in version_strings.iter_mut().flatten().zip([
            c"OpenGL ES 2.0",
            c"OpenGL ES GLSL ES 1.00",
            c"OpenGL ES 3.0",
            c"OpenGL ES GLSL ES 3.00",
        ]) {
            let bytes = text.to_bytes_with_nul();
            mem.write_bytes(address, bytes)
                .ok_or("Could not write GL version")?;
            *slot = address;
            address += bytes.len() as u64;
        }
        Ok(Self {
            native_ready: false,
            #[cfg(target_os = "macos")]
            compat: crate::gles::gles1_on_gl2::new_gles1_on_gl2_state(),
            color_mask: [1; 4],
            #[cfg(target_os = "android")]
            programmable: None,
            #[cfg(target_os = "android")]
            client_arrays: programmable::ClientArrays::default(),
            #[cfg(target_os = "android")]
            contexts: Default::default(),
            #[cfg(target_os = "android")]
            active_guest: 0,
            #[cfg(target_os = "android")]
            presented_by: 0,
            #[cfg(target_os = "android")]
            saved_state: Default::default(),
            bound_framebuffer: 0,
            bound_renderbuffer: 0,
            bound_array_buffer: 0,
            bound_element_buffer: 0,
            bound_texture: [0; 8],
            active_texture_unit: 0,
            client_active_unit: 0,
            matrix_mode: GL_MODELVIEW,
            viewport: (0, 0, 320, 480),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            current_color: [1.0, 1.0, 1.0, 1.0],
            tex_env_mode: GL_MODULATE,
            texture_2d_enabled: [false; 8],
            blend_enabled: false,
            depth_test_enabled: false,
            scissor_enabled: false,
            cull_face_enabled: false,
            alpha_test_enabled: false,
            vertex_array_enabled: false,
            texcoord_array_enabled: [false; 8],
            color_array_enabled: false,
            normal_array_enabled: false,
            vertex_ptr: ClientPtr::default(),
            normal_ptr: 0,
            color_ptr: 0,
            texcoord_ptr: [ClientPtr::default(); 8],
            present_fb: 0,
            present_rb: 0,
            present_tex: 0,
            present_size: (320, 480),
            video_tex: 0,
            video_size: (0, 0),
            video_gen: 0,
            renderbuffer_size: (320, 480),
            presented: false,
            trace_gl: std::env::var_os("POMEHLE_ARM64_WINDOW_TRACE").is_some(),
            call_counts: std::collections::HashMap::new(),
            recent_draws: Vec::new(),
            draw_calls_total: 0,
            shaders_compiled_ok: 0,
            programs_linked_ok: 0,
            es1_strings,
            version_strings,
            pending_invalid_enum: false,
            pending_invalid_value: false,
            first_draw: None,
            calls: 0,
            unknown: Vec::new(),
        })
    }

    #[cfg(target_os = "android")]
    pub fn enable_programmable(&mut self) {
        self.programmable = Some(programmable::Drawable::default());
    }

    pub fn enable_native_gles(&mut self) {
        self.native_ready = true;
    }

    pub fn is_native_active(&self) -> bool {
        self.native_ready
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport = (0, 0, width as i32, height as i32);
        self.renderbuffer_size = (width as i32, height as i32);
        self.present_size = (width.max(1), height.max(1));
    }

    pub fn begin_frame(&mut self) -> Result<(), String> {
        #[cfg(target_os = "android")]
        if self.programmable.is_some() {
            android_host_egl::ensure()?;
        }
        Ok(())
    }

    // Most games return to the window immediately, so they can use the
    // original GPU buffer. Preserve its pixels before a write or handoff.
    #[cfg(target_os = "android")]
    fn stage_pending(&mut self) -> bool {
        if self.presented && self.presented_by == self.active_guest {
            if let Some(surface) = &mut self.programmable {
                return unsafe { surface.stage() };
            }
        }
        true
    }

    pub fn mark_presented(&mut self) -> bool {
        #[cfg(target_os = "android")]
        if let Some(drawable) = &mut self.programmable {
            if !unsafe { drawable.select_presented(!android_host_egl::on_window_thread()) } {
                return false;
            }
            self.presented_by = self.active_guest;
        }
        self.presented = true;
        true
    }

    pub fn take_presented(&mut self) -> bool {
        std::mem::take(&mut self.presented)
    }

    /// Called by `-[EAGLContext renderbufferStorage:fromDrawable:]` to back the
    /// currently bound renderbuffer with a real GPU color texture.
    pub fn bind_present_renderbuffer(&mut self) -> bool {
        #[cfg(target_os = "android")]
        if !self.stage_pending() {
            return false;
        }
        #[cfg(target_os = "android")]
        if let Some(drawable) = &mut self.programmable {
            let (w, h) = self.renderbuffer_size;
            return unsafe { drawable.allocate(w, h) };
        }
        self.present_rb = self.bound_renderbuffer;
        let (w, h) = self.present_size;
        self.renderbuffer_size = (w as i32, h as i32);
        if self.native_ready {
            self.ensure_present_texture(w, h);
        }
        true
    }

    fn ensure_present_texture(&mut self, w: u32, h: u32) {
        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            let w = w.max(1);
            let h = h.max(1);
            if self.present_tex == 0 {
                let mut tex = 0u32;
                gl::GenTextures(1, &mut tex);
                self.present_tex = tex;
            }
            let prev = self.bound_texture[self.active_texture_unit];
            gl::BindTexture(GL_TEXTURE_2D, self.present_tex);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            gl::TexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as i32,
                w as i32,
                h as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            gl::BindTexture(GL_TEXTURE_2D, prev);
            self.present_size = (w, h);
        }
    }

    /// Blit the GPU offscreen color texture (`present_tex`) directly onto the
    /// window's default framebuffer 0 without any CPU readback.
    pub fn blit_to_window(&mut self, drawable: (i32, i32), viewport: (i32, i32, i32, i32)) -> bool {
        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            #[cfg(target_os = "android")]
            if let Some(active) = &mut self.programmable {
                let owner = self.presented_by;
                let frame = if owner == self.active_guest {
                    active
                } else if let Some(saved) = self.saved_state.get_mut(&owner) {
                    &mut saved.drawable
                } else {
                    return false;
                };
                return self.contexts.present(owner, frame, viewport);
            }
            if !self.native_ready || self.present_tex == 0 {
                return false;
            }
            Self::bind_fbo_raw(0);
            gl::BindBuffer(GL_ARRAY_BUFFER, 0);
            gl::Disable(GL_BLEND);
            gl::Disable(GL_DEPTH_TEST);
            gl::Disable(GL_SCISSOR_TEST);
            gl::Disable(GL_CULL_FACE);
            gl::Disable(GL_ALPHA_TEST);
            let lighting_was_on = gl::IsEnabled(0x0B50) != 0;
            let fog_was_on = gl::IsEnabled(0x0B60) != 0;
            if lighting_was_on {
                gl::Disable(0x0B50);
            }
            if fog_was_on {
                gl::Disable(0x0B60);
            }
            gl::ColorMask(1, 1, 1, 1);
            gl::Viewport(0, 0, drawable.0, drawable.1);
            gl::ClearColor(0.0, 0.0, 0.0, 1.0);
            gl::Clear(GL_COLOR_BUFFER_BIT);
            gl::Viewport(viewport.0, viewport.1, viewport.2, viewport.3);

            gl::MatrixMode(GL_PROJECTION);
            gl::PushMatrix();
            gl::LoadIdentity();
            gl::MatrixMode(GL_MODELVIEW);
            gl::PushMatrix();
            gl::LoadIdentity();

            gl::ActiveTexture(GL_TEXTURE0);
            gl::ClientActiveTexture(GL_TEXTURE0);
            gl::Enable(GL_TEXTURE_2D);
            gl::BindTexture(GL_TEXTURE_2D, self.present_tex);
            gl::TexEnvi(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_REPLACE as i32);
            gl::Color4f(1.0, 1.0, 1.0, 1.0);

            gl::DisableClientState(GL_COLOR_ARRAY);
            gl::DisableClientState(GL_NORMAL_ARRAY);
            gl::EnableClientState(GL_VERTEX_ARRAY);
            gl::EnableClientState(GL_TEXTURE_COORD_ARRAY);
            let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            let uvs: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            gl::VertexPointer(2, GL_FLOAT, 0, verts.as_ptr() as *const c_void);
            gl::TexCoordPointer(2, GL_FLOAT, 0, uvs.as_ptr() as *const c_void);
            gl::DrawArrays(GL_TRIANGLE_STRIP, 0, 4);

            // Restore guest GL state.
            gl::MatrixMode(GL_MODELVIEW);
            gl::PopMatrix();
            gl::MatrixMode(GL_PROJECTION);
            gl::PopMatrix();
            gl::MatrixMode(self.matrix_mode);

            gl::TexEnvi(
                GL_TEXTURE_ENV,
                GL_TEXTURE_ENV_MODE,
                self.tex_env_mode as i32,
            );
            gl::BindTexture(GL_TEXTURE_2D, self.bound_texture[0]);
            if !self.texture_2d_enabled[0] {
                gl::Disable(GL_TEXTURE_2D);
            }
            gl::ActiveTexture(GL_TEXTURE0 + self.active_texture_unit as u32);
            gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);

            // Restore even the initial null arrays. Never leave pointers
            // into this presentation frame on the host GL context.
            let vertex = self.vertex_ptr;
            gl::BindBuffer(GL_ARRAY_BUFFER, vertex.vbo);
            gl::VertexPointer(
                vertex.size,
                vertex.kind,
                vertex.stride,
                vertex.ptr as *const c_void,
            );
            let uv = self.texcoord_ptr[0];
            gl::ClientActiveTexture(GL_TEXTURE0);
            gl::BindBuffer(GL_ARRAY_BUFFER, uv.vbo);
            gl::TexCoordPointer(uv.size, uv.kind, uv.stride, uv.ptr as *const c_void);
            gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);
            gl::BindBuffer(GL_ARRAY_BUFFER, self.bound_array_buffer);

            if !self.vertex_array_enabled {
                gl::DisableClientState(GL_VERTEX_ARRAY);
            }
            if !self.texcoord_array_enabled[0] {
                gl::ClientActiveTexture(GL_TEXTURE0);
                gl::DisableClientState(GL_TEXTURE_COORD_ARRAY);
                gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);
            }
            if self.color_array_enabled {
                gl::EnableClientState(GL_COLOR_ARRAY);
            }
            if self.normal_array_enabled {
                gl::EnableClientState(GL_NORMAL_ARRAY);
            }
            if self.blend_enabled {
                gl::Enable(GL_BLEND);
            }
            if self.depth_test_enabled {
                gl::Enable(GL_DEPTH_TEST);
            }
            if self.scissor_enabled {
                gl::Enable(GL_SCISSOR_TEST);
            }
            if self.cull_face_enabled {
                gl::Enable(GL_CULL_FACE);
            }
            if self.alpha_test_enabled {
                gl::Enable(GL_ALPHA_TEST);
            }
            if lighting_was_on {
                gl::Enable(0x0B50);
            }
            if fog_was_on {
                gl::Enable(0x0B60);
            }
            let [r, g, b, a] = self.color_mask;
            gl::ColorMask(r, g, b, a);
            gl::ClearColor(
                self.clear_color[0],
                self.clear_color[1],
                self.clear_color[2],
                self.clear_color[3],
            );
            gl::Color4f(
                self.current_color[0],
                self.current_color[1],
                self.current_color[2],
                self.current_color[3],
            );
            gl::Viewport(
                self.viewport.0,
                self.viewport.1,
                self.viewport.2,
                self.viewport.3,
            );
            Self::bind_fbo_raw(self.bound_framebuffer);
        }
        true
    }

    /// Blit a top-down RGBA video frame onto the window's default framebuffer,
    /// letterboxed inside `viewport` while preserving guest GL state.
    pub fn blit_video_to_window(
        &mut self,
        drawable: (i32, i32),
        viewport: (i32, i32, i32, i32),
        pixels: &[u8],
        w: u32,
        h: u32,
        generation: u64,
    ) {
        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            #[cfg(target_os = "android")]
            if let Some(surface) = &mut self.programmable {
                surface.present_rgba(viewport, pixels, w, h, generation);
                return;
            }
            if !self.native_ready
                || w == 0
                || h == 0
                || pixels.len() < (w as usize) * (h as usize) * 4
            {
                return;
            }
            if self.video_tex == 0 {
                gl::GenTextures(1, &mut self.video_tex);
            }
            if self.video_tex == 0 {
                return;
            }
            Self::bind_fbo_raw(0);
            gl::BindBuffer(GL_ARRAY_BUFFER, 0);
            gl::Disable(GL_BLEND);
            gl::Disable(GL_DEPTH_TEST);
            gl::Disable(GL_SCISSOR_TEST);
            gl::Disable(GL_CULL_FACE);
            gl::Disable(GL_ALPHA_TEST);
            let lighting_was_on = gl::IsEnabled(0x0B50) != 0;
            let fog_was_on = gl::IsEnabled(0x0B60) != 0;
            if lighting_was_on {
                gl::Disable(0x0B50);
            }
            if fog_was_on {
                gl::Disable(0x0B60);
            }
            gl::ColorMask(1, 1, 1, 1);
            gl::Viewport(0, 0, drawable.0, drawable.1);
            gl::ClearColor(0.0, 0.0, 0.0, 1.0);
            gl::Clear(GL_COLOR_BUFFER_BIT);

            let (dx, dy, dw, dh) = aspect_fit_viewport(viewport, w, h);
            gl::Viewport(dx, dy, dw, dh);

            gl::MatrixMode(GL_PROJECTION);
            gl::PushMatrix();
            gl::LoadIdentity();
            gl::MatrixMode(GL_MODELVIEW);
            gl::PushMatrix();
            gl::LoadIdentity();

            gl::ActiveTexture(GL_TEXTURE0);
            gl::ClientActiveTexture(GL_TEXTURE0);
            gl::Enable(GL_TEXTURE_2D);
            gl::BindTexture(GL_TEXTURE_2D, self.video_tex);
            if generation != self.video_gen || self.video_size != (w, h) {
                let mut prev_align = 4;
                gl::GetIntegerv(0x0CF5 /* GL_UNPACK_ALIGNMENT */, &mut prev_align);
                gl::PixelStorei(0x0CF5, 4);
                gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR as i32);
                gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR as i32);
                gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE as i32);
                gl::TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE as i32);
                gl::TexImage2D(
                    GL_TEXTURE_2D,
                    0,
                    GL_RGBA as i32,
                    w as i32,
                    h as i32,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pixels.as_ptr().cast(),
                );
                gl::PixelStorei(0x0CF5, prev_align);
                self.video_size = (w, h);
                self.video_gen = generation;
            }
            gl::TexEnvi(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_REPLACE as i32);
            gl::Color4f(1.0, 1.0, 1.0, 1.0);

            gl::DisableClientState(GL_COLOR_ARRAY);
            gl::DisableClientState(GL_NORMAL_ARRAY);
            gl::EnableClientState(GL_VERTEX_ARRAY);
            gl::EnableClientState(GL_TEXTURE_COORD_ARRAY);
            let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            // Top-down RGBA video frame: map bottom-left vertex to UV (0, 1).
            let uvs: [f32; 8] = [0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0];
            gl::VertexPointer(2, GL_FLOAT, 0, verts.as_ptr() as *const c_void);
            gl::TexCoordPointer(2, GL_FLOAT, 0, uvs.as_ptr() as *const c_void);
            gl::DrawArrays(GL_TRIANGLE_STRIP, 0, 4);

            gl::MatrixMode(GL_MODELVIEW);
            gl::PopMatrix();
            gl::MatrixMode(GL_PROJECTION);
            gl::PopMatrix();
            gl::MatrixMode(self.matrix_mode);

            gl::TexEnvi(
                GL_TEXTURE_ENV,
                GL_TEXTURE_ENV_MODE,
                self.tex_env_mode as i32,
            );
            gl::BindTexture(GL_TEXTURE_2D, self.bound_texture[0]);
            if !self.texture_2d_enabled[0] {
                gl::Disable(GL_TEXTURE_2D);
            }
            gl::ActiveTexture(GL_TEXTURE0 + self.active_texture_unit as u32);
            gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);

            let vertex = self.vertex_ptr;
            gl::BindBuffer(GL_ARRAY_BUFFER, vertex.vbo);
            gl::VertexPointer(
                vertex.size,
                vertex.kind,
                vertex.stride,
                vertex.ptr as *const c_void,
            );
            let uv = self.texcoord_ptr[0];
            gl::ClientActiveTexture(GL_TEXTURE0);
            gl::BindBuffer(GL_ARRAY_BUFFER, uv.vbo);
            gl::TexCoordPointer(uv.size, uv.kind, uv.stride, uv.ptr as *const c_void);
            gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);
            gl::BindBuffer(GL_ARRAY_BUFFER, self.bound_array_buffer);

            if !self.vertex_array_enabled {
                gl::DisableClientState(GL_VERTEX_ARRAY);
            }
            if !self.texcoord_array_enabled[0] {
                gl::ClientActiveTexture(GL_TEXTURE0);
                gl::DisableClientState(GL_TEXTURE_COORD_ARRAY);
                gl::ClientActiveTexture(GL_TEXTURE0 + self.client_active_unit as u32);
            }
            if self.color_array_enabled {
                gl::EnableClientState(GL_COLOR_ARRAY);
            }
            if self.normal_array_enabled {
                gl::EnableClientState(GL_NORMAL_ARRAY);
            }
            if self.blend_enabled {
                gl::Enable(GL_BLEND);
            }
            if self.depth_test_enabled {
                gl::Enable(GL_DEPTH_TEST);
            }
            if self.scissor_enabled {
                gl::Enable(GL_SCISSOR_TEST);
            }
            if self.cull_face_enabled {
                gl::Enable(GL_CULL_FACE);
            }
            if self.alpha_test_enabled {
                gl::Enable(GL_ALPHA_TEST);
            }
            if lighting_was_on {
                gl::Enable(0x0B50);
            }
            if fog_was_on {
                gl::Enable(0x0B60);
            }
            let [r, g, b, a] = self.color_mask;
            gl::ColorMask(r, g, b, a);
            gl::ClearColor(
                self.clear_color[0],
                self.clear_color[1],
                self.clear_color[2],
                self.clear_color[3],
            );
            gl::Color4f(
                self.current_color[0],
                self.current_color[1],
                self.current_color[2],
                self.current_color[3],
            );
            gl::Viewport(
                self.viewport.0,
                self.viewport.1,
                self.viewport.2,
                self.viewport.3,
            );
            Self::bind_fbo_raw(self.bound_framebuffer);
        }
    }

    #[cfg(target_os = "android")]
    unsafe fn bind_fbo_raw(fb: u32) {
        gl::BindFramebufferOES(GL_FRAMEBUFFER_OES, fb);
    }

    #[cfg(all(not(target_os = "android"), target_os = "macos"))]
    unsafe fn bind_fbo_raw(fb: u32) {
        gl::BindFramebufferEXT(GL_FRAMEBUFFER_OES, fb);
    }

    fn pvrtc_layout(format: u32, w: i32, h: i32, size: i32) -> Option<(bool, bool)> {
        if w <= 0
            || h <= 0
            || !(w as u32).is_power_of_two()
            || !(h as u32).is_power_of_two()
            || size <= 0
            || crate::gles::util::pvrtc_payload_size(format, w, h) != Some(size as usize)
        {
            return None;
        }
        crate::gles::util::pvrtc_format_properties(format)
    }

    #[cfg(any(target_os = "android", target_os = "macos", test))]
    fn decode_guest_pvrtc(
        mem: &Mem64,
        format: u32,
        w: i32,
        h: i32,
        size: i32,
        ptr: u64,
    ) -> Result<Option<Vec<u32>>, String> {
        let Some((two_bit, opaque)) = Self::pvrtc_layout(format, w, h, size) else {
            return Ok(None);
        };
        let data = mem
            .native_slice(ptr, size as usize)
            .ok_or_else(|| format!("unmapped PVRTC source {ptr:#x} ({size} bytes)"))?;
        Ok(Some(crate::image::decode_pvrtc_with_alpha(
            data, two_bit, w as u32, h as u32, opaque,
        )))
    }

    pub fn handle(
        &mut self,
        name: &str,
        args: &[u64],
        floats: &[f32],
        stack_args: &[u64],
        mem: &mut Mem64,
    ) -> Result<u64, String> {
        #[cfg(target_os = "android")]
        if self.programmable.is_some() {
            android_host_egl::ensure()?;
            if self.presented
                && (name.starts_with("glDraw")
                    || name.starts_with("glClear")
                    || name.starts_with("glBlitFramebuffer")
                    || name.starts_with("glInvalidate")
                    || name.starts_with("glRenderbufferStorage")
                    || name.starts_with("glDeleteRenderbuffers"))
                && !self.stage_pending()
            {
                return Err("Failed to preserve pending EAGL frame".into());
            }
        }
        self.calls += 1;
        match name {
            "glDiscardFramebufferEXT" => return self.discard_framebuffer(args, mem),
            "glGetError" if std::mem::take(&mut self.pending_invalid_enum) => return Ok(0x0500),
            "glGetError" if std::mem::take(&mut self.pending_invalid_value) => return Ok(0x0501),
            _ => {}
        }
        #[cfg(target_os = "android")]
        if self.programmable.is_some() {
            if self.trace_gl {
                *self.call_counts.entry(name.to_owned()).or_insert(0) += 1;
            }
            let drawable = self.programmable.as_mut().unwrap();
            if matches!(name, "glTexImage2D" | "glTexSubImage2D")
                && args.len() >= 8
                && args[6] as u32 == GL_BGRA_EXT
                && args[7] as u32 == GL_UNSIGNED_BYTE
                && (name == "glTexSubImage2D"
                    || matches!(args[2] as u32, GL_RGBA | GL_BGRA_EXT | 0x8058))
            {
                let r = unsafe { drawable.bgra_upload(name, args, floats, stack_args, mem) };
                if self.trace_gl {
                    static BGRA_N: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    if BGRA_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 24 {
                        log!(
                            "[tex-upload] bgra {name} w={} h={} fmt={:#x} ifmt={:#x}",
                            args.get(if name == "glTexSubImage2D" { 4 } else { 3 })
                                .copied()
                                .unwrap_or(0),
                            args.get(if name == "glTexSubImage2D" { 5 } else { 4 })
                                .copied()
                                .unwrap_or(0),
                            args[6],
                            args[2]
                        );
                    }
                }
                return r;
            }
            if name == "glCompressedTexImage2D" && args.len() >= 8 {
                let (format, w, h, len) = (
                    args[2] as u32,
                    args[3] as i32,
                    args[4] as i32,
                    args[6] as i32,
                );
                if let Some((two_bit, opaque)) = Self::pvrtc_layout(format, w, h, len) {
                    unsafe {
                        let pbo = programmable::UnpackBuffer::current();
                        if pbo.bound() {
                            if let Some(rgba) = pbo.convert(args[7], len as usize, |bytes| {
                                crate::image::decode_pvrtc_with_alpha(
                                    bytes, two_bit, w as u32, h as u32, opaque,
                                )
                            }) {
                                pbo.with_client(|| programmable::upload_rgba(args, &rgba));
                            }
                            return Ok(0);
                        }
                        if args[7] != 0 {
                            if let Some(rgba) =
                                Self::decode_guest_pvrtc(mem, format, w, h, len, args[7])?
                            {
                                programmable::upload_rgba(args, &rgba);
                                if self.trace_gl {
                                    static PVR_N: std::sync::atomic::AtomicUsize =
                                        std::sync::atomic::AtomicUsize::new(0);
                                    if PVR_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 24
                                    {
                                        log!(
                                            "[tex-upload] pvrtc fmt={format:#x} {w}x{h} len={len}"
                                        );
                                    }
                                }
                                return Ok(0);
                            }
                        }
                    }
                }
            }
            let core = match name {
                "glBlendEquationOES"
                | "glBlendEquationSeparateOES"
                | "glBlendFuncSeparateOES"
                | "glBindVertexArrayOES"
                | "glDeleteVertexArraysOES"
                | "glGenVertexArraysOES"
                | "glIsVertexArrayOES" => name.trim_end_matches("OES"),
                "glDrawArraysInstancedEXT"
                | "glDrawElementsInstancedEXT"
                | "glVertexAttribDivisorEXT" => name.trim_end_matches("EXT"),
                _ => name,
            };
            let is_draw = matches!(
                core,
                "glDrawArrays"
                    | "glDrawElements"
                    | "glDrawArraysInstanced"
                    | "glDrawElementsInstanced"
                    | "glDrawRangeElements"
            );
            // Pass ALPHA, LUMINANCE and LUMINANCE_ALPHA through unchanged.
            // The driver must see the original format for sampling, subimage
            // validation and PBO offsets, including null data allocations.
            if args.len() >= 8 {
                if matches!(core, "glVertexAttribPointer" | "glVertexAttribIPointer") {
                    unsafe { self.client_arrays.note_pointer(args[0] as u32) };
                } else if is_draw {
                    if !unsafe { self.client_arrays.check_draw(mem, core, args)? } {
                        return Ok(0);
                    }
                } else if core.starts_with("glGetVertexAttrib") {
                    use PomeHLE_gl_bindings::gles30 as es;
                    let bytes = match core {
                        "glGetVertexAttribPointerv" => 8,
                        _ if args[1] as u32 == es::CURRENT_VERTEX_ATTRIB => 16,
                        _ => 4,
                    };
                    if !mem.is_native() || !mem.native_contains(args[2], bytes) {
                        return Err(format!("unmapped {core} output at {:#x}", args[2]));
                    }
                }
            }
            let dispatched = unsafe { programmable::dispatch(core, args, floats, stack_args) };
            if let Some(result) = dispatched {
                if self.trace_gl && is_draw {
                    // GetError is destructive. Diagnostics must leave pending errors for the app.
                    let info = unsafe { programmable::draw_info(core, args) };
                    if self.recent_draws.len() >= 10 {
                        self.recent_draws.remove(0);
                    }
                    self.recent_draws.push(info);
                }
                match core {
                    "glGetError" if self.trace_gl && result != 0 => {
                        log!("[arm64-gles] guest glGetError returned {result:#x}");
                    }
                    "glDrawArrays"
                    | "glDrawElements"
                    | "glDrawArraysInstanced"
                    | "glDrawElementsInstanced"
                    | "glDrawRangeElements" => {
                        self.draw_calls_total += 1;
                    }
                    "glTexImage2D" | "glTexSubImage2D" | "glCompressedTexImage2D" => {
                        if self.trace_gl {
                            static TEX_LOG_N: std::sync::atomic::AtomicUsize =
                                std::sync::atomic::AtomicUsize::new(0);
                            let n = TEX_LOG_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if n < 48 {
                                log!(
                                    "[tex-upload] passthrough {name} a={:x?} s0={:#x}",
                                    &args[..8],
                                    stack_args.first().copied().unwrap_or(0)
                                );
                            }
                        }
                    }
                    "glUseProgram" => self
                        .contexts
                        .used_program(self.active_guest, args[0] as u32),
                    // Some drivers drop the name on the deleting thread even
                    // while a peer still has the program current.
                    "glIsProgram"
                        if result == 0
                            && self
                                .contexts
                                .program_in_use(self.active_guest, args[0] as u32) =>
                    {
                        return Ok(1);
                    }
                    "glCompileShader" if !args.is_empty() => {
                        let sh = args[0] as u32;
                        match unsafe { programmable::compile_status(sh) } {
                            (true, _) => self.shaders_compiled_ok += 1,
                            (false, log) => log!("[arm64-gles] shader {sh} compile failed: {log}"),
                        }
                    }
                    "glLinkProgram" if !args.is_empty() => {
                        let pr = args[0] as u32;
                        match unsafe { programmable::link_status(pr) } {
                            (true, _) => self.programs_linked_ok += 1,
                            (false, log) => log!("[arm64-gles] program {pr} link failed: {log}"),
                        }
                    }
                    _ => {}
                }
                return Ok(result);
            }
            if !self.unknown.iter().any(|s| s == name) {
                self.unknown.push(name.to_owned());
                log!("[arm64-gles] unsupported GLES call {name}");
            }
            return Err(format!("GLES driver cannot dispatch {name}"));
        }
        let a = |i: usize| -> u64 {
            if i < args.len() {
                args[i]
            } else {
                stack_args.get(i.saturating_sub(8)).copied().unwrap_or(0)
            }
        };
        let u32_at = |i: usize| a(i) as u32;
        let i32_at = |i: usize| a(i) as i32;

        // Guest client array state is independent of the temporary arrays
        // used when presenting the window. A pointer can also be a VBO byte
        // offset. Preserve all 64 bits without dereferencing or translating it.
        match name {
            "glGetPointerv" => {
                let pointer = match u32_at(0) {
                    GL_VERTEX_ARRAY_POINTER => self.vertex_ptr.ptr,
                    GL_NORMAL_ARRAY_POINTER => self.normal_ptr,
                    GL_COLOR_ARRAY_POINTER => self.color_ptr,
                    GL_TEXTURE_COORD_ARRAY_POINTER => {
                        self.texcoord_ptr[self.client_active_unit].ptr
                    }
                    _ => {
                        // Let the driver set the GL error for invalid queries.
                        #[cfg(any(target_os = "android", target_os = "macos"))]
                        if self.native_ready {
                            let mut unused = std::ptr::null_mut();
                            unsafe { gl::GetPointerv(u32_at(0), &raw mut unused) };
                        }
                        return Ok(0);
                    }
                };
                if a(1) != 0 {
                    mem.write_u64(a(1), pointer)
                        .ok_or_else(|| format!("glGetPointerv: unmapped output {:#x}", a(1)))?;
                }
                return Ok(0);
            }
            "glClientActiveTexture" => {
                let unit = u32_at(0).wrapping_sub(GL_TEXTURE0) as usize;
                if unit < self.texcoord_ptr.len() {
                    self.client_active_unit = unit;
                }
                #[cfg(any(target_os = "android", target_os = "macos"))]
                if self.native_ready {
                    unsafe { gl::ClientActiveTexture(u32_at(0)) };
                }
                return Ok(0);
            }
            "glBindBuffer" => {
                match u32_at(0) {
                    GL_ARRAY_BUFFER => self.bound_array_buffer = u32_at(1),
                    GL_ELEMENT_ARRAY_BUFFER => self.bound_element_buffer = u32_at(1),
                    _ => {}
                }
                #[cfg(any(target_os = "android", target_os = "macos"))]
                if self.native_ready {
                    unsafe { gl::BindBuffer(u32_at(0), u32_at(1)) };
                }
                return Ok(0);
            }
            "glVertexPointer" | "glTexCoordPointer" | "glColorPointer" | "glNormalPointer" => {
                let first = usize::from(name != "glNormalPointer");
                let size = if first == 0 { 3 } else { i32_at(0) };
                let kind = u32_at(first);
                let stride = i32_at(first + 1);
                let ptr = a(first + 2);
                // Invalid setters leave the previous pointer intact.
                const GL_BYTE: u32 = 0x1400;
                const GL_SHORT: u32 = 0x1402;
                const GL_FIXED: u32 = 0x140c;
                let valid = if name == "glColorPointer" {
                    size == 4 && matches!(kind, GL_UNSIGNED_BYTE | GL_FLOAT | GL_FIXED)
                } else {
                    (2..=4).contains(&size)
                        && matches!(kind, GL_BYTE | GL_SHORT | GL_FLOAT | GL_FIXED)
                };
                if valid && stride >= 0 {
                    let array = ClientPtr {
                        size,
                        kind,
                        stride,
                        ptr,
                        vbo: self.bound_array_buffer,
                    };
                    match name {
                        "glVertexPointer" => self.vertex_ptr = array,
                        "glTexCoordPointer" => self.texcoord_ptr[self.client_active_unit] = array,
                        "glColorPointer" => self.color_ptr = ptr,
                        _ => self.normal_ptr = ptr,
                    }
                }
                #[cfg(any(target_os = "android", target_os = "macos"))]
                if self.native_ready {
                    let p = ptr as *const c_void;
                    unsafe {
                        match name {
                            "glVertexPointer" => gl::VertexPointer(size, kind, stride, p),
                            "glTexCoordPointer" => gl::TexCoordPointer(size, kind, stride, p),
                            "glColorPointer" => gl::ColorPointer(size, kind, stride, p),
                            _ => gl::NormalPointer(kind, stride, p),
                        }
                    }
                }
                return Ok(0);
            }
            _ => {}
        }
        if name == "glGetString" {
            let query = u32_at(0);
            // GL_VENDOR through GL_EXTENSIONS are contiguous in ES1.
            if (0x1f00..=0x1f03).contains(&query) {
                #[cfg(target_os = "android")]
                if query == gl::EXTENSIONS
                    && self.native_ready
                    && gl::BlendEquationOES::is_loaded()
                    && gl::BlendEquationSeparateOES::is_loaded()
                    && gl::BlendFuncSeparateOES::is_loaded()
                {
                    return Ok(self.es1_strings[4]);
                }
                return Ok(self.es1_strings[(query - 0x1f00) as usize]);
            }
            // Keep the error in the same driver context as other commands.
            // A desktop driver may accept extra enums unavailable to ES1.
            #[cfg(any(target_os = "android", target_os = "macos"))]
            if self.native_ready
                && gl::GetString::is_loaded()
                && unsafe { gl::GetString(query) }.is_null()
            {
                return Ok(0);
            }
            self.pending_invalid_enum = true;
            return Ok(0);
        }
        if !self.native_ready {
            // Headless unit tests without a window/GL context: keep minimal
            // return values so non-rendering tests continue to pass.
            return match name {
                "glCheckFramebufferStatusOES" | "glCheckFramebufferStatus" => {
                    Ok(GL_FRAMEBUFFER_COMPLETE_OES as u64)
                }
                "glGetRenderbufferParameterivOES" | "glGetRenderbufferParameteriv" => {
                    let v = match u32_at(1) {
                        GL_RENDERBUFFER_WIDTH_OES => self.renderbuffer_size.0 as u32,
                        GL_RENDERBUFFER_HEIGHT_OES => self.renderbuffer_size.1 as u32,
                        _ => 0,
                    };
                    if a(2) != 0 {
                        let _ = mem.write_bytes(a(2), &v.to_le_bytes());
                    }
                    Ok(0)
                }
                "glDrawArrays" | "glDrawElements" => {
                    if self.first_draw.is_none() {
                        self.first_draw = Some(format!("{name}(mode={:#x})", u32_at(0)));
                    }
                    Ok(0)
                }
                _ => Ok(0),
            };
        }

        #[cfg(any(target_os = "android", target_os = "macos"))]
        unsafe {
            if args.len() < 8 || floats.len() < 8 {
                return Err(format!("incomplete ARM64 register frame for {name}"));
            }
            // Mirror only state needed to restore the guest after presenting.
            // The generated call below owns the actual driver ABI.
            match name {
                "glBindFramebufferOES" | "glBindFramebuffer" if u32_at(0) == GL_FRAMEBUFFER_OES => {
                    self.bound_framebuffer = u32_at(1);
                }
                "glBindRenderbufferOES" | "glBindRenderbuffer"
                    if u32_at(0) == GL_RENDERBUFFER_OES =>
                {
                    self.bound_renderbuffer = u32_at(1);
                }
                "glRenderbufferStorageOES" | "glRenderbufferStorage"
                    if u32_at(0) == GL_RENDERBUFFER_OES && i32_at(2) > 0 && i32_at(3) > 0 =>
                {
                    self.renderbuffer_size = (i32_at(2), i32_at(3));
                    if self.bound_renderbuffer == self.present_rb && self.present_rb != 0 {
                        self.ensure_present_texture(u32_at(2), u32_at(3));
                        return Ok(0);
                    }
                }
                "glFramebufferRenderbufferOES" | "glFramebufferRenderbuffer"
                    if u32_at(0) == GL_FRAMEBUFFER_OES
                        && u32_at(1) == GL_COLOR_ATTACHMENT0_OES
                        && u32_at(2) == GL_RENDERBUFFER_OES
                        && u32_at(3) != 0
                        && u32_at(3) == self.present_rb
                        && self.present_tex != 0 =>
                {
                    self.present_fb = self.bound_framebuffer;
                    return self.handle_es1(
                        "glFramebufferTexture2DOES",
                        &[
                            a(0),
                            a(1),
                            GL_TEXTURE_2D as u64,
                            self.present_tex as u64,
                            0,
                            0,
                            0,
                            0,
                        ],
                        floats,
                        stack_args,
                        mem,
                    );
                }
                "glGetRenderbufferParameterivOES" | "glGetRenderbufferParameteriv"
                    if u32_at(0) == GL_RENDERBUFFER_OES
                        && self.bound_renderbuffer == self.present_rb
                        && self.present_rb != 0
                        && matches!(
                            u32_at(1),
                            GL_RENDERBUFFER_WIDTH_OES | GL_RENDERBUFFER_HEIGHT_OES
                        ) =>
                {
                    let size = if u32_at(1) == GL_RENDERBUFFER_WIDTH_OES {
                        self.present_size.0
                    } else {
                        self.present_size.1
                    };
                    if a(2) != 0 {
                        mem.write_bytes(a(2), &size.to_le_bytes())
                            .ok_or_else(|| format!("unmapped {name} destination"))?;
                    }
                    return Ok(0);
                }
                "glBindTexture" if u32_at(0) == GL_TEXTURE_2D => {
                    self.bound_texture[self.active_texture_unit] = u32_at(1)
                }
                "glActiveTexture" => {
                    let unit = u32_at(0).wrapping_sub(GL_TEXTURE0) as usize;
                    if unit < self.bound_texture.len() {
                        self.active_texture_unit = unit;
                    }
                }
                "glTexImage2D" | "glTexSubImage2D"
                    if u32_at(6) == GL_BGRA_EXT
                        && u32_at(7) == GL_UNSIGNED_BYTE
                        && (name == "glTexSubImage2D"
                            || matches!(u32_at(2), GL_BGRA_EXT | GL_RGBA)) =>
                {
                    let sub = name == "glTexSubImage2D";
                    let i = if sub { 4 } else { 3 };
                    let (w, h) = (i32_at(i), i32_at(i + 1));
                    let data = *stack_args.first().ok_or("missing texture address")?;
                    let converted;
                    let pixels = if data != 0 && w > 0 && h > 0 {
                        converted = convert_bgra(
                            mem,
                            transfer(crate::gles::pixel_transfer::Direction::Unpack2D),
                            data,
                            w,
                            h,
                        )?;
                        converted.as_ptr().cast()
                    } else {
                        data as *const c_void
                    };
                    if sub {
                        gl::TexSubImage2D(
                            u32_at(0),
                            i32_at(1),
                            i32_at(2),
                            i32_at(3),
                            w,
                            h,
                            GL_RGBA,
                            GL_UNSIGNED_BYTE,
                            pixels,
                        );
                    } else {
                        gl::TexImage2D(
                            u32_at(0),
                            i32_at(1),
                            GL_RGBA as i32,
                            w,
                            h,
                            i32_at(5),
                            GL_RGBA,
                            GL_UNSIGNED_BYTE,
                            pixels,
                        );
                    }
                    return Ok(0);
                }
                "glCompressedTexImage2D" if a(7) != 0 => {
                    if let Some(rgba) = Self::decode_guest_pvrtc(
                        mem,
                        u32_at(2),
                        i32_at(3),
                        i32_at(4),
                        i32_at(6),
                        a(7),
                    )? {
                        gl::TexImage2D(
                            u32_at(0),
                            i32_at(1),
                            GL_RGBA as i32,
                            i32_at(3),
                            i32_at(4),
                            i32_at(5),
                            GL_RGBA,
                            GL_UNSIGNED_BYTE,
                            rgba.as_ptr().cast(),
                        );
                        return Ok(0);
                    }
                }
                // Unlike scalar/matrix queries, this integer state can
                // exceed the desktop fixed-point converter's temporary.
                #[cfg(target_os = "macos")]
                "glGetFixedv" if u32_at(0) == 0x86a3 => {
                    return self.handle_es1("glGetIntegerv", args, floats, stack_args, mem);
                }
                "glMatrixMode" if matches!(u32_at(0), GL_MODELVIEW | GL_PROJECTION | 0x1702) => {
                    self.matrix_mode = u32_at(0)
                }
                "glTexEnvi" | "glTexEnvf" | "glTexEnvx"
                    if self.active_texture_unit == 0
                        && u32_at(0) == GL_TEXTURE_ENV
                        && u32_at(1) == GL_TEXTURE_ENV_MODE =>
                {
                    self.tex_env_mode = if name == "glTexEnvf" {
                        floats[0] as u32
                    } else {
                        u32_at(2)
                    };
                }
                "glEnable" | "glDisable" => {
                    let on = name == "glEnable";
                    match u32_at(0) {
                        GL_TEXTURE_2D => self.texture_2d_enabled[self.active_texture_unit] = on,
                        GL_BLEND => self.blend_enabled = on,
                        GL_DEPTH_TEST => self.depth_test_enabled = on,
                        GL_SCISSOR_TEST => self.scissor_enabled = on,
                        GL_CULL_FACE => self.cull_face_enabled = on,
                        GL_ALPHA_TEST => self.alpha_test_enabled = on,
                        _ => {}
                    }
                }
                "glEnableClientState" | "glDisableClientState" => {
                    let on = name == "glEnableClientState";
                    match u32_at(0) {
                        GL_VERTEX_ARRAY => self.vertex_array_enabled = on,
                        GL_TEXTURE_COORD_ARRAY => {
                            self.texcoord_array_enabled[self.client_active_unit] = on
                        }
                        GL_COLOR_ARRAY => self.color_array_enabled = on,
                        GL_NORMAL_ARRAY => self.normal_array_enabled = on,
                        _ => {}
                    }
                }
                "glViewport" if i32_at(2) >= 0 && i32_at(3) >= 0 => {
                    self.viewport = (i32_at(0), i32_at(1), i32_at(2), i32_at(3))
                }
                "glColorMask" => self.color_mask = std::array::from_fn(|i| a(i) as u8),
                "glClearColor" => self.clear_color.copy_from_slice(&floats[..4]),
                "glColor4f" => self.current_color.copy_from_slice(&floats[..4]),
                "glColor4ub" => {
                    self.current_color = std::array::from_fn(|i| a(i) as u8 as f32 / 255.)
                }
                "glClearColorx" => {
                    self.clear_color = std::array::from_fn(|i| fixed_to_f32(i32_at(i)))
                }
                "glColor4x" => {
                    self.current_color = std::array::from_fn(|i| fixed_to_f32(i32_at(i)))
                }
                "glDrawArrays" if self.first_draw.is_none() => {
                    self.first_draw = Some(format!(
                        "glDrawArrays(mode={:#x}, first={}, count={})",
                        u32_at(0),
                        i32_at(1),
                        i32_at(2)
                    ));
                }
                "glDrawElements" if self.first_draw.is_none() => {
                    self.first_draw = Some(format!(
                        "glDrawElements(mode={:#x}, count={}, type={:#x})",
                        u32_at(0),
                        i32_at(1),
                        u32_at(2)
                    ));
                }
                _ => {}
            }
            self.handle_es1(name, args, floats, stack_args, mem)
        }
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        Ok(0)
    }

    #[cfg(any(target_os = "android", target_os = "macos"))]
    unsafe fn handle_es1(
        &mut self,
        name: &str,
        args: &[u64],
        floats: &[f32],
        stack: &[u64],
        mem: &Mem64,
    ) -> Result<u64, String> {
        #[cfg(target_os = "macos")]
        use crate::gles::GLES;
        use gl as es;
        #[cfg(target_os = "macos")]
        let mut compat = self.compat.current();
        Ok(include!(concat!(env!("OUT_DIR"), "/gles11_dispatch.rs")))
    }

    fn unsupported_es1(&mut self, name: &str) -> Result<u64, String> {
        if !self.unknown.iter().any(|s| s == name) {
            self.unknown.push(name.to_owned());
            log!("[arm64-gles] unsupported ES1 call {name}");
        }
        Ok(0)
    }

    // EXT_discard_framebuffer applies to the binding at the call site. Never
    // replay it after a swap, when a different framebuffer may be current.
    fn discard_framebuffer(&mut self, args: &[u64], mem: &Mem64) -> Result<u64, String> {
        let &[target, count, ptr, ..] = args else {
            return Err("glDiscardFramebufferEXT: incomplete arguments".into());
        };
        if target as u32 != GL_FRAMEBUFFER_OES {
            self.pending_invalid_enum = true;
            return Ok(0);
        }
        let count = count as i32;
        if count < 0 {
            self.pending_invalid_value = true;
            return Ok(0);
        }
        if count == 0 {
            return Ok(0);
        }
        let size = (count as usize)
            .checked_mul(4)
            .ok_or("Framebuffer attachment size overflow")?;
        if ptr.checked_add(size as u64).is_none()
            || (mem.is_native() && !mem.native_contains(ptr, size))
        {
            return Err(format!("Unmapped framebuffer attachment list at {ptr:#x}"));
        }

        let mut binding = self.bound_framebuffer as i32;
        #[cfg(target_os = "android")]
        let programmable = self.programmable.is_some();
        #[cfg(any(target_os = "android", target_os = "macos"))]
        if self.native_ready {
            // Account for binding changes caused by deleting a framebuffer.
            unsafe {
                #[cfg(target_os = "android")]
                let get = if programmable {
                    PomeHLE_gl_bindings::gles30::GetIntegerv
                } else {
                    gl::GetIntegerv
                };
                #[cfg(target_os = "macos")]
                let get = gl::GetIntegerv;
                get(0x8ca6, &mut binding); // FRAMEBUFFER_BINDING
            }
        }
        // The default framebuffer uses COLOR/DEPTH/STENCIL instead of FBO
        // attachment enums. Validate the entire list before issuing the hint.
        let allowed = if binding == 0 {
            [0x1800, 0x1801, 0x1802]
        } else {
            [GL_COLOR_ATTACHMENT0_OES, 0x8d00, 0x8d20]
        };
        let mut attachments = [0; 3];
        let mut n = 0;
        for i in 0..count {
            let item = mem
                .read_u32(ptr + i as u64 * 4)
                .ok_or("Unreadable framebuffer attachment")?;
            if !allowed.contains(&item) {
                self.pending_invalid_enum = true;
                return Ok(0);
            }
            // presentRenderbuffer may still be waiting for the window blit.
            if !(self.presented && item == allowed[0]) && !attachments[..n].contains(&item) {
                attachments[n] = item;
                n += 1;
            }
        }
        #[cfg(target_os = "android")]
        if self.native_ready && n != 0 {
            // The discard is an optimization hint. Retain contents when the
            // host has no matching entry point.
            unsafe {
                use PomeHLE_gl_bindings::gles30 as es;
                if programmable && es::DiscardFramebufferEXT::is_loaded() {
                    es::DiscardFramebufferEXT(GL_FRAMEBUFFER_OES, n as i32, attachments.as_ptr());
                } else if !programmable && gl::DiscardFramebufferEXT::is_loaded() {
                    gl::DiscardFramebufferEXT(GL_FRAMEBUFFER_OES, n as i32, attachments.as_ptr());
                }
            }
        }
        Ok(0)
    }

    fn trace_summary(&self) -> String {
        #[allow(unused_mut)]
        let mut extra = format!(
            "draws={} sh_ok={} pr_ok={}",
            self.draw_calls_total, self.shaders_compiled_ok, self.programs_linked_ok
        );
        #[cfg(target_os = "android")]
        if let Some(drawable) = &self.programmable {
            extra.push(' ');
            if self.contexts.current(self.active_guest) {
                extra.push_str(&unsafe { drawable.trace_summary() });
            }
            if self.trace_gl {
                let mut counts: Vec<_> = self.call_counts.iter().collect();
                counts.sort_by(|a, b| b.1.cmp(a.1));
                let top: Vec<String> = counts
                    .iter()
                    .take(12)
                    .map(|(k, v)| format!("{k}:{v}"))
                    .collect();
                extra.push_str(&format!(
                    " top=[{}] last_draws={:?}",
                    top.join(","),
                    self.recent_draws
                ));
                static DUMPED_ALL: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if self.draw_calls_total > 2000
                    && !DUMPED_ALL.swap(true, std::sync::atomic::Ordering::Relaxed)
                {
                    let mut all: Vec<String> = self
                        .call_counts
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect();
                    all.sort();
                    log!("[gl-hist] {}", all.join(" "));
                }
            }
        }
        extra
    }

    pub fn draw_diagnostics(&self, trace: bool) -> String {
        let extra = if trace {
            self.trace_summary()
        } else {
            String::new()
        };
        format!(
            "native={} fbo={} tex={} viewport={:?} {extra}",
            self.native_ready, self.bound_framebuffer, self.present_tex, self.viewport
        )
    }

    pub fn save_texture_png(&self, _name: u32, _path: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn debug_state(&self) -> ((i32, i32, i32, i32), u32, [f32; 4]) {
        (self.viewport, self.bound_framebuffer, self.clear_color)
    }

    pub fn texture_ids(&self) -> Vec<u32> {
        Vec::new()
    }

    pub fn framebuffer(&self) -> (u32, u32, &'static [u8]) {
        (self.present_size.0, self.present_size.1, &[])
    }

    pub fn save_png(&self, _path: &str) -> Result<(), String> {
        Ok(())
    }
}

fn stack_arg(stack: &[u64], offset: usize, width: usize) -> Option<u64> {
    let word = *stack.get(offset / 8)?;
    match (offset % 8, width) {
        (0, 8) => Some(word),
        (0, 4) => Some(word as u32 as u64),
        (4, 4) => Some(word >> 32),
        _ => None,
    }
}

#[cfg(any(target_os = "android", target_os = "macos"))]
unsafe fn transfer(
    direction: crate::gles::pixel_transfer::Direction,
) -> crate::gles::pixel_transfer::Transfer {
    crate::gles::pixel_transfer::Transfer::query(direction, false, |key| {
        let mut value = 0;
        gl::GetIntegerv(key, &mut value);
        value
    })
}

// ES1 has client memory here, not ES3 pixel-buffer offsets. Negative lengths
// touch no bytes; the driver must still see the command to report the error.
#[cfg(any(target_os = "android", target_os = "macos"))]
unsafe fn check_client(
    mem: &Mem64,
    name: &str,
    args: &[u64],
    ptr: u64,
    pname: u32,
) -> Result<(), String> {
    use crate::gles::pixel_transfer::Direction;
    let i = |n: usize| args[n] as i32;
    let count = |n: usize| i(n).max(0) as usize;
    let len = match name.trim_end_matches("OES") {
        "glTexImage2D" | "glBufferData" if ptr == 0 => return Ok(()),
        "glTexImage2D" | "glTexSubImage2D" | "glReadPixels" => {
            let (direction, at, fmt) = match name {
                "glReadPixels" => (Direction::Pack, 2, 4),
                "glTexSubImage2D" => (Direction::Unpack2D, 4, 6),
                _ => (Direction::Unpack2D, 3, 6),
            };
            transfer(direction)
                .layout(i(at), i(at + 1), 1, args[fmt] as u32, args[fmt + 1] as u32)
                .ok_or_else(|| format!("invalid {name} pixel layout"))?
                .len
        }
        "glBufferData" => (args[1] as isize).max(0) as usize,
        "glBufferSubData" => (args[2] as isize).max(0) as usize,
        "glCompressedTexImage2D" => count(6),
        "glCompressedTexSubImage2D" => count(7),
        "glGenBuffers"
        | "glGenTextures"
        | "glGenFramebuffers"
        | "glGenRenderbuffers"
        | "glDeleteBuffers"
        | "glDeleteTextures"
        | "glDeleteFramebuffers"
        | "glDeleteRenderbuffers" => count(0) * 4,
        "glClipPlanef" | "glClipPlanex" | "glGetClipPlanef" | "glGetClipPlanex" => 16,
        "glLoadMatrixf" | "glLoadMatrixx" | "glMultMatrixf" | "glMultMatrixx" => 64,
        "glGetBufferParameteriv"
        | "glGetRenderbufferParameteriv"
        | "glGetFramebufferAttachmentParameteriv" => 4,
        _ => {
            let components = if pname == 0x86a3 {
                let mut n = 0;
                gl::GetIntegerv(0x86a2, &mut n);
                n.max(0) as usize
            } else {
                crate::gles::gles1_on_gl2::param_components(pname)
            };
            components * if name == "glGetBooleanv" { 1 } else { 4 }
        }
    };
    if mem.is_native() && mem.native_contains(ptr, len) {
        Ok(())
    } else {
        Err(format!(
            "unmapped {name} client data at {ptr:#x} ({len} bytes)"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: u64 = 0x1_0040_0000;

    fn setup() -> (Gles64, Mem64) {
        let mut mem = Mem64::new();
        mem.map_zeroed_range(OUTPUT, 0x10000).unwrap();
        (Gles64::new(&mut mem).unwrap(), mem)
    }

    fn call(gles: &mut Gles64, mem: &mut Mem64, name: &str, args: &[u64]) {
        gles.handle(name, args, &[], &[], mem).unwrap();
    }

    fn query(gles: &mut Gles64, mem: &mut Mem64, pname: u32) -> u64 {
        mem.write_u64(OUTPUT, u64::MAX).unwrap();
        mem.write_u64(OUTPUT + 8, 123).unwrap();
        call(gles, mem, "glGetPointerv", &[pname.into(), OUTPUT]);
        assert_eq!(mem.read_u64(OUTPUT + 8), Some(123));
        mem.read_u64(OUTPUT).unwrap()
    }

    #[test]
    fn discard_checks_binding_and_entire_list_without_a_driver() {
        let (mut g, mut m) = setup();
        let mut discard = |binding, values: &[u32]| {
            g.bound_framebuffer = binding;
            for (i, &value) in values.iter().enumerate() {
                m.write_u32(OUTPUT + 4 * i as u64, value).unwrap();
            }
            call(
                &mut g,
                &mut m,
                "glDiscardFramebufferEXT",
                &[0x8d40, values.len() as u64, OUTPUT],
            );
            let error = g.handle("glGetError", &[], &[], &[], &mut m).unwrap();
            assert_eq!(g.handle("glGetError", &[], &[], &[], &mut m), Ok(0));
            error
        };
        assert_eq!(discard(0, &[0x1800, 0x1801, 0x1802]), 0);
        assert_eq!(discard(0, &[0x8ce0]), 0x0500);
        assert_eq!(discard(1, &[0x8ce0, 0x8d00, 0x8d20, 0x8d20]), 0);
        let mut tags = [0x8d00; 65];
        tags[64] = 0x1800;
        assert_eq!(discard(1, &tags), 0x0500);
        assert!(g
            .handle(
                "glDiscardFramebufferEXT",
                &[0x8d40, 1, u64::MAX],
                &[],
                &[],
                &mut m
            )
            .is_err());
    }

    #[test]
    fn es1_headless_strings_keep_storage_and_consume_invalid_enum_once() {
        let (mut g, mut m) = setup();
        let mut query = |name, key| g.handle(name, &[key], &[], &[], &mut m).unwrap();
        let version = query("glGetString", 0x1f02);
        assert_ne!(version, 0);
        for key in 0x1f00..=0x1f03 {
            assert_ne!(query("glGetString", key), 0);
        }
        assert_eq!(query("glGetError", 0), 0);
        assert_eq!(query("glGetString", 0xffff), 0);
        assert_eq!(query("glGetString", 0x1f02), version);
        assert_eq!(query("glGetError", 0), 0x0500);
        assert_eq!(query("glGetError", 0), 0);
        let text = b"OpenGL ES-CM 1.1\0";
        assert_eq!(m.read_bytes(version, text.len()).unwrap(), text);
    }

    #[test]
    fn client_pointer_save_restore_replaces_uninitialized_output() {
        let (mut g, mut m) = setup();
        let vertex = 0x4_001c_dd98;
        let uv = 0x72_390e_0b08;
        assert_eq!(query(&mut g, &mut m, GL_VERTEX_ARRAY_POINTER), 0);
        call(&mut g, &mut m, "glVertexPointer", &[2, 0x1406, 0, vertex]);
        call(&mut g, &mut m, "glTexCoordPointer", &[2, 0x1406, 0, uv]);
        call(
            &mut g,
            &mut m,
            "glColorPointer",
            &[4, 0x1401, 0, 0x6_0000_0030],
        );
        call(
            &mut g,
            &mut m,
            "glNormalPointer",
            &[0x1406, 12, 0x6_0000_0040],
        );
        let saved = query(&mut g, &mut m, GL_VERTEX_ARRAY_POINTER);
        assert_eq!(saved, vertex);
        assert_eq!(query(&mut g, &mut m, GL_TEXTURE_COORD_ARRAY_POINTER), uv);
        assert_eq!(query(&mut g, &mut m, GL_COLOR_ARRAY_POINTER), 0x6_0000_0030);
        assert_eq!(
            query(&mut g, &mut m, GL_NORMAL_ARRAY_POINTER),
            0x6_0000_0040
        );
        call(&mut g, &mut m, "glVertexPointer", &[2, 0x1406, 0, saved]);
        assert_eq!(g.vertex_ptr.ptr, vertex);
    }

    #[test]
    fn client_units_keep_independent_vbo_offsets() {
        let (mut g, mut m) = setup();
        call(&mut g, &mut m, "glBindBuffer", &[0x8892, 7]);
        call(&mut g, &mut m, "glTexCoordPointer", &[2, 0x1406, 16, 32]);
        call(&mut g, &mut m, "glClientActiveTexture", &[0x84c1]);
        call(&mut g, &mut m, "glTexCoordPointer", &[2, 0x1406, 16, 64]);
        call(&mut g, &mut m, "glBindBuffer", &[0x8892, 0]);
        assert_eq!(query(&mut g, &mut m, GL_TEXTURE_COORD_ARRAY_POINTER), 64);
        call(&mut g, &mut m, "glClientActiveTexture", &[0x84c0]);
        call(&mut g, &mut m, "glTexCoordPointer", &[1, 0x1406, 16, 99]);
        assert_eq!(query(&mut g, &mut m, GL_TEXTURE_COORD_ARRAY_POINTER), 32);
        assert_eq!(g.texcoord_ptr[0].vbo, 7);
        assert_eq!(query(&mut g, &mut m, 0xffff), u64::MAX);
        assert!(g
            .handle("glGetPointerv", &[0x808e, 1], &[], &[], &mut m)
            .is_err());
    }

    #[test]
    fn pvrtc_size_validation_precedes_guest_access() {
        let m = Mem64::new();
        for (fmt, w, h, len) in [
            (0x8c01, 16, 8, 31),
            (0x8c00, 9, 8, 36),
            (0x8c02, 0, 8, 32),
            (0x1908, 8, 8, 32),
        ] {
            assert!(Gles64::decode_guest_pvrtc(&m, fmt, w, h, len, 0)
                .unwrap()
                .is_none());
        }
        assert!(Gles64::decode_guest_pvrtc(&m, 0x8c01, 16, 8, 32, 0).is_err());
    }

    #[cfg(any(target_os = "android", target_os = "macos"))]
    #[test]
    fn es1_client_spans_end_at_the_last_component() {
        let mut mem = Mem64::new_native();
        let base = 0x5_6000_0000;
        mem.map_zeroed_range(base, 0x10000).unwrap();
        let end = base + 0x10000;
        let args = [2, 0, 0, 0, 0, 0, 0, 8];
        for (name, pname, len) in [
            ("glGetClipPlanef", 0, 16),
            ("glGetClipPlanex", 0, 16),
            ("glGetBufferParameteriv", 0, 4),
            ("glGetBooleanv", 0x0c23, 4),
            ("glGetIntegerv", 0x0d3a, 8),
            ("glGetIntegerv", 0x898d, 64),
            ("glGetIntegerv", 0x898e, 64),
            ("glGetIntegerv", 0x898f, 64),
            ("glGetTexParameteriv", 0x8b9d, 16),
            ("glGetFloatv", 0x0ba6, 64),
            ("glGetLightxv", 0x1204, 12),
            ("glPointParameterfv", 0x8129, 12),
            ("glGenTextures", 0, 8),
            ("glCompressedTexSubImage2D", 0, 8),
        ] {
            unsafe {
                check_client(&mem, name, &args, end - len, pname).unwrap();
                assert!(
                    check_client(&mem, name, &args, end - len + 1, pname).is_err(),
                    "{name}"
                );
                assert!(
                    check_client(&mem, name, &args, u64::MAX, pname).is_err(),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn gles11_fixed_point_conversion_roundtrips() {
        assert!((fixed_to_f32(65536) - 1.0).abs() < 1e-6);
        assert!((fixed_to_f32(-65536) - (-1.0)).abs() < 1e-6);
        assert!((fixed_to_f32(32768) - 0.5).abs() < 1e-6);
        assert!((fixed_to_f32(0)).abs() < 1e-6);
        #[cfg(all(not(target_os = "android"), target_os = "macos"))]
        {
            use crate::gles::util::float_to_fixed as f32_to_fixed;
            assert_eq!(f32_to_fixed(1.0), 65536);
            assert_eq!(f32_to_fixed(-2.5), -163840);
            assert_eq!(crate::gles::gles1_on_gl2::param_components(0x0BA6), 16);
        }
    }
}
