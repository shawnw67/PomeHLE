/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSProcessInfo`.

use super::{NSInteger, NSTimeInterval, NSUInteger};
use crate::abi::GuestArg;
use crate::frameworks::foundation::ns_string;
use crate::libc::mach::host::PHYSICAL_MEMORY;
use crate::mem::SafeRead;
use crate::objc::{autorelease, id, msg, msg_class, objc_classes, ClassExports};
use crate::Environment;

/// `NSOperatingSystemVersion` (introduced in iOS 8.0).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
#[repr(C, packed)]
pub struct NSOperatingSystemVersion {
    pub major_version: NSInteger,
    pub minor_version: NSInteger,
    pub patch_version: NSInteger,
}
unsafe impl SafeRead for NSOperatingSystemVersion {}
crate::abi::impl_GuestRet_for_large_struct!(NSOperatingSystemVersion);
impl GuestArg for NSOperatingSystemVersion {
    const REG_COUNT: usize = 3;

    fn from_regs(regs: &[u32]) -> Self {
        Self {
            major_version: GuestArg::from_regs(&regs[0..1]),
            minor_version: GuestArg::from_regs(&regs[1..2]),
            patch_version: GuestArg::from_regs(&regs[2..3]),
        }
    }

    fn to_regs(self, regs: &mut [u32]) {
        GuestArg::to_regs(self.major_version, &mut regs[0..1]);
        GuestArg::to_regs(self.minor_version, &mut regs[1..2]);
        GuestArg::to_regs(self.patch_version, &mut regs[2..3]);
    }
}

#[derive(Default)]
pub struct State {
    /// `NSProcessInfo*`
    process_info: Option<id>,
}

fn assert_process_info_singleton(env: &mut Environment, this: id) {
    assert_eq!(
        this,
        env.framework_state
            .foundation
            .ns_process_info
            .process_info
            .unwrap()
    );
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSProcessInfo: NSObject

+ (id)processInfo {
    if let Some(existing) = env.framework_state.foundation.ns_process_info.process_info {
        existing
    } else {
        let process_info: id = msg![env; this new];
        env.framework_state.foundation.ns_process_info.process_info = Some(process_info);
        process_info
    }
}

- (id)arguments {
    assert_process_info_singleton(env, this);
    let exec_path = ns_string::from_rust_string(env, env.bundle.executable_path().as_str().to_string());
    let array = super::ns_array::from_vec(env, vec![exec_path]);
    autorelease(env, array)
}

- (id)environment {
    // Snapshot the emulated process environment, not the host's variables.
    let vars: Vec<(String, String)> = env.env_vars.iter().map(|(key, value)| {
        (String::from_utf8_lossy(key).into_owned(),
         env.mem.cstr_at_utf8(*value).unwrap().to_string())
    }).collect();
    let dictionary: id = msg_class![env; NSMutableDictionary new];
    for (key, value) in vars {
        let key = ns_string::from_rust_string(env, key);
        let value = ns_string::from_rust_string(env, value);
        () = msg![env; dictionary setObject:value forKey:key];
        crate::objc::release(env, key);
        crate::objc::release(env, value);
    }
    let snapshot: id = msg![env; dictionary copy];
    crate::objc::release(env, dictionary);
    autorelease(env, snapshot)
}

- (NSTimeInterval)systemUptime {
    assert_process_info_singleton(env, this); // TODO
    env.game_now().duration_since(env.startup_time).as_secs_f64()
}

- (NSUInteger)processorCount {
    assert_process_info_singleton(env, this);
    crate::libc::sysctl::GUEST_PROCESSOR_COUNT as NSUInteger
}

- (NSUInteger)activeProcessorCount {
    msg![env; this processorCount]
}

- (u64)physicalMemory {
    assert_process_info_singleton(env, this); // TODO
    PHYSICAL_MEMORY.into()
}

- (id)processName {
    // This function probably just needs to return a unique value
    // Testing on macOS appears CFBundleName is used
    assert_process_info_singleton(env, this); // TODO
    let main_bundle: id = msg_class![env; NSBundle mainBundle];
    let name_key: id = ns_string::get_static_str(env, "CFBundleName");
    msg![env; main_bundle objectForInfoDictionaryKey:name_key]
}

- (id)operatingSystemVersionString {
    assert_process_info_singleton(env, this);
    let eff = &env.options.effective_ios_version;
    let s = format!(
        "Version {} (Build {})",
        eff.version_string, eff.profile.build_number
    );
    let string = ns_string::from_rust_string(env, s);
    autorelease(env, string)
}

- (NSOperatingSystemVersion)operatingSystemVersion {
    assert_process_info_singleton(env, this);
    let v = env.options.effective_ios_version.version;
    NSOperatingSystemVersion {
        major_version: v.major as NSInteger,
        minor_version: v.minor as NSInteger,
        patch_version: v.patch as NSInteger,
    }
}

- (bool)isOperatingSystemAtLeastVersion:(NSOperatingSystemVersion)version {
    assert_process_info_singleton(env, this);
    let current: NSOperatingSystemVersion = msg![env; this operatingSystemVersion];
    (current.major_version, current.minor_version, current.patch_version)
        >= (version.major_version, version.minor_version, version.patch_version)
}

@end

};
