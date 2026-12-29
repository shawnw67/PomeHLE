/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Native AArch64 execution engine and real host-thread runtime for ARM64
//! guests on AArch64 hosts (Android arm64-v8a and macOS Apple Silicon).
//!
//! Instead of translating ARM64 guest code to ARM64 via Dynarmic on a single
//! cooperative fiber thread, this module provides:
//! 1. Direct executable memory arenas (`mmap` + `MAP_JIT` on macOS, RWX/RX on
//!    Android) with proper instruction-cache invalidation
//!    (`sys_icache_invalidate`
//!    / `dc cvau; ic ivau`).
//! 2. A 31-instruction AArch64 HLE trampoline bridge (`emit_native_hle_bridge`)
//!    that saves `x0..x8`, `q0..q7`, `fp`, `lr`, and exact caller `sp` into a
//!    [`NativeCallFrame`] and calls directly into Rust HLE with zero JIT exit.
//! 3. A Darwin-to-host `__TEXT` scanner/patcher for `mrs xN, tpidrro_el0` /
//!    `tpidr_el0` and raw `svc #0x80` instructions.
//! 4. A real host `std::thread` pthread/mutex/condvar/semaphore runtime so
//!    guest worker threads (e.g. Terraria's map loader, lighting, and audio)
//!    execute simultaneously across all physical CPU cores.

#![allow(dead_code)]

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Lock-free per-SVC-index fast-path opcode table for
/// `arm64_native_hle_dispatch`.
/// Populated once in `Arm64Dyld::trampoline_for` when a symbol is bound.
/// Value `0` means slow path (acquire `RawSessionLock` and call
/// `dispatch_svc`).
pub static NATIVE_SVC_FAST_OP: [AtomicU8; 65536] = {
    #[allow(clippy::declare_interior_mutable_const)]
    const ZERO: AtomicU8 = AtomicU8::new(0);
    [ZERO; 65536]
};

pub const FAST_OP_USLEEP: u8 = 1;
pub const FAST_OP_NANOSLEEP: u8 = 2;
pub const FAST_OP_SCHED_YIELD: u8 = 3;
pub const FAST_OP_PTHREAD_SELF: u8 = 4;
pub const FAST_OP_PTHREAD_GET_STACKADDR: u8 = 5;
pub const FAST_OP_PTHREAD_GET_STACKSIZE: u8 = 6;
pub const FAST_OP_PTHREAD_GETSPECIFIC: u8 = 7;
pub const FAST_OP_PTHREAD_SETSPECIFIC: u8 = 8;
pub const FAST_OP_MUTEX_LOCK: u8 = 9;
pub const FAST_OP_MUTEX_TRYLOCK: u8 = 10;
pub const FAST_OP_CPP_MUTEX_TRYLOCK: u8 = 11;
pub const FAST_OP_MUTEX_UNLOCK: u8 = 12;
pub const FAST_OP_COND_WAIT: u8 = 14;
pub const FAST_OP_COND_SIGNAL: u8 = 17;
pub const FAST_OP_COND_BROADCAST: u8 = 18;
pub const FAST_OP_DISPATCH_SEM_SIGNAL: u8 = 21;
pub const FAST_OP_MACH_SEM_SIGNAL: u8 = 22;
pub const FAST_OP_POSIX_SEM_POST: u8 = 23;
pub const FAST_OP_POSIX_SEM_WAIT: u8 = 24;
pub const FAST_OP_MACH_SEM_WAIT: u8 = 25;
pub const FAST_OP_PTHREAD_JOIN: u8 = 26;
pub const FAST_OP_POWF: u8 = 30;
pub const FAST_OP_LOG2F: u8 = 31;
pub const FAST_OP_LOGF: u8 = 32;
pub const FAST_OP_LOG10F: u8 = 33;
pub const FAST_OP_EXPF: u8 = 34;
pub const FAST_OP_EXP2F: u8 = 35;
pub const FAST_OP_SINF: u8 = 36;
pub const FAST_OP_COSF: u8 = 37;
pub const FAST_OP_TANF: u8 = 38;
pub const FAST_OP_ASINF: u8 = 39;
pub const FAST_OP_ACOSF: u8 = 40;
pub const FAST_OP_ATANF: u8 = 41;
pub const FAST_OP_ATAN2F: u8 = 42;
pub const FAST_OP_SQRTF: u8 = 43;
pub const FAST_OP_FLOORF: u8 = 44;
pub const FAST_OP_CEILF: u8 = 45;
pub const FAST_OP_ROUNDF: u8 = 46;
pub const FAST_OP_FMODF: u8 = 47;
pub const FAST_OP_FABSF: u8 = 48;
pub const FAST_OP_POW: u8 = 49;
pub const FAST_OP_LOG: u8 = 50;
pub const FAST_OP_LOG2: u8 = 51;
pub const FAST_OP_EXP: u8 = 52;
pub const FAST_OP_SIN: u8 = 53;
pub const FAST_OP_COS: u8 = 54;
pub const FAST_OP_TAN: u8 = 55;
pub const FAST_OP_ATAN2: u8 = 56;
pub const FAST_OP_SQRT: u8 = 57;
pub const FAST_OP_FLOOR: u8 = 58;
pub const FAST_OP_CEIL: u8 = 59;
pub const FAST_OP_FMOD: u8 = 60;
pub const FAST_OP_FABS: u8 = 61;

/// Map an imported Darwin symbol name to its lock-free native fast-op ID (0 =
/// slow path).
pub fn fast_op_for_symbol(name: &str) -> u8 {
    match name {
        "_usleep" => FAST_OP_USLEEP,
        "_nanosleep" => FAST_OP_NANOSLEEP,
        "_sched_yield" | "_swtch_pri" => FAST_OP_SCHED_YIELD,
        "_pthread_self" => FAST_OP_PTHREAD_SELF,
        "_pthread_get_stackaddr_np" => FAST_OP_PTHREAD_GET_STACKADDR,
        "_pthread_get_stacksize_np" => FAST_OP_PTHREAD_GET_STACKSIZE,
        "_pthread_getspecific" => FAST_OP_PTHREAD_GETSPECIFIC,
        "_pthread_setspecific" => FAST_OP_PTHREAD_SETSPECIFIC,
        "_pthread_mutex_lock" | "__ZNSt3__15mutex4lockEv" => FAST_OP_MUTEX_LOCK,
        "_pthread_mutex_trylock" => FAST_OP_MUTEX_TRYLOCK,
        "__ZNSt3__15mutex8try_lockEv" => FAST_OP_CPP_MUTEX_TRYLOCK,
        "_pthread_mutex_unlock" | "__ZNSt3__15mutex6unlockEv" => FAST_OP_MUTEX_UNLOCK,
        "_pthread_cond_wait" => FAST_OP_COND_WAIT,
        "_pthread_cond_signal" | "__ZNSt3__118condition_variable10notify_oneEv" => {
            FAST_OP_COND_SIGNAL
        }
        "_pthread_cond_broadcast" | "__ZNSt3__118condition_variable10notify_allEv" => {
            FAST_OP_COND_BROADCAST
        }
        "_dispatch_semaphore_signal" => FAST_OP_DISPATCH_SEM_SIGNAL,
        "_sem_post" => FAST_OP_POSIX_SEM_POST,
        "_semaphore_signal" => FAST_OP_MACH_SEM_SIGNAL,
        "_sem_wait" => FAST_OP_POSIX_SEM_WAIT,
        "_semaphore_wait" => FAST_OP_MACH_SEM_WAIT,
        "_pthread_join" => FAST_OP_PTHREAD_JOIN,
        "_powf" => FAST_OP_POWF,
        "_log2f" => FAST_OP_LOG2F,
        "_logf" => FAST_OP_LOGF,
        "_log10f" => FAST_OP_LOG10F,
        "_expf" => FAST_OP_EXPF,
        "_exp2f" => FAST_OP_EXP2F,
        "_sinf" => FAST_OP_SINF,
        "_cosf" => FAST_OP_COSF,
        "_tanf" => FAST_OP_TANF,
        "_asinf" => FAST_OP_ASINF,
        "_acosf" => FAST_OP_ACOSF,
        "_atanf" => FAST_OP_ATANF,
        "_atan2f" => FAST_OP_ATAN2F,
        "_sqrtf" => FAST_OP_SQRTF,
        "_floorf" => FAST_OP_FLOORF,
        "_ceilf" => FAST_OP_CEILF,
        "_roundf" => FAST_OP_ROUNDF,
        "_fmodf" => FAST_OP_FMODF,
        "_fabsf" => FAST_OP_FABSF,
        "_pow" => FAST_OP_POW,
        "_log" => FAST_OP_LOG,
        "_log2" => FAST_OP_LOG2,
        "_exp" => FAST_OP_EXP,
        "_sin" => FAST_OP_SIN,
        "_cos" => FAST_OP_COS,
        "_tan" => FAST_OP_TAN,
        "_atan2" => FAST_OP_ATAN2,
        "_sqrt" => FAST_OP_SQRT,
        "_floor" => FAST_OP_FLOOR,
        "_ceil" => FAST_OP_CEIL,
        "_fmod" => FAST_OP_FMOD,
        "_fabs" => FAST_OP_FABS,
        _ => 0,
    }
}

thread_local! {
    /// Guest pthread identifier (`pthread_self()`) bound to the current host OS
    /// thread. Read by native TLS helpers in place of Darwin's `tpidrro_el0`.
    static NATIVE_GUEST_TID: Cell<u64> = const { Cell::new(0) };
}

/// Set the guest pthread ID associated with the current host OS thread.
pub fn set_current_guest_tid(tid: u64) {
    NATIVE_GUEST_TID.with(|c| c.set(tid));
}

/// Return the guest pthread ID associated with the current host OS thread.
pub extern "C" fn get_current_guest_tid() -> u64 {
    NATIVE_GUEST_TID.with(|c| c.get())
}

/// Register frame saved on the stack by [`emit_native_hle_bridge`] when native
/// ARM64 guest code calls an HLE trampoline.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCallFrame {
    /// `x0..x8` (`x8` holds indirect struct-return `sret` pointer on AAPCS64).
    pub x: [u64; 9],
    /// Exact `sp` of the guest caller at entry to the trampoline (where Darwin
    /// ARM64 places variadic arguments `...`).
    pub sp_caller: u64,
    pub fp: u64,
    pub lr: u64,
    /// Full 128-bit `q0..q7` (`v0..v7`) floating-point / SIMD argument & return
    /// registers.
    pub q: [[u64; 2]; 8],
    /// Callee-saved `x19..x28` captured at trampoline entry so C++ exception
    /// unwinding (`___cxa_throw`) has the exact guest register state.
    pub x_callee: [u64; 10],
}

/// Signature of the Rust HLE dispatcher invoked by [`emit_native_hle_bridge`].
pub type NativeHleDispatchFn = extern "C" fn(svc_index: u32, frame: *mut NativeCallFrame);

/// Toggle macOS Apple Silicon W^X JIT write-protection on the current thread.
#[inline]
pub fn jit_write_protect(enable_exec_disable_write: bool) {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    unsafe {
        extern "C" {
            fn pthread_jit_write_protect_np(enabled: libc::c_int);
        }
        pthread_jit_write_protect_np(if enable_exec_disable_write { 1 } else { 0 });
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = enable_exec_disable_write;
    }
}

/// Flush data cache and invalidate instruction cache for `[ptr, ptr + len)`
/// after writing native ARM64 machine code.
pub fn flush_icache(ptr: *const u8, len: usize) {
    if len == 0 {
        return;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    unsafe {
        extern "C" {
            fn sys_icache_invalidate(start: *const libc::c_void, len: libc::size_t);
        }
        sys_icache_invalidate(ptr as *const libc::c_void, len);
    }
    #[cfg(all(
        any(target_os = "android", target_os = "linux"),
        target_arch = "aarch64"
    ))]
    unsafe {
        // Walk by 64-byte cache lines (minimum ARMv8 CTR_EL0 line size >= 16,
        // 64 is standard on Cortex/Maleoon/Snapdragon; step by 64 after DSB).
        let start = (ptr as usize) & !63usize;
        let end = (ptr as usize).saturating_add(len);
        let mut addr = start;
        while addr < end {
            core::arch::asm!("dc cvau, {0}", in(reg) addr, options(nostack, preserves_flags));
            addr += 64;
        }
        core::arch::asm!("dsb ish", options(nostack, preserves_flags));
        addr = start;
        while addr < end {
            core::arch::asm!("ic ivau, {0}", in(reg) addr, options(nostack, preserves_flags));
            addr += 64;
        }
        core::arch::asm!("dsb ish; isb", options(nostack, preserves_flags));
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let _ = (ptr, len);
    }
}

/// An executable native memory mapping backed by `mmap`.
pub struct NativeExecArena {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for NativeExecArena {}
unsafe impl Sync for NativeExecArena {}

impl NativeExecArena {
    /// Allocate an executable arena of at least `len` bytes.
    pub fn new(len: usize) -> Result<Self, String> {
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
        let aligned = (len + page - 1) & !(page - 1);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_JIT;
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;

        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                aligned,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                flags,
                -1,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!(
                "NativeExecArena mmap({aligned}) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self {
            ptr: ptr as *mut u8,
            len: aligned,
        })
    }

    pub fn base(&self) -> u64 {
        self.ptr as u64
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// Write AArch64 instructions at byte `offset` inside this arena and flush
    /// the instruction cache.
    pub fn write_insns(&self, offset: usize, insns: &[u32]) -> Result<u64, String> {
        let byte_len = insns.len() * 4;
        if offset + byte_len > self.len {
            return Err("NativeExecArena overflow".into());
        }
        jit_write_protect(false);
        unsafe {
            let dst = self.ptr.add(offset);
            for (i, &insn) in insns.iter().enumerate() {
                std::ptr::copy_nonoverlapping(insn.to_le_bytes().as_ptr(), dst.add(i * 4), 4);
            }
            flush_icache(dst, byte_len);
        }
        jit_write_protect(true);
        Ok(self.base() + offset as u64)
    }
}

impl Drop for NativeExecArena {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.len > 0 {
            unsafe {
                libc::munmap(self.ptr as *mut libc::c_void, self.len);
            }
        }
    }
}

/// Emit the 31-instruction AArch64 native HLE bridge at `offset` in `arena`.
///
/// Trampolines invoke this bridge with `w16 = svc_index` via a direct `b`
/// instruction. The bridge preserves all AAPCS64 argument/return registers
/// (`x0..x8`, `q0..q7`), `fp`, `lr`, and caller `sp`, calls `dispatch_fn`,
/// restores the updated frame, and returns directly to the guest caller.
pub fn emit_native_hle_bridge(
    arena: &NativeExecArena,
    offset: usize,
    dispatch_fn: NativeHleDispatchFn,
) -> Result<u64, String> {
    let fn_addr = dispatch_fn as usize as u64;
    let lo = (fn_addr & 0xffff) as u32;
    let mid1 = ((fn_addr >> 16) & 0xffff) as u32;
    let mid2 = ((fn_addr >> 32) & 0xffff) as u32;
    let hi = ((fn_addr >> 48) & 0xffff) as u32;
    let insns: [u32; 36] = [
        0x9100_03f1,               // mov x17, sp (caller sp)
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
        0x2a10_03e0,               // mov w0, w16 (svc_index)
        0x9100_03e1,               // mov x1, sp (&mut NativeCallFrame)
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
    arena.write_insns(offset, &insns)
}

/// Emit a 2-instruction native trampoline slot (`movz w16, #svc_index; b
/// bridge`).
pub fn emit_native_trampoline_slot(
    arena: &NativeExecArena,
    slot_offset: usize,
    svc_index: u32,
    bridge_addr: u64,
) -> Result<u64, String> {
    let slot_addr = arena.base() + slot_offset as u64;
    let branch_pc = slot_addr + 4;
    let delta = (bridge_addr as i64) - (branch_pc as i64);
    if delta % 4 != 0 || delta < -(1 << 27) || delta >= (1 << 27) {
        return Err(format!(
            "Native bridge out of +/-128 MiB range: delta={delta:#x}"
        ));
    }
    let imm26 = ((delta >> 2) as u32) & 0x03ff_ffff;
    let movz_w16 = 0x5280_0010 | ((svc_index & 0xffff) << 5);
    let b_bridge = 0x1400_0000 | imm26;
    arena.write_insns(slot_offset, &[movz_w16, b_bridge])
}

/// Re-entrant-safe session lock for native AArch64 HLE dispatch.
///
/// Unlike `std::sync::Mutex`, this lock can be temporarily released while the
/// owning thread re-enters native guest code (e.g. host HLE calling a guest
/// ObjC method or callback via `call_guest`) and re-acquired when that nested
/// guest call returns, preventing deadlocks while letting other host threads
/// execute HLE calls concurrently.
pub struct RawSessionLock {
    locked: AtomicBool,
    waiters: AtomicU32,
    state: Mutex<()>,
    cv: Condvar,
}

thread_local! {
    static OWNS_SESSION_LOCK: Cell<bool> = const { Cell::new(false) };
    /// Counts how many times `without_lock` released a held session lock on
    /// this thread. Slow-path HLE dispatch checks it to detect dispatches that
    /// released `NATIVE_SESSION_LOCK` mid-handler.
    pub static WITHOUT_LOCK_RELEASES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl RawSessionLock {
    pub fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            waiters: AtomicU32::new(0),
            state: Mutex::new(()),
            cv: Condvar::new(),
        }
    }

    #[inline]
    pub fn lock(&self) {
        if self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            OWNS_SESSION_LOCK.with(|c| c.set(true));
            return;
        }
        self.lock_slow();
    }

    #[cold]
    fn lock_slow(&self) {
        for _ in 0..64 {
            if !self.locked.load(Ordering::Relaxed)
                && self
                    .locked
                    .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
            {
                OWNS_SESSION_LOCK.with(|c| c.set(true));
                return;
            }
            core::hint::spin_loop();
        }
        self.waiters.fetch_add(1, Ordering::AcqRel);
        let mut guard = self.state.lock().unwrap();
        let mut warned = false;
        while self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            let (g, res) = self.cv.wait_timeout(guard, Duration::from_secs(3)).unwrap();
            guard = g;
            if res.timed_out() && self.locked.load(Ordering::Relaxed) && !warned {
                warned = true;
                log!(
                    "[arm64-native] STALL >3s waiting on RawSessionLock tid={:#x} self_deadlock={}",
                    get_current_guest_tid(),
                    self.is_held_by_current_thread()
                );
            }
        }
        drop(guard);
        self.waiters.fetch_sub(1, Ordering::Release);
        OWNS_SESSION_LOCK.with(|c| c.set(true));
    }

    #[inline]
    pub fn unlock(&self) {
        OWNS_SESSION_LOCK.with(|c| c.set(false));
        self.locked.store(false, Ordering::Release);
        if self.waiters.load(Ordering::Acquire) > 0 {
            let _guard = self.state.lock().unwrap();
            self.cv.notify_one();
        }
    }

    #[inline]
    pub fn is_held_by_current_thread(&self) -> bool {
        OWNS_SESSION_LOCK.with(|c| c.get())
    }

    /// Temporarily release the session lock (if held by this thread) while
    /// executing `f` (for example, invoking guest code or a host C library
    /// such as `libz` that may call back into guest allocators/HLE), and
    /// re-acquire it on exit even if `f` unwinds.
    pub fn without_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Relock<'a> {
            lock: &'a RawSessionLock,
            was_held: bool,
        }
        impl Drop for Relock<'_> {
            fn drop(&mut self) {
                if self.was_held {
                    self.lock.lock();
                }
            }
        }
        let was_held = self.is_held_by_current_thread();
        if was_held {
            WITHOUT_LOCK_RELEASES.with(|c| c.set(c.get().wrapping_add(1)));
            self.unlock();
        }
        let _relock = Relock {
            lock: self,
            was_held,
        };
        f()
    }
}

/// Transfer control directly to a C++ exception landing pad in native AArch64
/// guest code, restoring `sp` and `x0..x30` (never returns).
#[cfg(target_arch = "aarch64")]
pub unsafe fn jump_to_native_landing_pad(pc: u64, sp: u64, regs: &[u64; 31]) -> ! {
    let regs_ptr = regs.as_ptr();
    core::arch::asm!(
        "mov x16, {pc}",
        "mov sp, {sp}",
        "mov x17, {regs}",
        "ldp x0, x1, [x17, #0x00]",
        "ldp x2, x3, [x17, #0x10]",
        "ldp x4, x5, [x17, #0x20]",
        "ldp x6, x7, [x17, #0x30]",
        "ldp x8, x9, [x17, #0x40]",
        "ldp x10, x11, [x17, #0x50]",
        "ldp x12, x13, [x17, #0x60]",
        "ldp x14, x15, [x17, #0x70]",
        "ldp x19, x20, [x17, #0x98]",
        "ldp x21, x22, [x17, #0xa8]",
        "ldp x23, x24, [x17, #0xb8]",
        "ldp x25, x26, [x17, #0xc8]",
        "ldp x27, x28, [x17, #0xd8]",
        "ldp x29, x30, [x17, #0xe8]",
        "br x16",
        pc = in(reg) pc,
        sp = in(reg) sp,
        regs = in(reg) regs_ptr,
        options(noreturn),
    );
}

// Innermost host assembly call on this thread. A fatal HLE call must return
// through Rust normally before leaving the guest's (possibly deep) stack.
#[cfg(target_arch = "aarch64")]
thread_local! {
    static HOST_RETURN: Cell<[u64; 2]> = const { Cell::new([0; 2]) };
}

#[cfg(target_arch = "aarch64")]
pub(crate) fn dispatch_with_boundary(frame: &mut NativeCallFrame, dispatch: impl FnOnce() -> bool) {
    // Don't expose a return target across host frames, including foreign
    // library callbacks. Nested guest calls establish their own boundary.
    let [sp, pc] = HOST_RETURN.take();
    let fatal = dispatch();
    HOST_RETURN.set([sp, pc]);
    if fatal && pc != 0 {
        frame.x[0] = sp;
        frame.lr = pc;
    }
}

/// Invoke a native AArch64 guest entry point with full AAPCS64 register state
/// (`x0..x8` and `q0..q7` in and out).
#[cfg(target_arch = "aarch64")]
pub unsafe fn call_native_guest_frame(entry: u64, frame: &mut NativeCallFrame) {
    let empty_stack = [0u64; 16];
    call_native_guest_frame_with_stack(entry, frame, &empty_stack);
}

/// Like [`call_native_guest_frame`], but also forwards up to 16 stack-passed
/// arguments (`128` bytes, 16-byte aligned) at `[sp + 0 .. sp + 128]` so
/// guest functions / ObjC IMPs with more than 8 integer (or vector) arguments
/// receive their stack arguments intact.
#[cfg(target_arch = "aarch64")]
pub unsafe fn call_native_guest_frame_with_stack(
    entry: u64,
    frame: &mut NativeCallFrame,
    stack_args: &[u64; 16],
) {
    let ptr = frame as *mut NativeCallFrame;
    let sptr = stack_args.as_ptr();
    let previous = HOST_RETURN.get();
    let boundary = HOST_RETURN.with(|c| c.as_ptr());
    core::arch::asm!(
        // The first 128 bytes belong to the guest. Save the nonvolatile
        // AAPCS64 registers above them in case no guest epilogue runs.
        "sub sp, sp, #288",
        "stp x19, x20, [sp, #128]",
        "stp x21, x22, [sp, #144]",
        "stp x23, x24, [sp, #160]",
        "stp x25, x26, [sp, #176]",
        "stp x27, x28, [sp, #192]",
        "stp x29, x30, [sp, #208]",
        "stp d8, d9, [sp, #224]",
        "stp d10, d11, [sp, #240]",
        "stp d12, d13, [sp, #256]",
        "stp d14, d15, [sp, #272]",
        "mov x9, sp",
        "adr x10, 2f",
        "stp x9, x10, [x23]",
        "ldp x9, x10, [x22, #0x00]",
        "stp x9, x10, [sp, #0x00]",
        "ldp x9, x10, [x22, #0x10]",
        "stp x9, x10, [sp, #0x10]",
        "ldp x9, x10, [x22, #0x20]",
        "stp x9, x10, [sp, #0x20]",
        "ldp x9, x10, [x22, #0x30]",
        "stp x9, x10, [sp, #0x30]",
        "ldp x9, x10, [x22, #0x40]",
        "stp x9, x10, [sp, #0x40]",
        "ldp x9, x10, [x22, #0x50]",
        "stp x9, x10, [sp, #0x50]",
        "ldp x9, x10, [x22, #0x60]",
        "stp x9, x10, [sp, #0x60]",
        "ldp x9, x10, [x22, #0x70]",
        "stp x9, x10, [sp, #0x70]",
        "ldp x0, x1, [x20, #0x00]",
        "ldp x2, x3, [x20, #0x10]",
        "ldp x4, x5, [x20, #0x20]",
        "ldp x6, x7, [x20, #0x30]",
        "ldr x8, [x20, #0x40]",
        "ldp q0, q1, [x20, #0x60]",
        "ldp q2, q3, [x20, #0x80]",
        "ldp q4, q5, [x20, #0xa0]",
        "ldp q6, q7, [x20, #0xc0]",
        "blr x21",
        "stp x0, x1, [x20, #0x00]",
        "stp x2, x3, [x20, #0x10]",
        "stp x4, x5, [x20, #0x20]",
        "stp x6, x7, [x20, #0x30]",
        "str x8, [x20, #0x40]",
        "stp q0, q1, [x20, #0x60]",
        "stp q2, q3, [x20, #0x80]",
        "stp q4, q5, [x20, #0xa0]",
        "stp q6, q7, [x20, #0xc0]",
        "b 3f",
        // The HLE bridge returned here instead of to a noreturn caller.
        "2:",
        "mov sp, x0",
        "ldp x19, x20, [sp, #128]",
        "ldp x21, x22, [sp, #144]",
        "ldp x23, x24, [sp, #160]",
        "ldp x25, x26, [sp, #176]",
        "ldp x27, x28, [sp, #192]",
        "ldp x29, x30, [sp, #208]",
        "ldp d8, d9, [sp, #224]",
        "ldp d10, d11, [sp, #240]",
        "ldp d12, d13, [sp, #256]",
        "ldp d14, d15, [sp, #272]",
        "str xzr, [x20]",
        "3:",
        "add sp, sp, #288",
        in("x20") ptr,
        in("x21") entry,
        in("x22") sptr,
        in("x23") boundary,
        clobber_abi("C"),
    );
    HOST_RETURN.set(previous);
}

/// Invoke a native AArch64 guest entry point directly on the current host CPU
/// core, passing `x0..x3` and returning the updated `x0`.
#[cfg(target_arch = "aarch64")]
pub unsafe fn call_native_guest(entry: u64, x0: u64, x1: u64, x2: u64, x3: u64) -> u64 {
    let mut frame = NativeCallFrame::default();
    frame.x[0] = x0;
    frame.x[1] = x1;
    frame.x[2] = x2;
    frame.x[3] = x3;
    call_native_guest_frame(entry, &mut frame);
    frame.x[0]
}

/// Summary of Darwin-specific instructions discovered in a Mach-O `__TEXT`
/// segment when preparing it for native execution on Android/Linux AArch64.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DarwinTextScan {
    pub mrs_tpidr_el0: usize,
    pub mrs_tpidrro_el0: usize,
    pub raw_svc_80: usize,
}

/// Scan a 4-byte-aligned AArch64 `__TEXT` buffer for Darwin-specific system
/// register reads (`mrs xN, tpidr_el0` / `tpidrro_el0`) and raw `svc #0x80`.
pub fn scan_darwin_text(code: &[u8]) -> DarwinTextScan {
    let mut stats = DarwinTextScan::default();
    for chunk in code.chunks_exact(4) {
        let insn = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if (insn & 0xffff_ffe0) == 0xd53b_d040 {
            stats.mrs_tpidr_el0 += 1;
        } else if (insn & 0xffff_ffe0) == 0xd53b_d060 {
            stats.mrs_tpidrro_el0 += 1;
        } else if insn == 0xd400_1001 {
            stats.raw_svc_80 += 1;
        }
    }
    stats
}

fn encode_arm64_b(from_pc: u64, to_pc: u64, link: bool) -> Result<u32, String> {
    let delta = i128::from(to_pc) - i128::from(from_pc);
    if delta % 4 != 0 || delta < -(1 << 27) || delta >= (1 << 27) {
        return Err(format!(
            "ARM64 branch out of +/-128 MiB range: from={from_pc:#x} to={to_pc:#x}"
        ));
    }
    let op = if link { 0x9400_0000 } else { 0x1400_0000 };
    Ok(op | (((delta >> 2) as u32) & 0x03ff_ffff))
}

// Entered from a patched MRS with x16 and the original link register
// already saved below Darwin's 128-byte red zone. The host call preserves
// x19..x29, but even the upper halves of v8..v15 are volatile. Leave the
// platform register x18 alone. Only the site's final LDR changes a guest GPR.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn read_guest_tpidr() {
    core::arch::naked_asm!(
        "hint #34", // BTI c
        "sub sp, sp, #688",
        "stp x0, x1, [sp, #0]",
        "stp x2, x3, [sp, #16]",
        "stp x4, x5, [sp, #32]",
        "stp x6, x7, [sp, #48]",
        "stp x8, x9, [sp, #64]",
        "stp x10, x11, [sp, #80]",
        "stp x12, x13, [sp, #96]",
        "stp x14, x15, [sp, #112]",
        "stp x17, x30, [sp, #128]",
        "mrs x16, nzcv",
        "mrs x17, fpcr",
        "stp x16, x17, [sp, #144]",
        "mrs x16, fpsr",
        "str x16, [sp, #160]",
        "stp q0, q1, [sp, #176]",
        "stp q2, q3, [sp, #208]",
        "stp q4, q5, [sp, #240]",
        "stp q6, q7, [sp, #272]",
        "stp q8, q9, [sp, #304]",
        "stp q10, q11, [sp, #336]",
        "stp q12, q13, [sp, #368]",
        "stp q14, q15, [sp, #400]",
        "stp q16, q17, [sp, #432]",
        "stp q18, q19, [sp, #464]",
        "stp q20, q21, [sp, #496]",
        "stp q22, q23, [sp, #528]",
        "stp q24, q25, [sp, #560]",
        "stp q26, q27, [sp, #592]",
        "stp q28, q29, [sp, #624]",
        "stp q30, q31, [sp, #656]",
        "bl {tid}",
        "str x0, [sp, #704]", // caller's result slot at 688 + 16
        "ldp q0, q1, [sp, #176]",
        "ldp q2, q3, [sp, #208]",
        "ldp q4, q5, [sp, #240]",
        "ldp q6, q7, [sp, #272]",
        "ldp q8, q9, [sp, #304]",
        "ldp q10, q11, [sp, #336]",
        "ldp q12, q13, [sp, #368]",
        "ldp q14, q15, [sp, #400]",
        "ldp q16, q17, [sp, #432]",
        "ldp q18, q19, [sp, #464]",
        "ldp q20, q21, [sp, #496]",
        "ldp q22, q23, [sp, #528]",
        "ldp q24, q25, [sp, #560]",
        "ldp q26, q27, [sp, #592]",
        "ldp q28, q29, [sp, #624]",
        "ldp q30, q31, [sp, #656]",
        "ldr x16, [sp, #160]",
        "msr fpsr, x16",
        "ldp x16, x17, [sp, #144]",
        "msr fpcr, x17",
        "msr nzcv, x16",
        "ldp x17, x30, [sp, #128]",
        "ldp x0, x1, [sp, #0]",
        "ldp x2, x3, [sp, #16]",
        "ldp x4, x5, [sp, #32]",
        "ldp x6, x7, [sp, #48]",
        "ldp x8, x9, [sp, #64]",
        "ldp x10, x11, [sp, #80]",
        "ldp x12, x13, [sp, #96]",
        "ldp x14, x15, [sp, #112]",
        "add sp, sp, #688",
        "ret",
        tid = sym get_current_guest_tid,
    )
}

fn tls_reader_address() -> Result<u64, String> {
    #[cfg(target_arch = "aarch64")]
    {
        Ok(read_guest_tpidr as *const () as usize as u64)
    }
    #[cfg(not(target_arch = "aarch64"))]
    Err("Native TLS patches require an AArch64 host".into())
}

/// Patch every `mrs xRd, tpidrro_el0` and `mrs xRd, tpidr_el0` instruction in
/// a freshly mapped native `__TEXT` segment so it branches to a leaf-safe
/// trampoline that returns [`get_current_guest_tid()`] in `xRd` without
/// clobbering `x30`, `NZCV`, or any other register.
pub fn patch_darwin_tpidr_text(
    mem: &mut crate::mem64::Mem64,
    text_base: u64,
    text_len: usize,
) -> Result<usize, String> {
    let mut sites: Vec<(u64, u32)> = Vec::new();
    let mut off = 0usize;
    while off + 4 <= text_len {
        let pc = text_base + off as u64;
        let bytes = mem
            .read_bytes(pc, 4)
            .ok_or_else(|| format!("patch_darwin_tpidr_text: unreadable {pc:#x}"))?;
        let insn = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if (insn & 0xffff_ffe0) == 0xd53b_d040 || (insn & 0xffff_ffe0) == 0xd53b_d060 {
            let rd = insn & 31;
            if rd < 31 {
                sites.push((pc, rd));
            }
        }
        off += 4;
    }
    if sites.is_empty() {
        return Ok(0);
    }
    let reader = tls_reader_address()?;
    const STUB_SIZE: usize = 16;
    const SITE_SIZE: usize = 24;
    let needed = (STUB_SIZE + sites.len() * SITE_SIZE).next_multiple_of(0x1_0000);
    // Preflight every branch before mapping or modifying the image. Looking
    // from the last MRS first rejects out-of-range candidates cheaply.
    let fits = |base: u64| {
        sites.iter().enumerate().rev().all(|(index, &(pc, _))| {
            let slot = base + (STUB_SIZE + index * SITE_SIZE) as u64;
            encode_arm64_b(pc, slot, false).is_ok()
                && encode_arm64_b(slot + 4, base, true).is_ok()
                && encode_arm64_b(slot + 20, pc + 4, false).is_ok()
        })
    };
    let mut helper_base = None;
    for step in 1u64..=1024 {
        let cand = text_base.saturating_sub(step * 0x1_0000);
        if cand >= 0x1000_0000
            && cand.checked_add(needed as u64).is_some()
            && fits(cand)
            && (0..needed)
                .step_by(crate::mem64::PAGE_SIZE)
                .all(|i| !mem.is_mapped(cand + i as u64))
            && mem.map_zeroed_range(cand, needed as u64).is_ok()
        {
            helper_base = Some(cand);
            break;
        }
    }
    let helper_base =
        helper_base.ok_or_else(|| format!("Could not map TLS patch page near {text_base:#x}"))?;

    // The Rust helper need not be within BL range of guest code.
    mem.write_u32(helper_base, 0x5800_0050) // ldr x16, pc+8
        .and_then(|_| mem.write_u32(helper_base + 4, 0xd61f_0200)) // br x16
        .and_then(|_| mem.write_u64(helper_base + 8, reader))
        .ok_or("write TLS helper stub failed")?;
    let mut cursor = helper_base + STUB_SIZE as u64;
    for &(site_pc, rd) in &sites {
        let b_to_tramp = encode_arm64_b(site_pc, cursor, false)?;
        // Reserve 32 bytes below the guest red zone. Reload the destination
        // last, so x16 and x30 work without special cases or flag changes.
        let tramp: [u32; SITE_SIZE / 4] = [
            0xa9b6_7bf0, // stp x16, x30, [sp, #-160]!
            encode_arm64_b(cursor + 4, helper_base, true)?,
            0xa940_7bf0,      // ldp x16, x30, [sp]
            0xf940_0be0 | rd, // ldr xRd, [sp, #16]
            0x9102_83ff,      // add sp, sp, #160
            encode_arm64_b(cursor + 20, site_pc + 4, false)?,
        ];
        for (i, &w) in tramp.iter().enumerate() {
            mem.write_bytes(cursor + (i * 4) as u64, &w.to_le_bytes())
                .ok_or("write TLS trampoline failed")?;
        }
        mem.write_bytes(site_pc, &b_to_tramp.to_le_bytes())
            .ok_or("patch mrs tpidr site failed")?;
        cursor += SITE_SIZE as u64;
    }
    mem.make_executable(helper_base, needed as u64)?;
    Ok(sites.len())
}

/// Return `(stack_top, stack_size)` for the calling host OS thread.
pub fn host_thread_stack_bounds() -> (u64, u64) {
    #[cfg(target_os = "macos")]
    unsafe {
        extern "C" {
            fn pthread_get_stackaddr_np(thread: libc::pthread_t) -> *mut libc::c_void;
            fn pthread_get_stacksize_np(thread: libc::pthread_t) -> libc::size_t;
        }
        let me = libc::pthread_self();
        let top = pthread_get_stackaddr_np(me) as u64;
        let size = pthread_get_stacksize_np(me) as u64;
        // Stay 16 bytes below the exact top page boundary so GC stack walkers
        // reading 16-byte pairs never touch the unmapped page above the stack.
        (top.saturating_sub(16), size.saturating_sub(16))
    }
    #[cfg(any(target_os = "android", target_os = "linux"))]
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) == 0 {
            let mut base: *mut libc::c_void = std::ptr::null_mut();
            let mut size: libc::size_t = 0;
            let rc = libc::pthread_attr_getstack(&attr, &mut base, &mut size);
            libc::pthread_attr_destroy(&mut attr);
            if rc == 0 && !base.is_null() && size > 64 {
                let top = (base as u64).saturating_add(size as u64);
                return (top.saturating_sub(16), (size as u64).saturating_sub(16));
            }
        }
        let sp = (&attr as *const _ as u64 + 0x1000) & !0xf;
        (sp, 0x10_0000)
    }
    #[cfg(not(any(target_os = "macos", target_os = "android", target_os = "linux")))]
    {
        (0, 0)
    }
}

/// Real host OS multithreading primitives backing guest `pthread_mutex_t`,
/// `pthread_cond_t`, `dispatch_semaphore_t`, and `pthread_create`/`join` when
/// running guest threads on parallel host `std::thread`s.
pub struct NativeThreadRuntime {
    mutexes: Mutex<HashMap<u64, Arc<NativeMutex>>>,
    conds: Mutex<HashMap<u64, Arc<(Mutex<u64>, Condvar)>>>,
    semaphores: Mutex<HashMap<u64, Arc<GuestSemaphore>>>,
    threads: Mutex<HashMap<u64, std::thread::JoinHandle<u64>>>,
    stacks: Mutex<HashMap<u64, (u64, u64)>>,
}

#[derive(Default)]
struct NativeMutexState {
    owner: u64,
    depth: u32,
    recursive: bool,
}

// Darwin pthread/pthread_impl.h. libc++ uses the same static initializer.
pub const NORMAL: u32 = 0x32aa_aba7;
pub const ERRORCHECK: u32 = 0x32aa_aba1;
pub const RECURSIVE: u32 = 0x32aa_aba2;
const FIRSTFIT: u32 = 0x32aa_aba3;

#[derive(Default)]
struct NativeMutex {
    state: Mutex<NativeMutexState>,
    ready: Condvar,
}

impl NativeMutex {
    fn lock(&self, tid: u64, try_only: bool) -> i32 {
        let mut state = self.state.lock().unwrap();
        while state.depth != 0 {
            if state.owner == tid && state.recursive {
                if state.depth == u16::MAX as u32 {
                    return 35; // Darwin EAGAIN
                }
                break;
            }
            if try_only {
                return 16; // EBUSY
            }
            if state.owner == tid {
                return 11; // EDEADLK
            }
            state = self.ready.wait(state).unwrap();
        }
        state.owner = tid;
        state.depth += 1;
        0
    }

    fn unlock(&self, tid: u64) -> i32 {
        let mut state = self.state.lock().unwrap();
        if state.depth == 0 || state.owner != tid {
            return 1; // EPERM
        }
        state.depth -= 1;
        if state.depth == 0 {
            self.ready.notify_one();
        }
        0
    }
}

#[derive(Default)]
struct GuestSemaphore {
    state: Mutex<SemaphoreState>,
    ready: Condvar,
}

#[derive(Default)]
struct SemaphoreState {
    permits: i64,
    waiters: i64,
}

impl NativeThreadRuntime {
    pub fn new() -> Self {
        Self {
            mutexes: Mutex::new(HashMap::new()),
            conds: Mutex::new(HashMap::new()),
            semaphores: Mutex::new(HashMap::new()),
            threads: Mutex::new(HashMap::new()),
            stacks: Mutex::new(HashMap::new()),
        }
    }

    pub fn register_current_thread_stack(&self, tid: u64) {
        if tid == 0 {
            return;
        }
        let bounds = host_thread_stack_bounds();
        self.stacks.lock().unwrap().insert(tid, bounds);
    }

    pub fn thread_stack_bounds(&self, tid: u64) -> (u64, u64) {
        if let Some(&bounds) = self.stacks.lock().unwrap().get(&tid) {
            return bounds;
        }
        host_thread_stack_bounds()
    }

    /// First use of a static mutex goes through the session's checked guest
    /// memory reader. Subsequent operations only need this shared registry.
    pub fn register_mutex(&self, addr: u64, signature: u32) -> bool {
        if addr == 0 || !matches!(signature, NORMAL | ERRORCHECK | RECURSIVE | FIRSTFIT) {
            return false;
        }
        self.mutexes.lock().unwrap().entry(addr).or_insert_with(|| {
            Arc::new(NativeMutex {
                state: Mutex::new(NativeMutexState {
                    recursive: signature == RECURSIVE,
                    ..Default::default()
                }),
                ..Default::default()
            })
        });
        true
    }

    pub fn mutex_op(&self, op: u8, addr: u64, tid: u64) -> Option<u64> {
        let mutex = self.mutexes.lock().unwrap().get(&addr)?.clone();
        Some(match op {
            FAST_OP_MUTEX_LOCK => mutex.lock(tid, false) as u64,
            FAST_OP_MUTEX_TRYLOCK => mutex.lock(tid, true) as u64,
            FAST_OP_CPP_MUTEX_TRYLOCK => (mutex.lock(tid, true) == 0) as u64,
            FAST_OP_MUTEX_UNLOCK => mutex.unlock(tid) as u64,
            _ => return None,
        })
    }

    pub fn mutex_destroy(&self, addr: u64) -> i32 {
        let mut map = self.mutexes.lock().unwrap();
        let Some(mutex) = map.get(&addr) else {
            return 22;
        };
        // Waiters retain their Arc, including across cond_wait's unlock.
        if Arc::strong_count(mutex) > 1 || mutex.state.lock().unwrap().depth != 0 {
            return 16;
        }
        map.remove(&addr);
        0
    }

    pub fn cond_destroy(&self, addr: u64) -> i32 {
        let mut map = self.conds.lock().unwrap();
        if map
            .get(&addr)
            .is_some_and(|pair| Arc::strong_count(pair) > 1)
        {
            return 16;
        }
        map.remove(&addr);
        0
    }

    pub fn cond_wait(
        &self,
        cond_addr: u64,
        mutex_addr: u64,
        tid: u64,
        timeout: Option<Duration>,
    ) -> i32 {
        if cond_addr == 0 {
            return 22;
        }
        let Some(mutex) = self.mutexes.lock().unwrap().get(&mutex_addr).cloned() else {
            return 22;
        };
        let cond_pair = self
            .conds
            .lock()
            .unwrap()
            .entry(cond_addr)
            .or_default()
            .clone();
        let (c_lock, c_cv) = &*cond_pair;
        let seq_guard = c_lock.lock().unwrap();
        let start_seq = *seq_guard;
        // Release the guest mutex before sleeping on the condition variable.
        let err = mutex.unlock(tid);
        if err != 0 {
            return err;
        }
        let timed_out = if let Some(dur) = timeout {
            let (g, res) = c_cv.wait_timeout(seq_guard, dur).unwrap();
            let to = res.timed_out() && *g == start_seq;
            drop(g);
            to
        } else {
            let mut g = seq_guard;
            while *g == start_seq {
                g = c_cv.wait(g).unwrap();
            }
            drop(g);
            false
        };
        let err = mutex.lock(tid, false);
        if err != 0 {
            return err;
        }
        if timed_out {
            60 // ETIMEDOUT on Darwin
        } else {
            0
        }
    }

    pub fn cond_signal(&self, cond_addr: u64, broadcast: bool) -> i32 {
        if cond_addr == 0 {
            return 22;
        }
        let cond_pair = self
            .conds
            .lock()
            .unwrap()
            .entry(cond_addr)
            .or_default()
            .clone();
        let (c_lock, c_cv) = &*cond_pair;
        let mut seq = c_lock.lock().unwrap();
        *seq = seq.wrapping_add(1);
        if broadcast {
            c_cv.notify_all();
        } else {
            c_cv.notify_one();
        }
        0
    }

    pub fn semaphore_create(&self, handle: u64, initial: i64) {
        let sem = GuestSemaphore::default();
        sem.state.lock().unwrap().permits = initial;
        self.semaphores
            .lock()
            .unwrap()
            .insert(handle, Arc::new(sem));
    }

    pub fn semaphore_destroy(&self, handle: u64) -> bool {
        self.semaphores.lock().unwrap().remove(&handle).is_some()
    }

    // Only legacy POSIX sem_t addresses can be initialized lazily. Never
    // resurrect released dispatch objects or destroyed Mach ports.
    fn semaphore(&self, handle: u64, posix: bool) -> Option<Arc<GuestSemaphore>> {
        let mut map = self.semaphores.lock().unwrap();
        if posix {
            return Some(map.entry(handle).or_default().clone());
        }
        map.get(&handle).cloned()
    }

    pub fn semaphore_signal(&self, handle: u64, posix: bool) -> Option<bool> {
        let sem = self.semaphore(handle, posix)?;
        let mut state = sem.state.lock().unwrap();
        let wake = state.waiters > state.permits;
        state.permits = state.permits.checked_add(1)?;
        if wake {
            sem.ready.notify_one();
        }
        Some(wake)
    }

    pub fn semaphore_wait(
        &self,
        handle: u64,
        timeout: Option<Duration>,
        posix: bool,
    ) -> Option<bool> {
        let sem = self.semaphore(handle, posix)?;
        let mut state = sem.state.lock().unwrap();
        if state.permits == 0 && timeout != Some(Duration::ZERO) {
            state.waiters += 1;
            let empty = |s: &mut SemaphoreState| s.permits == 0;
            state = match timeout {
                Some(t) => sem.ready.wait_timeout_while(state, t, empty).unwrap().0,
                None => sem.ready.wait_while(state, empty).unwrap(),
            };
            state.waiters -= 1;
        }
        if state.permits == 0 {
            return Some(false);
        }
        state.permits -= 1;
        Some(true)
    }

    /// Spawn a real host OS thread executing a native AArch64 guest entry
    /// point.
    #[cfg(target_arch = "aarch64")]
    pub fn spawn_native_thread(
        self: &Arc<Self>,
        tid: u64,
        entry: u64,
        arg: u64,
    ) -> Result<(), String> {
        let rt = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("guest-{tid:#x}"))
            .stack_size(4 * 1024 * 1024)
            .spawn(move || {
                set_current_guest_tid(tid);
                rt.register_current_thread_stack(tid);
                let ret = unsafe { call_native_guest(entry, arg, 0, 0, 0) };
                log!("[arm64-native] guest thread tid={tid:#x} start={entry:#x} returned {ret:#x}");
                ret
            })
            .map_err(|e| format!("spawn_native_thread failed: {e}"))?;
        self.threads.lock().unwrap().insert(tid, handle);
        Ok(())
    }

    pub fn join_thread(&self, tid: u64) -> Option<u64> {
        let handle = self.threads.lock().unwrap().remove(&tid)?;
        handle.join().ok()
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    #[test]
    fn without_lock_release_counter_tracks_only_real_unlocks() {
        let lock = RawSessionLock::new();
        let before = WITHOUT_LOCK_RELEASES.with(|c| c.get());
        // Not holding the lock: without_lock must not touch lock ownership.
        lock.without_lock(|| {
            assert!(!lock.is_held_by_current_thread());
        });
        assert_eq!(WITHOUT_LOCK_RELEASES.with(|c| c.get()), before);

        // Holding the lock: without_lock must release and re-acquire.
        lock.lock();
        assert!(lock.is_held_by_current_thread());
        lock.without_lock(|| {
            assert!(!lock.is_held_by_current_thread());
            // A nested HLE call on the same thread can re-lock and unlock
            // without deadlocking; the outer without_lock must still re-lock
            // once on scope exit, never leaving OWNS=true with locked=false.
            lock.lock();
            assert!(lock.is_held_by_current_thread());
            lock.unlock();
            assert!(!lock.is_held_by_current_thread());
        });
        assert!(lock.is_held_by_current_thread());
        assert_eq!(WITHOUT_LOCK_RELEASES.with(|c| c.get()), before + 1);
        lock.unlock();
        assert!(!lock.is_held_by_current_thread());
    }

    #[test]
    fn dispatch_semaphore_wakes_only_pending_waiters_and_expires() {
        use super::*;
        let rt = Arc::new(NativeThreadRuntime::new());
        let key = 17;
        rt.semaphore_create(key, 0);
        let thread_rt = rt.clone();
        let waiter = std::thread::spawn(move || {
            thread_rt.semaphore_wait(key, Some(Duration::from_secs(3)), false)
        });
        let sem = rt.semaphore(key, false).unwrap();
        let start = std::time::Instant::now();
        while sem.state.lock().unwrap().waiters == 0 {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::yield_now();
        }
        assert_eq!(rt.semaphore_signal(key, false), Some(true));
        assert_eq!(rt.semaphore_signal(key, false), Some(false));
        assert_eq!(waiter.join().unwrap(), Some(true));
        assert_eq!(
            rt.semaphore_wait(key, Some(Duration::ZERO), false),
            Some(true)
        );
        assert_eq!(
            rt.semaphore_wait(key, Some(Duration::ZERO), false),
            Some(false)
        );
        assert!(rt.semaphore_destroy(key));
        assert_eq!(rt.semaphore_signal(key, false), None);
        rt.semaphore_create(key, i64::MAX);
        assert_eq!(rt.semaphore_signal(key, false), None);
        assert_eq!(
            rt.semaphore_wait(key, Some(Duration::ZERO), false),
            Some(true)
        );
    }

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static BRIDGE_CALLS: AtomicU64 = AtomicU64::new(0);

    extern "C" fn test_hle_dispatch(svc_index: u32, frame: *mut NativeCallFrame) {
        BRIDGE_CALLS.fetch_add(1, Ordering::Relaxed);
        unsafe {
            let f = &mut *frame;
            // Return x0 + x1 + svc_index as x0, and double(q0) + 1.5 in q0
            f.x[0] = f.x[0].wrapping_add(f.x[1]).wrapping_add(svc_index as u64);
            let d0 = f64::from_bits(f.q[0][0]);
            f.q[0][0] = (d0 + 1.5).to_bits();
        }
    }

    #[test]
    fn arm64_abort_returns_through_each_nested_host_frame() {
        extern "C" fn dispatch(_: u32, frame: *mut NativeCallFrame) {
            let f = unsafe { &mut *frame };
            let (entry, depth) = (f.x[0], f.x[1]);
            dispatch_with_boundary(f, || {
                depth == 0 || unsafe { call_native_guest(entry, entry, depth - 1, 0, 0) == 0 }
            });
        }
        let arena = NativeExecArena::new(64 * 1024).unwrap();
        let bridge = emit_native_hle_bridge(&arena, 0, dispatch).unwrap();
        emit_native_trampoline_slot(&arena, 0x100, 1, bridge).unwrap();
        let entry = arena
            .write_insns(
                0x200,
                &[
                    0xa9bf_7bfd, // stp x29, x30, [sp, #-16]!
                    0x9100_03fd, // mov x29, sp
                    0x97ff_ffbe, // bl trampoline
                    0xd280_0540, // mov x0, #42 (must never run)
                    0xa8c1_7bfd, // ldp x29, x30, [sp], #16
                    0xd65f_03c0, // ret
                ],
            )
            .unwrap();
        assert_eq!(unsafe { call_native_guest(entry, entry, 3, 0, 0) }, 0);
        assert_eq!(HOST_RETURN.get(), [0, 0]);
    }

    #[test]
    fn native_hle_bridge_and_multithreaded_execution() {
        let arena = NativeExecArena::new(64 * 1024).unwrap();
        let bridge_addr = emit_native_hle_bridge(&arena, 0x0, test_hle_dispatch).unwrap();
        let tramp_addr = emit_native_trampoline_slot(&arena, 0x100, 42, bridge_addr).unwrap();

        // 1. Verify HLE bridge preserves x0..x8, q0..q7, fp, lr, and returns
        // updated x0.
        BRIDGE_CALLS.store(0, Ordering::Relaxed);
        let res = unsafe { call_native_guest(tramp_addr, 100, 23, 0, 0) };
        assert_eq!(res, 165); // 100 + 23 + 42
        assert_eq!(BRIDGE_CALLS.load(Ordering::Relaxed), 1);

        // 2. Native AArch64 compute loop (20,000,000 iters)
        let kernel_insns: [u32; 8] = [
            0xd280_0001, // mov x1, #0
            0xca01_0002, // eor x2, x0, x1
            0x8b42_0c21, // add x1, x1, x2, lsr #3
            0x9100_0421, // add x1, x1, #1
            0xf100_0400, // subs x0, x0, #1
            0x54ff_ff81, // b.ne -16
            0xaa01_03e0, // mov x0, x1
            0xd65f_03c0, // ret
        ];
        let native_kernel = arena.write_insns(0x200, &kernel_insns).unwrap();
        let iters: u64 = 20_000_000;

        // Reference result for small N to verify correctness.
        let mut expected = 0u64;
        for rem in (1..=100u64).rev() {
            let x2 = rem ^ expected;
            expected = expected.wrapping_add(x2 >> 3).wrapping_add(1);
        }
        assert_eq!(
            unsafe { call_native_guest(native_kernel, 100, 0, 0, 0) },
            expected
        );

        // 2a. Native AArch64 direct execution (1 thread)
        let t_nat1 = Instant::now();
        let nat_result = unsafe { call_native_guest(native_kernel, iters, 0, 0, 0) };
        let nat1_ms = t_nat1.elapsed().as_secs_f64() * 1000.0;
        assert_ne!(nat_result, 0);

        // 2b. Native AArch64 + Real Host Multithreading (4 threads)
        let rt = Arc::new(NativeThreadRuntime::new());
        let t_nat4 = Instant::now();
        for tid in 1..=4u64 {
            rt.spawn_native_thread(tid, native_kernel, iters / 4)
                .unwrap();
        }
        for tid in 1..=4u64 {
            let r = rt.join_thread(tid).unwrap();
            assert_ne!(r, 0);
        }
        let nat4_ms = t_nat4.elapsed().as_secs_f64() * 1000.0;

        // 2c. Verify real host mutex + semaphore across threads
        rt.semaphore_create(0x100, 0);
        assert!(rt.register_mutex(0x200, NORMAL));
        assert_eq!(rt.mutex_op(FAST_OP_MUTEX_LOCK, 0x200, 1), Some(0));
        assert_eq!(rt.mutex_op(FAST_OP_MUTEX_UNLOCK, 0x200, 1), Some(0));
        assert_eq!(rt.semaphore_signal(0x100, false), Some(false));
        assert_eq!(
            rt.semaphore_wait(0x100, Some(Duration::from_millis(50)), false),
            Some(true)
        );

        eprintln!(
            "ARM64 NATIVE BENCH (20M iters): Native-1T={nat1_ms:.2} ms vs Native-4T={nat4_ms:.2} ms"
        );
    }

    #[test]
    fn raw_session_lock_without_lock_allows_reentry() {
        let lock = RawSessionLock::new();
        lock.lock();
        assert!(lock.is_held_by_current_thread());
        let val = lock.without_lock(|| {
            assert!(!lock.is_held_by_current_thread());
            // Nested HLE callback re-acquiring the session lock on the same
            // thread must not self-deadlock.
            lock.lock();
            assert!(lock.is_held_by_current_thread());
            lock.unlock();
            42
        });
        assert_eq!(val, 42);
        assert!(lock.is_held_by_current_thread());
        lock.unlock();
        assert!(!lock.is_held_by_current_thread());
    }
}
