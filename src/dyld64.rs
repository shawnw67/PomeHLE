/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Minimal dyld binding for the experimental ARM64 path.
//!
//! iOS 11-era ARM64 images use `LC_DYLD_INFO_ONLY` byte-code streams for
//! rebasing and binding. This module interprets those streams and points each
//! imported pointer at an HLE trampoline: a tiny guest-code sequence
//! `svc #index; ret` that the AArch64 CPU turns into a host call, returning to
//! the caller via `x30` exactly like a normal function.
//!
//! Deliberately not implemented yet:
//! - chained fixups (iOS 13+); detected and rejected with a clear error,
//! - export trie (`dlsym` of the main image),
//! - lazy binding on first use (we bind all lazy pointers eagerly; the guest
//!   cannot observe the difference because the stub just loads the pointer).

use crate::mach_o64::{LoadedImage64, Segment64Info};
use crate::mem64::Mem64;
use std::collections::HashMap;
use std::sync::Arc;

/// HLE trampoline arenas live here, away from the app's `__TEXT`
/// (0x1_0000_0000), the future stack (0x7_...) and heap.
pub const TRAMPOLINE_BASE: u64 = 0x5_0000_0000;
const TRAMPOLINE_ARENA_SIZE: u64 = 128 * 1024;
const TRAMPOLINE_SLOT_SIZE: u64 = 16;
const FAST_STUB_SIZE: u64 = 0x4000;
const FAST_DATA_BASE: u64 = TRAMPOLINE_BASE + TRAMPOLINE_ARENA_SIZE + FAST_STUB_SIZE;
const FAST_DATA_SIZE: u64 = 0x4000;
const OBJC_CACHE_BASE: u64 = FAST_DATA_BASE + FAST_DATA_SIZE;
const OBJC_CACHE_ENTRIES: usize = 2048;
const OBJC_CACHE_SIZE: u64 = (OBJC_CACHE_ENTRIES * 32) as u64;
const MAX_SVC_INDEX: u32 = 0xffff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundSymbol {
    pub name: String,
    /// Guest address of the pointer that was written.
    pub address: u64,
    /// Guest address the pointer now contains (a trampoline, or a real object
    /// address when the resolver supplied one directly).
    pub trampoline: u64,
    /// True when the pointer holds a real guest address rather than an HLE
    /// trampoline, e.g. `_OBJC_CLASS_$_NSObject`.
    pub direct: bool,
}

/// What the host wants dyld to write for an imported symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolResolution {
    /// Write this guest address directly (class objects, data symbols).
    Address(u64),
    /// Write an HLE trampoline that halts with `Svc(index)`.
    Trampoline,
    /// No implementation: still write a trampoline, and report the symbol.
    Missing,
}

#[derive(Debug, Default)]
pub struct BindReport {
    pub bound: Vec<BoundSymbol>,
    /// Symbols the host has no implementation for. They still get a
    /// trampoline so execution can continue to the next blocker, but a
    /// caller can use this list to report what is missing.
    pub unresolved: Vec<String>,
    pub rebased: usize,
    pub weak_bound: usize,
}

/// Owns the trampoline arena and the SVC index to symbol mapping.
pub struct Arm64Dyld {
    arena_base: u64,
    next_index: u32,
    by_name: HashMap<String, u64>,
    /// `names[index]` is the symbol for `svc #index`; index 0 is unused.
    names: Vec<Arc<str>>,
    fast_tls_mapped: bool,
    /// When `Some(bridge_addr)`, trampolines emit `movz w16, #index; b bridge`
    /// for direct native AArch64 execution instead of `svc #index; ret`.
    native_bridge: Option<u64>,
    /// Next writable 64-byte slot for unresolved C++ data symbols (`__ZGV*`,
    /// `__ZZ*`, etc.) in native mode so guest stores don't fault on RX pages
    /// or clobber adjacent code trampolines.
    native_data_next: u64,
}

const NATIVE_DATA_SYM_BASE: u64 = 0x5_0004_0000;
const NATIVE_DATA_SYM_SIZE: u64 = 0x10_0000; // 1 MiB (16,384 x 64-byte slots)

impl Arm64Dyld {
    pub fn new(mem: &mut Mem64) -> Result<Self, String> {
        mem.map_zeroed_range(TRAMPOLINE_BASE, TRAMPOLINE_ARENA_SIZE)
            .map_err(|e| format!("Could not map HLE trampoline arena: {e}"))?;
        Ok(Self {
            arena_base: TRAMPOLINE_BASE,
            next_index: 1,
            by_name: HashMap::new(),
            names: vec![Arc::from("")],
            fast_tls_mapped: false,
            native_bridge: None,
            native_data_next: NATIVE_DATA_SYM_BASE,
        })
    }

    /// Enable direct native AArch64 trampoline dispatch into `dispatch_fn`
    /// (requires `mem.is_native()`).
    pub fn enable_native_mode(
        &mut self,
        mem: &mut Mem64,
        dispatch_fn: crate::arm64_native::NativeHleDispatchFn,
    ) -> Result<u64, String> {
        if !mem.is_native() {
            return Err("enable_native_mode requires Mem64::new_native()".into());
        }
        let page = self.arena_base + TRAMPOLINE_ARENA_SIZE;
        if !self.fast_tls_mapped {
            Self::map_fast_stubs_page(mem, page)?;
            self.fast_tls_mapped = true;
        }
        let bridge_addr = page + 0xc00;
        let fn_addr = dispatch_fn as usize as u64;
        let lo = (fn_addr & 0xffff) as u32;
        let mid1 = ((fn_addr >> 16) & 0xffff) as u32;
        let mid2 = ((fn_addr >> 32) & 0xffff) as u32;
        let hi = ((fn_addr >> 48) & 0xffff) as u32;
        let bridge_insns: [u32; 36] = [
            0x9100_03f1,               // mov x17, sp
            0xd104_c3ff,               // sub sp, sp, #304
            0xa900_07e0,               // stp x0, x1, [sp, #0x00]
            0xa901_0fe2,               // stp x2, x3, [sp, #0x10]
            0xa902_17e4,               // stp x4, x5, [sp, #0x20]
            0xa903_1fe6,               // stp x6, x7, [sp, #0x30]
            0xa904_47e8,               // stp x8, x17, [sp, #0x40]
            0xa905_7bfd,               // stp x29, x30, [sp, #0x50]
            0xad03_07e0,               // stp q0, q1, [sp, #0x60]
            0xad04_0fe2,               // stp q2, q3, [sp, #0x80]
            0xad05_17e4,               // stp q4, q5, [sp, #0xa0]
            0xad06_1fe6,               // stp q6, q7, [sp, #0xc0]
            0xa90e_53f3,               // stp x19, x20, [sp, #0xe0]
            0xa90f_5bf5,               // stp x21, x22, [sp, #0xf0]
            0xa910_63f7,               // stp x23, x24, [sp, #0x100]
            0xa911_6bf9,               // stp x25, x26, [sp, #0x110]
            0xa912_73fb,               // stp x27, x28, [sp, #0x120]
            0x2a10_03e0,               // mov w0, w16
            0x9100_03e1,               // mov x1, sp
            0xd280_0011 | (lo << 5),   // movz x17, #lo
            0xf2a0_0011 | (mid1 << 5), // movk x17, #mid1, lsl #16
            0xf2c0_0011 | (mid2 << 5), // movk x17, #mid2, lsl #32
            0xf2e0_0011 | (hi << 5),   // movk x17, #hi, lsl #48
            0xd63f_0220,               // blr x17
            0xad43_07e0,               // ldp q0, q1, [sp, #0x60]
            0xad44_0fe2,               // ldp q2, q3, [sp, #0x80]
            0xad45_17e4,               // ldp q4, q5, [sp, #0xa0]
            0xad46_1fe6,               // ldp q6, q7, [sp, #0xc0]
            0xa945_7bfd,               // ldp x29, x30, [sp, #0x50]
            0xf940_23e8,               // ldr x8, [sp, #0x40]
            0xa943_1fe6,               // ldp x6, x7, [sp, #0x30]
            0xa942_17e4,               // ldp x4, x5, [sp, #0x20]
            0xa941_0fe2,               // ldp x2, x3, [sp, #0x10]
            0xa940_07e0,               // ldp x0, x1, [sp, #0x00]
            0x9104_c3ff,               // add sp, sp, #304
            0xd65f_03c0,               // ret
        ];
        Self::write_arm64_insns(mem, bridge_addr, &bridge_insns)?;
        mem.map_zeroed_range(NATIVE_DATA_SYM_BASE, NATIVE_DATA_SYM_SIZE)
            .map_err(|e| format!("Could not map native data symbol arena: {e}"))?;
        mem.make_executable(self.arena_base, TRAMPOLINE_ARENA_SIZE + FAST_STUB_SIZE)?;
        self.native_bridge = Some(bridge_addr);
        Ok(bridge_addr)
    }

    fn encode_branch_to_bridge(from_pc: u64, bridge_addr: u64) -> Result<u32, String> {
        let delta = (bridge_addr as i64) - (from_pc as i64);
        if delta % 4 != 0 || delta < -(1 << 27) || delta >= (1 << 27) {
            return Err(format!(
                "Native bridge out of branch range: delta={delta:#x}"
            ));
        }
        Ok(0x1400_0000 | (((delta >> 2) as u32) & 0x03ff_ffff))
    }

    /// Symbol behind an `svc #index` halt, if any.
    pub fn symbol_for_svc(&self, index: u32) -> Option<&str> {
        match self.names.get(index as usize) {
            Some(name) => {
                let text: &str = name;
                if text.is_empty() {
                    None
                } else {
                    Some(text)
                }
            }
            None => None,
        }
    }

    /// Cheaply cloneable symbol name for the hot `dispatch_svc` path, which
    /// must not keep `self` borrowed while it mutates the session.
    pub fn symbol_for_svc_rc(&self, index: u32) -> Option<Arc<str>> {
        self.names
            .get(index as usize)
            .filter(|name| !name.is_empty())
            .cloned()
    }

    /// Publish the active guest thread ID to the fast-data page so guest-side
    /// `_pthread_mutex_lock` / `_pthread_mutex_unlock` stubs can check and
    /// record lock ownership without exiting the JIT.
    pub fn set_current_thread(&self, mem: &mut Mem64, tid: u64) {
        if self.fast_tls_mapped {
            let _ = mem.write_bytes(FAST_DATA_BASE, &tid.to_le_bytes());
        }
    }

    /// Populate one slot in the guest-side `_objc_msgSend` direct-mapped inline
    /// cache so subsequent calls to `(isa, selector)` tail-call directly to
    /// `imp` inside the JIT with zero SVC exits.
    pub fn insert_objc_cache(&self, mem: &mut Mem64, isa: u64, selector: u64, imp: u64) {
        if !self.fast_tls_mapped || isa == 0 || selector == 0 || imp == 0 {
            return;
        }
        let h = isa ^ selector;
        let idx = ((h ^ (h >> 11)) & (OBJC_CACHE_ENTRIES as u64 - 1)) as u64;
        let addr = OBJC_CACHE_BASE + (idx << 5);
        let mut entry = [0u8; 24];
        entry[0..8].copy_from_slice(&isa.to_le_bytes());
        entry[8..16].copy_from_slice(&selector.to_le_bytes());
        entry[16..24].copy_from_slice(&imp.to_le_bytes());
        let _ = mem.write_bytes(addr, &entry);
    }

    /// Clear all entries in the guest-side `_objc_msgSend` cache (e.g. after
    /// dynamic method addition or swizzling).
    pub fn invalidate_objc_cache(&self, mem: &mut Mem64) {
        if self.fast_tls_mapped {
            let zeros = vec![0u8; OBJC_CACHE_SIZE as usize];
            let _ = mem.write_bytes(OBJC_CACHE_BASE, &zeros);
        }
    }

    pub fn trampoline_for(&mut self, name: &str, mem: &mut Mem64) -> Result<u64, String> {
        if let Some(address) = self.by_name.get(name) {
            return Ok(*address);
        }
        // In native mode, unresolved C++ data symbols (guard variables, static
        // objects, typeinfo/vtable placeholders) must live in writable memory,
        // not on the RX code trampoline page.
        if self.native_bridge.is_some()
            && (name.starts_with("__ZGV")
                || name.starts_with("__ZZ")
                || name.starts_with("__ZTV")
                || name.starts_with("__ZTI")
                || name.starts_with("__ZTS")
                || (name.starts_with("__ZN") && name.ends_with('E')))
        {
            let addr = self.native_data_next;
            if addr + 64 <= NATIVE_DATA_SYM_BASE + NATIVE_DATA_SYM_SIZE {
                self.native_data_next = addr + 64;
                self.by_name.insert(name.to_string(), addr);
                return Ok(addr);
            }
        }
        let fast_tls = std::env::var_os("POMEHLE_ARM64_FAST_TLS").map_or(true, |v| v != "0");
        let fast_stubs = std::env::var_os("POMEHLE_ARM64_FAST_STUBS").map_or(true, |v| v != "0");
        let is_fast_tls = self.native_bridge.is_none()
            && matches!(
                name,
                "_pthread_getspecific"
                    | "_pthread_self"
                    | "_objc_unsafeClaimAutoreleasedReturnValue"
            );
        let is_fast_libc = matches!(
            name,
            "_memcpy"
                | "___memcpy_chk"
                | "_memmove"
                | "_memset"
                | "_bzero"
                | "_memcmp"
                | "_strlen"
                | "_strcmp"
                | "_OSAtomicAdd32"
                | "_OSAtomicAdd32Barrier"
                | "_OSAtomicAdd64"
                | "_OSAtomicAdd64Barrier"
                | "_OSAtomicIncrement32"
                | "_OSAtomicIncrement32Barrier"
                | "_OSAtomicDecrement32"
                | "_OSAtomicDecrement32Barrier"
                | "_OSAtomicIncrement64"
                | "_OSAtomicIncrement64Barrier"
                | "_OSAtomicDecrement64"
                | "_OSAtomicDecrement64Barrier"
        );
        if (is_fast_tls && fast_tls) || (is_fast_libc && fast_stubs) {
            let page = self.arena_base + TRAMPOLINE_ARENA_SIZE;
            if !self.fast_tls_mapped {
                Self::map_fast_stubs_page(mem, page)?;
                self.fast_tls_mapped = true;
            }
            let fast = match name {
                "_pthread_getspecific" => page,
                "_pthread_self" => page + 0x100,
                "_objc_unsafeClaimAutoreleasedReturnValue" => page + 0x200,
                "_memcpy" | "___memcpy_chk" => page + 0x300,
                "_memmove" => page + 0x380,
                "_memset" => page + 0x400,
                "_bzero" => page + 0x480,
                "_memcmp" => page + 0x500,
                "_strlen" => page + 0x580,
                "_strcmp" => page + 0x900,
                "_OSAtomicAdd32" | "_OSAtomicAdd32Barrier" => page + 0x980,
                "_OSAtomicAdd64" | "_OSAtomicAdd64Barrier" => page + 0x9a0,
                "_OSAtomicIncrement32" | "_OSAtomicIncrement32Barrier" => page + 0x9c0,
                "_OSAtomicDecrement32" | "_OSAtomicDecrement32Barrier" => page + 0x9e0,
                "_OSAtomicIncrement64" | "_OSAtomicIncrement64Barrier" => page + 0xa00,
                "_OSAtomicDecrement64" | "_OSAtomicDecrement64Barrier" => page + 0xa20,
                _ => unreachable!(),
            };
            self.by_name.insert(name.to_string(), fast);
            return Ok(fast);
        }
        if self.next_index > MAX_SVC_INDEX {
            return Err("Too many HLE symbols for a 16-bit SVC index".into());
        }
        let svc_index = self.next_index;
        let svc = 0xd400_0001u32 | ((svc_index & 0xffff) << 5);
        let ret = 0xd65f_03c0u32;
        let fast_hybrid_offset = if fast_stubs && self.native_bridge.is_none() {
            match name {
                "_pthread_mutex_lock" => Some(0x600u64),
                "_pthread_mutex_trylock" => Some(0x680u64),
                "__ZNSt3__15mutex4lockEv" => Some(0x700u64),
                "_pthread_mutex_unlock" => Some(0x780u64),
                "__ZNSt3__15mutex6unlockEv" => Some(0x800u64),
                "_objc_msgSend" => Some(0x880u64),
                _ => None,
            }
        } else {
            None
        };
        if let Some(offset) = fast_hybrid_offset {
            let page = self.arena_base + TRAMPOLINE_ARENA_SIZE;
            if !self.fast_tls_mapped {
                Self::map_fast_stubs_page(mem, page)?;
                self.fast_tls_mapped = true;
            }
            let stub_addr = page + offset;
            match name {
                "_pthread_mutex_lock" | "_pthread_mutex_trylock" | "__ZNSt3__15mutex4lockEv" => {
                    Self::emit_fast_mutex_lock(mem, stub_addr, svc)?;
                }
                "_pthread_mutex_unlock" | "__ZNSt3__15mutex6unlockEv" => {
                    Self::emit_fast_mutex_unlock(mem, stub_addr, svc)?;
                }
                "_objc_msgSend" => {
                    Self::emit_fast_objc_msg_send(mem, stub_addr, svc)?;
                }
                _ => unreachable!(),
            }
            self.by_name.insert(name.to_string(), stub_addr);
            self.names.push(Arc::from(name));
            self.next_index += 1;
            return Ok(stub_addr);
        }
        let slot = (svc_index as u64 - 1) * TRAMPOLINE_SLOT_SIZE;
        if slot + TRAMPOLINE_SLOT_SIZE > TRAMPOLINE_ARENA_SIZE {
            return Err("HLE trampoline arena exhausted".into());
        }
        let address = self.arena_base + slot;
        if std::env::var_os("POMEHLE_ARM64_TRAMP_TRACE").is_some() {
            eprintln!("[tramp] #{} {:#x} {}", svc_index, address, name);
        }
        // Nil-guard fast path for hot ObjC ARC calls: if x0 == 0 (nil), return
        // immediately in guest JIT without trapping out via SVC.
        let is_nil_noop_arc = fast_stubs
            && matches!(
                name,
                "_objc_retain"
                    | "_objc_release"
                    | "_objc_autorelease"
                    | "_objc_retainAutorelease"
                    | "_objc_retainAutoreleasedReturnValue"
                    | "_objc_retainAutoreleaseReturnValue"
                    | "_objc_autoreleaseReturnValue"
                    | "_objc_retainBlock"
            );
        if let Some(bridge_addr) = self.native_bridge {
            let op = crate::arm64_native::fast_op_for_symbol(name);
            crate::arm64_native::NATIVE_SVC_FAST_OP[svc_index as usize]
                .store(op, std::sync::atomic::Ordering::Release);
            let movz_w16 = 0x5280_0010 | ((svc_index & 0xffff) << 5);
            mem.make_writable(address, TRAMPOLINE_SLOT_SIZE)?;
            if is_nil_noop_arc {
                // cbz x0, +12 (ret) ; movz w16, #index ; b bridge ; ret
                let b_bridge = Self::encode_branch_to_bridge(address + 8, bridge_addr)?;
                Self::write_arm64_insns(mem, address, &[0xb400_0060, movz_w16, b_bridge, ret])?;
            } else {
                // movz w16, #index ; b bridge
                let b_bridge = Self::encode_branch_to_bridge(address + 4, bridge_addr)?;
                Self::write_arm64_insns(mem, address, &[movz_w16, b_bridge])?;
            }
            mem.make_executable(address, TRAMPOLINE_SLOT_SIZE)?;
        } else if is_nil_noop_arc {
            // cbz x0, +8 ; svc #index ; ret
            Self::write_arm64_insns(mem, address, &[0xb400_0040, svc, ret])?;
        } else {
            // svc #index ; ret
            Self::write_arm64_insns(mem, address, &[svc, ret])?;
        }
        self.by_name.insert(name.to_string(), address);
        self.names.push(Arc::from(name));
        self.next_index += 1;
        Ok(address)
    }

    fn emit_mov_u64(out: &mut Vec<u32>, rd: u32, val: u64) {
        let lo = (val & 0xffff) as u32;
        let mid1 = ((val >> 16) & 0xffff) as u32;
        let mid2 = ((val >> 32) & 0xffff) as u32;
        out.push(0xd280_0000 | (lo << 5) | rd); // movz x_rd, #lo
        out.push(0xf2a0_0000 | (mid1 << 5) | rd); // movk x_rd, #mid1, lsl #16
        out.push(0xf2c0_0000 | (mid2 << 5) | rd); // movk x_rd, #mid2, lsl #32
    }

    /// Guest fast path for uncontended `_pthread_mutex_lock` / `trylock` /
    /// `std::mutex::lock`. Falls back to `svc` on NULL, uninitialized,
    /// already-locked, or recursive/host-managed mutexes.
    fn emit_fast_mutex_lock(mem: &mut Mem64, addr: u64, svc: u32) -> Result<(), String> {
        let mut insns = Vec::with_capacity(20);
        insns.push(0xb400_0240); //  0: cbz x0, +72 (18: slow_svc)
        insns.push(0xb940_0009); //  1: ldr w9, [x0] (sig)
        insns.push(0x5295_74ea); //  2: movz w10, #0xaba7
        insns.push(0x72a6_554a); //  3: movk w10, #0x32aa, lsl #16
        insns.push(0x6b0a_013f); //  4: cmp w9, w10
        insns.push(0x5400_01a1); //  5: b.ne +52 (18: slow_svc)
        insns.push(0xb940_040a); //  6: ldr w10, [x0, #4] (fast_state)
        insns.push(0x3500_016a); //  7: cbnz w10, +44 (18: slow_svc)
        Self::emit_mov_u64(&mut insns, 11, FAST_DATA_BASE); // 8..10: x11 = CURRENT_THREAD_ADDR
        insns.push(0xf940_016b); // 11: ldr x11, [x11]
        insns.push(0xb400_00cb); // 12: cbz x11, +24 (18: slow_svc)
        insns.push(0x5280_002a); // 13: movz w10, #1
        insns.push(0xb900_040a); // 14: str w10, [x0, #4] (fast_state = 1)
        insns.push(0xf900_040b); // 15: str x11, [x0, #8] (owner = current_thread)
        insns.push(0x5280_0000); // 16: movz w0, #0
        insns.push(0xd65f_03c0); // 17: ret
        insns.push(svc); // 18: slow_svc
        insns.push(0xd65f_03c0); // 19: ret
        Self::write_arm64_insns(mem, addr, &insns)
    }

    /// Guest fast path for uncontended `_pthread_mutex_unlock` /
    /// `std::mutex::unlock`. Falls back to `svc` on NULL, uninitialized,
    /// unlocked, wrong owner, or recursive/contended (`fast_state == 2`).
    fn emit_fast_mutex_unlock(mem: &mut Mem64, addr: u64, svc: u32) -> Result<(), String> {
        let mut insns = Vec::with_capacity(22);
        insns.push(0xb400_0280); //  0: cbz x0, +80 (20: slow_svc)
        insns.push(0xb940_0009); //  1: ldr w9, [x0] (sig)
        insns.push(0x5295_74ea); //  2: movz w10, #0xaba7
        insns.push(0x72a6_554a); //  3: movk w10, #0x32aa, lsl #16
        insns.push(0x6b0a_013f); //  4: cmp w9, w10
        insns.push(0x5400_01e1); //  5: b.ne +60 (20: slow_svc)
        insns.push(0xb940_040a); //  6: ldr w10, [x0, #4] (fast_state)
        insns.push(0x7100_055f); //  7: cmp w10, #1
        insns.push(0x5400_0181); //  8: b.ne +48 (20: slow_svc)
        Self::emit_mov_u64(&mut insns, 11, FAST_DATA_BASE); // 9..11: x11 = CURRENT_THREAD_ADDR
        insns.push(0xf940_016b); // 12: ldr x11, [x11]
        insns.push(0xf940_040c); // 13: ldr x12, [x0, #8] (owner)
        insns.push(0xeb0c_017f); // 14: cmp x11, x12
        insns.push(0x5400_00a1); // 15: b.ne +20 (20: slow_svc)
        insns.push(0xb900_041f); // 16: str wzr, [x0, #4] (fast_state = 0)
        insns.push(0xf900_041f); // 17: str xzr, [x0, #8] (owner = 0)
        insns.push(0x5280_0000); // 18: movz w0, #0
        insns.push(0xd65f_03c0); // 19: ret
        insns.push(svc); // 20: slow_svc
        insns.push(0xd65f_03c0); // 21: ret
        Self::write_arm64_insns(mem, addr, &insns)
    }

    /// Guest-side `_objc_msgSend` fast-path cache: returns 0 immediately on
    /// nil receiver/selector, probes the 2048-entry direct-mapped `(isa, sel)`
    /// cache and tail-calls `br x17` on hit, and falls back to `svc` on miss
    /// or host/tagged receivers.
    fn emit_fast_objc_msg_send(mem: &mut Mem64, addr: u64, svc: u32) -> Result<(), String> {
        let mut insns = Vec::with_capacity(26);
        insns.push(0xb400_02a0); //  0: cbz x0, +84 (21: ret_nil)
        insns.push(0xb400_0281); //  1: cbz x1, +80 (21: ret_nil)
        insns.push(0xd364_fc09); //  2: lsr x9, x0, #36
        insns.push(0xb500_02a9); //  3: cbnz x9, +84 (24: slow_svc)
        insns.push(0xf940_0009); //  4: ldr x9, [x0] (isa)
        insns.push(0xb400_0269); //  5: cbz x9, +76 (24: slow_svc)
        insns.push(0xca01_012a); //  6: eor x10, x9, x1
        insns.push(0xca4a_2d4a); //  7: eor x10, x10, x10, lsr #11
        insns.push(0x9240_294a); //  8: and x10, x10, #0x7ff
        Self::emit_mov_u64(&mut insns, 11, OBJC_CACHE_BASE); // 9..11: x11 = OBJC_CACHE_BASE
        insns.push(0x8b0a_156b); // 12: add x11, x11, x10, lsl #5
        insns.push(0xa940_356c); // 13: ldp x12, x13, [x11]
        insns.push(0xeb09_019f); // 14: cmp x12, x9
        insns.push(0x5400_0121); // 15: b.ne +36 (24: slow_svc)
        insns.push(0xeb01_01bf); // 16: cmp x13, x1
        insns.push(0x5400_00e1); // 17: b.ne +28 (24: slow_svc)
        insns.push(0xf940_0971); // 18: ldr x17, [x11, #16] (imp)
        insns.push(0xb400_00b1); // 19: cbz x17, +20 (24: slow_svc)
        insns.push(0xd61f_0220); // 20: br x17 (tail-call guest IMP)
        insns.push(0xd280_0000); // 21: ret_nil: mov x0, #0
        insns.push(0x9e67_03e0); // 22: fmov d0, xzr
        insns.push(0xd65f_03c0); // 23: ret
        insns.push(svc); // 24: slow_svc
        insns.push(0xd65f_03c0); // 25: ret
        Self::write_arm64_insns(mem, addr, &insns)
    }

    fn write_arm64_insns(mem: &mut Mem64, addr: u64, insns: &[u32]) -> Result<(), String> {
        let mut bytes = Vec::with_capacity(insns.len() * 4);
        for insn in insns {
            bytes.extend_from_slice(&insn.to_le_bytes());
        }
        mem.write_bytes(addr, &bytes)
            .ok_or_else(|| format!("Could not write ARM64 stub at {addr:#x}"))
    }

    /// Map the fast-stub executable page plus separate writable pages for
    /// runtime state (`current_thread`) and the 2048-entry ObjC inline cache
    /// so writes to data never invalidate JIT code blocks.
    fn map_fast_stubs_page(mem: &mut Mem64, page: u64) -> Result<(), String> {
        mem.map_zeroed_range(page, FAST_STUB_SIZE)
            .map_err(|e| format!("Could not map fast stubs page: {e}"))?;
        mem.map_zeroed_range(FAST_DATA_BASE, FAST_DATA_SIZE)
            .map_err(|e| format!("Could not map fast data page: {e}"))?;
        mem.map_zeroed_range(OBJC_CACHE_BASE, OBJC_CACHE_SIZE)
            .map_err(|e| format!("Could not map ObjC inline cache: {e}"))?;
        // +0x000: _pthread_getspecific(key=x0)
        Self::write_arm64_insns(
            mem,
            page,
            &[
                0xd53b_d041, // mrs x1, tpidr_el0
                0xb400_00e1, // cbz x1, +28 -> mov x0,#0; ret
                0xd104_0002, // sub x2, x0, #0x100
                0xf108_005f, // cmp x2, #0x200
                0x5400_0082, // b.hs +16 -> mov x0,#0; ret
                0x9104_0042, // add x2, x2, #0x100
                0xf862_7820, // ldr x0, [x1, x2, lsl #3]
                0xd65f_03c0, // ret
                0xd280_0000, // mov x0, #0
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x100: _pthread_self()
        Self::write_arm64_insns(mem, page + 0x100, &[0xd53b_d040, 0xd65f_03c0])?;
        // +0x200: _objc_unsafeClaimAutoreleasedReturnValue(obj=x0)
        Self::write_arm64_insns(mem, page + 0x200, &[0xd65f_03c0])?;
        // +0x300: _memcpy / ___memcpy_chk(dst=x0, src=x1, len=x2) -> x0
        Self::write_arm64_insns(
            mem,
            page + 0x300,
            &[
                0xaa00_03e3, // mov x3, x0
                0xf100_405f, // cmp x2, #16
                0x5400_00c3, // b.lo +24 -> tail
                0xa8c1_1424, // ldp x4, x5, [x1], #16
                0xa881_1464, // stp x4, x5, [x3], #16
                0xd100_4042, // sub x2, x2, #16
                0xf100_405f, // cmp x2, #16
                0x54ff_ff82, // b.hs -16
                0xb400_00a2, // cbz x2, +20 -> ret
                0x3840_1424, // ldrb w4, [x1], #1
                0x3800_1464, // strb w4, [x3], #1
                0xf100_0442, // subs x2, x2, #1
                0x54ff_ffa1, // b.ne -12
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x380: _memmove(dst=x0, src=x1, len=x2) -> x0
        // If unsigned (dst - src) >= len, branch to _memcpy at -0x80 (-32
        // insns).
        Self::write_arm64_insns(
            mem,
            page + 0x380,
            &[
                0xb400_0162, // cbz x2, +44 -> ret
                0xcb01_0003, // sub x3, x0, x1
                0xeb02_007f, // cmp x3, x2
                0x5400_0043, // b.lo +8 -> backward copy
                0x17ff_ffdc, // b -0x90 (page + 0x300 = _memcpy)
                0x8b02_0003, // add x3, x0, x2
                0x8b02_0024, // add x4, x1, x2
                0x385f_fc85, // ldrb w5, [x4, #-1]!
                0x381f_fc65, // strb w5, [x3, #-1]!
                0xf100_0442, // subs x2, x2, #1
                0x54ff_ffa1, // b.ne -12
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x400: _memset(dst=x0, byte=w1, len=x2) -> x0
        Self::write_arm64_insns(
            mem,
            page + 0x400,
            &[
                0xaa00_03e3, // mov x3, x0
                0x9240_1c24, // and x4, x1, #0xff
                0xaa04_2084, // orr x4, x4, x4, lsl #8
                0xaa04_4084, // orr x4, x4, x4, lsl #16
                0xaa04_8084, // orr x4, x4, x4, lsl #32
                0xf100_405f, // cmp x2, #16
                0x5400_00a3, // b.lo +20 -> tail
                0xa881_1064, // stp x4, x4, [x3], #16
                0xd100_4042, // sub x2, x2, #16
                0xf100_405f, // cmp x2, #16
                0x54ff_ffa2, // b.hs -12
                0xb400_0082, // cbz x2, +16 -> ret
                0x3800_1464, // strb w4, [x3], #1
                0xf100_0442, // subs x2, x2, #1
                0x54ff_ffc1, // b.ne -8
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x480: _bzero(dst=x0, len=x1)
        Self::write_arm64_insns(
            mem,
            page + 0x480,
            &[
                0xaa01_03e2, // mov x2, x1
                0xd280_0001, // mov x1, #0
                0x17ff_ffde, // b -0x88 (page + 0x400 = _memset)
            ],
        )?;
        // +0x500: _memcmp(a=x0, b=x1, len=x2) -> w0
        Self::write_arm64_insns(
            mem,
            page + 0x500,
            &[
                0xb400_00e2, // cbz x2, +28 -> mov x0,#0; ret
                0x3840_1403, // ldrb w3, [x0], #1
                0x3840_1424, // ldrb w4, [x1], #1
                0x6b04_0065, // subs w5, w3, w4
                0x5400_00a1, // b.ne +20 -> sxtw x0,w5; ret
                0xf100_0442, // subs x2, x2, #1
                0x54ff_ff61, // b.ne -20
                0xd280_0000, // mov x0, #0
                0xd65f_03c0, // ret
                0x9340_7ca0, // sxtw x0, w5
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x580: _strlen(s=x0) -> x0
        Self::write_arm64_insns(
            mem,
            page + 0x580,
            &[
                0xaa00_03e1, // mov x1, x0
                0xb400_00a0, // cbz x0, +20 -> ret
                0x3840_1422, // ldrb w2, [x1], #1
                0x35ff_ffe2, // cbnz w2, -4
                0xcb00_0020, // sub x0, x1, x0
                0xd100_0400, // sub x0, x0, #1
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x900: _strcmp(a=x0, b=x1) -> w0
        Self::write_arm64_insns(
            mem,
            page + 0x900,
            &[
                0x3840_1402, // ldrb w2, [x0], #1
                0x3840_1423, // ldrb w3, [x1], #1
                0x6b03_0044, // subs w4, w2, w3
                0x5400_0041, // b.ne +8 -> sxtw x0, w4
                0x35ff_ff82, // cbnz w2, -16 -> loop
                0x9340_7c80, // sxtw x0, w4
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x980: _OSAtomicAdd32[Barrier](amount=w0, ptr=x1) -> new w0
        // Multi-core safe via ldaxr/stlxr acquire-release exclusive loop.
        Self::write_arm64_insns(
            mem,
            page + 0x980,
            &[
                0x885f_fc29, // ldaxr w9, [x1]
                0x0b00_012a, // add w10, w9, w0
                0x880b_fc2a, // stlxr w11, w10, [x1]
                0x35ff_ffab, // cbnz w11, -12
                0x2a0a_03e0, // mov w0, w10
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x9a0: _OSAtomicAdd64[Barrier](amount=x0, ptr=x1) -> new x0
        Self::write_arm64_insns(
            mem,
            page + 0x9a0,
            &[
                0xc85f_fc29, // ldaxr x9, [x1]
                0x8b00_012a, // add x10, x9, x0
                0xc80b_fc2a, // stlxr w11, x10, [x1]
                0x35ff_ffab, // cbnz w11, -12
                0xaa0a_03e0, // mov x0, x10
                0xd65f_03c0, // ret
            ],
        )?;
        // +0x9c0: _OSAtomicIncrement32[Barrier](ptr=x0) -> new w0
        Self::write_arm64_insns(
            mem,
            page + 0x9c0,
            &[
                0xaa00_03e1,
                0xb940_0029,
                0x1100_0520,
                0xb900_0020,
                0xd65f_03c0,
            ],
        )?;
        // +0x9e0: _OSAtomicDecrement32[Barrier](ptr=x0) -> new w0
        Self::write_arm64_insns(
            mem,
            page + 0x9e0,
            &[
                0xaa00_03e1,
                0xb940_0029,
                0x5100_0520,
                0xb900_0020,
                0xd65f_03c0,
            ],
        )?;
        // +0xa00: _OSAtomicIncrement64[Barrier](ptr=x0) -> new x0
        Self::write_arm64_insns(
            mem,
            page + 0xa00,
            &[
                0xaa00_03e1,
                0xf940_0029,
                0x9100_0520,
                0xf900_0020,
                0xd65f_03c0,
            ],
        )?;
        // +0xa20: _OSAtomicDecrement64[Barrier](ptr=x0) -> new x0
        Self::write_arm64_insns(
            mem,
            page + 0xa20,
            &[
                0xaa00_03e1,
                0xf940_0029,
                0xd100_0520,
                0xf900_0020,
                0xd65f_03c0,
            ],
        )?;
        Ok(())
    }

    /// Interpret rebase/bind/lazy-bind streams for one image.
    ///
    /// `resolve` reports whether the host implements a symbol. Unknown symbols
    /// are still bound (to a trampoline that will report `Svc(index)`), so the
    /// first missing dependency is observable instead of a hard failure.
    pub fn bind_image(
        &mut self,
        bytes: &[u8],
        image: &LoadedImage64,
        mem: &mut Mem64,
        slide: u64,
        resolve: &mut dyn FnMut(&str) -> SymbolResolution,
    ) -> Result<BindReport, String> {
        let rebased = self.rebase_image(bytes, image, mem, slide)?;
        let mut report = self.bind_symbols(bytes, image, mem, slide, resolve)?;
        report.rebased = rebased;
        Ok(report)
    }

    /// Slide local pointers for one image without binding external symbols.
    /// The framework loader uses this before parsing ObjC metadata so that
    /// class list, selector and method pointers already carry the image slide
    /// while classes are registered ahead of symbol binding.
    pub fn rebase_image(
        &mut self,
        bytes: &[u8],
        image: &LoadedImage64,
        mem: &mut Mem64,
        slide: u64,
    ) -> Result<usize, String> {
        if image.chained_fixups.is_some() {
            let parsed = parse_chained_fixups(bytes, image, slide)?;
            let mut count = 0usize;
            for entry in parsed.entries {
                if let ChainedFixupKind::Rebase { value } = entry.kind {
                    write_pointer(mem, entry.address, value)?;
                    count += 1;
                }
            }
            return Ok(count);
        }
        let Some(info) = image.dyld_info else {
            return Ok(0);
        };
        if info.rebase_size == 0 {
            return Ok(0);
        }
        let stream = stream_at(bytes, info.rebase_off, info.rebase_size, "rebase")?;
        rebase_stream(stream, image, mem, slide)
    }

    /// Bind external symbols (including lazy and weak streams) for an image
    /// whose local pointers were already rebased. Rebase is deliberately not
    /// repeated here.
    pub fn bind_symbols(
        &mut self,
        bytes: &[u8],
        image: &LoadedImage64,
        mem: &mut Mem64,
        slide: u64,
        resolve: &mut dyn FnMut(&str) -> SymbolResolution,
    ) -> Result<BindReport, String> {
        let mut report = BindReport::default();
        let mut resolved_cache: HashMap<String, SymbolResolution> = HashMap::new();
        if image.chained_fixups.is_some() {
            let parsed = parse_chained_fixups(bytes, image, slide)?;
            for entry in parsed.entries {
                let ChainedFixupKind::Bind {
                    import_index,
                    addend,
                    weak,
                } = entry.kind
                else {
                    continue;
                };
                let import = &parsed.imports[import_index];
                let name = import.name.as_str();
                let resolution = match resolved_cache.get(name) {
                    Some(cached) => *cached,
                    None => {
                        let resolution = resolve(name);
                        resolved_cache.insert(name.to_string(), resolution);
                        resolution
                    }
                };
                if resolution == SymbolResolution::Missing
                    && !report.unresolved.iter().any(|n| n == name)
                {
                    report.unresolved.push(name.to_string());
                }
                let (target, direct) = match resolution {
                    SymbolResolution::Address(address) => {
                        (address.wrapping_add(addend as u64), true)
                    }
                    SymbolResolution::Trampoline | SymbolResolution::Missing => {
                        let trampoline = self.trampoline_for(name, mem)?;
                        (trampoline.wrapping_add(addend as u64), false)
                    }
                };
                write_pointer(mem, entry.address, target)?;
                report.bound.push(BoundSymbol {
                    name: name.to_string(),
                    address: entry.address,
                    trampoline: target,
                    direct,
                });
                if weak {
                    report.weak_bound += 1;
                }
            }
            return Ok(report);
        }
        let Some(info) = image.dyld_info else {
            return Ok(report);
        };

        if info.bind_size > 0 {
            let stream = stream_at(bytes, info.bind_off, info.bind_size, "bind")?;
            bind_stream(
                stream,
                false,
                image,
                mem,
                slide,
                self,
                resolve,
                &mut resolved_cache,
                &mut report,
            )?;
        }
        if info.lazy_bind_size > 0 {
            let stream = stream_at(bytes, info.lazy_bind_off, info.lazy_bind_size, "lazy bind")?;
            bind_stream(
                stream,
                true,
                image,
                mem,
                slide,
                self,
                resolve,
                &mut resolved_cache,
                &mut report,
            )?;
        }
        if info.weak_bind_size > 0 {
            let stream = stream_at(bytes, info.weak_bind_off, info.weak_bind_size, "weak bind")?;
            // Weak binds are applied like normal binds; a missing weak symbol
            // should be zero, but reporting it as unresolved is more useful
            // while the runtime is incomplete.
            let before = report.bound.len();
            bind_stream(
                stream,
                false,
                image,
                mem,
                slide,
                self,
                resolve,
                &mut resolved_cache,
                &mut report,
            )?;
            report.weak_bound = report.bound.len() - before;
        }
        Ok(report)
    }
}

fn stream_at<'a>(bytes: &'a [u8], offset: u32, size: u32, what: &str) -> Result<&'a [u8], String> {
    let start = offset as usize;
    let end = start
        .checked_add(size as usize)
        .ok_or_else(|| format!("{what} stream range overflows"))?;
    bytes
        .get(start..end)
        .ok_or_else(|| format!("{what} stream lies outside the image"))
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn u8(&mut self) -> Result<u8, String> {
        let byte = *self
            .bytes
            .get(self.pos)
            .ok_or("Truncated dyld opcode stream")?;
        self.pos += 1;
        Ok(byte)
    }

    fn uleb(&mut self) -> Result<u64, String> {
        let mut result = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = self.u8()?;
            if shift >= 64 {
                return Err("ULEB128 overflow".into());
            }
            result |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn sleb(&mut self) -> Result<i64, String> {
        let mut result = 0i64;
        let mut shift = 0u32;
        loop {
            let byte = self.u8()?;
            if shift >= 64 {
                return Err("SLEB128 overflow".into());
            }
            result |= ((byte & 0x7f) as i64) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && byte & 0x40 != 0 {
                    result |= -1i64 << shift;
                }
                return Ok(result);
            }
        }
    }

    fn cstr(&mut self) -> Result<String, String> {
        let start = self.pos;
        let end = self.bytes[start..]
            .iter()
            .position(|b| *b == 0)
            .map(|i| start + i)
            .ok_or("Unterminated symbol name in dyld stream")?;
        let name = String::from_utf8(self.bytes[start..end].to_vec())
            .map_err(|_| "Symbol name is not UTF-8")?;
        self.pos = end + 1;
        Ok(name)
    }
}

fn segment_address(
    segments: &[Segment64Info],
    segment: usize,
    offset: u64,
    slide: u64,
    write_size: u64,
) -> Result<u64, String> {
    let seg = segments
        .get(segment)
        .ok_or_else(|| format!("dyld segment index {segment} out of range"))?;
    let end = offset
        .checked_add(write_size)
        .ok_or("dyld segment offset overflow")?;
    if end > seg.vmsize {
        return Err(format!(
            "dyld write at {}+{:#x} exceeds segment {} size {:#x}",
            seg.name, offset, seg.name, seg.vmsize
        ));
    }
    seg.vmaddr
        .checked_add(slide)
        .and_then(|base| base.checked_add(offset))
        .ok_or_else(|| "dyld address overflow".to_string())
}

fn write_pointer(mem: &mut Mem64, address: u64, value: u64) -> Result<(), String> {
    mem.write_bytes(address, &value.to_le_bytes())
        .ok_or_else(|| format!("dyld write at {address:#x} is outside mapped memory"))
}

/// `ADD_ADDR_ULEB` is documented as unsigned, but ld64 emits negative
/// displacements as a 64-bit two's-complement value (e.g. `-0x320` becomes
/// 0xffff_ffff_ffff_fce0) when compacting class-reference binds. Apple's dyld
/// applies the delta with signed arithmetic, and so must we.
fn add_delta(offset: u64, delta: u64) -> Result<u64, String> {
    let new = offset as i128 + (delta as i64) as i128;
    if new < 0 || new > u64::MAX as i128 {
        return Err(format!(
            "dyld address delta {delta:#x} moves {offset:#x} out of range"
        ));
    }
    Ok(new as u64)
}

// ---------------------------------------------------------------------------
// Chained fixups (LC_DYLD_CHAINED_FIXUPS, iOS 13+)
// ---------------------------------------------------------------------------

const DYLD_CHAINED_PTR_64: u16 = 2;
const DYLD_CHAINED_PTR_64_OFFSET: u16 = 6;
const DYLD_CHAINED_PTR_START_NONE: u16 = 0xffff;
const DYLD_CHAINED_PTR_START_MULTI: u16 = 0x8000;
const DYLD_CHAINED_PTR_START_LAST: u32 = 0x8000;
const MAX_CHAINED_FIXUPS: usize = 4_000_000;

#[derive(Debug, Clone)]
struct ChainedImport {
    name: String,
    addend: i64,
    weak: bool,
}

#[derive(Debug, Clone)]
enum ChainedFixupKind {
    Rebase {
        value: u64,
    },
    Bind {
        import_index: usize,
        addend: i64,
        weak: bool,
    },
}

#[derive(Debug, Clone)]
struct ChainedFixupEntry {
    address: u64,
    kind: ChainedFixupKind,
}

struct ParsedChainedFixups {
    imports: Vec<ChainedImport>,
    entries: Vec<ChainedFixupEntry>,
}

fn chained_u16(data: &[u8], offset: usize, what: &str) -> Result<u16, String> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or_else(|| format!("{what}: truncated 16-bit field at {offset:#x}"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn chained_u32(data: &[u8], offset: usize, what: &str) -> Result<u32, String> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| format!("{what}: truncated 32-bit field at {offset:#x}"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn chained_u64(data: &[u8], offset: usize, what: &str) -> Result<u64, String> {
    let bytes = data
        .get(offset..offset + 8)
        .ok_or_else(|| format!("{what}: truncated 64-bit field at {offset:#x}"))?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

/// Parse `LC_DYLD_CHAINED_FIXUPS` without touching guest memory. The raw
/// pointer chains live in the image file, so rebase and bind can each walk the
/// same parsed description independently even after the other pass has
/// rewritten guest pointers.
fn parse_chained_fixups(
    bytes: &[u8],
    image: &LoadedImage64,
    slide: u64,
) -> Result<ParsedChainedFixups, String> {
    let location = image
        .chained_fixups
        .ok_or("image has no LC_DYLD_CHAINED_FIXUPS payload")?;
    let data = stream_at(
        bytes,
        location.data_off,
        location.data_size,
        "chained fixups",
    )?;
    if data.len() < 28 {
        return Err("chained fixups header is truncated".into());
    }
    let fixups_version = chained_u32(data, 0, "chained fixups")?;
    if fixups_version != 0 {
        return Err(format!(
            "unsupported chained fixups version {fixups_version}"
        ));
    }
    let starts_offset = chained_u32(data, 4, "chained fixups")? as usize;
    let imports_offset = chained_u32(data, 8, "chained fixups")? as usize;
    let symbols_offset = chained_u32(data, 12, "chained fixups")? as usize;
    let imports_count = chained_u32(data, 16, "chained fixups")? as usize;
    let imports_format = chained_u32(data, 20, "chained fixups")?;
    let symbols_format = chained_u32(data, 24, "chained fixups")?;
    if symbols_format != 0 {
        return Err(format!(
            "unsupported chained fixups symbols format {symbols_format} (only uncompressed is supported)"
        ));
    }
    if imports_offset > data.len() || symbols_offset > data.len() {
        return Err("chained fixups imports/symbols offset is outside the payload".into());
    }

    let import_stride = match imports_format {
        1 => 4usize,
        2 => 8usize,
        3 => 16usize,
        other => return Err(format!("unsupported chained fixups imports format {other}")),
    };
    let imports_bytes = imports_count
        .checked_mul(import_stride)
        .and_then(|n| imports_offset.checked_add(n))
        .ok_or("chained fixups imports table overflows")?;
    if imports_bytes > data.len() {
        return Err("chained fixups imports table is truncated".into());
    }

    let mut imports = Vec::with_capacity(imports_count);
    for index in 0..imports_count {
        let pos = imports_offset + index * import_stride;
        let (name_offset, addend, weak) = match imports_format {
            1 => {
                let raw = chained_u32(data, pos, "chained fixups import")?;
                (raw >> 9, 0, ((raw >> 8) & 1) != 0)
            }
            2 => {
                let raw = chained_u32(data, pos, "chained fixups import")?;
                let addend = chained_u32(data, pos + 4, "chained fixups import addend")? as i32;
                (raw >> 9, addend as i64, ((raw >> 8) & 1) != 0)
            }
            3 => {
                let raw = chained_u64(data, pos, "chained fixups import")?;
                let addend = chained_u64(data, pos + 8, "chained fixups import addend")? as i64;
                ((raw >> 32) as u32, addend, ((raw >> 16) & 1) != 0)
            }
            _ => unreachable!(),
        };
        let name_pos = symbols_offset
            .checked_add(name_offset as usize)
            .ok_or("chained fixups symbol offset overflows")?;
        let tail = data
            .get(name_pos..)
            .ok_or("chained fixups symbol name lies outside the payload")?;
        let end = tail
            .iter()
            .position(|b| *b == 0)
            .ok_or("unterminated chained fixups symbol name")?;
        let name = std::str::from_utf8(&tail[..end])
            .map_err(|_| "chained fixups symbol name is not UTF-8")?
            .to_string();
        imports.push(ChainedImport { name, addend, weak });
    }

    let starts_pos = starts_offset;
    let seg_count = chained_u32(data, starts_pos, "chained fixups starts")? as usize;
    if seg_count > image.all_segments.len() {
        return Err(format!(
            "chained fixups starts reference {seg_count} segments but image has {}",
            image.all_segments.len()
        ));
    }
    let seg_info_offsets_pos = starts_pos
        .checked_add(4)
        .ok_or("chained fixups starts offset overflows")?;
    let preferred_base = image
        .base_address
        .checked_sub(slide)
        .ok_or("image slide exceeds base address")?;

    let mut entries = Vec::new();
    for seg_index in 0..seg_count {
        let info_offset = chained_u32(
            data,
            seg_info_offsets_pos + seg_index * 4,
            "chained fixups segment offset",
        )? as usize;
        if info_offset == 0 {
            continue;
        }
        let info_pos = starts_pos
            .checked_add(info_offset)
            .ok_or("chained fixups segment info offset overflows")?;
        let info_size = chained_u32(data, info_pos, "chained fixups segment info")? as usize;
        if info_size < 22 {
            return Err(format!(
                "chained fixups segment info size {info_size} is too small"
            ));
        }
        let page_size = chained_u16(data, info_pos + 4, "chained fixups segment info")? as usize;
        let pointer_format = chained_u16(data, info_pos + 6, "chained fixups segment info")?;
        if pointer_format != DYLD_CHAINED_PTR_64 && pointer_format != DYLD_CHAINED_PTR_64_OFFSET {
            return Err(format!(
                "unsupported chained fixups pointer format {pointer_format}"
            ));
        }
        let segment_offset = chained_u64(data, info_pos + 8, "chained fixups segment info")?;
        let page_count = chained_u16(data, info_pos + 20, "chained fixups segment info")? as usize;
        if page_size == 0 {
            return Err("chained fixups page size is zero".into());
        }
        let page_starts_pos = info_pos
            .checked_add(22)
            .ok_or("chained fixups page starts offset overflows")?;
        let chain_starts_pos = page_starts_pos
            .checked_add(page_count * 2)
            .ok_or("chained fixups page starts overflow")?;
        if chain_starts_pos > data.len() {
            return Err("chained fixups page starts table is truncated".into());
        }
        let segment = image
            .all_segments
            .get(seg_index)
            .ok_or("chained fixups segment index out of range")?;
        let expected_segment_offset = segment
            .vmaddr
            .checked_sub(preferred_base)
            .ok_or("chained fixups segment is below the image base")?;
        if segment_offset != expected_segment_offset {
            return Err(format!(
                "chained fixups segment {} offset {segment_offset:#x} does not match vmaddr offset {expected_segment_offset:#x}",
                segment.name
            ));
        }
        let segment_guest_start = segment
            .vmaddr
            .checked_add(slide)
            .ok_or("chained fixups segment address overflows")?;

        let mut handle_start = |page: usize, start: u64| -> Result<(), String> {
            let page_base = (page as u64)
                .checked_mul(page_size as u64)
                .ok_or("chained fixups page offset overflows")?;
            let mut cursor = page_base
                .checked_add(start)
                .ok_or("chained fixups chain start overflows")?;
            loop {
                if entries.len() >= MAX_CHAINED_FIXUPS {
                    return Err("too many chained fixups (possible cycle)".into());
                }
                let end = cursor
                    .checked_add(8)
                    .ok_or("chained fixups pointer offset overflows")?;
                if end > segment.vmsize {
                    return Err(format!(
                        "chained fixups pointer at {cursor:#x} exceeds segment {} size {:#x}",
                        segment.name, segment.vmsize
                    ));
                }
                if end > segment.filesize {
                    return Err(format!(
                        "chained fixups pointer at {cursor:#x} lies in zero-fill of {}",
                        segment.name
                    ));
                }
                let file_pos = segment
                    .fileoff
                    .checked_add(cursor)
                    .and_then(|off| usize::try_from(off).ok())
                    .ok_or("chained fixups file offset overflows")?;
                let raw = chained_u64(bytes, file_pos, "chained fixups pointer")?;
                let address = segment_guest_start
                    .checked_add(cursor)
                    .ok_or("chained fixups guest address overflows")?;
                let bind = (raw >> 63) != 0;
                let next = ((raw >> 51) & 0xfff) as u64;
                if bind {
                    let ordinal = (raw & 0x00ff_ffff) as usize;
                    let chain_addend = ((raw >> 24) & 0xff) as i64;
                    let import = imports.get(ordinal).ok_or_else(|| {
                        format!(
                            "chained fixups bind ordinal {ordinal} is out of range ({} imports)",
                            imports.len()
                        )
                    })?;
                    entries.push(ChainedFixupEntry {
                        address,
                        kind: ChainedFixupKind::Bind {
                            import_index: ordinal,
                            addend: import.addend.wrapping_add(chain_addend),
                            weak: import.weak,
                        },
                    });
                } else {
                    let target = raw & ((1u64 << 36) - 1);
                    let high8 = ((raw >> 36) & 0xff) << 56;
                    let value = match pointer_format {
                        DYLD_CHAINED_PTR_64 => target.wrapping_add(slide) | high8,
                        DYLD_CHAINED_PTR_64_OFFSET => {
                            image.base_address.wrapping_add(target) | high8
                        }
                        _ => unreachable!(),
                    };
                    entries.push(ChainedFixupEntry {
                        address,
                        kind: ChainedFixupKind::Rebase { value },
                    });
                }
                if next == 0 {
                    break;
                }
                cursor = cursor
                    .checked_add(next.checked_mul(4).ok_or("chained fixups next overflows")?)
                    .ok_or("chained fixups chain cursor overflows")?;
            }
            Ok(())
        };

        for page in 0..page_count {
            let page_start = chained_u16(
                data,
                page_starts_pos + page * 2,
                "chained fixups page start",
            )?;
            if page_start == DYLD_CHAINED_PTR_START_NONE {
                continue;
            }
            if page_start & DYLD_CHAINED_PTR_START_MULTI != 0 {
                let mut index = (page_start & 0x7fff) as usize;
                loop {
                    let raw = chained_u32(
                        data,
                        chain_starts_pos
                            .checked_add(
                                index
                                    .checked_mul(4)
                                    .ok_or("chained fixups chain start index overflows")?,
                            )
                            .ok_or("chained fixups chain start offset overflows")?,
                        "chained fixups chain start",
                    )?;
                    let start = (raw & !DYLD_CHAINED_PTR_START_LAST) as u64;
                    handle_start(page, start)?;
                    if raw & DYLD_CHAINED_PTR_START_LAST != 0 {
                        break;
                    }
                    index = index
                        .checked_add(1)
                        .ok_or("chained fixups chain start index overflows")?;
                    if index > chain_starts_pos / 4 + data.len() {
                        return Err("chained fixups chain start list is malformed".into());
                    }
                }
            } else {
                handle_start(page, page_start as u64)?;
            }
        }
    }
    Ok(ParsedChainedFixups { imports, entries })
}

fn rebase_stream(
    stream: &[u8],
    image: &LoadedImage64,
    mem: &mut Mem64,
    slide: u64,
) -> Result<usize, String> {
    let mut reader = Reader::new(stream);
    let mut segment = 0usize;
    let mut offset = 0u64;
    let mut count = 0usize;

    let mut do_rebase = |segment: usize, offset: u64, mem: &mut Mem64| -> Result<(), String> {
        let address = segment_address(&image.all_segments, segment, offset, slide, 8)?;
        let mut raw = [0u8; 8];
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = mem
                .read_u8(address + i as u64)
                .ok_or_else(|| format!("rebase read at {address:#x} is unmapped"))?;
        }
        let value = u64::from_le_bytes(raw).wrapping_add(slide);
        write_pointer(mem, address, value)?;
        count += 1;
        Ok(())
    };

    while !reader.is_empty() {
        let byte = reader.u8()?;
        let opcode = byte & 0xf0;
        let imm = byte & 0x0f;
        match opcode {
            0x00 => break, // REBASE_OPCODE_DONE
            0x10 => {}     // SET_TYPE_IMM
            0x20 => {
                segment = imm as usize;
                offset = reader.uleb()?;
            }
            0x30 => {
                let delta = reader.uleb()?;
                offset = add_delta(offset, delta)?;
            }
            0x40 => {
                offset = offset
                    .checked_add((imm as u64) * 8)
                    .ok_or("rebase offset overflow")?
            }
            0x50 => {
                for _ in 0..imm {
                    do_rebase(segment, offset, mem)?;
                    offset = offset.checked_add(8).ok_or("rebase offset overflow")?;
                }
            }
            0x60 => {
                let times = reader.uleb()?;
                for _ in 0..times {
                    do_rebase(segment, offset, mem)?;
                    offset = offset.checked_add(8).ok_or("rebase offset overflow")?;
                }
            }
            0x70 => {
                do_rebase(segment, offset, mem)?;
                offset = add_delta(add_delta(offset, 8)?, reader.uleb()?)?;
            }
            0x80 => {
                let times = reader.uleb()?;
                let skip = reader.uleb()?;
                for _ in 0..times {
                    do_rebase(segment, offset, mem)?;
                    offset = offset
                        .checked_add(8)
                        .and_then(|v| v.checked_add(skip))
                        .ok_or("rebase offset overflow")?;
                }
            }
            _ => return Err(format!("Unknown rebase opcode {opcode:#x}")),
        }
    }
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
fn bind_stream(
    stream: &[u8],
    lazy: bool,
    image: &LoadedImage64,
    mem: &mut Mem64,
    slide: u64,
    dyld: &mut Arm64Dyld,
    resolve: &mut dyn FnMut(&str) -> SymbolResolution,
    resolved_cache: &mut HashMap<String, SymbolResolution>,
    report: &mut BindReport,
) -> Result<(), String> {
    let mut reader = Reader::new(stream);
    let mut segment = 0usize;
    let mut offset = 0u64;
    let mut symbol: Option<String> = None;
    let mut done = false;

    let do_bind = |symbol: &str,
                   resolution: SymbolResolution,
                   segment: usize,
                   offset: u64,
                   mem: &mut Mem64,
                   dyld: &mut Arm64Dyld,
                   report: &mut BindReport|
     -> Result<(), String> {
        let address = segment_address(&image.all_segments, segment, offset, slide, 8)?;
        let (target, direct) = match resolution {
            SymbolResolution::Address(target) => (target, true),
            SymbolResolution::Trampoline | SymbolResolution::Missing => {
                (dyld.trampoline_for(symbol, mem)?, false)
            }
        };
        write_pointer(mem, address, target)?;
        report.bound.push(BoundSymbol {
            name: symbol.to_string(),
            address,
            trampoline: target,
            direct,
        });
        Ok(())
    };

    while !reader.is_empty() && !done {
        let byte = reader.u8()?;
        let opcode = byte & 0xf0;
        let imm = byte & 0x0f;
        match opcode {
            0x00 => {
                // DONE: ends a non-lazy stream; ends one lazy entry.
                if lazy {
                    symbol = None;
                    segment = 0;
                    offset = 0;
                } else {
                    done = true;
                }
            }
            0x10 | 0x20 | 0x30 => {
                // Dylib ordinal / special ordinal / weak flag: the host does
                // not model dylib identity yet.
                if opcode == 0x20 {
                    let _ = reader.uleb()?;
                }
            }
            0x40 => {
                // SET_SYMBOL_TRAILING_FLAGS_IMM
                symbol = Some(reader.cstr()?);
            }
            0x50 => {} // SET_TYPE_IMM
            0x60 => {
                let _ = reader.sleb()?; // addend
            }
            0x70 => {
                segment = imm as usize;
                offset = reader.uleb()?;
            }
            0x80 => {
                let delta = reader.uleb()?;
                offset = add_delta(offset, delta)
                    .map_err(|e| format!("{e} (stream pos {})", reader.pos))?;
            }
            0x90 | 0xa0 | 0xb0 | 0xc0 => {
                let name = symbol
                    .as_deref()
                    .ok_or("Bind opcode without a symbol name")?;
                let resolution = match resolved_cache.get(name) {
                    Some(cached) => *cached,
                    None => {
                        let resolution = resolve(name);
                        resolved_cache.insert(name.to_string(), resolution);
                        resolution
                    }
                };
                if resolution == SymbolResolution::Missing
                    && !report.unresolved.iter().any(|n| n == name)
                {
                    report.unresolved.push(name.to_string());
                }

                match opcode {
                    0x90 => {
                        do_bind(name, resolution, segment, offset, mem, dyld, report)?;
                        offset = offset.checked_add(8).ok_or_else(|| {
                            format!("bind offset overflow after DO_BIND: {offset:#x}")
                        })?;
                    }
                    0xa0 => {
                        do_bind(name, resolution, segment, offset, mem, dyld, report)?;
                        let delta = reader.uleb()?;
                        offset = add_delta(add_delta(offset, 8)?, delta)?;
                    }
                    0xb0 => {
                        do_bind(name, resolution, segment, offset, mem, dyld, report)?;
                        offset = offset
                            .checked_add((imm as u64) * 8)
                            .and_then(|v| v.checked_add(8))
                            .ok_or("bind offset overflow")?;
                    }
                    0xc0 => {
                        let times = reader.uleb()?;
                        let skip = reader.uleb()?;
                        for _ in 0..times {
                            do_bind(name, resolution, segment, offset, mem, dyld, report)?;
                            offset = offset
                                .checked_add(8)
                                .and_then(|v| v.checked_add(skip))
                                .ok_or("bind offset overflow")?;
                        }
                    }
                    _ => unreachable!(),
                }
            }
            _ => return Err(format!("Unknown bind opcode {opcode:#x}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::arm64::Cpu64;
    use crate::cpu::CpuState;
    use crate::mach_o64::load_arm64_image;
    use crate::objc64::Objc64Runtime;

    const TEXT_VMADDR: u64 = 0x1_0000_0000;
    const CODE_OFFSET: u64 = 0x100;
    const POINTER_OFFSET: u64 = 0x300;
    const BIND_OFFSET: u64 = 0x380;

    /// Mach-O with one `__TEXT` segment, an `LC_MAIN`, and an
    /// `LC_DYLD_INFO_ONLY` whose lazy-bind stream binds `_hle_test` to the
    /// pointer at `__TEXT+0x300`.
    fn image_with_lazy_bind() -> Vec<u8> {
        // ldr x16, [pc, #0x200] ; blr x16 ; b .
        let mut bytes = vec![0u8; 0x400];
        let code = [0x5800_1010u32, 0xd63f_0200, 0x1400_0000];
        for (i, word) in code.iter().enumerate() {
            bytes[CODE_OFFSET as usize + i * 4..CODE_OFFSET as usize + i * 4 + 4]
                .copy_from_slice(&word.to_le_bytes());
        }
        let stream = {
            let mut s = Vec::new();
            s.push(0x70); // SET_SEGMENT_AND_OFFSET_ULEB, segment 0
            s.push(0x80); // ULEB 0x300
            s.push(0x06);
            s.push(0x40); // SET_SYMBOL_TRAILING_FLAGS_IMM
            s.extend_from_slice(b"_hle_test\0");
            s.push(0x90); // DO_BIND
            s.push(0x00); // DONE
            s
        };
        bytes[BIND_OFFSET as usize..BIND_OFFSET as usize + stream.len()].copy_from_slice(&stream);

        let mut header = Vec::new();
        // mach_header_64: ncmds=3, sizeofcmds=72+24+48=144
        for word in [0xfeedfacfu32, 0x0100_000c, 0, 2, 3, 144, 0, 0] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        // LC_SEGMENT_64 __TEXT
        for word in [0x19u32, 72] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        let mut name = [0u8; 16];
        name[..6].copy_from_slice(b"__TEXT");
        header.extend_from_slice(&name);
        header.extend_from_slice(&TEXT_VMADDR.to_le_bytes());
        header.extend_from_slice(&0x400u64.to_le_bytes());
        header.extend_from_slice(&0u64.to_le_bytes());
        header.extend_from_slice(&0x400u64.to_le_bytes());
        for word in [7u32, 5, 0, 0] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        // LC_MAIN
        for word in [0x8000_0028u32, 24] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        header.extend_from_slice(&CODE_OFFSET.to_le_bytes());
        header.extend_from_slice(&0u64.to_le_bytes());
        // LC_DYLD_INFO_ONLY
        for word in [0x8000_0022u32, 48] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        for value in [
            0u32,
            0, // rebase off/size
            0,
            0, // bind off/size
            0,
            0, // weak bind off/size
            BIND_OFFSET as u32,
            (stream_len_of_bind()) as u32,
            0,
            0, // export off/size
        ] {
            header.extend_from_slice(&value.to_le_bytes());
        }
        bytes[..header.len()].copy_from_slice(&header);
        bytes
    }

    fn stream_len_of_bind() -> usize {
        // 1 (cmd) + 2 (segment + ULEB) + 1 (symbol cmd) + 10 (name + NUL)
        // + 1 (DO_BIND) + 1 (DONE)
        16
    }

    #[test]
    fn lazy_bind_points_stub_at_hle_trampoline() {
        let bytes = image_with_lazy_bind();
        let mut mem = Mem64::new_with_page_table();
        let image = load_arm64_image(&bytes, &mut mem, 0, "dyld").unwrap();
        let mut dyld = Arm64Dyld::new(&mut mem).unwrap();
        let report = dyld
            .bind_image(&bytes, &image, &mut mem, 0, &mut |name| {
                if name == "_hle_test" {
                    SymbolResolution::Trampoline
                } else {
                    SymbolResolution::Missing
                }
            })
            .unwrap();
        assert_eq!(report.bound.len(), 1);
        assert_eq!(report.bound[0].name, "_hle_test");
        assert!(report.unresolved.is_empty());

        // The pointer at __TEXT+0x300 now holds the trampoline address.
        let mut raw = [0u8; 8];
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = mem
                .read_u8(TEXT_VMADDR + POINTER_OFFSET + i as u64)
                .unwrap();
        }
        let target = u64::from_le_bytes(raw);
        assert_eq!(target, report.bound[0].trampoline);
        assert_eq!(target, TRAMPOLINE_BASE);

        // Execute: ldr; blr -> svc #1, and the dyld layer can name the symbol.
        let mut cpu = Cpu64::new_with_page_table(mem.page_table_ptr());
        cpu.set_pc(image.entry_point);
        cpu.set_sp(0x2_0000_0000);
        match cpu.run(&mut mem, 1_000) {
            CpuState::Svc(index) => {
                assert_eq!(index, 1);
                assert_eq!(dyld.symbol_for_svc(index), Some("_hle_test"));
            }
            other => panic!("expected svc, got {other:?}"),
        }
    }

    #[test]
    fn unknown_symbol_is_bound_but_reported() {
        let bytes = image_with_lazy_bind();
        let mut mem = Mem64::new_with_page_table();
        let image = load_arm64_image(&bytes, &mut mem, 0, "dyld").unwrap();
        let mut dyld = Arm64Dyld::new(&mut mem).unwrap();
        let report = dyld
            .bind_image(&bytes, &image, &mut mem, 0, &mut |_| {
                SymbolResolution::Missing
            })
            .unwrap();
        assert_eq!(report.bound.len(), 1);
        assert_eq!(report.unresolved, vec!["_hle_test".to_string()]);
    }

    /// Manual check against a real iOS ARM64 executable:
    /// Set POMEHLE_ARM64_SAMPLE to a thin arm64 Mach-O, then run with
    /// `cargo test --lib -- --ignored real_arm64_sample_binds`.
    #[test]
    #[ignore = "requires POMEHLE_ARM64_SAMPLE pointing at a thin arm64 Mach-O"]
    fn real_arm64_sample_binds_and_reports_first_calls() {
        let path = std::env::var("POMEHLE_ARM64_SAMPLE")
            .expect("set POMEHLE_ARM64_SAMPLE to a thin arm64 Mach-O");
        let bytes = std::fs::read(&path).unwrap();
        let mut mem = Mem64::new_with_page_table();
        let image = load_arm64_image(&bytes, &mut mem, 0, "sample").unwrap();
        let mut dyld = Arm64Dyld::new(&mut mem).unwrap();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        objc.register_hle_class("NSObject", None).unwrap();
        objc.register_hle_class("NSAutoreleasePool", Some("NSObject"))
            .unwrap();
        let report = dyld
            .bind_image(&bytes, &image, &mut mem, 0, &mut |name| {
                if let Some(address) = objc.resolve_symbol(name) {
                    SymbolResolution::Address(address)
                } else {
                    SymbolResolution::Trampoline
                }
            })
            .unwrap();
        let class_count = match objc.load_image(&image, &mem) {
            Ok(count) => count,
            Err(e) => {
                println!("ObjC metadata unavailable: {e}");
                0
            }
        };
        println!(
            "segments={} sections={} dylibs={} bound={} direct={} rebased={} unresolved={} objc_classes={}",
            image.segments.len(),
            image.sections.len(),
            image.dylibs.len(),
            report.bound.len(),
            report.bound.iter().filter(|symbol| symbol.direct).count(),
            report.rebased,
            report.unresolved.len(),
            class_count
        );
        assert!(!report.bound.is_empty(), "no bound pointers in sample");

        // A stack above 4 GiB, 1 MiB, 16-byte aligned.
        mem.map_zeroed_range(0x7_0000_0000, 0x10_0000).unwrap();
        let mut cpu = Cpu64::new_with_page_table(mem.page_table_ptr());
        cpu.set_pc(image.entry_point);
        cpu.set_sp(0x7_0010_0000 - 16);
        cpu.set_reg(0, 1); // argc
        cpu.set_reg(1, 0); // argv

        for step in 0..8 {
            let pc = cpu.pc();
            match cpu.run(&mut mem, 200_000) {
                CpuState::Svc(index) => {
                    let name = dyld.symbol_for_svc(index).unwrap_or("<unknown>");
                    println!(
                        "call {step} at pc={pc:#x}: {name} (svc #{index}) x0={:#x} x1={:#x}",
                        cpu.reg(0),
                        cpu.reg(1)
                    );
                    let result = match name {
                        "_objc_msgSend" => {
                            match objc.msg_send(&mut mem, cpu.reg(0), cpu.reg(1), &[]) {
                                Ok(value) => value,
                                Err(e) => {
                                    println!("objc_msgSend failed: {e}");
                                    println!("calls so far: {:?}", objc.calls);
                                    return;
                                }
                            }
                        }
                        _ => 0, // pretend the HLE implementation returned nil
                    };
                    cpu.set_reg(0, result);
                }
                CpuState::Normal => {
                    println!("tick budget exhausted at pc={:#x}", cpu.pc());
                    break;
                }
                other => {
                    println!("halted: {other:?} at pc={:#x}", cpu.pc());
                    break;
                }
            }
        }
        println!("objc calls ({}):", objc.calls.len());
        for call in &objc.calls {
            println!(
                "  {}{} on {:#x} ({})",
                if call.class_method { "+" } else { "-" },
                call.selector,
                call.receiver,
                call.class
            );
        }
    }

    /// Minimal chained-fixups dylib: one `__TEXT` segment with a two-node
    /// chain at +0x300 (rebase to +0x200) and +0x308 (bind `_hle_test`).
    fn image_with_chained_fixups() -> Vec<u8> {
        let mut bytes = vec![0u8; 0x1000];
        fn put32(bytes: &mut [u8], offset: usize, value: u32) {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        // Chain pointers stored in what would normally be a data segment.
        let rebase = (2u64 << 51) | 0x200;
        bytes[0x300..0x308].copy_from_slice(&rebase.to_le_bytes());
        bytes[0x308..0x310].copy_from_slice(&(1u64 << 63).to_le_bytes());

        // dyld_chained_fixups_header at 0x800.
        let base = 0x800usize;
        for (i, value) in [0u32, 28, 64, 68, 1, 1, 0].into_iter().enumerate() {
            put32(&mut bytes, base + i * 4, value);
        }
        // dyld_chained_starts_in_image at +28: seg_count=1, offset to info=8.
        put32(&mut bytes, base + 28, 1);
        put32(&mut bytes, base + 32, 8);
        // dyld_chained_starts_in_segment at +36.
        let info = base + 36;
        put32(&mut bytes, info, 24);
        bytes[info + 4..info + 6].copy_from_slice(&0x1000u16.to_le_bytes());
        bytes[info + 6..info + 8].copy_from_slice(&6u16.to_le_bytes()); // PTR_64_OFFSET
        bytes[info + 8..info + 16].copy_from_slice(&0u64.to_le_bytes());
        put32(&mut bytes, info + 16, 0);
        bytes[info + 20..info + 22].copy_from_slice(&1u16.to_le_bytes());
        bytes[info + 22..info + 24].copy_from_slice(&0x300u16.to_le_bytes());
        // Import at +64: lib ordinal 1, name_offset 1 -> "_hle_test".
        put32(&mut bytes, base + 64, (1 << 9) | 1);
        // Symbols at +68: leading NUL sentinel, then the name.
        bytes[base + 68] = 0;
        bytes[base + 69..base + 69 + 10].copy_from_slice(b"_hle_test\0");

        let mut header = Vec::new();
        // mach_header_64: dylib, ncmds=2, sizeofcmds=72+16=88.
        for word in [0xfeedfacfu32, 0x0100_000c, 0, 6, 2, 88, 0, 0] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        // LC_SEGMENT_64 __TEXT
        for word in [0x19u32, 72] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        let mut name = [0u8; 16];
        name[..6].copy_from_slice(b"__TEXT");
        header.extend_from_slice(&name);
        header.extend_from_slice(&TEXT_VMADDR.to_le_bytes());
        header.extend_from_slice(&0x1000u64.to_le_bytes());
        header.extend_from_slice(&0u64.to_le_bytes());
        header.extend_from_slice(&0x1000u64.to_le_bytes());
        for word in [7u32, 5, 0, 0] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        // LC_DYLD_CHAINED_FIXUPS
        for word in [0x8000_0034u32, 16] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        header.extend_from_slice(&(base as u32).to_le_bytes());
        header.extend_from_slice(&79u32.to_le_bytes());
        bytes[..header.len()].copy_from_slice(&header);
        bytes
    }

    #[test]
    fn chained_fixups_rebase_then_bind() {
        let bytes = image_with_chained_fixups();
        let mut mem = Mem64::new_with_page_table();
        let image = load_arm64_image(&bytes, &mut mem, 0, "dyld").unwrap();
        assert!(image.chained_fixups.is_some());
        let mut dyld = Arm64Dyld::new(&mut mem).unwrap();

        // Framework-style two-phase flow: rebase first, then bind.
        let rebased = dyld.rebase_image(&bytes, &image, &mut mem, 0).unwrap();
        assert_eq!(rebased, 1);
        let mut raw = [0u8; 8];
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = mem.read_u8(TEXT_VMADDR + 0x300 + i as u64).unwrap();
        }
        assert_eq!(u64::from_le_bytes(raw), TEXT_VMADDR + 0x200);
        // Bind slot is untouched until bind_symbols runs.
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = mem.read_u8(TEXT_VMADDR + 0x308 + i as u64).unwrap();
        }
        assert_eq!(u64::from_le_bytes(raw), 1u64 << 63);

        let report = dyld
            .bind_symbols(&bytes, &image, &mut mem, 0, &mut |name| {
                if name == "_hle_test" {
                    SymbolResolution::Trampoline
                } else {
                    SymbolResolution::Missing
                }
            })
            .unwrap();
        assert_eq!(report.bound.len(), 1);
        assert_eq!(report.bound[0].name, "_hle_test");
        assert!(report.unresolved.is_empty());
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = mem.read_u8(TEXT_VMADDR + 0x308 + i as u64).unwrap();
        }
        assert_eq!(u64::from_le_bytes(raw), report.bound[0].trampoline);
    }

    #[test]
    fn bind_offset_outside_segment_is_rejected() {
        let mut bytes = image_with_lazy_bind();
        // Change the ULEB offset from 0x300 to 0x400: an 8-byte pointer
        // would start exactly at the segment end.
        bytes[BIND_OFFSET as usize + 2] = 0x08;
        let mut mem = Mem64::new_with_page_table();
        let image = load_arm64_image(&bytes, &mut mem, 0, "dyld").unwrap();
        let mut dyld = Arm64Dyld::new(&mut mem).unwrap();
        let err = dyld
            .bind_image(&bytes, &image, &mut mem, 0, &mut |_| {
                SymbolResolution::Trampoline
            })
            .unwrap_err();
        assert!(err.contains("exceeds segment"), "{err}");
    }

    #[test]
    fn fast_stubs_execute_correctly_and_beat_svc() {
        use crate::cpu::arm64::Cpu64;
        use crate::cpu::CpuState;
        use std::time::Instant;

        let mut mem = Mem64::new_with_page_table();
        let mut dyld = Arm64Dyld::new(&mut mem).unwrap();
        let data_base: u64 = 0x2_0000_0000;
        let sentinel: u64 = 0x2_0000_f000;
        mem.map_zeroed_range(data_base, 0x10000).unwrap();
        // Sentinel return target: `svc #0xffff`
        mem.write_bytes(sentinel, &0xd41f_ffe1u32.to_le_bytes())
            .unwrap();

        let mut cpu = Cpu64::new_with_page_table(mem.page_table_ptr());
        let run_stub = |cpu: &mut Cpu64, mem: &mut Mem64, pc: u64, x0: u64, x1: u64, x2: u64| {
            cpu.set_pc(pc);
            cpu.set_reg(30, sentinel);
            cpu.set_reg(0, x0);
            cpu.set_reg(1, x1);
            cpu.set_reg(2, x2);
            let state = cpu.run(mem, 1_000_000);
            (state, cpu.reg(0))
        };

        let memcpy_addr = dyld.trampoline_for("_memcpy", &mut mem).unwrap();
        let memmove_addr = dyld.trampoline_for("_memmove", &mut mem).unwrap();
        let memset_addr = dyld.trampoline_for("_memset", &mut mem).unwrap();
        let bzero_addr = dyld.trampoline_for("_bzero", &mut mem).unwrap();
        let memcmp_addr = dyld.trampoline_for("_memcmp", &mut mem).unwrap();
        let strlen_addr = dyld.trampoline_for("_strlen", &mut mem).unwrap();
        let release_addr = dyld.trampoline_for("_objc_release", &mut mem).unwrap();

        // 1. _memcpy across aligned/unaligned lengths 0..65
        let src = data_base + 0x101;
        let dst = data_base + 0x203;
        let pattern: Vec<u8> = (0..80u8)
            .map(|i| i.wrapping_mul(37).wrapping_add(11))
            .collect();
        mem.write_bytes(src, &pattern).unwrap();
        for len in [0usize, 1, 7, 15, 16, 17, 31, 32, 63, 64, 65] {
            mem.write_bytes(dst, &vec![0xccu8; 80]).unwrap();
            let (st, ret) = run_stub(&mut cpu, &mut mem, memcpy_addr, dst, src, len as u64);
            assert_eq!(st, CpuState::Svc(0xffff));
            assert_eq!(ret, dst);
            assert_eq!(mem.read_bytes(dst, len).unwrap(), &pattern[..len]);
            assert_eq!(mem.read_u8(dst + len as u64).unwrap(), 0xcc);
        }

        // 2. _memmove len=0, overlapping forward and backward
        let buf = data_base + 0x400;
        let orig: Vec<u8> = (0..40u8).collect();
        mem.write_bytes(buf, &orig).unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, memmove_addr, buf + 4, buf, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, buf + 4);
        assert_eq!(mem.read_bytes(buf, 40).unwrap(), orig);

        let (st, ret) = run_stub(&mut cpu, &mut mem, memmove_addr, buf + 5, buf, 30);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, buf + 5);
        assert_eq!(mem.read_bytes(buf + 5, 30).unwrap(), &orig[..30]);

        mem.write_bytes(buf, &orig).unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, memmove_addr, buf, buf + 5, 30);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, buf);
        assert_eq!(mem.read_bytes(buf, 30).unwrap(), &orig[5..35]);

        // 3. _memset & _bzero
        for len in [0usize, 1, 15, 16, 17, 33, 64] {
            mem.write_bytes(dst, &vec![0x11u8; 80]).unwrap();
            let (st, ret) = run_stub(
                &mut cpu,
                &mut mem,
                memset_addr,
                dst,
                0x1234_56a5,
                len as u64,
            );
            assert_eq!(st, CpuState::Svc(0xffff));
            assert_eq!(ret, dst);
            assert_eq!(mem.read_bytes(dst, len).unwrap(), vec![0xa5u8; len]);
            assert_eq!(mem.read_u8(dst + len as u64).unwrap(), 0x11);

            let (st, _) = run_stub(&mut cpu, &mut mem, bzero_addr, dst, len as u64, 0);
            assert_eq!(st, CpuState::Svc(0xffff));
            assert_eq!(mem.read_bytes(dst, len).unwrap(), vec![0u8; len]);
            assert_eq!(mem.read_u8(dst + len as u64).unwrap(), 0x11);
        }

        // 4. _memcmp (including unsigned 0x80 > 0x7f)
        let a = data_base + 0x600;
        let b = data_base + 0x640;
        mem.write_bytes(a, b"abc\x80").unwrap();
        mem.write_bytes(b, b"abc\x7f").unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, memcmp_addr, a, b, 3);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret as i32, 0);
        let (st, ret) = run_stub(&mut cpu, &mut mem, memcmp_addr, a, b, 4);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert!((ret as i32) > 0);
        let (st, ret) = run_stub(&mut cpu, &mut mem, memcmp_addr, b, a, 4);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert!((ret as i32) < 0);

        // 5. _strlen (empty, normal, NULL)
        let s = data_base + 0x700;
        mem.write_bytes(s, b"hello terraria!\0").unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, strlen_addr, s, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 15);
        let (st, ret) = run_stub(&mut cpu, &mut mem, strlen_addr, 0, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 0);

        // 6. _objc_release nil fast path vs non-nil SVC fallthrough
        let (st, ret) = run_stub(&mut cpu, &mut mem, release_addr, 0, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 0);
        let (st, _) = run_stub(&mut cpu, &mut mem, release_addr, 0x1234, 0, 0);
        assert!(matches!(st, CpuState::Svc(idx) if idx != 0xffff));

        // 7. Benchmark: 20,000 guest calls to 32-byte _memcpy via guest stub vs
        // SVC
        let bench_code = data_base + 0x800;
        // Loop in guest: calls target in x19, x20 iterations
        let loop_insns: [u32; 8] = [
            0xaa15_03e0, // mov x0, x21 (dst)
            0xaa16_03e1, // mov x1, x22 (src)
            0xd280_0402, // mov x2, #32
            0xd63f_0260, // blr x19
            0xf100_0694, // subs x20, x20, #1
            0x54ff_ff61, // b.ne -20
            0xd41f_ffe1, // svc #0xffff
            0xd65f_03c0, // ret
        ];
        Arm64Dyld::write_arm64_insns(&mut mem, bench_code, &loop_insns).unwrap();

        let svc_target = dyld.trampoline_for("_bench_svc_memcpy", &mut mem).unwrap();
        let iters = 20_000u64;

        // Time SVC path (handles each SVC in host Rust just like arm64_session)
        cpu.set_pc(bench_code);
        cpu.set_reg(19, svc_target);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, dst);
        cpu.set_reg(22, src);
        let t0 = Instant::now();
        let mut svc_hits = 0u64;
        loop {
            match cpu.run(&mut mem, 10_000_000) {
                CpuState::Svc(0xffff) => break,
                CpuState::Svc(_) => {
                    svc_hits += 1;
                    let d = cpu.reg(0);
                    let s = cpu.reg(1);
                    let l = cpu.reg(2);
                    mem.copy_bytes(d, s, l);
                    cpu.set_reg(0, d);
                }
                other => panic!("unexpected state {other:?}"),
            }
        }
        let svc_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(svc_hits, iters);

        // Time native guest stub path (ZERO SVC exits!)
        cpu.set_pc(bench_code);
        cpu.set_reg(19, memcpy_addr);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, dst);
        cpu.set_reg(22, src);
        let t1 = Instant::now();
        let st = cpu.run(&mut mem, 100_000_000);
        let stub_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st, CpuState::Svc(0xffff));

        eprintln!(
            "ARM64 DYLD64 BENCH (20k x 32B memcpy): SVC={svc_ms:.2} ms ({svc_hits} exits) vs GuestStub={stub_ms:.2} ms (0 exits) => {:.1}x faster!",
            svc_ms / stub_ms.max(0.0001)
        );

        // 8. Benchmark: 20,000 guest calls to 64-byte _memset via guest stub vs
        // SVC
        let svc_memset = dyld.trampoline_for("_bench_svc_memset", &mut mem).unwrap();
        let loop_memset: [u32; 8] = [
            0xaa15_03e0, // mov x0, x21 (dst)
            0xd280_0aa1, // mov x1, #0x55
            0xd280_0802, // mov x2, #64
            0xd63f_0260, // blr x19
            0xf100_0694, // subs x20, x20, #1
            0x54ff_ff61, // b.ne -20
            0xd41f_ffe1, // svc #0xffff
            0xd65f_03c0, // ret
        ];
        let bench_memset = data_base + 0x840;
        Arm64Dyld::write_arm64_insns(&mut mem, bench_memset, &loop_memset).unwrap();

        cpu.set_pc(bench_memset);
        cpu.set_reg(19, svc_memset);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, dst);
        let t2 = Instant::now();
        let mut memset_svc_hits = 0u64;
        loop {
            match cpu.run(&mut mem, 10_000_000) {
                CpuState::Svc(0xffff) => break,
                CpuState::Svc(_) => {
                    memset_svc_hits += 1;
                    let d = cpu.reg(0);
                    let v = (cpu.reg(1) & 0xff) as u8;
                    let l = cpu.reg(2) as usize;
                    let fill = vec![v; l];
                    mem.write_bytes(d, &fill);
                    cpu.set_reg(0, d);
                }
                other => panic!("unexpected state {other:?}"),
            }
        }
        let memset_svc_ms = t2.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(memset_svc_hits, iters);

        cpu.set_pc(bench_memset);
        cpu.set_reg(19, memset_addr);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, dst);
        let t3 = Instant::now();
        let st = cpu.run(&mut mem, 100_000_000);
        let memset_stub_ms = t3.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st, CpuState::Svc(0xffff));
        eprintln!(
            "ARM64 DYLD64 BENCH (20k x 64B memset): SVC={memset_svc_ms:.2} ms ({memset_svc_hits} exits) vs GuestStub={memset_stub_ms:.2} ms (0 exits) => {:.1}x faster!",
            memset_svc_ms / memset_stub_ms.max(0.0001)
        );

        // 9. Benchmark: 20,000 guest calls to _objc_release(nil) via nil-guard
        // slot vs SVC
        let svc_release = dyld.trampoline_for("_bench_svc_release", &mut mem).unwrap();
        let loop_nil: [u32; 6] = [
            0xd280_0000, // mov x0, #0
            0xd63f_0260, // blr x19
            0xf100_0694, // subs x20, x20, #1
            0x54ff_ffa1, // b.ne -12
            0xd41f_ffe1, // svc #0xffff
            0xd65f_03c0, // ret
        ];
        let bench_nil = data_base + 0x880;
        Arm64Dyld::write_arm64_insns(&mut mem, bench_nil, &loop_nil).unwrap();

        cpu.set_pc(bench_nil);
        cpu.set_reg(19, svc_release);
        cpu.set_reg(20, iters);
        let t4 = Instant::now();
        let mut nil_svc_hits = 0u64;
        loop {
            match cpu.run(&mut mem, 10_000_000) {
                CpuState::Svc(0xffff) => break,
                CpuState::Svc(_) => {
                    nil_svc_hits += 1;
                    cpu.set_reg(0, 0);
                }
                other => panic!("unexpected state {other:?}"),
            }
        }
        let nil_svc_ms = t4.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(nil_svc_hits, iters);

        cpu.set_pc(bench_nil);
        cpu.set_reg(19, release_addr);
        cpu.set_reg(20, iters);
        let t5 = Instant::now();
        let st = cpu.run(&mut mem, 100_000_000);
        let nil_stub_ms = t5.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st, CpuState::Svc(0xffff));
        eprintln!(
            "ARM64 DYLD64 BENCH (20k x objc_release(nil)): SVC={nil_svc_ms:.2} ms ({nil_svc_hits} exits) vs NilGuard={nil_stub_ms:.2} ms (0 exits) => {:.1}x faster!",
            nil_svc_ms / nil_stub_ms.max(0.0001)
        );

        // 10. Correctness & benchmark: _pthread_mutex_lock /
        // _pthread_mutex_unlock
        let mutex_lock_addr = dyld
            .trampoline_for("_pthread_mutex_lock", &mut mem)
            .unwrap();
        let mutex_unlock_addr = dyld
            .trampoline_for("_pthread_mutex_unlock", &mut mem)
            .unwrap();
        dyld.set_current_thread(&mut mem, 0x7777);
        let mutex_ptr = data_base + 0x900;
        // Statically initialized mutex: sig = 0x32aa_aba7, fast_state = 0,
        // owner = 0
        mem.write_bytes(mutex_ptr, &0x32aa_aba7u32.to_le_bytes())
            .unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, mutex_lock_addr, mutex_ptr, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 0);
        assert_eq!(mem.read_u32(mutex_ptr + 4), Some(1));
        assert_eq!(
            u64::from_le_bytes(
                mem.read_bytes(mutex_ptr + 8, 8)
                    .unwrap()
                    .try_into()
                    .unwrap()
            ),
            0x7777
        );
        // Second lock while already locked must trap to SVC for
        // contention/recursive handling
        let (st, _) = run_stub(&mut cpu, &mut mem, mutex_lock_addr, mutex_ptr, 0, 0);
        assert!(matches!(st, CpuState::Svc(idx) if idx != 0xffff));
        // Unlock by owner succeeds in guest JIT with 0 SVC exits
        let (st, ret) = run_stub(&mut cpu, &mut mem, mutex_unlock_addr, mutex_ptr, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 0);
        assert_eq!(mem.read_u32(mutex_ptr + 4), Some(0));
        // Unlock while already unlocked must trap to SVC (returns EPERM)
        let (st, _) = run_stub(&mut cpu, &mut mem, mutex_unlock_addr, mutex_ptr, 0, 0);
        assert!(matches!(st, CpuState::Svc(idx) if idx != 0xffff));

        // Benchmark: 20,000 lock+unlock pairs (40,000 calls) via guest stub vs
        // SVC
        let bench_mutex = data_base + 0x940;
        let loop_mutex: [u32; 9] = [
            0xaa15_03e0, // mov x0, x21 (mutex)
            0xd63f_0260, // blr x19 (lock)
            0xaa15_03e0, // mov x0, x21 (mutex)
            0xd63f_02c0, // blr x22 (unlock)
            0xf100_0694, // subs x20, x20, #1
            0x54ff_ff61, // b.ne -20
            0xd41f_ffe1, // svc #0xffff
            0xd65f_03c0, // ret
            0xd503_201f, // nop
        ];
        Arm64Dyld::write_arm64_insns(&mut mem, bench_mutex, &loop_mutex).unwrap();
        let svc_lock = dyld.trampoline_for("_bench_svc_lock", &mut mem).unwrap();
        let svc_unlock = dyld.trampoline_for("_bench_svc_unlock", &mut mem).unwrap();

        cpu.set_pc(bench_mutex);
        cpu.set_reg(19, svc_lock);
        cpu.set_reg(22, svc_unlock);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, mutex_ptr);
        let t6 = Instant::now();
        let mut mtx_svc_hits = 0u64;
        loop {
            match cpu.run(&mut mem, 10_000_000) {
                CpuState::Svc(0xffff) => break,
                CpuState::Svc(_) => {
                    mtx_svc_hits += 1;
                    cpu.set_reg(0, 0);
                }
                other => panic!("unexpected state {other:?}"),
            }
        }
        let mtx_svc_ms = t6.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(mtx_svc_hits, iters * 2);

        cpu.set_pc(bench_mutex);
        cpu.set_reg(19, mutex_lock_addr);
        cpu.set_reg(22, mutex_unlock_addr);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, mutex_ptr);
        let t7 = Instant::now();
        let st = cpu.run(&mut mem, 100_000_000);
        let mtx_stub_ms = t7.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st, CpuState::Svc(0xffff));
        eprintln!(
            "ARM64 DYLD64 BENCH (20k x mutex lock+unlock): SVC={mtx_svc_ms:.2} ms ({mtx_svc_hits} exits) vs GuestStub={mtx_stub_ms:.2} ms (0 exits) => {:.1}x faster!",
            mtx_svc_ms / mtx_stub_ms.max(0.0001)
        );

        // 11. Correctness & benchmark: _objc_msgSend guest inline cache
        let msg_send_addr = dyld.trampoline_for("_objc_msgSend", &mut mem).unwrap();
        // Nil receiver returns 0 with 0 SVC exits
        let (st, ret) = run_stub(&mut cpu, &mut mem, msg_send_addr, 0, 0x1234, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 0);
        // Host Metal handle (>= 0x50_0000_0000) traps to SVC
        let (st, _) = run_stub(&mut cpu, &mut mem, msg_send_addr, 0x50_0000_0100, 0x1234, 0);
        assert!(matches!(st, CpuState::Svc(idx) if idx != 0xffff));

        // Guest object + cached guest IMP: `add x0, x2, #42; ret`
        let obj_ptr = data_base + 0xa00;
        let isa_val: u64 = 0x1_0001_2340;
        let sel_val: u64 = 0x1_0005_6780;
        let imp_addr = data_base + 0xa40;
        mem.write_bytes(obj_ptr, &isa_val.to_le_bytes()).unwrap();
        Arm64Dyld::write_arm64_insns(&mut mem, imp_addr, &[0x9100_a840, 0xd65f_03c0]).unwrap();
        // Before caching: cache miss traps to SVC
        let (st, _) = run_stub(&mut cpu, &mut mem, msg_send_addr, obj_ptr, sel_val, 100);
        assert!(matches!(st, CpuState::Svc(idx) if idx != 0xffff));
        // Insert into cache: subsequent call tail-calls guest IMP with 0 SVC
        // exits!
        dyld.insert_objc_cache(&mut mem, isa_val, sel_val, imp_addr);
        let (st, ret) = run_stub(&mut cpu, &mut mem, msg_send_addr, obj_ptr, sel_val, 100);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 142);

        // Benchmark: 20,000 guest objc_msgSend calls (cached IMP vs SVC)
        let bench_objc = data_base + 0xa80;
        let loop_objc: [u32; 8] = [
            0xaa15_03e0, // mov x0, x21 (obj)
            0xaa16_03e1, // mov x1, x22 (sel)
            0xd280_0c82, // mov x2, #100
            0xd63f_0260, // blr x19
            0xf100_0694, // subs x20, x20, #1
            0x54ff_ff61, // b.ne -20
            0xd41f_ffe1, // svc #0xffff
            0xd65f_03c0, // ret
        ];
        Arm64Dyld::write_arm64_insns(&mut mem, bench_objc, &loop_objc).unwrap();
        let svc_objc = dyld.trampoline_for("_bench_svc_objc", &mut mem).unwrap();

        cpu.set_pc(bench_objc);
        cpu.set_reg(19, svc_objc);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, obj_ptr);
        cpu.set_reg(22, sel_val);
        let t8 = Instant::now();
        let mut objc_svc_hits = 0u64;
        loop {
            match cpu.run(&mut mem, 10_000_000) {
                CpuState::Svc(0xffff) => break,
                CpuState::Svc(_) => {
                    objc_svc_hits += 1;
                    cpu.set_reg(0, cpu.reg(2) + 42);
                }
                other => panic!("unexpected state {other:?}"),
            }
        }
        let objc_svc_ms = t8.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(objc_svc_hits, iters);

        cpu.set_pc(bench_objc);
        cpu.set_reg(19, msg_send_addr);
        cpu.set_reg(20, iters);
        cpu.set_reg(21, obj_ptr);
        cpu.set_reg(22, sel_val);
        let t9 = Instant::now();
        let st = cpu.run(&mut mem, 100_000_000);
        let objc_stub_ms = t9.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st, CpuState::Svc(0xffff));
        eprintln!(
            "ARM64 DYLD64 BENCH (20k x objc_msgSend cached): SVC={objc_svc_ms:.2} ms ({objc_svc_hits} exits) vs GuestCache={objc_stub_ms:.2} ms (0 exits) => {:.1}x faster!",
            objc_svc_ms / objc_stub_ms.max(0.0001)
        );

        // 12. Correctness: _strcmp and _OSAtomic* guest stubs
        let strcmp_addr = dyld.trampoline_for("_strcmp", &mut mem).unwrap();
        let add32_addr = dyld
            .trampoline_for("_OSAtomicAdd32Barrier", &mut mem)
            .unwrap();
        let add64_addr = dyld
            .trampoline_for("_OSAtomicAdd64Barrier", &mut mem)
            .unwrap();
        let inc32_addr = dyld
            .trampoline_for("_OSAtomicIncrement32Barrier", &mut mem)
            .unwrap();
        let dec32_addr = dyld
            .trampoline_for("_OSAtomicDecrement32Barrier", &mut mem)
            .unwrap();
        let s1 = data_base + 0xb00;
        let s2 = data_base + 0xb20;
        mem.write_bytes(s1, b"terraria\0").unwrap();
        mem.write_bytes(s2, b"terraria\0").unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, strcmp_addr, s1, s2, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret as i32, 0);
        mem.write_bytes(s2, b"terrarib\0").unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, strcmp_addr, s1, s2, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert!((ret as i32) < 0);
        let (st, ret) = run_stub(&mut cpu, &mut mem, strcmp_addr, s2, s1, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert!((ret as i32) > 0);

        let atom_ptr = data_base + 0xb40;
        mem.write_bytes(atom_ptr, &10i32.to_le_bytes()).unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, add32_addr, 5, atom_ptr, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret as i32, 15);
        assert_eq!(mem.read_u32(atom_ptr), Some(15));
        let (st, ret) = run_stub(&mut cpu, &mut mem, inc32_addr, atom_ptr, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret as i32, 16);
        let (st, ret) = run_stub(&mut cpu, &mut mem, dec32_addr, atom_ptr, 0, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret as i32, 15);
        mem.write_bytes(atom_ptr, &1000i64.to_le_bytes()).unwrap();
        let (st, ret) = run_stub(&mut cpu, &mut mem, add64_addr, 234, atom_ptr, 0);
        assert_eq!(st, CpuState::Svc(0xffff));
        assert_eq!(ret, 1234);
    }
}
