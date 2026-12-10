/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIPasteboard`.

use crate::frameworks::foundation::ns_string;
use crate::objc::{id, msg, nil, objc_classes, release, retain, ClassExports, HostObject};
use std::collections::HashMap;

#[derive(Default)]
pub struct State {
    named: HashMap<String, id>,
}

struct UIPasteboardHostObject {
    persistent: bool,
    items: HashMap<String, id>,
}
impl HostObject for UIPasteboardHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIPasteboard: NSObject

+ (id)generalPasteboard {
    let name = ns_string::get_static_str(env, "com.apple.UIKit.pboard.general");
    msg![env; this pasteboardWithName:name create:true]
}

+ (id)pasteboardWithName:(id)name create:(bool)create {
    let name = ns_string::to_rust_string(env, name).into_owned();
    if let Some(&board) = env.framework_state.uikit.ui_pasteboard.named.get(&name) {
        return board;
    }
    if !create {
        return nil;
    }
    // Named boards are private to this emulated process for now.
    let board = env.objc.alloc_object(
        this,
        Box::new(UIPasteboardHostObject {
            persistent: false,
            items: HashMap::new(),
        }),
        &mut env.mem,
    );
    env.framework_state.uikit.ui_pasteboard.named.insert(name, board);
    board
}

+ (())removePasteboardWithName:(id)name {
    let name = ns_string::to_rust_string(env, name).into_owned();
    if let Some(board) = env.framework_state.uikit.ui_pasteboard.named.remove(&name) {
        release(env, board);
    }
}

- (())dealloc {
    let items = std::mem::take(&mut env.objc.borrow_mut::<UIPasteboardHostObject>(this).items);
    for (_, val) in items {
        release(env, val);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

- (bool)isPersistent {
    env.objc.borrow::<UIPasteboardHostObject>(this).persistent
}

- (())setPersistent:(bool)persistent {
    env.objc.borrow_mut::<UIPasteboardHostObject>(this).persistent = persistent;
}

- (id)dataForPasteboardType:(id)pasteboard_type { // NSString *
    if pasteboard_type == nil {
        return nil;
    }
    let key = ns_string::to_rust_string(env, pasteboard_type).into_owned();
    env.objc
        .borrow::<UIPasteboardHostObject>(this)
        .items
        .get(&key)
        .copied()
        .unwrap_or(nil)
}

- (())setData:(id)data forPasteboardType:(id)pasteboard_type { // NSData *, NSString *
    if pasteboard_type == nil {
        return;
    }
    let key = ns_string::to_rust_string(env, pasteboard_type).into_owned();
    retain(env, data);
    let old = if data == nil {
        env.objc
            .borrow_mut::<UIPasteboardHostObject>(this)
            .items
            .remove(&key)
    } else {
        env.objc
            .borrow_mut::<UIPasteboardHostObject>(this)
            .items
            .insert(key, data)
    };
    if let Some(old) = old {
        release(env, old);
    }
}

- (id)valueForPasteboardType:(id)pasteboard_type { // NSString *
    msg![env; this dataForPasteboardType:pasteboard_type]
}

- (())setValue:(id)value forPasteboardType:(id)pasteboard_type {
    () = msg![env; this setData:value forPasteboardType:pasteboard_type];
}

- (id)string {
    let key = ns_string::get_static_str(env, "public.utf8-plain-text");
    msg![env; this dataForPasteboardType:key]
}

- (())setString:(id)value { // NSString *
    let key = ns_string::get_static_str(env, "public.utf8-plain-text");
    () = msg![env; this setData:value forPasteboardType:key];
}

- (id)pasteboardTypes {
    let keys: Vec<id> = env
        .objc
        .borrow::<UIPasteboardHostObject>(this)
        .items
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .map(|k| ns_string::from_rust_string(env, k))
        .collect();
    let arr = crate::frameworks::foundation::ns_array::from_vec(env, keys);
    crate::objc::autorelease(env, arr)
}

@end

};
