/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! EAGL.

use super::software_vao::VertexArrayState;
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::core_animation::ca_eagl_layer::{
    describe_layer_for_diagnostics, find_fullscreen_eagl_layer_with_overlays,
    get_pixels_vec_for_presenting, is_direct_presenting, note_direct_present, present_pixels,
};
use crate::frameworks::core_graphics::{CGFloat, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::foundation::NSUInteger;
use crate::gles::gles11_raw as gles11; // constants only
use crate::gles::gles11_raw::types::*;
use crate::gles::present::{present_frame, FpsCounter};
use crate::gles::{
    create_gles1_ctx, create_gles2_ctx, create_gles3_ctx, gles1_on_gl2, GLESContext, GLES,
};
use crate::mem::MutPtr;
use crate::objc::{
    id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
};
use crate::options::Options;
use crate::Environment;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

// These are used by the EAGLDrawable protocol implemented by CAEAGLayer.
// Since these have the ABI of constant symbols rather than literal constants,
// the values shouldn't matter, and haven't been checked against real iPhone OS.
pub const kEAGLDrawablePropertyColorFormat: &str = "ColorFormat";
pub const kEAGLDrawablePropertyRetainedBacking: &str = "RetainedBacking";
pub const kEAGLColorFormatRGBA8: &str = "RGBA8";
pub const kEAGLColorFormatRGB565: &str = "RGB565";
/// `kEAGLColorFormatSRGBA8` — sRGB 8888 EAGL color format, added in
/// iOS 7. Apps that supply this string in `drawableProperties` are
/// requesting a sRGB-encoded color renderbuffer (per
/// `EAGLDrawable.h`).
pub const kEAGLColorFormatSRGBA8: &str = "SRGBA8";

pub const CONSTANTS: ConstantExports = &[
    (
        "_kEAGLDrawablePropertyColorFormat",
        HostConstant::NSString(kEAGLDrawablePropertyColorFormat),
    ),
    (
        "_kEAGLDrawablePropertyRetainedBacking",
        HostConstant::NSString(kEAGLDrawablePropertyRetainedBacking),
    ),
    (
        "_kEAGLColorFormatRGBA8",
        HostConstant::NSString(kEAGLColorFormatRGBA8),
    ),
    (
        "_kEAGLColorFormatRGB565",
        HostConstant::NSString(kEAGLColorFormatRGB565),
    ),
    (
        "_kEAGLColorFormatSRGBA8",
        HostConstant::NSString(kEAGLColorFormatSRGBA8),
    ),
];

type EAGLRenderingAPI = u32;
const kEAGLRenderingAPIOpenGLES1: EAGLRenderingAPI = 1;
const kEAGLRenderingAPIOpenGLES2: EAGLRenderingAPI = 2;
const kEAGLRenderingAPIOpenGLES3: EAGLRenderingAPI = 3;

/// Whether OpenGL ES 3.0 contexts can be created. On macOS, they could only
/// be emulated with OpenGL 3.3's core profile, which lacks too much of OpenGL
/// ES (e.g. client-side vertex arrays) for games to work.
fn es3_is_supported() -> bool {
    !cfg!(target_os = "macos")
}

/// Resolve the EAGL rendering API the host should actually create a context
/// for. When `prefer_gles2_context` is set and the app requested ES 1.1, we
/// transparently upgrade to ES 2.0 so apps that ask for ES 1.1 but drive
/// rendering with shader entry points (`glUseProgram`, `glCreateShader`, …)
/// route through the real native ES 2.0 backend instead of falling through
/// to the GLES 1.1-only stubs in `gles_generic`.
fn effective_eagl_api(
    requested: EAGLRenderingAPI,
    prefer_gles2_context: bool,
    force_gles1_context: bool,
) -> EAGLRenderingAPI {
    // Hardcoded driver pin: POMEHLE_FORCE_EAGL_API forces the reported/
    // effective EAGL rendering API (1, 2 or 3) regardless of what the guest
    // app requested. This pins the GPU driver surface the app sees, mirroring
    // POMEHLE_FORCE_GLES1 on the context-creation side.
    if let Ok(forced) = std::env::var("POMEHLE_FORCE_EAGL_API") {
        let forced = forced.trim();
        if let Ok(v) = forced.parse::<EAGLRenderingAPI>() {
            if (1..=3).contains(&v) && v != requested {
                log!(
                    "EAGL: POMEHLE_FORCE_EAGL_API active, overriding requested API {} with {}",
                    requested,
                    v
                );
                return v;
            }
        }
    }
    if force_gles1_context && requested != kEAGLRenderingAPIOpenGLES1 {
        log!(
            "EAGL: --force-gles1-context active, downgrading initWithAPI:{} (kEAGLRenderingAPIOpenGLES{}) to kEAGLRenderingAPIOpenGLES1",
            requested,
            requested
        );
        return kEAGLRenderingAPIOpenGLES1;
    }
    if prefer_gles2_context && requested == kEAGLRenderingAPIOpenGLES1 {
        log!(
            "EAGL: --prefer-gles2-context active, upgrading initWithAPI:{} \
             (kEAGLRenderingAPIOpenGLES1) to kEAGLRenderingAPIOpenGLES2",
            requested
        );
        return kEAGLRenderingAPIOpenGLES2;
    }
    requested
}

/// Host-side mirror of a few pieces of guest-visible OpenGL ES state.
///
/// The guest wrappers in [super::gles_guest] used to ask the host driver
/// (`glGetIntegerv`, `glGetBooleanv`, `glGetFloatv`, each followed by a
/// `glGetError()` to swallow the errors strict drivers raise for those
/// queries) on *every* `gl*Pointer` and draw call, just to learn state that
/// only the guest itself can change. On mobile drivers and on ANGLE those
/// round-trips are far from free, and they add up to thousands of extra GL
/// calls per frame in draw-heavy games. Tracking the state here instead makes
/// them disappear.
///
/// Everything in here is per-context (bindings and fixed-function state are
/// context state, not sharegroup state) and is updated by the guest wrappers
/// that change it. Host-side code that touches this state on the app's
/// context (the presenter) always restores what it found, so the mirror stays
/// valid across presents.
/// Bidirectional mapping between texture names visible to the guest and the
/// names the host GLES driver actually allocated.
///
/// Real iPhone GPUs (and the GLES-on-GL2 layer) hand out small sequential
/// texture names, and many guest engines assume that (`glGenTextures` results
/// are kept in signed ints, used as positive ids or direct-indexed). Some
/// Android drivers (Huawei Maleoon) start returning names like 0xFFFFFF03
/// once the low range is exhausted; passing those through makes the guest
/// consider its own textures invalid, e.g. Dead Rising skips binding its UI
/// panel texture and draws untextured white quads. Remapping also keeps the
/// emulator's own host-side textures/framebuffers out of the guest's name
/// space. The table is shared by EAGLContexts in the same sharegroup, like
/// real GL texture names.
#[derive(Default)]
pub(super) struct TextureNameTable {
    guest_to_host: HashMap<GLuint, GLuint>,
    host_to_guest: HashMap<GLuint, GLuint>,
    next_guest: GLuint,
}
impl TextureNameTable {
    pub(super) fn new() -> Self {
        Self {
            guest_to_host: HashMap::new(),
            host_to_guest: HashMap::new(),
            next_guest: 1,
        }
    }
    /// Guest name 0 is always "no texture"; unknown names map to `None`.
    pub(super) fn guest_to_host(&self, guest: GLuint) -> Option<GLuint> {
        if guest == 0 {
            return Some(0);
        }
        self.guest_to_host.get(&guest).copied()
    }
    /// Host names that the guest never generated are not visible to it.
    pub(super) fn host_to_guest(&self, host: GLuint) -> GLuint {
        if host == 0 {
            return 0;
        }
        self.host_to_guest.get(&host).copied().unwrap_or(0)
    }
    pub(super) fn insert(&mut self, guest: GLuint, host: GLuint) {
        if guest == 0 || host == 0 {
            return;
        }
        if let Some(old_host) = self.guest_to_host.insert(guest, host) {
            self.host_to_guest.remove(&old_host);
        }
        if let Some(old_guest) = self.host_to_guest.insert(host, guest) {
            self.guest_to_host.remove(&old_guest);
        }
    }
    pub(super) fn remove_guest(&mut self, guest: GLuint) -> Option<GLuint> {
        let host = self.guest_to_host.remove(&guest)?;
        self.host_to_guest.remove(&host);
        Some(host)
    }
    pub(super) fn allocate_guest(&mut self) -> GLuint {
        loop {
            let guest = self.next_guest;
            self.next_guest = self.next_guest.wrapping_add(1).max(1);
            if guest != 0 && !self.guest_to_host.contains_key(&guest) {
                return guest;
            }
        }
    }
}

#[cfg(test)]
mod texture_name_table_tests {
    use super::TextureNameTable;

    #[test]
    fn guest_names_stay_small_when_host_names_have_the_high_bit_set() {
        let mut table = TextureNameTable::new();
        // Huawei Maleoon returns 0xFFFFFF03-style names once its low range is
        // exhausted; the guest must still only ever see 1, 2, 3, ...
        for (expected_guest, host) in [(1, 0xFFFF_FF03), (2, 0xFFFF_FF04), (3, 0xFFFF_FF05)] {
            let guest = table.allocate_guest();
            assert_eq!(guest, expected_guest);
            table.insert(guest, host);
            assert_eq!(table.guest_to_host(guest), Some(host));
            assert_eq!(table.host_to_guest(host), guest);
        }
    }

    #[test]
    fn zero_and_unknown_names_do_not_leak_host_objects() {
        let mut table = TextureNameTable::new();
        // 0 is always "no texture".
        assert_eq!(table.guest_to_host(0), Some(0));
        assert_eq!(table.host_to_guest(0), 0);
        // Names the guest never generated are not visible to it, even if they
        // match a host-side texture such as the presenter's.
        assert_eq!(table.guest_to_host(42), None);
        assert_eq!(table.host_to_guest(42), 0);
        // Deleting a guest name removes both directions, so a later host
        // query for that driver name can no longer resurrect it.
        let guest = table.allocate_guest();
        table.insert(guest, 0xFFFF_FF03);
        assert_eq!(table.remove_guest(guest), Some(0xFFFF_FF03));
        assert_eq!(table.guest_to_host(guest), None);
        assert_eq!(table.host_to_guest(0xFFFF_FF03), 0);
        assert_eq!(table.remove_guest(guest), None);
    }

    #[test]
    fn guest_names_are_not_reused_while_mapped() {
        let mut table = TextureNameTable::new();
        let first = table.allocate_guest();
        table.insert(first, 7);
        let second = table.allocate_guest();
        assert_ne!(first, second);
        table.insert(second, 8);
        // Even after deleting the second name, allocating again must not
        // return an id that is still mapped to another host texture.
        assert_eq!(table.remove_guest(second), Some(8));
        let third = table.allocate_guest();
        assert_ne!(third, first);
        assert_eq!(table.guest_to_host(first), Some(7));
        assert_eq!(table.host_to_guest(8), 0);
    }
}

pub(super) struct GLShadowState {
    /// Guest-visible <-> host texture name mapping (per sharegroup).
    pub(super) texture_names: Rc<RefCell<TextureNameTable>>,
    /// An explicit guest value (including 4) overrides the legacy ES1 tight-row default.
    pub(super) unpack_alignment_set: bool,
    /// `GL_ARRAY_BUFFER_BINDING`.
    pub(super) array_buffer: GLuint,
    /// `GL_ELEMENT_ARRAY_BUFFER_BINDING`. `None` means "unknown, ask the
    /// driver": the element array binding is part of vertex array object
    /// state, so it is invalidated whenever the guest switches VAOs.
    pub(super) element_array_buffer: Option<GLuint>,
    /// `glIsEnabled(GL_FOG)`.
    pub(super) fog_enabled: bool,
    /// `GL_FOG_START` / `GL_FOG_END`.
    pub(super) fog_start: f32,
    pub(super) fog_end: f32,
    /// Whether `glEnableVertexAttribArray` was ever called on this context.
    /// Draw-call guards for generic vertex attributes are skipped entirely
    /// for the (very common) fixed-function-only apps that never use them.
    pub(super) generic_attribs_used: bool,
    /// Programs for which the guest app explicitly bound attribute locations
    /// via `glBindAttribLocation` before linking. For these, `glLinkProgram`
    /// must not force-rebind canonical attribute names, because that would
    /// override the app's own vertex layout (e.g. Gameloft's Jet engine).
    pub(super) guest_bound_attribs: HashMap<GLuint, std::collections::HashSet<String>>,
    /// Dimensions and format for PVRTC levels expanded to RGBA storage.
    pub(super) pvrtc_texture_levels: HashMap<(GLenum, GLuint, GLint), (GLsizei, GLsizei, GLenum)>,
    /// PVRTC levels whose RGBA storage has not been materialized yet. Set by
    /// the `glTexStorage2D` PVRTC emulation (immutable storage is skipped when
    /// the host can't take the PVRTC internalformat) and cleared once the
    /// level is first allocated via `glTexImage2D`, so subsequent updates can
    /// use `glTexSubImage2D`.
    pub(super) pvrtc_unallocated_levels: HashSet<(GLenum, GLuint, GLint)>,
    pub(super) current_vertex_array: GLuint,
    pub(super) software_vertex_arrays: HashSet<GLuint>,
    pub(super) software_vao_element_array_buffers: HashMap<GLuint, GLuint>,
    pub(super) next_software_vertex_array: GLuint,
    /// Client active texture unit (`GL_CLIENT_ACTIVE_TEXTURE - GL_TEXTURE0`).
    pub(super) client_active_texture: usize,
    /// Client array state of the currently bound vertex array object. Only
    /// meaningful with the software VAO fallback, see [super::software_vao].
    pub(super) vertex_array_state: VertexArrayState,
    /// Client array state of the other (software) vertex array objects.
    pub(super) software_vao_states: HashMap<GLuint, VertexArrayState>,
}
impl Default for GLShadowState {
    fn default() -> Self {
        GLShadowState {
            texture_names: Rc::new(RefCell::new(TextureNameTable::new())),
            unpack_alignment_set: false,
            array_buffer: 0,
            element_array_buffer: Some(0),
            fog_enabled: false,
            // OpenGL ES 1.1 defaults.
            fog_start: 0.0,
            fog_end: 1.0,
            generic_attribs_used: false,
            guest_bound_attribs: HashMap::new(),
            pvrtc_texture_levels: HashMap::new(),
            pvrtc_unallocated_levels: HashSet::new(),
            current_vertex_array: 0,
            software_vertex_arrays: HashSet::new(),
            software_vao_element_array_buffers: HashMap::new(),
            next_software_vertex_array: 1,
            client_active_texture: 0,
            vertex_array_state: VertexArrayState::default(),
            software_vao_states: HashMap::new(),
        }
    }
}
impl GLShadowState {
    /// Forget everything that is stored in vertex array object state.
    pub(super) fn invalidate_vao_state(&mut self) {
        self.element_array_buffer = None;
    }
    /// Update the mirror after `glDeleteBuffers`: deleting a bound buffer
    /// resets the binding to zero.
    pub(super) fn on_buffers_deleted(&mut self, deleted: GLuint) {
        if deleted == 0 {
            return;
        }
        if self.array_buffer == deleted {
            self.array_buffer = 0;
        }
        if self.element_array_buffer == Some(deleted) {
            self.element_array_buffer = Some(0);
        }
        for buffer in self.software_vao_element_array_buffers.values_mut() {
            if *buffer == deleted {
                *buffer = 0;
            }
        }
    }
    pub(super) fn record_pvrtc_texture_level(
        &mut self,
        target: GLenum,
        texture: GLuint,
        level: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
    ) {
        self.pvrtc_texture_levels
            .insert((target, texture, level), (width, height, format));
    }
    pub(super) fn pvrtc_texture_level(
        &self,
        target: GLenum,
        texture: GLuint,
        level: GLint,
    ) -> Option<(GLsizei, GLsizei, GLenum)> {
        self.pvrtc_texture_levels
            .get(&(target, texture, level))
            .copied()
    }
    pub(super) fn forget_pvrtc_texture_level(
        &mut self,
        target: GLenum,
        texture: GLuint,
        level: GLint,
    ) {
        self.pvrtc_texture_levels.remove(&(target, texture, level));
        self.pvrtc_unallocated_levels
            .remove(&(target, texture, level));
    }
    pub(super) fn forget_pvrtc_texture(&mut self, texture: GLuint) {
        self.pvrtc_texture_levels.retain(|key, _| key.1 != texture);
        self.pvrtc_unallocated_levels.retain(|key| key.1 != texture);
    }
    /// Mark a PVRTC level as not yet materialized: its first upload must use
    /// `glTexImage2D` (which defines the level) instead of
    /// `glTexSubImage2D` (which requires the level to already exist).
    pub(super) fn record_pvrtc_unallocated_level(
        &mut self,
        target: GLenum,
        texture: GLuint,
        level: GLint,
    ) {
        self.pvrtc_unallocated_levels
            .insert((target, texture, level));
    }
    pub(super) fn pvrtc_level_unallocated(
        &self,
        target: GLenum,
        texture: GLuint,
        level: GLint,
    ) -> bool {
        self.pvrtc_unallocated_levels
            .contains(&(target, texture, level))
    }
    pub(super) fn mark_pvrtc_level_allocated(
        &mut self,
        target: GLenum,
        texture: GLuint,
        level: GLint,
    ) {
        self.pvrtc_unallocated_levels
            .remove(&(target, texture, level));
    }
    pub(super) fn record_element_array_buffer_binding(&mut self, buffer: GLuint) {
        self.element_array_buffer = Some(buffer);
        self.software_vao_element_array_buffers
            .insert(self.current_vertex_array, buffer);
    }
    /// Switch the software VAO binding to `array`. Returns the element array
    /// buffer to bind and, if the binding changed, the client array state the
    /// host context is in (the outgoing VAO's), which
    /// [super::software_vao::apply_vertex_array_state] must turn into
    /// [Self::vertex_array_state].
    pub(super) fn bind_software_vertex_array(
        &mut self,
        array: GLuint,
    ) -> (GLuint, Option<VertexArrayState>) {
        if array == self.current_vertex_array {
            return (self.bind_software_element_array_buffer(array), None);
        }
        let incoming = self.software_vao_states.remove(&array).unwrap_or_default();
        let outgoing = std::mem::replace(&mut self.vertex_array_state, incoming);
        self.software_vao_states
            .insert(self.current_vertex_array, outgoing.clone());
        (
            self.bind_software_element_array_buffer(array),
            Some(outgoing),
        )
    }
    fn bind_software_element_array_buffer(&mut self, array: GLuint) -> GLuint {
        if let Some(binding) = self.element_array_buffer {
            self.software_vao_element_array_buffers
                .insert(self.current_vertex_array, binding);
        }
        self.current_vertex_array = array;
        let binding = *self
            .software_vao_element_array_buffers
            .entry(array)
            .or_insert(0);
        self.element_array_buffer = Some(binding);
        binding
    }
    pub(super) fn generate_software_vertex_array(&mut self) -> GLuint {
        let mut name = self.next_software_vertex_array.max(1);
        while self.software_vertex_arrays.contains(&name) {
            name = name.wrapping_add(1).max(1);
        }
        self.next_software_vertex_array = name.wrapping_add(1).max(1);
        self.software_vertex_arrays.insert(name);
        self.software_vao_element_array_buffers
            .entry(name)
            .or_insert(0);
        name
    }
    pub(super) fn is_software_vertex_array(&self, array: GLuint) -> bool {
        array != 0 && self.software_vertex_arrays.contains(&array)
    }
    pub(super) fn delete_software_vertex_array(
        &mut self,
        array: GLuint,
    ) -> Option<(GLuint, Option<VertexArrayState>)> {
        if array == 0 || !self.software_vertex_arrays.remove(&array) {
            return None;
        }
        self.software_vao_element_array_buffers.remove(&array);
        if self.current_vertex_array == array {
            // Deleting the bound VAO reverts to the default one. Forget the
            // deleted VAO's element array binding before switching so that
            // it isn't saved under its name again.
            self.element_array_buffer = None;
            let (binding, outgoing) = self.bind_software_vertex_array(0);
            self.software_vao_states.remove(&array);
            Some((binding, outgoing))
        } else {
            self.software_vao_states.remove(&array);
            None
        }
    }
}

type MappedBuffer = (MutPtr<GLvoid>, Option<*mut GLvoid>, usize);

#[derive(Default)]
pub(super) struct EAGLContextHostObject {
    pub(super) gles_ctx: Option<Box<dyn GLESContext>>,
    /// Guest object addresses can be reused when a game session restarts.
    present_token: usize,
    /// See [GLShadowState].
    pub(super) shadow: GLShadowState,
    /// Which EAGL rendering API was requested. This influences how
    /// [super::gles_guest] dispatches calls and how the present-renderbuffer
    /// path saves and restores state.
    pub(super) api: EAGLRenderingAPI,
    /// The framebuffer that was bound when this context was created. On iOS,
    /// SDL2 draws the window through a framebuffer object of its own rather
    /// than framebuffer 0, so presenting has to target this one. Always 0 on
    /// other platforms.
    drawable_framebuffer: GLuint,
    /// Mapping of OpenGL ES renderbuffer names to `EAGLDrawable` instances
    /// (always `CAEAGLLayer*`). Retains the instance so it won't dangle.
    renderbuffer_drawable_bindings: Rc<RefCell<HashMap<GLuint, id>>>,
    fps_counter: Option<FpsCounter>,
    next_frame_due: Option<Instant>,
    /// Buffers the guest currently has mapped, keyed by target and buffer
    /// object name: `(guest mirror, driver mapping, size)`.
    ///
    /// The driver mapping is only set for `glMapBufferRange`, whose mapping is
    /// still open; `glMapBufferOES` keeps the data in the guest mirror alone
    /// and uploads it on unmap, so it never holds a driver pointer across a
    /// guest call (see `gles_guest::glMapBufferOES`).
    pub mapped_buffers: HashMap<(GLenum, GLuint), MappedBuffer>,
    /// Always [Some], except while it's in use (see `gles_guest`).
    pub matrix_palette: Option<Box<super::matrix_palette::State>>,
}
impl HostObject for EAGLContextHostObject {}

static NEXT_PRESENT_TOKEN: AtomicUsize = AtomicUsize::new(1);

/// Log the effective state of the `fix_texture_min_filter` option once,
/// the first time an EAGL context is created. This makes it easy to
/// diagnose "geometry rendering as flat black/white textures" reports
/// from a single log file: if the option is on we say so, if it's off
/// (e.g. because the user explicitly disabled it via
/// `--no-fix-texture-min-filter`) we say that too along with the
/// suggested switch to enable it. The log fires only once per process.
fn log_fix_min_filter_status(enabled: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SEEN: AtomicBool = AtomicBool::new(false);
    if SEEN.swap(true, Ordering::Relaxed) {
        return;
    }
    if enabled {
        log!(
            "fix_texture_min_filter: ON (after every level-0 texture upload, \
             GL_TEXTURE_MIN_FILTER will be forced to GL_LINEAR if the guest \
             never set it). This avoids flat-black/white-textured geometry on \
             strict drivers (Mali, Adreno) for iOS games that don't ship \
             mipmaps. Disable with --no-fix-texture-min-filter if a game \
             genuinely needs mipmap minification."
        );
    } else {
        log!(
            "fix_texture_min_filter: OFF. If textured geometry renders as \
             flat black or white shapes on this device, enable the fix-up \
             with --fix-texture-min-filter (or remove \
             --no-fix-texture-min-filter from your options)."
        );
    }
}

/// Identifies the sharegroup of an EAGLContext. Contexts in the same
/// sharegroup share their renderbuffer drawable bindings.
pub(super) fn sharegroup_key(host_obj: &EAGLContextHostObject) -> usize {
    Rc::as_ptr(&host_obj.renderbuffer_drawable_bindings) as *const () as usize
}

/// Sizes of the textures [present_renderbuffer] keeps between frames.
#[derive(Default, Copy, Clone)]
pub(super) struct PresentTextureSizes {
    frame: Option<(GLsizei, GLsizei)>,
    /// Host-only texture/framebuffer names owned by the presenter, allocated
    /// lazily through glGenTextures/glGenFramebuffersOES instead of fixed
    /// sentinel ids (which collided with driver-allocated guest names).
    frame_texture: GLuint,
    upscaled: Option<(GLsizei, GLsizei)>,
    upscaled_texture: GLuint,
    upscaled_framebuffer: GLuint,
    /// See [read_framebuffer] (0 if none yet).
    read_framebuffer: GLuint,
}

/// Zero-GPU-stall present branch counters for `--trace-fbo`: counts every
/// branch on every present (no sampling gaps) and emits at most once per 2s.
static P_TOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_SLOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_SUP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_NODRAW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_OVL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_SLOW_NB: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_SLOW_MAX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_DIR_CTX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_SLOW_CTX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_NODRAW_CTX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_NODRAW_RB: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_NOCTX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static P_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static P_LAST_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn present_probe_tick(env: &mut Environment) {
    use std::sync::atomic::Ordering::Relaxed;
    if !env.options.trace_fbo {
        return;
    }
    let start = P_START.get_or_init(Instant::now);
    let ms = start.elapsed().as_millis() as u64;
    let last = P_LAST_MS.load(Relaxed);
    if last != 0 && ms.wrapping_sub(last) < 2000 {
        return;
    }
    if P_LAST_MS
        .compare_exchange(last, ms, Relaxed, Relaxed)
        .is_err()
    {
        return;
    }
    let tree =
        crate::frameworks::core_animation::ca_eagl_layer::window_tree_summary_for_diagnostics(env);
    log!(
        "[present-summary] tot={} dir={} slow={} sup={} nodraw={} noctx={} ovl={} slow_nb={} slow_max={} dir_ctx={:#x} slow_ctx={:#x} nd_ctx={:#x} nd_rb={} |{}",
        P_TOT.load(Relaxed),
        P_DIR.load(Relaxed),
        P_SLOW.load(Relaxed),
        P_SUP.load(Relaxed),
        P_NODRAW.load(Relaxed),
        P_NOCTX.load(Relaxed),
        P_OVL.load(Relaxed),
        P_SLOW_NB.load(Relaxed),
        P_SLOW_MAX.load(Relaxed),
        P_DIR_CTX.load(Relaxed),
        P_SLOW_CTX.load(Relaxed),
        P_NODRAW_CTX.load(Relaxed),
        P_NODRAW_RB.load(Relaxed),
        tree
    );
}

/// Get the framebuffer object used for reading from the app's renderbuffers,
/// creating it if it doesn't exist (yet). It's kept rather than deleted after
/// use, because that's faster, and because deleting framebuffers crashes the
/// Android emulator's OpenGL ES 1.1 implementation. (Unlike the objects
/// below, it can't just be given a reserved name, as that emulator only
/// accepts names from glGenFramebuffersOES.)
unsafe fn read_framebuffer(gles: &mut dyn GLES, cached: &mut GLuint) -> GLuint {
    if *cached == 0 || gles.IsFramebufferOES(*cached) == 0 {
        gles.GenFramebuffersOES(1, cached);
    }
    *cached
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation EAGLContext: NSObject

+ (id)alloc {
    let host_object = Box::new(EAGLContextHostObject {
        gles_ctx: None,
        present_token: NEXT_PRESENT_TOKEN.fetch_add(1, Ordering::Relaxed),
        shadow: GLShadowState::default(),
        api: kEAGLRenderingAPIOpenGLES1,
        drawable_framebuffer: 0,
        renderbuffer_drawable_bindings: Rc::new(RefCell::new(HashMap::new())),
        fps_counter: None,
        next_frame_due: None,
        mapped_buffers: HashMap::new(),
        matrix_palette: Some(Default::default()),
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)currentContext {
    env.framework_state.opengles.current_ctx_for_thread(env.current_thread).unwrap_or(nil)
}
+ (bool)setCurrentContext:(id)context { // EAGLContext*
    log_dbg!(
        "[EAGL] setCurrentContext({:?}) on thread {} (previous {:?})",
        context,
        env.current_thread,
        env.framework_state
            .opengles
            .current_ctx_for_thread(env.current_thread)
    );
    retain(env, context);

    let current_ctx = env.framework_state.opengles.current_ctx_for_thread(env.current_thread);

    if let Some(old_ctx) = std::mem::take(current_ctx) {
        release(env, old_ctx);
    }

    // reborrow
    let current_ctx = env.framework_state.opengles.current_ctx_for_thread(env.current_thread);

    if context != nil {
        *current_ctx = Some(context);
    }

    true
}

- (id)initWithAPI:(EAGLRenderingAPI)api sharegroup:(id)group {
    log_dbg!(
        "[EAGL] initWithAPI:{} sharegroup:{:?} -> {:?} (thread {})",
        api,
        group,
        this,
        env.current_thread
    );
    if api == kEAGLRenderingAPIOpenGLES3 && !es3_is_supported() {
        // Apps fall back to OpenGL ES 2.0, like on devices without ES 3.0.
        log!("App requested EAGL initWithAPI:3, returning nil as OpenGL ES 3.0 isn't supported on this host");
        return nil;
    }
    if api != kEAGLRenderingAPIOpenGLES1
        && api != kEAGLRenderingAPIOpenGLES2
        && api != kEAGLRenderingAPIOpenGLES3
    {
        log!(
            "App requested EAGL initWithAPI:{} sharegroup:{:?}, returning nil as we only support APIs 1, 2 and 3",
            api,
            group
        );
        return nil;
    }

    if group == nil {
        return msg![env; this initWithAPI:api];
    }

    let window = env.window.as_mut().expect("OpenGL ES is not supported in headless mode");
    let prev_context = env.objc.borrow_mut::<EAGLContextHostObject>(group).gles_ctx.as_mut().unwrap();

    // This is sort of a hack - we set the "current" context, then immediately
    // drop it. Since we know all the code between here and creating the new
    // context, we know that there won't be any context switches, so it's fine
    // to do this.
    {
        let _prev_ctx = prev_context.make_current(window);
    }
    env.window.as_mut().unwrap().set_share_with_current_context(true);

    let effective_api = effective_eagl_api(
        api,
        env.options.prefer_gles2_context,
        env.options.force_gles1_context,
    );

    let mut gles_ins = match effective_api {
        kEAGLRenderingAPIOpenGLES3 => create_gles3_ctx(env),
        kEAGLRenderingAPIOpenGLES2 => create_gles2_ctx(env),
        _ => create_gles1_ctx(env),
    };

    let window = env.window.as_mut().expect("OpenGL ES is not supported in headless mode");
    let drawable_framebuffer = {
        #[allow(unused_mut)]
        let mut gles_ctx = gles_ins.make_current(window);
        log!("Driver info: {}", unsafe { gles_ctx.driver_description() });
        log_fix_min_filter_status(env.options.fix_texture_min_filter);
        #[allow(unused_mut)]
        let mut framebuffer: GLint = 0;
        #[cfg(target_os = "ios")]
        unsafe {
            gles_ctx.GetIntegerv(gles11::FRAMEBUFFER_BINDING_OES, &mut framebuffer);
        }
        framebuffer as GLuint
    };

    let host_object = env.objc.borrow_mut::<EAGLContextHostObject>(this);
    host_object.gles_ctx = Some(gles_ins);
    host_object.api = effective_api;
    host_object.drawable_framebuffer = drawable_framebuffer;

    env.window.as_mut().unwrap().set_share_with_current_context(false);

    env.objc.borrow_mut::<EAGLContextHostObject>(this).renderbuffer_drawable_bindings = env.objc.borrow::<EAGLContextHostObject>(group).renderbuffer_drawable_bindings.clone();
    let shared_texture_names = env
        .objc
        .borrow::<EAGLContextHostObject>(group)
        .shadow
        .texture_names
        .clone();
    env.objc
        .borrow_mut::<EAGLContextHostObject>(this)
        .shadow
        .texture_names = shared_texture_names;
    let buffers = env.objc.borrow::<EAGLContextHostObject>(group).matrix_palette.as_ref().unwrap().buffers.clone();
    env.objc.borrow_mut::<EAGLContextHostObject>(this).matrix_palette.as_mut().unwrap().buffers = buffers;
    this
}

- (id)initWithAPI:(EAGLRenderingAPI)api {
    if api == kEAGLRenderingAPIOpenGLES3 && !es3_is_supported() {
        // Apps fall back to OpenGL ES 2.0, like on devices without ES 3.0.
        log!("App requested EAGL initWithAPI:3, returning nil as OpenGL ES 3.0 isn't supported on this host");
        return nil;
    }
    if api != kEAGLRenderingAPIOpenGLES1
        && api != kEAGLRenderingAPIOpenGLES2
        && api != kEAGLRenderingAPIOpenGLES3
    {
        log!(
            "App requested EAGL initWithAPI:{}, returning nil as we only support APIs 1, 2 and 3",
            api
        );
        return nil;
    }

    let effective_api = effective_eagl_api(
        api,
        env.options.prefer_gles2_context,
        env.options.force_gles1_context,
    );

    let mut gles_ins = match effective_api {
        kEAGLRenderingAPIOpenGLES3 => create_gles3_ctx(env),
        kEAGLRenderingAPIOpenGLES2 => create_gles2_ctx(env),
        _ => create_gles1_ctx(env),
    };

    let window = env.window.as_mut().expect("OpenGL ES is not supported in headless mode");
    let drawable_framebuffer = {
        #[allow(unused_mut)]
        let mut gles_ctx = gles_ins.make_current(window);
        log!("Driver info: {}", unsafe { gles_ctx.driver_description() });
        log_fix_min_filter_status(env.options.fix_texture_min_filter);
        #[allow(unused_mut)]
        let mut framebuffer: GLint = 0;
        #[cfg(target_os = "ios")]
        unsafe {
            gles_ctx.GetIntegerv(gles11::FRAMEBUFFER_BINDING_OES, &mut framebuffer);
        }
        framebuffer as GLuint
    };

    let host_object = env.objc.borrow_mut::<EAGLContextHostObject>(this);
    host_object.gles_ctx = Some(gles_ins);
    host_object.api = effective_api;
    host_object.drawable_framebuffer = drawable_framebuffer;

    this
}

- (EAGLRenderingAPI)API {
    env.objc.borrow::<EAGLContextHostObject>(this).api
}

- (id)sharegroup {
    // We use object itself as the sharegroup.
    // Check initWithAPI:sharegroup: for more info
    this
}

- (())dealloc {
    env.framework_state.opengles.pending_errors.remove(&this);
    let host_obj = env.objc.borrow_mut::<EAGLContextHostObject>(this);
    for &(guest_buf, _host_buf, _size) in host_obj.mapped_buffers.values() {
        env.mem.free(guest_buf);
    }
    if Rc::strong_count(&host_obj.renderbuffer_drawable_bindings) == 1 {
        env.framework_state
            .opengles
            .present_texture_sizes
            .remove(&sharegroup_key(host_obj));
        let bindings = std::mem::take(&mut host_obj.renderbuffer_drawable_bindings);
        for (_renderbuffer, drawable) in bindings.take() {
            release(env, drawable);
        }
    }
    env.objc.dealloc_object(this, &mut env.mem);
}

- (bool)renderbufferStorage:(NSUInteger)target
               fromDrawable:(id)drawable { // EAGLDrawable (always CAEAGLayer*)
    log_dbg!("[EAGLContext renderbufferStorage:{:#x} fromDrawable:{:?}]", target, drawable);

    if target != gles11::RENDERBUFFER_OES {
        log!(
            "[EAGLContext renderbufferStorage:{:#x} fromDrawable:{:?}] invalid target; returning NO",
            target,
            drawable
        );
        return false;
    }

    // Apple's `EAGLContext` documentation for
    // `-renderbufferStorage:fromDrawable:` states that passing `nil` for the
    // drawable "deletes any earlier binding" of the currently bound
    // renderbuffer to a drawable and returns `YES`. PomeHLE used to
    // assert against this case (`drawable != nil`), which crashed apps
    // that legitimately unbind during teardown (e.g. Resident Evil 4 —
    // HyperHLE log #5 — calls `renderbufferStorage:fromDrawable:nil`
    // while tearing down its EAGL surface during a scene transition).
    //
    // Spec behaviour: look up the currently bound renderbuffer (via
    // `RENDERBUFFER_BINDING_OES`), drop its entry from the
    // (renderbuffer -> drawable) map, and release the retained drawable.
    // No new storage is allocated in this case.
    if drawable == nil {
        let Some(window) = env.window.as_mut() else {
            log_dbg!(
                "[EAGLContext renderbufferStorage:{:#x} fromDrawable:nil] ignored in headless mode",
                target
            );
            return true;
        };
        let current_renderbuffer = {
            let Some(mut gles) = super::sync_context(
                &mut env.framework_state.opengles,
                &mut env.objc,
                window,
                env.current_thread,
            ) else {
                // No current EAGL context: there can't be a meaningful
                // renderbuffer binding to remove. Apple-style soft failure.
                log!(
                    "[EAGLContext renderbufferStorage:{:#x} fromDrawable:nil] \
                     called with no current GL context for thread {}; \
                     treating as no-op.",
                    target,
                    env.current_thread
                );
                return true;
            };
            let mut renderbuffer: gles11::types::GLint = 0;
            unsafe {
                gles.GetIntegerv(gles11::RENDERBUFFER_BINDING_OES, &mut renderbuffer);
            }
            renderbuffer as gles11::types::GLuint
        };

        let removed = {
            let host_obj = env.objc.borrow_mut::<EAGLContextHostObject>(this);
            host_obj
                .renderbuffer_drawable_bindings
                .borrow_mut()
                .remove(&current_renderbuffer)
        };
        if let Some(old_drawable) = removed {
            release(env, old_drawable);
        } else {
            log_dbg!(
                "[EAGLContext renderbufferStorage:{:#x} fromDrawable:nil]: \
                 no drawable was bound to renderbuffer {} — nothing to unbind.",
                target,
                current_renderbuffer
            );
        }
        return true;
    }

    let props: id = msg![env; drawable drawableProperties];

    let format_key = get_static_str(env, kEAGLDrawablePropertyColorFormat);
    let format_rgba8 = get_static_str(env, kEAGLColorFormatRGBA8);
    let format_rgb565 = get_static_str(env, kEAGLColorFormatRGB565);

    let format: id = msg![env; props objectForKey:format_key];
    // Theoretically this should map formats like:
    // - kColorFormatRGBA8 => RGBA8_OES
    // - kColorFormatRGB565 => RGB565_OES
    // However, the specification of EXT_framebuffer_object allows the
    // implementation to arbitrarily restrict which formats can be rendered to,
    // and it seems like RGB565 isn't supported, at least on a machine with
    // Intel HD Graphics 615 running macOS Monterey. I don't think RGBA8 is
    // guaranteed either, but it at least seems to work.
    if !msg![env; format isEqual:format_rgba8] && !msg![env; format isEqual:format_rgb565] {
        log!("[renderbufferStorage:{:?} fromDrawable:{:?}] Warning: unhandled format {:?}, using RGBA8", target, drawable, format);
    }
    let internalformat = gles11::RGBA8_OES;

    let (width, height) = {
        // ULTRAHLE_MINIONJUMP_RENDERBUFFER_BEGIN
        if matches!(
            env.bundle.bundle_identifier(),
            "com.apprisetec9.minionjump" | "com.risinghighapps.kingdomprincepro"
        ) {
            log!("UltraHLE MinionJump: forcing EAGL renderbuffer storage to 1024x768");
            (1024, 768)
        } else {
            let bounds: CGRect = msg![env; drawable bounds];
            let CGSize { width, height } = bounds.size;

            // Apple's `-renderbufferStorage:fromDrawable:` derives the
            // renderbuffer size from the CAEAGLayer's bounds. Some apps (e.g.
            // Beyond Gravity — HyperHLE log #1) momentarily present a layer
            // whose `bounds.size` is bogus (non-finite, negative, or zero)
            // during an unbind/rebind cycle while tearing down and recreating
            // their EAGL surface. PomeHLE used to `assert!` the size was in a
            // sane range, which aborted the whole emulator. Real iOS never
            // crashes here — it simply allocates a renderbuffer sized to the
            // (screen-sized) drawable. Match that by falling back to the main
            // screen's bounds when the drawable reports an invalid size.
            let size_is_valid = |v: f32| v.is_finite() && (1.0..(u32::MAX as f32)).contains(&v);
            let (width, height) = if size_is_valid(width) && size_is_valid(height) {
                (width, height)
            } else {
                let screen: id = msg_class![env; UIScreen mainScreen];
                let screen_bounds: CGRect = msg![env; screen bounds];
                // Copy the fields out of the packed CGSize before using them
                // (taking a reference to a packed struct field is UB / a
                // compile error).
                let fallback_width = screen_bounds.size.width;
                let fallback_height = screen_bounds.size.height;
                log!(
                    "[renderbufferStorage:{:?} fromDrawable:{:?}] Warning: drawable \
                     reported invalid bounds size {}x{}; falling back to main screen \
                     bounds {}x{}",
                    target,
                    drawable,
                    width,
                    height,
                    fallback_width,
                    fallback_height
                );
                (fallback_width, fallback_height)
            };
            // A full-screen EAGL layer sized in points gets its backing
            // pixel resolution from the layer's `contentsScale` (which
            // init_common in ui_view.rs seeds with UIScreen.scale, and which
            // apps may override via setContentsScale:). Without honouring it,
            // retina devices (iPhone 4/5/5c, iPad 3/4/5, iPad mini 2/3,
            // iPod touch 4/5) would allocate a half-size renderbuffer and the
            // app would render zoomed-in and cropped. `scale_hack` is a
            // user-facing multiplier applied on top, as before.
            let contents_scale = {
                let layer_contents_scale: CGFloat = msg![env; drawable contentsScale];
                if layer_contents_scale.is_finite() && layer_contents_scale > 0.0 {
                    layer_contents_scale
                } else {
                    1.0
                }
            };

            let scale_hack = env.options.scale_hack.get();

            let mut width = (width * contents_scale).round() as u32 * scale_hack;
            let mut height = (height * contents_scale).round() as u32 * scale_hack;

            // If even the fallback produced a degenerate size, clamp to a
            // minimum 1x1 so the GL call below cannot receive a zero extent.
            width = width.max(1);
            height = height.max(1);
            // ... and to a sane maximum, so a bogus bounds/contentsScale/
            // scale-hack combination can't overflow the GLsizei conversion
            // below (a host panic) or ask the driver for gigabytes.
            const MAX_RENDERBUFFER_DIMENSION: u32 = 16384;
            if width > MAX_RENDERBUFFER_DIMENSION || height > MAX_RENDERBUFFER_DIMENSION {
                log!(
                    "[renderbufferStorage:{:?} fromDrawable:{:?}] Warning: clamping \
                     oversized renderbuffer {}x{} to at most {}x{}",
                    target,
                    drawable,
                    width,
                    height,
                    MAX_RENDERBUFFER_DIMENSION,
                    MAX_RENDERBUFFER_DIMENSION
                );
                width = width.min(MAX_RENDERBUFFER_DIMENSION);
                height = height.min(MAX_RENDERBUFFER_DIMENSION);
            }

            // RBSIZE-DIAG: log renderbuffer storage dimensions each time so a
            // mid-run resize (loading screen vs game scene) is visible.
            log_dbg!(
                "RBSIZE-DIAG renderbufferStorage drawable={:?} -> {}x{} (contents_scale={}, scale_hack={})",
                drawable, width, height, contents_scale, scale_hack
            );

            if std::env::var_os("POMEHLE_FORCE_LANDSCAPE_RENDERBUFFER").is_some() {
                let is_landscape = env
                    .window
                    .as_ref()
                    .map(|window| {
                        !matches!(
                            window.current_rotation(),
                            crate::window::DeviceOrientation::Portrait
                        )
                    })
                    .unwrap_or(false);

                if is_landscape && height > width {
                    log!(
                        "POMEHLE_FORCE_LANDSCAPE_RENDERBUFFER=1: swapping EAGL renderbuffer storage from {}x{} to {}x{}",
                        width,
                        height,
                        height,
                        width
                    );
                    std::mem::swap(&mut width, &mut height);
                } else {
                    log!(
                        "POMEHLE_FORCE_LANDSCAPE_RENDERBUFFER=1: keeping EAGL renderbuffer storage at {}x{} (is_landscape={})",
                        width,
                        height,
                        is_landscape
                    );
                }
            }

            (width, height)
        }
        // ULTRAHLE_MINIONJUMP_RENDERBUFFER_END
    };

    let guest_size = (width, height);
    env.framework_state
        .opengles
        .drawable_renderbuffer_sizes
        .insert(drawable, guest_size);
    let (width, height) = super::p2g_wide::drawable_size(&env.options, width, height);

    // Apple's documentation states that the receiver must be the current
    // context when calling `renderbufferStorage:fromDrawable:`.  If no
    // context is current for this thread but `this` has a valid backing GLES
    // context, temporarily make `this` the current context so the GL call
    // succeeds, then restore the previous state.  This matches the behaviour
    // observed on real iOS where calling the method on a non-current context
    // still works as long as the receiver has been initialised.
    //
    // Note: `window` must be borrowed from `env` AFTER any calls to
    // `retain`/`release` because those also borrow `env` mutably.
    let prior_ctx = *env.framework_state.opengles.current_ctx_for_thread(env.current_thread);
    let needs_temp_current = prior_ctx.is_none() && {
        env.objc.borrow::<EAGLContextHostObject>(this).gles_ctx.is_some()
    };
    if needs_temp_current {
        log_dbg!(
            "[EAGLContext renderbufferStorage:{:#x} fromDrawable:{:?}] \
             no current context for thread {}; temporarily making this context current.",
            target, drawable, env.current_thread
        );
        retain(env, this);
        *env.framework_state.opengles.current_ctx_for_thread(env.current_thread) = Some(this);
    }

    // Run the actual GL storage allocation inside a nested scope so that
    // `window` (which mutably borrows `env.window`) is dropped before we need
    // to call `retain`/`release` with a full `&mut env` borrow below.
    let renderbuffer_result: Option<u32> = {
        let window = env.window.as_mut().expect("OpenGL ES is not supported in headless mode");
        match super::sync_context(
            &mut env.framework_state.opengles,
            &mut env.objc,
            window,
            env.current_thread,
        ) {
            None => {
                log!(
                    "[EAGLContext renderbufferStorage:{:#x} fromDrawable:{:?}] \
                     called with no current GL context for thread {}; failing \
                     the call instead of crashing.",
                    target,
                    drawable,
                    env.current_thread
                );
                None
            }
            Some(mut gles) => {
                // Clear any pre-existing error so we can detect failure of the
                // storage allocation reliably.
                unsafe { while gles.GetError() != gles11::NO_ERROR {} }
                unsafe { gles.RenderbufferStorageOES(target, internalformat, width.try_into().unwrap(), height.try_into().unwrap()); }
                let needs_fallback = unsafe { gles.GetError() != gles11::NO_ERROR };
                let alloc_ok = if needs_fallback {
                    // RGBA8 is optional in OpenGL ES 1.1 Common Profile
                    // (requires OES_rgb8_rgba8). Fall back to RGBA4 (0x8056)
                    // which is required by OES_framebuffer_object.
                    const GL_RGBA4: gles11::types::GLenum = 0x8056;
                    unsafe { gles.RenderbufferStorageOES(target, GL_RGBA4, width.try_into().unwrap(), height.try_into().unwrap()); }
                    unsafe { gles.GetError() == gles11::NO_ERROR }
                } else {
                    true
                };
                if !alloc_ok {
                    log!(
                        "[EAGLContext renderbufferStorage:{:#x} fromDrawable:{:?}] \
                         failed to allocate renderbuffer storage (tried RGBA8 and RGBA4)",
                        target,
                        drawable
                    );
                    None
                } else {
                    let mut renderbuffer: gles11::types::GLint = 0;
                    unsafe { gles.GetIntegerv(gles11::RENDERBUFFER_BINDING_OES, &mut renderbuffer); }
                    // iOS hands out drawables that read as black, but a
                    // tile-based driver may leave fresh storage holding its own
                    // fill pattern, which then shows through in columns the app
                    // never draws (BioShock never touches its last one). Clear
                    // the storage once so those areas are black like on device.
                    unsafe {
                        clear_renderbuffer_storage(gles.as_mut(), renderbuffer as u32)
                    };
                    Some(renderbuffer as u32)
                }
            }
        }
    };

    // `window` borrow dropped here — safe to use `retain`/`release` again.
    // `None` means either no GL context was available, or storage allocation
    // failed.
    let renderbuffer = match renderbuffer_result {
        None => {
            if needs_temp_current {
                *env.framework_state.opengles.current_ctx_for_thread(env.current_thread) = None;
                release(env, this);
            }
            return false;
        }
        Some(rb) => rb,
    };

    super::p2g_wide::drawable(env, renderbuffer, guest_size, (width, height));

    // Restore the previous thread-local context (if we temporarily set `this`
    // as the current context earlier in this call).
    if needs_temp_current {
        *env.framework_state.opengles.current_ctx_for_thread(env.current_thread) = None;
        release(env, this);
    }

    retain(env, drawable);
    let host_obj = env.objc.borrow_mut::<EAGLContextHostObject>(this);
    let maybe_old_drawable = host_obj.renderbuffer_drawable_bindings.borrow_mut().insert(
        renderbuffer,
        drawable
    );
    if let Some(old_drawable) = maybe_old_drawable {
        release(env, old_drawable);
    }

    true
}


- (bool)presentRenderbuffer:(NSUInteger)target {
    if target != gles11::RENDERBUFFER_OES {
        log!("[EAGLContext presentRenderbuffer:{:#x}] invalid target; returning NO", target);
        return false;
    }
    // ES 2.0 and 3.0 contexts may have no fixed-function pipeline, which the
    // overlay compositor and the ES 1.1 presenter need.
    let programmable = env.objc.borrow::<EAGLContextHostObject>(this).api != kEAGLRenderingAPIOpenGLES1;

    let diagnostic_started = env.options.performance_test.map(|_| Instant::now());
    let mut diagnostic_slow = false;
    let mut diagnostic_readback = Duration::ZERO;
    if env.options.trace_fbo {
        P_TOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    // The presented frame should be displayed ASAP, but the next one must be
    // delayed, so this needs to be checked before returning.
    let now = env.game_now();
    let sleep_for = limit_framerate(&mut env.objc.borrow_mut::<EAGLContextHostObject>(this).next_frame_due, &env.options, now);

    if env.options.print_fps {
        env
            .objc
            .borrow_mut::<EAGLContextHostObject>(this)
            .fps_counter
            .get_or_insert_with(FpsCounter::start)
            .count_frame(format_args!("EAGLContext {this:?}"), true);
    }

    // The fullscreen layer may have other layers on top of it (overlays).
    // Drawing them composites UIKit layers (and may call the app's drawing
    // code), which should only happen on the main thread, like normal
    // composition. Apps that present from another thread use the slow path
    // in that case.
    let found = find_fullscreen_eagl_layer_with_overlays(env);
    let found_layer = found.as_ref().map_or(nil, |found| found.layer);
    let (fullscreen_layer, quarter_turns, overlays) = match found {
        Some(found) if found.overlays.is_empty() || (env.current_thread == 0 && !programmable) => {
            (found.layer, found.quarter_turns, found.overlays)
        }
        _ => (nil, 0, Vec::new()),
    };

    // Unclear from documentation if this method requires the context to be
    // current, but it would be weird if it didn't?
    let window = env.window.as_mut().expect("OpenGL ES is not supported in headless mode");
    let Some(mut gles) = super::sync_context(&mut env.framework_state.opengles, &mut env.objc, window, env.current_thread) else {
        if env.options.trace_fbo {
            P_NOCTX.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            present_probe_tick(env);
        }
        log_dbg!("presentRenderbuffer: no current context for thread {}", env.current_thread);
        return false;
    };

    let renderbuffer: GLuint = unsafe {
        let mut renderbuffer = 0;
        gles.GetIntegerv(gles11::RENDERBUFFER_BINDING_OES, &mut renderbuffer);
        renderbuffer as _
    };
    // ES 2.0 on OpenGL 2.1 (see GLES1OnGL2Context::new_programmable) renders
    // to a drawable of its own, so it can only be presented by reading back.
    let read_back_only = programmable && !gles.is_es2();

    std::mem::drop(gles);
    let fullscreen_layer = if read_back_only { nil } else { fullscreen_layer };

    let Some(&drawable) = env
        .objc
        .borrow::<EAGLContextHostObject>(this)
        .renderbuffer_drawable_bindings
        .borrow()
        .get(&renderbuffer) else {
        if env.options.trace_fbo {
            P_NODRAW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            P_NODRAW_CTX.store(this.to_bits() as usize, std::sync::atomic::Ordering::Relaxed);
            P_NODRAW_RB.store(renderbuffer as usize, std::sync::atomic::Ordering::Relaxed);
            present_probe_tick(env);
        }
        log_dbg!("Can't present a renderbuffer {:?} not bound to a drawable!", renderbuffer);
        return false;
    };

    // We're presenting to the opaque CAEAGLLayer that covers the screen.
    // We can use the fast path where we skip composition and present directly.
    if drawable == fullscreen_layer {
        P_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        P_DIR_CTX.store(this.to_bits() as usize, std::sync::atomic::Ordering::Relaxed);
        if !overlays.is_empty() {
            P_OVL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        crate::frameworks::core_animation::ca_eagl_layer::clear_presented_pixels(env, drawable);
        note_direct_present(env, drawable);
        log_dbg!(
            "Layer {:?} is the fullscreen layer, presenting renderbuffer {:?} directly (fast path).",
            drawable,
            renderbuffer,
        );
        // re-borrow
        unsafe {
            present_renderbuffer(
                env,
                quarter_turns,
                /* copy: */ true,
                /* swap: */ overlays.is_empty(),
            );
        }
        if !overlays.is_empty() {
            // Draw the layers on top of it, rather than taking the slow path
            // below.
            crate::frameworks::core_animation::present_overlays(env, &overlays);
            crate::frameworks::core_animation::note_overlay_present(env, drawable, this);
        }
        present_probe_tick(env);
    } else {
        if fullscreen_layer != nil && overlays.is_empty() && is_direct_presenting(env, fullscreen_layer) {
            P_SUP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // If there's a single layer that covers the screen and is actively
            // being direct-presented, and this isn't it, there's no point in
            // presenting the output because it won't be seen. (If there are
            // overlays, this might be one of them, e.g. a second OpenGL ES
            // view, so it's presented the slow way.) Using a noisy log because
            // it's a weird scenario and might indicate a bug.
            log!(
                "Layer {:?} is not the fullscreen layer {:?}, skipping presentation of renderbuffer {:?}!",
                drawable,
                fullscreen_layer,
                renderbuffer,
            );
            {
                use std::sync::{Mutex, OnceLock};
                static LOGGED_PAIRS: OnceLock<Mutex<Vec<(id, id)>>> = OnceLock::new();
                let pairs = LOGGED_PAIRS.get_or_init(|| Mutex::new(Vec::new()));
                let mut guard = pairs.lock().unwrap();
                let pair = (drawable, fullscreen_layer);
                if !guard.contains(&pair) && guard.len() < 8 {
                    guard.push(pair);
                    drop(guard);
                    log!(
                        "Suppressed drawable layer details: {} vs fullscreen {}",
                        describe_layer_for_diagnostics(env, drawable),
                        describe_layer_for_diagnostics(env, fullscreen_layer)
                    );
                }
            }
            if let Some(sleep_for) = sleep_for {
                env.sleep(sleep_for);
            }
            return true;
        }

        // The very slow and inefficient path: not only does glReadPixels()
        // block the thread until rendering finishes, but the result has to be
        // copied back to system RAM, and then will have to be copied to VRAM
        // again during composition.
        // find_fullscreen_eagl_layer_with_overlays() exists to avoid this.
        log_dbg!(
            "There is no fullscreen layer, presenting renderbuffer {:?} to layer {:?} by copying to RAM (slow path).",
            renderbuffer,
            drawable,
        );
        // If this is the full-screen layer (but it's presented from another
        // thread), the compositor must not redraw an older frame presented
        // the fast way instead of this one (see recomposite_overlays).
        if drawable == found_layer {
            crate::frameworks::core_animation::forget_overlay_present(env);
        }
        let pixels_vec = get_pixels_vec_for_presenting(env, drawable);
        let sharegroup = sharegroup_key(env.objc.borrow::<EAGLContextHostObject>(this));
        let mut sizes = env.framework_state.opengles.present_texture_sizes.get(&sharegroup).copied().unwrap_or_default();
        // re-borrow
        diagnostic_slow = true;
        let readback_started = diagnostic_started.map(|_| Instant::now());
        let (pixels_vec, width, height) = super::without_leaving_errors(env, |env| {
            let mut gles = super::sync_context(&mut env.framework_state.opengles, &mut env.objc, env.window.as_mut().unwrap(), env.current_thread).unwrap();
            unsafe {
                let framebuffer = read_framebuffer(gles.as_mut(), &mut sizes.read_framebuffer);
                read_renderbuffer(gles.as_mut(), pixels_vec, framebuffer)
            }
        });
        env.framework_state.opengles.present_texture_sizes.insert(sharegroup, sizes);
        if let Some(started) = readback_started {
            diagnostic_readback = started.elapsed();
        }
        if env.options.trace_fbo {
            use std::sync::atomic::Ordering::Relaxed;
            P_SLOW.fetch_add(1, Relaxed);
            P_SLOW_CTX.store(this.to_bits() as usize, Relaxed);
            let mut max_ch = 0u8;
            let mut nb = 0u8;
            let mut k = 0usize;
            while k + 2 < pixels_vec.len() {
                let m = pixels_vec[k].max(pixels_vec[k + 1]).max(pixels_vec[k + 2]);
                if m > max_ch {
                    max_ch = m;
                }
                if m > 16 {
                    nb = 1;
                }
                k += 4 * 64;
            }
            P_SLOW_MAX.fetch_max(max_ch as usize, Relaxed);
            if nb != 0 {
                P_SLOW_NB.fetch_add(1, Relaxed);
            }
            present_probe_tick(env);
        }
        present_pixels(env, drawable, pixels_vec, width, height);
    }

    if let Some(started) = diagnostic_started {
        crate::performance::frame(env, started, diagnostic_slow, diagnostic_readback, sleep_for);
    }
    if let Some(sleep_for) = sleep_for {
        env.sleep(sleep_for);
    }

    true
}


@end

};

/// Implement framerate limiting.
///
/// The real iPhone OS seems to force 60Hz v-sync in `presentRenderbuffer:`.
/// PomeHLE does not force v-sync, and its users might not have 60Hz monitors
/// in any case, so to avoid excessive FPS or games running too fast, we need
/// to simulate it.
///
/// V-sync is essentially a limiter with no "slop", or allowance for frames
/// arriving late: if the frame misses a 60Hz interval, it must wait until the
/// next one. This is quite harsh: if frames consistently arrive very slightly
/// late, the framerate is halved!
///
/// Most games already use NSTimer, which is itself a v-sync-like limiter.
/// For the remainder, let's do something a bit kinder, for the benefit of users
/// with slow systems or which are using high scale hack settings: allow at most
/// an interval's worth of accumulated slop. Allowing infinite accumulation of
/// slop is not desirable, because if the game is running slowly for a long time
/// and suddenly speeds back up, it will then run too fast for a long time.
fn limit_framerate(
    next_frame_due: &mut Option<Instant>,
    options: &Options,
    now: Instant,
) -> Option<Duration> {
    let interval = {
        let fps = options.fps_limit?;
        1.0 / fps
    };
    let interval_rust = Duration::from_secs_f64(interval);

    let &mut Some(current_frame_due) = next_frame_due else {
        // First frame presented: no delay yet.
        *next_frame_due = Some(now + interval_rust);
        return None;
    };

    *next_frame_due = if now > current_frame_due + interval_rust {
        // Too much slop has accumulated. Make the next frame wait for the next
        // interval.
        log_dbg!("Too much slop accumulated, skipping an interval.");
        Some(
            current_frame_due
                + Duration::from_secs_f64(
                    interval * (((now - current_frame_due).as_secs_f64() / interval).ceil()),
                ),
        )
    } else {
        // Time next frame based on when the current frame was due, not
        // the current time, so as to allow some slop.
        Some(current_frame_due + interval_rust)
    };

    if now < current_frame_due {
        // Frame was presented early, delay it to maintain framerate limit.
        Some(current_frame_due.saturating_duration_since(now))
    } else {
        // Frame was presented on time or late, don't delay.
        None
    }
}

// These helper functions make the state backup code easier to read, but
// more importantly, they make it free of mutable variables that wouldn't
// get caught by Rust's unused variable warnings, which are useful to check
// we actually restore the stuff we back up.

unsafe fn get_ptr(gles: &mut dyn GLES, pname: GLenum) -> *const GLvoid {
    let mut ptr = std::ptr::null();
    gles.GetPointerv(pname, &mut ptr);
    ptr
}
// Safety: caller's responsibility to use appropriate N.
unsafe fn get_ints<const N: usize>(gles: &mut dyn GLES, pname: GLenum) -> [GLint; N] {
    let mut res = [0; N];
    gles.GetIntegerv(pname, res.as_mut_ptr());
    res
}
// Safety: caller's responsibility to only use this for scalars.
unsafe fn get_int(gles: &mut dyn GLES, pname: GLenum) -> GLint {
    get_ints::<1>(gles, pname)[0]
}
// Safety: caller's responsibility to use appropriate N.
unsafe fn get_tex_env_ints<const N: usize>(
    gles: &mut dyn GLES,
    target: GLenum,
    pname: GLenum,
) -> [GLint; N] {
    let mut res = [0; N];
    gles.GetTexEnviv(target, pname, res.as_mut_ptr());
    res
}
// Safety: caller's responsibility to only use this for scalars.
unsafe fn get_tex_env_int(gles: &mut dyn GLES, target: GLenum, pname: GLenum) -> GLint {
    get_tex_env_ints::<1>(gles, target, pname)[0]
}
// Safety: caller's responsibility to use appropriate N.
unsafe fn get_floats<const N: usize>(gles: &mut dyn GLES, pname: GLenum) -> [GLfloat; N] {
    let mut res = [0.0; N];
    gles.GetFloatv(pname, res.as_mut_ptr());
    res
}
/// Clear freshly allocated renderbuffer storage, so it reads as black rather
/// than as whatever the driver left in the memory it was handed.
unsafe fn clear_renderbuffer_storage(gles: &mut dyn GLES, renderbuffer: GLuint) {
    let mut old_framebuffer: GLint = 0;
    gles.GetIntegerv(gles11::FRAMEBUFFER_BINDING_OES, &mut old_framebuffer);
    let old_read_framebuffer = get_read_framebuffer_binding(gles);
    let mut framebuffer: GLuint = 0;
    gles.GenFramebuffersOES(1, &mut framebuffer);
    gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, framebuffer);
    gles.FramebufferRenderbufferOES(
        gles11::FRAMEBUFFER_OES,
        gles11::COLOR_ATTACHMENT0_OES,
        gles11::RENDERBUFFER_OES,
        renderbuffer,
    );
    if gles.CheckFramebufferStatusOES(gles11::FRAMEBUFFER_OES) == gles11::FRAMEBUFFER_COMPLETE_OES {
        let old_clear = get_floats::<4>(gles, gles11::COLOR_CLEAR_VALUE);
        let mut old_color_mask = [0; 4];
        gles.GetBooleanv(gles11::COLOR_WRITEMASK, old_color_mask.as_mut_ptr());
        let scissor_was_on = gles.IsEnabled(gles11::SCISSOR_TEST) != 0;
        gles.Disable(gles11::SCISSOR_TEST);
        gles.ColorMask(gles11::TRUE, gles11::TRUE, gles11::TRUE, gles11::TRUE);
        gles.ClearColor(0.0, 0.0, 0.0, 1.0);
        gles.Clear(gles11::COLOR_BUFFER_BIT);
        gles.ClearColor(old_clear[0], old_clear[1], old_clear[2], old_clear[3]);
        gles.ColorMask(
            old_color_mask[0],
            old_color_mask[1],
            old_color_mask[2],
            old_color_mask[3],
        );
        if scissor_was_on {
            gles.Enable(gles11::SCISSOR_TEST);
        }
    }
    gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, old_framebuffer as GLuint);
    if let Some(read_framebuffer) = old_read_framebuffer {
        gles.BindFramebufferOES(GL_READ_FRAMEBUFFER, read_framebuffer);
    }
    gles.DeleteFramebuffersOES(1, &framebuffer);
}

unsafe fn get_renderbuffer_size(gles: &mut dyn GLES) -> (GLsizei, GLsizei) {
    let mut width: GLint = 0;
    let mut height: GLint = 0;
    gles.GetRenderbufferParameterivOES(
        gles11::RENDERBUFFER_OES,
        gles11::RENDERBUFFER_WIDTH_OES,
        &mut width,
    );
    gles.GetRenderbufferParameterivOES(
        gles11::RENDERBUFFER_OES,
        gles11::RENDERBUFFER_HEIGHT_OES,
        &mut height,
    );
    (width, height)
}

const GL_READ_FRAMEBUFFER: GLenum = 0x8CA8;
const GL_READ_FRAMEBUFFER_BINDING: GLenum = 0x8CAA;

/// Query `GL_READ_FRAMEBUFFER_BINDING` when the driver supports separate
/// read/draw framebuffers (ES 3.0 or `GL_APPLE_framebuffer_multisample`).
/// Apps that use MSAA (such as UE3's `EAGLView::SwapBuffers`) bind the
/// resolve framebuffer only to `GL_DRAW_FRAMEBUFFER_APPLE`, leaving
/// `GL_READ_FRAMEBUFFER_APPLE` bound to the multisampled FBO. Reading or
/// copying with `glReadPixels` / `glCopyTexSubImage2D` while a multisampled
/// FBO is bound as the read framebuffer fails with
/// `GL_INVALID_FRAMEBUFFER_OPERATION` (0x506).
unsafe fn get_read_framebuffer_binding(gles: &mut dyn GLES) -> Option<GLuint> {
    if !gles.is_es2() {
        return None;
    }
    let mut binding: GLint = -1;
    gles.GetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &mut binding);
    if gles.GetError() == 0 && binding >= 0 {
        Some(binding as GLuint)
    } else {
        None
    }
}

/// Copies the pixels in a renderbuffer bound to `GL_RENDERBUFFER_BINDING_OES`
/// (which should be provided by the app) to a provided [Vec], trying to avoid
/// noticeably modifying OpenGL ES state while doing so.
///
/// This uses `glReadPixels()`, with all the associated performance risks. Any
/// existing content in the [Vec] will bereplaced. The format is RGBA8.
/// The returned values are the [Vec], the width and height.
///
/// The provided context must be current.
unsafe fn read_renderbuffer(
    gles: &mut dyn GLES,
    mut pixel_buffer: Vec<u8>,
    src_framebuffer: GLuint,
) -> (Vec<u8>, u32, u32) {
    let renderbuffer: GLuint = get_int(gles, gles11::RENDERBUFFER_BINDING_OES) as _;
    let (width, height) = get_renderbuffer_size(gles);
    let width_u32: u32 = width.try_into().unwrap();
    let height_u32: u32 = height.try_into().unwrap();

    // To avoid confusing the guest app, we need to be able to undo any
    // state changes we make.
    let old_framebuffer: GLuint = get_int(gles, gles11::FRAMEBUFFER_BINDING_OES) as _;
    let old_read_framebuffer = get_read_framebuffer_binding(gles);

    // Prefer reading directly from the guest's already-bound FBO on native
    // ES 2.0+ when it already has this renderbuffer attached and is complete.
    // On tile-based mobile GPUs (such as Adreno), switching away from the
    // bound FBO before resolving can discard unresolved tile contents and
    // read back black.
    let use_bound_framebuffer = if gles.is_es2() && old_framebuffer != 0 {
        let mut attached = 0;
        gles.GetFramebufferAttachmentParameterivOES(
            gles11::FRAMEBUFFER_OES,
            gles11::COLOR_ATTACHMENT0_OES,
            gles11::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME_OES,
            &mut attached,
        );
        attached as GLuint == renderbuffer
            && gles.CheckFramebufferStatusOES(gles11::FRAMEBUFFER_OES)
                == gles11::FRAMEBUFFER_COMPLETE_OES
    } else {
        false
    };

    if use_bound_framebuffer {
        if old_read_framebuffer.is_some_and(|read_fb| read_fb != old_framebuffer) {
            gles.BindFramebuffer(GL_READ_FRAMEBUFFER, old_framebuffer);
        }
    } else {
        gles.Finish();
        // Use a framebuffer to read from the renderbuffer
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, src_framebuffer);
        gles.FramebufferRenderbufferOES(
            gles11::FRAMEBUFFER_OES,
            gles11::COLOR_ATTACHMENT0_OES,
            gles11::RENDERBUFFER_OES,
            renderbuffer,
        );
    }

    // Read the pixels
    let size = (width_u32 as usize)
        .checked_mul(height_u32 as usize)
        .unwrap()
        .checked_mul(4)
        .unwrap();
    pixel_buffer.clear();
    pixel_buffer.reserve_exact(size);
    let before = Instant::now();
    gles.ReadPixels(
        0,
        0,
        width,
        height,
        gles11::RGBA,
        gles11::UNSIGNED_BYTE,
        pixel_buffer.as_mut_ptr() as *mut _,
    );
    log_dbg!(
        "glReadPixels(0, 0, {}, {}, …) took {:?}",
        width,
        height,
        Instant::now().saturating_duration_since(before)
    );
    pixel_buffer.set_len(size);
    // Restore the framebuffer binding(s)
    if !use_bound_framebuffer {
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, old_framebuffer);
    }
    if let Some(old_read_fb) = old_read_framebuffer {
        if old_read_fb != old_framebuffer {
            gles.BindFramebuffer(GL_READ_FRAMEBUFFER, old_read_fb);
        }
    }

    (pixel_buffer, width_u32, height_u32)
}

/// Draw the frame most recently presented by `context` to the window again,
/// without swapping the window's buffers, so that the layers on top of it can
/// be redrawn when the app isn't presenting new frames (see
/// [crate::frameworks::core_animation::present_overlays]). Returns false if
/// that isn't possible.
pub fn redraw_last_frame(env: &mut Environment, context: id, quarter_turns: u8) -> bool {
    // The context may have been destroyed since.
    if !env
        .objc
        .get_host_object(context)
        .is_some_and(|host_obj| host_obj.as_any().is::<EAGLContextHostObject>())
    {
        return false;
    }
    // Apps may no longer have the context current (e.g. while paused), so it
    // is made current temporarily. The OpenGL ES context that is actually
    // current is synced again before the app next uses OpenGL ES.
    let previous = env
        .framework_state
        .opengles
        .current_ctx_for_thread(env.current_thread)
        .replace(context);
    let result = unsafe {
        present_renderbuffer(
            env,
            quarter_turns,
            /* copy: */ false,
            /* swap: */ false,
        )
    };
    *env.framework_state
        .opengles
        .current_ctx_for_thread(env.current_thread) = previous;
    result
}

/// Copies the pixels in a renderbuffer bound to `GL_RENDERBUFFER_BINDING_OES`
/// (which should be provided by the app) to a texture and presents it with
/// [present_frame], trying to avoid noticeably modifying OpenGL ES state while
/// doing so. The front and back buffers are then swapped.
///
/// If `copy` is false, the frame presented last time is presented again
/// (see [redraw_last_frame]); returns false if there isn't one. If `swap` is
/// false, the window's buffers aren't swapped afterwards, so more can be
/// drawn on top (see [crate::frameworks::core_animation::present_overlays]).
unsafe fn present_renderbuffer(
    env: &mut Environment,
    quarter_turns: u8,
    copy: bool,
    swap: bool,
) -> bool {
    super::without_leaving_errors(env, |env| {
        present_renderbuffer_inner(env, quarter_turns, copy, swap)
    })
}
unsafe fn present_renderbuffer_inner(
    env: &mut Environment,
    quarter_turns: u8,
    copy: bool,
    swap: bool,
) -> bool {
    // Save these for when we need to draw the frame
    let viewport = env.window.as_mut().unwrap().viewport();
    let pixel_filter =
        env.window.as_ref().unwrap().filter_mode() == crate::options::FilterMode::Pixel;
    // The layer may be rotated by quarter turns to cover the screen (see
    // find_fullscreen_eagl_layer_with_overlays), in addition to the rotation
    // for the device orientation. On iOS 8.0+, UIWindow is already in the
    // interface orientation (UIScreen.bounds is orientation-dependent), so no
    // extra device-orientation rotation is applied on top.
    let base_rotation = if env.options.effective_ios_version.is_at_least(8, 0) {
        crate::matrix::Matrix::identity()
    } else {
        env.window.as_mut().unwrap().rotation_matrix()
    };
    let rotation_matrix = base_rotation.multiply(&crate::matrix::Matrix::z_rotation(
        (quarter_turns as f32) * std::f32::consts::FRAC_PI_2,
    ));
    // If more is drawn on top afterwards, that draws the cursor instead, so
    // it's on top and not drawn twice.
    let virtual_cursor_visible_at = if swap {
        env.window.as_mut().unwrap().virtual_cursor_visible_at()
    } else {
        None
    };
    let sharp_upscale = env.window.as_ref().unwrap().sharp_upscale_factor();

    let (sharegroup, window_framebuffer, context_token) = {
        let ctx = env
            .framework_state
            .opengles
            .current_ctx_for_thread(env.current_thread)
            .unwrap();
        let host_obj = env.objc.borrow::<EAGLContextHostObject>(ctx);
        (
            sharegroup_key(host_obj),
            host_obj.drawable_framebuffer,
            host_obj.present_token,
        )
    };
    let mut sizes = env
        .framework_state
        .opengles
        .present_texture_sizes
        .get(&sharegroup)
        .copied()
        .unwrap_or_default();
    if !copy && sizes.frame.is_none() {
        return false;
    }

    let Some(gles_ctx) = super::get_thread_context(
        &mut env.framework_state.opengles,
        &mut env.objc,
        env.current_thread,
    ) else {
        return false;
    };

    let mut gles_boxed = gles_ctx.make_current(env.window.as_mut().unwrap());
    let gles = gles_boxed.as_mut();

    // A real OpenGL ES 2.0/3.0 (or OpenGL 3.3 core) context has no
    // fixed-function pipeline, so it's presented with a small shader instead.
    if gles.is_es2() && !gles.is_translator() {
        if !copy {
            return false;
        }
        let renderbuffer: GLuint = get_int(gles, gles11::RENDERBUFFER_BINDING_OES) as _;
        invalidate_present_cache_for_context(context_token);
        present_renderbuffer_es2(
            gles,
            renderbuffer,
            window_framebuffer,
            viewport,
            rotation_matrix,
            virtual_cursor_visible_at,
            /* present_finish: */ false,
            env.options.trace_fbo,
        );
        std::mem::drop(gles_boxed);
        if swap {
            env.window.as_mut().unwrap().swap_window();
        }
        return true;
    }

    // We can't directly copy the content of the renderbuffer to the default
    // framebuffer (the window), but if we attach it to a framebuffer object, we
    // can use glCopyTexImage2D() to copy it to a texture, which we can then
    // draw to the default framebuffer via a textured quad, which can be
    // rotated, scaled or letterboxed as appropriate.

    // To avoid confusing the guest app, we need to be able to undo any
    // state changes we make.
    let old_framebuffer: GLuint = get_int(gles, gles11::FRAMEBUFFER_BINDING_OES) as _;
    let old_active_texture: GLenum = get_int(gles, gles11::ACTIVE_TEXTURE) as _;
    let old_client_active_texture: GLenum = get_int(gles, gles11::CLIENT_ACTIVE_TEXTURE) as _;
    gles.ActiveTexture(gles11::TEXTURE0);
    gles.ClientActiveTexture(gles11::TEXTURE0);
    let old_texture_2d: GLuint = get_int(gles, gles11::TEXTURE_BINDING_2D) as _;
    let old_program: Option<GLuint> = if gles.is_es2() {
        let prog = get_int(gles, crate::gles::gles2_raw::CURRENT_PROGRAM) as GLuint;
        if prog != 0 {
            gles.UseProgram(0);
        }
        Some(prog)
    } else {
        None
    };

    if sizes.frame_texture == 0 || gles.IsTexture(sizes.frame_texture) == 0 {
        let mut texture: GLuint = 0;
        gles.GenTextures(1, &mut texture);
        sizes.frame_texture = texture;
        sizes.frame = None;
    }
    let texture = sizes.frame_texture;
    let (width, height) = if copy {
        let renderbuffer: GLuint = get_int(gles, gles11::RENDERBUFFER_BINDING_OES) as _;
        let (width, height) = get_renderbuffer_size(gles);

        // Use a framebuffer to read from the renderbuffer
        let src_framebuffer = read_framebuffer(gles, &mut sizes.read_framebuffer);
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, src_framebuffer);
        gles.FramebufferRenderbufferOES(
            gles11::FRAMEBUFFER_OES,
            gles11::COLOR_ATTACHMENT0_OES,
            gles11::RENDERBUFFER_OES,
            renderbuffer,
        );

        // Copy the pixels in the framebuffer to a texture. The texture is
        // reused if it has the right size (glIsTexture() checks it still
        // exists).
        let reuse = sizes.frame == Some((width, height)) && gles.IsTexture(texture) != 0;
        gles.BindTexture(gles11::TEXTURE_2D, texture);
        if reuse {
            gles.CopyTexSubImage2D(gles11::TEXTURE_2D, 0, 0, 0, 0, 0, width, height);
        } else {
            gles.CopyTexImage2D(
                gles11::TEXTURE_2D,
                0,
                gles11::RGB as _,
                0,
                0,
                width,
                height,
                0,
            );
            sizes.frame = Some((width, height));
        }

        // Set the framebuffer binding back to zero, so rendering will go to
        // the default framebuffer (the window).
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, 0);
        (width, height)
    } else {
        // Present the copy made last time again.
        if gles.IsTexture(texture) == 0 {
            return false;
        }
        gles.BindTexture(gles11::TEXTURE_2D, texture);
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, 0);
        sizes.frame.unwrap()
    };
    // The texture will not have any mip levels so we must ensure the filter
    // does not use them, else rendering will fail.
    gles.TexParameteri(
        gles11::TEXTURE_2D,
        gles11::TEXTURE_MIN_FILTER,
        if pixel_filter {
            gles11::NEAREST
        } else {
            gles11::LINEAR
        } as _,
    );
    // The default magnification filter is LINEAR.
    if pixel_filter {
        gles.TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MAG_FILTER,
            gles11::NEAREST as _,
        );
    }

    // Reset various things that could affect the quad or virtual cursor we're
    // going to draw. Back up the old state while doing so, so it can be
    // restored later. The app's subsequent drawing will be messed up if we
    // don't restore it.
    let old_arrays = {
        let mut old_arrays = [gles11::FALSE; gles1_on_gl2::ARRAYS.len()];
        for (is_enabled, info) in old_arrays.iter_mut().zip(gles1_on_gl2::ARRAYS.iter()) {
            *is_enabled = gles.IsEnabled(info.name);
            gles.DisableClientState(info.name);
        }
        old_arrays
    };
    let old_capabilities = {
        let mut old_capabilities = [gles11::FALSE; gles1_on_gl2::CAPABILITIES.len()];
        for (is_enabled, &name) in old_capabilities
            .iter_mut()
            .zip(gles1_on_gl2::CAPABILITIES.iter())
        {
            // glGetBooleanv doesn't work for this on Adreno's ES 1.1 driver: it
            // reports these as disabled. That would leave them off, and games
            // that only enable them once then draw without a depth test.
            *is_enabled = gles.IsEnabled(name);
            gles.Disable(name);
        }
        old_capabilities
    };
    let old_matrix_mode: GLenum = get_int(gles, gles11::MATRIX_MODE) as _;
    for mode in [gles11::MODELVIEW, gles11::PROJECTION, gles11::TEXTURE] {
        gles.MatrixMode(mode);
        gles.PushMatrix();
        gles.LoadIdentity();
    }
    let old_color: [GLfloat; 4] = get_floats(gles, gles11::CURRENT_COLOR);
    gles.Color4f(1.0, 1.0, 1.0, 1.0);

    // Back up other things that will be modified while drawing.
    let old_viewport: (GLint, GLint, GLsizei, GLsizei) = {
        let [x, y, width, height] = get_ints(gles, gles11::VIEWPORT);
        (x, y, width as _, height as _)
    };
    let old_clear_color: [GLfloat; 4] = get_floats(gles, gles11::COLOR_CLEAR_VALUE);
    let old_array_buffer: GLuint = get_int(gles, gles11::ARRAY_BUFFER_BINDING) as _;
    let old_vertex_array_binding: GLuint = get_int(gles, gles11::VERTEX_ARRAY_BUFFER_BINDING) as _;
    let old_vertex_array_size: GLint = get_int(gles, gles11::VERTEX_ARRAY_SIZE);
    let old_vertex_array_type: GLenum = get_int(gles, gles11::VERTEX_ARRAY_TYPE) as _;
    let old_vertex_array_stride: GLsizei = get_int(gles, gles11::VERTEX_ARRAY_STRIDE) as _;
    let old_vertex_array_pointer = get_ptr(gles, gles11::VERTEX_ARRAY_POINTER);
    let old_tex_coord_array_binding: GLuint =
        get_int(gles, gles11::TEXTURE_COORD_ARRAY_BUFFER_BINDING) as _;
    let old_tex_coord_array_size: GLint = get_int(gles, gles11::TEXTURE_COORD_ARRAY_SIZE);
    let old_tex_coord_array_type: GLenum = get_int(gles, gles11::TEXTURE_COORD_ARRAY_TYPE) as _;
    let old_tex_coord_array_stride: GLsizei =
        get_int(gles, gles11::TEXTURE_COORD_ARRAY_STRIDE) as _;
    let old_tex_coord_array_pointer = get_ptr(gles, gles11::TEXTURE_COORD_ARRAY_POINTER);
    let old_blend_sfactor: GLenum = get_int(gles, gles11::BLEND_SRC) as _;
    let old_blend_dfactor: GLenum = get_int(gles, gles11::BLEND_DST) as _;

    let old_tex_env_mode = get_tex_env_int(gles, gles11::TEXTURE_ENV, gles11::TEXTURE_ENV_MODE);
    // if the mode is REPLACE, we don't have to reset the other texture
    // environment values
    let tex_env_mode_arr = [gles11::REPLACE; 1];
    gles.TexEnviv(
        gles11::TEXTURE_ENV,
        gles11::TEXTURE_ENV_MODE,
        tex_env_mode_arr.as_ptr().cast(),
    );

    // For sharp filtering, first scale the frame up by a whole number with
    // nearest-neighbour filtering, then draw that with bilinear filtering
    // (see crate::options::FilterMode::Sharp).
    if sharp_upscale > 1 {
        // Keep the intermediate texture a reasonable size.
        let upscale = (sharp_upscale as GLsizei)
            .min(4096 / width.max(1))
            .min(4096 / height.max(1))
            .max(1);
        let (up_width, up_height) = (width * upscale, height * upscale);
        gles.TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MIN_FILTER,
            gles11::NEAREST as _,
        );
        gles.TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MAG_FILTER,
            gles11::NEAREST as _,
        );

        if sizes.upscaled_texture == 0 || gles.IsTexture(sizes.upscaled_texture) == 0 {
            let mut up_texture: GLuint = 0;
            gles.GenTextures(1, &mut up_texture);
            sizes.upscaled_texture = up_texture;
            sizes.upscaled = None;
        }
        if sizes.upscaled_framebuffer == 0 || gles.IsFramebufferOES(sizes.upscaled_framebuffer) == 0
        {
            let mut up_framebuffer: GLuint = 0;
            gles.GenFramebuffersOES(1, &mut up_framebuffer);
            sizes.upscaled_framebuffer = up_framebuffer;
        }
        let up_texture = sizes.upscaled_texture;
        let reuse =
            sizes.upscaled == Some((up_width, up_height)) && gles.IsTexture(up_texture) != 0;
        gles.BindTexture(gles11::TEXTURE_2D, up_texture);
        if !reuse {
            gles.TexImage2D(
                gles11::TEXTURE_2D,
                0,
                gles11::RGBA as _,
                up_width,
                up_height,
                0,
                gles11::RGBA,
                gles11::UNSIGNED_BYTE,
                std::ptr::null(),
            );
            sizes.upscaled = Some((up_width, up_height));
        }
        gles.TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MIN_FILTER,
            gles11::LINEAR as _,
        );
        gles.TexParameteri(
            gles11::TEXTURE_2D,
            gles11::TEXTURE_MAG_FILTER,
            gles11::LINEAR as _,
        );
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, sizes.upscaled_framebuffer);
        gles.FramebufferTexture2DOES(
            gles11::FRAMEBUFFER_OES,
            gles11::COLOR_ATTACHMENT0_OES,
            gles11::TEXTURE_2D,
            up_texture,
            0,
        );

        gles.BindTexture(gles11::TEXTURE_2D, texture);
        present_frame(
            gles,
            (0, 0, up_width as u32, up_height as u32),
            crate::matrix::Matrix::identity(),
            None,
            /* clear: */ true,
        );

        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, 0);
        gles.BindTexture(gles11::TEXTURE_2D, up_texture);
    }

    // Draw the quad
    present_frame(
        gles,
        viewport,
        rotation_matrix,
        virtual_cursor_visible_at,
        /* clear: */ true,
    );

    env.framework_state
        .opengles
        .present_texture_sizes
        .insert(sharegroup, sizes);

    // Restore all the state saved before rendering
    for (&is_enabled, info) in old_arrays.iter().zip(gles1_on_gl2::ARRAYS.iter()) {
        match is_enabled {
            gles11::TRUE => gles.EnableClientState(info.name),
            gles11::FALSE => gles.DisableClientState(info.name),
            _ => unreachable!(),
        }
    }
    for (&is_enabled, &name) in old_capabilities
        .iter()
        .zip(gles1_on_gl2::CAPABILITIES.iter())
    {
        match is_enabled {
            gles11::TRUE => gles.Enable(name),
            gles11::FALSE => gles.Disable(name),
            _ => unreachable!(),
        }
    }
    for mode in [gles11::MODELVIEW, gles11::PROJECTION, gles11::TEXTURE] {
        gles.MatrixMode(mode);
        gles.PopMatrix();
    }
    gles.MatrixMode(old_matrix_mode);
    gles.Color4f(old_color[0], old_color[1], old_color[2], old_color[3]);
    gles.Viewport(
        old_viewport.0,
        old_viewport.1,
        old_viewport.2,
        old_viewport.3,
    );
    gles.ClearColor(
        old_clear_color[0],
        old_clear_color[1],
        old_clear_color[2],
        old_clear_color[3],
    );
    // GL_ARRAY_BUFFER is implicitly used by the Pointer functions but is also
    // an independent binding.
    gles.BindBuffer(gles11::ARRAY_BUFFER, old_vertex_array_binding);
    gles.VertexPointer(
        old_vertex_array_size,
        old_vertex_array_type,
        old_vertex_array_stride,
        old_vertex_array_pointer,
    );
    gles.BindBuffer(gles11::ARRAY_BUFFER, old_tex_coord_array_binding);
    gles.TexCoordPointer(
        old_tex_coord_array_size,
        old_tex_coord_array_type,
        old_tex_coord_array_stride,
        old_tex_coord_array_pointer,
    );
    gles.BindBuffer(gles11::ARRAY_BUFFER, old_array_buffer);
    gles.BlendFunc(old_blend_sfactor, old_blend_dfactor);

    let old_tex_env_mode_arr = [old_tex_env_mode; 1];
    gles.TexEnviv(
        gles11::TEXTURE_ENV,
        gles11::TEXTURE_ENV_MODE,
        old_tex_env_mode_arr.as_ptr().cast(),
    );

    std::mem::drop(gles_boxed);

    // SDL2's documentation warns 0 should be bound to the draw framebuffer
    // when swapping the window, so this is the perfect moment.
    if swap {
        env.window.as_mut().unwrap().swap_window();
    }

    let mut gles_boxed = gles_ctx.make_current(env.window.as_mut().unwrap());
    let gles = gles_boxed.as_mut();

    // Restore the other bindings
    gles.BindTexture(gles11::TEXTURE_2D, old_texture_2d);
    gles.ActiveTexture(old_active_texture);
    gles.ClientActiveTexture(old_client_active_texture);
    if let Some(prog) = old_program {
        if prog != 0 {
            gles.UseProgram(prog);
        }
    }
    gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, old_framebuffer);

    // { let err = gles.GetError(); if err != 0 { panic!("{:#x}", err); } }
    true
}

/// Shader-based variant of the renderbuffer presenter, used when the
/// underlying driver is a real OpenGL ES 2.0 driver (no fixed-function
/// pipeline available).
///
/// Minimal saved ES 2.0 state for [present_renderbuffer_es2]. Only queries and
/// restores state the presenter actually mutates, skipping redundant driver
/// calls when values already match.
struct SavedEs2State {
    program: GLuint,
    array_buffer: GLuint,
    active_texture: GLenum,
    active_tex_binding: GLuint,
    tex0_binding: GLuint,
    framebuffer: GLuint,
    read_framebuffer: Option<GLuint>,
    viewport: [GLint; 4],
    viewport_changed: bool,
    clear_color: [GLfloat; 4],
    clear_color_changed: bool,
    color_mask: [GLboolean; 4],
    color_mask_changed: bool,
    depth_test: bool,
    stencil_test: bool,
    cull_face: bool,
    blend: bool,
    scissor_test: bool,
}

impl SavedEs2State {
    unsafe fn save(gles: &mut dyn GLES) -> Self {
        use crate::gles::gles2_raw as gles2;
        let program = get_int(gles, gles2::CURRENT_PROGRAM).max(0) as GLuint;
        let array_buffer = get_int(gles, gles2::ARRAY_BUFFER_BINDING) as GLuint;
        let active_texture = get_int(gles, gles2::ACTIVE_TEXTURE) as GLenum;
        let active_tex_binding = get_int(gles, gles2::TEXTURE_BINDING_2D) as GLuint;
        let tex0_binding = if active_texture == gles2::TEXTURE0 {
            active_tex_binding
        } else {
            gles.ActiveTexture(gles2::TEXTURE0);
            let b = get_int(gles, gles2::TEXTURE_BINDING_2D) as GLuint;
            gles.ActiveTexture(active_texture);
            b
        };
        let framebuffer = get_int(gles, gles2::FRAMEBUFFER_BINDING) as GLuint;
        let read_framebuffer = if framebuffer != 0 {
            get_read_framebuffer_binding(gles)
        } else {
            None
        };
        let viewport = get_ints::<4>(gles, gles2::VIEWPORT);
        let clear_color = get_floats::<4>(gles, gles2::COLOR_CLEAR_VALUE);
        let mut color_mask = [0u8; 4];
        gles.GetBooleanv(gles2::COLOR_WRITEMASK, color_mask.as_mut_ptr());
        Self {
            program,
            array_buffer,
            active_texture,
            active_tex_binding,
            tex0_binding,
            framebuffer,
            read_framebuffer,
            viewport,
            viewport_changed: false,
            clear_color,
            clear_color_changed: false,
            color_mask,
            color_mask_changed: false,
            depth_test: gles.IsEnabled(gles2::DEPTH_TEST) != 0,
            stencil_test: gles.IsEnabled(gles2::STENCIL_TEST) != 0,
            cull_face: gles.IsEnabled(gles2::CULL_FACE) != 0,
            blend: gles.IsEnabled(gles2::BLEND) != 0,
            scissor_test: gles.IsEnabled(gles2::SCISSOR_TEST) != 0,
        }
    }

    unsafe fn restore(&self, gles: &mut dyn GLES) {
        use crate::gles::gles2_raw as gles2;
        gles.UseProgram(self.program);
        gles.BindBuffer(gles2::ARRAY_BUFFER, self.array_buffer);
        gles.BindFramebuffer(gles2::FRAMEBUFFER, self.framebuffer);
        if let Some(old_read) = self.read_framebuffer {
            if old_read != self.framebuffer {
                gles.BindFramebuffer(GL_READ_FRAMEBUFFER, old_read);
            }
        }
        gles.ActiveTexture(gles2::TEXTURE0);
        gles.BindTexture(gles2::TEXTURE_2D, self.tex0_binding);
        if self.active_texture != gles2::TEXTURE0 {
            gles.ActiveTexture(self.active_texture);
            gles.BindTexture(gles2::TEXTURE_2D, self.active_tex_binding);
        }
        if self.viewport_changed {
            gles.Viewport(
                self.viewport[0],
                self.viewport[1],
                self.viewport[2],
                self.viewport[3],
            );
        }
        if self.clear_color_changed {
            gles.ClearColor(
                self.clear_color[0],
                self.clear_color[1],
                self.clear_color[2],
                self.clear_color[3],
            );
        }
        if self.color_mask_changed {
            gles.ColorMask(
                self.color_mask[0],
                self.color_mask[1],
                self.color_mask[2],
                self.color_mask[3],
            );
        }
        if self.depth_test {
            gles.Enable(gles2::DEPTH_TEST);
        }
        if self.stencil_test {
            gles.Enable(gles2::STENCIL_TEST);
        }
        if self.cull_face {
            gles.Enable(gles2::CULL_FACE);
        }
        if self.blend {
            gles.Enable(gles2::BLEND);
        }
        if self.scissor_test {
            gles.Enable(gles2::SCISSOR_TEST);
        }
    }
}

/// Full vertex attribute array state for one attribute index, so presenter
/// quad setup (`VertexAttribPointer` on `aPos`/`aUV` locations) never leaks
/// buffer bindings or pointers into guest draws that cache vertex streams.
struct SavedVertexAttrib {
    enabled: bool,
    size: GLint,
    stride: GLint,
    type_: GLenum,
    normalized: bool,
    buffer: GLuint,
    pointer: usize,
}

impl SavedVertexAttrib {
    const ENABLED: GLenum = 0x8622;
    const SIZE: GLenum = 0x8623;
    const STRIDE: GLenum = 0x8624;
    const TYPE: GLenum = 0x8625;
    const NORMALIZED: GLenum = 0x862A;
    const POINTER: GLenum = 0x8645;
    const BUFFER_BINDING: GLenum = 0x889F;

    unsafe fn get_int(gles: &mut dyn GLES, attr: GLuint, pname: GLenum) -> GLint {
        let mut v: GLint = 0;
        gles.GetVertexAttribiv(attr, pname, &mut v);
        v
    }

    unsafe fn save(gles: &mut dyn GLES, attr: GLuint) -> Self {
        let mut ptr: *mut crate::gles::GLvoid = std::ptr::null_mut();
        gles.GetVertexAttribPointerv(attr, Self::POINTER, &mut ptr);
        Self {
            enabled: Self::get_int(gles, attr, Self::ENABLED) != 0,
            size: Self::get_int(gles, attr, Self::SIZE),
            stride: Self::get_int(gles, attr, Self::STRIDE),
            type_: Self::get_int(gles, attr, Self::TYPE) as GLenum,
            normalized: Self::get_int(gles, attr, Self::NORMALIZED) != 0,
            buffer: Self::get_int(gles, attr, Self::BUFFER_BINDING).max(0) as GLuint,
            pointer: ptr as usize,
        }
    }

    unsafe fn restore(&self, gles: &mut dyn GLES, attr: GLuint) {
        use crate::gles::gles2_raw as gles2;
        gles.BindBuffer(gles2::ARRAY_BUFFER, self.buffer);
        gles.VertexAttribPointer(
            attr,
            self.size,
            self.type_,
            if self.normalized {
                gles2::TRUE
            } else {
                gles2::FALSE
            },
            self.stride as _,
            self.pointer as *const _,
        );
        if self.enabled {
            gles.EnableVertexAttribArray(attr);
        } else {
            gles.DisableVertexAttribArray(attr);
        }
    }
}

/// Present a guest renderbuffer using OpenGL ES 2.0 shaders. Saves only the
/// minimal state touched, copies the renderbuffer into a cached texture, draws
/// a fullscreen quad, and restores guest state.
unsafe fn present_renderbuffer_es2(
    gles: &mut dyn GLES,
    renderbuffer: GLuint,
    window_framebuffer: GLuint,
    viewport: (i32, i32, u32, u32),
    rotation_matrix: crate::matrix::Matrix<2>,
    _virtual_cursor_visible_at: Option<(f32, f32, bool)>,
    present_finish: bool,
    trace_fbo: bool,
) {
    use crate::gles::gles2_raw as gles2;

    thread_local! {
        static ES2_SAMPLE_AT: std::cell::RefCell<Option<std::time::Instant>> = const { std::cell::RefCell::new(None) };
    }
    let sample_frame = trace_fbo
        && ES2_SAMPLE_AT.with(|t| {
            let mut t = t.borrow_mut();
            if t.map(|last| last.elapsed().as_secs_f32() < 2.0)
                .unwrap_or(false)
            {
                false
            } else {
                *t = Some(Instant::now());
                true
            }
        });
    let mut src_sample: Option<(u32, u8, u32, usize, usize)> = None;
    let mut saved = SavedEs2State::save(gles);
    let (mut width, mut height): (GLint, GLint) = (0, 0);
    gles.GetRenderbufferParameteriv(gles2::RENDERBUFFER, gles2::RENDERBUFFER_WIDTH, &mut width);
    gles.GetRenderbufferParameteriv(gles2::RENDERBUFFER, gles2::RENDERBUFFER_HEIGHT, &mut height);

    let present_objects = ensure_present_objects(gles);
    if saved.scissor_test {
        gles.Disable(gles2::SCISSOR_TEST);
    }

    if width > 0 && height > 0 {
        let mut attached: GLint = 0;
        let use_bound_fb = if saved.framebuffer != 0 {
            gles.GetFramebufferAttachmentParameteriv(
                gles2::FRAMEBUFFER,
                gles2::COLOR_ATTACHMENT0,
                gles2::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,
                &mut attached,
            );
            let pair = (saved.framebuffer, renderbuffer);
            if attached as GLuint == renderbuffer {
                if ES2_CACHE.with(|c| c.borrow().verified_fbo == Some(pair)) {
                    true
                } else if gles.CheckFramebufferStatus(gles2::FRAMEBUFFER)
                    == gles2::FRAMEBUFFER_COMPLETE
                {
                    ES2_CACHE.with(|c| c.borrow_mut().verified_fbo = Some(pair));
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if !use_bound_fb {
            gles.Finish();
            gles.BindFramebuffer(gles2::FRAMEBUFFER, present_objects.framebuffer);
            let need_attach = ES2_CACHE.with(|c| {
                let mut cache = c.borrow_mut();
                let changed = cache.source_renderbuffer != renderbuffer;
                cache.source_renderbuffer = renderbuffer;
                changed
            });
            if need_attach {
                gles.FramebufferRenderbuffer(
                    gles2::FRAMEBUFFER,
                    gles2::COLOR_ATTACHMENT0,
                    gles2::RENDERBUFFER,
                    renderbuffer,
                );
            }
            static LOGGED_FALLBACK: std::sync::Once = std::sync::Once::new();
            LOGGED_FALLBACK.call_once(|| {
                log!("GLES2 presenter: no suitable guest FBO is bound; using cached source FBO fallback")
            });
        } else {
            if saved
                .read_framebuffer
                .is_some_and(|read_fb| read_fb != saved.framebuffer)
            {
                gles.BindFramebuffer(GL_READ_FRAMEBUFFER, saved.framebuffer);
            }
            static LOGGED_APP_FBO: std::sync::Once = std::sync::Once::new();
            LOGGED_APP_FBO.call_once(|| {
                log!("GLES2 presenter: copying from the guest's bound FBO to preserve Adreno tile contents")
            });
        }

        if present_finish {
            gles.Finish();
        }
        gles.ActiveTexture(gles2::TEXTURE0);
        gles.BindTexture(gles2::TEXTURE_2D, present_objects.texture);
        let need_alloc = ES2_CACHE.with(|c| {
            let mut cache = c.borrow_mut();
            let changed = cache.texture_size != Some((width, height));
            cache.texture_size = Some((width, height));
            changed
        });
        if need_alloc {
            let zeros = vec![0u8; (width as usize) * (height as usize) * 4];
            gles.TexImage2D(
                gles2::TEXTURE_2D,
                0,
                gles2::RGBA as GLint,
                width,
                height,
                0,
                gles2::RGBA,
                gles2::UNSIGNED_BYTE,
                zeros.as_ptr().cast(),
            );
        }
        gles.CopyTexSubImage2D(gles2::TEXTURE_2D, 0, 0, 0, 0, 0, width, height);
        if sample_frame {
            while gles.GetError() != 0 {}
            let mut src_fb: GLint = 0;
            gles.GetIntegerv(gles2::FRAMEBUFFER_BINDING, &mut src_fb);
            let total = (width as usize) * (height as usize);
            let mut buf = vec![0u8; total * 4];
            gles.ReadPixels(
                0,
                0,
                width,
                height,
                gles2::RGBA,
                gles2::UNSIGNED_BYTE,
                buf.as_mut_ptr() as *mut _,
            );
            let src_err = gles.GetError();
            while gles.GetError() != 0 {}
            let mut smax = 0u8;
            let mut nb = 0usize;
            for px in buf.chunks_exact(4) {
                let m = px[0].max(px[1]).max(px[2]);
                smax = smax.max(m);
                if m > 8 {
                    nb += 1;
                }
            }
            src_sample = Some((src_fb as u32, smax, src_err, nb, total));
        }
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| log!("GLES2 presenter: cached FBO and glCopyTexSubImage2D fast path"));
    } else {
        gles.ActiveTexture(gles2::TEXTURE0);
        gles.BindTexture(gles2::TEXTURE_2D, present_objects.texture);
    }

    gles.BindFramebuffer(gles2::FRAMEBUFFER, window_framebuffer);
    let target_vp = [
        viewport.0 as GLint,
        viewport.1 as GLint,
        viewport.2 as GLint,
        viewport.3 as GLint,
    ];
    if saved.viewport != target_vp {
        gles.Viewport(target_vp[0], target_vp[1], target_vp[2], target_vp[3]);
        saved.viewport_changed = true;
    }
    if saved.clear_color != [0.0, 0.0, 0.0, 1.0] {
        gles.ClearColor(0.0, 0.0, 0.0, 1.0);
        saved.clear_color_changed = true;
    }
    if saved.color_mask != [gles2::TRUE; 4] {
        gles.ColorMask(gles2::TRUE, gles2::TRUE, gles2::TRUE, gles2::TRUE);
        saved.color_mask_changed = true;
    }
    if saved.depth_test {
        gles.Disable(gles2::DEPTH_TEST);
    }
    if saved.stencil_test {
        gles.Disable(gles2::STENCIL_TEST);
    }
    if saved.cull_face {
        gles.Disable(gles2::CULL_FACE);
    }
    if saved.blend {
        gles.Disable(gles2::BLEND);
    }
    gles.Clear(gles2::COLOR_BUFFER_BIT);

    let Some(program) = ensure_present_program(gles) else {
        log!("Warning: present_renderbuffer_es2: present shader unavailable, skipping frame.");
        saved.restore(gles);
        return;
    };

    let slots = [program.a_pos as GLuint, program.a_uv as GLuint];
    let attrib_saved = [
        SavedVertexAttrib::save(gles, slots[0]),
        SavedVertexAttrib::save(gles, slots[1]),
    ];

    gles.UseProgram(program.program);
    let rot_key: [f32; 4] = [
        rotation_matrix.columns()[0][0],
        rotation_matrix.columns()[0][1],
        rotation_matrix.columns()[1][0],
        rotation_matrix.columns()[1][1],
    ];
    let rot_changed = ES2_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let changed = cache.last_rotation != Some(rot_key);
        cache.last_rotation = Some(rot_key);
        changed
    });
    if rot_changed {
        let r = crate::matrix::Matrix::<4>::from(&rotation_matrix);
        let m = crate::matrix::Matrix::<4>::translate_3d(-0.5, -0.5, 0.0)
            .multiply(&r)
            .multiply(&crate::matrix::Matrix::<4>::translate_3d(0.5, 0.5, 0.0));
        gles.UniformMatrix4fv(
            program.u_tex_mat,
            1,
            gles2::FALSE,
            m.columns().as_ptr() as *const _,
        );
    }

    gles.BindBuffer(gles2::ARRAY_BUFFER, present_objects.quad_vbo);
    gles.EnableVertexAttribArray(slots[0]);
    gles.EnableVertexAttribArray(slots[1]);
    gles.VertexAttribPointer(
        slots[0],
        2,
        gles2::FLOAT,
        gles2::FALSE,
        16,
        std::ptr::null(),
    );
    gles.VertexAttribPointer(
        slots[1],
        2,
        gles2::FLOAT,
        gles2::FALSE,
        16,
        8usize as *const _,
    );
    gles.DrawArrays(gles2::TRIANGLES, 0, 6);

    if let Some((src_fb, src_max, src_err, src_nb, src_n)) = src_sample {
        while gles.GetError() != 0 {}
        let (ww, wh) = (target_vp[2], target_vp[3]);
        let wtotal = (ww as usize) * (wh as usize);
        let mut wbuf = vec![0u8; wtotal * 4];
        gles.ReadPixels(
            target_vp[0],
            target_vp[1],
            ww,
            wh,
            gles2::RGBA,
            gles2::UNSIGNED_BYTE,
            wbuf.as_mut_ptr() as *mut _,
        );
        let win_err = gles.GetError();
        while gles.GetError() != 0 {}
        let mut wmax = 0u8;
        let mut wnb = 0usize;
        for px in wbuf.chunks_exact(4) {
            let m = px[0].max(px[1]).max(px[2]);
            wmax = wmax.max(m);
            if m > 8 {
                wnb += 1;
            }
        }
        log!(
            "[present-es2-sample] src_fb={src_fb} src_max={src_max} src_nb={src_nb}/{src_n} src_err={src_err:#x} win_fb={window_framebuffer} win_max={wmax} win_nb={wnb}/{wtotal} win_err={win_err:#x} turns_rot=[{:.2},{:.2}]",
            rot_key[0], rot_key[1]
        );
    }

    attrib_saved[0].restore(gles, slots[0]);
    attrib_saved[1].restore(gles, slots[1]);
    saved.restore(gles);
}

#[derive(Copy, Clone)]
struct PresentProgram {
    program: GLuint,
    a_pos: GLint,
    a_uv: GLint,
    u_tex_mat: GLint,
}

#[derive(Copy, Clone)]
struct PresentObjects {
    framebuffer: GLuint,
    texture: GLuint,
    quad_vbo: GLuint,
}

#[derive(Default)]
struct Es2PresentCache {
    program: Option<PresentProgram>,
    objects: Option<PresentObjects>,
    source_renderbuffer: GLuint,
    texture_size: Option<(GLint, GLint)>,
    verified_fbo: Option<(GLuint, GLuint)>,
    last_rotation: Option<[f32; 4]>,
}

/// One flag per entry of [gles1_on_gl2::CAPABILITIES]: does the driver reject
/// the enum?
type RejectedCaps = [bool; gles1_on_gl2::CAPABILITIES.len()];

thread_local! {
    static ES2_CACHE: RefCell<Es2PresentCache> = RefCell::new(Es2PresentCache::default());
    // Cached texture for the ES 1.1 (fixed-function) present path.
    static PRESENT_ES1_TEXTURE: std::cell::Cell<Option<(GLuint, GLint, GLint)>> =
        const { std::cell::Cell::new(None) };
    // Which entries of gles1_on_gl2::CAPABILITIES the driver rejects.
    static PRESENT_ES1_REJECTED_CAPS: std::cell::Cell<Option<RejectedCaps>> =
        const { std::cell::Cell::new(None) };
    static PRESENT_CONTEXT_TOKEN: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

fn invalidate_present_cache_for_context(context_token: usize) {
    let changed = PRESENT_CONTEXT_TOKEN.with(|cell| {
        let changed = cell.get() != Some(context_token);
        cell.set(Some(context_token));
        changed
    });
    if changed {
        ES2_CACHE.with(|c| *c.borrow_mut() = Es2PresentCache::default());
        PRESENT_ES1_TEXTURE.with(|cell| cell.set(None));
        PRESENT_ES1_REJECTED_CAPS.with(|cell| cell.set(None));
        log!("EAGL presenter: invalidated cached GL objects after EAGL context switch");
    }
}

unsafe fn compile_shader(gles: &mut dyn GLES, kind: GLenum, src: &[u8]) -> Option<GLuint> {
    use crate::gles::gles2_raw as gles2;
    let shader = gles.CreateShader(kind);
    let ptr = src.as_ptr() as *const _;
    let len = (src.len() - 1) as GLint;
    gles.ShaderSource(shader, 1, &ptr, &len);
    gles.CompileShader(shader);
    let mut ok: GLint = 0;
    gles.GetShaderiv(shader, gles2::COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = [0u8; 1024];
        let mut info_len: GLsizei = 0;
        gles.GetShaderInfoLog(shader, 1024, &mut info_len, buf.as_mut_ptr() as *mut _);
        let msg = std::str::from_utf8(std::slice::from_raw_parts(buf.as_ptr(), info_len as _))
            .unwrap_or("?");
        log!("Warning: present_es2 shader ({kind:#x}) compile failed: {msg}");
        gles.DeleteShader(shader);
        return None;
    }
    Some(shader)
}

unsafe fn ensure_present_program(gles: &mut dyn GLES) -> Option<PresentProgram> {
    use crate::gles::gles2_raw as gles2;
    if let Some(p) = ES2_CACHE.with(|c| c.borrow().program) {
        return Some(p);
    }

    let vs_src = b"\
        attribute vec2 aPos;\n\
        attribute vec2 aUV;\n\
        uniform mat4 uTexMat;\n\
        varying vec2 vUV;\n\
        void main() {\n\
            gl_Position = vec4(aPos, 0.0, 1.0);\n\
            vUV = (uTexMat * vec4(aUV, 0.0, 1.0)).xy;\n\
        }\0";
    let fs_src = b"\
        precision mediump float;\n\
        varying vec2 vUV;\n\
        uniform sampler2D uTex;\n\
        void main() {\n\
            gl_FragColor = vec4(texture2D(uTex, vUV).rgb, 1.0);\n\
        }\0";

    let vs = compile_shader(gles, gles2::VERTEX_SHADER, vs_src)?;
    let Some(fs) = compile_shader(gles, gles2::FRAGMENT_SHADER, fs_src) else {
        gles.DeleteShader(vs);
        return None;
    };

    let prog = gles.CreateProgram();
    gles.AttachShader(prog, vs);
    gles.AttachShader(prog, fs);
    gles.BindAttribLocation(prog, 6, c"aPos".as_ptr() as *const _);
    gles.BindAttribLocation(prog, 7, c"aUV".as_ptr() as *const _);
    gles.LinkProgram(prog);
    let mut ok: GLint = 0;
    gles.GetProgramiv(prog, gles2::LINK_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = [0u8; 1024];
        let mut len: GLsizei = 0;
        gles.GetProgramInfoLog(prog, 1024, &mut len, buf.as_mut_ptr() as *mut _);
        let msg =
            std::str::from_utf8(std::slice::from_raw_parts(buf.as_ptr(), len as _)).unwrap_or("?");
        log!("Warning: present_es2 program link failed: {msg}");
        gles.DeleteShader(vs);
        gles.DeleteShader(fs);
        gles.DeleteProgram(prog);
        return None;
    }

    let a_pos = gles.GetAttribLocation(prog, c"aPos".as_ptr() as *const _);
    let a_uv = gles.GetAttribLocation(prog, c"aUV".as_ptr() as *const _);
    let u_tex = gles.GetUniformLocation(prog, c"uTex".as_ptr() as *const _);
    let u_tex_mat = gles.GetUniformLocation(prog, c"uTexMat".as_ptr() as *const _);
    gles.UseProgram(prog);
    gles.Uniform1i(u_tex, 0);

    let result = PresentProgram {
        program: prog,
        a_pos,
        a_uv,
        u_tex_mat,
    };
    ES2_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.program = Some(result);
        cache.last_rotation = None;
    });
    Some(result)
}

unsafe fn ensure_present_objects(gles: &mut dyn GLES) -> PresentObjects {
    use crate::gles::gles2_raw as gles2;
    if let Some(o) = ES2_CACHE.with(|c| c.borrow().objects) {
        return o;
    }

    #[rustfmt::skip]
    const VERTS: [f32; 24] = [
        -1.0, -1.0, 0.0, 0.0,  1.0, -1.0, 1.0, 0.0, -1.0,  1.0, 0.0, 1.0,
         1.0, -1.0, 1.0, 0.0,  1.0,  1.0, 1.0, 1.0, -1.0,  1.0, 0.0, 1.0,
    ];
    let (mut framebuffer, mut texture, mut quad_vbo) = (0, 0, 0);
    gles.GenFramebuffers(1, &mut framebuffer);
    gles.GenTextures(1, &mut texture);
    gles.GenBuffers(1, &mut quad_vbo);
    gles.BindBuffer(gles2::ARRAY_BUFFER, quad_vbo);
    gles.BufferData(
        gles2::ARRAY_BUFFER,
        std::mem::size_of_val(&VERTS) as isize,
        VERTS.as_ptr().cast(),
        gles2::STATIC_DRAW,
    );
    gles.ActiveTexture(gles2::TEXTURE0);
    gles.BindTexture(gles2::TEXTURE_2D, texture);
    gles.TexParameteri(
        gles2::TEXTURE_2D,
        gles2::TEXTURE_MIN_FILTER,
        gles2::LINEAR as _,
    );
    gles.TexParameteri(
        gles2::TEXTURE_2D,
        gles2::TEXTURE_MAG_FILTER,
        gles2::LINEAR as _,
    );
    gles.TexParameteri(
        gles2::TEXTURE_2D,
        gles2::TEXTURE_WRAP_S,
        gles2::CLAMP_TO_EDGE as _,
    );
    gles.TexParameteri(
        gles2::TEXTURE_2D,
        gles2::TEXTURE_WRAP_T,
        gles2::CLAMP_TO_EDGE as _,
    );

    let result = PresentObjects {
        framebuffer,
        texture,
        quad_vbo,
    };
    ES2_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.objects = Some(result);
        cache.source_renderbuffer = 0;
        cache.texture_size = None;
        cache.verified_fbo = None;
    });
    result
}

pub fn EAGLGetVersion(env: &mut Environment, major: MutPtr<u32>, minor: MutPtr<u32>) {
    let version_major: u32 = 1;
    let version_minor: u32 = 1;

    if !major.is_null() {
        env.mem.write(major, version_major);
    }
    if !minor.is_null() {
        env.mem.write(minor, version_minor);
    }

    log!(
        "EAGLGetVersion called: major={}, minor={}",
        version_major,
        version_minor
    );
}

pub const FUNCTIONS: FunctionExports = &[export_c_func!(EAGLGetVersion(_, _))];

#[cfg(test)]
mod present_es2_tests {
    use super::*;
    use crate::gles::gles2_raw as gles2;

    struct CountingEs2Gles {
        queries: usize,
        mutations: usize,
        draws_and_copies: usize,
        next_id: GLuint,
        program: GLuint,
        array_buffer: GLuint,
        elem_buffer: GLuint,
        active_texture: GLenum,
        tex_bindings: [GLuint; 8],
        framebuffer: GLuint,
        attached_rb: GLuint,
        rb_w: GLint,
        rb_h: GLint,
        viewport: [GLint; 4],
        clear_color: [GLfloat; 4],
        color_mask: [GLboolean; 4],
        depth_mask: GLboolean,
        stencil_mask: GLint,
        depth_test: bool,
        stencil_test: bool,
        cull_face: bool,
        blend: bool,
        scissor_test: bool,
        attribs_enabled: [bool; 8],
        buffer_sizes: HashMap<GLuint, GLint>,
        live_textures: HashSet<GLuint>,
        live_fbos: HashSet<GLuint>,
        live_programs: HashSet<GLuint>,
    }

    impl CountingEs2Gles {
        fn new() -> Self {
            Self {
                queries: 0,
                mutations: 0,
                draws_and_copies: 0,
                next_id: 10,
                program: 3,
                array_buffer: 4,
                elem_buffer: 5,
                active_texture: gles2::TEXTURE0,
                tex_bindings: [7, 8, 0, 0, 0, 0, 0, 0],
                framebuffer: 2,
                attached_rb: 1,
                rb_w: 960,
                rb_h: 640,
                viewport: [0, 0, 960, 640],
                clear_color: [0.1, 0.2, 0.3, 1.0],
                color_mask: [1, 1, 1, 1],
                depth_mask: 1,
                stencil_mask: -1,
                depth_test: true,
                stencil_test: false,
                cull_face: true,
                blend: false,
                scissor_test: false,
                attribs_enabled: [true, true, false, false, false, false, false, false],
                buffer_sizes: HashMap::new(),
                live_textures: HashSet::new(),
                live_fbos: HashSet::new(),
                live_programs: HashSet::new(),
            }
        }
        fn reset_counts(&mut self) {
            self.queries = 0;
            self.mutations = 0;
            self.draws_and_copies = 0;
        }
        fn tex_unit(&self) -> usize {
            (self.active_texture - gles2::TEXTURE0) as usize
        }
    }

    impl GLES for CountingEs2Gles {
        fn is_es2(&self) -> bool {
            true
        }
        unsafe fn GetError(&mut self) -> GLenum {
            self.queries += 1;
            0
        }
        unsafe fn GetIntegerv(&mut self, pname: GLenum, params: *mut GLint) {
            self.queries += 1;
            match pname {
                gles2::CURRENT_PROGRAM => *params = self.program as GLint,
                gles2::ARRAY_BUFFER_BINDING => *params = self.array_buffer as GLint,
                gles2::ELEMENT_ARRAY_BUFFER_BINDING => *params = self.elem_buffer as GLint,
                gles2::ACTIVE_TEXTURE => *params = self.active_texture as GLint,
                gles2::TEXTURE_BINDING_2D => *params = self.tex_bindings[self.tex_unit()] as GLint,
                gles2::FRAMEBUFFER_BINDING => *params = self.framebuffer as GLint,
                gles2::VIEWPORT => std::ptr::copy_nonoverlapping(self.viewport.as_ptr(), params, 4),
                gles2::STENCIL_WRITEMASK => *params = self.stencil_mask,
                _ => *params = 0,
            }
        }
        unsafe fn GetFloatv(&mut self, pname: GLenum, params: *mut GLfloat) {
            self.queries += 1;
            if pname == gles2::COLOR_CLEAR_VALUE {
                std::ptr::copy_nonoverlapping(self.clear_color.as_ptr(), params, 4);
            }
        }
        unsafe fn GetBooleanv(&mut self, pname: GLenum, params: *mut GLboolean) {
            self.queries += 1;
            match pname {
                gles2::COLOR_WRITEMASK => {
                    std::ptr::copy_nonoverlapping(self.color_mask.as_ptr(), params, 4)
                }
                gles2::DEPTH_WRITEMASK => *params = self.depth_mask,
                _ => {}
            }
        }
        unsafe fn IsEnabled(&mut self, cap: GLenum) -> GLboolean {
            self.queries += 1;
            let on = match cap {
                gles2::DEPTH_TEST => self.depth_test,
                gles2::STENCIL_TEST => self.stencil_test,
                gles2::CULL_FACE => self.cull_face,
                gles2::BLEND => self.blend,
                gles2::SCISSOR_TEST => self.scissor_test,
                _ => false,
            };
            on as GLboolean
        }
        unsafe fn Enable(&mut self, cap: GLenum) {
            self.mutations += 1;
            match cap {
                gles2::DEPTH_TEST => self.depth_test = true,
                gles2::STENCIL_TEST => self.stencil_test = true,
                gles2::CULL_FACE => self.cull_face = true,
                gles2::BLEND => self.blend = true,
                gles2::SCISSOR_TEST => self.scissor_test = true,
                _ => {}
            }
        }
        unsafe fn Disable(&mut self, cap: GLenum) {
            self.mutations += 1;
            match cap {
                gles2::DEPTH_TEST => self.depth_test = false,
                gles2::STENCIL_TEST => self.stencil_test = false,
                gles2::CULL_FACE => self.cull_face = false,
                gles2::BLEND => self.blend = false,
                gles2::SCISSOR_TEST => self.scissor_test = false,
                _ => {}
            }
        }
        unsafe fn GetRenderbufferParameteriv(
            &mut self,
            _target: GLenum,
            pname: GLenum,
            params: *mut GLint,
        ) {
            self.queries += 1;
            match pname {
                gles2::RENDERBUFFER_WIDTH => *params = self.rb_w,
                gles2::RENDERBUFFER_HEIGHT => *params = self.rb_h,
                _ => *params = 0,
            }
        }
        unsafe fn GetFramebufferAttachmentParameteriv(
            &mut self,
            _target: GLenum,
            _attachment: GLenum,
            _pname: GLenum,
            params: *mut GLint,
        ) {
            self.queries += 1;
            *params = self.attached_rb as GLint;
        }
        unsafe fn CheckFramebufferStatus(&mut self, _target: GLenum) -> GLenum {
            self.queries += 1;
            gles2::FRAMEBUFFER_COMPLETE
        }
        unsafe fn GenBuffers(&mut self, n: GLsizei, buffers: *mut GLuint) {
            self.mutations += 1;
            for i in 0..n as usize {
                self.next_id += 1;
                *buffers.add(i) = self.next_id;
                self.buffer_sizes.insert(self.next_id, 0);
            }
        }
        unsafe fn IsBuffer(&mut self, buffer: GLuint) -> GLboolean {
            self.queries += 1;
            self.buffer_sizes.contains_key(&buffer) as GLboolean
        }
        unsafe fn BindBuffer(&mut self, target: GLenum, buffer: GLuint) {
            self.mutations += 1;
            if target == gles2::ARRAY_BUFFER {
                self.array_buffer = buffer;
            } else if target == gles2::ELEMENT_ARRAY_BUFFER {
                self.elem_buffer = buffer;
            }
        }
        unsafe fn BufferData(
            &mut self,
            _target: GLenum,
            size: GLsizeiptr,
            _data: *const GLvoid,
            _usage: GLenum,
        ) {
            self.mutations += 1;
            self.buffer_sizes.insert(self.array_buffer, size as GLint);
        }
        unsafe fn GetBufferParameteriv(
            &mut self,
            _target: GLenum,
            _pname: GLenum,
            params: *mut GLint,
        ) {
            self.queries += 1;
            *params = self
                .buffer_sizes
                .get(&self.array_buffer)
                .copied()
                .unwrap_or(0);
        }
        unsafe fn GenTextures(&mut self, n: GLsizei, textures: *mut GLuint) {
            self.mutations += 1;
            for i in 0..n as usize {
                self.next_id += 1;
                *textures.add(i) = self.next_id;
                self.live_textures.insert(self.next_id);
            }
        }
        unsafe fn IsTexture(&mut self, texture: GLuint) -> GLboolean {
            self.queries += 1;
            self.live_textures.contains(&texture) as GLboolean
        }
        unsafe fn ActiveTexture(&mut self, texture: GLenum) {
            self.mutations += 1;
            self.active_texture = texture;
        }
        unsafe fn BindTexture(&mut self, _target: GLenum, texture: GLuint) {
            self.mutations += 1;
            let u = self.tex_unit();
            self.tex_bindings[u] = texture;
        }
        unsafe fn TexParameteri(&mut self, _t: GLenum, _p: GLenum, _v: GLint) {
            self.mutations += 1;
        }
        unsafe fn TexImage2D(
            &mut self,
            _t: GLenum,
            _l: GLint,
            _ifmt: GLint,
            _w: GLsizei,
            _h: GLsizei,
            _b: GLint,
            _fmt: GLenum,
            _ty: GLenum,
            _px: *const GLvoid,
        ) {
            self.mutations += 1;
        }
        unsafe fn TexSubImage2D(
            &mut self,
            _t: GLenum,
            _l: GLint,
            _x: GLint,
            _y: GLint,
            _w: GLsizei,
            _h: GLsizei,
            _fmt: GLenum,
            _ty: GLenum,
            _px: *const GLvoid,
        ) {
            self.mutations += 1;
        }
        unsafe fn CopyTexSubImage2D(
            &mut self,
            _t: GLenum,
            _l: GLint,
            _xo: GLint,
            _yo: GLint,
            _x: GLint,
            _y: GLint,
            _w: GLsizei,
            _h: GLsizei,
        ) {
            self.draws_and_copies += 1;
        }
        unsafe fn GenFramebuffers(&mut self, n: GLsizei, fbs: *mut GLuint) {
            self.mutations += 1;
            for i in 0..n as usize {
                self.next_id += 1;
                *fbs.add(i) = self.next_id;
                self.live_fbos.insert(self.next_id);
            }
        }
        unsafe fn IsFramebuffer(&mut self, fb: GLuint) -> GLboolean {
            self.queries += 1;
            self.live_fbos.contains(&fb) as GLboolean
        }
        unsafe fn BindFramebuffer(&mut self, target: GLenum, fb: GLuint) {
            self.mutations += 1;
            if target == gles2::FRAMEBUFFER {
                self.framebuffer = fb;
            }
        }
        unsafe fn CreateShader(&mut self, _t: GLenum) -> GLuint {
            self.next_id += 1;
            self.next_id
        }
        unsafe fn ShaderSource(
            &mut self,
            _s: GLuint,
            _c: GLsizei,
            _str: *const *const GLchar,
            _len: *const GLint,
        ) {
        }
        unsafe fn CompileShader(&mut self, _s: GLuint) {}
        unsafe fn GetShaderiv(&mut self, _s: GLuint, _p: GLenum, params: *mut GLint) {
            *params = 1;
        }
        unsafe fn CreateProgram(&mut self) -> GLuint {
            self.next_id += 1;
            self.live_programs.insert(self.next_id);
            self.next_id
        }
        unsafe fn IsProgram(&mut self, p: GLuint) -> GLboolean {
            self.queries += 1;
            self.live_programs.contains(&p) as GLboolean
        }
        unsafe fn AttachShader(&mut self, _p: GLuint, _s: GLuint) {}
        unsafe fn BindAttribLocation(&mut self, _p: GLuint, _i: GLuint, _n: *const GLchar) {}
        unsafe fn LinkProgram(&mut self, _p: GLuint) {}
        unsafe fn GetProgramiv(&mut self, _p: GLuint, _pn: GLenum, params: *mut GLint) {
            *params = 1;
        }
        unsafe fn GetAttribLocation(&mut self, _p: GLuint, name: *const GLchar) -> GLint {
            let s = std::ffi::CStr::from_ptr(name).to_str().unwrap_or("");
            if s == "aPos" {
                6
            } else {
                7
            }
        }
        unsafe fn GetUniformLocation(&mut self, _p: GLuint, name: *const GLchar) -> GLint {
            let s = std::ffi::CStr::from_ptr(name).to_str().unwrap_or("");
            if s == "uTex" {
                1
            } else {
                2
            }
        }
        unsafe fn UseProgram(&mut self, p: GLuint) {
            self.mutations += 1;
            self.program = p;
        }
        unsafe fn Uniform1i(&mut self, _l: GLint, _v: GLint) {
            self.mutations += 1;
        }
        unsafe fn UniformMatrix4fv(
            &mut self,
            _l: GLint,
            _c: GLsizei,
            _t: GLboolean,
            _v: *const GLfloat,
        ) {
            self.mutations += 1;
        }
        unsafe fn GetVertexAttribiv(&mut self, index: GLuint, p: GLenum, params: *mut GLint) {
            self.queries += 1;
            *params = match p {
                0x8622 => self.attribs_enabled[index as usize] as GLint, // VERTEX_ATTRIB_ARRAY_ENABLED
                0x8623 => 2,                                             // VERTEX_ATTRIB_ARRAY_SIZE
                0x8624 => 4,                     // VERTEX_ATTRIB_ARRAY_STRIDE
                0x8625 => gles2::FLOAT as GLint, // VERTEX_ATTRIB_ARRAY_TYPE
                _ => 0,
            };
        }
        unsafe fn GetVertexAttribPointerv(
            &mut self,
            _index: GLuint,
            _pname: GLenum,
            pointer: *mut *mut GLvoid,
        ) {
            self.queries += 1;
            *pointer = std::ptr::null_mut();
        }
        unsafe fn EnableVertexAttribArray(&mut self, index: GLuint) {
            self.mutations += 1;
            self.attribs_enabled[index as usize] = true;
        }
        unsafe fn DisableVertexAttribArray(&mut self, index: GLuint) {
            self.mutations += 1;
            self.attribs_enabled[index as usize] = false;
        }
        unsafe fn VertexAttribPointer(
            &mut self,
            _i: GLuint,
            _s: GLint,
            _t: GLenum,
            _n: GLboolean,
            _st: GLsizei,
            _p: *const GLvoid,
        ) {
            self.mutations += 1;
        }
        unsafe fn Viewport(&mut self, x: GLint, y: GLint, w: GLsizei, h: GLsizei) {
            self.mutations += 1;
            self.viewport = [x, y, w, h];
        }
        unsafe fn ClearColor(&mut self, r: GLfloat, g: GLfloat, b: GLfloat, a: GLfloat) {
            self.mutations += 1;
            self.clear_color = [r, g, b, a];
        }
        unsafe fn ColorMask(&mut self, r: GLboolean, g: GLboolean, b: GLboolean, a: GLboolean) {
            self.mutations += 1;
            self.color_mask = [r, g, b, a];
        }
        unsafe fn DepthMask(&mut self, f: GLboolean) {
            self.mutations += 1;
            self.depth_mask = f;
        }
        unsafe fn StencilMask(&mut self, m: GLuint) {
            self.mutations += 1;
            self.stencil_mask = m as GLint;
        }
        unsafe fn Clear(&mut self, _mask: GLbitfield) {
            self.draws_and_copies += 1;
        }
        unsafe fn DrawArrays(&mut self, _mode: GLenum, _first: GLint, _count: GLsizei) {
            self.draws_and_copies += 1;
        }
    }

    #[test]
    fn present_es2_restores_state_and_benchmarks_calls() {
        invalidate_present_cache_for_context(999_001);
        let mut gles = CountingEs2Gles::new();
        let rot = crate::matrix::Matrix::<2>::identity();
        // Warmup frame (initializes cached objects & shader)
        unsafe {
            present_renderbuffer_es2(&mut gles, 1, 0, (0, 0, 960, 640), rot, None, false, false);
        }
        assert_eq!(gles.program, 3);
        assert_eq!(gles.array_buffer, 4);
        assert_eq!(gles.elem_buffer, 5);
        assert_eq!(gles.active_texture, gles2::TEXTURE0);
        assert_eq!(gles.tex_bindings[0], 7);
        assert_eq!(gles.framebuffer, 2);
        assert_eq!(gles.viewport, [0, 0, 960, 640]);
        assert_eq!(gles.clear_color, [0.1, 0.2, 0.3, 1.0]);
        assert!(gles.depth_test);
        assert!(!gles.stencil_test);
        assert!(gles.cull_face);
        assert!(!gles.blend);
        assert!(!gles.scissor_test);
        assert!(!gles.attribs_enabled[6]);
        assert!(!gles.attribs_enabled[7]);

        gles.reset_counts();
        unsafe {
            present_renderbuffer_es2(&mut gles, 1, 0, (0, 0, 960, 640), rot, None, false, false);
        }
        let q = gles.queries;
        let m = gles.mutations;
        let d = gles.draws_and_copies;

        let t0 = Instant::now();
        for _ in 0..50_000 {
            unsafe {
                present_renderbuffer_es2(
                    &mut gles,
                    1,
                    0,
                    (0, 0, 960, 640),
                    rot,
                    None,
                    false,
                    false,
                );
            }
        }
        let elapsed = t0.elapsed();
        eprintln!(
            "PRESENT_ES2 BENCH: queries/frame={q} mutations/frame={m} draws_copies/frame={d} total_gl/frame={} | 50k frames={:.2} ms ({:.2} us/frame)",
            q + m + d,
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1_000_000.0 / 50_000.0,
        );
    }
}
