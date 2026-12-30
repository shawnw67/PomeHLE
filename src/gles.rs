/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! OpenGL ES abstraction and implementations.
//!
//! PomeHLE uses OpenGL ES for several things. OpenGL ES is part of iPhone OS's
//! API surface and can be used by apps for rendering, so there must be an
//! implementation of it to expose to the app. Beyond that, there are various
//! internal uses for which any graphics API would work, but using the same one
//! makes things simpler:
//! - Presenting frames rendered by the app to the screen, with appropriate
//!   rotation and scaling.
//! - Drawing PomeHLE's virtual cursor.
//! - Drawing the app's splash screen.
//! - Compositing the app's Core Animation layers (usually for UIKit views).
//!
//! PomeHLE's OpenGL ES implementation consists of a series of layers. This
//! module contains the layers that aren't specific to a particular use:
//!
//! - [gles_generic] provides an abstraction over OpenGL ES implementations.
//! - Various modules provide implementations:
//!   - [gles1_native] passes through native OpenGL ES 1.1.
//!   - [gles1_on_gl2] provides an implementation of OpenGL ES 1.1 using OpenGL
//!     2.1 compatibility profile.
//!   - There might be more in future.
//! - [gles11_raw] provides raw bindings for OpenGL ES 1.1 generated from the
//!   Khronos API headers. **The function bindings are only for use within this
//!   module.** The constants and types can be used outside it, however.
//!   - [gl21compat_raw] is the same thing, but for OpenGL 2.1 compatibility
//!     profile, which can't be used outside this module at all.
//! - [present] provides utilities for presenting frames to the window using an
//!   abstract OpenGL ES implementation.
//!
//! In contrast, [crate::frameworks::opengles] is a layer specific to OpenGL
//! ES's role as a part of the iPhone OS API surface. It wraps [gles_generic] to
//! expose OpenGL ES to the guest app.
//!
//! Useful resources for OpenGL ES 1.1:
//! - [Reference pages](https://registry.khronos.org/OpenGL-Refpages/es1.1/xhtml/)
//! - [Specification](https://registry.khronos.org/OpenGL/specs/es/1.1/es_full_spec_1.1.pdf)
//! - Apple's [OpenGL ES Hardware Platform Guide for iOS](https://developer.apple.com/library/archive/documentation/OpenGLES/Conceptual/OpenGLESHardwarePlatformGuide_iOS/OpenGLESPlatforms/OpenGLESPlatforms.html)
//! - Extensions:
//!   - [OES_framebuffer_object](https://registry.khronos.org/OpenGL/extensions/OES/OES_framebuffer_object.txt)
//!   - [IMG_texture_compression_pvrtc](https://registry.khronos.org/OpenGL/extensions/IMG/IMG_texture_compression_pvrtc.txt)
//!   - [OES_compressed_paletted_texture](https://registry.khronos.org/OpenGL/extensions/OES/OES_compressed_paletted_texture.txt) (also incorporated into the main spec)
//!   - [OES_matrix_palette](https://registry.khronos.org/OpenGL/extensions/OES/OES_matrix_palette.txt)
//!   - [EXT_texture_format_BGRA8888](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_texture_format_BGRA8888.txt)
//!   - [OES_blend_subtract](https://registry.khronos.org/OpenGL/extensions/OES/OES_blend_subtract.txt)
//!
//! Useful resources for OpenGL 2.1:
//! - [Reference pages](https://registry.khronos.org/OpenGL-Refpages/gl2.1/)
//! - [Specification](https://registry.khronos.org/OpenGL/specs/gl/glspec21.pdf)
//! - Extensions:
//!   - [EXT_framebuffer_object](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_framebuffer_object.txt)
//!   - [ARB_matrix_palette](https://registry.khronos.org/OpenGL/extensions/ARB/ARB_matrix_palette.txt)
//!   - [ARB_vertex_blend](https://registry.khronos.org/OpenGL/extensions/ARB/ARB_vertex_blend.txt)
//!   - [EXT_blend_subtract](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_blend_subtract.txt)
//!
//! Useful resources for both:
//! - Extensions:
//!   - [EXT_texture_filter_anisotropic](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_texture_filter_anisotropic.txt)
//!   - [EXT_texture_lod_bias](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_texture_lod_bias.txt)

/// Whether OpenGL (ES) function pointers may differ between contexts, so that
/// they have to be loaded again whenever a different context is made current.
/// This is only the case with WGL (Windows). With EGL (Android), CGL (macOS)
/// and GLX, the same pointers work for every context, and re-loading them on
/// every context switch (several times per frame for some apps) is slow.
const FUNCTION_POINTERS_ARE_PER_CONTEXT: bool = cfg!(target_os = "windows");

pub mod gles1_native;
pub mod gles1_on_gl2;
pub mod gles1_on_gles2;
pub mod gles2_glsl;
pub mod gles2_native;
pub mod gles2_on_gl3;
pub mod gles3_native;
pub mod gles3_on_gl3;
mod gles_generic;
pub(crate) mod pixel_transfer;
pub mod present;
pub mod util;
pub use util::try_decode_pvrtc;
use PomeHLE_gl_bindings::gl21compat as gl21compat_raw;
use PomeHLE_gl_bindings::gl33core as gl33core_raw;
pub use PomeHLE_gl_bindings::gles11 as gles11_raw;
pub use PomeHLE_gl_bindings::gles11::types::*;
pub use PomeHLE_gl_bindings::gles2 as gles2_raw;
pub use PomeHLE_gl_bindings::gles30 as gles30_raw;

use crate::environment::Environment;
use crate::window::GLContext;
use gles1_native::GLES1NativeContext;
use gles1_on_gl2::GLES1OnGL2Context;
use gles1_on_gles2::GLES1OnGLES2Context;
use gles2_native::GLES2NativeContext;
use gles2_on_gl3::GLES2OnGL3Context;
use gles3_native::GLES3NativeContext;
use gles3_on_gl3::GLES3OnGL3Context;
pub use gles_generic::GLESContext;
pub(crate) use gles_generic::GuestGlesCallGuard;
pub use gles_generic::GLES;

pub struct LoggingGLES<'a> {
    pub inner: Box<dyn GLES + 'a>,
    pub verbose: bool,
}

pub struct LoggingGLESContext {
    pub inner: Box<dyn GLESContext>,
    pub verbose: bool,
}

impl GLESContext for LoggingGLESContext {
    fn description() -> &'static str {
        "Logging wrapper for GLES context"
    }

    fn new(_window: &mut crate::window::Window) -> Result<Self, String> {
        // This is a wrapper, so it's not created directly via `new`.
        // It's created by wrapping an existing context.
        Err("LoggingGLESContext cannot be created directly via new()".to_string())
    }

    fn make_current<'gl_ctx, 'win: 'gl_ctx>(
        &'gl_ctx mut self,
        window: &'win mut crate::window::Window,
    ) -> Box<dyn GLES + 'gl_ctx> {
        let gles = self.inner.make_current(window);
        Box::new(LoggingGLES {
            inner: gles,
            verbose: self.verbose,
        })
    }

    unsafe fn make_current_unchecked_for_window<'gl_ctx>(
        &'gl_ctx mut self,
        make_current_fn: &mut dyn FnMut(&GLContext),
        loader_fn: &mut dyn FnMut(&'static str) -> *const std::ffi::c_void,
    ) -> Box<dyn GLES + 'gl_ctx> {
        let gles = self
            .inner
            .make_current_unchecked_for_window(make_current_fn, loader_fn);
        Box::new(LoggingGLES {
            inner: gles,
            verbose: self.verbose,
        })
    }
}

include!(concat!(env!("OUT_DIR"), "/gles_forward.rs"));

impl GLES for LoggingGLES<'_> {
    forward_gles!();

    unsafe fn GetError(&mut self) -> GLenum {
        let err = self.inner.GetError();
        if self.verbose {
            log_file_only!("GL Error: {:#x}", err);
        }
        err
    }

    unsafe fn Clear(&mut self, mask: GLbitfield) {
        if self.verbose {
            log_file_only!("glClear(mask={:#x})", mask);
        }
        self.inner.Clear(mask);
    }

    unsafe fn Viewport(&mut self, x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
        if self.verbose {
            log_file_only!("glViewport({}, {}, {}, {})", x, y, width, height);
        }
        self.inner.Viewport(x, y, width, height);
    }

    unsafe fn DrawArrays(&mut self, mode: GLenum, first: GLint, count: GLsizei) {
        if self.verbose {
            log_file_only!(
                "glDrawArrays(mode={:#x}, first={}, count={})",
                mode,
                first,
                count
            );
        }
        self.inner.DrawArrays(mode, first, count);
    }

    unsafe fn DrawElements(
        &mut self,
        mode: GLenum,
        count: GLsizei,
        type_: GLenum,
        indices: *const GLvoid,
    ) {
        if self.verbose {
            log_file_only!(
                "glDrawElements(mode={:#x}, count={}, type={:#x})",
                mode,
                count,
                type_
            );
        }
        self.inner.DrawElements(mode, count, type_, indices);
    }

    unsafe fn BindFramebuffer(&mut self, target: GLenum, framebuffer: GLuint) {
        if self.verbose {
            log_file_only!(
                "glBindFramebuffer(target={:#x}, fb={})",
                target,
                framebuffer
            );
        }
        self.inner.BindFramebuffer(target, framebuffer);
    }

    unsafe fn FramebufferRenderbuffer(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        renderbuffertarget: GLenum,
        renderbuffer: GLuint,
    ) {
        if self.verbose {
            log_file_only!(
                "glFramebufferRenderbuffer(target={:#x}, attach={:#x}, rb_target={:#x}, rb={})",
                target,
                attachment,
                renderbuffertarget,
                renderbuffer
            );
        }
        self.inner
            .FramebufferRenderbuffer(target, attachment, renderbuffertarget, renderbuffer);
    }

    unsafe fn TexImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        format: GLenum,
        type_: GLenum,
        pixels: *const GLvoid,
    ) {
        if self.verbose {
            log_file_only!("glTexImage2D(target={:#x}, level={}, int_fmt={:#x}, size={}x{}, format={:#x}, type={:#x})", target, level, internalformat, width, height, format, type_);
        }
        self.inner.TexImage2D(
            target,
            level,
            internalformat,
            width,
            height,
            border,
            format,
            type_,
            pixels,
        );
    }

    unsafe fn BindTexture(&mut self, target: GLenum, texture: GLuint) {
        if self.verbose {
            log_file_only!("glBindTexture(target={:#x}, tex={})", target, texture);
        }
        self.inner.BindTexture(target, texture);
    }

    unsafe fn ReadPixels(
        &mut self,
        x: GLint,
        y: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        type_: GLenum,
        pixels: *mut GLvoid,
    ) {
        if self.verbose {
            log_file_only!(
                "glReadPixels({}, {}, {}, {}, format={:#x}, type={:#x})",
                x,
                y,
                width,
                height,
                format,
                type_
            );
        }
        self.inner
            .ReadPixels(x, y, width, height, format, type_, pixels);
    }

    unsafe fn GetIntegerv(&mut self, pname: GLenum, params: *mut GLint) {
        if self.verbose {
            log_file_only!("glGetIntegerv(pname={:#x})", pname);
        }
        self.inner.GetIntegerv(pname, params);
    }

    unsafe fn Finish(&mut self) {
        if self.verbose {
            log_file_only!("glFinish()");
        }
        self.inner.Finish();
    }

    unsafe fn Flush(&mut self) {
        if self.verbose {
            log_file_only!("glFlush()");
        }
        self.inner.Flush();
    }
}

use std::sync::atomic::{AtomicU32, Ordering};

static TRANSLATOR_TRACE_EVENTS: AtomicU32 = AtomicU32::new(0);

pub(crate) fn translator_tracing_enabled() -> bool {
    // PERF: cached read-once flag; called from hot GL-translation paths.
    crate::env_flag_cached!("POMEHLE_TRACE_TRANSLATOR")
}

pub(crate) fn trace_translator_event(event: String) {
    if !translator_tracing_enabled() {
        return;
    }
    let number = TRANSLATOR_TRACE_EVENTS.fetch_add(1, Ordering::Relaxed);
    if number < 512 {
        log!("[translator] #{:03} {}", number + 1, event);
    } else if number == 512 {
        log!("[translator] further events suppressed after 512 entries");
    }
}

/// Labels for [GLES] implementations and an abstraction for constructing them.
#[derive(Copy, Clone)]
pub enum GLESImplementation {
    /// [gles1_native::GLES1Native].
    GLES1Native,
    /// [gles1_on_gl2::GLES1OnGL2].
    GLES1OnGL2,
    /// [gles1_on_gles2::GLES1OnGLES2].
    GLES1OnGLES2,
}
impl GLESImplementation {
    /// List of OpenGL ES 1.1 implementations in order of preference.
    pub const GLES1_IMPLEMENTATIONS: &'static [Self] = &[
        Self::GLES1Native,
        #[cfg(target_os = "android")]
        Self::GLES1OnGLES2,
        Self::GLES1OnGL2,
    ];
    /// Convert from short name used for command-line arguments. Returns [Err]
    /// if name is not recognized..
    pub fn from_short_name(name: &str) -> Result<Self, ()> {
        match name {
            "gles1_on_gl2" => Ok(Self::GLES1OnGL2),
            "gles1_on_gles2" => Ok(Self::GLES1OnGLES2),
            "gles1_native" => Ok(Self::GLES1Native),
            _ => Err(()),
        }
    }
    /// See [GLESContext::description].
    pub fn description(self) -> &'static str {
        match self {
            Self::GLES1Native => GLES1NativeContext::description(),
            Self::GLES1OnGL2 => GLES1OnGL2Context::description(),
            Self::GLES1OnGLES2 => GLES1OnGLES2Context::description(),
        }
    }
    /// See [GLESContext::new].
    pub fn construct(
        self,
        window: &mut crate::window::Window,
    ) -> Result<Box<dyn GLESContext>, String> {
        fn boxer<T: GLESContext + 'static>(ctx: T) -> Box<dyn GLESContext> {
            Box::new(ctx)
        }
        match self {
            Self::GLES1Native => GLES1NativeContext::new(window).map(boxer),
            Self::GLES1OnGL2 => GLES1OnGL2Context::new(window).map(boxer),
            Self::GLES1OnGLES2 => GLES1OnGLES2Context::new(window).map(boxer),
        }
    }
}

/// Try to create an OpenGL ES 1.1 context using the configured strategies,
/// panicking on failure.
pub fn create_gles1_ctx(env: &mut Environment) -> Box<dyn GLESContext> {
    env.on_parent_stack_in_coroutine(|window, options| {
        create_gles1_ctx_no_parent_stack(window, options).unwrap_or_else(|err| panic!("{}", err))
    })
}

/// Try to create an OpenGL ES 2.0 context, panicking on failure.
///
/// The preference order, from "most-correct" to "only as a last resort":
///
/// 1. [`GLES2NativeContext`] — a real OpenGL ES 2.0 driver. This is the
///    only thing that works on platforms without desktop OpenGL such as
///    Android, and on real iOS hardware emulation. Every ES 2.0 entry point
///    is a direct passthrough to the host driver.
/// 2. [`GLES2OnGL3Context`] — a full ES 2.0 backend built on top of
///    desktop OpenGL 3.3 Core. This shares its implementation with the ES
///    3.0 fallback ([`GLES3OnGL3Context`]), giving us a single source of
///    truth for ES 2.0 / ES 3.0 emulation, full shader support, and proper
///    GLSL ES → desktop GLSL translation via
///    [`gles2_glsl::translate_glsl_es_to_120`]. This is the preferred
///    fallback on x86 Linux/macOS desktops where Mesa lacks a native ES 2.0
///    surface.
/// 3. [`GLES1OnGL2Context`] — legacy fallback that piggy-backs on a desktop
///    OpenGL 2.1 compatibility profile context. Only used on the rare host
///    that has GL 2.1 compat but no GL 3.3 Core (e.g. very old macOS
///    installations); kept around for backwards compatibility.
pub fn create_gles2_ctx(env: &mut Environment) -> Box<dyn GLESContext> {
    env.on_parent_stack_in_coroutine(|window, options| {
        assert!(window.on_main_stack());
        log!("Creating an OpenGL ES 2.0 context:");

        let ctx = {
            // There's no OpenGL ES driver on macOS, and a failed attempt to
            // create a context there leaves no context current, so a shared
            // context created afterwards wouldn't share anything.
            if cfg!(target_os = "macos") {
                None
            } else {
                log!("Trying: {}", GLES2NativeContext::description());
                match GLES2NativeContext::new(window) {
                    Ok(ctx) => {
                        log!("=> Success!");
                        Some(Box::new(ctx) as Box<dyn GLESContext>)
                    }
                    Err(err) => {
                        log!("=> Failed: {}.", err);
                        None
                    }
                }
            }
            .or_else(|| {
                // macOS's OpenGL 3.3 core profile lacks too much of OpenGL ES
                // 2.0 (see GLES1OnGL2Context::new_programmable).
                if !cfg!(target_os = "macos") {
                    return None;
                }
                log!(
                    "Trying: {} (OpenGL 2.1 shaders, used for OpenGL ES 2.0)",
                    GLES1OnGL2Context::description()
                );
                match GLES1OnGL2Context::new_programmable(window) {
                    Ok(ctx) => {
                        log!("=> Success!");
                        Some(Box::new(ctx) as Box<dyn GLESContext>)
                    }
                    Err(err) => {
                        log!("=> Failed: {}.", err);
                        None
                    }
                }
            })
            .or_else(|| {
                log!(
                    "Trying: {} (used for OpenGL ES 2.0)",
                    GLES2OnGL3Context::description()
                );
                match GLES2OnGL3Context::new(window) {
                    Ok(ctx) => {
                        log!("=> Success!");
                        Some(Box::new(ctx) as Box<dyn GLESContext>)
                    }
                    Err(err) => {
                        log!("=> Failed: {}.", err);
                        None
                    }
                }
            })
            .or_else(|| {
                log!(
                    "Trying: {} (legacy GL 2.1 fallback for OpenGL ES 2.0)",
                    GLES1OnGL2Context::description()
                );
                match GLES1OnGL2Context::new(window) {
                    Ok(ctx) => {
                        log!("=> Success!");
                        Some(Box::new(ctx) as Box<dyn GLESContext>)
                    }
                    Err(err) => {
                        log!("=> Failed: {}.", err);
                        None
                    }
                }
            })
            .expect("Couldn't create OpenGL ES 2.0 context")
        };

        if options.trace_gl_errors {
            Box::new(LoggingGLESContext {
                inner: ctx,
                verbose: options.trace_gl_errors || options.verbose_gles,
            })
        } else {
            ctx
        }
    })
}

/// Try to create an OpenGL ES 3.0 context, panicking on failure.
///
/// This is the entry point used by `crate::frameworks::opengles::eagl` when
/// `EAGLContext initWithAPI:` is called with `kEAGLRenderingAPIOpenGLES3` (=
/// 3). It tries the native ES 3.0 backend first — the only thing that works
/// on Android and on desktop drivers configured for an ES context — and
/// falls back to the desktop GL 3.3 Core translation backend on hosts
/// without a native ES 3.0 driver (most x86 Linux/macOS desktops).
pub fn create_gles3_ctx(env: &mut Environment) -> Box<dyn GLESContext> {
    env.on_parent_stack_in_coroutine(|window, options| {
        assert!(window.on_main_stack());
        log!("Creating an OpenGL ES 3.0 context:");

        let ctx = {
            log!("Trying: {}", GLES3NativeContext::description());
            match GLES3NativeContext::new(window) {
                Ok(ctx) => {
                    log!("=> Success!");
                    Some(Box::new(ctx) as Box<dyn GLESContext>)
                }
                Err(err) => {
                    log!("=> Failed: {}.", err);
                    None
                }
            }
            .or_else(|| {
                log!(
                    "Trying: {} (used for OpenGL ES 3.0)",
                    GLES3OnGL3Context::description()
                );
                match GLES3OnGL3Context::new(window) {
                    Ok(ctx) => {
                        log!("=> Success!");
                        Some(Box::new(ctx) as Box<dyn GLESContext>)
                    }
                    Err(err) => {
                        log!("=> Failed: {}.", err);
                        None
                    }
                }
            })
            .expect("Couldn't create OpenGL ES 3.0 context")
        };

        if options.trace_gl_errors {
            Box::new(LoggingGLESContext {
                inner: ctx,
                verbose: options.trace_gl_errors || options.verbose_gles,
            })
        } else {
            ctx
        }
    })
}

/// Same as [create_gles1_ctx], but without calling
/// [Environment::on_parent_stack_in_coroutine]. Only should be called by
/// functions not inside a coroutine that can't use [Environment].
pub fn create_gles1_ctx_no_parent_stack(
    window: &mut crate::window::Window,
    options: &mut crate::options::Options,
) -> Result<Box<dyn GLESContext>, String> {
    assert!(window.on_main_stack());
    log!("Creating an OpenGL ES 1.1 context:");
    // Hardcoded GPU/backend pin: POMEHLE_FORCE_GLES1 overrides everything
    // (CLI flag, host capability probing) so the exact backend is used even
    // when probing would pick a different one.
    let forced = std::env::var("POMEHLE_FORCE_GLES1")
        .ok()
        .and_then(|name| GLESImplementation::from_short_name(&name).ok());
    let preference = forced.or(options.gles1_implementation);
    let list = preference.as_ref().map_or(
        GLESImplementation::GLES1_IMPLEMENTATIONS,
        std::slice::from_ref,
    );
    let auto_android = cfg!(target_os = "android") && preference.is_none();
    let mut failures = Vec::new();
    for &implementation in list {
        let description = implementation.description();
        log!("Trying: {}", description);
        let result = implementation.construct(window).and_then(|mut ctx| {
            if auto_android && matches!(implementation, GLESImplementation::GLES1Native) {
                // A successful EGL context can still expose nonfunctional OES
                // entry points on Android emulators. Test before any guest GL.
                gles1_native::probe_framebuffer(ctx.make_current(window).as_mut())?;
            }
            Ok(ctx)
        });
        match result {
            Ok(ctx) => {
                if auto_android {
                    // All later contexts (including sharegroups) must agree
                    // with the backend selected for the window.
                    options.gles1_implementation = Some(implementation);
                }
                log!("=> Success!");
                return Ok(ctx);
            }
            Err(err) => {
                log!("=> Failed: {}.", err);
                failures.push(format!("{}: {}", description, err));
            }
        }
    }
    Err(format!(
        "Couldn't create OpenGL ES 1.1 context. Tried: {}",
        failures.join("; ")
    ))
}

#[cfg(test)]
mod logging_tests {
    use super::*;

    struct Backend<'a> {
        attachments: &'a [GLenum],
        bound: GLuint,
    }

    impl GLES for Backend<'_> {
        fn is_translator(&self) -> bool {
            true
        }

        fn supports_vao_oes(&self) -> bool {
            true
        }

        fn diagnostic_profile(&self) -> &'static str {
            "custom profile"
        }

        unsafe fn BindVertexArrayOES(&mut self, array: GLuint) {
            self.bound = array;
        }

        unsafe fn IsVertexArrayOES(&mut self, array: GLuint) -> GLboolean {
            (self.bound == array) as GLboolean
        }

        unsafe fn DiscardFramebufferEXT(
            &mut self,
            target: GLenum,
            count: GLsizei,
            attachments: *const GLenum,
        ) -> bool {
            target == gles11_raw::FRAMEBUFFER_OES
                && count == self.attachments.len() as GLsizei
                && attachments == self.attachments.as_ptr()
        }

        unsafe fn GetError(&mut self) -> GLenum {
            gles11_raw::INVALID_ENUM
        }
    }

    #[test]
    fn logging_preserves_backend_capabilities_and_calls() {
        let attachments = [
            gles11_raw::COLOR_ATTACHMENT0_OES,
            gles11_raw::DEPTH_ATTACHMENT_OES,
        ];
        let mut gl = LoggingGLES {
            inner: Box::new(Backend {
                attachments: &attachments,
                bound: 0,
            }),
            verbose: false,
        };
        assert!(gl.is_translator());
        assert!(gl.supports_vao_oes());
        assert_eq!(gl.diagnostic_profile(), "custom profile");
        unsafe {
            gl.BindVertexArrayOES(7);
            assert_eq!(gl.IsVertexArrayOES(7), 1);
            assert_eq!(gl.IsVertexArrayOES(8), 0);
            assert!(gl.DiscardFramebufferEXT(gles11_raw::FRAMEBUFFER_OES, 2, attachments.as_ptr()));
            assert_eq!(gl.GetError(), gles11_raw::INVALID_ENUM);
        }
    }
}
