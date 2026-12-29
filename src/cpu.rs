/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! CPU emulation.
//!
//! Implemented using the C++ library dynarmic, which is a dynamic recompiler.
//!
//! iPhone OS apps used either ARMv6 or ARMv7-A, which are both 32-bit ISAs.
//! ARM and Thumb instruction probes are in the tests below.

use crate::abi::GuestFunction;
use crate::mem::{ConstPtr, GuestUSize, Mem, MutPtr, Ptr, SafeRead, SafeWrite};

// Import functions from C++
use PomeHLE_dynarmic_wrapper::*;

/// Experimental ARM64 CPU path. See `src/cpu/arm64.rs`.
pub mod arm64;

type VAddr = u32;
pub type CpuContext = PomeHLE_DynarmicContext;

/// MHP2G save-analysis: module-level capture logs shared by the read/write
/// hooks and the dump helper (read hook + write hook are in different fns).
static MHP2G_RLOG: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
static MHP2G_WLOG: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
static MHP2G_RLOG_C: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
static MHP2G_WLOG_C: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

fn PomeHLE_cpu_read_impl<T: SafeRead + Default>(
    mem: *mut PomeHLE_Mem,
    addr: VAddr,
    error: *mut bool,
) -> T {
    // MHP2G save-analysis hook: trace reads from the plaintext buffer
    // (0x345dae0..0x3560a20). The inner-encryption routine reads plaintext
    // here and writes ciphertext to 0x313f6000; the read order reveals
    // whether a permutation is applied. Debug-only instrumentation.
    const RTARGET_LO: VAddr = 0x345dae0;
    const RTARGET_HI: VAddr = 0x3560a20;
    // If a panic occurs (probably due to a null-pointer access), we can't let
    // it keep unwinding as it will hit non-Rust stack frames (dynarmic).
    // Instead we catch the unwind and then tell the C++ code a problem occurred
    // so it can immediately halt CPU execution and then panic itself, now
    // with only Rust stack frames to worry about and with CPU state information
    // available that's useful for debugging.
    //
    // TODO: Disable this in debug mode? This relies on dynarmic's
    // check_halt_on_memory_access option which surely has a significant
    // performance impact.
    //
    // I'm not sure if this actually is unwind-safe, but considering
    // the emulator will crash anyway, maybe this is okay.
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mem = unsafe { &mut *mem.cast::<Mem>() };
        let ptr: ConstPtr<T> = Ptr::from_bits(addr);
        mem.read(ptr)
    }));
    unsafe {
        error.write(res.is_err());
    }
    let value = res.unwrap_or_default();
    let research = crate::save_research::enabled();
    if research && (RTARGET_LO..RTARGET_HI).contains(&addr) {
        unsafe {
            let mut log = MHP2G_RLOG.lock().unwrap();
            if log.len() < 2000000 {
                let vbytes = std::slice::from_raw_parts(
                    (&value as *const T) as *const u8,
                    std::mem::size_of::<T>(),
                );
                let mut v32 = 0u32;
                for (i, b) in vbytes.iter().enumerate().take(4) {
                    v32 |= (*b as u32) << (8 * i);
                }
                log.push((addr, v32));
            }
        }
    } else if research && (0x313f0000..0x31570000).contains(&addr) {
        unsafe {
            let mut log = MHP2G_RLOG_C.lock().unwrap();
            if log.len() < 3000000 {
                let vbytes = std::slice::from_raw_parts(
                    (&value as *const T) as *const u8,
                    std::mem::size_of::<T>(),
                );
                let mut v32 = 0u32;
                for (i, b) in vbytes.iter().enumerate().take(4) {
                    v32 |= (*b as u32) << (8 * i);
                }
                log.push((addr, v32));
            }
        }
    }
    value
}

fn PomeHLE_cpu_write_impl<T: SafeWrite>(mem: *mut PomeHLE_Mem, addr: VAddr, value: T) -> bool {
    // MHP2G save-analysis hook: trace writes into the inner-cipher output
    // buffer (0x313f6000..0x31561000 + ciphertext staging) and the main
    // save buffer (0x345dae0..0x3560a20). Debug-only instrumentation.
    const WTARGETS: [(VAddr, VAddr); 2] = [(0x313f0000, 0x31570000), (0x345dae0, 0x3560a20)];
    let mut hit = false;
    for (lo, hi) in WTARGETS {
        if addr >= lo && addr < hi {
            hit = true;
            break;
        }
    }
    if hit && crate::save_research::enabled() {
        unsafe {
            // Split logs: main plaintext buffer writes vs ciphertext staging.
            let main = (0x345dae0..0x3560a20).contains(&addr);
            let vbytes = std::slice::from_raw_parts(
                (&value as *const T) as *const u8,
                std::mem::size_of::<T>(),
            );
            let mut v32 = 0u32;
            for (i, b) in vbytes.iter().enumerate().take(4) {
                v32 |= (*b as u32) << (8 * i);
            }
            if main {
                let mut log = MHP2G_WLOG.lock().unwrap();
                if log.len() < 2000000 {
                    log.push((addr, v32));
                }
            } else {
                let mut log = MHP2G_WLOG_C.lock().unwrap();
                if log.len() < 3000000 {
                    log.push((addr, v32));
                }
            }
        }
    }
    // See comments above about catch_unwind
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mem = unsafe { &mut *mem.cast::<Mem>() };
        let ptr: MutPtr<T> = Ptr::from_bits(addr);
        mem.write(ptr, value)
    }));
    res.is_err()
}

// Keep each Dynarmic callback monomorphic, including the atomic width.
macro_rules! memory_callbacks {
    ($($ty:ty, $atomic:ident, $read:ident, $write:ident, $strex:ident;)+) => {$(
        #[no_mangle]
        extern "C" fn $read(mem: *mut PomeHLE_Mem, addr: VAddr, error: *mut bool) -> $ty {
            PomeHLE_cpu_read_impl(mem, addr, error)
        }
        #[no_mangle]
        extern "C" fn $write(mem: *mut PomeHLE_Mem, addr: VAddr, value: $ty) -> bool {
            PomeHLE_cpu_write_impl(mem, addr, value)
        }
        #[no_mangle]
        unsafe extern "C" fn $strex(
            mem: *mut PomeHLE_Mem,
            addr: VAddr,
            value: $ty,
            expected: $ty,
            error: *mut bool,
        ) -> bool {
            use std::sync::atomic::{$atomic, Ordering::Relaxed};
            // SAFETY: the JIT supplies its live Mem and an out-parameter for
            // the duration of this callback. Only address faults halt the CPU.
            let ptr = unsafe { &*mem.cast::<Mem>() }.checked_atomic_ptr::<$atomic>(addr);
            unsafe { error.write(ptr.is_none()) };
            ptr.is_some_and(|p| {
                // Dynarmic checks the reservation and emits guest barriers.
                // The aligned CAS also checks for intervening ordinary stores.
                unsafe { &*p }
                    .compare_exchange(expected, value, Relaxed, Relaxed)
                    .is_ok()
            })
        }
    )+};
}

memory_callbacks! {
    u8,  AtomicU8,  PomeHLE_cpu_read_u8,  PomeHLE_cpu_write_u8,  PomeHLE_cpu_strex_u8;
    u16, AtomicU16, PomeHLE_cpu_read_u16, PomeHLE_cpu_write_u16, PomeHLE_cpu_strex_u16;
    u32, AtomicU32, PomeHLE_cpu_read_u32, PomeHLE_cpu_write_u32, PomeHLE_cpu_strex_u32;
    u64, AtomicU64, PomeHLE_cpu_read_u64, PomeHLE_cpu_write_u64, PomeHLE_cpu_strex_u64;
}

pub struct Cpu {
    dynarmic_wrapper: *mut PomeHLE_DynarmicWrapper,
    /// Copy of the direct memory access pointer used to check it has not
    /// changed. If this is null, direct memory access is not in use.
    direct_memory_access_ptr: *const std::ffi::c_void,
}

impl Drop for Cpu {
    fn drop(&mut self) {
        unsafe { PomeHLE_DynarmicWrapper_delete(self.dynarmic_wrapper) }
    }
}

/// Why CPU execution ended.
#[derive(Debug, Clone, PartialEq)]
pub enum CpuState {
    /// Execution halted due to using up all remaining ticks (normal execution)
    /// or after the single instruction was executed (step execution).
    Normal,
    /// SVC instruction encountered.
    Svc(u32),
    /// An error was encountered.
    Error(CpuError),
}

/// A reason that can cause CPU execution to be interrupted.
#[derive(Debug, Clone, PartialEq)]
pub enum CpuError {
    /// Memory error during execution (probably a null page access).
    MemoryError,
    /// Undefined instruction (perhaps from a GDB software breakpoint).
    UndefinedInstruction,
    /// Breakpoint (`bkpt` instruction).
    Breakpoint,
    /// The AArch64 backend hit an instruction it asked the host to interpret.
    /// Only the experimental ARM64 path produces this; the 32-bit path aborts
    /// in this situation, as before.
    InterpreterFallback,
}

impl Cpu {
    /// The register number of the stack pointer.
    pub const SP: usize = 13;
    /// The register number of the link register.
    #[allow(unused)]
    pub const LR: usize = 14;
    /// The register number of the program counter.
    pub const PC: usize = 15;

    /// When this bit is set in CPSR, the CPU is in Thumb mode.
    pub const CPSR_THUMB: u32 = 0x00000020;

    /// When this bit is set in CPSR, the CPU is in user mode.
    pub const CPSR_USER_MODE: u32 = 0x00000010;

    /// Construct a new CPU instance. If a mutable reference to a [Mem] instance
    /// is provided, direct memory access is enabled, and the CPU instance
    /// becomes bound to that [Mem] instance (subsequent calls must use the same
    /// one).
    #[cfg(test)]
    pub fn new(direct_memory_access: Option<&mut Mem>) -> Cpu {
        Self::new_with_fastmem(direct_memory_access, false)
    }

    pub fn new_with_fastmem(direct_memory_access: Option<&mut Mem>, fastmem: bool) -> Cpu {
        Self::new_for_parallel_use(direct_memory_access, 0, fastmem)
    }

    /// Like [Self::new], for one of several CPUs that run at the same time.
    pub fn new_for_parallel_use(
        direct_memory_access: Option<&mut Mem>,
        processor_id: usize,
        fastmem: bool,
    ) -> Cpu {
        // Null page count is in pages rather than bytes. Mem ensures it is
        // page aligned.
        let null_page_count: usize = direct_memory_access
            .as_ref()
            .map_or(0, |mem| mem.null_segment_size() / 0x1000)
            .try_into()
            .unwrap();
        // Safety: the direct memory access pointer will be retained directly by
        // the dynarmic wrapper and indirectly by cached JIT code, so we must
        // ensure we only execute the CPU while holding a &mut on the Mem object
        // to which that pointer belongs.
        let direct_memory_access_ptr = direct_memory_access
            .map_or(std::ptr::null_mut(), |mem| unsafe {
                mem.direct_memory_access_ptr()
            });
        let dynarmic_wrapper = unsafe {
            PomeHLE_DynarmicWrapper_new(
                direct_memory_access_ptr,
                null_page_count,
                processor_id,
                fastmem,
            )
        };
        Cpu {
            dynarmic_wrapper,
            direct_memory_access_ptr,
        }
    }

    pub fn regs(&self) -> &[u32; 16] {
        unsafe {
            let ptr = PomeHLE_DynarmicWrapper_regs_const(self.dynarmic_wrapper);
            &*(ptr as *const [u32; 16])
        }
    }
    pub fn regs_mut(&mut self) -> &mut [u32; 16] {
        unsafe {
            let ptr = PomeHLE_DynarmicWrapper_regs_mut(self.dynarmic_wrapper);
            &mut *(ptr as *mut [u32; 16])
        }
    }

    /// Dump the registers of the current cpu to the log output.
    /// Silently ignores panics.
    pub fn dump_regs(&self) {
        let regs = self.regs();
        Self::echo_regs(regs);
    }

    pub fn echo_regs(regs: &[u32; 16]) {
        // Silently ignore panics so it's safe to use in contexts where we
        // can't panic.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for row in 0..4 {
                use std::fmt::Write;
                let mut line = String::new();
                for col in 0..4 {
                    let reg_idx = row * 4 + col;
                    match reg_idx {
                        Self::SP => write!(&mut line, "\t SP: "),
                        Self::LR => write!(&mut line, "\t LR: "),
                        Self::PC => write!(&mut line, "\t PC: "),
                        _ if reg_idx <= 9 => write!(&mut line, "\t R{reg_idx}: "),
                        _ => write!(&mut line, "\tR{reg_idx}: "),
                    }
                    .unwrap();
                    write!(&mut line, "{:#010x}", regs[reg_idx]).unwrap();
                }
                echo!("{}", line);
            }
        }));
    }

    pub fn cpsr(&self) -> u32 {
        unsafe { PomeHLE_DynarmicWrapper_cpsr(self.dynarmic_wrapper) }
    }
    pub fn set_cpsr(&mut self, cpsr: u32) {
        unsafe { PomeHLE_DynarmicWrapper_set_cpsr(self.dynarmic_wrapper, cpsr) }
    }
    /// The VFP status and control register, e.g. for the rounding mode.
    pub fn fpscr(&self) -> u32 {
        unsafe { PomeHLE_DynarmicWrapper_fpscr(self.dynarmic_wrapper) }
    }
    pub fn set_fpscr(&mut self, fpscr: u32) {
        unsafe { PomeHLE_DynarmicWrapper_set_fpscr(self.dynarmic_wrapper, fpscr) }
    }

    /// Swap the current state of the CPU (registers etc) with the state stored
    /// in the context object.
    /// Set the value guest code gets from the TPIDRURO register.
    pub fn set_thread_id(&mut self, thread_id: u32) {
        unsafe { PomeHLE_DynarmicWrapper_set_thread_id(self.dynarmic_wrapper, thread_id) }
    }

    pub fn swap_context(&mut self, context: &mut CpuContext) {
        unsafe { PomeHLE_DynarmicWrapper_swap_context(self.dynarmic_wrapper, context) }
    }

    /// Get PC with the Thumb bit appropriately set.
    pub fn pc_with_thumb_bit(&self) -> GuestFunction {
        let pc = self.regs()[Self::PC];
        let thumb = (self.cpsr() & Self::CPSR_THUMB) == Self::CPSR_THUMB;
        GuestFunction::from_addr_and_thumb_flag(pc, thumb)
    }

    /// Set PC and the Thumb flag for executing a guest function. Note that this
    /// does not touch LR.
    pub fn branch(&mut self, new_pc: GuestFunction) {
        self.regs_mut()[Self::PC] = new_pc.addr_without_thumb_bit();
        let cpsr_without_thumb = self.cpsr() & (!Self::CPSR_THUMB);
        self.set_cpsr(cpsr_without_thumb | ((new_pc.is_thumb() as u32) * Self::CPSR_THUMB))
    }

    /// Set the PC and Thumb flag (like [Self::branch]), but also set the LR,
    /// and return the original PC and LR.
    pub fn branch_with_link(
        &mut self,
        new_pc: GuestFunction,
        new_lr: GuestFunction,
    ) -> (GuestFunction, GuestFunction) {
        let old_pc = self.pc_with_thumb_bit();
        let old_lr = GuestFunction::from_addr_with_thumb_bit(self.regs()[Self::LR]);
        self.branch(new_pc);
        self.regs_mut()[Self::LR] = new_lr.addr_with_thumb_bit();
        (old_pc, old_lr)
    }

    /// Clear dynarmic's instruction cache for some range of addresses.
    /// This is of interest to the dynamic linker, which will sometimes rewrite
    /// code.
    pub fn invalidate_cache_range(&mut self, base: VAddr, size: GuestUSize) {
        crate::parallel_jit::invalidate_cache_range(base, size);
        self.invalidate_own_cache_range(base, size);
    }

    /// Like [Self::invalidate_cache_range], without telling other CPUs.
    pub fn invalidate_own_cache_range(&mut self, base: VAddr, size: GuestUSize) {
        unsafe { PomeHLE_DynarmicWrapper_invalidate_cache_range(self.dynarmic_wrapper, base, size) }
    }

    /// Start CPU execution.
    ///
    /// If `ticks` is [Some], it is used as an abstract time limit. The value
    /// will be reduced proportionately with the amount of ticks expended.
    ///
    /// If `ticks` is [None], the CPU executes only a single instruction. This
    /// is also known as "stepping".
    ///
    /// This will return either because the CPU ran out of time, or because
    /// something else happened which requires attention from the host.
    #[must_use]
    pub fn run_or_step(&mut self, mem: &mut Mem, ticks: Option<&mut u64>) -> CpuState {
        // See ::new() for why this is done.
        if !self.direct_memory_access_ptr.is_null() {
            assert!(self.direct_memory_access_ptr == unsafe { mem.direct_memory_access_ptr() });
        }

        let res = unsafe {
            PomeHLE_DynarmicWrapper_run_or_step(
                self.dynarmic_wrapper,
                mem as *mut Mem as *mut PomeHLE_Mem,
                ticks,
            )
        };
        match res {
            -1 => CpuState::Normal,
            -2 => CpuState::Error(CpuError::MemoryError),
            -3 => CpuState::Error(CpuError::UndefinedInstruction),
            -4 => CpuState::Error(CpuError::Breakpoint),
            _ if res < -4 => panic!("Unexpected CPU execution result"),
            svc => CpuState::Svc(svc as u32),
        }
    }
}

/// MHP2G save-analysis helper: clear the capture logs. Called just before
/// the inner-encryption window so the logs contain only cipher operations.
pub fn clear_mhp2g_logs() {
    MHP2G_WLOG.lock().unwrap().clear();
    MHP2G_RLOG.lock().unwrap().clear();
    MHP2G_WLOG_C.lock().unwrap().clear();
    MHP2G_RLOG_C.lock().unwrap().clear();
    log!("[WRITEHOOK] cleared read/write logs for cipher window");
}

/// MHP2G save-analysis helper: dump the captured inner-cipher read/write
/// logs to files. Called from the save-write path after CCCrypt.
pub fn dump_mhp2g_write_log() {
    if !crate::save_research::enabled() {
        return;
    }
    let dump = |name: &str, log: &Vec<(u32, u32)>| {
        let mut out = String::new();
        for (i, (a, v)) in log.iter().enumerate() {
            out.push_str(&format!("{i} {a:x} {v:08x}\n"));
        }
        crate::save_research::write(name, out.as_bytes());
    };
    {
        let wlog = MHP2G_WLOG.lock().unwrap();
        dump("inner_cipher_writes.txt", &wlog);
        log!(
            "[WRITEHOOK] dumped {} main-buffer write entries",
            wlog.len()
        );
    }
    {
        let rlog = MHP2G_RLOG.lock().unwrap();
        dump("inner_cipher_reads.txt", &rlog);
        log!("[WRITEHOOK] dumped {} main-buffer read entries", rlog.len());
    }
    {
        let wlog = MHP2G_WLOG_C.lock().unwrap();
        dump("inner_cipher_writes_313f.txt", &wlog);
        log!("[WRITEHOOK] dumped {} 0x313f write entries", wlog.len());
    }
    {
        let rlog = MHP2G_RLOG_C.lock().unwrap();
        dump("inner_cipher_reads_313f.txt", &rlog);
        log!("[WRITEHOOK] dumped {} 0x313f read entries", rlog.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_d(ctx: &mut CpuContext, d: usize, val: u64) {
        ctx.extregs[d * 2] = val as u32;
        ctx.extregs[d * 2 + 1] = (val >> 32) as u32;
    }

    fn get_d(ctx: &CpuContext, d: usize) -> u64 {
        (ctx.extregs[d * 2] as u64) | ((ctx.extregs[d * 2 + 1] as u64) << 32)
    }

    fn run_arm_insns(insns: &[u32], ctx: &mut CpuContext) {
        let mut mem = Mem::new();
        let code_ptr = mem.alloc((insns.len() as u32 + 1) * 4);
        for (i, &word) in insns.iter().enumerate() {
            mem.write(code_ptr.cast::<u32>() + i as u32, word);
        }
        // End with SVC #0x123 to halt cleanly.
        mem.write(code_ptr.cast::<u32>() + insns.len() as u32, 0xef000123);

        let mut cpu = Cpu::new(None);
        ctx.regs[Cpu::PC] = code_ptr.to_bits();
        ctx.cpsr = Cpu::CPSR_USER_MODE;
        cpu.swap_context(ctx);

        let mut ticks = 1000u64;
        let state = cpu.run_or_step(&mut mem, Some(&mut ticks));
        assert!(
            matches!(state, CpuState::Svc(0x123)),
            "expected SVC 0x123 halt, got {state:?}"
        );
        cpu.swap_context(ctx);
        assert_eq!(
            ctx.regs[Cpu::PC],
            code_ptr.to_bits() + (insns.len() as u32 + 1) * 4
        );
    }

    #[test]
    fn fidelity_arm32_address_checks() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(4096);
        let data = mem.alloc_and_write(42_u64);
        let raw = std::ptr::from_mut(&mut mem).cast();
        for (addr, fault) in [
            (0, true),
            (data.to_bits() + 1, true),
            (u32::MAX, true),
            (data.to_bits(), false),
        ] {
            let mut error = !fault;
            // SAFETY: live Mem and writable out-parameter, as for a JIT callback.
            let stored = unsafe { PomeHLE_cpu_strex_u64(raw, addr, 7, 0, &mut error) };
            assert_eq!((stored, error), (false, fault));
        }
        assert_eq!(mem.read(data), 42);
    }

    // Apple clang -cc1as -triple {armv6,armv7,thumbv7}-apple-ios -show-encoding.
    // LDREX{B,H,D} r2[,r3], [r0] ; STREX{B,H,D} r1, r4[,r5], [r0].
    // Thumb-2 words below are packed in little-endian halfword order.
    #[derive(Debug, Clone, Copy)]
    enum Interference {
        None,
        ExternalWrite,
        ContextSwitch,
        Clear,
    }

    fn exclusive_case(
        name: &str,
        bits: u32,
        load: u32,
        store: u32,
        thumb: bool,
        event: Interference,
    ) {
        // All probes share the process-wide monitor's slot 7.
        static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = SLOT.lock().unwrap();
        const BEFORE: u64 = 0x8877_6655_4433_2211;
        const AFTER: u64 = 0xfedc_ba98_7654_3210;
        let mask = u64::MAX >> (64 - bits);
        for direct in [false, true] {
            let mut mem = Mem::new();
            let data = mem.alloc_and_write(BEFORE);
            assert_eq!(data.to_bits() & 7, 0);
            let code = mem.alloc(16).cast::<u32>();
            mem.write(code, load);
            let mut next = code + 1;
            if matches!(event, Interference::Clear) {
                mem.write(next, 0xf57f_f01f); // CLREX
                next = next + 1;
            }
            mem.write(next, store);
            mem.write(next + 1, if thumb { 0xbf00_df51 } else { 0xef00_0051 }); // SVC #81
            let mut cpu = Cpu::new_for_parallel_use(direct.then_some(&mut mem), 7, false);
            cpu.set_cpsr(Cpu::CPSR_USER_MODE | if thumb { Cpu::CPSR_THUMB } else { 0 });
            let regs = cpu.regs_mut();
            regs[Cpu::PC] = code.to_bits();
            regs[0] = data.to_bits();
            regs[1] = u32::MAX;
            regs[4] = AFTER as u32;
            regs[5] = (AFTER >> 32) as u32;

            assert_eq!(cpu.run_or_step(&mut mem, None), CpuState::Normal);
            let loaded = u64::from(cpu.regs()[2]) | (u64::from(cpu.regs()[3]) << 32);
            assert_eq!(loaded & mask, BEFORE & mask);
            let (status, expected) = match event {
                Interference::None => (0, (BEFORE & !mask) | (AFTER & mask)),
                Interference::ExternalWrite => {
                    mem.write(data, BEFORE ^ 1);
                    (1, BEFORE ^ 1)
                }
                Interference::ContextSwitch => {
                    let mut other = CpuContext::default();
                    cpu.swap_context(&mut other);
                    cpu.swap_context(&mut other);
                    (1, BEFORE)
                }
                Interference::Clear => (1, BEFORE),
            };
            let mut ticks = 128;
            let halt = cpu.run_or_step(&mut mem, Some(&mut ticks));
            let result = mem.read(data);
            println!(
                "TRACE_ARM32 case={name} direct={direct} bits={bits} thumb={thumb} \
                 event={event:?} load={loaded:016x} status={} result={result:016x} halt={halt:?}",
                cpu.regs()[1]
            );
            assert_eq!(halt, CpuState::Svc(81));
            assert_eq!((cpu.regs()[1], result), (status, expected));
        }
    }

    macro_rules! exclusive_probes {
        ($($name:ident: $bits:literal, $load:literal, $store:literal, $thumb:literal, $event:ident;)*) => {$(
            #[test]
            #[ignore = "run isolated against legacy backends that can abort on STREX"]
            fn $name() {
                exclusive_case(stringify!($name), $bits, $load, $store, $thumb, Interference::$event);
            }
        )*
        #[test]
        fn test_arm_exclusive_access() {
            $($name();)*
        }
        };
    }

    exclusive_probes! {
        fidelity_arm32_v6_word:    32, 0xe1902f9f, 0xe1801f94, false, None;
        fidelity_arm32_v6_changed: 32, 0xe1902f9f, 0xe1801f94, false, ExternalWrite;
        fidelity_arm32_v6_switch:  32, 0xe1902f9f, 0xe1801f94, false, ContextSwitch;
        fidelity_arm32_v7_clear:   32, 0xe1902f9f, 0xe1801f94, false, Clear;
        fidelity_arm32_v7_byte:     8, 0xe1d02f9f, 0xe1c01f94, false, None;
        fidelity_arm32_v7_half:    16, 0xe1f02f9f, 0xe1e01f94, false, None;
        fidelity_arm32_v7_double:  64, 0xe1b02f9f, 0xe1a01f94, false, None;
        fidelity_arm32_v7_thumb:    8, 0x2f4fe8d0, 0x4f41e8c0, true, None;
    }

    #[test]
    fn test_unimplemented_asimd_fallback() {
        // 1. vqdmlal.s16 q4, d0, d17 (0xf2908921) followed by
        //    vaddhn.i32 d0, q4, q4 (0xf2980408) — exact N.O.V.A. 3 sequence.
        let mut ctx = CpuContext::default();
        // d0 = [1000i16, -2000i16, -32768i16, 100i16]
        let d0: u64 = (1000i16 as u16 as u64)
            | (((-2000i16) as u16 as u64) << 16)
            | (((-32768i16) as u16 as u64) << 32)
            | ((100i16 as u16 as u64) << 48);
        // d17 = [3i16, 4i16, -32768i16, 200i16]
        let d17: u64 = (3i16 as u16 as u64)
            | ((4i16 as u16 as u64) << 16)
            | (((-32768i16) as u16 as u64) << 32)
            | ((200i16 as u16 as u64) << 48);
        set_d(&mut ctx, 0, d0);
        set_d(&mut ctx, 17, d17);
        // q4 = (d8, d9) = [0x0001_0000i32, 0x0002_0000i32, 10i32, -50000i32]
        set_d(
            &mut ctx,
            8,
            (0x0001_0000u32 as u64) | ((0x0002_0000u32 as u64) << 32),
        );
        set_d(
            &mut ctx,
            9,
            (10u32 as u64) | (((-50000i32) as u32 as u64) << 32),
        );

        run_arm_insns(&[0xf2908921, 0xf2980408], &mut ctx);

        // Lane 0: 0x10000 + 2*1000*3 = 0x10000 + 6000 = 0x11770
        // Lane 1: 0x20000 + 2*(-2000)*4 = 0x20000 - 16000 = 0x1c180
        // Lane 2: 10 + sat(2*(-32768)*(-32768)) = sat(10 + 0x7fffffff)
        //         = 0x7fffffff (sets FPSCR.QC)
        // Lane 3: -50000 + 2*100*200 = -10000 = 0xffffd8f0
        let d8 = get_d(&ctx, 8);
        let d9 = get_d(&ctx, 9);
        assert_eq!(d8 as u32 as i32, 0x10000 + 6000);
        assert_eq!((d8 >> 32) as u32 as i32, 0x20000 - 16000);
        assert_eq!(d9 as u32 as i32, i32::MAX);
        assert_eq!((d9 >> 32) as u32 as i32, -10000);
        assert_ne!(ctx.fpscr & (1 << 27), 0, "FPSCR.QC should be set");

        // vaddhn.i32 d0, q4, q4 => high 16 bits of (lane + lane):
        // Lane 0: (0x11770 * 2) >> 16 = 0x0002
        // Lane 1: (0x1c180 * 2) >> 16 = 0x0003
        // Lane 2: (0x7fffffff_u32.wrapping_mul(2)) >> 16 = 0xffff
        // Lane 3: (0xffffd8f0_u32.wrapping_mul(2)) >> 16 = 0xffff
        let out_d0 = get_d(&ctx, 0);
        assert_eq!(out_d0 as u16, 0x0002);
        assert_eq!((out_d0 >> 16) as u16, 0x0003);
        assert_eq!((out_d0 >> 32) as u16, 0xffff);
        assert_eq!((out_d0 >> 48) as u16, 0xffff);
    }
}
