// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use std::sync::{Arc, Weak};

// A native pthread may return without calling pthread_exit or being joined.
// Invalidate its binding at TLS teardown without re-entering the guest session.
thread_local! {
    static THREAD_LIFETIME: Arc<()> = Arc::new(());
}

#[derive(Debug)]
pub(super) struct Binding {
    thread: Weak<()>,
    context: u64,
}

impl Binding {
    fn current(context: u64) -> Self {
        Self {
            thread: THREAD_LIFETIME.with(Arc::downgrade),
            context,
        }
    }

    fn live(&self) -> bool {
        self.thread.strong_count() != 0
    }
}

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
        } else if self
            .objects
            .get(&group)
            .is_some_and(|class| class == "EAGLSharegroup")
        {
            group
        } else {
            return Ok(0);
        };
        // As with layers, guest containers may store addresses without a
        // matching ARC retain. Keep both objects in the session arena.
        self.eagl_contexts.insert(
            receiver,
            Context {
                api,
                sharegroup,
                invalid_enum: false,
            },
        );
        Ok(receiver)
    }

    #[cfg(target_os = "android")]
    pub(crate) fn eagl_group(&self, id: u64) -> Option<u64> {
        self.eagl_contexts.get(&id).map(|c| c.sharegroup)
    }

    pub(crate) fn current_eagl_context(&self) -> u64 {
        let tid = crate::arm64_native::get_current_guest_tid();
        self.eagl_current
            .get(&tid)
            .filter(|b| b.live())
            .map_or(0, |b| b.context)
    }

    pub(crate) fn current_eagl_state(&mut self) -> Option<&mut Context> {
        let id = self.current_eagl_context();
        self.eagl_contexts.get_mut(&id)
    }

    pub(super) fn set_current_eagl_context(&mut self, context: u64) -> u64 {
        let tid = crate::arm64_native::get_current_guest_tid();
        if context == 0 {
            self.clear_eagl_binding(tid);
        } else if !self.eagl_contexts.contains_key(&context) {
            return 0;
        } else if self.current_eagl_context() != context {
            self.eagl_current.retain(|_, binding| binding.live());
            self.eagl_current.insert(tid, Binding::current(context));
        }
        1
    }

    pub(crate) fn clear_eagl_binding(&mut self, tid: u64) {
        self.eagl_current.remove(&tid);
    }
}

#[test]
fn binding_expires_on_native_thread_return() {
    let binding = std::thread::spawn(|| {
        let binding = Binding::current(17);
        assert!(binding.live());
        binding
    })
    .join()
    .unwrap();
    assert!(!binding.live());
}
