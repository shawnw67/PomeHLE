/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Bridge from the window layer to `org.libsdl.app.PomeHleTextEdit` on Android.
//!
//! Keeps the live floating text preview bar synchronized with the active guest
//! text field/view (e.g. ARM64 UIKit `UITextView`/`UITextField` instances whose
//! UIKit layers are not composited over the guest GLES/Vulkan surface).
//!
//! Class and method IDs are resolved once on the main SDL thread via
//! [`populate_jni_cache`] using [`crate::android_jni`]. On non-Android targets
//! all functions are inert no-ops.

#[cfg(target_os = "android")]
mod imp {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_void};
    use std::sync::OnceLock;

    extern "C" {
        fn SDL_AndroidGetJNIEnv() -> *mut c_void;
    }

    /// `struct JNINativeInterface_` slot indices (see `jni.h`).
    mod slots {
        pub const FIND_CLASS: usize = 6;
        pub const EXCEPTION_OCCURRED: usize = 15;
        pub const EXCEPTION_CLEAR: usize = 17;
        pub const NEW_GLOBAL_REF: usize = 21;
        pub const DELETE_LOCAL_REF: usize = 23;
        pub const GET_STATIC_METHOD_ID: usize = 113;
        pub const CALL_STATIC_VOID_METHOD_A: usize = 143;
        pub const NEW_STRING: usize = 163;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union JValue {
        l: *mut c_void,
        z: u8,
        _pad: u64,
    }

    struct JniCache {
        class: *mut c_void,
        set_preview_text: *mut c_void,
    }

    // SAFETY: `class` is a JNI global reference and `set_preview_text` is a
    // process-lifetime `jmethodID`, both valid across threads until exit.
    unsafe impl Send for JniCache {}
    unsafe impl Sync for JniCache {}

    static CACHE: OnceLock<JniCache> = OnceLock::new();

    struct Jni {
        env: *mut c_void,
    }

    impl Jni {
        fn attach() -> Option<Self> {
            let env = unsafe { SDL_AndroidGetJNIEnv() };
            (!env.is_null()).then_some(Self { env })
        }

        fn slot<F>(&self, index: usize) -> Option<F> {
            unsafe { crate::android_jni::table_fn(self.env, index) }
        }

        fn clear_if_exception(&self) -> bool {
            let Some(occ): Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void> =
                self.slot(slots::EXCEPTION_OCCURRED)
            else {
                return false;
            };
            if unsafe { occ(self.env) }.is_null() {
                return false;
            }
            if let Some(clr) =
                self.slot::<unsafe extern "C" fn(*mut c_void)>(slots::EXCEPTION_CLEAR)
            {
                unsafe { clr(self.env) };
            }
            true
        }

        fn delete_local_ref(&self, obj: *mut c_void) {
            if obj.is_null() {
                return;
            }
            if let Some(del) =
                self.slot::<unsafe extern "C" fn(*mut c_void, *mut c_void)>(slots::DELETE_LOCAL_REF)
            {
                unsafe { del(self.env, obj) };
            }
        }
    }

    /// Resolve `org/libsdl/app/PomeHleTextEdit.setPreviewText` on the main SDL
    /// thread while the app class loader is reachable.
    pub fn populate_jni_cache() {
        if CACHE.get().is_some() {
            return;
        }
        let Some(jni) = Jni::attach() else {
            return;
        };
        let Some(find_class): Option<
            unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
        > = jni.slot(slots::FIND_CLASS) else {
            return;
        };
        let Some(new_global_ref): Option<
            unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
        > = jni.slot(slots::NEW_GLOBAL_REF) else {
            return;
        };
        let Some(get_static_mid): Option<
            unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *const c_char,
                *const c_char,
            ) -> *mut c_void,
        > = jni.slot(slots::GET_STATIC_METHOD_ID) else {
            return;
        };

        let class_name = CString::new("org/libsdl/app/PomeHleTextEdit").unwrap();
        let local = unsafe { find_class(jni.env, class_name.as_ptr()) };
        if jni.clear_if_exception() || local.is_null() {
            return;
        }
        let global = unsafe { new_global_ref(jni.env, local) };
        jni.delete_local_ref(local);
        if jni.clear_if_exception() || global.is_null() {
            return;
        }

        let method = CString::new("setPreviewText").unwrap();
        let sig = CString::new("(Ljava/lang/String;Z)V").unwrap();
        let mid = unsafe { get_static_mid(jni.env, global, method.as_ptr(), sig.as_ptr()) };
        if jni.clear_if_exception() || mid.is_null() {
            return;
        }
        let _ = CACHE.set(JniCache {
            class: global,
            set_preview_text: mid,
        });
    }

    /// Update the Android floating text preview bar (`Some(text)` to display,
    /// `None` to hide).
    pub fn set_preview(text: Option<&str>) {
        let Some(cache) = CACHE.get() else {
            return;
        };
        let Some(jni) = Jni::attach() else {
            return;
        };
        let Some(new_string): Option<
            unsafe extern "C" fn(*mut c_void, *const u16, c_int) -> *mut c_void,
        > = jni.slot(slots::NEW_STRING) else {
            return;
        };
        let Some(call_static_void): Option<
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const JValue),
        > = jni.slot(slots::CALL_STATIC_VOID_METHOD_A) else {
            return;
        };

        // Use JNI `NewString` (UTF-16) rather than `NewStringUTF` (Modified UTF-8)
        // so supplementary characters / CJK text never get mangled.
        let units: Vec<u16> = text.unwrap_or("").encode_utf16().collect();
        let js = unsafe { new_string(jni.env, units.as_ptr(), units.len() as c_int) };
        if jni.clear_if_exception() || js.is_null() {
            return;
        }
        let args = [
            JValue { l: js },
            JValue {
                z: u8::from(text.is_some()),
            },
        ];
        unsafe {
            call_static_void(jni.env, cache.class, cache.set_preview_text, args.as_ptr());
        }
        jni.clear_if_exception();
        jni.delete_local_ref(js);
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    pub fn populate_jni_cache() {}
    pub fn set_preview(_text: Option<&str>) {}
}

pub use imp::{populate_jni_cache, set_preview};
