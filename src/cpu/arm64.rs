/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Architectural AArch64 register state passed between native ARM64 guest code
//! and Rust HLE trampolines.
//!
//! 64-bit guest execution runs natively on AArch64 hosts (see
//! [`crate::arm64_native`]) without Dynarmic A64 JIT. This module holds only
//! the lightweight register bank used by HLE dispatchers; the 32-bit ARM
//! Dynarmic path in [`crate::cpu`] is completely separate and untouched.

/// Register numbers in the AArch64 integer register file.
pub const X0: usize = 0;
pub const X1: usize = 1;
pub const X8: usize = 8;
pub const X16: usize = 16;
pub const X17: usize = 17;
pub const X29: usize = 29;
pub const X30: usize = 30;
pub const SP_INDEX: usize = 31;
pub const LR: usize = X30;

/// The AArch64 stack pointer must stay 16-byte aligned at public interfaces.
pub const STACK_ALIGNMENT: u64 = 16;

/// Pure-Rust AArch64 register snapshot marshalled across the native HLE bridge.
#[derive(Clone, Debug, Default)]
pub struct Cpu64 {
    regs: [u64; 31],
    sp: u64,
    pc: u64,
    vectors: [[u64; 2]; 32],
    pstate: u32,
    fpcr: u32,
    fpsr: u32,
    tpidr: u64,
}

impl Cpu64 {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_tpidr(&mut self, value: u64) {
        self.tpidr = value;
    }

    pub fn tpidrro(&self) -> u64 {
        self.tpidr
    }

    pub fn pc(&self) -> u64 {
        self.pc
    }

    pub fn set_pc(&mut self, pc: u64) {
        self.pc = pc;
    }

    pub fn sp(&self) -> u64 {
        self.sp
    }

    pub fn set_sp(&mut self, sp: u64) {
        self.sp = sp;
    }

    pub fn reg(&self, index: usize) -> u64 {
        assert!(index < 31, "x{index} is not a general-purpose register");
        self.regs[index]
    }

    pub fn set_reg(&mut self, index: usize, value: u64) {
        assert!(index < 31, "x{index} is not a general-purpose register");
        self.regs[index] = value;
    }

    pub fn regs(&self) -> [u64; 31] {
        self.regs
    }

    pub fn set_regs(&mut self, regs: &[u64; 31]) {
        self.regs = *regs;
    }

    /// Read a 128-bit SIMD/FP register (`v0`..`v31`).
    pub fn vector_reg(&self, index: usize) -> [u64; 2] {
        assert!(index < 32);
        self.vectors[index]
    }

    pub fn set_vector_reg(&mut self, index: usize, value: [u64; 2]) {
        assert!(index < 32);
        self.vectors[index] = value;
    }

    pub fn pstate(&self) -> u32 {
        self.pstate
    }

    pub fn set_pstate(&mut self, pstate: u32) {
        self.pstate = pstate;
    }

    pub fn fpcr(&self) -> u32 {
        self.fpcr
    }

    pub fn set_fpcr(&mut self, fpcr: u32) {
        self.fpcr = fpcr;
    }

    pub fn fpsr(&self) -> u32 {
        self.fpsr
    }

    pub fn set_fpsr(&mut self, fpsr: u32) {
        self.fpsr = fpsr;
    }

    pub fn invalidate_cache_range(&mut self, start: u64, size: u64) {
        if start != 0 && size != 0 {
            crate::arm64_native::flush_icache(start as *const u8, size as usize);
        }
    }
}

pub fn last_memory_fault() -> Option<(u64, &'static str)> {
    None
}

pub fn executed_ticks() -> u64 {
    0
}

pub fn clear_memory_fault() {}
