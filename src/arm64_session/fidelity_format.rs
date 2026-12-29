//! Darwin ARM64 puts the variable arguments on the stack, including promoted FP values.
use super::*;

#[test]
#[ignore = "native AArch64 trampoline needs its own process"]
fn fidelity_arm64_format() -> Result<(), String> {
    struct Detach;
    impl Drop for Detach {
        fn drop(&mut self) {
            NATIVE_SESSION_PTR.store(std::ptr::null_mut(), Ordering::Release);
            crate::arm64_native::set_current_guest_tid(0);
        }
    }
    let image = crate::mach_o64::tests::minimal_arm64_image(&[0xd65f_03c0]);
    let mut session = Arm64Session::boot(&image)?;
    let _detach = Detach;
    let pc = session.dyld.trampoline_for("_snprintf", &mut session.mem)?;
    let word = STACK_BASE + 256;
    let fmt = STACK_BASE + 512;
    let dest = STACK_BASE + 1024;
    session.mem.write_bytes(word, b"hello\0").unwrap();
    let mb = word + 32;
    session
        .mem
        .write_bytes(mb, "\u{732b}!\0".as_bytes())
        .unwrap();
    let cases: &[(&str, usize, &str, &[u64])] = &[
        ("decimal", 96, "%d:%u", &[-7i32 as u32 as u64, 42]),
        ("signed", 96, "%+06d/% 5d", &[42, 3]),
        (
            "dynamic",
            96,
            "%*.*d:%d",
            &[-8i32 as u32 as u64, 4, -7i32 as u32 as u64, 19],
        ),
        ("narrow", 96, "%hhd/%hu/%hhu", &[0x181, 0x12345, 511]),
        ("hex", 96, "%#010x/%#.5o", &[0x1a, 42]),
        ("wide", 96, "%016llX/%+ld", &[0x123456789abc, 7]),
        ("zero", 96, "%.0d|%#.0o|%.0x", &[0, 0, 0]),
        ("percent", 96, "%d%% %s", &[89, word]),
        ("string", 96, "%*.*s/%s", &[8, 3, word, word]),
        ("character", 96, "%c/%c", &[0xe9, 65]),
        ("embedded", 96, "%c-%d", &[0, 34]),
        (
            "float",
            96,
            "%+08.2f|%.*f",
            &[(-1.25f64).to_bits(), 4, 0.125f64.to_bits()],
        ),
        (
            "scientific",
            96,
            "%.3e|%.1E",
            &[125f64.to_bits(), 0.125f64.to_bits()],
        ),
        (
            "general",
            96,
            "%.3g/%G",
            &[12345f64.to_bits(), 1e-6f64.to_bits()],
        ),
        (
            "mixed",
            96,
            "%ld:%s:%g:%zu:%d:%d:%d:%d:%d:%d",
            &[-7i64 as u64, word, 0.5f64.to_bits(), 1025, 1, 2, 3, 4, 5, 6],
        ),
        ("trunc", 5, "%08d", &[17]),
        ("measure", 0, "%-7.4s/%09.2f", &[word, 5.5f64.to_bits()]),
        (
            "negprec",
            96,
            "%.*s %.*d",
            &[u32::MAX as u64, word, -2i32 as u32 as u64, 31],
        ),
        (
            "round",
            96,
            "%.0f %.0f %.0f",
            &[2.5f64.to_bits(), 3.5f64.to_bits(), (-0.0f64).to_bits()],
        ),
        ("hexfloat", 96, "%.2a", &[0.125f64.to_bits()]),
        ("pos_pair", 96, "%2$d/%1$d", &[11, (-7i32) as u64]),
        ("pos_repeat", 96, "%1$d %1$04d %1$d", &[42]),
        (
            "pos_mixed",
            96,
            "%2$s:%1$+06d/%2$s",
            &[(-8i32) as u64, word],
        ),
        ("pos_fp", 96, "%2$.2f|%1$ld|%2$e", &[19, 1.25f64.to_bits()]),
        ("pos_width", 96, "%2$*1$d:%1$d", &[(-6i32) as u64, 31]),
        ("pos_precision", 96, "%2$.*1$s", &[3, word]),
        ("pos_both", 96, "%3$*2$.*1$f", &[3, 9, 1.25f64.to_bits()]),
        ("pos_trunc", 4, "%1$08d%1$08d", &[7]),
        ("pos_size", 0, "%1$s%1$s%1$s", &[word]),
        (
            "pos_tail",
            96,
            "%10$d%9$d%8$d%7$d%6$d%5$d%4$d%3$d%2$d%1$d",
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        ),
        ("pos_narrow", 96, "%2$hhd %1$hhu", &[511, 129]),
        ("size_one", 1, "%15.2f", &[123.5f64.to_bits()]),
        (
            "intmin",
            96,
            "%lld|%llu|%hhd",
            &[i64::MIN as u64, u64::MAX, (-128i32) as u64],
        ),
        ("null_ptr", 96, "%p", &[0]),
        (
            "signzero",
            96,
            "%+f/%#.0f/%#.3g",
            &[(-0.0f64).to_bits(), 1f64.to_bits(), 3f64.to_bits()],
        ),
        ("trim", 96, "%.0s/%.0u/%#.0o", &[word, 0, 0]),
        ("unicode", 96, "%.2s:%.4s", &[mb, mb]),
        ("smallbuf", 6, "<%10s>%d", &[word, 7]),
    ];
    for &(name, cap, format, args) in cases {
        session.mem.write_bytes(dest, &[0xa5; 97]).unwrap();
        session
            .mem
            .write_bytes(fmt, format!("{format}\0").as_bytes())
            .unwrap();
        let mut stack = [0u64; 16];
        stack[..args.len()].copy_from_slice(args);
        let n = session.call_guest_with_stack(pc, &[dest, cap as u64, fmt], &stack)? as i32;
        let used = cap.min((n as usize).saturating_add(1));
        let bytes = session.mem.read_bytes(dest, used + 1).unwrap();
        let hex: String = bytes.iter().map(|c| format!("{c:02x}")).collect();
        println!("TRACE_IOS family=abi case={name} value={n},{hex}");
    }
    // The paired cases use snprintf. Exercise the other seven Darwin
    // entry points against the same two stack words and output sentinel.
    let ap = STACK_BASE + 2048;
    session.mem.write_bytes(fmt, b"%04d:%c\0").unwrap();
    session.mem.write_u64(ap, 7).unwrap();
    session.mem.write_u64(ap + 8, 0xe9).unwrap();
    let mut stack = [0u64; 16];
    stack[..2].copy_from_slice(&[7, 0xe9]);
    let variants: &[(&str, &[u64])] = &[
        ("_sprintf", &[dest, fmt]),
        ("_vsprintf", &[dest, fmt, ap]),
        ("_vsnprintf", &[dest, 7, fmt, ap]),
        ("___sprintf_chk", &[dest, 0, 7, fmt]),
        ("___vsprintf_chk", &[dest, 0, 7, fmt, ap]),
        ("___snprintf_chk", &[dest, 7, 0, 7, fmt]),
        ("___vsnprintf_chk", &[dest, 7, 0, 7, fmt, ap]),
    ];
    for &(name, regs) in variants {
        session.mem.write_bytes(dest, &[0xa5; 8]).unwrap();
        let pc = session.dyld.trampoline_for(name, &mut session.mem)?;
        assert_eq!(
            session.call_guest_with_stack(pc, regs, &stack)?,
            6,
            "{name}"
        );
        assert_eq!(
            session.mem.read_bytes(dest, 8).unwrap(),
            b"0007:\xe9\0\xa5",
            "{name}"
        );
    }
    // Run through objc_msgSend with deliberately unrelated register words.
    // Each '*' consumes an int slot before the actual value, even for %@.
    let class = session.objc.class_address("NSString").unwrap();
    // This minimal Mach-O has no Foundation image. Register the regular
    // HLE class for this fixture only, without changing runtime defaults.
    let mutable = session
        .objc
        .register_hle_class("NSMutableString", Some("NSString"))?;
    let receiver = session.objc.alloc_for_class(&mut session.mem, mutable)?;
    let nsfmt = session.objc.alloc_string(&mut session.mem, "%*.*d|%3@")?;
    let label = session.objc.alloc_string(&mut session.mem, "\u{732b}")?;
    let mut named = |name| session.objc.intern_selector(&mut session.mem, name);
    let init = named("initWithFormat:arguments:")?;
    let create = named("stringWithFormat:")?;
    let append = named("appendFormat:")?;
    let data = [(-8i32) as u64, 4, (-7i32) as u64, label];
    for (index, value) in data.into_iter().enumerate() {
        session.mem.write_u64(ap + 8 * index as u64, value).unwrap();
    }
    let initial = session.send(receiver, init, &[nsfmt, ap])?;
    assert_eq!(initial, receiver);
    let pc = session
        .dyld
        .trampoline_for("_objc_msgSend", &mut session.mem)?;
    stack[..data.len()].copy_from_slice(&data);
    let other = session.call_guest_with_stack(pc, &[class, create, nsfmt, 123], &stack)?;
    let expected = "-0007   |\u{732b}";
    assert_eq!(
        session
            .objc
            .read_string_object(&session.mem, other)?
            .as_deref(),
        Some(expected)
    );
    session.call_guest_with_stack(pc, &[receiver, append, nsfmt, 123], &stack)?;
    assert_eq!(
        session
            .objc
            .read_string_object(&session.mem, receiver)?
            .unwrap(),
        expected.repeat(2)
    );
    assert_eq!(
        session
            .objc
            .read_string_object(&session.mem, other)?
            .as_deref(),
        Some(expected)
    );
    let water = session.objc.alloc_string(&mut session.mem, "\u{6c34}")?;
    let cat = session.objc.alloc_string(&mut session.mem, "\u{1f408}")?;
    let wide = ap + 128;
    for (i, unit) in "\u{732b}\u{6c34}\u{1f408}!\0".encode_utf16().enumerate() {
        session.mem.write_u16(wide + 2 * i as u64, unit).unwrap();
    }
    let cases: &[(&str, &str, &[u64])] = &[
        (
            "ns_legacy_combo",
            "%*.*d|%3@",
            &[(-8i32) as u64, 4, (-7i32) as u64, label],
        ),
        ("ns_pair_chars", "%C%C", &[0xd83d, 0xdc08]),
        ("ns_pair_chars_pos", "[%2$C%1$C]", &[0xdc08, 0xd83d]),
        ("ns_pad_c", "[%4C]", &[0x732b]),
        ("ns_objects", "%2$@/%1$@/%2$@", &[label, water]),
        ("ns_number", "%1$ld / %1$ld", &[51]),
        ("ns_mix", "%2$@%1$04d", &[23, label]),
        ("ns_integer", "%2$+05d %1$d", &[5, (-9i32) as u64]),
        ("ns_percent", "%% %@ %%", &[label]),
        ("ns_char", "%C-%C", &[0x732b, 0x6c34]),
        ("ns_wide", "%S", &[wide]),
        ("ns_wide_tail", "%S", &[wide + 4]),
        ("ns_wide_pad", "%7S", &[wide]),
        ("ns_wide_left", "%-7S!", &[wide]),
        ("ns_wide_empty", "[%S]", &[wide + 10]),
        ("ns_wide_pos", "%2$S/%1$C", &[0x6c34, wide]),
        ("ns_pad", "%3@", &[label]),
        ("ns_pad_pair", "%5@", &[cat]),
        (
            "ns_dynam",
            "%*.*d|%d",
            &[(-8i32) as u64, 4, (-7i32) as u64, 19],
        ),
        ("ns_f64", "%.2f %@", &[1.25f64.to_bits(), label]),
    ];
    for &(name, format, words) in cases {
        let object = session.objc.alloc_string(&mut session.mem, format)?;
        let mut stack = [0; 16];
        stack[..words.len()].copy_from_slice(words);
        let result = session.call_guest_with_stack(pc, &[class, create, object], &stack)?;
        let text = session
            .objc
            .read_string_object(&session.mem, result)?
            .ok_or_else(|| format!("no NSString for {name}"))?;
        let hex: String = text.as_bytes().iter().map(|c| format!("{c:02x}")).collect();
        println!(
            "TRACE_IOS family=abi case={name} value={},{hex}",
            text.len()
        );
    }
    Ok(())
}
