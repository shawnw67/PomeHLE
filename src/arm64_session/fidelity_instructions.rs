// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The iOS build links this same assembly source. Here we run the text
//! through Mach-O loading, Darwin instruction patching and guest entry.
use super::*;
core::arch::global_asm!(
    include_str!("../../tests/metal_fidelity/instructions.s"),
    options(raw)
);

extern "C" {
    static _pome_ops: u32;
    static _pome_ops_end: u32;
    static _pome_ops_inputs: [[u64; 2]; 8];
    static _pome_ops_names: std::ffi::c_char;
}

#[test]
#[ignore = "runs native guest code in a dedicated process"]
fn fidelity_arm64_instructions() -> Result<(), String> {
    let start = &raw const _pome_ops;
    let len = (&raw const _pome_ops_end as usize)
        .checked_sub(start as usize)
        .unwrap();
    assert!(len > 0 && len <= 4096 && len % 4 == 0);
    // SAFETY: the two labels delimit the aligned, relocation-free function.
    // The input and NUL-terminated name tables follow it in the data section.
    let (code, names, inputs) = unsafe {
        (
            std::slice::from_raw_parts(start, len / 4),
            std::ffi::CStr::from_ptr(&raw const _pome_ops_names)
                .to_str()
                .unwrap(),
            _pome_ops_inputs,
        )
    };
    let scan = crate::arm64_native::scan_darwin_text(unsafe {
        std::slice::from_raw_parts(start.cast::<u8>(), len)
    });
    assert_eq!((scan.mrs_tpidrro_el0, scan.mrs_tpidr_el0), (4, 3));
    // In addition to comparing the *same* instruction body with iPhone,
    // check the guest TLS value itself. Comparing two reads alone would
    // also pass for a constant or an unpatched host thread pointer.
    let mut text = code.to_vec();
    text.extend([0xd53b_d060, 0xd65f_03c0, 0xd53b_d040, 0xd65f_03c0]); // mrs x0, ...; ret
    let image = crate::mach_o64::tests::minimal_arm64_image(&text);
    struct Detach;
    impl Drop for Detach {
        fn drop(&mut self) {
            NATIVE_SESSION_PTR.store(std::ptr::null_mut(), Ordering::Release);
            crate::arm64_native::set_current_guest_tid(0);
        }
    }
    let mut session = Arm64Session::boot(&image)?;
    let _detach = Detach;
    let out = STACK_BASE + 256;
    let count = names.split(',').count();
    assert!(count <= code.len());
    let end = out + 8 * count as u64;
    for (i, [a, b]) in inputs.into_iter().enumerate() {
        session.mem.write_u64(end, u64::MAX).unwrap();
        assert_eq!(session.call_guest(session.entry_point, &[out, a, b])?, end);
        assert_eq!(session.mem.read_u64(end), Some(u64::MAX));
        for (j, name) in names.split(',').enumerate() {
            let value = session.mem.read_u64(out + 8 * j as u64).unwrap();
            println!("TRACE_IOS family=insn case={name}_{i} value={value:x}");
        }
    }
    let tid = session.current_thread;
    assert_ne!(tid, 0);
    for offset in [0, 8] {
        assert_eq!(
            session.call_guest(session.entry_point + len as u64 + offset, &[])?,
            tid
        );
    }
    Ok(())
}
