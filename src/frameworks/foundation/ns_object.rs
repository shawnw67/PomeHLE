/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSObject`, the root of most class hierarchies in Objective-C.
//!
//! Resources:
//! - Apple's [Advanced Memory Management Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/MemoryMgmt/Articles/MemoryMgmt.html)
//!   explains how reference counting works. Note that we are interested in what
//!   it calls "manual retain-release", not ARC.
//! - Apple's [Key-Value Coding Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/KeyValueCoding/SearchImplementation.html)
//!   explains the algorithm `setValue:forKey:` should follow.
//!
//! See also: [crate::objc], especially the `objects` module.

use super::ns_string::{from_rust_string, to_rust_string};
use super::{NSTimeInterval, NSUInteger};
use crate::abi::CallFromHost;
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::foundation::ns_run_loop::{
    add_perform_request, cancel_perform_requests, run_loop_for_thread,
};
use crate::frameworks::foundation::ns_thread::{detach_new_thread_inner, thread_id_for_ns_thread};
use crate::libc::semaphore::{host_destroy_semaphore, sem_wait};
use crate::mem::{ConstPtr, ConstVoidPtr, MutPtr, MutVoidPtr};
use crate::objc::{
    autorelease, class_conformsToProtocol, class_get_method_imp_ptr, id, msg, msg_class, msg_send,
    msg_send_no_type_checking, nil, objc_classes, release, retain, Class, ClassExports, NSZonePtr,
    ObjC, TrivialHostObject, IMP, SEL,
};
use crate::Environment;
use std::any::TypeId;

pub const NSKeyValueChangeKindKey: &str = "kind";
pub const NSKeyValueChangeNewKey: &str = "new";
pub const NSKeyValueChangeOldKey: &str = "old";
pub const NSKeyValueChangeIndexesKey: &str = "indexes";
pub const NSKeyValueChangeNotificationIsPriorKey: &str = "notificationIsPrior";

pub const CONSTANTS: ConstantExports = &[
    (
        "_NSKeyValueChangeKindKey",
        HostConstant::NSString(NSKeyValueChangeKindKey),
    ),
    (
        "_NSKeyValueChangeNewKey",
        HostConstant::NSString(NSKeyValueChangeNewKey),
    ),
    (
        "_NSKeyValueChangeOldKey",
        HostConstant::NSString(NSKeyValueChangeOldKey),
    ),
    (
        "_NSKeyValueChangeIndexesKey",
        HostConstant::NSString(NSKeyValueChangeIndexesKey),
    ),
    (
        "_NSKeyValueChangeNotificationIsPriorKey",
        HostConstant::NSString(NSKeyValueChangeNotificationIsPriorKey),
    ),
];

/// Run the constructors of an object's C++ ivars, like the iPhone OS runtime
/// does when allocating an object (the compiler generates a `.cxx_construct`
/// method for each class with such ivars). Returns nil if one fails.
fn cxx_construct(env: &mut Environment, object: id) -> id {
    if object == nil {
        return nil;
    }
    let Some(sel) = env.objc.lookup_selector(".cxx_construct") else {
        return object;
    };
    let class = ObjC::read_isa(object, &env.mem);
    for imp in env.objc.own_guest_implementations(class, sel) {
        let result: id = imp.call_from_host(env, (object, sel));
        if result == nil {
            return nil;
        }
    }
    object
}

/// Run the destructors of an object's C++ ivars (see [cxx_construct]), from
/// the subclass up.
fn cxx_destruct(env: &mut Environment, object: id) {
    let Some(sel) = env.objc.lookup_selector(".cxx_destruct") else {
        return;
    };
    let class = ObjC::read_isa(object, &env.mem);
    for imp in env
        .objc
        .own_guest_implementations(class, sel)
        .into_iter()
        .rev()
    {
        let () = imp.call_from_host(env, (object, sel));
    }
}

/// `NSCopyObject(id object, NSUInteger extraBytes, NSZone *zone)`.
///
/// Per Apple's Objective-C Runtime Utilities documentation, NSCopyObject
/// "Creates an exact copy of an object." It allocates a new instance of the
/// same class as `object` (plus `extraBytes` of trailing storage) and copies
/// the original instance's bytes into it, returning the new instance. The
/// copy is shallow — object-pointer ivars are duplicated as raw pointers —
/// so classes that build their `-copyWithZone:` on top of NSCopyObject are
/// responsible for retaining any owned ivars themselves. The `zone` argument is
/// obsolete on modern runtimes and is ignored. NSCopyObject is deprecated but
/// plenty of shipping iPhone OS apps still call it from their `-copyWithZone:`
/// implementations.
fn NSCopyObject(
    env: &mut Environment,
    object: id,
    extra_bytes: NSUInteger,
    _zone: NSZonePtr,
) -> id {
    env.objc.object_copy(object, extra_bytes, &mut env.mem)
}

/// Exports `NSCopyObject` for the dynamic linker. `NSAllocateObject` is
/// already exported from `ns_file_manager::FUNCTIONS` — do not duplicate it
/// here or the linker will see two definitions for the same symbol.
pub const FUNCTIONS: FunctionExports = &[export_c_func!(NSCopyObject(_, _, _))];

/// Extract the Objective-C type encoding character of the first explicit
/// argument (index 2, after `self` `@` and `_cmd` `:`) from a method
/// signature like
/// `"v12@0:4c8"`.
fn kvc_setter_arg_type(sig: &str) -> Option<u8> {
    let after_colon = sig.split_once(':')?.1;
    after_colon.bytes().find(|b| !b.is_ascii_digit())
}

fn invoke_kvc_setter(env: &mut Environment, this: id, class: Class, sel: SEL, value: id) {
    let arg_type = env
        .objc
        .class_get_method_signature(class, sel)
        .and_then(|&ptr| env.mem.cstr_at_utf8(ptr).ok())
        .and_then(kvc_setter_arg_type);
    let is_ns_number = if value != nil {
        let value_class = msg![env; value class];
        let ns_number_class = env.objc.get_known_class("NSNumber", &mut env.mem);
        env.objc.class_is_subclass_of(value_class, ns_number_class)
    } else {
        false
    };
    if is_ns_number {
        match arg_type {
            Some(b'c' | b'B') => {
                let v: bool = msg![env; value boolValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'C') => {
                let v: u8 = msg![env; value unsignedCharValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b's') => {
                let v: i16 = msg![env; value shortValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'S') => {
                let v: u16 = msg![env; value unsignedShortValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'i' | b'l') => {
                let v: i32 = msg![env; value intValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'I' | b'L') => {
                let v: u32 = msg![env; value unsignedIntValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'q') => {
                let v: i64 = msg![env; value longLongValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'Q') => {
                let v: u64 = msg![env; value unsignedLongLongValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'f') => {
                let v: f32 = msg![env; value floatValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            Some(b'd') => {
                let v: f64 = msg![env; value doubleValue];
                () = msg_send(env, (this, sel, v));
                return;
            }
            _ => {}
        }
    }
    () = msg_send(env, (this, sel, value));
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSObject

+ (id)alloc {
    let object: id = msg![env; this allocWithZone:(MutVoidPtr::null())];
    cxx_construct(env, object)
}
+ (id)allocWithZone:(NSZonePtr)_zone { // struct _NSZone*
    log_dbg!("[{:?} allocWithZone:]", this);
    env.objc.alloc_object(this, Box::new(TrivialHostObject), &mut env.mem)
}

+ (id)new {
    let new_object: id = msg![env; this alloc];
    msg![env; new_object init]
}

+ (Class)class {
    this
}
+ (Class)superclass {
    env.objc.get_superclass(this)
}
+ (id)self {
    this
}
+ (bool)isSubclassOfClass:(Class)class {
    env.objc.class_is_subclass_of(this, class)
}

// See the instance method section for the normal versions of these.
+ (id)retain {
    this // classes are not refcounted
}
+ (())release {
    // classes are not refcounted
}
+ (())autorelease {
    // classes are not refcounted
}
+ (id)copy {
    this
}
+ (id)copyWithZone:(NSZonePtr)_zone {
    this
}
+ (id)mutableCopy {
    this
}
+ (id)mutableCopyWithZone:(NSZonePtr)_zone {
    this
}

+ (bool)instancesRespondToSelector:(SEL)selector {
    env.objc.class_has_method(this, selector)
}

+ (())cancelPreviousPerformRequestsWithTarget:(id)target selector:(SEL)selector object:(id)arg {
    let run_loop: id = msg_class![env; NSRunLoop currentRunLoop];
    cancel_perform_requests(env, run_loop, target, selector, arg);
}

+ (bool)accessInstanceVariablesDirectly {
    true
}

+ (id)description {
    let name = env.objc.get_class_name(this);
    let str = from_rust_string(env, name.to_string());
    autorelease(env, str)
}

+ (id)debugDescription {
    msg![env; this description]
}

+ (id)instanceMethodSignatureForSelector:(SEL)sel {
    // TODO: support `host` method signatures
    let sig = *env.objc.class_get_method_signature(this, sel).unwrap();
    log_dbg!("instanceMethodSignatureForSelector: '{}' -> {:?}", sel.as_str(&env.mem), env.mem.cstr_at_utf8(sig));
    msg_class![env; NSMethodSignature signatureWithObjCTypes:sig]
}

+ (bool)conformsToProtocol:(id)protocol {
    class_conformsToProtocol(env, this, protocol)
}

+ (ConstVoidPtr)instanceMethodForSelector:(SEL)sel {
    class_get_method_imp_ptr(env, this, sel)
}

+ (())initialize {
    // Do nothing
}

- (id)init {
    this
}

- (NSUInteger)retainCount {
    env.objc.get_refcount(this).into()
}

- (id)retain {
    log_dbg!("[{:?} retain]", this);
    env.objc.increment_refcount(this);
    this
}
- (())release {
    log_dbg!("[{:?} release]", this);
    if env.objc.decrement_refcount(this) {
        () = msg![env; this dealloc];
    }
}
- (id)autorelease {
    () = msg_class![env; NSAutoreleasePool addObject:this];
    this
}

- (())dealloc {
    log_dbg!("[{:?} dealloc]", this);
    cxx_destruct(env, this);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (Class)class {
    ObjC::read_isa(this, &env.mem)
}
- (Class)superclass {
    let this_class: Class = msg![env; this class];
    env.objc.get_superclass(this_class)
}
- (id)self {
    this
}
- (bool)isMemberOfClass:(Class)class {
    let this_class: Class = msg![env; this class];
    class == this_class
}
- (bool)isKindOfClass:(Class)class {
    let this_class: Class = msg![env; this class];
    env.objc.class_is_subclass_of(this_class, class)
}

- (NSUInteger)hash {
    this.to_bits()
}

// To not confuse with isEqualTo:, which is
// a category of NSWhoseSpecifier!
// Reference https://nshipster.com/equality
- (bool)isEqual:(id)other {
    this == other
}

- (id)description {
    let class = ObjC::read_isa(this, &env.mem);
    let name = env.objc.get_class_name(class);
    let description = from_rust_string(env, format!("<{}: {:?}>", name, this));
    autorelease(env, description)
}

- (id)debugDescription {
    msg![env; this description]
}

// Helper for NSCopying
- (id)copy {
    msg![env; this copyWithZone:(MutVoidPtr::null())]
}

// Helper for NSMutableCopying
- (id)mutableCopy {
    msg![env; this mutableCopyWithZone:(MutVoidPtr::null())]
}

// NSKeyValueCoding
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/KeyValueCoding/SearchImplementation.html
- (())setValue:(id)value
       forKey:(id)key { // NSString*
    if key == nil {
        return;
    }
    let key_string = to_rust_string(env, key); // TODO: avoid copy?
    assert!(key_string.is_ascii()); // TODO: do we have to handle non-ASCII keys?
    if key_string.is_empty() {
        return;
    }
    let camel_case_key_string = format!("{}{}", key_string.as_bytes()[0].to_ascii_uppercase() as char, &key_string[1..]);

    let class = msg![env; this class];

    // Look for the first accessor named set<Key>: or _set<Key>, in that order.
    // If found, invoke it with the input value (or unwrapped value, as needed)
    // and finish.
    if let Some(sel) = env.objc.lookup_selector(&format!("set{camel_case_key_string}:")) {
        if env.objc.class_has_method(class, sel) {
            invoke_kvc_setter(env, this, class, sel, value);
            return;
        }
    }

    if let Some(sel) = env.objc.lookup_selector(&format!("_set{camel_case_key_string}:")) {
        if env.objc.class_has_method(class, sel) {
            invoke_kvc_setter(env, this, class, sel, value);
            return;
        }
    }

    // If no simple accessor is found, and if the class method
    // accessInstanceVariablesDirectly returns YES, look for an instance
    // variable with a name like _<key>, _is<Key>, <key>, or is<Key>,
    // in that order.
    // If found, set the variable directly with the input value
    // (or unwrapped value) and finish.
    let sel = env.objc.lookup_selector("accessInstanceVariablesDirectly").unwrap();
    let accessInstanceVariablesDirectly = msg_send(env, (class, sel));
    if accessInstanceVariablesDirectly {
        if let Some(ivar_ptr) = env.objc.object_lookup_ivar(&env.mem, this, &format!("_{key_string}"))
            .or_else(|| env.objc.object_lookup_ivar(&env.mem, this, &format!("_is{camel_case_key_string}")))
            .or_else(|| env.objc.object_lookup_ivar(&env.mem, this, &format!("{key_string}")))
            .or_else(|| env.objc.object_lookup_ivar(&env.mem, this, &format!("is{camel_case_key_string}"))
        ) {
            retain(env, value);
            env.mem.write(ivar_ptr.cast(), value);
            return;
        }
    }

    // Upon finding no accessor or instance variable,
    // invoke setValue:forUndefinedKey:.
    // This raises an exception by default, but a subclass of NSObject
    // may provide key-specific behavior.
    let sel = env.objc.lookup_selector("setValue:forUndefinedKey:").unwrap();
    () = msg_send(env, (this, sel, value, key));
}

- (())setValue:(id)_value
forUndefinedKey:(id)key { // NSString*
    // Real Foundation raises NSUnknownKeyException here. PomeHLE doesn't
    // implement Objective-C exception unwinding yet, and several apps wrap
    // KVC dictionary population in @try/@catch, so ignore the unknown key
    // instead of aborting the whole guest.
    let class: Class = ObjC::read_isa(this, &env.mem);
    let class_name_string = env.objc.get_class_name(class).to_owned();
    let key_string = to_rust_string(env, key);
    log!("Warning: Object {:?} of class {:?} ({:?}) does not have a setter for {} ({:?}); ignoring",
        this, class_name_string, class, key_string, key);
}

- (id)valueForKey:(id)key { // NSString*
    if key == nil {
        return nil;
    }
    let key_string = to_rust_string(env, key).into_owned();
    if key_string.is_empty() {
        return nil;
    }
    let camel_case_key_string = format!(
        "{}{}",
        key_string.as_bytes()[0].to_ascii_uppercase() as char,
        &key_string[1..]
    );
    let class: Class = msg![env; this class];

    let candidates = [
        format!("get{camel_case_key_string}"),
        key_string.clone(),
        format!("is{camel_case_key_string}"),
    ];
    for name in &candidates {
        if let Some(sel) = env.objc.lookup_selector(name) {
            if let Some(imp) = env.objc.class_get_imp(class, sel) {
                return invoke_kvc_getter(env, this, class, sel, imp);
            }
        }
    }

    let access_sel = env.objc.lookup_selector("accessInstanceVariablesDirectly").unwrap();
    let access_ivars: bool = msg_send(env, (class, access_sel));
    if access_ivars {
        if let Some(ivar_ptr) = env
            .objc
            .object_lookup_ivar(&env.mem, this, &format!("_{key_string}"))
            .or_else(|| env.objc.object_lookup_ivar(&env.mem, this, &format!("_is{camel_case_key_string}")))
            .or_else(|| env.objc.object_lookup_ivar(&env.mem, this, &key_string))
            .or_else(|| env.objc.object_lookup_ivar(&env.mem, this, &format!("is{camel_case_key_string}")))
        {
            return env.mem.read(ivar_ptr.cast());
        }
    }

    msg![env; this valueForUndefinedKey:key]
}

- (id)valueForUndefinedKey:(id)key { // NSString*
    let class: Class = ObjC::read_isa(this, &env.mem);
    let class_name_string = env.objc.get_class_name(class).to_owned();
    let key_string = to_rust_string(env, key);
    log!(
        "Warning: Object {:?} of class {:?} has no getter for key {:?} (valueForUndefinedKey:), returning nil",
        this,
        class_name_string,
        key_string
    );
    nil
}

- (id)valueForKeyPath:(id)key_path { // NSString*
    if key_path == nil {
        return nil;
    }
    let path = to_rust_string(env, key_path).into_owned();
    let mut current: id = this;
    for part in path.split('.') {
        if current == nil {
            return nil;
        }
        let part_str = from_rust_string(env, part.to_string());
        current = msg![env; current valueForKey:part_str];
        release(env, part_str);
    }
    current
}

- (())setValue:(id)value
    forKeyPath:(id)key_path { // NSString*
    if key_path == nil {
        return;
    }
    let path = to_rust_string(env, key_path).into_owned();
    if let Some((prefix, last)) = path.rsplit_once('.') {
        let prefix_str = from_rust_string(env, prefix.to_string());
        let target: id = msg![env; this valueForKeyPath:prefix_str];
        release(env, prefix_str);
        if target != nil {
            let last_str = from_rust_string(env, last.to_string());
            () = msg![env; target setValue:value forKey:last_str];
            release(env, last_str);
        }
    } else {
        () = msg![env; this setValue:value forKey:key_path];
    }
}

- (id)dictionaryWithValuesForKeys:(id)keys { // NSArray*
    let count: NSUInteger = if keys == nil {
        0
    } else {
        msg![env; keys count]
    };
    let dict: id = msg_class![env; NSMutableDictionary dictionaryWithCapacity:count];
    let ns_null: id = msg_class![env; NSNull null];
    for i in 0..count {
        let key: id = msg![env; keys objectAtIndex:i];
        let val: id = msg![env; this valueForKey:key];
        let val = if val == nil { ns_null } else { val };
        () = msg![env; dict setObject:val forKey:key];
    }
    dict
}

- (())setValuesForKeysWithDictionary:(id)keyed_values { // NSDictionary*
    if keyed_values == nil {
        return;
    }
    let ns_null: id = msg_class![env; NSNull null];
    let enumerator: id = msg![env; keyed_values keyEnumerator];
    loop {
        let key: id = msg![env; enumerator nextObject];
        if key == nil {
            break;
        }
        let val: id = msg![env; keyed_values objectForKey:key];
        let val = if val == ns_null { nil } else { val };
        () = msg![env; this setValue:val forKey:key];
    }
}

- (())willChangeValueForKey:(id)_key { // NSString *
    log_once!("TODO: NSObject willChangeValueForKey:");
}
- (())didChangeValueForKey:(id)_key { // NSString *
    log_once!("TODO: NSObject didChangeValueForKey:");
}
- (id)observationInfo {
    nil
}
- (())setObservationInfo:(id)_info {
    log_dbg!("TODO: NSObject setObservationInfo: (ignored)");
}

// Key-value observing isn't implemented: observers are never notified.
- (())addObserver:(id)observer
       forKeyPath:(id)key_path // NSString*
          options:(NSUInteger)_options
          context:(MutVoidPtr)_context {
    log_dbg!("TODO: [{:?} addObserver:{:?} forKeyPath:{:?} ...] (ignored)", this, observer, key_path);
}
- (())removeObserver:(id)_observer
          forKeyPath:(id)_key_path { // NSString*
}
- (())removeObserver:(id)_observer
          forKeyPath:(id)_key_path // NSString*
             context:(MutVoidPtr)_context {
}

- (bool)respondsToSelector:(SEL)selector {
    env.objc.object_has_method(&env.mem, this, selector)
}

// `-[NSObject methodSignatureForSelector:]` — guest methods carry a real
// type encoding; host methods do not, so synthesize a void signature with
// one object argument per ':' in the selector. That is enough for the
// common NSInvocation pattern (set target/selector, invoke), e.g. code
// wrapping a block or callback in an invocation.
- (id)methodSignatureForSelector:(SEL)sel {
    let class: Class = ObjC::read_isa(this, &env.mem);
    if let Some(sig) = env.objc.class_get_method_signature(class, sel).copied() {
        return msg_class![env; NSMethodSignature signatureWithObjCTypes:sig];
    }
    let args = sel.as_str(&env.mem).bytes().filter(|&b| b == b':').count();
    let mut types = format!("v{}@0:4", 8 + 4 * args);
    for i in 0..args {
        types.push_str(&format!("@{}", 8 + 4 * i));
    }
    let types_ptr = env.mem.alloc_and_write_cstr(types.as_bytes()).cast_const();
    let sig: id = msg_class![env; NSMethodSignature signatureWithObjCTypes:types_ptr];
    env.mem.free(types_ptr.cast_mut().cast());
    sig
}

// Default forwarding target: real Foundation raises
// NSInvalidArgumentException. PomeHLE has no ObjC exception unwinding, so
// log and drop the invocation instead of aborting the guest.
- (())forwardInvocation:(id)invocation {
    let sel: SEL = msg![env; invocation selector];
    let class: Class = ObjC::read_isa(this, &env.mem);
    log!("Warning: forwardInvocation: {} to {:?} ({}) ignored",
        sel.as_str(&env.mem), this, env.objc.get_class_name(class));
}

- (id)performSelector:(SEL)sel {
    assert!(!sel.is_null());
    msg_send_no_type_checking(env, (this, sel))
}

- (id)performSelector:(SEL)sel
           withObject:(id)o1 {
    assert!(!sel.is_null());
    msg_send_no_type_checking(env, (this, sel, o1))
}

- (id)performSelector:(SEL)sel
           withObject:(id)o1
           withObject:(id)o2 {
    assert!(!sel.is_null());
    msg_send_no_type_checking(env, (this, sel, o1, o2))
}

- (())performSelectorInBackground:(SEL)sel
                       withObject:(id)arg {
    detach_new_thread_inner(env, sel, this, arg, /* tolerate_type_mismatch: */ true)
}

- (())performSelector:(SEL)sel withObject:(id)arg afterDelay:(NSTimeInterval)delay {
    let run_loop: id = msg_class![env; NSRunLoop currentRunLoop];
    add_perform_request(env, run_loop, this, sel, arg, Some(delay), false);
}

- (())performSelectorOnMainThread:(SEL)sel withObject:(id)arg waitUntilDone:(bool)wait {
    log_dbg!("performSelectorOnMainThread:{} withObject:{:?} waitUntilDone:{}", sel.as_str(&env.mem), arg, wait);
    if env.bundle.bundle_identifier() == "com.ea.nfss2.inc" && sel.as_str(&env.mem) == "closeQueue:" {
        retain_nfss2_pending_close_player(env, arg);
    }
    if wait && env.current_thread == 0 {
        if sel.as_str(&env.mem).ends_with(':') {
            () = msg_send(env, (this, sel, arg));
        } else {
            assert!(arg.is_null());
            () = msg_send(env, (this, sel));
        }
        return;
    }
    if env.bundle.bundle_identifier().starts_with("com.gameloft.POP") && (sel == env.objc.lookup_selector("startMovie:").unwrap() || sel == env.objc.lookup_selector("stopMovie").unwrap()) && wait {
        log!("Applying game-specific hack for PoP: WW: ignoring performSelectorOnMainThread:SEL({}) waitUntilDone:true", sel.as_str(&env.mem));
        return;
    }
    if env.bundle.bundle_identifier().starts_with("com.gameloft.Asphalt5") && (sel == env.objc.lookup_selector("startMovie:").unwrap() || sel == env.objc.lookup_selector("stopMovie:").unwrap()) && wait {
        log!("Applying game-specific hack for Asphalt5: ignoring performSelectorOnMainThread:SEL({}) waitUntilDone:true", sel.as_str(&env.mem));
        return;
    }
    if env.bundle.bundle_identifier().starts_with("com.gameloft.SplinterCell") && sel == env.objc.lookup_selector("startMovie:").unwrap() && wait {
        log!("Applying game-specific hack for SplinterCell: ignoring performSelectorOnMainThread:SEL({}) waitUntilDone:true", sel.as_str(&env.mem));
        return;
    }
    if env.bundle.bundle_identifier().starts_with("com.gameloft.AssassinsCreed") && sel == env.objc.lookup_selector("moviePlayerInit:").unwrap() && wait {
        log!("Applying game-specific hack for AssassinsCreed: ignoring performSelectorOnMainThread:SEL(moviePlayerInit:) waitUntilDone:true");
        return;
    }
    if env.bundle.bundle_identifier().starts_with("com.gameloft.Ferrari") && wait {
        if sel == env.objc.lookup_selector("startMovie:").unwrap() {
            log!("Applying game-specific hack for Ferrari GT: ignoring performSelectorOnMainThread:SEL({}) waitUntilDone:true", sel.as_str(&env.mem));
            return;
        }
        if sel == env.objc.lookup_selector("initTextInput:").unwrap() || sel == env.objc.lookup_selector("removeTextField:").unwrap() {
            log!("Applying game-specific hack for Ferrari GT: performing performSelectorOnMainThread:SEL({}) waitUntilDone:true on thread {}", sel.as_str(&env.mem), env.current_thread);
            () = msg_send(env, (this, sel, arg));
            return;
        }
    }
    if env.bundle.bundle_identifier().starts_with("com.gameloft.HOS2") && wait {
        if sel == env.objc.lookup_selector("loadMovie:").unwrap() || sel == env.objc.lookup_selector("sendGameInfo").unwrap() || sel == env.objc.lookup_selector("setStatusBar:").unwrap() {
            log!("Applying game-specific hack for HOS2: performing performSelectorOnMainThread:SEL({}) waitUntilDone:true on thread {}", sel.as_str(&env.mem), env.current_thread);
            if sel.as_str(&env.mem).ends_with(':') {
                () = msg_send(env, (this, sel, arg));
            } else {
                assert!(arg.is_null());
                () = msg_send(env, (this, sel));
            }
            return;
        }
        if sel == env.objc.lookup_selector("startMovie:").unwrap() || sel == env.objc.lookup_selector("stopMovie:").unwrap() {
            log!("Applying game-specific hack for HOS2: ignoring performSelectorOnMainThread:SEL({}) waitUntilDone:true", sel.as_str(&env.mem));
            return;
        }
    }

    let run_loop: id = msg_class![env; NSRunLoop mainRunLoop];
    let sem = add_perform_request(env, run_loop, this, sel, arg, None, wait);
    if wait {
        sem_wait(env, sem);
        host_destroy_semaphore(env, sem);
    }
}

- (())performSelector:(SEL)sel
             onThread:(id)thread
           withObject:(id)arg
        waitUntilDone:(bool)wait {
    log_dbg!(
        "performSelector:{} onThread:{:?} withObject:{:?} waitUntilDone:{}",
        sel.as_str(&env.mem),
        thread,
        arg,
        wait
    );
    let Some(target_thread_id) = thread_id_for_ns_thread(env, thread) else {
        log!(
            "Warning: performSelector:{} onThread:{:?} — thread not started/unknown, ignoring",
            sel.as_str(&env.mem),
            thread
        );
        return;
    };
    if wait && env.current_thread == target_thread_id {
        if sel.as_str(&env.mem).ends_with(':') {
            () = msg_send(env, (this, sel, arg));
        } else {
            assert!(arg.is_null());
            () = msg_send(env, (this, sel));
        }
        return;
    }
    let ns_run_loop_class = env.objc.get_known_class("NSRunLoop", &mut env.mem);
    let run_loop = run_loop_for_thread(env, ns_run_loop_class, target_thread_id);
    let sem = add_perform_request(env, run_loop, this, sel, arg, None, wait);
    if wait {
        sem_wait(env, sem);
        host_destroy_semaphore(env, sem);
    }
}

- (())performSelector:(SEL)sel
             onThread:(id)thread
           withObject:(id)arg
        waitUntilDone:(bool)wait
                modes:(id)_modes {
    msg![env; this performSelector:sel onThread:thread withObject:arg waitUntilDone:wait]
}

- (bool)conformsToProtocol:(id)protocol {
    let class: Class = msg![env; this class];
    class_conformsToProtocol(env, class, protocol)
}

- (ConstVoidPtr)methodForSelector:(SEL)sel {
    let isa = ObjC::read_isa(this, &env.mem);
    class_get_method_imp_ptr(env, isa, sel)
}

// UINibLoadingAdditions protocol
- (())awakeFromNib {
    // no-op
}

@end


};

fn read_nfss2_u32(env: &Environment, addr: u32) -> Option<u32> {
    let bytes = env.mem.get_bytes_fallible(ConstPtr::from_bits(addr), 4)?;
    Some(u32::from_le_bytes(bytes[0..4].try_into().unwrap()))
}

/// NFS Shift 2 (`com.ea.nfss2.inc`) schedules `-[AudioQueueCloser closeQueue:]`
/// from `midp::PlayerIPhoneCoreAudio::close()` with
/// `performSelectorOnMainThread:withObject:waitUntilDone:NO`. The argument
/// (`AudioQueueStructObject`) only wraps a struct that holds a raw
/// `midp::Player*`, and `closeQueue:` releases a reference it never took:
/// `MediaManager::freeMedia` has already dropped the media manager's
/// reference by then, so the pending close releases the one the player's
/// manager still holds and frees the player while it is still in the manager's
/// list. The manager's timer then walks freed memory, and PomeHLE zeroes
/// freed blocks, so it faults immediately.
///
/// Retaining the player while the request is queued keeps the count balanced:
/// the pending `closeQueue:` releases this reference, and the manager removes
/// and destroys the player on a later update, like every other player whose
/// count has reached one. Nothing is patched or called into in the guest, and
/// every step is skipped unless the memory really looks like a `midp::Player`.
fn retain_nfss2_pending_close_player(env: &mut Environment, arg: id) {
    if arg.is_null() {
        return;
    }
    // `-[AudioQueueStructObject initWithAudioQueue:]` stores the struct
    // pointer in its only ivar, right after the isa pointer.
    let Some(struct_ptr) = read_nfss2_u32(env, arg.to_bits().wrapping_add(4)) else {
        return;
    };
    if struct_ptr == 0 {
        return;
    }
    let Some(player) = read_nfss2_u32(env, struct_ptr.wrapping_add(0x10)) else {
        return;
    };
    if player == 0 {
        return;
    }
    // Only touch something that really is a `midp::Player`: a vtable in the
    // app's own data segment, a small offset to the `midp::Object` base, and a
    // plausible reference count in the word after it.
    let Some(vtable) = read_nfss2_u32(env, player) else {
        return;
    };
    if !(0x3d0000..0x400000).contains(&vtable) {
        return;
    }
    let Some(base_offset) = read_nfss2_u32(env, vtable.wrapping_sub(12)) else {
        return;
    };
    if base_offset > 0x1000 {
        return;
    }
    let count_addr = player.wrapping_add(base_offset).wrapping_add(4);
    let Some(count) = read_nfss2_u32(env, count_addr) else {
        return;
    };
    if count > 0xffff {
        return;
    }
    env.mem
        .write(MutPtr::<u32>::from_bits(count_addr), count + 1);
    log!(
        "Applying game-specific hack for NFS Shift 2: retained player {:#x} for a pending closeQueue: (count {})",
        player,
        count + 1
    );
}

fn invoke_kvc_getter(
    env: &mut crate::Environment,
    this: id,
    class: Class,
    sel: SEL,
    imp: IMP,
) -> id {
    match imp {
        IMP::Host(host_imp) => {
            let tid = host_imp.type_info().0;
            if tid == TypeId::of::<(bool, (id, SEL))>() {
                let v: bool = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithBool:v]
            } else if tid == TypeId::of::<(i32, (id, SEL))>() {
                let v: i32 = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithInt:v]
            } else if tid == TypeId::of::<(u32, (id, SEL))>() {
                let v: u32 = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithUnsignedInt:v]
            } else if tid == TypeId::of::<(i64, (id, SEL))>() {
                let v: i64 = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithLongLong:v]
            } else if tid == TypeId::of::<(u64, (id, SEL))>() {
                let v: u64 = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithUnsignedLongLong:v]
            } else if tid == TypeId::of::<(f32, (id, SEL))>() {
                let v: f32 = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithFloat:v]
            } else if tid == TypeId::of::<(f64, (id, SEL))>() {
                let v: f64 = msg_send(env, (this, sel));
                msg_class![env; NSNumber numberWithDouble:v]
            } else {
                msg_send(env, (this, sel))
            }
        }
        IMP::Guest(_) => {
            let ret_code = env
                .objc
                .class_get_method_signature(class, sel)
                .and_then(|&ptr| {
                    if ptr.is_null() {
                        None
                    } else {
                        env.mem.cstr_at(ptr).first().copied()
                    }
                });
            match ret_code {
                Some(b'c' | b'B') => {
                    let v: bool = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithBool:v]
                }
                Some(b'i' | b'l') => {
                    let v: i32 = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithInt:v]
                }
                Some(b'I' | b'L') => {
                    let v: u32 = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithUnsignedInt:v]
                }
                Some(b'q') => {
                    let v: i64 = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithLongLong:v]
                }
                Some(b'Q') => {
                    let v: u64 = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithUnsignedLongLong:v]
                }
                Some(b'f') => {
                    let v: f32 = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithFloat:v]
                }
                Some(b'd') => {
                    let v: f64 = msg_send(env, (this, sel));
                    msg_class![env; NSNumber numberWithDouble:v]
                }
                _ => msg_send(env, (this, sel)),
            }
        }
    }
}
