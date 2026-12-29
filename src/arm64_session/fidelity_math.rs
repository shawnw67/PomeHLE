//! Compare the actual native HLE trampoline and the 32-bit scalar core with
//! the device's C library. Run in a dedicated test process (global session).
use super::*;
use crate::libc::math::scalar;

#[link(name = "m")]
extern "C" {
    fn ldexp(x: f64, n: i32) -> f64;
    fn ldexpf(x: f32, n: i32) -> f32;
    fn scalbn(x: f64, n: i32) -> f64;
    fn scalbnf(x: f32, n: i32) -> f32;
    fn logb(x: f64) -> f64;
    fn logbf(x: f32) -> f32;
    fn modf(x: f64, ip: *mut f64) -> f64;
    fn modff(x: f32, ip: *mut f32) -> f32;
    fn frexp(x: f64, e: *mut i32) -> f64;
    fn frexpf(x: f32, e: *mut i32) -> f32;
}

const OUT: u64 = STACK_BASE + 256;
const GUARD: u64 = 0x5a5a_f0f0_1212_cdcd;

struct Detach;
impl Drop for Detach {
    fn drop(&mut self) {
        NATIVE_SESSION_PTR.store(std::ptr::null_mut(), Ordering::Release);
        crate::arm64_native::set_current_guest_tid(0);
    }
}

#[test]
#[ignore = "native AArch64 image needs its own process"]
fn fidelity_short_text() -> Result<(), String> {
    // Entry +0x100, segment length 0x200. The loader already synchronizes
    // the executable mapping. A second flush from the entry crossed its end.
    let image = crate::mach_o64::tests::minimal_arm64_image(&[0xd65f_03c0]);
    let mut session = Arm64Session::boot(&image)?;
    let _detach = Detach;
    let expected = 0x5aa5_1234_5678_90ab;
    let actual = session.call_guest(session.entry_point, &[expected])?;
    println!(
        "TRACE_SHORT_TEXT entry={:#x} size=0x200 expected={expected:#x} actual={actual:#x}",
        session.entry_point
    );
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
#[ignore = "native AArch64 trampoline needs its own process"]
fn fidelity_math() -> Result<(), String> {
    let mut image = crate::mach_o64::tests::minimal_arm64_image(&[0xd65f_03c0]);
    // The original loader invalidates 4 KiB from entry +0x100. Keep this
    // numerical comparison independent of the short-text loader regression.
    image[64..72].copy_from_slice(&0x2000u64.to_le_bytes()); // LC_SEGMENT_64.vmsize
    let mut session = Arm64Session::boot(&image)?;
    let _detach = Detach;
    let mut missing = 0;
    let mut errors = 0;
    macro_rules! check {
        ($f:ident,$scale:ident,$alias:ident,$log:ident,$split:ident,$frac:ident) => {{
            let inputs = [0.0,-0.0,1.0,-1.0,-1.25,0.5,2.0,$f::MIN_POSITIVE,
                $f::from_bits(1),$f::from_bits($f::MIN_POSITIVE.to_bits()-1),
                $f::from_bits((1024.0 as $f).to_bits()-1),$f::MAX,
                $f::INFINITY,$f::NEG_INFINITY,$f::NAN];
            let ns = [i32::MIN,-1075,-1074,-1024,-150,-149,-128,-1,0,1,127,128,149,150,1024,1074,1075,i32::MAX];
            let bits = |x:$f| if x.is_nan() { $f::NAN.to_bits() as u64 } else { x.to_bits() as u64 };
            for (index,sym) in [stringify!($scale), stringify!($alias), stringify!($log),
                stringify!($split), stringify!($frac)].into_iter().enumerate() {
                let symbol = format!("_{sym}");
                let pc = if is_known_arm64_hle_symbol(&symbol) {
                    Some(session.dyld.trampoline_for(&symbol, &mut session.mem)?)
                } else {
                    missing += 1;
                    println!("TRACE_MATH path=arm64 symbol={sym} missing=true");
                    None
                };
                let mut cases = [0;2];
                let mut diffs = [0;2];
                for x in inputs {
                    for &n in if index < 2 { &ns[..] } else { &[0][..] } {
                        let mut e = 0;
                        let mut integral = 0.0;
                        // SAFETY: the C ABI uses precisely the indicated scalar widths,
                        // and both out parameters point to live stack variables.
                        let expected = unsafe {
                            match index {
                                0 => (bits($scale(x,n)),0),
                                1 => (bits($alias(x,n)),0),
                                2 => (bits($log(x)),0),
                                3 => (bits($split(x,&mut integral)),bits(integral)),
                                _ => (bits($frac(x,&mut e)), if x.is_finite() { e as u32 as u64 } else {0}),
                            }
                        };
                        let mut record = |i:usize, actual:(u64,u64)| {
                            cases[i] += 1;
                            if actual != expected { diffs[i] += 1; }
                            if cases[i] == 1 || (actual != expected && diffs[i] == 1) {
                                println!("TRACE_MATH path={} symbol={sym} x={x:?} n={n} expected={expected:x?} actual={actual:x?}",["arm32-core","arm64"][i]);
                            }
                        };
                        // The original 32-bit frexp aborts on extreme inputs. Keep the
                        // paired comparison on its non-panicking domain.
                        if index != 4 || x == 0.0 || (0.5..=2.0).contains(&x.abs()) {
                            record(0,match index {
                                0 | 1 => (bits(scalar::$scale(x,n)),0),
                                2 => (bits(scalar::logb(x as f64) as $f),0),
                                3 => {let (f,i) = scalar::$split(x); (bits(f),bits(i))},
                                _ => {let (f,e) = scalar::$frac(x); (bits(f),e as u32 as u64)},
                            });
                        }
                        if let Some(pc) = pc {
                            session.mem.write_u64(OUT,GUARD).unwrap();
                            session.guest_call_vectors[0] = [x.to_bits() as u64,0];
                            session.call_guest(pc, &[if index >= 3 {OUT} else {n as u32 as u64}])?;
                            let ret = bits($f::from_bits(session.cpu.vector_reg(0)[0] as _));
                            let out = session.mem.read_u64(OUT).unwrap();
                            if index == 4 || (index == 3 && size_of::<$f>() == 4) {
                                assert_eq!(out >> 32, GUARD >> 32, "{sym} overwrote adjacent memory");
                            }
                            record(1,(ret,match index {
                                3 => bits($f::from_bits(out as _)),
                                4 if x.is_finite() => out as u32 as u64,
                                _ => 0,
                            }));
                        }
                    }
                }
                for i in 0..2 {
                    println!("TRACE_MATH path={} symbol={sym} cases={} mismatches={} reference={}-libm",["arm32-core","arm64"][i],cases[i],diffs[i],std::env::consts::OS);
                    errors += diffs[i];
                }
            }
        }};
    }
    check!(f64, ldexp, scalbn, logb, modf, frexp);
    check!(f32, ldexpf, scalbnf, logbf, modff, frexpf);
    assert_eq!((missing, errors), (0, 0));
    Ok(())
}

// The iOS counterpart uses the same case indices in arm64_probe.inc. The
// native guest return may be in x0 (long/long long) or s0/d0 (float/double).
#[test]
#[ignore = "native AArch64 trampoline needs its own process"]
fn fidelity_arm64_ios() -> Result<(), String> {
    let image = crate::mach_o64::tests::minimal_arm64_image(&[0xd65f_03c0]);
    let mut session = Arm64Session::boot(&image)?;
    let _detach = Detach;
    let mut count = 0;
    macro_rules! probe {
        ($f:ident, $suffix:literal) => {{
            let inputs = [
                0.0,
                -0.0,
                1.0,
                -1.0,
                -1.25,
                0.5,
                2.0,
                $f::MIN_POSITIVE,
                $f::from_bits(1),
                $f::from_bits($f::MIN_POSITIVE.to_bits() - 1),
                $f::from_bits((1024.0 as $f).to_bits() - 1),
                $f::MAX,
                $f::INFINITY,
                $f::NEG_INFINITY,
                $f::NAN,
            ];
            let powers = [
                i32::MIN,
                -1075,
                -1074,
                -1024,
                -150,
                -149,
                -128,
                -1,
                0,
                1,
                127,
                128,
                149,
                150,
                1024,
                1074,
                1075,
                i32::MAX,
            ];
            let ties: [$f; 12] = [
                0.,
                -0.,
                0.5,
                -0.5,
                1.5,
                -1.5,
                2.5,
                -2.5,
                3.25,
                -3.75,
                (1u64 << 40) as $f,
                -((1u64 << 40) as $f),
            ];
            let pairs = [
                (0., -0.),
                (-0., 0.),
                (0., -1.),
                (-0., 1.),
                (1., 2.),
                (1., 0.),
                (-1., -2.),
                ($f::from_bits(1), 0.),
                ($f::NAN, 3.),
                (3., $f::NAN),
                ($f::INFINITY, 1.),
                (-5.25, 2.),
            ];
            let bits = |raw: u64| {
                let x = $f::from_bits(raw as _);
                if x.is_nan() {
                    $f::NAN.to_bits() as u64
                } else {
                    x.to_bits() as u64
                }
            };
            let mut sample = |op: &str,
                              i: usize,
                              j: usize,
                              x: $f,
                              y: $f,
                              power: i32,
                              z: $f|
             -> Result<(), String> {
                count += 1;
                let name = format!("{op}{}", $suffix);
                let symbol = format!("_{name}");
                let key = format!("TRACE_IOS family=arm64 case={name}_{i}_{j}");
                if !is_known_arm64_hle_symbol(&symbol) {
                    println!("{key} value=missing");
                    return Ok(());
                }
                let pc = session.dyld.trampoline_for(&symbol, &mut session.mem)?;
                let split = matches!(op, "frexp" | "modf" | "remquo");
                if split {
                    session.mem.write_u64(OUT, GUARD).unwrap();
                }
                session.guest_call_vectors[0] = [x.to_bits() as u64, 0];
                session.guest_call_vectors[1] = [y.to_bits() as u64, 0];
                session.guest_call_vectors[2] = [z.to_bits() as u64, 0];
                let gpr =
                    session.call_guest(pc, &[if split { OUT } else { power as u32 as u64 }])?;
                let value = if matches!(op, "lround" | "llround" | "lrint" | "llrint") {
                    gpr
                } else if op == "ilogb" {
                    gpr as u32 as u64
                } else {
                    bits(session.cpu.vector_reg(0)[0])
                };
                let extra = if split {
                    let out = session.mem.read_u64(OUT).unwrap();
                    if matches!(op, "frexp" | "remquo") || size_of::<$f>() == 4 {
                        assert_eq!(out >> 32, GUARD >> 32, "{name} overwrote adjacent memory");
                    }
                    match op {
                        "modf" => bits(out),
                        "remquo" => {
                            assert_ne!(
                                out as u32, GUARD as u32,
                                "{name} did not write the quotient"
                            );
                            // C guarantees the sign and at least three low bits.
                            (out as i32 % 8) as u32 as u64
                        }
                        _ if x.is_finite() => out as u32 as u64,
                        _ => 0, // frexp leaves the exponent unspecified for non-finite arguments.
                    }
                } else {
                    0
                };
                println!("{key} value={value:x},{extra:x}");
                Ok(())
            };
            for (i, x) in inputs.into_iter().enumerate() {
                for (j, n) in powers.into_iter().enumerate() {
                    for op in ["ldexp", "scalbn"] {
                        sample(op, i, j, x, 0., n, 0.)?;
                    }
                }
                for op in ["logb", "modf", "frexp"] {
                    sample(op, i, 0, x, 0., 0, 0.)?;
                }
            }
            for (i, x) in ties.into_iter().enumerate() {
                for op in [
                    "round",
                    "rint",
                    "nearbyint",
                    "lround",
                    "llround",
                    "lrint",
                    "llrint",
                ] {
                    sample(op, i, 0, x, 0., 0, 0.)?;
                }
            }
            for (i, (x, y)) in pairs.into_iter().enumerate() {
                for op in ["nextafter", "copysign", "fmin", "fmax", "fmod"] {
                    sample(op, i, 0, x, y, 0, 0.)?;
                }
            }
            for (i, x) in inputs.into_iter().enumerate() {
                sample("ilogb", i, 0, x, 0., 0, 0.)?;
            }
            for (i, (x, y)) in pairs.into_iter().enumerate() {
                sample("fdim", i, 0, x, y, 0, 0.)?;
            }
            // Only finite arguments and nonzero divisors give a defined quotient.
            let tiny = $f::from_bits(1);
            let divisions = [
                (5., 2.),
                (7., 2.),
                (-7., 2.),
                (7., -2.),
                (-5., -2.),
                (33., 2.),
                (35., 2.),
                (-35., 2.),
                (-0., 3.),
                (tiny, $f::MIN_POSITIVE),
                ($f::MIN_POSITIVE, tiny),
                ($f::MAX, 3.),
            ];
            for (i, (x, y)) in divisions.into_iter().enumerate() {
                for op in ["remainder", "remquo"] {
                    sample(op, i, 0, x, y, 0, 0.)?;
                }
            }
            // The first two cases distinguish single rounding from separate mul/add.
            let delta: $f = if size_of::<$f>() == 4 {
                1. / 8192.
            } else {
                1. / 134217728.
            };
            let triples = [
                (1. + delta, 1. - delta, -1.),
                ($f::MAX, 2., -$f::MAX),
                (-0., 2., -0.),
                ($f::MIN_POSITIVE, 0.5, tiny),
                (tiny, 0.5, tiny),
                (3., -2., 6.),
                (2., 3., 0.5),
                ($f::INFINITY, 0., 1.),
                ($f::INFINITY, 2., $f::NEG_INFINITY),
                ($f::NEG_INFINITY, 1., 2.),
                (1., 2., $f::NAN),
                (-1., 2., -3.),
            ];
            for (i, (x, y, z)) in triples.into_iter().enumerate() {
                sample("fma", i, 0, x, y, 0, z)?;
            }
        }};
    }
    probe!(f64, "");
    probe!(f32, "f");
    assert_eq!(count, 1584);
    Ok(())
}

// The paired iPhone dataset uses the default mode. Exercise all four
// directions and the inexact flag independently on the native A64 host.
#[test]
fn rounding_modes_and_inexact() {
    use std::arch::asm;
    const IXC: u64 = 1 << 4;
    for (mode, pos, neg) in [(0, 2., -2.), (1, 3., -2.), (2, 2., -3.), (3, 2., -2.)] {
        for exact in [false, true] {
            let (saved_control, saved_status, single, double): (u64, u64, u64, u64);
            let (p, n);
            // SAFETY: only the current thread's floating-point state is touched.
            // Restore it before any assertion, allocation or other fallible code.
            unsafe {
                asm!("mrs {0}, fpcr", "mrs {1}, fpsr", out(reg) saved_control, out(reg) saved_status);
                asm!("msr fpcr, {0}", "msr fpsr, xzr", in(reg) (mode as u64) << 22);
                p = rint(2.5, exact);
                asm!("mrs {0}, fpsr", "msr fpsr, xzr", out(reg) double);
                n = rintf(-2.5, exact);
                asm!("mrs {0}, fpsr", "msr fpcr, {1}", "msr fpsr, {2}",
                    out(reg) single, in(reg) saved_control, in(reg) saved_status);
            }
            assert_eq!((p, n), (pos, neg), "mode {mode}");
            for status in [double, single] {
                assert_eq!(status & IXC != 0, exact, "mode {mode}");
            }
        }
    }
}
