// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u64)]
pub(crate) enum Api {
    Fixed = 1,
    Es2 = 2,
    Es3 = 3,
}

#[derive(Debug)]
pub(crate) struct Context {
    pub(crate) api: Api,
    pub(crate) sharegroup: u64,
    pub(crate) invalid_enum: bool,
}

impl Objc64Runtime {
    pub(super) fn init_eagl_context(
        &mut self,
        mem: &mut Mem64,
        receiver: u64,
        api: u64,
        group: u64,
    ) -> Result<u64, String> {
        let api = match api {
            1 => Api::Fixed,
            2 => Api::Es2,
            3 => Api::Es3,
            _ => return Ok(0),
        };
        let sharegroup = if group == 0 {
            let class = self
                .class_address("EAGLSharegroup")
                .ok_or("Missing EAGLSharegroup class")?;
            self.alloc_for_class(mem, class)?
        } else {
            self.retain_object(group);
            group
        };
        if let Some(old) = self.eagl_contexts.insert(
            receiver,
            Context {
                api,
                sharegroup,
                invalid_enum: false,
            },
        ) {
            self.release_object(mem, old.sharegroup);
        }
        Ok(receiver)
    }

    pub(crate) fn current_eagl_context(&self) -> u64 {
        let tid = crate::arm64_native::get_current_guest_tid();
        self.eagl_current.get(&tid).copied().unwrap_or(0)
    }

    pub(crate) fn current_eagl_state(&mut self) -> Option<&mut Context> {
        let id = self.current_eagl_context();
        self.eagl_contexts.get_mut(&id)
    }

    pub(super) fn set_current_eagl_context(&mut self, mem: &Mem64, context: u64) -> u64 {
        let tid = crate::arm64_native::get_current_guest_tid();
        if context == 0 {
            self.clear_eagl_binding(mem, tid);
        } else {
            if !self.eagl_contexts.contains_key(&context) {
                return 0;
            }
            if self.eagl_current.get(&tid) == Some(&context) {
                return 1;
            }
            self.retain_object(context);
            if let Some(old) = self.eagl_current.insert(tid, context) {
                self.release_object(mem, old);
            }
        }
        1
    }

    pub(crate) fn clear_eagl_binding(&mut self, mem: &Mem64, tid: u64) {
        if let Some(old) = self.eagl_current.remove(&tid) {
            self.release_object(mem, old);
        }
    }
}
