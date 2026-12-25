/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Guest address space for the experimental ARM64 path.
//!
//! This is intentionally a separate type from [`crate::mem::Mem`]: the 32-bit
//! address space, its allocator and its fast-memory pointer table assume
//! `u32` guest addresses throughout. Reusing that type and widening one field
//! would let high addresses silently truncate, which is exactly what the
//! ARM64 work must rule out.
//!
//! The initial implementation is a sparse page map. It is enough to prove
//! that addresses above 4 GiB survive loading and execution; a later layer can
//! replace it with the region/allocator model once the ARM64 loader needs it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicPtr, Ordering};

pub const PAGE_BITS: u32 = 12;
pub const PAGE_SIZE: usize = 1 << PAGE_BITS;
pub const PAGE_MASK: u64 = PAGE_SIZE as u64 - 1;

/// The first 4 KiB is a null guard, mirroring the 32-bit guest's null segment.
pub const NULL_GUARD_SIZE: u64 = PAGE_SIZE as u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mem64Error {
    /// Address is not backed by any mapped page.
    Unmapped(u64),
    /// Mapping overlaps an existing page.
    Overlap(u64),
    /// Mapping starts inside the null guard.
    NullGuard(u64),
}

impl std::fmt::Display for Mem64Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mem64Error::Unmapped(addr) => write!(f, "unmapped guest64 address {addr:#x}"),
            Mem64Error::Overlap(addr) => write!(f, "guest64 mapping overlaps at {addr:#x}"),
            Mem64Error::NullGuard(addr) => write!(f, "guest64 mapping inside null guard {addr:#x}"),
        }
    }
}

type Page = Box<[u8; PAGE_SIZE]>;

/// A two-level radix table for the low 64 GiB (2^24 pages); the ARM64 guest's
/// stack, heap and images all live below that. Addresses above it fall back to
/// a hash map. The radix lookup avoids hashing on every guest load/store, which
/// dominated profiles in games that touch large arrays every frame.
pub struct Mem64 {
    l1: Box<[Option<Box<[Option<Box<[Option<Page>; 256]>>; 256]>>; 256]>,
    high: HashMap<u64, Page>,
    highest_page: Option<u64>,
    page_count: usize,
    /// Optional flat page table shared with dynarmic's A64 backend. Entries are
    /// direct host pointers to the page (4 KiB) at the same guest page index,
    /// so the JIT can load/store without calling back into Rust. Allocated
    /// zeroed and updated when pages are mapped; 64 GiB of guest space maps to
    /// 2^24 entries (128 MiB of virtual address space, lazily committed).
    page_table: Option<Box<[AtomicPtr<u8>]>>,
    /// When true, guest addresses are mapped 1:1 into the host process's real
    /// virtual address space via `mmap` so AArch64 guest code can execute
    /// natively on host CPU cores without Dynarmic translation.
    native: bool,
    native_regions: Vec<(u64, usize)>,
}

impl Drop for Mem64 {
    fn drop(&mut self) {
        for &(base, len) in &self.native_regions {
            unsafe {
                libc::munmap(base as *mut libc::c_void, len);
            }
        }
    }
}

impl Mem64 {
    pub fn new() -> Self {
        Self {
            l1: Box::new(std::array::from_fn(|_| None)),
            high: HashMap::new(),
            highest_page: None,
            page_count: 0,
            page_table: None,
            native: false,
            native_regions: Vec::new(),
        }
    }

    /// Create a 1:1 host `mmap`-backed guest address space for native AArch64
    /// execution. All mapped guest virtual addresses are valid host pointers.
    pub fn new_native() -> Self {
        Self {
            l1: Box::new(std::array::from_fn(|_| None)),
            high: HashMap::new(),
            highest_page: None,
            page_count: 0,
            page_table: None,
            native: true,
            native_regions: Vec::new(),
        }
    }

    pub fn is_native(&self) -> bool {
        self.native
    }

    /// Create a memory with a 2^24-entry page table for the A64 JIT's inline
    /// page-table fast path. `PAGE_TABLE_ADDRESS_BITS` in lib64.cpp must match
    /// the 36-bit guest address space this covers.
    pub fn new_with_page_table() -> Self {
        let count = 1usize << 24;
        let layout = std::alloc::Layout::array::<AtomicPtr<u8>>(count).unwrap();
        let raw = unsafe { std::alloc::alloc_zeroed(layout) as *mut AtomicPtr<u8> };
        if raw.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        let table = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(raw, count)) };
        Self {
            l1: Box::new(std::array::from_fn(|_| None)),
            high: HashMap::new(),
            highest_page: None,
            page_count: 0,
            page_table: Some(table),
            native: false,
            native_regions: Vec::new(),
        }
    }

    fn native_contains(&self, addr: u64, len: usize) -> bool {
        if len == 0 {
            return true;
        }
        if addr < PAGE_SIZE as u64 {
            return false;
        }
        let Some(end) = addr.checked_add(len as u64) else {
            return false;
        };
        // Native AArch64 guest threads execute directly on their host OS
        // thread stacks, so guest code legitimately passes host-stack pointers
        // (e.g. `&out` to `posix_memalign`, `stat`, `snprintf`, `pthread_*`).
        let stack_probe = (&addr as *const u64) as u64;
        if addr >= stack_probe.saturating_sub(0x4_0000)
            && end <= stack_probe.saturating_add(0x80_0000)
        {
            return true;
        }
        let mut cursor = addr;
        while cursor < end {
            if let Some(&(_, rlen)) = self
                .native_regions
                .iter()
                .find(|&&(base, rlen)| cursor >= base && cursor < base + rlen as u64)
            {
                let region_end = self
                    .native_regions
                    .iter()
                    .filter(|&&(base, len)| cursor >= base && cursor < base + len as u64)
                    .map(|&(base, len)| base + len as u64)
                    .max()
                    .unwrap_or(cursor + rlen as u64);
                cursor = region_end;
            } else {
                return false;
            }
        }
        true
    }

    fn native_map_range(&mut self, base: u64, size: u64) -> Result<(), Mem64Error> {
        let host_page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let aligned_base = base & !(host_page - 1);
        let end = base.checked_add(size).ok_or(Mem64Error::Overlap(base))?;
        let aligned_end = (end + host_page - 1) & !(host_page - 1);
        // Only mmap host-page spans that are not already covered by an existing
        // native region so MAP_FIXED never zeroes previously written data on a
        // shared 16 KiB host page.
        let mut cursor = aligned_base;
        while cursor < aligned_end {
            if let Some(cover_end) = self
                .native_regions
                .iter()
                .filter(|&&(rb, rl)| cursor >= rb && cursor < rb + rl as u64)
                .map(|&(rb, rl)| rb + rl as u64)
                .max()
            {
                cursor = cover_end;
                continue;
            }
            let next_existing = self
                .native_regions
                .iter()
                .filter(|&&(rb, _)| rb > cursor && rb < aligned_end)
                .map(|&(rb, _)| rb)
                .min()
                .unwrap_or(aligned_end);
            let span_len = (next_existing - cursor) as usize;
            let ptr = unsafe {
                libc::mmap(
                    cursor as *mut libc::c_void,
                    span_len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
                    -1,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED || ptr as u64 != cursor {
                return Err(Mem64Error::Overlap(cursor));
            }
            self.native_regions.push((cursor, span_len));
            self.page_count += span_len / PAGE_SIZE;
            cursor = next_existing;
        }
        // Keep `native_regions` sorted and coalesced so `native_contains`
        // stays O(1) (~10 intervals instead of thousands of heap chunks).
        self.native_regions.sort_unstable_by_key(|&(b, _)| b);
        let mut write_idx = 0usize;
        for read_idx in 0..self.native_regions.len() {
            let (b, l) = self.native_regions[read_idx];
            if write_idx > 0 {
                let (pb, pl) = self.native_regions[write_idx - 1];
                if pb + pl as u64 >= b {
                    let new_end = (pb + pl as u64).max(b + l as u64);
                    self.native_regions[write_idx - 1].1 = (new_end - pb) as usize;
                    continue;
                }
            }
            self.native_regions[write_idx] = (b, l);
            write_idx += 1;
        }
        self.native_regions.truncate(write_idx);
        let last_page = (aligned_end - 1) & !PAGE_MASK;
        self.highest_page = Some(self.highest_page.map_or(last_page, |h| h.max(last_page)));
        Ok(())
    }

    /// Mark a native-mapped region writable (`PROT_READ | PROT_WRITE`).
    pub fn make_writable(&mut self, base: u64, size: u64) -> Result<(), String> {
        if !self.native || size == 0 {
            return Ok(());
        }
        let host_page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let aligned_base = base & !(host_page - 1);
        let aligned_end = (base + size + host_page - 1) & !(host_page - 1);
        let aligned_len = (aligned_end - aligned_base) as usize;
        let rc = unsafe {
            libc::mprotect(
                aligned_base as *mut libc::c_void,
                aligned_len,
                libc::PROT_READ | libc::PROT_WRITE,
            )
        };
        if rc != 0 {
            return Err(format!(
                "mprotect({aligned_base:#x}, {aligned_len:#x}, RW) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    /// Mark a native-mapped code region executable (`PROT_READ | PROT_EXEC`,
    /// strict W^X compliant on both macOS and Android) and flush the host
    /// instruction cache.
    pub fn make_executable(&mut self, base: u64, size: u64) -> Result<(), String> {
        if !self.native || size == 0 {
            return Ok(());
        }
        let host_page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let aligned_base = base & !(host_page - 1);
        let aligned_end = (base + size + host_page - 1) & !(host_page - 1);
        let aligned_len = (aligned_end - aligned_base) as usize;
        let rc = unsafe {
            libc::mprotect(
                aligned_base as *mut libc::c_void,
                aligned_len,
                libc::PROT_READ | libc::PROT_EXEC,
            )
        };
        if rc != 0 {
            return Err(format!(
                "mprotect({aligned_base:#x}, {aligned_len:#x}, RX) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        crate::arm64_native::flush_icache(aligned_base as *const u8, aligned_len);
        Ok(())
    }

    /// Raw pointer to the flat page table, or null if this memory was created
    /// without one. Layout matches dynarmic's `void** page_table`.
    pub fn page_table_ptr(&self) -> *mut *mut u8 {
        match &self.page_table {
            Some(table) => table.as_ptr() as *mut *mut u8,
            None => std::ptr::null_mut(),
        }
    }

    fn lookup(&self, page_base: u64) -> Option<&Page> {
        let page = page_base >> PAGE_BITS;
        if page >> 24 == 0 {
            let l2 = self.l1[((page >> 16) & 0xff) as usize].as_ref()?;
            let l3 = l2[((page >> 8) & 0xff) as usize].as_ref()?;
            l3[(page & 0xff) as usize].as_ref()
        } else {
            self.high.get(&page_base)
        }
    }

    fn lookup_mut(&mut self, page_base: u64) -> Option<&mut Page> {
        let page = page_base >> PAGE_BITS;
        if page >> 24 == 0 {
            let l2 = self.l1[((page >> 16) & 0xff) as usize].as_mut()?;
            let l3 = l2[((page >> 8) & 0xff) as usize].as_mut()?;
            l3[(page & 0xff) as usize].as_mut()
        } else {
            self.high.get_mut(&page_base)
        }
    }

    fn contains_page(&self, page_base: u64) -> bool {
        self.lookup(page_base).is_some()
    }

    /// Insert a fresh page; returns false if one already exists there.
    /// Number of 4 KiB guest pages currently mapped (mostly native-heap
    /// backed boxes); used by profiling to detect guest memory leaks.
    pub fn mapped_pages(&self) -> usize {
        self.page_count
    }

    fn insert_page(&mut self, page_base: u64, page: Page) -> bool {
        let p = page_base >> PAGE_BITS;
        let inserted = if p >> 24 == 0 {
            let l2 = self.l1[((p >> 16) & 0xff) as usize]
                .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
            let l3 = l2[((p >> 8) & 0xff) as usize]
                .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
            let slot = &mut l3[(p & 0xff) as usize];
            if slot.is_some() {
                false
            } else {
                *slot = Some(page);
                true
            }
        } else {
            self.high.insert(page_base, page).is_none()
        };
        if inserted {
            self.page_count += 1;
            self.highest_page = Some(self.highest_page.map_or(page_base, |h| h.max(page_base)));
            let page_index = (page_base >> PAGE_BITS) as usize;
            if let Some(table) = &self.page_table {
                if page_index < table.len() {
                    let ptr = self
                        .lookup(page_base)
                        .map(|page| page.as_ptr() as *mut u8)
                        .unwrap_or(std::ptr::null_mut());
                    table[page_index].store(ptr, Ordering::Release);
                }
            }
        }
        inserted
    }

    /// Map `data` at `base`, allocating zero-filled pages. The base need not be
    /// page-aligned; it is rounded down and the data is placed at the exact
    /// address so misaligned segments behave like real mappings.
    pub fn map(&mut self, base: u64, data: &[u8]) -> Result<(), Mem64Error> {
        self.map_zeroed_range(base, data.len() as u64)?;
        self.write_bytes(base, data)
            .expect("pages were just mapped");
        Ok(())
    }

    /// Map a zero-filled range.
    pub fn map_zeroed_range(&mut self, base: u64, size: u64) -> Result<(), Mem64Error> {
        if size == 0 {
            return Ok(());
        }
        let end = base.checked_add(size).ok_or(Mem64Error::Overlap(base))?;
        if base < NULL_GUARD_SIZE {
            return Err(Mem64Error::NullGuard(base));
        }
        if self.native {
            return self.native_map_range(base, size);
        }
        let first_page = base & !PAGE_MASK;
        let last_page = (end - 1) & !PAGE_MASK;
        let mut page = first_page;
        loop {
            if self.contains_page(page) {
                return Err(Mem64Error::Overlap(page));
            }
            page = page
                .checked_add(PAGE_SIZE as u64)
                .ok_or(Mem64Error::Overlap(page))?;
            if page > last_page {
                break;
            }
        }
        let mut page = first_page;
        loop {
            self.insert_page(page, Box::new([0u8; PAGE_SIZE]));
            page = page
                .checked_add(PAGE_SIZE as u64)
                .ok_or(Mem64Error::Overlap(page))?;
            if page > last_page {
                break;
            }
        }
        Ok(())
    }

    /// Map any pages in `[base, base + size)` that are not already mapped.
    /// Used by the bump heap, whose allocations can share a page at the
    /// boundary with the previous block.
    pub fn map_zeroed_missing(&mut self, base: u64, size: u64) -> Result<(), Mem64Error> {
        if size == 0 {
            return Ok(());
        }
        let end = base.checked_add(size).ok_or(Mem64Error::Overlap(base))?;
        if base < NULL_GUARD_SIZE {
            return Err(Mem64Error::NullGuard(base));
        }
        if self.native {
            return self.native_map_range(base, size);
        }
        let last_page = (end - 1) & !PAGE_MASK;
        let mut page = base & !PAGE_MASK;
        loop {
            if !self.contains_page(page) {
                self.insert_page(page, Box::new([0u8; PAGE_SIZE]));
            }
            if page == last_page {
                break;
            }
            page = page
                .checked_add(PAGE_SIZE as u64)
                .ok_or(Mem64Error::Overlap(page))?;
        }
        Ok(())
    }

    pub fn is_mapped(&self, addr: u64) -> bool {
        if self.native {
            return self.native_contains(addr, 1);
        }
        self.contains_page(addr & !PAGE_MASK)
    }

    /// The bytes from `addr` to the end of the page containing it. Used by
    /// the hot string/byte-scan HLE paths to avoid a tree lookup per byte.
    pub fn page_tail(&self, addr: u64) -> Option<&[u8]> {
        if self.native {
            let stack_probe = (&addr as *const u64) as u64;
            if addr >= stack_probe.saturating_sub(0x4_0000)
                && addr < stack_probe.saturating_add(0x80_0000)
            {
                let rem = (stack_probe.saturating_add(0x80_0000) - addr).min(4096) as usize;
                return Some(unsafe { std::slice::from_raw_parts(addr as *const u8, rem) });
            }
            let &(base, len) = self
                .native_regions
                .iter()
                .find(|&&(b, l)| addr >= b && addr < b + l as u64)?;
            let rem = (base + len as u64 - addr) as usize;
            return Some(unsafe { std::slice::from_raw_parts(addr as *const u8, rem) });
        }
        let page_base = addr & !PAGE_MASK;
        let page_offset = (addr & PAGE_MASK) as usize;
        self.lookup(page_base).map(|page| &page[page_offset..])
    }

    pub fn read_u8(&self, addr: u64) -> Option<u8> {
        if self.native {
            if !self.native_contains(addr, 1) {
                return None;
            }
            return Some(unsafe { *(addr as *const u8) });
        }
        let page = self.lookup(addr & !PAGE_MASK)?;
        Some(page[(addr & PAGE_MASK) as usize])
    }

    pub fn write_u8(&mut self, addr: u64, value: u8) -> Option<()> {
        if self.native {
            return self.write_bytes(addr, &[value]);
        }
        let page = self.lookup_mut(addr & !PAGE_MASK)?;
        page[(addr & PAGE_MASK) as usize] = value;
        Some(())
    }

    pub fn read_bytes(&self, addr: u64, len: usize) -> Option<Vec<u8>> {
        let mut out = vec![0u8; len];
        self.read_into(addr, &mut out)?;
        Some(out)
    }

    /// Copy `len` bytes out of guest memory. Each guest page is looked up once
    /// instead of once per byte: the ARM64 interpreter executes every load and
    /// store through this map, so per-byte tree lookups made normal emulation
    /// orders of magnitude slower than the JIT itself.
    pub fn read_into(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        if self.native {
            if !self.native_contains(addr, out.len()) {
                return None;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, out.as_mut_ptr(), out.len());
            }
            return Some(());
        }
        let mut cursor = addr;
        let mut offset = 0usize;
        while offset < out.len() {
            let page_base = cursor & !PAGE_MASK;
            let page_offset = (cursor & PAGE_MASK) as usize;
            let take = (PAGE_SIZE - page_offset).min(out.len() - offset);
            let page = self.lookup(page_base)?;
            out[offset..offset + take].copy_from_slice(&page[page_offset..page_offset + take]);
            offset += take;
            cursor = cursor.wrapping_add(take as u64);
        }
        Some(())
    }

    pub fn write_bytes(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        if self.native {
            if !self.native_contains(addr, data.len()) {
                return None;
            }
            let in_exec_arena =
                addr < 0x5_0002_4000 && addr.saturating_add(data.len() as u64) > 0x5_0000_0000;
            if in_exec_arena {
                let _ = self.make_writable(addr, data.len() as u64);
            }
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), addr as *mut u8, data.len());
            }
            if in_exec_arena {
                let _ = self.make_executable(addr, data.len() as u64);
            }
            return Some(());
        }
        let mut cursor = addr;
        let mut offset = 0usize;
        while offset < data.len() {
            let page_base = cursor & !PAGE_MASK;
            let page_offset = (cursor & PAGE_MASK) as usize;
            let take = (PAGE_SIZE - page_offset).min(data.len() - offset);
            let page = self.lookup_mut(page_base)?;
            page[page_offset..page_offset + take].copy_from_slice(&data[offset..offset + take]);
            offset += take;
            cursor = cursor.wrapping_add(take as u64);
        }
        Some(())
    }

    /// Copy guest memory with memmove semantics without allocating a host
    /// buffer sized to the transfer. Used by the hot `_memcpy`/`_memmove`
    /// HLE paths.
    pub fn copy_bytes(&mut self, dst: u64, src: u64, len: u64) -> Option<()> {
        if len == 0 || dst == src {
            return Some(());
        }
        if self.native {
            let n = len as usize;
            if !self.native_contains(src, n) || !self.native_contains(dst, n) {
                return None;
            }
            unsafe {
                std::ptr::copy(src as *const u8, dst as *mut u8, n);
            }
            return Some(());
        }
        let mut buf = [0u8; 4096];
        if dst > src && dst < src.saturating_add(len) {
            let mut remaining = len;
            while remaining > 0 {
                let take = remaining.min(buf.len() as u64) as usize;
                remaining -= take as u64;
                let slice = &mut buf[..take];
                self.read_into(src + remaining, slice)?;
                self.write_bytes(dst + remaining, slice)?;
            }
        } else {
            let mut done = 0u64;
            while done < len {
                let take = (len - done).min(buf.len() as u64) as usize;
                let slice = &mut buf[..take];
                self.read_into(src + done, slice)?;
                self.write_bytes(dst + done, slice)?;
                done += take as u64;
            }
        }
        Some(())
    }

    /// Repeat `pattern` over a guest range, page-wise. Used by the HLE
    /// memset/bzero implementations.
    pub fn fill_pattern(&mut self, addr: u64, pattern: &[u8], len: u64) -> Option<()> {
        if pattern.is_empty() {
            return Some(());
        }
        if self.native {
            let n = len as usize;
            if !self.native_contains(addr, n) {
                return None;
            }
            let target = unsafe { std::slice::from_raw_parts_mut(addr as *mut u8, n) };
            if pattern.len() == 1 {
                target.fill(pattern[0]);
            } else {
                for (i, b) in target.iter_mut().enumerate() {
                    *b = pattern[i % pattern.len()];
                }
            }
            return Some(());
        }
        let mut cursor = addr;
        let mut remaining = len;
        while remaining > 0 {
            let page_base = cursor & !PAGE_MASK;
            let page_offset = (cursor & PAGE_MASK) as usize;
            let take = ((PAGE_SIZE - page_offset) as u64).min(remaining) as usize;
            let page = self.lookup_mut(page_base)?;
            let target = &mut page[page_offset..page_offset + take];
            if pattern.len() == 1 {
                target.fill(pattern[0]);
            } else {
                for i in 0..take {
                    target[i] = pattern[i % pattern.len()];
                }
            }
            remaining -= take as u64;
            cursor = cursor.wrapping_add(take as u64);
        }
        Some(())
    }

    fn read_fixed<const N: usize>(&self, addr: u64) -> Option<[u8; N]> {
        if self.native {
            if !self.native_contains(addr, N) {
                return None;
            }
            let mut bytes = [0u8; N];
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, bytes.as_mut_ptr(), N);
            }
            return Some(bytes);
        }
        let page_base = addr & !PAGE_MASK;
        let page_offset = (addr & PAGE_MASK) as usize;
        if page_offset + N <= PAGE_SIZE {
            let page = self.lookup(page_base)?;
            let mut bytes = [0u8; N];
            bytes.copy_from_slice(&page[page_offset..page_offset + N]);
            Some(bytes)
        } else {
            let mut bytes = [0u8; N];
            self.read_into(addr, &mut bytes)?;
            Some(bytes)
        }
    }

    fn write_fixed<const N: usize>(&mut self, addr: u64, bytes: [u8; N]) -> Option<()> {
        if self.native {
            if !self.native_contains(addr, N) {
                return None;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, N);
            }
            return Some(());
        }
        let page_base = addr & !PAGE_MASK;
        let page_offset = (addr & PAGE_MASK) as usize;
        if page_offset + N <= PAGE_SIZE {
            let page = self.lookup_mut(page_base)?;
            page[page_offset..page_offset + N].copy_from_slice(&bytes);
            Some(())
        } else {
            self.write_bytes(addr, &bytes)
        }
    }

    pub fn read_u16(&self, addr: u64) -> Option<u16> {
        self.read_fixed::<2>(addr).map(u16::from_le_bytes)
    }

    pub fn read_u32(&self, addr: u64) -> Option<u32> {
        self.read_fixed::<4>(addr).map(u32::from_le_bytes)
    }

    pub fn read_u64(&self, addr: u64) -> Option<u64> {
        self.read_fixed::<8>(addr).map(u64::from_le_bytes)
    }

    pub fn write_u16(&mut self, addr: u64, value: u16) -> Option<()> {
        self.write_fixed(addr, value.to_le_bytes())
    }

    pub fn write_u32(&mut self, addr: u64, value: u32) -> Option<()> {
        self.write_fixed(addr, value.to_le_bytes())
    }

    pub fn write_u64(&mut self, addr: u64, value: u64) -> Option<()> {
        self.write_fixed(addr, value.to_le_bytes())
    }

    /// Highest mapped address, for diagnostics.
    pub fn highest_mapped_address(&self) -> Option<u64> {
        self.highest_page.map(|page| page + PAGE_MASK)
    }
}

impl Default for Mem64 {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_above_four_gib_are_not_truncated() {
        let mut mem = Mem64::new();
        let base = 0x1_2345_6789u64;
        mem.map_zeroed_range(base, PAGE_SIZE as u64).unwrap();
        mem.write_u8(base + 3, 0xab).unwrap();
        assert_eq!(mem.read_u8(base + 3), Some(0xab));
        assert_eq!(mem.read_u8(base & 0xffff_ffff), None);
        // The mapping starts unaligned, so it spans two pages.
        let last_byte = base + PAGE_SIZE as u64 - 1;
        assert_eq!(
            mem.highest_mapped_address(),
            Some((last_byte & !PAGE_MASK) + PAGE_MASK)
        );
    }

    #[test]
    fn unaligned_segment_mapping_keeps_exact_bytes() {
        let mut mem = Mem64::new();
        let base = 0x1_0000_0002u64;
        mem.map(base, &[1, 2, 3, 4]).unwrap();
        assert_eq!(mem.read_bytes(base, 4), Some(vec![1, 2, 3, 4]));
        assert_eq!(mem.read_u8(base - 1), Some(0));
    }

    #[test]
    fn null_guard_and_overlap_are_rejected() {
        let mut mem = Mem64::new();
        assert_eq!(mem.map_zeroed_range(0, 1), Err(Mem64Error::NullGuard(0)));
        mem.map_zeroed_range(0x8000_0000, 1).unwrap();
        assert_eq!(
            mem.map_zeroed_range(0x8000_0001, 1),
            Err(Mem64Error::Overlap(0x8000_0000))
        );
    }

    #[test]
    fn native_mmap_memory_reads_writes_and_copies_directly() {
        let mut mem = Mem64::new_native();
        let base = 0x5_4000_0000u64;
        mem.map_zeroed_range(base, 0x10000).unwrap();
        assert!(mem.is_mapped(base));
        mem.write_bytes(base + 0x10, b"pomehle-native!").unwrap();
        assert_eq!(mem.read_bytes(base + 0x10, 15).unwrap(), b"pomehle-native!");
        mem.copy_bytes(base + 0x100, base + 0x10, 15).unwrap();
        assert_eq!(
            mem.read_bytes(base + 0x100, 15).unwrap(),
            b"pomehle-native!"
        );
        mem.fill_pattern(base + 0x200, &[0xde, 0xad], 8).unwrap();
        assert_eq!(
            mem.read_bytes(base + 0x200, 8).unwrap(),
            vec![0xde, 0xad, 0xde, 0xad, 0xde, 0xad, 0xde, 0xad]
        );
        assert!(mem.page_tail(base + 0x10).unwrap().starts_with(b"pomehle"));
    }
}
