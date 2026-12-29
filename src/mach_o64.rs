/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Minimal ARM64 Mach-O image loader for the experimental path.
//!
//! Scope of this first slice:
//! - select the ARM64 slice of a FAT binary (or accept a thin ARM64 image),
//! - validate `LC_SEGMENT_64` file ranges before touching guest memory,
//! - map segments into a 64-bit address space, zero-filling the virtual tail,
//! - resolve the entry point from `LC_MAIN` (falling back to `LC_UNIXTHREAD`),
//! - record linked dylib names for later dyld work.
//!
//! It deliberately does **not** implement binding, rebasing or symbol
//! resolution yet. Those live in the dyld layer and need their own tests; a
//! self-contained image with no external references is enough to prove the
//! loader and CPU path.

use crate::arch::GuestArch;
use crate::mach_o::{select_fat_slice_for_arch, validate_segment_ranges64};
use crate::mem64::Mem64;
use mach_object::{LoadCommand, MachCommand, OFile, ThreadState};
use std::io::Cursor;

/// Refuse to allocate absurd virtual sizes. Real iOS 11 apps have segments in
/// the tens of megabytes; this catches malformed or deliberately huge images
/// instead of exhausting host memory page by page.
const MAX_SEGMENT_VMSIZE: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment64Info {
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub initprot: u32,
}

/// Raw `LC_DYLD_INFO_ONLY` offsets, kept so the dyld layer can interpret the
/// opcode streams without re-parsing the file.
#[derive(Debug, Clone, Copy, Default)]
pub struct DyldInfo64 {
    pub rebase_off: u32,
    pub rebase_size: u32,
    pub bind_off: u32,
    pub bind_size: u32,
    pub weak_bind_off: u32,
    pub weak_bind_size: u32,
    pub lazy_bind_off: u32,
    pub lazy_bind_size: u32,
    pub export_off: u32,
    pub export_size: u32,
}

/// Raw `LC_DYLD_CHAINED_FIXUPS` payload location in the image file.
#[derive(Debug, Clone, Copy, Default)]
pub struct DyldChainedFixups64 {
    pub data_off: u32,
    pub data_size: u32,
}

#[derive(Debug, Clone)]
pub struct Section64Info {
    pub segname: String,
    pub sectname: String,
    pub addr: u64,
    pub size: u64,
    pub offset: u32,
}

#[derive(Debug, Clone)]
pub struct LoadedImage64 {
    pub name: String,
    /// Mach header filetype (`MH_EXECUTE`, `MH_DYLIB`, ...).
    pub filetype: u32,
    /// Address of the `__TEXT` segment after sliding.
    pub base_address: u64,
    pub entry_point: u64,
    pub stack_size: u64,
    /// Initial stack pointer, only present for `LC_UNIXTHREAD` images.
    pub initial_sp: Option<u64>,
    /// Segments in load-command order, including `__PAGEZERO`. Bind/rebase
    /// opcodes index this array, so the filtered `segments` list must not be
    /// used for that.
    pub all_segments: Vec<Segment64Info>,
    /// Segments that were actually mapped (excludes `__PAGEZERO`).
    pub segments: Vec<Segment64Info>,
    pub dylibs: Vec<String>,
    /// Section table with final (slid) addresses, used to locate ObjC metadata.
    pub sections: Vec<Section64Info>,
    pub dyld_info: Option<DyldInfo64>,
    /// `LC_DYLD_CHAINED_FIXUPS` payload location, when present.
    pub chained_fixups: Option<DyldChainedFixups64>,
}

impl LoadedImage64 {
    /// Read the initializer table after rebasing and binding the image.
    /// Pointer entries are already slid. Offset entries are header-relative.
    pub fn module_initializers(&self, mem: &Mem64, slide: u64) -> Result<Vec<u64>, String> {
        let mut functions = Vec::new();
        for section in &self.sections {
            let width = match section.sectname.as_str() {
                "__mod_init_func" => 8,
                "__init_offsets" => 4,
                _ => continue,
            };
            if section.size % width != 0 {
                return Err(format!(
                    "{}: malformed {} size {:#x}",
                    self.name, section.sectname, section.size
                ));
            }
            for index in 0..section.size / width {
                let invalid =
                    || format!("{}: invalid {} entry {index}", self.name, section.sectname);
                let addr = section
                    .addr
                    .checked_add(index * width)
                    .ok_or_else(invalid)?;
                let function = if width == 8 {
                    mem.read_u64(addr).ok_or_else(invalid)?
                } else {
                    let offset = mem.read_u32(addr).ok_or_else(invalid)?;
                    if offset == 0 {
                        continue;
                    }
                    self.base_address
                        .checked_add(u64::from(offset))
                        .ok_or_else(invalid)?
                };
                if function == 0 {
                    continue;
                }
                let executable = self.segments.iter().any(|segment| {
                    segment.initprot & 4 != 0
                        && segment
                            .vmaddr
                            .checked_add(slide)
                            .and_then(|start| function.checked_sub(start))
                            .is_some_and(|offset| offset < segment.vmsize)
                });
                if function % 4 != 0 || !executable {
                    return Err(format!(
                        "{}: initializer {function:#x} outside executable code",
                        invalid()
                    ));
                }
                functions.push(function);
            }
        }
        Ok(functions)
    }
}

/// Load an ARM64 Mach-O (thin or FAT) into `mem`.
pub fn load_arm64_image(
    bytes: &[u8],
    mem: &mut Mem64,
    slide: u64,
    name: &str,
) -> Result<LoadedImage64, String> {
    let slice = select_fat_slice_for_arch(bytes, GuestArch::Arm64)
        .map_err(|e| e.to_string())?
        .unwrap_or(bytes);

    let file = OFile::parse(&mut Cursor::new(slice))
        .map_err(|_| "Could not parse ARM64 Mach-O file".to_string())?;
    let (header, commands) = match file {
        OFile::MachFile { header, commands } => (header, commands),
        _ => return Err("ARM64 image is not an executable Mach-O file".into()),
    };

    if header.cputype != GuestArch::Arm64.macho_cputype() {
        return Err(format!(
            "Not an ARM64 Mach-O (cputype {:#x})",
            header.cputype
        ));
    }
    if !header.is_64bit() || header.is_bigend() {
        return Err("ARM64 image must be little-endian and 64-bit".into());
    }
    validate_segment_ranges64(&commands, slice.len()).map_err(|e| e.to_string())?;

    let mut segments = Vec::new();
    let mut all_segments = Vec::new();
    let mut dylibs = Vec::new();
    let mut sections = Vec::new();
    let mut dyld_info = None;
    let mut chained_fixups = None;
    let mut entryoff = None;
    let mut stack_size = 0u64;
    let mut thread_pc = None;
    let mut thread_sp = None;
    let mut text_vmaddr = None;

    for MachCommand(command, _size) in &commands {
        match command {
            LoadCommand::Segment64 {
                segname,
                vmaddr,
                vmsize,
                fileoff,
                filesize,
                initprot,
                sections: section_list,
                ..
            } => {
                let info = Segment64Info {
                    name: segname.clone(),
                    vmaddr: *vmaddr as u64,
                    vmsize: *vmsize as u64,
                    fileoff: *fileoff as u64,
                    filesize: *filesize as u64,
                    initprot: *initprot as u32,
                };
                for section in section_list {
                    sections.push(Section64Info {
                        segname: section.segname.clone(),
                        sectname: section.sectname.clone(),
                        addr: section.addr as u64 + slide,
                        size: section.size as u64,
                        offset: section.offset,
                    });
                }
                all_segments.push(info.clone());
                // __PAGEZERO covers the 32-bit-style low 4 GiB guard. Mapping
                // it would allocate the whole range for nothing.
                if segname == "__PAGEZERO" {
                    continue;
                }
                if *vmsize as u64 > MAX_SEGMENT_VMSIZE {
                    return Err(format!(
                        "Segment {segname} is too large to map: {vmsize:#x} bytes"
                    ));
                }
                if segname == "__TEXT" {
                    text_vmaddr = Some(*vmaddr as u64);
                }
                segments.push(info);
            }
            LoadCommand::EntryPoint {
                entryoff: off,
                stacksize,
            } => {
                entryoff = Some(*off);
                stack_size = *stacksize;
            }
            LoadCommand::DyldInfo {
                rebase_off,
                rebase_size,
                bind_off,
                bind_size,
                weak_bind_off,
                weak_bind_size,
                lazy_bind_off,
                lazy_bind_size,
                export_off,
                export_size,
            } => {
                dyld_info = Some(DyldInfo64 {
                    rebase_off: *rebase_off,
                    rebase_size: *rebase_size,
                    bind_off: *bind_off,
                    bind_size: *bind_size,
                    weak_bind_off: *weak_bind_off,
                    weak_bind_size: *weak_bind_size,
                    lazy_bind_off: *lazy_bind_off,
                    lazy_bind_size: *lazy_bind_size,
                    export_off: *export_off,
                    export_size: *export_size,
                });
            }
            LoadCommand::DyldChainedFixups(data) => {
                chained_fixups = Some(DyldChainedFixups64 {
                    data_off: data.off,
                    data_size: data.size,
                });
            }
            LoadCommand::UnixThread {
                state: ThreadState::Arm64 { __pc, __sp, .. },
                ..
            } => {
                thread_pc = Some(*__pc);
                thread_sp = Some(*__sp);
            }
            LoadCommand::IdDyLib(dylib)
            | LoadCommand::LoadDyLib(dylib)
            | LoadCommand::LoadWeakDyLib(dylib)
            | LoadCommand::ReexportDyLib(dylib)
            | LoadCommand::LoadUpwardDylib(dylib)
            | LoadCommand::LazyLoadDylib(dylib) => {
                dylibs.push(dylib.name.as_str().to_string());
            }
            _ => {}
        }
    }

    if segments.is_empty() {
        return Err("ARM64 image has no loadable segments".into());
    }

    // Map first, then copy file contents. Mapping is what makes high addresses
    // real: nothing here casts a guest address to u32.
    for segment in &segments {
        let addr = segment
            .vmaddr
            .checked_add(slide)
            .ok_or("Segment address overflow")?;
        mem.map_zeroed_range(addr, segment.vmsize)
            .map_err(|e| e.to_string())?;
    }
    for segment in &segments {
        if segment.filesize == 0 {
            continue;
        }
        let start = segment.fileoff as usize;
        let end = start
            .checked_add(segment.filesize as usize)
            .ok_or("Segment file range overflow")?;
        let data = slice
            .get(start..end)
            .ok_or("Segment file range outside image")?;
        let addr = segment.vmaddr + slide;
        mem.write_bytes(addr, data)
            .ok_or("Segment write fell outside mapped memory")?;
        if mem.is_native() && segment.name == "__TEXT" {
            let scan = crate::arm64_native::scan_darwin_text(data);
            let patched = if scan.mrs_tpidr_el0 > 0 || scan.mrs_tpidrro_el0 > 0 {
                crate::arm64_native::patch_darwin_tpidr_text(mem, addr, data.len())?
            } else {
                0
            };
            log!(
                "[arm64-native] mapped __TEXT {name} at {addr:#x} size={:#x} mrs_tpidr_el0={} mrs_tpidrro_el0={} patched={} raw_svc_80={}",
                segment.vmsize,
                scan.mrs_tpidr_el0,
                scan.mrs_tpidrro_el0,
                patched,
                scan.raw_svc_80
            );
            mem.make_executable(addr, segment.vmsize)?;
        }
    }

    let base_address = text_vmaddr
        .ok_or("ARM64 image has no __TEXT segment")?
        .checked_add(slide)
        .ok_or("__TEXT address overflow")?;

    let entry_point = if let Some(off) = entryoff {
        // LC_MAIN's entryoff is a file offset; translate it through __TEXT.
        let text = segments
            .iter()
            .find(|s| s.name == "__TEXT")
            .ok_or("ARM64 image has no __TEXT segment")?;
        base_address
            .checked_add(off)
            .and_then(|addr| addr.checked_sub(text.fileoff))
            .ok_or("Entry point overflow")?
    } else if let Some(pc) = thread_pc {
        pc.checked_add(slide).ok_or("Thread PC overflow")?
    } else if header.filetype == 6 || header.filetype == 8 {
        // dylib / bundle images have no LC_MAIN; their entry points are the
        // exported functions called by whoever loads the image.
        0
    } else {
        return Err("ARM64 image has no LC_MAIN or LC_UNIXTHREAD entry point".into());
    };

    if entry_point != 0 {
        // Page granularity is 4 KiB, so `is_mapped` alone would accept an entry
        // that lands in the same page as a segment but past its virtual end.
        let inside_segment = segments.iter().any(|s| {
            let start = s.vmaddr + slide;
            entry_point >= start && entry_point < start + s.vmsize
        });
        if !inside_segment {
            return Err(format!(
                "Entry point {entry_point:#x} is not inside a mapped segment"
            ));
        }
    }

    Ok(LoadedImage64 {
        name: name.to_string(),
        filetype: header.filetype,
        base_address,
        entry_point,
        stack_size,
        initial_sp: thread_sp,
        all_segments,
        segments,
        dylibs,
        sections,
        dyld_info,
        chained_fixups,
    })
}

/// Preferred (unslid) virtual address of an ARM64 image's `__TEXT` segment.
/// Callers that map a dylib/framework at an independent address use this to
/// calculate the slide before calling [`load_arm64_image`].
pub fn preferred_arm64_text_vmaddr(bytes: &[u8]) -> Result<u64, String> {
    let slice = select_fat_slice_for_arch(bytes, GuestArch::Arm64)
        .map_err(|e| e.to_string())?
        .unwrap_or(bytes);
    let file = OFile::parse(&mut Cursor::new(slice))
        .map_err(|_| "Could not parse ARM64 Mach-O file".to_string())?;
    let (header, commands) = match file {
        OFile::MachFile { header, commands } => (header, commands),
        _ => return Err("ARM64 image is not an executable Mach-O file".into()),
    };
    if header.cputype != GuestArch::Arm64.macho_cputype() {
        return Err(format!(
            "Not an ARM64 Mach-O (cputype {:#x})",
            header.cputype
        ));
    }
    for MachCommand(command, _size) in &commands {
        if let LoadCommand::Segment64 {
            segname, vmaddr, ..
        } = command
        {
            if segname == "__TEXT" {
                return Ok(*vmaddr as u64);
            }
        }
    }
    Err("ARM64 image has no __TEXT segment".into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const TEXT_VMADDR: u64 = 0x1_0000_0000;
    const CODE_OFFSET: u64 = 0x100;

    /// Build a minimal 64-bit Mach-O: one `__TEXT` segment plus `LC_MAIN`.
    pub(crate) fn minimal_arm64_image(code: &[u32]) -> Vec<u8> {
        let mut bytes = vec![0u8; CODE_OFFSET as usize];
        for word in code {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        // Pad the file to the segment's file size.
        bytes.resize(bytes.len().max(0x200), 0);
        let text_size = bytes.len() as u64;

        let mut header = Vec::new();
        // mach_header_64: magic, cputype, cpusubtype, filetype, ncmds,
        // sizeofcmds, flags, reserved
        for word in [0xfeedfacfu32, 0x0100_000c, 0, 2, 2, 96, 0, 0] {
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
        header.extend_from_slice(&text_size.to_le_bytes()); // vmsize
        header.extend_from_slice(&0u64.to_le_bytes()); // fileoff
        header.extend_from_slice(&text_size.to_le_bytes()); // filesize
        for word in [7u32, 5, 0, 0] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        // LC_MAIN
        for word in [0x8000_0028u32, 24] {
            header.extend_from_slice(&word.to_le_bytes());
        }
        header.extend_from_slice(&CODE_OFFSET.to_le_bytes()); // entryoff
        header.extend_from_slice(&0u64.to_le_bytes()); // stacksize

        bytes[..header.len()].copy_from_slice(&header);
        bytes
    }

    #[test]
    fn module_initializers_preserve_order_and_apply_slide_once() {
        let bytes = minimal_arm64_image(&[0xd65f_03c0, 0xd65f_03c0]);
        let mut mem = Mem64::new();
        let slide = 0x3_0000_0000;
        let mut image = load_arm64_image(&bytes, &mut mem, slide, "fixture").unwrap();
        let base = image.base_address;
        let table = base + 0x180;
        let section = |name: &str, addr, size| Section64Info {
            segname: "__TEXT".into(),
            sectname: name.into(),
            addr,
            size,
            offset: 0,
        };
        assert!(image.module_initializers(&mem, slide).unwrap().is_empty());
        image.sections.push(section("__mod_init_func", table, 16));
        image
            .sections
            .push(section("__init_offsets", table + 16, 4));
        let entry = base + CODE_OFFSET;
        mem.write_u64(table, entry + 4).unwrap();
        mem.write_u64(table + 8, 0).unwrap();
        mem.write_u32(table + 16, CODE_OFFSET as u32).unwrap();
        assert_eq!(
            image.module_initializers(&mem, slide).unwrap(),
            [entry + 4, entry]
        );
        mem.write_u64(table, entry - slide).unwrap();
        assert!(image.module_initializers(&mem, slide).is_err());
        mem.write_u64(table, entry).unwrap();
        image.sections[1].size = 3;
        assert!(image.module_initializers(&mem, slide).is_err());
        image.sections[1].size = 4;
        image.segments[0].initprot = 3;
        assert!(image.module_initializers(&mem, slide).is_err());
    }

    #[test]
    fn minimal_arm64_image_loads_and_runs_above_four_gib() {
        // movz x0, #7 ; ret
        let image = minimal_arm64_image(&[0xd280_00e0, 0xd65f_03c0]);
        let mut mem = Mem64::new();
        let loaded = load_arm64_image(&image, &mut mem, 0, "minimal").unwrap();
        assert_eq!(loaded.base_address, TEXT_VMADDR);
        assert_eq!(loaded.entry_point, TEXT_VMADDR + CODE_OFFSET);
        assert!(loaded.entry_point > 0xffff_ffff);

        #[cfg(target_arch = "aarch64")]
        {
            let mut native_mem = Mem64::new_native();
            let slide = 0x3_0000_0000u64;
            let native_loaded =
                load_arm64_image(&image, &mut native_mem, slide, "minimal").unwrap();
            assert_eq!(native_loaded.base_address, TEXT_VMADDR + slide);
            assert_eq!(native_loaded.entry_point, TEXT_VMADDR + slide + CODE_OFFSET);
            let result = unsafe {
                crate::arm64_native::call_native_guest(native_loaded.entry_point, 0, 0, 0, 0)
            };
            assert_eq!(result, 7);
        }
    }

    #[test]
    fn entry_outside_mapped_segments_is_rejected() {
        let mut image = minimal_arm64_image(&[0xd280_00e0]);
        // Patch entryoff to point past the segment.
        let entry_field = 32 + 72 + 8;
        image[entry_field..entry_field + 8].copy_from_slice(&0x800u64.to_le_bytes());
        let mut mem = Mem64::new();
        let err = load_arm64_image(&image, &mut mem, 0, "bad-entry").unwrap_err();
        assert!(err.contains("not inside a mapped segment"), "{err}");
    }

    /// Manual check against a real iOS ARM64 executable:
    /// Set POMEHLE_ARM64_SAMPLE to a thin arm64 Mach-O, then run with
    /// `cargo test --lib -- --ignored real_arm64_sample`.
    #[test]
    #[ignore = "requires POMEHLE_ARM64_SAMPLE pointing at a thin arm64 Mach-O"]
    fn real_arm64_sample_maps_and_reports_metadata() {
        let path = std::env::var("POMEHLE_ARM64_SAMPLE")
            .expect("set POMEHLE_ARM64_SAMPLE to a thin arm64 Mach-O");
        let bytes = std::fs::read(&path).unwrap();
        let mut mem = Mem64::new();
        let loaded = load_arm64_image(&bytes, &mut mem, 0, "sample").unwrap();
        println!(
            "base={:#x} entry={:#x} stack={:#x} segments={} dylibs={}",
            loaded.base_address,
            loaded.entry_point,
            loaded.stack_size,
            loaded.segments.len(),
            loaded.dylibs.len()
        );
        for segment in &loaded.segments {
            println!(
                "  {:<16} vmaddr={:#x} vmsize={:#x} fileoff={:#x} filesize={:#x} prot={}",
                segment.name,
                segment.vmaddr,
                segment.vmsize,
                segment.fileoff,
                segment.filesize,
                segment.initprot
            );
        }
        for dylib in loaded.dylibs.iter().take(12) {
            println!("  dylib {dylib}");
        }
        assert!(loaded.entry_point > 0xffff_ffff);
        assert!(!loaded.segments.is_empty());
    }

    #[test]
    fn arm32_image_is_rejected_by_the_arm64_loader() {
        let mut bytes = Vec::new();
        for word in [0xfeedfaceu32, 12, 9, 2, 0, 0, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let mut mem = Mem64::new();
        let err = load_arm64_image(&bytes, &mut mem, 0, "arm32").unwrap_err();
        assert!(err.contains("ARM64"), "{err}");
    }
}
