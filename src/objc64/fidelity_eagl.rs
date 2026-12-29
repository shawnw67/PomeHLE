// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::arm64_native::{get_current_guest_tid, set_current_guest_tid};

/// Send the same EAGL messages as the iPhone probe. Interleave two guest
/// thread IDs deterministically, keeping the Objective-C runtime shared.
pub(crate) fn capture(
    mut report: impl FnMut(&str, [u64; 4], &mut Objc64Runtime),
) -> Result<(), String> {
    struct Restore(u64);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_current_guest_tid(self.0);
        }
    }
    let _restore = Restore(get_current_guest_tid());
    set_current_guest_tid(1);
    let mut mem = Mem64::new();
    let mut rt = Objc64Runtime::new(&mut mem)?;
    rt.register_hle_class("NSObject", None)?;
    let class = rt.register_hle_class("EAGLContext", Some("NSObject"))?;
    rt.register_hle_class("EAGLSharegroup", Some("NSObject"))?;
    let mut send = |rt: &mut Objc64Runtime, object, name: &str, args: &[u64]| {
        let sel = rt.intern_selector(&mut mem, name)?;
        rt.msg_send(&mut mem, object, sel, args)
    };
    macro_rules! report {
        ($key:literal, $values:expr $(,)?) => {{
            let values = $values;
            report($key, values, &mut rt);
        }};
    }
    let a = send(&mut rt, class, "alloc", &[])?;
    let a = send(&mut rt, a, "initWithAPI:", &[3])?;
    let b = send(&mut rt, class, "alloc", &[])?;
    let b = send(&mut rt, b, "initWithAPI:", &[2])?;
    assert_ne!(send(&mut rt, class, "setCurrentContext:", &[a])?, 0);
    let current = send(&mut rt, class, "currentContext", &[])?;
    report!(
        "apis",
        [
            send(&mut rt, a, "API", &[])?,
            send(&mut rt, b, "API", &[])?,
            u64::from(current == a),
            send(&mut rt, current, "API", &[])?,
        ],
    );
    let ga = send(&mut rt, a, "sharegroup", &[])?;
    let gb = send(&mut rt, b, "sharegroup", &[])?;
    report!(
        "groups",
        [
            ga != 0,
            gb != 0,
            ga == send(&mut rt, a, "sharegroup", &[])?,
            ga != gb,
        ]
        .map(u64::from),
    );
    let c = send(&mut rt, class, "alloc", &[])?;
    let c = send(&mut rt, c, "initWithAPI:sharegroup:", &[3, ga])?;
    let gc = send(&mut rt, c, "sharegroup", &[])?;
    report!(
        "shared",
        [
            u64::from(c != 0),
            send(&mut rt, c, "API", &[])?,
            u64::from(gc != 0 && gc == ga),
            send(&mut rt, b, "API", &[])?,
        ],
    );
    set_current_guest_tid(2);
    let empty = send(&mut rt, class, "currentContext", &[])? == 0;
    let bound = send(&mut rt, class, "setCurrentContext:", &[c])? != 0
        && send(&mut rt, class, "currentContext", &[])? == c;
    let cleared = send(&mut rt, class, "setCurrentContext:", &[0])? != 0
        && send(&mut rt, class, "currentContext", &[])? == 0;
    set_current_guest_tid(1);
    report!(
        "thread",
        [
            empty,
            bound,
            cleared,
            send(&mut rt, class, "currentContext", &[])? == a,
        ]
        .map(u64::from),
    );
    let ok = send(&mut rt, class, "setCurrentContext:", &[b])?;
    let current = send(&mut rt, class, "currentContext", &[])?;
    report!(
        "switch",
        [
            ok,
            u64::from(current == b),
            send(&mut rt, current, "API", &[])?,
            send(&mut rt, a, "API", &[])?,
        ],
    );
    let reset = send(&mut rt, class, "setCurrentContext:", &[0])? != 0
        && send(&mut rt, class, "currentContext", &[])? == 0;
    let set = send(&mut rt, class, "setCurrentContext:", &[a])?;
    report!(
        "restore",
        [
            u64::from(reset),
            set,
            u64::from(send(&mut rt, class, "currentContext", &[])? == a),
            send(&mut rt, b, "API", &[])?,
        ],
    );
    Ok(())
}

#[test]
fn context_messages_match_iphone() {
    let reference = include_str!("../../tests/metal_fidelity/ios-27.3-a20-pro.txt");
    let mut errors = vec![];
    capture(|name, [a, b, c, d], _| {
        let key = format!("case=es3_context_{name} value=");
        let actual = format!("{a},{b},{c},{d}");
        let expected = reference
            .lines()
            .find_map(|row| row.split_once(&key))
            .unwrap()
            .1
            .rsplit_once(',')
            .unwrap()
            .0;
        if actual != expected {
            errors.push(format!("{name}: got {actual}, iOS {expected}"));
        }
    })
    .unwrap();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn context_survives_guest_storage_and_rebinding() -> Result<(), String> {
    let mut mem = Mem64::new();
    let mut rt = Objc64Runtime::new(&mut mem)?;
    rt.register_hle_class("NSObject", None)?;
    let class = rt.register_hle_class("EAGLContext", Some("NSObject"))?;
    rt.register_hle_class("EAGLSharegroup", Some("NSObject"))?;
    let mut send = |object, name: &str, args: &[u64]| {
        let sel = rt.intern_selector(&mut mem, name)?;
        rt.msg_send(&mut mem, object, sel, args)
    };
    let a = send(class, "alloc", &[])?;
    assert_eq!(send(a, "initWithAPI:", &[3, 0xdeadbeef])?, a);
    let group = send(a, "sharegroup", &[])?;
    assert!(![0, a, 0xdeadbeef].contains(&group));
    let b = send(class, "alloc", &[])?;
    assert_eq!(send(b, "initWithAPI:sharegroup:", &[3, group])?, b);
    send(a, "release", &[])?;
    for ctx in [b, b, 0, a] {
        assert_eq!(send(class, "setCurrentContext:", &[ctx])?, 1);
        assert_eq!(send(class, "currentContext", &[])?, ctx);
    }
    assert_eq!(send(class, "setCurrentContext:", &[group])?, 0);
    assert_eq!(send(class, "currentContext", &[])?, a);
    assert_eq!(send(b, "sharegroup", &[])?, group);
    Ok(())
}
