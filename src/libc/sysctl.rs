/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `sys/sysctl.h`

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::errno::{set_errno, EINVAL, ENOENT, ENOMEM};
use crate::mem::{guest_size_of, ConstPtr, GuestUSize, MutPtr, MutVoidPtr, PAGE_SIZE};
use crate::Environment;

// Top level constants
const CTL_KERN: i32 = 1;
const CTL_NET: i32 = 4;
const CTL_HW: i32 = 6;

// CTL_NET / PF_ROUTE (net.route.*), used to enumerate interface link info.
const PF_ROUTE: i32 = 17;
const AF_LINK: i32 = 18;
const NET_RT_IFLIST: i32 = 3;
const RTM_VERSION: u8 = 5;
const RTM_IFINFO: u8 = 0x0e;
const RTA_IFP: i32 = 0x10;
const IFF_UP: i32 = 0x1;
const IFF_BROADCAST: i32 = 0x2;
const IFF_RUNNING: i32 = 0x40;
const IFT_ETHER: u8 = 6;

// CTL_KERN
const KERN_OSTYPE: i32 = 1;
const KERN_OSRELEASE: i32 = 2;
const KERN_OSREV: i32 = 3;
const KERN_VERSION: i32 = 4;
const KERN_HOSTNAME: i32 = 10;
const KERN_PROC: i32 = 14;
const KERN_BOOTTIME: i32 = 21;
const KERN_OSVERSION: i32 = 65;

// KERN_PROC
const KERN_PROC_ALL: i32 = 0;
const KERN_PROC_PID: i32 = 1;

// CTL_HW
const HW_MACHINE: i32 = 1;
const HW_MODEL: i32 = 2;
const HW_NCPU: i32 = 3;
const HW_BYTEORDER: i32 = 4;
pub(crate) const GUEST_PROCESSOR_COUNT: i32 = 1;
const HW_PHYSMEM: i32 = 5;
const HW_USERMEM: i32 = 6;
const HW_PAGESIZE: i32 = 7;
const HW_EPOCH: i32 = 10;
const HW_FLOATINGPT: i32 = 11;
const HW_MACHINE_ARCH: i32 = 12;
const HW_VECTORUNIT: i32 = 13;
const HW_BUS_FREQ: i32 = 14;
const HW_CPU_FREQ: i32 = 15;
const HW_CACHELINE: i32 = 16;
const HW_L1ICACHESIZE: i32 = 17;
const HW_L1DCACHESIZE: i32 = 18;
const HW_L2SETTINGS: i32 = 19;
const HW_L2CACHESIZE: i32 = 20;
const HW_L3SETTINGS: i32 = 21;
const HW_L3CACHESIZE: i32 = 22;
const HW_TB_FREQ: i32 = 23;
const HW_MEMSIZE: i32 = 24;
const HW_AVAILCPU: i32 = 25;
const HW_TARGET: i32 = 26;
const HW_PRODUCT: i32 = 27;

/// There is probably more idiomatic way to express "a variable sized array of
/// integers, up to 12 max", but this enum would do for now.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
enum SysCtlNamePath {
    Undefined,
    Length2(i32, i32),
    Length4(i32, i32, i32, i32),
}

// Clippy complains about the type.
// Below values corresponds to the original iPhone.
// Reference https://www.mail-archive.com/misc@openbsd.org/msg80988.html
static SYSCTL_VALUES: [(SysCtlNamePath, &str, SysInfoType); 41] = [
    // Generic CPU, I/O
    (SysCtlNamePath::Length2(CTL_HW, HW_MACHINE), "hw.machine", SysInfoType::String(b"iPhone1,1")),
    (SysCtlNamePath::Length2(CTL_HW, HW_MODEL), "hw.model", SysInfoType::String(b"M68AP")),
    (SysCtlNamePath::Length2(CTL_HW, HW_PRODUCT), "hw.product", SysInfoType::String(b"iPhone1,1")),
    (SysCtlNamePath::Length2(CTL_HW, HW_TARGET), "hw.target", SysInfoType::String(b"M68AP")),
    (SysCtlNamePath::Length2(CTL_HW, HW_NCPU), "hw.ncpu", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    (SysCtlNamePath::Length2(CTL_HW, HW_BYTEORDER), "hw.byteorder", SysInfoType::Int32(1234)),
    (SysCtlNamePath::Length2(CTL_HW, HW_MACHINE_ARCH), "hw.machine_arch", SysInfoType::String(b"arm")),
    (SysCtlNamePath::Length2(CTL_HW, HW_VECTORUNIT), "hw.vectorunit", SysInfoType::Int32(1)),
    (SysCtlNamePath::Undefined, "hw.physicalcpu", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    (SysCtlNamePath::Undefined, "hw.physicalcpu_max", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    (SysCtlNamePath::Undefined, "hw.logicalcpu", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    (SysCtlNamePath::Undefined, "hw.logicalcpu_max", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    (SysCtlNamePath::Undefined, "hw.activecpu", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    (SysCtlNamePath::Undefined, "sysctl.proc_native", SysInfoType::Int32(1)),
    (SysCtlNamePath::Undefined, "hw.cputype", SysInfoType::Int32(12)),
    (SysCtlNamePath::Undefined, "hw.cpusubtype", SysInfoType::Int32(6)),
    (SysCtlNamePath::Length2(CTL_HW, HW_CPU_FREQ), "hw.cpufrequency", SysInfoType::Int64(412000000)),
    (SysCtlNamePath::Length2(CTL_HW, HW_BUS_FREQ), "hw.busfrequency", SysInfoType::Int64(103000000)),
    (SysCtlNamePath::Length2(CTL_HW, HW_PHYSMEM), "hw.physmem", SysInfoType::Int32(121634816)),
    (SysCtlNamePath::Length2(CTL_HW, HW_USERMEM), "hw.usermem", SysInfoType::Int32(93564928)),
    (SysCtlNamePath::Length2(CTL_HW, HW_MEMSIZE), "hw.memsize", SysInfoType::Int32(121634816)),
    (SysCtlNamePath::Length2(CTL_HW, HW_PAGESIZE), "hw.pagesize", SysInfoType::Int32(PAGE_SIZE as i32)),
    (SysCtlNamePath::Length2(CTL_HW, HW_EPOCH), "hw.epoch", SysInfoType::Int32(0)),
    (SysCtlNamePath::Length2(CTL_HW, HW_FLOATINGPT), "hw.floatingpoint", SysInfoType::Int32(1)),
    (SysCtlNamePath::Length2(CTL_HW, HW_CACHELINE), "hw.cachelinesize", SysInfoType::Int32(32)),
    (SysCtlNamePath::Length2(CTL_HW, HW_L1ICACHESIZE), "hw.l1icachesize", SysInfoType::Int32(32768)),
    (SysCtlNamePath::Length2(CTL_HW, HW_L1DCACHESIZE), "hw.l1dcachesize", SysInfoType::Int32(32768)),
    (SysCtlNamePath::Length2(CTL_HW, HW_L2SETTINGS), "hw.l2settings", SysInfoType::Int32(0)),
    (SysCtlNamePath::Length2(CTL_HW, HW_L2CACHESIZE), "hw.l2cachesize", SysInfoType::Int32(262144)),
    (SysCtlNamePath::Length2(CTL_HW, HW_L3SETTINGS), "hw.l3settings", SysInfoType::Int32(0)),
    (SysCtlNamePath::Length2(CTL_HW, HW_L3CACHESIZE), "hw.l3cachesize", SysInfoType::Int32(0)),
    (SysCtlNamePath::Length2(CTL_HW, HW_TB_FREQ), "hw.tbfrequency", SysInfoType::Int64(24000000)),
    (SysCtlNamePath::Length2(CTL_HW, HW_AVAILCPU), "hw.availcpu", SysInfoType::Int32(GUEST_PROCESSOR_COUNT)),
    // High kernel limits
    (SysCtlNamePath::Length2(CTL_KERN, KERN_OSTYPE), "kern.ostype", SysInfoType::String(b"Darwin")),
    (SysCtlNamePath::Length2(CTL_KERN, KERN_OSRELEASE), "kern.osrelease", SysInfoType::String(b"10.0.0d3")),
    (SysCtlNamePath::Length2(CTL_KERN, KERN_OSREV), "kern.osrevision", SysInfoType::String(b"199506")),
    (SysCtlNamePath::Length2(CTL_KERN, KERN_HOSTNAME), "kern.hostname", SysInfoType::String(b"PomeHLE")), // this is arbitrary
    (SysCtlNamePath::Length2(CTL_KERN, KERN_BOOTTIME), "kern.boottime", SysInfoType::Struct),
    (SysCtlNamePath::Length2(CTL_KERN, KERN_VERSION), "kern.version", SysInfoType::String(b"Darwin Kernel Version 10.0.0d3: Wed May 13 22:11:58 PDT 2009; root:xnu-1357.2.89~4/RELEASE_ARM_S5L8900X")),
    (SysCtlNamePath::Length2(CTL_KERN, KERN_OSVERSION), "kern.osversion", SysInfoType::String(b"7A341")),
    // Last 0 here is an unnamed placeholder
    (SysCtlNamePath::Length4(CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0), "kern.proc.all", SysInfoType::Struct),
];

/// Known values of `hw.machine` and the matching `hw.model`.
const DEVICE_MODELS: &[(&str, &str)] = &[
    ("iPhone1,1", "M68AP"),
    ("iPhone1,2", "N82AP"),
    ("iPhone2,1", "N88AP"),
    ("iPhone3,1", "N90AP"),
    ("iPhone4,1", "N94AP"),
    ("iPhone5,1", "N41AP"),
    ("iPhone6,1", "N51AP"),
    ("iPhone7,2", "N61AP"),
    ("iPhone7,1", "N56AP"),
    ("iPod1,1", "N45AP"),
    ("iPod2,1", "N72AP"),
    ("iPod3,1", "N18AP"),
    ("iPod4,1", "N81AP"),
    ("iPod5,1", "N78AP"),
    ("iPad1,1", "K48AP"),
    ("iPad2,1", "K93AP"),
    ("iPad3,1", "J1AP"),
];

/// The `hw.model` for a `hw.machine` value, if it's known.
pub fn model_for_machine(machine: &str) -> Option<&'static str> {
    DEVICE_MODELS
        .iter()
        .find(|&&(known, _)| known == machine)
        .map(|&(_, model)| model)
}

/// `hw.machine` as reported to the app (see [crate::options::Options]).
pub fn machine(env: &Environment) -> &'static str {
    env.options.device_model.unwrap_or("iPhone1,1")
}

static STRING_MAP: LazyLock<HashMap<&str, SysInfoType>> = LazyLock::new(|| {
    // Can't use from_iter because the closure erases the lifetime
    let mut hashmap = HashMap::new();
    for (_, str, value) in SYSCTL_VALUES.iter() {
        hashmap.insert(*str, value.clone());
    }
    hashmap
});

#[allow(clippy::type_complexity)]
static INT_MAP: LazyLock<HashMap<SysCtlNamePath, (&str, SysInfoType)>> = LazyLock::new(|| {
    // Can't use from_iter because the closure erases the lifetime
    let mut hashmap = HashMap::new();
    for (ints, str, value) in SYSCTL_VALUES.iter() {
        if *ints == SysCtlNamePath::Undefined {
            // skip entries which do not have integer name paths
            continue;
        }
        hashmap.insert(*ints, (*str, value.clone()));
    }
    hashmap
});

#[derive(Clone)]
enum SysInfoType {
    String(&'static [u8]),
    Int32(i32),
    Int64(i64),
    Struct,
}

/// `struct if_msghdr` (0x70 bytes) followed by one `struct sockaddr_dl`
/// (0x14 bytes), as laid out for a 32-bit ARM Darwin guest.
const IF_LINK_RECORD_SIZE: usize = 0x70 + 0x14;
/// Offset of the trailing `struct sockaddr_dl` inside the record.
const SDL_OFFSET: usize = 0x70;
/// Offset of the variable-length interface name inside `sockaddr_dl`.
const SDL_NAME_OFFSET: usize = SDL_OFFSET + 8;

/// Builds the `sysctl({CTL_NET, PF_ROUTE, 0, AF_LINK, NET_RT_IFLIST, index})`
/// reply for one of the virtual interfaces exposed by
/// [crate::libc::ifaddrs]: `lo0` (1), `en0` (2) and `en1` (3).
///
/// The guest expects an `RTM_IFINFO` message with `RTA_IFP` set, so the
/// message carries one `sockaddr_dl` giving the interface name and its
/// MAC address. iOS games use this to read the Wi-Fi MAC (`en0`).
fn build_if_link_record(ifindex: i32) -> Option<[u8; IF_LINK_RECORD_SIZE]> {
    let name: &[u8] = match ifindex {
        1 => b"lo0",
        2 => b"en0",
        3 => b"en1",
        _ => return None,
    };

    let mut record = [0u8; IF_LINK_RECORD_SIZE];

    // struct if_msghdr
    record[0x00..0x02].copy_from_slice(&(IF_LINK_RECORD_SIZE as u16).to_le_bytes());
    record[0x02] = RTM_VERSION;
    record[0x03] = RTM_IFINFO;
    record[0x04..0x08].copy_from_slice(&RTA_IFP.to_le_bytes());
    record[0x08..0x0c].copy_from_slice(&(IFF_UP | IFF_BROADCAST | IFF_RUNNING).to_le_bytes());
    record[0x0c..0x0e].copy_from_slice(&(ifindex as u16).to_le_bytes());
    // 0x0e..0x70 is the zeroed ifm_data (if_data) region.

    // struct sockaddr_dl
    record[SDL_OFFSET] = 0x14; // sdl_len = sizeof(struct sockaddr_dl)
    record[SDL_OFFSET + 1] = AF_LINK as u8;
    record[SDL_OFFSET + 2..SDL_OFFSET + 4].copy_from_slice(&(ifindex as u16).to_le_bytes());
    record[SDL_OFFSET + 4] = IFT_ETHER;
    record[SDL_OFFSET + 5] = name.len() as u8;
    record[SDL_OFFSET + 6] = 6; // sdl_alen
    record[SDL_OFFSET + 7] = 0; // sdl_slen

    let name_start = SDL_NAME_OFFSET;
    let name_end = name_start + name.len();
    record[name_start..name_end].copy_from_slice(name);

    // Locally-administered unicast MAC, deterministic per interface index.
    let mac = [0x02, 0x00, 0x00, 0x00, 0x00, ifindex as u8];
    record[name_end..name_end + mac.len()].copy_from_slice(&mac);

    Some(record)
}

fn sysctl(
    env: &mut Environment,
    name: MutPtr<i32>,
    name_len: u32,
    oldp: MutVoidPtr,
    oldlenp: MutPtr<GuestUSize>,
    newp: MutVoidPtr,
    newlen: GuestUSize,
) -> i32 {
    set_errno(env, 0);

    log_dbg!(
        "sysctl({:?}, {:#x}, {:?}, {:?}, {:?}, {:x})",
        name,
        name_len,
        oldp,
        oldlenp,
        newp,
        newlen
    );
    match name_len {
        2 => {
            let (name0, name1) = (env.mem.read(name), env.mem.read(name + 1));
            sysctl_generic(
                env,
                |_| {
                    let Some(val) = INT_MAP.get(&SysCtlNamePath::Length2(name0, name1)).cloned()
                    else {
                        unimplemented!("Unknown sysctl parameter ({name0}, {name1})!")
                    };
                    val
                },
                oldp,
                oldlenp,
                newp,
                newlen,
            )
        }
        4 => {
            let (name0, name1, name2, name3) = (
                env.mem.read(name),
                env.mem.read(name + 1),
                env.mem.read(name + 2),
                env.mem.read(name + 3),
            );
            if name0 == CTL_KERN && name1 == KERN_PROC && name2 == KERN_PROC_PID {
                // Used by Crashlytics / anti-debugger checks (kinfo_proc for a
                // PID).
                // Return a zeroed kinfo_proc (P_TRACED == 0) so callers see no
                // debugger attached.
                const KINFO_PROC_SIZE_32: GuestUSize = 492;
                if !oldlenp.is_null() {
                    if oldp.is_null() {
                        env.mem.write(oldlenp, KINFO_PROC_SIZE_32);
                    } else {
                        let len = env.mem.read(oldlenp).min(KINFO_PROC_SIZE_32);
                        env.mem.bytes_at_mut(oldp.cast(), len).fill(0);
                        env.mem.write(oldlenp, len);
                    }
                }
                log_dbg!(
                    "TODO: sysctl() for 'kern.proc.pid' (pid={name3}), returning zeroed kinfo_proc"
                );
                return 0;
            }
            if SysCtlNamePath::Length4(name0, name1, name2, name3)
                == SysCtlNamePath::Length4(CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0)
            {
                // In some Unity games, mono initialization set-ups perf
                // counters, which set-ups a shared memory area, which gets
                // a list of all processes via sysctl() if shm_open() fails.
                // (See mono's [mono-perfcounters.c](https://github.com/mono/mono/blob/62121afbb28f0b62f100ec9a942d10c5e0f4814f/mono/metadata/mono-perfcounters.c#L392)
                // and [mono-mmap.c](https://github.com/mono/mono/blob/0f53e9e151d92944cacab3e24ac359410c606df6/mono/utils/mono-mmap.c#L555))
                // Stubbing that sysctl() call doesn't seem to have any impact
                // on the games' functionality.
                //
                // ...but wait, why would perf counters need a shared memory
                // area in the first place? This is left as an exercise for
                // the reader.
                set_errno(env, ENOENT);
                log!("TODO: sysctl() for 'kern.proc.all', returning -1");
                return -1;
            }
            sysctl_generic(
                env,
                |_| {
                    let Some(val) = INT_MAP
                        .get(&SysCtlNamePath::Length4(name0, name1, name2, name3))
                        .cloned()
                    else {
                        unimplemented!(
                            "Unknown sysctl parameter ({name0}, {name1}, {name2}, {name3})!"
                        )
                    };
                    val
                },
                oldp,
                oldlenp,
                newp,
                newlen,
            )
        }
        6 => {
            // net.route.0.link.iflist.<index>, used by apps reading the
            // Wi-Fi MAC address once if_nametoindex() has found en0.
            let name0 = env.mem.read(name);
            let name1 = env.mem.read(name + 1);
            let name2 = env.mem.read(name + 2);
            let name3 = env.mem.read(name + 3);
            let name4 = env.mem.read(name + 4);
            let ifindex = env.mem.read(name + 5);
            if (name0, name1, name2, name3, name4) == (CTL_NET, PF_ROUTE, 0, AF_LINK, NET_RT_IFLIST)
            {
                if let Some(record) = build_if_link_record(ifindex) {
                    if oldlenp.is_null() {
                        set_errno(env, EINVAL);
                        return -1;
                    }
                    if oldp.is_null() {
                        env.mem.write(oldlenp, IF_LINK_RECORD_SIZE as GuestUSize);
                        return 0;
                    }
                    let oldlen = env.mem.read(oldlenp);
                    if oldlen < IF_LINK_RECORD_SIZE as GuestUSize {
                        env.mem.write(oldlenp, IF_LINK_RECORD_SIZE as GuestUSize);
                        set_errno(env, ENOMEM);
                        return -1;
                    }
                    env.mem
                        .bytes_at_mut(oldp.cast(), IF_LINK_RECORD_SIZE as GuestUSize)
                        .copy_from_slice(&record);
                    env.mem.write(oldlenp, IF_LINK_RECORD_SIZE as GuestUSize);
                    log_dbg!(
                        "sysctl() NET_RT_IFLIST/AF_LINK for ifindex {ifindex} => {IF_LINK_RECORD_SIZE} bytes"
                    );
                    return 0;
                }
            }
            log!("TODO: sysctl() for name length {name_len}, returning -1");
            set_errno(env, ENOENT);
            -1
        }
        // Other lengths are unimplemented; fail as if the entry didn't exist,
        // so that apps take their error path.
        _ => {
            log!("TODO: sysctl() for name length {name_len}, returning -1");
            set_errno(env, ENOENT);
            -1
        }
    }
}

fn sysctlbyname(
    env: &mut Environment,
    name: ConstPtr<u8>,
    oldp: MutVoidPtr,
    oldlenp: MutPtr<GuestUSize>,
    newp: MutVoidPtr,
    newlen: GuestUSize,
) -> i32 {
    // TODO: handle errno properly
    set_errno(env, 0);

    let name_str = env.mem.cstr_at_utf8(name).unwrap();
    log_dbg!(
        "sysctlbyname({:?}, {:?}, {:?}, {:?}, {:x})",
        name_str,
        oldp,
        oldlenp,
        newp,
        newlen
    );
    let Some((name_str, val)) = STRING_MAP.get_key_value(name_str) else {
        log!(
            "TODO: sysctlbyname({:?}) unknown parameter, returning -1 (ENOENT)",
            name_str
        );
        set_errno(env, ENOENT);
        return -1;
    };
    let val = val.clone();
    sysctl_generic(
        env,
        |_| (name_str, val.clone()),
        oldp,
        oldlenp,
        newp,
        newlen,
    )
}

fn sysctl_generic<F>(
    env: &mut Environment,
    // Returns the name and value of the property (or exits)
    name_lookup: F,
    oldp: MutVoidPtr,
    oldlenp: MutPtr<GuestUSize>,
    newp: MutVoidPtr,
    newlen: GuestUSize,
) -> i32
where
    F: FnOnce(&mut Environment) -> (&'static str, SysInfoType),
{
    assert!(newp.is_null());
    assert_eq!(newlen, 0);

    let (name_str, val) = name_lookup(env);
    let profile = env.options.effective_ios_version.profile;
    let val = match name_str {
        "hw.machine" | "hw.product" => SysInfoType::String(machine(env).as_bytes()),
        "hw.model" | "hw.target" => {
            SysInfoType::String(model_for_machine(machine(env)).unwrap().as_bytes())
        }
        "kern.osrelease" => SysInfoType::String(profile.darwin_release.as_bytes()),
        "kern.osversion" => SysInfoType::String(profile.build_number.as_bytes()),
        "kern.version" => SysInfoType::String(profile.kernel_version.as_bytes()),
        _ => val,
    };
    let len: GuestUSize = match val {
        SysInfoType::String(str) => str.len() as GuestUSize + 1,
        SysInfoType::Int32(_) => guest_size_of::<i32>(),
        SysInfoType::Int64(_) => guest_size_of::<i64>(),
        // 32-bit Darwin `struct timeval`: tv_sec (i32) + tv_usec (i32).
        SysInfoType::Struct => 8,
    };
    if oldp.is_null() {
        env.mem.write(oldlenp, len);
        return 0;
    }
    assert!(!oldp.is_null() && !oldlenp.is_null());
    let oldlen = env.mem.read(oldlenp);
    if oldlen < len {
        // TODO: set errno
        // TODO: write partial data
        log!("sysctl(byname) for '{name_str}': the buffer of size {oldlen} is too low to fit the value of size {len}, returning -1");
        return -1;
    }
    match val {
        SysInfoType::String(str) => {
            let sysctl_str = env.mem.alloc_and_write_cstr(str);
            env.mem.memmove(oldp, sysctl_str.cast().cast_const(), len);
            env.mem.free(sysctl_str.cast());
        }
        SysInfoType::Int32(num) => {
            env.mem.write(oldp.cast(), num);
        }
        SysInfoType::Int64(num) => {
            env.mem.write(oldp.cast(), num);
        }
        SysInfoType::Struct => {
            // "kern.boottime": 32-bit `struct timeval { tv_sec, tv_usec }`.
            // Report a plausible boot time: the current epoch minus a small
            // uptime, clamped to the i32 range of the guest field.
            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let tv_sec = now_secs.saturating_sub(60).min(i32::MAX as u64) as i32;
            let tv_usec: i32 = 0;
            let timeval: MutPtr<i32> = oldp.cast();
            env.mem.write(timeval, tv_sec);
            env.mem.write(timeval + 1, tv_usec);
        }
    }
    env.mem.write(oldlenp, len);
    0 // success
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(sysctl(_, _, _, _, _, _)),
    export_c_func!(sysctlbyname(_, _, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hw_byteorder_is_little_endian() {
        let (name, value) = INT_MAP
            .get(&SysCtlNamePath::Length2(CTL_HW, HW_BYTEORDER))
            .expect("hw.byteorder should have an integer name path");
        assert_eq!(*name, "hw.byteorder");
        assert!(matches!(value, SysInfoType::Int32(1234)));

        let value = STRING_MAP
            .get("hw.byteorder")
            .expect("hw.byteorder should be in the string map");
        assert!(matches!(value, SysInfoType::Int32(1234)));
    }

    #[test]
    fn hw_machine_arch_is_arm() {
        let (name, value) = INT_MAP
            .get(&SysCtlNamePath::Length2(CTL_HW, HW_MACHINE_ARCH))
            .expect("hw.machine_arch should have an integer name path");
        assert_eq!(*name, "hw.machine_arch");
        match value {
            SysInfoType::String(machine_arch) => assert_eq!(*machine_arch, b"arm"),
            _ => panic!("hw.machine_arch should be the string \"arm\""),
        }

        let value = STRING_MAP
            .get("hw.machine_arch")
            .expect("hw.machine_arch should be in the string map");
        match value {
            SysInfoType::String(machine_arch) => assert_eq!(*machine_arch, b"arm"),
            _ => panic!("hw.machine_arch should be the string \"arm\""),
        }
    }

    #[test]
    fn kern_boottime_is_registered() {
        let (name, value) = INT_MAP
            .get(&SysCtlNamePath::Length2(CTL_KERN, KERN_BOOTTIME))
            .expect("kern.boottime should have an integer name path");
        assert_eq!(*name, "kern.boottime");
        assert!(matches!(value, SysInfoType::Struct));

        let value = STRING_MAP
            .get("kern.boottime")
            .expect("kern.boottime should be in the string map");
        assert!(matches!(value, SysInfoType::Struct));
    }

    #[test]
    fn if_link_record_matches_darwin_if_msghdr_layout() {
        let record = build_if_link_record(2).expect("en0 should have an iflist record");
        assert_eq!(record.len(), 132);
        assert_eq!(u16::from_le_bytes([record[0x00], record[0x01]]), 132);
        assert_eq!(record[0x02], RTM_VERSION);
        assert_eq!(record[0x03], RTM_IFINFO);
        assert_eq!(record[0x04], RTA_IFP as u8);
        assert_eq!(record[0x0c..0x0e], 2u16.to_le_bytes());
        assert_eq!(record[0x70], 20); // sdl_len
        assert_eq!(record[0x71], AF_LINK as u8);
        assert_eq!(record[0x75], 3); // sdl_nlen
        assert_eq!(record[0x76], 6); // sdl_alen
        assert_eq!(&record[0x78..0x7b], b"en0");
        let mac_offset = 0x78 + record[0x75] as usize;
        assert_eq!(
            &record[mac_offset..mac_offset + 6],
            &[0x02, 0x00, 0x00, 0x00, 0x00, 0x02]
        );
        assert!(build_if_link_record(4).is_none());
    }
}
