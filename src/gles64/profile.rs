// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The host's ES 3.x driver runs both programmable EAGL profiles. A game
//! selects its shader dialect and entry points using the bound guest context.
use super::*;
use crate::objc64::{eagl::Api, Objc64Runtime};

const VERSION: u32 = 0x1f02;
const SHADING_LANGUAGE_VERSION: u32 = 0x8b8c;
const MAJOR_VERSION: u32 = 0x821b;
const MINOR_VERSION: u32 = 0x821c;

// An ES2 EAGLContext is backed by the same native ES3 driver as ES3.
// Match ES2 EAGL state queries, including support that is not apparent
// from the ES2 headers (e.g. MAX_TEXTURE_LOD_BIAS). Keep APPLE and OES aliases.
fn es3_only_state(key: u32) -> bool {
    use PomeHLE_gl_bindings::gles30 as es;
    matches!(key, es::DRAW_BUFFER0..=es::DRAW_BUFFER15)
        || matches!(
            key,
            MAJOR_VERSION
                | MINOR_VERSION
                | es::NUM_EXTENSIONS
                | es::MAX_3D_TEXTURE_SIZE
                | es::MAX_ARRAY_TEXTURE_LAYERS
                | es::TEXTURE_BINDING_3D
                | es::TEXTURE_BINDING_2D_ARRAY
                | es::SAMPLER_BINDING
                | es::UNIFORM_BUFFER_BINDING
                | es::MAX_UNIFORM_BUFFER_BINDINGS
                | es::MAX_UNIFORM_BLOCK_SIZE
                | es::UNIFORM_BUFFER_OFFSET_ALIGNMENT
                | es::MAX_VERTEX_UNIFORM_BLOCKS
                | es::MAX_FRAGMENT_UNIFORM_BLOCKS
                | es::MAX_COMBINED_UNIFORM_BLOCKS
                | es::MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS
                | es::MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS
                | es::MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS
                | es::MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS
                | es::MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS
                | es::TRANSFORM_FEEDBACK_BINDING
                | es::TRANSFORM_FEEDBACK_BUFFER_BINDING
                | es::TRANSFORM_FEEDBACK_ACTIVE
                | es::TRANSFORM_FEEDBACK_PAUSED
                | es::RASTERIZER_DISCARD
                | es::PRIMITIVE_RESTART_FIXED_INDEX
                | es::PIXEL_PACK_BUFFER_BINDING
                | es::PIXEL_UNPACK_BUFFER_BINDING
                | es::COPY_READ_BUFFER_BINDING
                | es::COPY_WRITE_BUFFER_BINDING
                | es::PACK_ROW_LENGTH
                | es::PACK_SKIP_ROWS
                | es::PACK_SKIP_PIXELS
                | es::UNPACK_ROW_LENGTH
                | es::UNPACK_SKIP_ROWS
                | es::UNPACK_SKIP_PIXELS
                | es::UNPACK_IMAGE_HEIGHT
                | es::UNPACK_SKIP_IMAGES
                | es::MAX_DRAW_BUFFERS
                | es::READ_BUFFER
                | es::MIN_PROGRAM_TEXEL_OFFSET
                | es::MAX_PROGRAM_TEXEL_OFFSET
                | es::NUM_PROGRAM_BINARY_FORMATS
                | es::PROGRAM_BINARY_FORMATS
                | es::MAX_VERTEX_OUTPUT_COMPONENTS
                | es::MAX_FRAGMENT_INPUT_COMPONENTS
                | es::MAX_VARYING_COMPONENTS
                | es::MAX_FRAGMENT_UNIFORM_COMPONENTS
                | es::MAX_VERTEX_UNIFORM_COMPONENTS
                | es::MAX_ELEMENT_INDEX
                | es::MAX_ELEMENTS_VERTICES
                | es::MAX_ELEMENTS_INDICES
        )
}

#[cfg(target_os = "android")]
#[derive(Default)]
pub(super) struct LocalState {
    pub(super) drawable: programmable::Drawable,
    arrays: programmable::ClientArrays,
    invalid_enum: bool,
    invalid_value: bool,
}

impl Gles64 {
    #[cfg(target_os = "android")]
    pub(crate) fn bind_guest_context(&mut self, objc: &Objc64Runtime, id: u64) -> bool {
        if self.programmable.is_none() {
            return true;
        }
        let group = if id == 0 {
            0
        } else if let Some(g) = objc.eagl_group(id) {
            g
        } else {
            return false;
        };
        let old = objc.current_eagl_context();
        if old != 0 && old != id && self.presented && self.presented_by == old {
            self.activate(old);
            if android_host_egl::ensure().is_err() || !self.stage_pending() {
                return false;
            }
        }
        if !self.contexts.bind(id, group) {
            return false;
        }
        self.activate(id);
        true
    }

    // GL driver state follows EGL. Move the emulator's associated state
    // as well, including when guest threads alternate on the session lock.
    #[cfg(target_os = "android")]
    pub(crate) fn activate(&mut self, id: u64) {
        if self.active_guest == id {
            return;
        }
        let Some(drawable) = self.programmable.as_mut() else {
            return;
        };
        let mut state = self.saved_state.remove(&id).unwrap_or_default();
        std::mem::swap(drawable, &mut state.drawable);
        std::mem::swap(&mut self.client_arrays, &mut state.arrays);
        std::mem::swap(&mut self.pending_invalid_enum, &mut state.invalid_enum);
        std::mem::swap(&mut self.pending_invalid_value, &mut state.invalid_value);
        self.saved_state.insert(self.active_guest, state);
        self.active_guest = id;
    }
    pub(crate) fn handle_in_context(
        &mut self,
        objc: &mut Objc64Runtime,
        name: &str,
        args: &[u64],
        floats: &[f32],
        stack: &[u64],
        mem: &mut Mem64,
    ) -> Result<u64, String> {
        #[cfg(target_os = "android")]
        let programmable = {
            self.activate(objc.current_eagl_context());
            self.programmable.is_some()
        };
        #[cfg(not(target_os = "android"))]
        let programmable = false;
        if programmable && name.starts_with("glGet") {
            if let Some(context) = objc.current_eagl_state() {
                if let Some(result) = self.profile_query(context, name, args, mem)? {
                    self.calls += 1;
                    return Ok(result);
                }
            }
        }
        self.handle(name, args, floats, stack, mem)
    }

    fn profile_query(
        &self,
        context: &mut crate::objc64::eagl::Context,
        name: &str,
        args: &[u64],
        mem: &mut Mem64,
    ) -> Result<Option<u64>, String> {
        let index = match context.api {
            Api::Fixed => return Ok(None),
            Api::Es2 => 0,
            Api::Es3 => 1,
        };
        if name == "glGetError" && std::mem::take(&mut context.invalid_enum) {
            return Ok(Some(0x0500));
        }
        let Some(&key) = args.first() else {
            return Ok(None);
        };
        let key = key as u32;
        if name == "glGetString" {
            return Ok(match key {
                VERSION => Some(self.version_strings[index][0]),
                SHADING_LANGUAGE_VERSION => Some(self.version_strings[index][1]),
                _ => None,
            });
        }
        if !matches!(
            name,
            "glGetIntegerv" | "glGetInteger64v" | "glGetBooleanv" | "glGetFloatv"
        ) {
            return Ok(None);
        }
        if context.api == Api::Es2 && es3_only_state(key) {
            // Invalid queries must not touch guest memory or clear another context's error.
            context.invalid_enum = true;
            return Ok(Some(0));
        }
        // On iOS, ES2 exposes the single colour attachment even though
        // MAX_DRAW_BUFFERS is invalid. Do not expose the native ES3 MRT limit.
        let value = match (context.api, key) {
            (Api::Es2, PomeHLE_gl_bindings::gles30::MAX_COLOR_ATTACHMENTS) => 1u32,
            (Api::Es3, MAJOR_VERSION) => 3,
            (Api::Es3, MINOR_VERSION) => 0,
            _ => return Ok(None),
        };
        let ptr = *args.get(1).ok_or("Missing GL state output")?;
        match name {
            "glGetBooleanv" => mem.write_u8(ptr, u8::from(value != 0)),
            "glGetFloatv" => mem.write_u32(ptr, (value as f32).to_bits()),
            "glGetInteger64v" => mem.write_u64(ptr, u64::from(value)),
            _ => mem.write_u32(ptr, value),
        }
        .ok_or_else(|| format!("Unmapped {name} output at {ptr:#x}"))?;
        Ok(Some(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objc64::eagl::Context;
    use PomeHLE_gl_bindings::gles30 as es;

    #[test]
    fn es2_profile_rejects_es3_state_only_in_the_calling_context() {
        let mut mem = Mem64::new();
        const OUT: u64 = 0x1_0040_0000;
        mem.map_zeroed_range(OUT, 0x10000).unwrap();
        let gles = Gles64::new(&mut mem).unwrap();
        mem.write_u64(OUT, u64::MAX).unwrap();
        let context = |api| Context {
            api,
            sharegroup: 1,
            invalid_enum: false,
        };
        let mut a = context(Api::Es2);
        let mut b = context(Api::Es2);
        let mut c = context(Api::Es3);
        let mut query = |ctx: &mut Context, name: &str, key: u32| {
            gles.profile_query(ctx, name, &[u64::from(key), OUT], &mut mem)
                .unwrap()
        };
        for name in [
            "glGetIntegerv",
            "glGetFloatv",
            "glGetBooleanv",
            "glGetInteger64v",
        ] {
            for key in [
                es::NUM_EXTENSIONS,
                es::UNIFORM_BUFFER_BINDING,
                es::DRAW_BUFFER3,
                es::TRANSFORM_FEEDBACK_PAUSED,
                es::PIXEL_UNPACK_BUFFER_BINDING,
            ] {
                assert_eq!(query(&mut a, name, key), Some(0));
                assert_eq!(query(&mut c, name, key), None);
                assert_eq!(query(&mut b, "glGetError", 0), None);
                assert_eq!(
                    query(&mut a, "glGetError", 0),
                    Some(es::INVALID_ENUM.into())
                );
                assert_eq!(query(&mut a, "glGetError", 0), None);
            }
            for key in [
                es::VERTEX_ARRAY_BINDING,
                es::MAX_SAMPLES,
                es::MAX_TEXTURE_LOD_BIAS,
                es::FRAMEBUFFER_BINDING,
                es::READ_FRAMEBUFFER_BINDING,
                es::MAX_SERVER_WAIT_TIMEOUT,
                es::FRAGMENT_SHADER_DERIVATIVE_HINT,
                es::PACK_ALIGNMENT,
            ] {
                assert_eq!(query(&mut a, name, key), None);
            }
        }
        assert_eq!(query(&mut a, "glGetProgramiv", es::NUM_EXTENSIONS), None);
        assert_eq!(
            query(&mut c, "glGetInteger64v", es::MAX_COLOR_ATTACHMENTS),
            None
        );
        assert_eq!(mem.read_u64(OUT), Some(u64::MAX));
        assert_eq!(
            gles.profile_query(
                &mut a,
                "glGetInteger64v",
                &[es::MAX_COLOR_ATTACHMENTS.into(), OUT],
                &mut mem
            )
            .unwrap(),
            Some(0)
        );
        assert_eq!(mem.read_u64(OUT), Some(1));
    }
}
