// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "time full lookup with diagnostics, optionally reading a thin ARM64 sample"]
fn bench_objc_dispatch() {
    let mut mem = Mem64::new_native();
    let mut rt = Objc64Runtime::new(&mut mem).unwrap();
    let run = |label: &str,
               rt: &mut Objc64Runtime,
               mem: &Mem64,
               cases: &[(u64, u64, u64)],
               iters: usize| {
        let mut times = Vec::new();
        let mut check = 0u64;
        for step in 0..8 {
            let t = Instant::now();
            let mut hash = 0u64;
            for i in 0..iters {
                let (receiver, sel, expected) = cases[i % cases.len()];
                let (name, dispatch) = rt
                    .lookup_method(mem, black_box(receiver), black_box(sel))
                    .unwrap();
                let value = match dispatch {
                    Dispatch64::Guest { imp, .. } => imp,
                    Dispatch64::Native {
                        method: NativeMethod::Init,
                        ..
                    } => 1,
                    Dispatch64::Unknown { .. } => 0,
                    _ => panic!("unexpected dispatch of {name}"),
                };
                assert_eq!(value, expected);
                hash = hash.wrapping_mul(31).wrapping_add(value);
                black_box(&name);
            }
            let duration = t.elapsed().as_nanos();
            if step == 0 {
                check = hash;
            } else {
                assert_eq!(check, hash);
                times.push(duration);
            }
        }
        times.sort_unstable();
        println!("OBJC case={label} requests={iters} distinct={} median_ns={} checksum={check} samples_ns={times:?}",cases.len(),times[times.len()/2]);
    };
    rt.register_hle_class("NSObject", None).unwrap();
    let init = rt.intern_selector(&mut mem, "init").unwrap();
    let miss = rt.intern_selector(&mut mem, "unknown:").unwrap();
    let class = rt.register_hle_class("UIView", Some("NSObject")).unwrap();
    let view = rt.alloc_for_class(&mut mem, class).unwrap();
    run("native_inherited", &mut rt, &mem, &[(view, init, 1)], 8000);
    for count in [8, 128, 1024] {
        let class = rt
            .register_hle_class(&format!("Guest{count}"), Some("NSObject"))
            .unwrap();
        let receiver = rt.alloc_for_class(&mut mem, class).unwrap();
        let mut cases = Vec::new();
        for i in 0..count {
            let sel = rt
                .intern_selector(&mut mem, &format!("drawPart{i}:"))
                .unwrap();
            let imp = 0x1_0000_0000 + i * 4;
            assert!(rt.class_add_method(&mem, class, sel, imp, 0).unwrap());
            cases.push((receiver, sel, imp));
        }
        let mixed = [
            cases[0],
            cases[cases.len() - 1],
            (receiver, init, 1),
            (receiver, miss, 0),
        ];
        run(
            &format!("mixed_{count}"),
            &mut rt,
            &mem,
            &mixed,
            if count == 1024 { 1024 } else { 4096 },
        );
    }
    if let Some(path) = std::env::var_os("POMEHLE_ARM64_SAMPLE") {
        let data = std::fs::read(path).unwrap();
        let image =
            crate::mach_o64::load_arm64_image(&data, &mut mem, 0, "dispatch-sample").unwrap();
        let start = Instant::now();
        let names = rt.load_image_names(&image, &mem).unwrap();
        let elapsed = start.elapsed();
        let mut all = Vec::new();
        let mut largest = Vec::new();
        for name in &names {
            let class = &rt.classes[name];
            let addr = class.address;
            let methods = class.instance_methods.entries.clone();
            if methods.is_empty() {
                continue;
            }
            let obj = rt.alloc(16, 8).unwrap();
            write_u64(&mut mem, obj, addr).unwrap();
            let first = all.len();
            let mut seen = std::collections::HashSet::new();
            for m in methods {
                if m.imp == 0 || !seen.insert(m.name.clone()) {
                    continue;
                }
                let sel = rt.intern_selector(&mut mem, &m.name).unwrap();
                all.push((obj, sel, m.imp));
            }
            if all.len() - first > largest.len() {
                largest = all[first..].to_vec();
            }
        }
        println!(
            "OBJC_IMAGE classes={} methods={} largest={} load_ns={}",
            names.len(),
            all.len(),
            largest.len(),
            elapsed.as_nanos()
        );
        if !all.is_empty() {
            run("image_all", &mut rt, &mem, &all, all.len().max(4096));
            run(
                "image_largest",
                &mut rt,
                &mem,
                &largest,
                largest.len().max(1024),
            );
        }
    }
}
