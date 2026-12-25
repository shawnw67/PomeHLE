//! Android `AHardwareBuffer` + `EGLImage` zero-copy drawable sharing.
//!
//! Each drawable slot owns one `AHardwareBuffer` that is imported both as a
//! Vulkan color-attachment/sampled `VkImage` (for the Vulkan render backend)
//! and as a GLES texture through `EGLImage` (for the existing DirectPresent
//! quad). No CPU readback is involved. All Android NDK/EGL entry points are
//! resolved with `dlopen`/`dlsym` so unsupported devices fall back cleanly.

use std::ffi::{c_void, CString};
use std::ptr;
use std::sync::OnceLock;

use ash::vk;

use super::vk_state::VkState;

const AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM: u32 = 1;
const AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE: u64 = 1 << 8;
const AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER: u64 = 1 << 9;

const EGL_NATIVE_BUFFER_ANDROID: u32 = 0x3140;
const EGL_IMAGE_PRESERVED_KHR: i32 = 0x30D2;
const EGL_NONE: i32 = 0x3038;

#[repr(C)]
struct AhbDesc {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
    stride: u32,
    rfu0: u32,
    rfu1: u64,
}

type AhbAllocateFn = unsafe extern "C" fn(*const AhbDesc, *mut *mut c_void) -> i32;
type AhbReleaseFn = unsafe extern "C" fn(*mut c_void);

struct AndroidApi {
    allocate: AhbAllocateFn,
    release: AhbReleaseFn,
}

type EglGetCurrentDisplayFn = unsafe extern "C" fn() -> *mut c_void;
type EglGetCurrentContextFn = unsafe extern "C" fn() -> *mut c_void;
type EglGetProcAddressFn = unsafe extern "C" fn(*const std::os::raw::c_char) -> *const c_void;
type EglCreateImageFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, *const i32) -> *mut c_void;
type EglDestroyImageFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
type GlEglImageTargetFn = unsafe extern "C" fn(u32, *mut c_void);
type EglGetErrorFn = unsafe extern "C" fn() -> i32;
type EglGetNativeClientBufferFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type EglQueryStringFn = unsafe extern "C" fn(*mut c_void, i32) -> *const std::os::raw::c_char;

#[derive(Clone, Copy)]
struct EglApi {
    get_current_display: EglGetCurrentDisplayFn,
    get_current_context: EglGetCurrentContextFn,
    create_image: EglCreateImageFn,
    destroy_image: Option<EglDestroyImageFn>,
    gl_egl_image_target_2d: GlEglImageTargetFn,
    get_error: Option<EglGetErrorFn>,
    query_string: Option<EglQueryStringFn>,
    get_native_client_buffer: Option<EglGetNativeClientBufferFn>,
}

fn dlopen_first(names: &[&str]) -> *mut c_void {
    for name in names {
        let Ok(c_name) = CString::new(*name) else {
            continue;
        };
        let handle = unsafe { libc::dlopen(c_name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        if !handle.is_null() {
            return handle;
        }
    }
    ptr::null_mut()
}

fn dlsym_typed<T: Copy>(handle: *mut c_void, name: &str) -> Option<T> {
    if handle.is_null() {
        return None;
    }
    let c_name = CString::new(name).ok()?;
    let ptr = unsafe { libc::dlsym(handle, c_name.as_ptr()) };
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
}

fn android_api() -> Option<&'static AndroidApi> {
    static API: OnceLock<Option<AndroidApi>> = OnceLock::new();
    API.get_or_init(|| {
        let handle = dlopen_first(&["libandroid.so"]);
        let allocate: AhbAllocateFn = dlsym_typed(handle, "AHardwareBuffer_allocate")?;
        let release: AhbReleaseFn = dlsym_typed(handle, "AHardwareBuffer_release")?;
        Some(AndroidApi { allocate, release })
    })
    .as_ref()
}

fn egl_api() -> Option<&'static EglApi> {
    static API: OnceLock<Option<EglApi>> = OnceLock::new();
    API.get_or_init(|| {
        let handle = dlopen_first(&["libEGL.so", "libEGL.so.1"]);
        let get_current_display: EglGetCurrentDisplayFn =
            dlsym_typed(handle, "eglGetCurrentDisplay")?;
        let get_current_context: EglGetCurrentContextFn =
            dlsym_typed(handle, "eglGetCurrentContext")?;
        // EGL 1.5 consumers may expose eglGetProcAddress through dlsym; prefer
        // libEGL's own symbol to resolve extension entry points.
        let get_proc: EglGetProcAddressFn = dlsym_typed(handle, "eglGetProcAddress")
            .or_else(|| dlsym_typed(handle, "eglGetProcAddressOES"))?;
        let create_image: EglCreateImageFn =
            dlsym_typed(handle, "eglCreateImageKHR").or_else(|| unsafe {
                let p = get_proc(c"eglCreateImageKHR".as_ptr());
                if p.is_null() {
                    None
                } else {
                    Some(std::mem::transmute_copy::<*const c_void, EglCreateImageFn>(
                        &p,
                    ))
                }
            })?;
        let destroy_image: Option<EglDestroyImageFn> = dlsym_typed(handle, "eglDestroyImageKHR")
            .or_else(|| unsafe {
                let p = get_proc(c"eglDestroyImageKHR".as_ptr());
                if p.is_null() {
                    None
                } else {
                    Some(std::mem::transmute_copy::<*const c_void, EglDestroyImageFn>(&p))
                }
            });
        let target_ptr = unsafe { get_proc(c"glEGLImageTargetTexture2DOES".as_ptr()) };
        if target_ptr.is_null() {
            return None;
        }
        let gl_egl_image_target_2d =
            unsafe { std::mem::transmute_copy::<*const c_void, GlEglImageTargetFn>(&target_ptr) };
        let get_error: Option<EglGetErrorFn> = dlsym_typed(handle, "eglGetError");
        let query_string: Option<EglQueryStringFn> = dlsym_typed(handle, "eglQueryString");
        let get_native_client_buffer: Option<EglGetNativeClientBufferFn> =
            dlsym_typed(handle, "eglGetNativeClientBufferANDROID").or_else(|| unsafe {
                let p = get_proc(c"eglGetNativeClientBufferANDROID".as_ptr());
                if p.is_null() {
                    None
                } else {
                    Some(std::mem::transmute_copy::<
                        *const c_void,
                        EglGetNativeClientBufferFn,
                    >(&p))
                }
            });
        Some(EglApi {
            get_current_display,
            get_current_context,
            create_image,
            destroy_image,
            gl_egl_image_target_2d,
            get_error,
            query_string,
            get_native_client_buffer,
        })
    })
    .as_ref()
}

/// One imported AHB slot: Vulkan image/view/memory plus the GLES texture
/// sampled by DirectPresent. Resource ownership stays here for process
/// lifetime (the pool is recreated only when the drawable size changes).
#[allow(dead_code)]
pub struct AhbSlot {
    pub buffer: *mut c_void,
    pub vk_image: vk::Image,
    pub vk_view: vk::ImageView,
    pub vk_memory: vk::DeviceMemory,
    pub gl_texture: u32,
    egl_image: *mut c_void,
}

impl AhbSlot {
    pub fn new(vk: &VkState, width: u32, height: u32) -> Result<Self, String> {
        let api = egl_api().ok_or("EGLImage/DirectPresent extensions unavailable")?;
        let display = unsafe { (api.get_current_display)() };
        let context = unsafe { (api.get_current_context)() };
        if display.is_null() || context.is_null() {
            return Err("no current EGL display/context for AHB import".into());
        }
        let ndk = android_api().ok_or("libandroid AHardwareBuffer API unavailable")?;
        let desc = AhbDesc {
            width: width.max(1),
            height: height.max(1),
            layers: 1,
            format: AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM,
            usage: AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER,
            stride: 0,
            rfu0: 0,
            rfu1: 0,
        };
        let mut buffer: *mut c_void = ptr::null_mut();
        let rc = unsafe { (ndk.allocate)(&desc, &mut buffer) };
        if rc != 0 || buffer.is_null() {
            return Err(format!("AHardwareBuffer_allocate failed: {rc}"));
        }
        let imported = match vk.import_ahb_image(buffer, width, height) {
            Ok(v) => v,
            Err(e) => {
                unsafe { (ndk.release)(buffer) };
                return Err(e);
            }
        };
        // EGL_ANDROID_image_native_buffer expects an EGLClientBuffer
        // (ANativeWindowBuffer*) obtained from the AHardwareBuffer, not the
        // AHardwareBuffer pointer itself.
        let client_buffer = match api.get_native_client_buffer {
            Some(f) => unsafe { f(buffer as *const c_void) },
            None => ptr::null_mut(),
        };
        if client_buffer.is_null() {
            vk.destroy_ahb_image(imported);
            return Err("eglGetNativeClientBufferANDROID returned null".into());
        }
        let attrs = [EGL_IMAGE_PRESERVED_KHR, 1, EGL_NONE];
        let mut egl_image = unsafe {
            (api.create_image)(
                display,
                ptr::null_mut(),
                EGL_NATIVE_BUFFER_ANDROID,
                client_buffer,
                attrs.as_ptr(),
            )
        };
        if egl_image.is_null() {
            let e1 = api.get_error.map(|f| unsafe { f() }).unwrap_or(-1);
            let attrs2 = [EGL_NONE];
            egl_image = unsafe {
                (api.create_image)(
                    display,
                    context,
                    EGL_NATIVE_BUFFER_ANDROID,
                    client_buffer,
                    attrs2.as_ptr(),
                )
            };
            let e2 = api.get_error.map(|f| unsafe { f() }).unwrap_or(-1);
            if egl_image.is_null() {
                let exts = api
                    .query_string
                    .map(|f| unsafe {
                        let p = f(display, 0x3055); // EGL_EXTENSIONS
                        if p.is_null() {
                            String::new()
                        } else {
                            std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
                        }
                    })
                    .unwrap_or_default();
                vk.destroy_ahb_image(imported);
                return Err(format!(
                    "eglCreateImageKHR(AHardwareBuffer) returned null (err={e1:#x}/{e2:#x}, display={display:p} ctx={context:p}, exts={exts})"
                ));
            }
        }
        use PomeHLE_gl_bindings::gles30 as gl;
        let mut gl_texture: u32 = 0;
        unsafe {
            // Clear any stale error so a successful path is not blamed on it.
            while gl::GetError() != gl::NO_ERROR {}
            gl::GenTextures(1, &mut gl_texture);
            if gl_texture == 0 {
                return Err("glGenTextures failed for AHB drawable".into());
            }
            gl::BindTexture(gl::TEXTURE_2D, gl_texture);
            (api.gl_egl_image_target_2d)(gl::TEXTURE_2D, egl_image);
            let err = gl::GetError();
            if err != gl::NO_ERROR {
                gl::BindTexture(gl::TEXTURE_2D, 0);
                gl::DeleteTextures(1, &gl_texture);
                if let Some(destroy) = api.destroy_image {
                    destroy(display, egl_image);
                }
                vk.destroy_ahb_image(imported);
                return Err(format!(
                    "glEGLImageTargetTexture2DOES failed: GL error {err:#x}"
                ));
            }
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::BindTexture(gl::TEXTURE_2D, 0);
        }
        Ok(Self {
            buffer,
            vk_image: imported.image,
            vk_view: imported.view,
            vk_memory: imported.memory,
            gl_texture,
            egl_image,
        })
    }
}

// Raw handles are only touched on the render thread that owns VkState/GL.
unsafe impl Send for AhbSlot {}

/// GL objects for the Android zero-copy AHB direct-present path: a tiny
/// textured-quad program that samples the Vulkan AHB drawable straight onto
/// the window's default framebuffer.
pub struct DirectPresent {
    program: u32,
    vao: u32,
    vbo: u32,
    u_tex: i32,
    u_flip: i32,
}

unsafe fn compile_gl_shader(source: &str, kind: u32) -> Result<u32, String> {
    use PomeHLE_gl_bindings::gles30 as gl;
    let shader = gl::CreateShader(kind);
    let c = std::ffi::CString::new(source).map_err(|_| "shader source contains NUL".to_string())?;
    let ptr = c.as_ptr();
    gl::ShaderSource(shader, 1, &ptr, std::ptr::null());
    gl::CompileShader(shader);
    let mut ok: i32 = 0;
    gl::GetShaderiv(shader, gl::COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut len: i32 = 0;
        gl::GetShaderiv(shader, gl::INFO_LOG_LENGTH, &mut len);
        let mut buf = vec![0u8; len.max(1) as usize];
        let mut written = 0i32;
        gl::GetShaderInfoLog(
            shader,
            buf.len() as i32,
            &mut written,
            buf.as_mut_ptr() as *mut _,
        );
        gl::DeleteShader(shader);
        return Err(String::from_utf8_lossy(&buf[..written.max(0) as usize]).into_owned());
    }
    Ok(shader)
}

pub fn init_direct_present() -> Result<DirectPresent, String> {
    use PomeHLE_gl_bindings::gles30 as gl;
    const VS: &str = "#version 300 es\n\
layout(location=0) in vec2 a_pos;\n\
out vec2 v_uv;\n\
uniform int u_flip;\n\
void main() {\n\
  vec2 uv = a_pos * 0.5 + 0.5;\n\
  v_uv = vec2(uv.x, u_flip != 0 ? 1.0 - uv.y : uv.y);\n\
  gl_Position = vec4(a_pos, 0.0, 1.0);\n\
}\n";
    const FS: &str = "#version 300 es\n\
precision mediump float;\n\
uniform sampler2D u_tex;\n\
in vec2 v_uv;\n\
out vec4 o_color;\n\
void main() { o_color = vec4(texture(u_tex, v_uv).rgb, 1.0); }\n";
    unsafe {
        let vs = compile_gl_shader(VS, gl::VERTEX_SHADER)?;
        let fs =
            compile_gl_shader(FS, gl::FRAGMENT_SHADER).inspect_err(|_| gl::DeleteShader(vs))?;
        let program = gl::CreateProgram();
        gl::AttachShader(program, vs);
        gl::AttachShader(program, fs);
        gl::LinkProgram(program);
        gl::DeleteShader(vs);
        gl::DeleteShader(fs);
        let mut ok: i32 = 0;
        gl::GetProgramiv(program, gl::LINK_STATUS, &mut ok);
        if ok == 0 {
            gl::DeleteProgram(program);
            return Err("direct present program link failed".into());
        }
        let (mut vao, mut vbo) = (0u32, 0u32);
        gl::GenVertexArrays(1, &mut vao);
        gl::GenBuffers(1, &mut vbo);
        gl::BindVertexArray(vao);
        gl::BindBuffer(gl::ARRAY_BUFFER, vbo);
        let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        gl::BufferData(
            gl::ARRAY_BUFFER,
            (verts.len() * 4) as _,
            verts.as_ptr() as *const _,
            gl::STATIC_DRAW,
        );
        gl::EnableVertexAttribArray(0);
        gl::VertexAttribPointer(0, 2, gl::FLOAT, gl::FALSE, 0, std::ptr::null());
        gl::BindVertexArray(0);
        gl::BindBuffer(gl::ARRAY_BUFFER, 0);
        let u_tex = gl::GetUniformLocation(program, c"u_tex".as_ptr());
        let u_flip = gl::GetUniformLocation(program, c"u_flip".as_ptr());
        Ok(DirectPresent {
            program,
            vao,
            vbo,
            u_tex,
            u_flip,
        })
    }
}

/// Blit the Vulkan AHB EGLImage texture straight onto the window back buffer.
pub unsafe fn draw_direct_present(
    state: &DirectPresent,
    texture: u32,
    drawable: (i32, i32),
    viewport: (i32, i32, i32, i32),
    flip_y: bool,
) {
    use PomeHLE_gl_bindings::gles30 as gl;
    gl::BindFramebuffer(gl::FRAMEBUFFER, 0);
    gl::Disable(gl::DEPTH_TEST);
    gl::Disable(gl::STENCIL_TEST);
    gl::Disable(gl::BLEND);
    gl::Disable(gl::SCISSOR_TEST);
    gl::Disable(gl::CULL_FACE);
    gl::ColorMask(gl::TRUE, gl::TRUE, gl::TRUE, gl::TRUE);
    gl::Viewport(0, 0, drawable.0, drawable.1);
    gl::ClearColor(0.0, 0.0, 0.0, 1.0);
    gl::Clear(gl::COLOR_BUFFER_BIT);
    gl::Viewport(viewport.0, viewport.1, viewport.2, viewport.3);

    gl::UseProgram(state.program);
    gl::ActiveTexture(gl::TEXTURE0);
    gl::BindTexture(gl::TEXTURE_2D, texture);
    gl::BindSampler(0, 0);
    gl::Uniform1i(state.u_tex, 0);
    gl::Uniform1i(state.u_flip, i32::from(flip_y));
    gl::BindVertexArray(state.vao);
    gl::DrawArrays(gl::TRIANGLE_STRIP, 0, 4);
    gl::BindVertexArray(0);
    gl::BindTexture(gl::TEXTURE_2D, 0);
    gl::UseProgram(0);
}
