/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Passthrough for a native OpenGL ES 1.1 driver.

use super::gles11_raw as gles11;
use super::gles11_raw::types::*;
use super::gles_generic::GLES;
use super::util::{pad_paletted_data, try_decode_pvrtc, PalettedTextureFormat};
use super::GLESContext;
use crate::window::{GLContext, GLVersion, Window};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::marker::PhantomData;
use std::sync::OnceLock;

/// Hardcoded GPU identity strings matching the iPhone (2007) PowerVR MBX
/// driver. The guest must never see the host desktop GPU, because games
/// branch on these strings to pick render paths.
static POWERVR_VENDOR: &[u8] = b"Imagination Technologies\0";
static POWERVR_RENDERER: &[u8] = b"PowerVR MBXLite with VGPLite\0";
static POWERVR_VERSION: &[u8] = b"OpenGL ES-CM 1.1 (76)\0";

fn c_string_from_gl(pointer: *const GLubyte) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe {
        CStr::from_ptr(pointer as *const _)
            .to_string_lossy()
            .into_owned()
    }
}

/// `GL_APPLE_framebuffer_multisample` target / query enums not in the ES 1.1
/// registry. Native ES 1.1 drivers on Android don't expose this extension, so
/// `GLES1Native` degrades multisample storage to single-sample and emulates
/// `glResolveMultisampleFramebufferAPPLE` by copying the read FBO into the draw
/// FBO via a scratch texture and fullscreen quad.
const GL_READ_FRAMEBUFFER_APPLE: GLenum = 0x8CA8;
const GL_DRAW_FRAMEBUFFER_APPLE: GLenum = 0x8CA9;
const GL_READ_FRAMEBUFFER_BINDING_APPLE: GLenum = 0x8CAA;
const GL_MAX_SAMPLES_APPLE: GLenum = 0x8D57;

/// Per-context state for emulating `GL_APPLE_framebuffer_multisample` on native
/// OpenGL ES 1.1 drivers that lack both the Apple extension and
/// `glBlitFramebuffer`.
#[derive(Default)]
struct MsaaResolveState {
    read_framebuffer: GLuint,
    draw_framebuffer: GLuint,
    resolve_texture: GLuint,
    resolve_texture_size: Option<(GLsizei, GLsizei)>,
}

/// Per-context tracking of renderbuffer bindings and allocated storage.
///
/// Desktop/x86 Android emulators (e.g. MuMu, LDPlayer, Android Emulator) often
/// translate OpenGL ES 1.1 `OES_framebuffer_object` calls with quirks that real
/// mobile GPUs do not exhibit:
/// - rejecting `GL_DEPTH_COMPONENT16_OES` or `GL_RGBA8_OES` in
///   `glRenderbufferStorageOES`,
/// - returning `0` from `glGetRenderbufferParameterivOES` for width/height, or
/// - rejecting specific color+depth format pairs in
///   `glCheckFramebufferStatusOES`.
///
/// Tracking each renderbuffer's last allocated `(width, height, format)`
/// lets us supply safe format fallbacks, rescue broken size queries, and log
/// exact FBO status diagnostics if a framebuffer is still incomplete.
#[derive(Default)]
struct RenderbufferTracking {
    bound: GLuint,
    storage: HashMap<GLuint, (GLsizei, GLsizei, GLenum)>,
}

const GL_DEPTH_COMPONENT16_OES: GLenum = 0x81A5;
const GL_DEPTH_COMPONENT24_OES: GLenum = 0x81A6;
const GL_DEPTH24_STENCIL8_OES: GLenum = 0x88F0;
const GL_RGBA8_OES: GLenum = 0x8058;
const GL_RGB8_OES: GLenum = 0x8051;
const GL_RGBA4_OES: GLenum = 0x8056;
const GL_RGB5_A1_OES: GLenum = 0x8057;
const GL_RGB565_OES: GLenum = 0x8D62;
const GL_MAX_RENDERBUFFER_SIZE_OES: GLenum = 0x84E8;

/// Run only on a fresh, current Android ES 1.1 context. Exercise the same
/// color/depth path as EAGL, including the existing format fallbacks.
pub(super) fn probe_framebuffer(gl: &mut dyn GLES) -> Result<(), String> {
    if !(gles11::GenFramebuffersOES::is_loaded()
        && gles11::GenRenderbuffersOES::is_loaded()
        && gles11::BindFramebufferOES::is_loaded()
        && gles11::BindRenderbufferOES::is_loaded()
        && gles11::RenderbufferStorageOES::is_loaded()
        && gles11::FramebufferRenderbufferOES::is_loaded()
        && gles11::CheckFramebufferStatusOES::is_loaded()
        && gles11::GetFramebufferAttachmentParameterivOES::is_loaded()
        && gles11::DeleteFramebuffersOES::is_loaded()
        && gles11::DeleteRenderbuffersOES::is_loaded())
    {
        return Err("Missing OES framebuffer functions".into());
    }

    check_framebuffer_support(gl)
}

fn check_framebuffer_support(gl: &mut dyn GLES) -> Result<(), String> {
    use gles11::{FRAMEBUFFER_OES as FBO, RENDERBUFFER_OES as RBO};
    let mut framebuffer = 0;
    let mut buffers = [0; 2];
    // SAFETY: the context starts with both bindings zero. The arrays hold
    // exactly the requested names, and deleting zero names is a no-op.
    unsafe {
        gl.GenFramebuffersOES(1, &mut framebuffer);
        gl.GenRenderbuffersOES(2, buffers.as_mut_ptr());
        let [color, depth] = buffers;
        let status = if framebuffer == 0 || color == 0 || depth == 0 || color == depth {
            0
        } else {
            gl.BindFramebufferOES(FBO, framebuffer);
            for (rb, attachment, format) in [
                (color, gles11::COLOR_ATTACHMENT0_OES, GL_RGBA8_OES),
                (
                    depth,
                    gles11::DEPTH_ATTACHMENT_OES,
                    GL_DEPTH_COMPONENT16_OES,
                ),
            ] {
                gl.BindRenderbufferOES(RBO, rb);
                gl.RenderbufferStorageOES(RBO, format, 16, 16);
                gl.FramebufferRenderbufferOES(FBO, attachment, RBO, rb);
            }
            let status = gl.CheckFramebufferStatusOES(FBO);
            gl.BindRenderbufferOES(RBO, 0);
            gl.BindFramebufferOES(FBO, 0);
            status
        };
        gl.DeleteFramebuffersOES(1, &framebuffer);
        gl.DeleteRenderbuffersOES(2, buffers.as_ptr());
        let error = gl.GetError();
        if status != gles11::FRAMEBUFFER_COMPLETE_OES || error != gles11::NO_ERROR {
            return Err(format!(
                "OES framebuffer probe failed (fbo={framebuffer}, color={color}, depth={depth}, status={status:#x}, error={error:#x})"
            ));
        }
    }
    Ok(())
}

/// Ordered fallback internal formats within the same attachment class when a
/// host OpenGL ES 1.1 driver rejects the requested `glRenderbufferStorageOES`
/// format or reports an incompatible FBO attachment combination.
fn renderbuffer_format_fallbacks(internalformat: GLenum) -> &'static [GLenum] {
    match internalformat {
        GL_DEPTH_COMPONENT16_OES => &[GL_DEPTH_COMPONENT24_OES, GL_DEPTH24_STENCIL8_OES],
        GL_DEPTH_COMPONENT24_OES => &[GL_DEPTH_COMPONENT16_OES, GL_DEPTH24_STENCIL8_OES],
        GL_DEPTH24_STENCIL8_OES => &[GL_DEPTH_COMPONENT24_OES, GL_DEPTH_COMPONENT16_OES],
        GL_RGBA8_OES => &[GL_RGBA4_OES, GL_RGB5_A1_OES, GL_RGB565_OES],
        GL_RGB8_OES => &[GL_RGB565_OES, GL_RGBA4_OES],
        GL_RGB565_OES => &[GL_RGBA8_OES, GL_RGBA4_OES],
        GL_RGBA4_OES => &[GL_RGBA8_OES, GL_RGB5_A1_OES, GL_RGB565_OES],
        _ => &[],
    }
}

pub struct GLES1NativeContext {
    gl_ctx: GLContext,
    is_loaded: bool,
    arrays: ArrayTracking,
    msaa: MsaaResolveState,
    renderbuffers: RenderbufferTracking,
    /// Whether the underlying OpenGL ES 1.1 driver advertises
    /// `GL_IMG_texture_compression_pvrtc`. Apps shipped for iPhone OS use
    /// PVRTC textures pervasively (Apple's recommended compression format on
    /// PowerVR-based devices), so when the host driver lacks PVRTC we must
    /// software-decode the payload and upload it as plain RGBA — otherwise
    /// every PVRTC texture silently fails with `GL_INVALID_ENUM` and the
    /// app renders as black silhouettes (see Temple Run 1.0 on
    /// ARM Mali / Qualcomm Adreno, neither of which advertises this
    /// extension on their ES 1.1 surface).
    pvrtc_native: bool,
    /// Whether `pvrtc_native` has been populated yet. The check is deferred
    /// to the first `make_current` because we need a current GL context to
    /// query `GL_EXTENSIONS`.
    pvrtc_native_checked: bool,
    /// Whether the host ES 1.1 driver exports `glDiscardFramebufferEXT`
    /// (`GL_EXT_discard_framebuffer`). Checked together with `pvrtc_native`
    /// in `make_current` (needs a current context to query `GL_EXTENSIONS`).
    /// Honouring the guest's discard hints lets tile-based mobile GPUs
    /// (Mali, Adreno, PowerVR) skip writing depth/stencil tile memory back to
    /// system RAM at the end of a frame.
    discard_ext: bool,
    discard_ext_checked: bool,
}

/// Texture parameters that only exist in OpenGL ES 2.0+ (or are otherwise
/// invalid for ES 1.1). Games ported from other platforms routinely set them
/// unconditionally (e.g. `GL_TEXTURE_WRAP_R` when refreshing a video texture
/// every frame). Strict ES 1.1 front-ends (ANGLE) reject each call with a
/// sticky `GL_INVALID_ENUM` that then pollutes the game's own error checks;
/// lenient iOS-era drivers (PowerVR) silently accepted them. Since these
/// parameters have no effect in an ES 1.1 pipeline, swallowing them matches
/// the lenient behaviour and keeps the error queue clean.
fn is_es2_only_texture_parameter(pname: GLenum) -> bool {
    // GL_TEXTURE_WRAP_R, GL_TEXTURE_MIN_LOD, GL_TEXTURE_MAX_LOD,
    // GL_TEXTURE_BASE_LEVEL, GL_TEXTURE_MAX_LEVEL,
    // GL_DEPTH_STENCIL_TEXTURE_MODE, GL_TEXTURE_COMPARE_MODE,
    // GL_TEXTURE_COMPARE_FUNC, GL_TEXTURE_IMMUTABLE_FORMAT,
    // GL_TEXTURE_SWIZZLE_R/G/B/A/RGBA, GL_TEXTURE_BORDER_COLOR,
    // GL_TEXTURE_MAX_ANISOTROPY_EXT, GL_TEXTURE_STORAGE_HINT_APPLE
    matches!(
        pname,
        0x8072 // GL_TEXTURE_WRAP_R
        | 0x813A // GL_TEXTURE_MIN_LOD
        | 0x813B // GL_TEXTURE_MAX_LOD
        | 0x8136 // GL_TEXTURE_BASE_LEVEL
        | 0x813D // GL_TEXTURE_MAX_LEVEL
        | 0x84F9 // GL_DEPTH_STENCIL_TEXTURE_MODE
        | 0x884C // GL_TEXTURE_COMPARE_MODE
        | 0x884D // GL_TEXTURE_COMPARE_FUNC
        | 0x912F // GL_TEXTURE_IMMUTABLE_FORMAT
        | 0x8E42
            ..=0x8E45 // GL_TEXTURE_SWIZZLE_R..GL_TEXTURE_SWIZZLE_RGBA
        | 0x2804 // GL_TEXTURE_BORDER_COLOR
        | 0x84FF // GL_TEXTURE_MAX_ANISOTROPY_EXT
        | 0x85BC // GL_TEXTURE_STORAGE_HINT_APPLE
    )
}

/// Whether the mipmapped-NPOT-texture workaround (see `TexImage2D`) is
/// enabled. Defaults to `true` on Android, mirroring
/// [crate::options::Options::fix_texture_min_filter]; the
/// `--fix-texture-min-filter` / `--no-fix-texture-min-filter` flags and the
/// `POMEHLE_FIX_TEXTURE_MIN_FILTER` environment variable override it.
fn fix_texture_min_filter_enabled() -> bool {
    static POLICY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *POLICY.get_or_init(
        || match std::env::var("POMEHLE_FIX_TEXTURE_MIN_FILTER").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => cfg!(target_os = "android"),
        },
    )
}

/// Number of texture units whose texture coordinate arrays are tracked.
const TRACKED_TEXTURE_UNITS: usize = 2;

/// Tracks which vertex arrays are enabled without any data, for
/// [GLES1Native::without_empty_arrays].
///
/// Some apps (e.g. Inotia 2) enable a vertex array, typically the colour
/// array, without ever setting a pointer for it, and draw anyway. That works
/// on iPhone OS and most drivers, but the Android emulator's OpenGL ES 1.1
/// implementation refuses to draw then ("a vertex attribute array is enabled
/// with no data bound"), so nothing is shown. Such arrays are disabled while
/// drawing, which doesn't change the result.
#[derive(Default)]
struct ArrayTracking {
    /// Current `GL_ARRAY_BUFFER` binding.
    array_buffer: GLuint,
    /// Current `glClientActiveTexture` unit (0-based).
    client_active_texture: usize,
    /// (enabled, has data) for the color, normal and vertex arrays.
    color: (bool, bool),
    normal: (bool, bool),
    vertex: (bool, bool),
    /// (enabled, has data) for the texture coordinate array of each unit.
    tex_coord: [(bool, bool); TRACKED_TEXTURE_UNITS],
}

impl ArrayTracking {
    fn array_mut(&mut self, array: GLenum) -> Option<&mut (bool, bool)> {
        match array {
            gles11::COLOR_ARRAY => Some(&mut self.color),
            gles11::NORMAL_ARRAY => Some(&mut self.normal),
            gles11::VERTEX_ARRAY => Some(&mut self.vertex),
            gles11::TEXTURE_COORD_ARRAY => self.tex_coord.get_mut(self.client_active_texture),
            _ => None,
        }
    }

    fn set_pointer(&mut self, array: GLenum, pointer: *const GLvoid) {
        // A null pointer is an offset of 0 if a buffer is bound.
        let has_data = !pointer.is_null() || self.array_buffer != 0;
        if let Some(state) = self.array_mut(array) {
            state.1 = has_data;
        }
    }
}

impl GLESContext for GLES1NativeContext {
    fn description() -> &'static str {
        "Native OpenGL ES 1.1"
    }

    fn new(window: &mut Window) -> Result<Self, String> {
        Ok(Self {
            gl_ctx: window.create_gl_context(GLVersion::GLES11)?,
            is_loaded: false,
            arrays: Default::default(),
            msaa: Default::default(),
            renderbuffers: Default::default(),
            pvrtc_native: false,
            pvrtc_native_checked: false,
            discard_ext: false,
            discard_ext_checked: false,
        })
    }

    fn make_current<'gl_ctx, 'win: 'gl_ctx>(
        &'gl_ctx mut self,
        window: &'win mut Window,
    ) -> Box<dyn GLES + 'gl_ctx> {
        if self.gl_ctx.is_current() && self.is_loaded {
            return Box::new(GLES1Native {
                arrays: &mut self.arrays,
                msaa: &mut self.msaa,
                renderbuffers: &mut self.renderbuffers,
                _gl_lifetime: PhantomData,
                pending_synthetic_error: std::cell::Cell::new(gles11::NO_ERROR),
                pvrtc_native: self.pvrtc_native,
                discard_ext: self.discard_ext,
            });
        }

        unsafe {
            window.make_gl_context_current(&self.gl_ctx);
        }
        if !self.is_loaded || super::FUNCTION_POINTERS_ARE_PER_CONTEXT {
            gles11::load_with(|s| window.gl_get_proc_address(s));
            self.is_loaded = true;
        }
        if !self.pvrtc_native_checked {
            self.pvrtc_native = unsafe { detect_pvrtc_support() };
            self.discard_ext = unsafe { host_extension_present("GL_EXT_discard_framebuffer") };
            self.discard_ext_checked = true;
            self.pvrtc_native_checked = true;
            log!(
                "GLES1Native: GL_IMG_texture_compression_pvrtc {} (PVRTC textures will \
                 be {} on this driver)",
                if self.pvrtc_native {
                    "advertised by host driver"
                } else {
                    "NOT advertised by host driver"
                },
                if self.pvrtc_native {
                    "uploaded directly"
                } else {
                    "software-decoded to RGBA before upload"
                },
            );
        }
        Box::new(GLES1Native {
            arrays: &mut self.arrays,
            msaa: &mut self.msaa,
            renderbuffers: &mut self.renderbuffers,
            _gl_lifetime: PhantomData,
            pending_synthetic_error: std::cell::Cell::new(gles11::NO_ERROR),
            pvrtc_native: self.pvrtc_native,
            discard_ext: self.discard_ext,
        })
    }

    unsafe fn make_current_unchecked_for_window<'gl_ctx>(
        &'gl_ctx mut self,
        make_current_fn: &mut dyn FnMut(&GLContext),
        loader_fn: &mut dyn FnMut(&'static str) -> *const std::ffi::c_void,
    ) -> Box<dyn GLES + 'gl_ctx> {
        if self.gl_ctx.is_current() && self.is_loaded {
            return Box::new(GLES1Native {
                arrays: &mut self.arrays,
                msaa: &mut self.msaa,
                renderbuffers: &mut self.renderbuffers,
                _gl_lifetime: PhantomData,
                pending_synthetic_error: std::cell::Cell::new(gles11::NO_ERROR),
                pvrtc_native: self.pvrtc_native,
                discard_ext: self.discard_ext,
            });
        }

        make_current_fn(&self.gl_ctx);
        if !self.is_loaded || super::FUNCTION_POINTERS_ARE_PER_CONTEXT {
            gles11::load_with(loader_fn);
            self.is_loaded = true;
        }
        if !self.pvrtc_native_checked {
            self.pvrtc_native = detect_pvrtc_support();
            self.discard_ext = host_extension_present("GL_EXT_discard_framebuffer");
            self.discard_ext_checked = true;
            self.pvrtc_native_checked = true;
        }
        Box::new(GLES1Native {
            arrays: &mut self.arrays,
            msaa: &mut self.msaa,
            renderbuffers: &mut self.renderbuffers,
            _gl_lifetime: PhantomData,
            pending_synthetic_error: std::cell::Cell::new(gles11::NO_ERROR),
            pvrtc_native: self.pvrtc_native,
            discard_ext: self.discard_ext,
        })
    }
}

/// Query `GL_EXTENSIONS` on the currently-bound OpenGL ES 1.1 context and
/// return whether it advertises `GL_IMG_texture_compression_pvrtc`.
///
/// Must be called with a current GL context. Returns `false` on any
/// driver-reported error (NULL string, non-UTF-8 string, missing token);
/// software-decoding PVRTC is the safe-default behaviour.
unsafe fn detect_pvrtc_support() -> bool {
    let raw = gles11::GetString(gles11::EXTENSIONS);
    if raw.is_null() {
        return false;
    }
    let Ok(s) = CStr::from_ptr(raw as *const _).to_str() else {
        return false;
    };
    if s.is_empty() {
        return false;
    }
    s.split(' ')
        .any(|ext| ext == "GL_IMG_texture_compression_pvrtc")
}

/// Whether the host ES 1.1 driver exports `glDiscardFramebufferEXT`
/// (`GL_EXT_discard_framebuffer`). Must be called with a current GL context.
unsafe fn host_extension_present(name: &str) -> bool {
    let raw = gles11::GetString(gles11::EXTENSIONS);
    if raw.is_null() {
        return false;
    }
    let Ok(s) = CStr::from_ptr(raw as *const _).to_str() else {
        return false;
    };
    s.split(' ').any(|ext| ext == name)
}

pub struct GLES1Native<'gl_ctx> {
    arrays: &'gl_ctx mut ArrayTracking,
    msaa: &'gl_ctx mut MsaaResolveState,
    renderbuffers: &'gl_ctx mut RenderbufferTracking,
    _gl_lifetime: PhantomData<&'gl_ctx ()>,
    /// Synthetic error queue for OpenGL ES 2.0 entry points that are not
    /// supported on a native ES 1.1 driver. When a guest app calls a
    /// shader-pipeline entry point (e.g. `glCreateShader`, `glUseProgram`,
    /// `glUniform1f`) on an ES 1.1 context, the ES 2.0 specification says the
    /// implementation must report `GL_INVALID_OPERATION`. The native ES 1.1
    /// driver wouldn't know about these calls at all — it never sees them —
    /// so [`GLES1Native::GetError`] would return `GL_NO_ERROR` and the guest
    /// would silently miss the failure. Instead we maintain a one-slot
    /// pending-error queue here; the ES 2.0 overrides below store
    /// `GL_INVALID_OPERATION` into it, and our `GetError` returns it (then
    /// clears it) before falling back to the underlying driver's error queue.
    pending_synthetic_error: std::cell::Cell<GLenum>,
    /// Mirror of [`GLES1NativeContext::pvrtc_native`]; copied at make_current
    /// time so the per-call `CompressedTexImage2D` path doesn't have to
    /// re-query `GL_EXTENSIONS`.
    pvrtc_native: bool,
    /// Mirror of [`GLES1NativeContext::discard_ext`]; copied at make_current
    /// time so the per-call discard path doesn't have to re-query anything.
    discard_ext: bool,
}

impl GLES1Native<'_> {
    /// Re-issue the fog parameters through `glFogx`/`glFogf` when fog is on.
    ///
    /// The guest sets fog up with `glFogf(GL_FOG_MODE, 9730.0)` plus
    /// density/start/end. Maleoon's native ES 1.1 driver reports the intended
    /// values through `glGetIntegerv`/`glGetFloatv` (mode 0x2601 = GL_LINEAR,
    /// density 1, start 3400, end 3600), yet the rendered result behaves as
    /// if the fixed-function fog pipeline were stale (whole 3D scene covered
    /// in black fog; disabling fog, zeroing density, or setting start/end to
    /// the same queried values before draws makes it render correctly).
    /// Re-issuing the mode through `glFogx` alone at set time or before draw
    /// was not sufficient; re-issuing the full fog state right before each
    /// draw while fog is enabled makes the pipeline match the queried state.
    unsafe fn reassert_fog_state(&mut self) {
        if gles11::IsEnabled(gles11::FOG) == 0 {
            return;
        }
        let mut mode: GLint = 0;
        gles11::GetIntegerv(gles11::FOG_MODE, &mut mode);
        let mode_enum = mode as GLenum;
        if mode_enum != gles11::LINEAR && mode_enum != gles11::EXP && mode_enum != gles11::EXP2 {
            return;
        }
        let mut density: GLfloat = 0.0;
        gles11::GetFloatv(gles11::FOG_DENSITY, &mut density);
        let mut start: GLfloat = 0.0;
        gles11::GetFloatv(gles11::FOG_START, &mut start);
        let mut end: GLfloat = 0.0;
        gles11::GetFloatv(gles11::FOG_END, &mut end);
        use std::sync::atomic::{AtomicBool, Ordering};
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!(
                "GLES1Native: re-asserting fog state (mode={:#x} density={} start={} end={}) \
                 before draws (driver fog pipeline diverges from queried state)",
                mode_enum,
                density,
                start,
                end
            );
        }
        gles11::Fogx(gles11::FOG_MODE, mode as GLfixed);
        gles11::Fogf(gles11::FOG_DENSITY, density);
        gles11::Fogf(gles11::FOG_START, start);
        gles11::Fogf(gles11::FOG_END, end);
    }

    /// Run `draw` with any vertex arrays that are enabled without data
    /// disabled (see [ArrayTracking]).
    unsafe fn without_empty_arrays(&mut self, draw: impl FnOnce()) {
        let arrays = &*self.arrays;
        let empty = |&(enabled, has_data): &(bool, bool)| enabled && !has_data;
        let plain: Vec<GLenum> = [
            (gles11::COLOR_ARRAY, arrays.color),
            (gles11::NORMAL_ARRAY, arrays.normal),
            (gles11::VERTEX_ARRAY, arrays.vertex),
        ]
        .into_iter()
        .filter(|(_, state)| empty(state))
        .map(|(array, _)| array)
        .collect();
        let units: Vec<usize> = (0..TRACKED_TEXTURE_UNITS)
            .filter(|&unit| empty(&arrays.tex_coord[unit]))
            .collect();
        if plain.is_empty() && units.is_empty() {
            draw();
            return;
        }
        let set_tex_coord_arrays = |enable: bool| {
            for &unit in &units {
                gles11::ClientActiveTexture(gles11::TEXTURE0 + unit as GLenum);
                if enable {
                    gles11::EnableClientState(gles11::TEXTURE_COORD_ARRAY);
                } else {
                    gles11::DisableClientState(gles11::TEXTURE_COORD_ARRAY);
                }
            }
            if !units.is_empty() {
                gles11::ClientActiveTexture(
                    gles11::TEXTURE0 + arrays.client_active_texture as GLenum,
                );
            }
        };
        for &array in &plain {
            gles11::DisableClientState(array);
        }
        set_tex_coord_arrays(false);
        draw();
        for &array in &plain {
            gles11::EnableClientState(array);
        }
        set_tex_coord_arrays(true);
    }
}

/// Returns the integer fog-mode enum for a valid `glFogf(GL_FOG_MODE, ...)`
/// call, so it can be re-issued through `glFogx`.
fn fog_mode_for_fogf(pname: GLenum, param: GLfloat) -> Option<GLfixed> {
    if pname != gles11::FOG_MODE || !param.is_finite() {
        return None;
    }
    let mode = param as GLfixed;
    let mode_enum = mode as GLenum;
    if mode_enum == gles11::LINEAR || mode_enum == gles11::EXP || mode_enum == gles11::EXP2 {
        Some(mode)
    } else {
        None
    }
}

impl GLES for GLES1Native<'_> {
    fn is_native_es1(&self) -> bool {
        true
    }

    fn discard_ext_supported(&self) -> bool {
        self.discard_ext
    }

    unsafe fn DiscardFramebufferEXT(
        &mut self,
        target: GLenum,
        num_attachments: GLsizei,
        attachments: *const GLenum,
    ) -> bool {
        if !self.discard_ext
            || target != 0x8D40 // GL_FRAMEBUFFER (not in the ES 1.1 registry)
            || num_attachments <= 0
            || attachments.is_null()
        {
            return false;
        }
        gles11::DiscardFramebufferEXT(target, num_attachments, attachments);
        true
    }
    unsafe fn driver_description(&self) -> String {
        let version = c_string_from_gl(gles11::GetString(gles11::VERSION));
        let vendor = c_string_from_gl(gles11::GetString(gles11::VENDOR));
        let renderer = c_string_from_gl(gles11::GetString(gles11::RENDERER));
        format!("{version} / {vendor} / {renderer}")
    }

    // Generic state manipulation
    unsafe fn GetError(&mut self) -> GLenum {
        // If a shader-pipeline ES 2.0 entry point was invoked on this
        // ES 1.1-only backend, report the synthetic `GL_INVALID_OPERATION`
        // before consulting the real driver's queue.
        let synthetic = self.pending_synthetic_error.replace(gles11::NO_ERROR);
        if synthetic != gles11::NO_ERROR {
            return synthetic;
        }
        gles11::GetError()
    }
    unsafe fn Enable(&mut self, cap: GLenum) {
        gles11::Enable(cap)
    }
    unsafe fn IsEnabled(&mut self, cap: GLenum) -> GLboolean {
        gles11::IsEnabled(cap)
    }
    unsafe fn Disable(&mut self, cap: GLenum) {
        gles11::Disable(cap)
    }
    unsafe fn ClientActiveTexture(&mut self, texture: GLenum) {
        self.arrays.client_active_texture = texture.wrapping_sub(gles11::TEXTURE0) as usize;
        gles11::ClientActiveTexture(texture);
    }
    unsafe fn EnableClientState(&mut self, array: GLenum) {
        if let Some(state) = self.arrays.array_mut(array) {
            state.0 = true;
        }
        gles11::EnableClientState(array)
    }
    unsafe fn DisableClientState(&mut self, array: GLenum) {
        if let Some(state) = self.arrays.array_mut(array) {
            state.0 = false;
        }
        gles11::DisableClientState(array)
    }
    unsafe fn GetBooleanv(&mut self, pname: GLenum, params: *mut GLboolean) {
        gles11::GetBooleanv(pname, params)
    }
    unsafe fn GetFloatv(&mut self, pname: GLenum, params: *mut GLfloat) {
        gles11::GetFloatv(pname, params)
    }
    unsafe fn GetIntegerv(&mut self, pname: GLenum, params: *mut GLint) {
        if !params.is_null() {
            match pname {
                GL_READ_FRAMEBUFFER_BINDING_APPLE => {
                    *params = self.msaa.read_framebuffer as GLint;
                    return;
                }
                GL_MAX_SAMPLES_APPLE => {
                    *params = 4;
                    return;
                }
                _ => {}
            }
        }
        gles11::GetIntegerv(pname, params)
    }
    unsafe fn GetFixedv(&mut self, pname: GLenum, params: *mut GLfixed) {
        gles11::GetFixedv(pname, params)
    }
    unsafe fn GetTexEnviv(&mut self, target: GLenum, pname: GLenum, params: *mut GLint) {
        gles11::GetTexEnviv(target, pname, params)
    }
    unsafe fn GetTexEnvfv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfloat) {
        gles11::GetTexEnvfv(target, pname, params)
    }
    unsafe fn GetTexEnvxv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfixed) {
        gles11::GetTexEnvxv(target, pname, params)
    }
    unsafe fn GetTexParameteriv(&mut self, target: GLenum, pname: GLenum, params: *mut GLint) {
        gles11::GetTexParameteriv(target, pname, params)
    }
    unsafe fn GetTexParameterfv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfloat) {
        gles11::GetTexParameterfv(target, pname, params)
    }
    unsafe fn GetTexParameterxv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfixed) {
        gles11::GetTexParameterxv(target, pname, params)
    }
    unsafe fn GetClipPlanef(&mut self, plane: GLenum, equation: *mut GLfloat) {
        gles11::GetClipPlanef(plane, equation)
    }
    unsafe fn GetClipPlanex(&mut self, plane: GLenum, equation: *mut GLfixed) {
        gles11::GetClipPlanex(plane, equation)
    }
    unsafe fn GetLightfv(&mut self, light: GLenum, pname: GLenum, params: *mut GLfloat) {
        gles11::GetLightfv(light, pname, params)
    }
    unsafe fn GetLightxv(&mut self, light: GLenum, pname: GLenum, params: *mut GLfixed) {
        gles11::GetLightxv(light, pname, params)
    }
    unsafe fn GetMaterialfv(&mut self, face: GLenum, pname: GLenum, params: *mut GLfloat) {
        gles11::GetMaterialfv(face, pname, params)
    }
    unsafe fn GetMaterialxv(&mut self, face: GLenum, pname: GLenum, params: *mut GLfixed) {
        gles11::GetMaterialxv(face, pname, params)
    }
    unsafe fn GetPointerv(&mut self, pname: GLenum, params: *mut *const GLvoid) {
        gles11::GetPointerv(pname, params as *mut _ as *const _)
    }
    unsafe fn Hint(&mut self, target: GLenum, mode: GLenum) {
        gles11::Hint(target, mode)
    }
    unsafe fn Finish(&mut self) {
        gles11::Finish()
    }
    unsafe fn Flush(&mut self) {
        gles11::Flush()
    }

    unsafe fn GetString(&mut self, name: GLenum) -> *const GLubyte {
        // Hardcoded GPU identity: report the iPhone (2007) PowerVR MBX stack
        // instead of the host desktop GPU so guest drivers games that key
        // behavior off renderer strings always take the well-tested path.
        match name {
            gles11::VENDOR => return POWERVR_VENDOR.as_ptr() as *const GLubyte,
            gles11::RENDERER => return POWERVR_RENDERER.as_ptr() as *const GLubyte,
            gles11::VERSION => return POWERVR_VERSION.as_ptr() as *const GLubyte,
            _ => {}
        }
        if name != gles11::EXTENSIONS {
            return gles11::GetString(name);
        }

        static FILTERED_EXTS: OnceLock<Option<CString>> = OnceLock::new();
        FILTERED_EXTS
            .get_or_init(|| {
                let original = c_string_from_gl(gles11::GetString(name));
                if original.is_empty() {
                    return None;
                }
                let filtered = original
                    .split_whitespace()
                    .filter(|extension| *extension != "GL_OES_matrix_palette")
                    .collect::<Vec<_>>()
                    .join(" ");
                CString::new(filtered).ok()
            })
            .as_ref()
            .map_or(std::ptr::null(), |extensions| {
                extensions.as_ptr() as *const GLubyte
            })
    }

    // Other state manipulation
    unsafe fn AlphaFunc(&mut self, func: GLenum, ref_: GLclampf) {
        gles11::AlphaFunc(func, ref_)
    }
    unsafe fn AlphaFuncx(&mut self, func: GLenum, ref_: GLclampx) {
        gles11::AlphaFuncx(func, ref_)
    }
    unsafe fn BlendFunc(&mut self, sfactor: GLenum, dfactor: GLenum) {
        gles11::BlendFunc(sfactor, dfactor)
    }
    unsafe fn BlendEquationOES(&mut self, mode: GLenum) {
        gles11::BlendEquationOES(mode);
    }
    unsafe fn ColorMask(
        &mut self,
        red: GLboolean,
        green: GLboolean,
        blue: GLboolean,
        alpha: GLboolean,
    ) {
        gles11::ColorMask(red, green, blue, alpha)
    }
    unsafe fn ClipPlanef(&mut self, plane: GLenum, equation: *const GLfloat) {
        gles11::ClipPlanef(plane, equation)
    }
    unsafe fn ClipPlanex(&mut self, plane: GLenum, equation: *const GLfixed) {
        gles11::ClipPlanex(plane, equation)
    }
    unsafe fn CullFace(&mut self, mode: GLenum) {
        gles11::CullFace(mode)
    }
    unsafe fn DepthFunc(&mut self, func: GLenum) {
        gles11::DepthFunc(func)
    }
    unsafe fn DepthMask(&mut self, flag: GLboolean) {
        gles11::DepthMask(flag)
    }
    unsafe fn FrontFace(&mut self, mode: GLenum) {
        gles11::FrontFace(mode)
    }
    unsafe fn DepthRangef(&mut self, near: GLclampf, far: GLclampf) {
        gles11::DepthRangef(near, far)
    }
    unsafe fn DepthRangex(&mut self, near: GLclampx, far: GLclampx) {
        gles11::DepthRangex(near, far)
    }
    unsafe fn PolygonOffset(&mut self, factor: GLfloat, units: GLfloat) {
        gles11::PolygonOffset(factor, units)
    }
    unsafe fn PolygonOffsetx(&mut self, factor: GLfixed, units: GLfixed) {
        gles11::PolygonOffsetx(factor, units)
    }
    unsafe fn SampleCoverage(&mut self, value: GLclampf, invert: GLboolean) {
        gles11::SampleCoverage(value, invert)
    }
    unsafe fn SampleCoveragex(&mut self, value: GLclampx, invert: GLboolean) {
        gles11::SampleCoveragex(value, invert)
    }
    unsafe fn ShadeModel(&mut self, mode: GLenum) {
        gles11::ShadeModel(mode)
    }
    unsafe fn Scissor(&mut self, x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
        gles11::Scissor(x, y, width, height)
    }
    unsafe fn Viewport(&mut self, x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
        gles11::Viewport(x, y, width, height)
    }
    unsafe fn LineWidth(&mut self, val: GLfloat) {
        gles11::LineWidth(val)
    }
    unsafe fn LineWidthx(&mut self, val: GLfixed) {
        gles11::LineWidthx(val)
    }
    unsafe fn StencilFunc(&mut self, func: GLenum, ref_: GLint, mask: GLuint) {
        gles11::StencilFunc(func, ref_, mask);
    }
    unsafe fn StencilOp(&mut self, sfail: GLenum, dpfail: GLenum, dppass: GLenum) {
        gles11::StencilOp(sfail, dpfail, dppass);
    }
    unsafe fn StencilMask(&mut self, mask: GLuint) {
        gles11::StencilMask(mask);
    }
    unsafe fn LogicOp(&mut self, opcode: GLenum) {
        gles11::LogicOp(opcode);
    }

    // Points
    unsafe fn PointSize(&mut self, size: GLfloat) {
        gles11::PointSize(size)
    }
    unsafe fn PointSizex(&mut self, size: GLfixed) {
        gles11::PointSizex(size)
    }
    unsafe fn PointParameterf(&mut self, pname: GLenum, param: GLfloat) {
        gles11::PointParameterf(pname, param)
    }
    unsafe fn PointParameterx(&mut self, pname: GLenum, param: GLfixed) {
        gles11::PointParameterx(pname, param)
    }
    unsafe fn PointParameterfv(&mut self, pname: GLenum, params: *const GLfloat) {
        gles11::PointParameterfv(pname, params)
    }
    unsafe fn PointParameterxv(&mut self, pname: GLenum, params: *const GLfixed) {
        gles11::PointParameterxv(pname, params)
    }

    // Lighting and materials
    unsafe fn Fogf(&mut self, pname: GLenum, param: GLfloat) {
        gles11::Fogf(pname, param);
        // ES 1.1 accepts GL_FOG_MODE through glFogf as an enum-valued float.
        // Also send the canonical integer entry point. Some native ES 1.1
        // drivers (Huawei Maleoon) record the value for glGetIntegerv but do
        // not latch the fog pipeline from glFogf alone; the full fog state is
        // re-issued before draws in [Self::reassert_fog_state].
        if let Some(mode) = fog_mode_for_fogf(pname, param) {
            gles11::Fogx(pname, mode);
        }
    }
    unsafe fn Fogx(&mut self, pname: GLenum, param: GLfixed) {
        gles11::Fogx(pname, param)
    }
    unsafe fn Fogfv(&mut self, pname: GLenum, params: *const GLfloat) {
        gles11::Fogfv(pname, params)
    }
    unsafe fn Fogxv(&mut self, pname: GLenum, params: *const GLfixed) {
        gles11::Fogxv(pname, params)
    }
    unsafe fn Lightf(&mut self, light: GLenum, pname: GLenum, param: GLfloat) {
        gles11::Lightf(light, pname, param)
    }
    unsafe fn Lightx(&mut self, light: GLenum, pname: GLenum, param: GLfixed) {
        gles11::Lightx(light, pname, param)
    }
    unsafe fn Lightfv(&mut self, light: GLenum, pname: GLenum, params: *const GLfloat) {
        gles11::Lightfv(light, pname, params)
    }
    unsafe fn Lightxv(&mut self, light: GLenum, pname: GLenum, params: *const GLfixed) {
        gles11::Lightxv(light, pname, params)
    }
    unsafe fn LightModelf(&mut self, pname: GLenum, param: GLfloat) {
        gles11::LightModelf(pname, param)
    }
    unsafe fn LightModelx(&mut self, pname: GLenum, param: GLfixed) {
        gles11::LightModelx(pname, param)
    }
    unsafe fn LightModelfv(&mut self, pname: GLenum, params: *const GLfloat) {
        gles11::LightModelfv(pname, params)
    }
    unsafe fn LightModelxv(&mut self, pname: GLenum, params: *const GLfixed) {
        gles11::LightModelxv(pname, params)
    }
    unsafe fn Materialf(&mut self, face: GLenum, pname: GLenum, param: GLfloat) {
        gles11::Materialf(face, pname, param)
    }
    unsafe fn Materialx(&mut self, face: GLenum, pname: GLenum, param: GLfixed) {
        gles11::Materialx(face, pname, param)
    }
    unsafe fn Materialfv(&mut self, face: GLenum, pname: GLenum, params: *const GLfloat) {
        gles11::Materialfv(face, pname, params)
    }
    unsafe fn Materialxv(&mut self, face: GLenum, pname: GLenum, params: *const GLfixed) {
        gles11::Materialxv(face, pname, params)
    }

    // Buffers
    unsafe fn IsBuffer(&mut self, buffer: GLuint) -> GLboolean {
        gles11::IsBuffer(buffer)
    }
    unsafe fn GenBuffers(&mut self, n: GLsizei, buffers: *mut GLuint) {
        gles11::GenBuffers(n, buffers)
    }
    unsafe fn DeleteBuffers(&mut self, n: GLsizei, buffers: *const GLuint) {
        // Deleting the bound buffer unbinds it.
        if n > 0 && !buffers.is_null() {
            let deleted = std::slice::from_raw_parts(buffers, n as usize);
            if deleted.contains(&self.arrays.array_buffer) {
                self.arrays.array_buffer = 0;
            }
        }
        gles11::DeleteBuffers(n, buffers)
    }
    unsafe fn BindBuffer(&mut self, target: GLenum, buffer: GLuint) {
        assert!(target == gles11::ARRAY_BUFFER || target == gles11::ELEMENT_ARRAY_BUFFER);
        if target == gles11::ARRAY_BUFFER {
            self.arrays.array_buffer = buffer;
        }
        gles11::BindBuffer(target, buffer)
    }
    unsafe fn BufferData(
        &mut self,
        target: GLenum,
        size: GLsizeiptr,
        data: *const GLvoid,
        usage: GLenum,
    ) {
        gles11::BufferData(target, size, data, usage)
    }
    unsafe fn BufferSubData(
        &mut self,
        target: GLenum,
        offset: GLintptr,
        size: GLsizeiptr,
        data: *const GLvoid,
    ) {
        gles11::BufferSubData(target, offset, size, data)
    }

    // Non-pointers
    unsafe fn Color4f(&mut self, red: GLfloat, green: GLfloat, blue: GLfloat, alpha: GLfloat) {
        gles11::Color4f(red, green, blue, alpha)
    }
    unsafe fn Color4x(&mut self, red: GLfixed, green: GLfixed, blue: GLfixed, alpha: GLfixed) {
        gles11::Color4x(red, green, blue, alpha)
    }
    unsafe fn Color4ub(&mut self, red: GLubyte, green: GLubyte, blue: GLubyte, alpha: GLubyte) {
        gles11::Color4ub(red, green, blue, alpha)
    }
    unsafe fn Normal3f(&mut self, nx: GLfloat, ny: GLfloat, nz: GLfloat) {
        gles11::Normal3f(nx, ny, nz)
    }
    unsafe fn Normal3x(&mut self, nx: GLfixed, ny: GLfixed, nz: GLfixed) {
        gles11::Normal3x(nx, ny, nz)
    }

    // Pointers (with the protection against crashes in Mali drivers)
    unsafe fn ColorPointer(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        self.arrays.set_pointer(gles11::COLOR_ARRAY, pointer);
        if pointer.is_null() {
            let mut bound_buffer: GLint = 0;
            gles11::GetIntegerv(gles11::ARRAY_BUFFER_BINDING, &mut bound_buffer);
            if bound_buffer == 0 {
                gles11::DisableClientState(gles11::COLOR_ARRAY);
                return;
            }
        }
        gles11::ColorPointer(size, type_, stride, pointer)
    }

    unsafe fn NormalPointer(&mut self, type_: GLenum, stride: GLsizei, pointer: *const GLvoid) {
        self.arrays.set_pointer(gles11::NORMAL_ARRAY, pointer);
        if pointer.is_null() {
            let mut bound_buffer: GLint = 0;
            gles11::GetIntegerv(gles11::ARRAY_BUFFER_BINDING, &mut bound_buffer);
            if bound_buffer == 0 {
                gles11::DisableClientState(gles11::NORMAL_ARRAY);
                return;
            }
        }
        gles11::NormalPointer(type_, stride, pointer)
    }

    unsafe fn TexCoordPointer(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        self.arrays
            .set_pointer(gles11::TEXTURE_COORD_ARRAY, pointer);
        if pointer.is_null() {
            let mut bound_buffer: GLint = 0;
            gles11::GetIntegerv(gles11::ARRAY_BUFFER_BINDING, &mut bound_buffer);
            if bound_buffer == 0 {
                gles11::DisableClientState(gles11::TEXTURE_COORD_ARRAY);
                return;
            }
        }
        gles11::TexCoordPointer(size, type_, stride, pointer)
    }

    unsafe fn VertexPointer(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        self.arrays.set_pointer(gles11::VERTEX_ARRAY, pointer);
        if pointer.is_null() {
            let mut bound_buffer: GLint = 0;
            gles11::GetIntegerv(gles11::ARRAY_BUFFER_BINDING, &mut bound_buffer);
            if bound_buffer == 0 {
                gles11::DisableClientState(gles11::VERTEX_ARRAY);
                return;
            }
        }
        gles11::VertexPointer(size, type_, stride, pointer)
    }

    unsafe fn PointSizePointerOES(
        &mut self,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        gles11::PointSizePointerOES(type_, stride, pointer)
    }

    // Drawing
    unsafe fn DrawArrays(&mut self, mode: GLenum, first: GLint, count: GLsizei) {
        self.reassert_fog_state();
        self.without_empty_arrays(|| gles11::DrawArrays(mode, first, count))
    }

    unsafe fn DrawElements(
        &mut self,
        mode: GLenum,
        count: GLsizei,
        type_: GLenum,
        indices: *const GLvoid,
    ) {
        if indices.is_null() {
            let mut bound_buffer: GLint = 0;
            gles11::GetIntegerv(gles11::ELEMENT_ARRAY_BUFFER_BINDING, &mut bound_buffer);
            if bound_buffer == 0 {
                return;
            }
        }
        self.reassert_fog_state();
        self.without_empty_arrays(|| gles11::DrawElements(mode, count, type_, indices))
    }

    // GL_OES_draw_texture
    unsafe fn DrawTexsOES(&mut self, x: i16, y: i16, z: i16, width: i16, height: i16) {
        gles11::DrawTexsOES(x, y, z, width, height)
    }
    unsafe fn DrawTexiOES(&mut self, x: GLint, y: GLint, z: GLint, width: GLint, height: GLint) {
        gles11::DrawTexiOES(x, y, z, width, height)
    }
    unsafe fn DrawTexxOES(
        &mut self,
        x: GLfixed,
        y: GLfixed,
        z: GLfixed,
        width: GLfixed,
        height: GLfixed,
    ) {
        gles11::DrawTexxOES(x, y, z, width, height)
    }
    unsafe fn DrawTexfOES(
        &mut self,
        x: GLfloat,
        y: GLfloat,
        z: GLfloat,
        width: GLfloat,
        height: GLfloat,
    ) {
        gles11::DrawTexfOES(x, y, z, width, height)
    }
    unsafe fn DrawTexsvOES(&mut self, coords: *const i16) {
        gles11::DrawTexsvOES(coords)
    }
    unsafe fn DrawTexivOES(&mut self, coords: *const GLint) {
        gles11::DrawTexivOES(coords)
    }
    unsafe fn DrawTexxvOES(&mut self, coords: *const GLfixed) {
        gles11::DrawTexxvOES(coords)
    }
    unsafe fn DrawTexfvOES(&mut self, coords: *const GLfloat) {
        gles11::DrawTexfvOES(coords)
    }

    // Clearing
    unsafe fn Clear(&mut self, mask: GLbitfield) {
        gles11::Clear(mask)
    }
    unsafe fn ClearColor(
        &mut self,
        red: GLclampf,
        green: GLclampf,
        blue: GLclampf,
        alpha: GLclampf,
    ) {
        gles11::ClearColor(red, green, blue, alpha)
    }
    unsafe fn ClearColorx(
        &mut self,
        red: GLclampx,
        green: GLclampx,
        blue: GLclampx,
        alpha: GLclampx,
    ) {
        gles11::ClearColorx(red, green, blue, alpha)
    }
    unsafe fn ClearDepthf(&mut self, depth: GLclampf) {
        gles11::ClearDepthf(depth)
    }
    unsafe fn ClearDepthx(&mut self, depth: GLclampx) {
        gles11::ClearDepthx(depth)
    }
    unsafe fn ClearStencil(&mut self, s: GLint) {
        gles11::ClearStencil(s)
    }

    // Textures
    unsafe fn PixelStorei(&mut self, pname: GLenum, param: GLint) {
        gles11::PixelStorei(pname, param)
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
        gles11::ReadPixels(x, y, width, height, format, type_, pixels)
    }
    unsafe fn GenTextures(&mut self, n: GLsizei, textures: *mut GLuint) {
        gles11::GenTextures(n, textures)
    }
    unsafe fn DeleteTextures(&mut self, n: GLsizei, textures: *const GLuint) {
        gles11::DeleteTextures(n, textures)
    }
    unsafe fn ActiveTexture(&mut self, texture: GLenum) {
        gles11::ActiveTexture(texture)
    }
    unsafe fn IsTexture(&mut self, texture: GLuint) -> GLboolean {
        gles11::IsTexture(texture)
    }
    unsafe fn BindTexture(&mut self, target: GLenum, texture: GLuint) {
        gles11::BindTexture(target, texture)
    }
    unsafe fn TexParameteri(&mut self, target: GLenum, pname: GLenum, param: GLint) {
        if is_es2_only_texture_parameter(pname) {
            return;
        }
        gles11::TexParameteri(target, pname, param)
    }
    unsafe fn TexParameterf(&mut self, target: GLenum, pname: GLenum, param: GLfloat) {
        if is_es2_only_texture_parameter(pname) {
            return;
        }
        gles11::TexParameterf(target, pname, param)
    }
    unsafe fn TexParameterx(&mut self, target: GLenum, pname: GLenum, param: GLfixed) {
        if is_es2_only_texture_parameter(pname) {
            return;
        }
        gles11::TexParameterx(target, pname, param)
    }
    unsafe fn TexParameteriv(&mut self, target: GLenum, pname: GLenum, params: *const GLint) {
        if is_es2_only_texture_parameter(pname) {
            return;
        }
        gles11::TexParameteriv(target, pname, params)
    }
    unsafe fn TexParameterfv(&mut self, target: GLenum, pname: GLenum, params: *const GLfloat) {
        if is_es2_only_texture_parameter(pname) {
            return;
        }
        gles11::TexParameterfv(target, pname, params)
    }
    unsafe fn TexParameterxv(&mut self, target: GLenum, pname: GLenum, params: *const GLfixed) {
        if is_es2_only_texture_parameter(pname) {
            return;
        }
        gles11::TexParameterxv(target, pname, params)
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
        self.tex_image_2d_inner(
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
        // A guest-set mipmapped `TEXTURE_MIN_FILTER` on a non-power-of-two
        // level-0 texture makes the texture incomplete on strict drivers:
        // sampled texels come back undefined (pink/black garbage) instead of
        // falling back to base-level sampling like lenient drivers do.
        // Degrade the mipmap filter to its base filtering mode (preserving
        // the guest's nearest/linear intent). Only for non-power-of-two
        // dimensions; power-of-two textures support mipmaps everywhere.
        if level == 0
            && fix_texture_min_filter_enabled()
            && !(width > 0 && width & (width - 1) == 0 && height > 0 && height & (height - 1) == 0)
        {
            self.fix_mipmap_min_filter(target);
        }
    }

    // Degrade a mipmapped `TEXTURE_MIN_FILTER` on the currently-bound
    // texture to its base filtering mode, preserving the guest's
    // nearest/linear intent. See `TexImage2D` for why.

    unsafe fn TexSubImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        xoffset: GLint,
        yoffset: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        type_: GLenum,
        pixels: *const GLvoid,
    ) {
        gles11::TexSubImage2D(
            target, level, xoffset, yoffset, width, height, format, type_, pixels,
        );
    }

    unsafe fn CompressedTexImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        image_size: GLsizei,
        data: *const GLvoid,
    ) {
        self.compressed_tex_image_2d_inner(
            target,
            level,
            internalformat,
            width,
            height,
            border,
            image_size,
            data,
        );
        if level == 0
            && fix_texture_min_filter_enabled()
            && !(width > 0 && width & (width - 1) == 0 && height > 0 && height & (height - 1) == 0)
        {
            self.fix_mipmap_min_filter(target);
        }
    }

    unsafe fn CompressedTexSubImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        xoffset: GLint,
        yoffset: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        image_size: GLsizei,
        data: *const GLvoid,
    ) {
        // PVRTC sub-image updates aren't allowed by the IMG spec — Apple's
        // ES 1.1 driver returns GL_INVALID_OPERATION too — but we forward
        // anyway so the guest sees the expected error. Most apps never call
        // this entry point.
        if data.is_null() && image_size > 0 {
            log!(
                "Warning: GLES1Native::CompressedTexSubImage2D: NULL data with \
                 non-zero image_size {image_size}; dropping call."
            );
            return;
        }
        gles11::CompressedTexSubImage2D(
            target, level, xoffset, yoffset, width, height, format, image_size, data,
        );
    }

    unsafe fn CopyTexImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLenum,
        x: GLint,
        y: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
    ) {
        gles11::CopyTexImage2D(target, level, internalformat, x, y, width, height, border)
    }
    unsafe fn CopyTexSubImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        xoffset: GLint,
        yoffset: GLint,
        x: GLint,
        y: GLint,
        width: GLsizei,
        height: GLsizei,
    ) {
        gles11::CopyTexSubImage2D(target, level, xoffset, yoffset, x, y, width, height)
    }
    unsafe fn TexEnvf(&mut self, target: GLenum, pname: GLenum, param: GLfloat) {
        gles11::TexEnvf(target, pname, param)
    }
    unsafe fn TexEnvx(&mut self, target: GLenum, pname: GLenum, param: GLfixed) {
        gles11::TexEnvx(target, pname, param)
    }
    unsafe fn TexEnvi(&mut self, target: GLenum, pname: GLenum, param: GLint) {
        gles11::TexEnvi(target, pname, param)
    }

    unsafe fn TexEnvfv(&mut self, target: GLenum, pname: GLenum, params: *const GLfloat) {
        if target == gles11::TEXTURE_FILTER_CONTROL_EXT && pname == gles11::TEXTURE_LOD_BIAS_EXT {
            let extensions = gles11::GetString(gles11::EXTENSIONS);
            if extensions.is_null()
                || !CStr::from_ptr(extensions as *const _)
                    .to_string_lossy()
                    .split_whitespace()
                    .any(|extension| extension == "GL_EXT_texture_lod_bias")
            {
                return;
            }
        }
        if params.is_null() {
            return;
        }
        gles11::TexEnvfv(target, pname, params)
    }

    unsafe fn TexEnvxv(&mut self, target: GLenum, pname: GLenum, params: *const GLfixed) {
        gles11::TexEnvxv(target, pname, params)
    }
    unsafe fn TexEnviv(&mut self, target: GLenum, pname: GLenum, params: *const GLint) {
        gles11::TexEnviv(target, pname, params)
    }
    unsafe fn MultiTexCoord4f(
        &mut self,
        target: GLenum,
        s: GLfloat,
        t: GLfloat,
        r: GLfloat,
        q: GLfloat,
    ) {
        gles11::MultiTexCoord4f(target, s, t, r, q)
    }
    unsafe fn MultiTexCoord4x(
        &mut self,
        target: GLenum,
        s: GLfixed,
        t: GLfixed,
        r: GLfixed,
        q: GLfixed,
    ) {
        gles11::MultiTexCoord4x(target, s, t, r, q)
    }

    // Matrix stack operations
    unsafe fn MatrixMode(&mut self, mode: GLenum) {
        gles11::MatrixMode(mode)
    }
    unsafe fn LoadIdentity(&mut self) {
        gles11::LoadIdentity()
    }
    unsafe fn LoadMatrixf(&mut self, m: *const GLfloat) {
        gles11::LoadMatrixf(m)
    }
    unsafe fn LoadMatrixx(&mut self, m: *const GLfixed) {
        gles11::LoadMatrixx(m)
    }
    unsafe fn MultMatrixf(&mut self, m: *const GLfloat) {
        gles11::MultMatrixf(m)
    }
    unsafe fn MultMatrixx(&mut self, m: *const GLfixed) {
        gles11::MultMatrixx(m)
    }
    unsafe fn PushMatrix(&mut self) {
        gles11::PushMatrix()
    }
    unsafe fn PopMatrix(&mut self) {
        gles11::PopMatrix();
    }
    unsafe fn Orthof(
        &mut self,
        left: GLfloat,
        right: GLfloat,
        bottom: GLfloat,
        top: GLfloat,
        near: GLfloat,
        far: GLfloat,
    ) {
        gles11::Orthof(left, right, bottom, top, near, far)
    }
    unsafe fn Orthox(
        &mut self,
        left: GLfixed,
        right: GLfixed,
        bottom: GLfixed,
        top: GLfixed,
        near: GLfixed,
        far: GLfixed,
    ) {
        gles11::Orthox(left, right, bottom, top, near, far)
    }
    unsafe fn Frustumf(
        &mut self,
        left: GLfloat,
        right: GLfloat,
        bottom: GLfloat,
        top: GLfloat,
        near: GLfloat,
        far: GLfloat,
    ) {
        gles11::Frustumf(left, right, bottom, top, near, far)
    }
    unsafe fn Frustumx(
        &mut self,
        left: GLfixed,
        right: GLfixed,
        bottom: GLfixed,
        top: GLfixed,
        near: GLfixed,
        far: GLfixed,
    ) {
        gles11::Frustumx(left, right, bottom, top, near, far)
    }
    unsafe fn Rotatef(&mut self, angle: GLfloat, x: GLfloat, y: GLfloat, z: GLfloat) {
        gles11::Rotatef(angle, x, y, z)
    }
    unsafe fn Rotatex(&mut self, angle: GLfixed, x: GLfixed, y: GLfixed, z: GLfixed) {
        gles11::Rotatex(angle, x, y, z)
    }
    unsafe fn Scalef(&mut self, x: GLfloat, y: GLfloat, z: GLfloat) {
        gles11::Scalef(x, y, z)
    }
    unsafe fn Scalex(&mut self, x: GLfixed, y: GLfixed, z: GLfixed) {
        gles11::Scalex(x, y, z)
    }
    unsafe fn Translatef(&mut self, x: GLfloat, y: GLfloat, z: GLfloat) {
        gles11::Translatef(x, y, z)
    }
    unsafe fn Translatex(&mut self, x: GLfixed, y: GLfixed, z: GLfixed) {
        gles11::Translatex(x, y, z)
    }

    // OES_framebuffer_object -> EXT_framebuffer_object
    unsafe fn GenFramebuffersOES(&mut self, n: GLsizei, framebuffers: *mut GLuint) {
        gles11::GenFramebuffersOES(n, framebuffers)
    }
    unsafe fn GenRenderbuffersOES(&mut self, n: GLsizei, renderbuffers: *mut GLuint) {
        gles11::GenRenderbuffersOES(n, renderbuffers)
    }
    unsafe fn IsFramebufferOES(&mut self, renderbuffer: GLuint) -> GLboolean {
        gles11::IsFramebufferOES(renderbuffer)
    }
    unsafe fn IsRenderbufferOES(&mut self, renderbuffer: GLuint) -> GLboolean {
        gles11::IsRenderbufferOES(renderbuffer)
    }
    unsafe fn BindFramebufferOES(&mut self, target: GLenum, framebuffer: GLuint) {
        match target {
            GL_READ_FRAMEBUFFER_APPLE => {
                self.msaa.read_framebuffer = framebuffer;
            }
            GL_DRAW_FRAMEBUFFER_APPLE => {
                self.msaa.draw_framebuffer = framebuffer;
            }
            _ => {
                self.msaa.read_framebuffer = framebuffer;
                self.msaa.draw_framebuffer = framebuffer;
                gles11::BindFramebufferOES(target, framebuffer);
            }
        }
    }
    unsafe fn BindRenderbufferOES(&mut self, target: GLenum, renderbuffer: GLuint) {
        if target == gles11::RENDERBUFFER_OES {
            self.renderbuffers.bound = renderbuffer;
        }
        gles11::BindRenderbufferOES(target, renderbuffer)
    }
    unsafe fn RenderbufferStorageOES(
        &mut self,
        target: GLenum,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
    ) {
        let prev_err = gles11::GetError();
        if prev_err != gles11::NO_ERROR && self.pending_synthetic_error.get() == gles11::NO_ERROR {
            self.pending_synthetic_error.set(prev_err);
        }
        gles11::RenderbufferStorageOES(target, internalformat, width, height);
        let err = gles11::GetError();
        if err == gles11::NO_ERROR {
            if target == gles11::RENDERBUFFER_OES && self.renderbuffers.bound != 0 {
                self.renderbuffers
                    .storage
                    .insert(self.renderbuffers.bound, (width, height, internalformat));
            }
            return;
        }

        for &fallback in renderbuffer_format_fallbacks(internalformat) {
            gles11::RenderbufferStorageOES(target, fallback, width, height);
            if gles11::GetError() == gles11::NO_ERROR {
                log!(
                    "GLES1Native: RenderbufferStorageOES(format={:#x}, {}x{}) failed with {:#x}; \
                     fell back to {:#x}",
                    internalformat,
                    width,
                    height,
                    err,
                    fallback
                );
                if target == gles11::RENDERBUFFER_OES && self.renderbuffers.bound != 0 {
                    self.renderbuffers
                        .storage
                        .insert(self.renderbuffers.bound, (width, height, fallback));
                }
                return;
            }
        }

        let mut max_rb_size: GLint = 0;
        gles11::GetIntegerv(GL_MAX_RENDERBUFFER_SIZE_OES, &mut max_rb_size);
        let _ = gles11::GetError();
        log!(
            "GLES1Native: RenderbufferStorageOES(target={:#x}, format={:#x}, {}x{}) failed with \
             {:#x} (max_rb_size={})",
            target,
            internalformat,
            width,
            height,
            err,
            max_rb_size
        );
        if self.pending_synthetic_error.get() == gles11::NO_ERROR {
            self.pending_synthetic_error.set(err);
        }
    }
    unsafe fn FramebufferRenderbufferOES(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        renderbuffertarget: GLenum,
        renderbuffer: GLuint,
    ) {
        gles11::FramebufferRenderbufferOES(target, attachment, renderbuffertarget, renderbuffer)
    }
    unsafe fn FramebufferTexture2DOES(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        textarget: GLenum,
        texture: GLuint,
        level: i32,
    ) {
        gles11::FramebufferTexture2DOES(target, attachment, textarget, texture, level)
    }
    unsafe fn GetFramebufferAttachmentParameterivOES(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        gles11::GetFramebufferAttachmentParameterivOES(target, attachment, pname, params)
    }
    unsafe fn GetRenderbufferParameterivOES(
        &mut self,
        target: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        gles11::GetRenderbufferParameterivOES(target, pname, params);
        if target == gles11::RENDERBUFFER_OES && !params.is_null() {
            let value = *params;
            if value <= 0
                && matches!(
                    pname,
                    gles11::RENDERBUFFER_WIDTH_OES | gles11::RENDERBUFFER_HEIGHT_OES
                )
            {
                if let Some(&(w, h, _)) = self.renderbuffers.storage.get(&self.renderbuffers.bound)
                {
                    let tracked = if pname == gles11::RENDERBUFFER_WIDTH_OES {
                        w
                    } else {
                        h
                    };
                    if tracked > 0 {
                        log!(
                            "GLES1Native: GetRenderbufferParameterivOES(rb={}, pname={:#x}) \
                             returned {}; substituting tracked size {}",
                            self.renderbuffers.bound,
                            pname,
                            value,
                            tracked
                        );
                        *params = tracked;
                    }
                }
            }
        }
    }
    unsafe fn CheckFramebufferStatusOES(&mut self, target: GLenum) -> GLenum {
        let mut status = gles11::CheckFramebufferStatusOES(target);
        if status == gles11::FRAMEBUFFER_COMPLETE_OES {
            return status;
        }

        // Some GLES 1.1 emulator drivers accept individual renderbuffer
        // formats but fail FBO completeness when color and depth formats don't
        // pair (e.g. RGBA8 + DEPTH_COMPONENT16). Try alternate depth formats
        // before reporting the FBO as incomplete.
        let mut depth_type: GLint = 0;
        let mut depth_rb: GLint = 0;
        gles11::GetFramebufferAttachmentParameterivOES(
            target,
            gles11::DEPTH_ATTACHMENT_OES,
            gles11::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE_OES,
            &mut depth_type,
        );
        if depth_type as GLenum == gles11::RENDERBUFFER_OES {
            gles11::GetFramebufferAttachmentParameterivOES(
                target,
                gles11::DEPTH_ATTACHMENT_OES,
                gles11::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME_OES,
                &mut depth_rb,
            );
        }
        let _ = gles11::GetError();

        if depth_rb > 0 {
            let depth_rb_u = depth_rb as GLuint;
            if let Some(&(w, h, orig_fmt)) = self.renderbuffers.storage.get(&depth_rb_u) {
                let fallbacks = renderbuffer_format_fallbacks(orig_fmt);
                if !fallbacks.is_empty() {
                    let prev_rb = self.renderbuffers.bound;
                    gles11::BindRenderbufferOES(gles11::RENDERBUFFER_OES, depth_rb_u);
                    let mut rescued = false;
                    for &alt_fmt in fallbacks {
                        gles11::RenderbufferStorageOES(gles11::RENDERBUFFER_OES, alt_fmt, w, h);
                        if gles11::GetError() == gles11::NO_ERROR {
                            let new_status = gles11::CheckFramebufferStatusOES(target);
                            if new_status == gles11::FRAMEBUFFER_COMPLETE_OES {
                                log!(
                                    "GLES1Native: CheckFramebufferStatusOES({:#x}) was {:#x}; \
                                     rescued FBO by switching depth rb {} ({}x{}) from {:#x} to {:#x}",
                                    target,
                                    status,
                                    depth_rb_u,
                                    w,
                                    h,
                                    orig_fmt,
                                    alt_fmt
                                );
                                self.renderbuffers
                                    .storage
                                    .insert(depth_rb_u, (w, h, alt_fmt));
                                status = new_status;
                                rescued = true;
                                break;
                            }
                        }
                    }
                    if !rescued {
                        gles11::RenderbufferStorageOES(gles11::RENDERBUFFER_OES, orig_fmt, w, h);
                        let _ = gles11::GetError();
                    }
                    gles11::BindRenderbufferOES(gles11::RENDERBUFFER_OES, prev_rb);
                }
            }
        }

        if status != gles11::FRAMEBUFFER_COMPLETE_OES {
            let mut color_rb: GLint = 0;
            gles11::GetFramebufferAttachmentParameterivOES(
                target,
                gles11::COLOR_ATTACHMENT0_OES,
                gles11::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME_OES,
                &mut color_rb,
            );
            let mut max_rb_size: GLint = 0;
            gles11::GetIntegerv(GL_MAX_RENDERBUFFER_SIZE_OES, &mut max_rb_size);
            let _ = gles11::GetError();
            let color_info = self.renderbuffers.storage.get(&(color_rb as GLuint));
            let depth_info = self.renderbuffers.storage.get(&(depth_rb as GLuint));
            log!(
                "GLES1Native: CheckFramebufferStatusOES({:#x}) returned {:#x} \
                 (color_rb={} {:?}, depth_rb={} {:?}, max_rb_size={})",
                target,
                status,
                color_rb,
                color_info,
                depth_rb,
                depth_info,
                max_rb_size
            );
        }
        status
    }
    unsafe fn DeleteFramebuffersOES(&mut self, n: GLsizei, framebuffers: *const GLuint) {
        if n > 0 && !framebuffers.is_null() {
            let slice = std::slice::from_raw_parts(framebuffers, n as usize);
            if slice.contains(&self.msaa.read_framebuffer) {
                self.msaa.read_framebuffer = 0;
            }
            if slice.contains(&self.msaa.draw_framebuffer) {
                self.msaa.draw_framebuffer = 0;
            }
        }
        gles11::DeleteFramebuffersOES(n, framebuffers)
    }
    unsafe fn ResolveMultisampleFramebufferAPPLE(&mut self) {
        let read_fbo = self.msaa.read_framebuffer;
        let draw_fbo = self.msaa.draw_framebuffer;
        if read_fbo == draw_fbo {
            return;
        }

        let mut old_fbo: GLint = 0;
        gles11::GetIntegerv(gles11::FRAMEBUFFER_BINDING_OES, &mut old_fbo);
        let mut old_rbo: GLint = 0;
        gles11::GetIntegerv(gles11::RENDERBUFFER_BINDING_OES, &mut old_rbo);

        // Query the color attachment renderbuffer dimensions from the read FBO
        // (or fall back to the draw FBO if the read attachment is a texture).
        let query_fbo_rbo_size = |fbo: GLuint| -> Option<(GLsizei, GLsizei)> {
            gles11::BindFramebufferOES(gles11::FRAMEBUFFER_OES, fbo);
            let mut obj_type: GLint = 0;
            gles11::GetFramebufferAttachmentParameterivOES(
                gles11::FRAMEBUFFER_OES,
                gles11::COLOR_ATTACHMENT0_OES,
                gles11::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE_OES,
                &mut obj_type,
            );
            if obj_type as GLenum != gles11::RENDERBUFFER_OES {
                return None;
            }
            let mut rbo: GLint = 0;
            gles11::GetFramebufferAttachmentParameterivOES(
                gles11::FRAMEBUFFER_OES,
                gles11::COLOR_ATTACHMENT0_OES,
                gles11::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME_OES,
                &mut rbo,
            );
            if rbo <= 0 {
                return None;
            }
            gles11::BindRenderbufferOES(gles11::RENDERBUFFER_OES, rbo as GLuint);
            let mut w: GLint = 0;
            let mut h: GLint = 0;
            gles11::GetRenderbufferParameterivOES(
                gles11::RENDERBUFFER_OES,
                gles11::RENDERBUFFER_WIDTH_OES,
                &mut w,
            );
            gles11::GetRenderbufferParameterivOES(
                gles11::RENDERBUFFER_OES,
                gles11::RENDERBUFFER_HEIGHT_OES,
                &mut h,
            );
            if w > 0 && h > 0 {
                Some((w as GLsizei, h as GLsizei))
            } else {
                None
            }
        };

        let Some((width, height)) =
            query_fbo_rbo_size(read_fbo).or_else(|| query_fbo_rbo_size(draw_fbo))
        else {
            gles11::BindRenderbufferOES(gles11::RENDERBUFFER_OES, old_rbo as GLuint);
            gles11::BindFramebufferOES(gles11::FRAMEBUFFER_OES, old_fbo as GLuint);
            return;
        };
        gles11::BindRenderbufferOES(gles11::RENDERBUFFER_OES, old_rbo as GLuint);

        // Save texture unit bindings and disable TEXTURE_2D on upper units so
        // multitexturing left enabled by the guest does not tint the blit.
        let mut old_active_tex: GLint = 0;
        gles11::GetIntegerv(gles11::ACTIVE_TEXTURE, &mut old_active_tex);
        let mut old_client_active_tex: GLint = 0;
        gles11::GetIntegerv(gles11::CLIENT_ACTIVE_TEXTURE, &mut old_client_active_tex);
        let mut max_units: GLint = 2;
        gles11::GetIntegerv(gles11::MAX_TEXTURE_UNITS, &mut max_units);
        let extra_units = (max_units.clamp(1, 8) as usize).saturating_sub(1);
        let mut old_extra_tex2d = [gles11::FALSE; 7];
        for (i, slot) in old_extra_tex2d.iter_mut().take(extra_units).enumerate() {
            gles11::ActiveTexture(gles11::TEXTURE0 + (i as GLenum) + 1);
            *slot = gles11::IsEnabled(gles11::TEXTURE_2D);
            if *slot == gles11::TRUE {
                gles11::Disable(gles11::TEXTURE_2D);
            }
        }
        gles11::ActiveTexture(gles11::TEXTURE0);
        gles11::ClientActiveTexture(gles11::TEXTURE0);
        let mut old_tex_2d: GLint = 0;
        gles11::GetIntegerv(gles11::TEXTURE_BINDING_2D, &mut old_tex_2d);

        // Lazily allocate the scratch texture and copy the read FBO into it.
        if self.msaa.resolve_texture == 0 || gles11::IsTexture(self.msaa.resolve_texture) == 0 {
            let mut tex: GLuint = 0;
            gles11::GenTextures(1, &mut tex);
            self.msaa.resolve_texture = tex;
            self.msaa.resolve_texture_size = None;
        }
        let tex = self.msaa.resolve_texture;
        gles11::BindFramebufferOES(gles11::FRAMEBUFFER_OES, read_fbo);
        gles11::BindTexture(gles11::TEXTURE_2D, tex);
        gles11::TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MIN_FILTER,
            gles11::NEAREST as _,
        );
        gles11::TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MAG_FILTER,
            gles11::NEAREST as _,
        );
        gles11::TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_WRAP_S,
            gles11::CLAMP_TO_EDGE as _,
        );
        gles11::TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_WRAP_T,
            gles11::CLAMP_TO_EDGE as _,
        );
        if self.msaa.resolve_texture_size == Some((width, height)) {
            gles11::CopyTexSubImage2D(gles11::TEXTURE_2D, 0, 0, 0, 0, 0, width, height);
        } else {
            gles11::CopyTexImage2D(
                gles11::TEXTURE_2D,
                0,
                gles11::RGBA as _,
                0,
                0,
                width,
                height,
                0,
            );
            self.msaa.resolve_texture_size = Some((width, height));
        }

        // Save fixed-function state touched by the fullscreen quad blit.
        let mut old_arrays = [gles11::FALSE; super::gles1_on_gl2::ARRAYS.len()];
        for (slot, info) in old_arrays
            .iter_mut()
            .zip(super::gles1_on_gl2::ARRAYS.iter())
        {
            *slot = gles11::IsEnabled(info.name);
            gles11::DisableClientState(info.name);
        }
        let mut old_caps = [gles11::FALSE; super::gles1_on_gl2::CAPABILITIES.len()];
        for (slot, &cap) in old_caps
            .iter_mut()
            .zip(super::gles1_on_gl2::CAPABILITIES.iter())
        {
            *slot = gles11::IsEnabled(cap);
            gles11::Disable(cap);
        }

        let mut old_color_mask = [gles11::TRUE; 4];
        gles11::GetBooleanv(gles11::COLOR_WRITEMASK, old_color_mask.as_mut_ptr());
        gles11::ColorMask(gles11::TRUE, gles11::TRUE, gles11::TRUE, gles11::TRUE);

        let mut old_matrix_mode: GLint = 0;
        gles11::GetIntegerv(gles11::MATRIX_MODE, &mut old_matrix_mode);
        let mut old_modelview = [0.0f32; 16];
        let mut old_projection = [0.0f32; 16];
        let mut old_texture = [0.0f32; 16];
        gles11::GetFloatv(gles11::MODELVIEW_MATRIX, old_modelview.as_mut_ptr());
        gles11::GetFloatv(gles11::PROJECTION_MATRIX, old_projection.as_mut_ptr());
        gles11::GetFloatv(gles11::TEXTURE_MATRIX, old_texture.as_mut_ptr());
        for mode in [gles11::MODELVIEW, gles11::PROJECTION, gles11::TEXTURE] {
            gles11::MatrixMode(mode);
            gles11::LoadIdentity();
        }

        let mut old_color = [1.0f32; 4];
        gles11::GetFloatv(gles11::CURRENT_COLOR, old_color.as_mut_ptr());
        gles11::Color4f(1.0, 1.0, 1.0, 1.0);

        let mut old_viewport = [0i32; 4];
        gles11::GetIntegerv(gles11::VIEWPORT, old_viewport.as_mut_ptr());

        let mut old_array_buffer: GLint = 0;
        gles11::GetIntegerv(gles11::ARRAY_BUFFER_BINDING, &mut old_array_buffer);
        let mut old_va_binding: GLint = 0;
        let mut old_va_size: GLint = 0;
        let mut old_va_type: GLint = 0;
        let mut old_va_stride: GLint = 0;
        let mut old_va_ptr: *mut GLvoid = std::ptr::null_mut();
        gles11::GetIntegerv(gles11::VERTEX_ARRAY_BUFFER_BINDING, &mut old_va_binding);
        gles11::GetIntegerv(gles11::VERTEX_ARRAY_SIZE, &mut old_va_size);
        gles11::GetIntegerv(gles11::VERTEX_ARRAY_TYPE, &mut old_va_type);
        gles11::GetIntegerv(gles11::VERTEX_ARRAY_STRIDE, &mut old_va_stride);
        gles11::GetPointerv(
            gles11::VERTEX_ARRAY_POINTER,
            std::ptr::addr_of_mut!(old_va_ptr),
        );

        let mut old_tc_binding: GLint = 0;
        let mut old_tc_size: GLint = 0;
        let mut old_tc_type: GLint = 0;
        let mut old_tc_stride: GLint = 0;
        let mut old_tc_ptr: *mut GLvoid = std::ptr::null_mut();
        gles11::GetIntegerv(
            gles11::TEXTURE_COORD_ARRAY_BUFFER_BINDING,
            &mut old_tc_binding,
        );
        gles11::GetIntegerv(gles11::TEXTURE_COORD_ARRAY_SIZE, &mut old_tc_size);
        gles11::GetIntegerv(gles11::TEXTURE_COORD_ARRAY_TYPE, &mut old_tc_type);
        gles11::GetIntegerv(gles11::TEXTURE_COORD_ARRAY_STRIDE, &mut old_tc_stride);
        gles11::GetPointerv(
            gles11::TEXTURE_COORD_ARRAY_POINTER,
            std::ptr::addr_of_mut!(old_tc_ptr),
        );

        let mut old_tex_env_mode: GLint = 0;
        gles11::GetTexEnviv(
            gles11::TEXTURE_ENV,
            gles11::TEXTURE_ENV_MODE,
            &mut old_tex_env_mode,
        );
        gles11::TexEnvi(
            gles11::TEXTURE_ENV,
            gles11::TEXTURE_ENV_MODE,
            gles11::REPLACE as _,
        );

        // Draw the copied texture across the entire draw FBO.
        gles11::BindFramebufferOES(gles11::FRAMEBUFFER_OES, draw_fbo);
        gles11::Viewport(0, 0, width, height);
        gles11::Enable(gles11::TEXTURE_2D);
        gles11::BindBuffer(gles11::ARRAY_BUFFER, 0);
        gles11::EnableClientState(gles11::VERTEX_ARRAY);
        gles11::EnableClientState(gles11::TEXTURE_COORD_ARRAY);
        const VERTS: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        const UVS: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        gles11::VertexPointer(2, gles11::FLOAT, 0, VERTS.as_ptr().cast());
        gles11::TexCoordPointer(2, gles11::FLOAT, 0, UVS.as_ptr().cast());
        gles11::DrawArrays(gles11::TRIANGLE_STRIP, 0, 4);

        // Restore all state in reverse order.
        gles11::TexEnvi(
            gles11::TEXTURE_ENV,
            gles11::TEXTURE_ENV_MODE,
            old_tex_env_mode,
        );
        gles11::BindBuffer(gles11::ARRAY_BUFFER, old_va_binding as GLuint);
        gles11::VertexPointer(
            old_va_size,
            old_va_type as GLenum,
            old_va_stride as GLsizei,
            old_va_ptr as *const GLvoid,
        );
        gles11::BindBuffer(gles11::ARRAY_BUFFER, old_tc_binding as GLuint);
        gles11::TexCoordPointer(
            old_tc_size,
            old_tc_type as GLenum,
            old_tc_stride as GLsizei,
            old_tc_ptr as *const GLvoid,
        );
        gles11::BindBuffer(gles11::ARRAY_BUFFER, old_array_buffer as GLuint);
        gles11::Viewport(
            old_viewport[0],
            old_viewport[1],
            old_viewport[2] as GLsizei,
            old_viewport[3] as GLsizei,
        );
        gles11::Color4f(old_color[0], old_color[1], old_color[2], old_color[3]);
        gles11::MatrixMode(gles11::MODELVIEW);
        gles11::LoadMatrixf(old_modelview.as_ptr());
        gles11::MatrixMode(gles11::PROJECTION);
        gles11::LoadMatrixf(old_projection.as_ptr());
        gles11::MatrixMode(gles11::TEXTURE);
        gles11::LoadMatrixf(old_texture.as_ptr());
        gles11::MatrixMode(old_matrix_mode as GLenum);
        gles11::ColorMask(
            old_color_mask[0],
            old_color_mask[1],
            old_color_mask[2],
            old_color_mask[3],
        );
        for (&was_on, info) in old_arrays.iter().zip(super::gles1_on_gl2::ARRAYS.iter()) {
            if was_on == gles11::TRUE {
                gles11::EnableClientState(info.name);
            } else {
                gles11::DisableClientState(info.name);
            }
        }
        for (&was_on, &cap) in old_caps
            .iter()
            .zip(super::gles1_on_gl2::CAPABILITIES.iter())
        {
            if was_on == gles11::TRUE {
                gles11::Enable(cap);
            } else {
                gles11::Disable(cap);
            }
        }
        gles11::BindTexture(gles11::TEXTURE_2D, old_tex_2d as GLuint);
        for (i, &was_on) in old_extra_tex2d.iter().take(extra_units).enumerate() {
            if was_on == gles11::TRUE {
                gles11::ActiveTexture(gles11::TEXTURE0 + (i as GLenum) + 1);
                gles11::Enable(gles11::TEXTURE_2D);
            }
        }
        gles11::ActiveTexture(old_active_tex as GLenum);
        gles11::ClientActiveTexture(old_client_active_tex as GLenum);
        gles11::BindFramebufferOES(gles11::FRAMEBUFFER_OES, old_fbo as GLuint);
    }
    unsafe fn DeleteRenderbuffersOES(&mut self, n: GLsizei, renderbuffers: *const GLuint) {
        if n > 0 && !renderbuffers.is_null() {
            let slice = std::slice::from_raw_parts(renderbuffers, n as usize);
            for &rb in slice {
                self.renderbuffers.storage.remove(&rb);
                if self.renderbuffers.bound == rb {
                    self.renderbuffers.bound = 0;
                }
            }
        }
        gles11::DeleteRenderbuffersOES(n, renderbuffers)
    }
    unsafe fn GenerateMipmapOES(&mut self, target: GLenum) {
        gles11::GenerateMipmapOES(target)
    }

    // Non-OES aliases for OES_framebuffer_object functions.
    unsafe fn GenFramebuffers(&mut self, n: GLsizei, framebuffers: *mut GLuint) {
        self.GenFramebuffersOES(n, framebuffers)
    }
    unsafe fn GenRenderbuffers(&mut self, n: GLsizei, renderbuffers: *mut GLuint) {
        self.GenRenderbuffersOES(n, renderbuffers)
    }
    unsafe fn IsFramebuffer(&mut self, framebuffer: GLuint) -> GLboolean {
        self.IsFramebufferOES(framebuffer)
    }
    unsafe fn IsRenderbuffer(&mut self, renderbuffer: GLuint) -> GLboolean {
        self.IsRenderbufferOES(renderbuffer)
    }
    unsafe fn BindFramebuffer(&mut self, target: GLenum, framebuffer: GLuint) {
        self.BindFramebufferOES(target, framebuffer)
    }
    unsafe fn BindRenderbuffer(&mut self, target: GLenum, renderbuffer: GLuint) {
        self.BindRenderbufferOES(target, renderbuffer)
    }
    unsafe fn RenderbufferStorage(
        &mut self,
        target: GLenum,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
    ) {
        self.RenderbufferStorageOES(target, internalformat, width, height)
    }
    unsafe fn FramebufferRenderbuffer(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        renderbuffertarget: GLenum,
        renderbuffer: GLuint,
    ) {
        self.FramebufferRenderbufferOES(target, attachment, renderbuffertarget, renderbuffer)
    }
    unsafe fn FramebufferTexture2D(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        textarget: GLenum,
        texture: GLuint,
        level: i32,
    ) {
        self.FramebufferTexture2DOES(target, attachment, textarget, texture, level)
    }
    unsafe fn CheckFramebufferStatus(&mut self, target: GLenum) -> GLenum {
        self.CheckFramebufferStatusOES(target)
    }
    unsafe fn DeleteFramebuffers(&mut self, n: GLsizei, framebuffers: *const GLuint) {
        self.DeleteFramebuffersOES(n, framebuffers)
    }
    unsafe fn DeleteRenderbuffers(&mut self, n: GLsizei, renderbuffers: *const GLuint) {
        self.DeleteRenderbuffersOES(n, renderbuffers)
    }
    unsafe fn GenerateMipmap(&mut self, target: GLenum) {
        self.GenerateMipmapOES(target)
    }
    unsafe fn GetFramebufferAttachmentParameteriv(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        self.GetFramebufferAttachmentParameterivOES(target, attachment, pname, params)
    }
    unsafe fn GetRenderbufferParameteriv(
        &mut self,
        target: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        self.GetRenderbufferParameterivOES(target, pname, params)
    }
    unsafe fn GetBufferParameteriv(&mut self, target: GLenum, pname: GLenum, params: *mut GLint) {
        gles11::GetBufferParameteriv(target, pname, params)
    }
    unsafe fn MapBufferOES(&mut self, target: GLenum, access: GLenum) -> *mut GLvoid {
        gles11::MapBufferOES(target, access)
    }
    unsafe fn UnmapBufferOES(&mut self, target: GLenum) -> GLboolean {
        gles11::UnmapBufferOES(target)
    }

    // ===== OpenGL ES 2.0 shader-pipeline entry points =====
    //
    // None of these exist on a strict ES 1.1 driver. The ES 2.0 / ES 1.1
    // specifications agree that an implementation must report
    // `GL_INVALID_OPERATION` for "operation not supported by this profile",
    // so we route every entry point to [`record_es2_unsupported`] which:
    //   1. flags `GL_INVALID_OPERATION` in the synthetic error queue (read by
    //      our `GetError` override above), and
    //   2. logs a one-shot warning that the guest app is mixing ES 1.1 and
    //      ES 2.0 calls.
    // Methods with non-`()` return types pick the standard "failure" sentinel
    // value defined by the ES 2.0 spec: `0` for object names
    // (`glCreateShader`, `glCreateProgram`), `-1` for locations
    // (`glGetUniformLocation`, `glGetAttribLocation`), `GL_FALSE` for
    // boolean queries (`glIsShader`, `glIsProgram`).
    unsafe fn CreateShader(&mut self, _type_: GLenum) -> GLuint {
        self.record_es2_unsupported("CreateShader");
        0
    }
    unsafe fn DeleteShader(&mut self, _shader: GLuint) {
        self.record_es2_unsupported("DeleteShader");
    }
    unsafe fn ShaderSource(
        &mut self,
        _shader: GLuint,
        _count: GLsizei,
        _string: *const *const GLchar,
        _length: *const GLint,
    ) {
        self.record_es2_unsupported("ShaderSource");
    }
    unsafe fn CompileShader(&mut self, _shader: GLuint) {
        self.record_es2_unsupported("CompileShader");
    }
    unsafe fn GetShaderiv(&mut self, _shader: GLuint, _pname: GLenum, _params: *mut GLint) {
        self.record_es2_unsupported("GetShaderiv");
    }
    unsafe fn GetShaderInfoLog(
        &mut self,
        _shader: GLuint,
        _maxLength: GLsizei,
        _length: *mut GLsizei,
        _infoLog: *mut GLchar,
    ) {
        self.record_es2_unsupported("GetShaderInfoLog");
    }
    unsafe fn IsShader(&mut self, _shader: GLuint) -> GLboolean {
        self.record_es2_unsupported("IsShader");
        gles11::FALSE
    }
    unsafe fn CreateProgram(&mut self) -> GLuint {
        self.record_es2_unsupported("CreateProgram");
        0
    }
    unsafe fn DeleteProgram(&mut self, _program: GLuint) {
        self.record_es2_unsupported("DeleteProgram");
    }
    unsafe fn AttachShader(&mut self, _program: GLuint, _shader: GLuint) {
        self.record_es2_unsupported("AttachShader");
    }
    unsafe fn DetachShader(&mut self, _program: GLuint, _shader: GLuint) {
        self.record_es2_unsupported("DetachShader");
    }
    unsafe fn LinkProgram(&mut self, _program: GLuint) {
        self.record_es2_unsupported("LinkProgram");
    }
    unsafe fn UseProgram(&mut self, _program: GLuint) {
        self.record_es2_unsupported("UseProgram");
    }
    unsafe fn GetProgramiv(&mut self, _program: GLuint, _pname: GLenum, _params: *mut GLint) {
        self.record_es2_unsupported("GetProgramiv");
    }
    unsafe fn GetProgramInfoLog(
        &mut self,
        _program: GLuint,
        _maxLength: GLsizei,
        _length: *mut GLsizei,
        _infoLog: *mut GLchar,
    ) {
        self.record_es2_unsupported("GetProgramInfoLog");
    }
    unsafe fn IsProgram(&mut self, _program: GLuint) -> GLboolean {
        self.record_es2_unsupported("IsProgram");
        gles11::FALSE
    }
    unsafe fn ValidateProgram(&mut self, _program: GLuint) {
        self.record_es2_unsupported("ValidateProgram");
    }
    unsafe fn BindAttribLocation(
        &mut self,
        _program: GLuint,
        _index: GLuint,
        _name: *const GLchar,
    ) {
        self.record_es2_unsupported("BindAttribLocation");
    }
    unsafe fn GetAttribLocation(&mut self, _program: GLuint, _name: *const GLchar) -> GLint {
        self.record_es2_unsupported("GetAttribLocation");
        -1
    }
    unsafe fn GetUniformLocation(&mut self, _program: GLuint, _name: *const GLchar) -> GLint {
        self.record_es2_unsupported("GetUniformLocation");
        -1
    }
    unsafe fn GetActiveAttrib(
        &mut self,
        _program: GLuint,
        _index: GLuint,
        _bufSize: GLsizei,
        _length: *mut GLsizei,
        _size: *mut GLint,
        _type_: *mut GLenum,
        _name: *mut GLchar,
    ) {
        self.record_es2_unsupported("GetActiveAttrib");
    }
    unsafe fn GetActiveUniform(
        &mut self,
        _program: GLuint,
        _index: GLuint,
        _bufSize: GLsizei,
        _length: *mut GLsizei,
        _size: *mut GLint,
        _type_: *mut GLenum,
        _name: *mut GLchar,
    ) {
        self.record_es2_unsupported("GetActiveUniform");
    }
    unsafe fn EnableVertexAttribArray(&mut self, _index: GLuint) {
        self.record_es2_unsupported("EnableVertexAttribArray");
    }
    unsafe fn DisableVertexAttribArray(&mut self, _index: GLuint) {
        self.record_es2_unsupported("DisableVertexAttribArray");
    }
    unsafe fn VertexAttribPointer(
        &mut self,
        _index: GLuint,
        _size: GLint,
        _type_: GLenum,
        _normalized: GLboolean,
        _stride: GLsizei,
        _pointer: *const GLvoid,
    ) {
        self.record_es2_unsupported("VertexAttribPointer");
    }
    unsafe fn VertexAttrib1f(&mut self, _index: GLuint, _x: GLfloat) {
        self.record_es2_unsupported("VertexAttrib1f");
    }
    unsafe fn VertexAttrib2f(&mut self, _index: GLuint, _x: GLfloat, _y: GLfloat) {
        self.record_es2_unsupported("VertexAttrib2f");
    }
    unsafe fn VertexAttrib3f(&mut self, _index: GLuint, _x: GLfloat, _y: GLfloat, _z: GLfloat) {
        self.record_es2_unsupported("VertexAttrib3f");
    }
    unsafe fn VertexAttrib4f(
        &mut self,
        _index: GLuint,
        _x: GLfloat,
        _y: GLfloat,
        _z: GLfloat,
        _w: GLfloat,
    ) {
        self.record_es2_unsupported("VertexAttrib4f");
    }
    unsafe fn VertexAttrib1fv(&mut self, _index: GLuint, _v: *const GLfloat) {
        self.record_es2_unsupported("VertexAttrib1fv");
    }
    unsafe fn VertexAttrib2fv(&mut self, _index: GLuint, _v: *const GLfloat) {
        self.record_es2_unsupported("VertexAttrib2fv");
    }
    unsafe fn VertexAttrib3fv(&mut self, _index: GLuint, _v: *const GLfloat) {
        self.record_es2_unsupported("VertexAttrib3fv");
    }
    unsafe fn VertexAttrib4fv(&mut self, _index: GLuint, _v: *const GLfloat) {
        self.record_es2_unsupported("VertexAttrib4fv");
    }
    unsafe fn Uniform1f(&mut self, _location: GLint, _v0: GLfloat) {
        self.record_es2_unsupported("Uniform1f");
    }
    unsafe fn Uniform2f(&mut self, _location: GLint, _v0: GLfloat, _v1: GLfloat) {
        self.record_es2_unsupported("Uniform2f");
    }
    unsafe fn Uniform3f(&mut self, _location: GLint, _v0: GLfloat, _v1: GLfloat, _v2: GLfloat) {
        self.record_es2_unsupported("Uniform3f");
    }
    unsafe fn Uniform4f(
        &mut self,
        _location: GLint,
        _v0: GLfloat,
        _v1: GLfloat,
        _v2: GLfloat,
        _v3: GLfloat,
    ) {
        self.record_es2_unsupported("Uniform4f");
    }
    unsafe fn Uniform1i(&mut self, _location: GLint, _v0: GLint) {
        self.record_es2_unsupported("Uniform1i");
    }
    unsafe fn Uniform2i(&mut self, _location: GLint, _v0: GLint, _v1: GLint) {
        self.record_es2_unsupported("Uniform2i");
    }
    unsafe fn Uniform3i(&mut self, _location: GLint, _v0: GLint, _v1: GLint, _v2: GLint) {
        self.record_es2_unsupported("Uniform3i");
    }
    unsafe fn Uniform4i(
        &mut self,
        _location: GLint,
        _v0: GLint,
        _v1: GLint,
        _v2: GLint,
        _v3: GLint,
    ) {
        self.record_es2_unsupported("Uniform4i");
    }
    unsafe fn Uniform1fv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLfloat) {
        self.record_es2_unsupported("Uniform1fv");
    }
    unsafe fn Uniform2fv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLfloat) {
        self.record_es2_unsupported("Uniform2fv");
    }
    unsafe fn Uniform3fv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLfloat) {
        self.record_es2_unsupported("Uniform3fv");
    }
    unsafe fn Uniform4fv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLfloat) {
        self.record_es2_unsupported("Uniform4fv");
    }
    unsafe fn Uniform1iv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLint) {
        self.record_es2_unsupported("Uniform1iv");
    }
    unsafe fn Uniform2iv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLint) {
        self.record_es2_unsupported("Uniform2iv");
    }
    unsafe fn Uniform3iv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLint) {
        self.record_es2_unsupported("Uniform3iv");
    }
    unsafe fn Uniform4iv(&mut self, _location: GLint, _count: GLsizei, _value: *const GLint) {
        self.record_es2_unsupported("Uniform4iv");
    }
    unsafe fn UniformMatrix2fv(
        &mut self,
        _location: GLint,
        _count: GLsizei,
        _transpose: GLboolean,
        _value: *const GLfloat,
    ) {
        self.record_es2_unsupported("UniformMatrix2fv");
    }
    unsafe fn UniformMatrix3fv(
        &mut self,
        _location: GLint,
        _count: GLsizei,
        _transpose: GLboolean,
        _value: *const GLfloat,
    ) {
        self.record_es2_unsupported("UniformMatrix3fv");
    }
    unsafe fn UniformMatrix4fv(
        &mut self,
        _location: GLint,
        _count: GLsizei,
        _transpose: GLboolean,
        _value: *const GLfloat,
    ) {
        self.record_es2_unsupported("UniformMatrix4fv");
    }
    unsafe fn BlendColor(&mut self, _r: GLclampf, _g: GLclampf, _b: GLclampf, _a: GLclampf) {
        self.record_es2_unsupported("BlendColor");
    }
    unsafe fn BlendEquation(&mut self, _mode: GLenum) {
        self.record_es2_unsupported("BlendEquation");
    }
    unsafe fn BlendEquationSeparate(&mut self, _modeRGB: GLenum, _modeAlpha: GLenum) {
        self.record_es2_unsupported("BlendEquationSeparate");
    }
    unsafe fn BlendFuncSeparate(
        &mut self,
        _srcRGB: GLenum,
        _dstRGB: GLenum,
        _srcAlpha: GLenum,
        _dstAlpha: GLenum,
    ) {
        self.record_es2_unsupported("BlendFuncSeparate");
    }
    unsafe fn StencilFuncSeparate(
        &mut self,
        _face: GLenum,
        _func: GLenum,
        _ref_: GLint,
        _mask: GLuint,
    ) {
        self.record_es2_unsupported("StencilFuncSeparate");
    }
    unsafe fn StencilOpSeparate(
        &mut self,
        _face: GLenum,
        _sfail: GLenum,
        _dpfail: GLenum,
        _dppass: GLenum,
    ) {
        self.record_es2_unsupported("StencilOpSeparate");
    }
    unsafe fn StencilMaskSeparate(&mut self, _face: GLenum, _mask: GLuint) {
        self.record_es2_unsupported("StencilMaskSeparate");
    }
    unsafe fn GetVertexAttribiv(&mut self, _index: GLuint, _pname: GLenum, _params: *mut GLint) {
        self.record_es2_unsupported("GetVertexAttribiv");
    }
    unsafe fn GetVertexAttribfv(&mut self, _index: GLuint, _pname: GLenum, _params: *mut GLfloat) {
        self.record_es2_unsupported("GetVertexAttribfv");
    }
    unsafe fn GetVertexAttribPointerv(
        &mut self,
        _index: GLuint,
        _pname: GLenum,
        _pointer: *mut *mut GLvoid,
    ) {
        self.record_es2_unsupported("GetVertexAttribPointerv");
    }
    unsafe fn GetUniformiv(&mut self, _program: GLuint, _location: GLint, _params: *mut GLint) {
        self.record_es2_unsupported("GetUniformiv");
    }
    unsafe fn GetUniformfv(&mut self, _program: GLuint, _location: GLint, _params: *mut GLfloat) {
        self.record_es2_unsupported("GetUniformfv");
    }
    unsafe fn GetAttachedShaders(
        &mut self,
        _program: GLuint,
        _maxCount: GLsizei,
        _count: *mut GLsizei,
        _shaders: *mut GLuint,
    ) {
        self.record_es2_unsupported("GetAttachedShaders");
    }
    unsafe fn GetShaderSource(
        &mut self,
        _shader: GLuint,
        _bufSize: GLsizei,
        _length: *mut GLsizei,
        _source: *mut GLchar,
    ) {
        self.record_es2_unsupported("GetShaderSource");
    }
    unsafe fn GetShaderPrecisionFormat(
        &mut self,
        _shadertype: GLenum,
        _precisiontype: GLenum,
        _range: *mut GLint,
        _precision: *mut GLint,
    ) {
        self.record_es2_unsupported("GetShaderPrecisionFormat");
    }
    unsafe fn ShaderBinary(
        &mut self,
        _count: GLsizei,
        _shaders: *const GLuint,
        _binaryformat: GLenum,
        _binary: *const GLvoid,
        _length: GLsizei,
    ) {
        self.record_es2_unsupported("ShaderBinary");
    }
    // `glReleaseShaderCompiler` is a hint, not a stateful operation; the
    // default `unsafe fn ReleaseShaderCompiler` in `gles_generic` already
    // returns `()` cleanly so we don't need to override it.
}

impl GLES1Native<'_> {
    #[allow(clippy::too_many_arguments)]
    unsafe fn tex_image_2d_inner(
        &mut self,
        target: GLenum,
        level: GLint,
        mut internalformat: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        format: GLenum,
        type_: GLenum,
        pixels: *const GLvoid,
    ) {
        if format == gles11::BGRA_EXT {
            internalformat = gles11::BGRA_EXT as GLint
        }
        // Strict ES 1.1 drivers (ANGLE's GLES1 front-end, Adreno's native ES
        // 1.1) reject non-power-of-two uploads unless the texture samples
        // with CLAMP_TO_EDGE and a non-mipmap filter: the upload fails with
        // GL_INVALID_ENUM and every draw sampling the texture shows garbage
        // / black. Guest UI surfaces are typically NPOT (320x480 video
        // planes, 640x1136 compositor framebuffers), and guests routinely
        // leave GL_REPEAT as the wrap mode. Force CLAMP_TO_EDGE on the
        // current binding for NPOT uploads; wrap is per-texture-object
        // state, so other textures are unaffected.
        if level == 0
            && fix_texture_min_filter_enabled()
            && !(width > 0 && width & (width - 1) == 0 && height > 0 && height & (height - 1) == 0)
        {
            gles11::TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_WRAP_S,
                gles11::CLAMP_TO_EDGE as _,
            );
            gles11::TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_WRAP_T,
                gles11::CLAMP_TO_EDGE as _,
            );
        }
        gles11::TexImage2D(
            target,
            level,
            internalformat,
            width,
            height,
            border,
            format,
            type_,
            pixels,
        )
    }
    unsafe fn fix_mipmap_min_filter(&mut self, target: GLenum) {
        let p_target = if (0x8515..=0x851A).contains(&target) {
            0x8513
        } else {
            target
        };
        let mut min_filter: GLint = 0;
        gles11::GetTexParameteriv(p_target, gles11::TEXTURE_MIN_FILTER, &mut min_filter);
        // 0x2700 NEAREST_MIPMAP_NEAREST, 0x2701 LINEAR_MIPMAP_NEAREST,
        // 0x2702 NEAREST_MIPMAP_LINEAR, 0x2703 LINEAR_MIPMAP_LINEAR
        let replacement: GLint = match min_filter {
            0x2700 | 0x2702 => gles11::NEAREST as GLint,
            0x2701 | 0x2703 => gles11::LINEAR as GLint,
            _ => return,
        };
        gles11::TexParameteri(p_target, gles11::TEXTURE_MIN_FILTER, replacement as _);
        log_dbg!(
            "GLES1Native: mipmapped TEXTURE_MIN_FILTER {min_filter:#x} on a \
             non-power-of-two level-0 texture replaced with {replacement:#x} \
             [incomplete-texture workaround for strict drivers]"
        );
    }
    #[allow(clippy::too_many_arguments)]
    unsafe fn compressed_tex_image_2d_inner(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        image_size: GLsizei,
        data: *const GLvoid,
    ) {
        // POSIX-style guard: a NULL data pointer with image_size==0 is
        // technically allowed by the spec for some texture-storage queries,
        // but in practice no iPhone OS app does this — it'd just be a guest
        // bug. Drop the call on the floor instead of dereferencing the
        // pointer.
        if data.is_null() && image_size > 0 {
            log!(
                "Warning: GLES1Native::CompressedTexImage2D: NULL data with \
                 non-zero image_size {image_size} (target={target:#x}, \
                 level={level}, format={internalformat:#x}, {width}x{height}); \
                 dropping upload."
            );
            return;
        }

        if width <= 0 || height <= 0 {
            gles11::CompressedTexImage2D(
                target,
                level,
                internalformat,
                width,
                height,
                border,
                image_size,
                data,
            );
            return;
        }

        // Slice the guest payload exactly once. Even when the host driver
        // advertises PVRTC natively, we need a `&[u8]` for the paletted /
        // decode fallbacks below.
        let payload: &[u8] = if image_size > 0 {
            std::slice::from_raw_parts(data.cast::<u8>(), image_size as usize)
        } else {
            &[]
        };

        // PowerVR-class drivers (Apple's iPhone OS, plus desktop GL via the
        // Mesa PowerVR backend) support `GL_IMG_texture_compression_pvrtc`
        // natively, in which case the most efficient thing to do is to hand
        // the compressed payload straight to the driver. ARM Mali, Qualcomm
        // Adreno's ES 1.1 surface, the Mesa software rasteriser, etc. do
        // *not* advertise PVRTC, so we need to software-decode to RGBA
        // before uploading. The decision is based on the
        // `GL_EXTENSIONS` string queried at context creation; see
        // [`GLES1NativeContext::pvrtc_native`].
        if !self.pvrtc_native && !payload.is_empty() {
            if try_decode_pvrtc(
                self,
                target,
                level,
                internalformat,
                width,
                height,
                border,
                payload,
            ) {
                return;
            }
            // Apple-targeted apps also sometimes ship
            // `GL_OES_compressed_paletted_texture` data. Mali / Adreno ES 1.1
            // surfaces likewise don't advertise that extension, so a
            // straight passthrough would silently fail with
            // `GL_INVALID_ENUM`. Software-decode paletted textures to
            // uncompressed RGBA/RGB and upload via glTexImage2D.
            if let Some(PalettedTextureFormat {
                index_is_nibble,
                palette_entry_format,
                palette_entry_type,
            }) = PalettedTextureFormat::get_info(internalformat)
            {
                let palette_entry_size = match palette_entry_type {
                    gles11::UNSIGNED_BYTE => match palette_entry_format {
                        gles11::RGB => 3,
                        gles11::RGBA => 4,
                        _ => unreachable!(),
                    },
                    gles11::UNSIGNED_SHORT_5_6_5
                    | gles11::UNSIGNED_SHORT_4_4_4_4
                    | gles11::UNSIGNED_SHORT_5_5_5_1 => 2,
                    _ => unreachable!(),
                };
                let palette_entry_count: usize = if index_is_nibble { 16 } else { 256 };
                let palette_size = palette_entry_size * palette_entry_count;

                let Some(index_count) = (usize::try_from(width).ok()).and_then(|width| {
                    usize::try_from(height)
                        .ok()
                        .and_then(|height| width.checked_mul(height))
                }) else {
                    log!(
                        "Warning: GLES1Native::CompressedTexImage2D: invalid paletted texture dimensions {width}x{height}; skipping upload."
                    );
                    return;
                };
                let (index_word_size, index_word_count) = if index_is_nibble {
                    (1, index_count.div_ceil(2))
                } else {
                    (4, index_count.div_ceil(4))
                };
                let indices_size = index_word_size * index_word_count;

                let expected_size = palette_size + indices_size;
                if payload.len() < palette_size {
                    log!(
                        "Warning: GLES1Native::CompressedTexImage2D: paletted \
                         format {internalformat:#x} payload too small: got {} \
                         bytes, expected at least {expected_size} for \
                         {width}x{height}; skipping upload.",
                        payload.len()
                    );
                    return;
                }

                let payload = pad_paletted_data(payload, expected_size);
                let (palette, indices) = payload.split_at(palette_size);

                let mut decoded = Vec::<u8>::with_capacity(palette_entry_size * index_count);
                for i in 0..index_count {
                    let index = if index_is_nibble {
                        (indices[i / 2] >> ((1 - (i % 2)) * 4)) & 0xf
                    } else {
                        indices[i]
                    } as usize;
                    let start = index * palette_entry_size;
                    let palette_entry = &palette[start..start + palette_entry_size];
                    decoded.extend_from_slice(palette_entry);
                }

                log_dbg!(
                    "GLES1Native: software-decoded paletted texture \
                     {width}x{height} (format {internalformat:#x})"
                );

                GLES::TexImage2D(
                    self,
                    target,
                    level,
                    palette_entry_format as GLint,
                    width,
                    height,
                    border,
                    palette_entry_format,
                    palette_entry_type,
                    decoded.as_ptr() as *const _,
                );
                return;
            }
            // Unknown compressed format AND host driver doesn't advertise
            // PVRTC — passthrough would just produce GL_INVALID_ENUM. Log
            // once per (format) value so a misbehaving guest can't spam
            // the console.
            use std::sync::atomic::{AtomicBool, Ordering};
            static SEEN_UNKNOWN: AtomicBool = AtomicBool::new(false);
            if !SEEN_UNKNOWN.swap(true, Ordering::Relaxed) {
                log!(
                    "Warning: GLES1Native::CompressedTexImage2D: unknown \
                     compressed format {internalformat:#x} on a host that does \
                     not advertise PVRTC; passing through to driver but \
                     expecting GL_INVALID_ENUM. {width}x{height}, level {level}. \
                     [this log will only be shown once for unknown formats]"
                );
            }
        }

        // Either we're on a PVRTC-capable host (let the driver do its thing),
        // or we hit a non-PVRTC, non-paletted format on a non-PVRTC host
        // (let it fail loudly with GL_INVALID_ENUM, exactly like a real
        // device would).
        gles11::CompressedTexImage2D(
            target,
            level,
            internalformat,
            width,
            height,
            border,
            image_size,
            data,
        );
    }
}

impl<'gl_ctx> GLES1Native<'gl_ctx> {
    /// Helper used by every `OpenGL ES 2.0` shader-pipeline override above
    /// to flag a synthetic `GL_INVALID_OPERATION` and emit a one-shot
    /// warning describing the offending call.
    fn record_es2_unsupported(&self, fn_name: &'static str) {
        // The synthetic error must be queued on *every* call, because the
        // ES 2.0 spec requires `GL_INVALID_OPERATION` to be reported each
        // time one of these entry points is hit on an ES 1.1 context.
        self.pending_synthetic_error.set(gles11::INVALID_OPERATION);

        // The accompanying human-readable warning, however, must only be
        // emitted once per distinct entry point. Apps such as Cut the Rope
        // and Angry Birds poll `glGetVertexAttribiv` every frame, which
        // previously flooded the log with thousands of identical lines and
        // added measurable per-frame overhead. Deduplicate via a
        // process-global set keyed by the (`'static`) function name.
        use std::collections::HashSet;
        use std::sync::Mutex;
        use std::sync::OnceLock;
        static LOGGED: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
        let logged = LOGGED.get_or_init(|| Mutex::new(HashSet::new()));
        let is_new = logged.lock().unwrap().insert(fn_name);
        if is_new {
            log!(
                "{} (OpenGL ES 2.0) called on a native ES 1.1 context; \
                 reporting GL_INVALID_OPERATION via glGetError as required \
                 by spec. [this log will only be shown once per entry point]",
                fn_name
            );
        }
    }
}

#[cfg(all(test, target_os = "android", target_arch = "aarch64"))]
pub(crate) unsafe fn check_pixel_alignment() {
    let mut native = GLES1Native {
        arrays: &mut Default::default(),
        msaa: &mut Default::default(),
        renderbuffers: &mut Default::default(),
        _gl_lifetime: PhantomData,
        pending_synthetic_error: Default::default(),
        pvrtc_native: false,
        discard_ext: false,
    };
    let (mut t, mut f) = (0, 0);
    native.GenTextures(1, &mut t);
    native.BindTexture(gles11::TEXTURE_2D, t);
    native.GenFramebuffersOES(1, &mut f);
    native.BindFramebufferOES(0x8d40, f);
    native.PixelStorei(gles11::UNPACK_ALIGNMENT, 8);
    let mut bytes = [255u8, 0, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255];
    for sub in [false, true] {
        let expected = if sub {
            [255u8, 0, 255, 255]
        } else {
            [0, 255, 0, 255]
        };
        bytes[8..].copy_from_slice(&expected);
        if sub {
            native.TexSubImage2D(
                gles11::TEXTURE_2D,
                0,
                0,
                0,
                1,
                2,
                gles11::RGBA,
                gles11::UNSIGNED_BYTE,
                bytes.as_ptr().cast(),
            );
        } else {
            native.TexImage2D(
                gles11::TEXTURE_2D,
                0,
                gles11::RGBA as i32,
                1,
                2,
                0,
                gles11::RGBA,
                gles11::UNSIGNED_BYTE,
                bytes.as_ptr().cast(),
            );
            native.FramebufferTexture2DOES(0x8d40, 0x8ce0, gles11::TEXTURE_2D, t, 0);
        }
        assert_eq!(native.CheckFramebufferStatusOES(0x8d40), 0x8cd5);
        let mut pixel = [0u8; 4];
        native.ReadPixels(
            0,
            1,
            1,
            1,
            gles11::RGBA,
            gles11::UNSIGNED_BYTE,
            pixel.as_mut_ptr().cast(),
        );
        let mut alignment = 0;
        native.GetIntegerv(gles11::UNPACK_ALIGNMENT, &mut alignment);
        assert_eq!(native.GetError(), gles11::NO_ERROR);
        assert_eq!(alignment, 8);
        println!(
            "ES1 native align={alignment} subimage={sub} RGBA={pixel:?} expected={expected:?}"
        );
        assert_eq!(pixel, expected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framebuffer_probe_requires_names_and_complete_attachments() {
        #[derive(Default)]
        struct Driver {
            name: GLuint,
            status: GLenum,
            bound: GLuint,
            renderbuffer: GLuint,
            attachments: Vec<(GLenum, GLuint)>,
            deleted: Vec<GLuint>,
        }
        impl GLES for Driver {
            unsafe fn GenFramebuffersOES(&mut self, _: GLsizei, names: *mut GLuint) {
                *names = self.name;
            }
            unsafe fn GenRenderbuffersOES(&mut self, n: GLsizei, names: *mut GLuint) {
                assert_eq!(n, 2);
                names.copy_from_nonoverlapping([2, 3].as_ptr(), 2);
            }
            unsafe fn BindFramebufferOES(&mut self, _: GLenum, name: GLuint) {
                self.bound = name;
            }
            unsafe fn BindRenderbufferOES(&mut self, _: GLenum, name: GLuint) {
                self.renderbuffer = name;
            }
            unsafe fn RenderbufferStorageOES(
                &mut self,
                _: GLenum,
                _: GLenum,
                _: GLsizei,
                _: GLsizei,
            ) {
            }
            unsafe fn FramebufferRenderbufferOES(
                &mut self,
                _: GLenum,
                attachment: GLenum,
                _: GLenum,
                name: GLuint,
            ) {
                assert_eq!(self.bound, 1);
                assert_eq!(self.renderbuffer, name);
                self.attachments.push((attachment, name));
            }
            unsafe fn CheckFramebufferStatusOES(&mut self, _: GLenum) -> GLenum {
                assert_eq!(
                    self.attachments,
                    [
                        (gles11::COLOR_ATTACHMENT0_OES, 2),
                        (gles11::DEPTH_ATTACHMENT_OES, 3)
                    ]
                );
                self.status
            }
            unsafe fn DeleteFramebuffersOES(&mut self, _: GLsizei, names: *const GLuint) {
                self.deleted.push(*names);
            }
            unsafe fn DeleteRenderbuffersOES(&mut self, n: GLsizei, names: *const GLuint) {
                self.deleted
                    .extend_from_slice(std::slice::from_raw_parts(names, n as usize));
            }
            unsafe fn GetError(&mut self) -> GLenum {
                gles11::NO_ERROR
            }
        }
        for (name, status, ok) in [
            (0, gles11::FRAMEBUFFER_COMPLETE_OES, false),
            (
                1,
                gles11::FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT_OES,
                false,
            ),
            (1, gles11::FRAMEBUFFER_COMPLETE_OES, true),
        ] {
            let mut driver = Driver {
                name,
                status,
                ..Default::default()
            };
            assert_eq!(check_framebuffer_support(&mut driver).is_ok(), ok);
            assert_eq!((driver.bound, driver.renderbuffer), (0, 0));
            assert_eq!(driver.deleted, [name, 2, 3]);
        }
    }

    #[test]
    fn fogf_fog_mode_is_normalized_only_for_known_modes() {
        // Dead Rising and other iPhone OS games set modes with the
        // enum-valued float form, e.g. glFogf(GL_FOG_MODE, 0x2601 as float).
        assert_eq!(
            fog_mode_for_fogf(gles11::FOG_MODE, gles11::LINEAR as f32),
            Some(gles11::LINEAR as GLfixed)
        );
        assert_eq!(
            fog_mode_for_fogf(gles11::FOG_MODE, gles11::EXP as f32),
            Some(gles11::EXP as GLfixed)
        );
        assert_eq!(
            fog_mode_for_fogf(gles11::FOG_MODE, gles11::EXP2 as f32),
            Some(gles11::EXP2 as GLfixed)
        );
        // Other fog parameters (and non-mode call forms) stay untouched.
        assert_eq!(fog_mode_for_fogf(gles11::FOG_DENSITY, 1.0), None);
        assert_eq!(fog_mode_for_fogf(gles11::FOG_START, 3400.0), None);
        assert_eq!(fog_mode_for_fogf(gles11::FOG_END, 3600.0), None);
        // Invalid or non-finite mode values are still forwarded untouched.
        assert_eq!(fog_mode_for_fogf(gles11::FOG_MODE, 0.0), None);
        assert_eq!(fog_mode_for_fogf(gles11::FOG_MODE, f32::NAN), None);
    }

    #[test]
    fn renderbuffer_format_fallbacks_stay_within_attachment_class() {
        assert_eq!(
            renderbuffer_format_fallbacks(GL_DEPTH_COMPONENT16_OES),
            &[GL_DEPTH_COMPONENT24_OES, GL_DEPTH24_STENCIL8_OES]
        );
        assert_eq!(
            renderbuffer_format_fallbacks(GL_DEPTH_COMPONENT24_OES),
            &[GL_DEPTH_COMPONENT16_OES, GL_DEPTH24_STENCIL8_OES]
        );
        assert_eq!(
            renderbuffer_format_fallbacks(GL_RGBA8_OES),
            &[GL_RGBA4_OES, GL_RGB5_A1_OES, GL_RGB565_OES]
        );
        assert!(renderbuffer_format_fallbacks(0xDEAD).is_empty());
    }
}
