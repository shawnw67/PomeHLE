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
        if !matches!(key, MAJOR_VERSION | MINOR_VERSION)
            || !matches!(
                name,
                "glGetIntegerv" | "glGetInteger64v" | "glGetBooleanv" | "glGetFloatv"
            )
        {
            return Ok(None);
        }
        if context.api == Api::Es2 {
            // The ES2 profile does not define either query. Leave the output alone.
            context.invalid_enum = true;
            return Ok(Some(0));
        }
        let ptr = *args.get(1).ok_or("Missing GL version output")?;
        let value = if key == MAJOR_VERSION { 3u32 } else { 0 };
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
