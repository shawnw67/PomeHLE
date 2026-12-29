/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `math.h`

use crate::abi::{impl_GuestRet_for_large_struct, GuestArg};
use crate::dyld::{
    export_c_func, export_c_func_aliased, ConstantExports, FunctionExports, HostConstant,
};
use crate::libc::errno::set_errno;
use crate::mem::{ConstPtr, MutPtr, SafeRead};
use crate::Environment;
use std::num::FpCategory;

/// Apple's `__float2` type from `<math.h>`:
///
/// ```c
/// typedef struct { float __sinval; float __cosval; } __float2;
/// ```
///
/// Returned by `__sincosf_stret`. On 32-bit ARM AAPCS the 8-byte composite
/// is passed back to the caller via the implicit stret pointer.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
#[repr(C, packed)]
pub struct Float2 {
    pub sinval: f32,
    pub cosval: f32,
}
unsafe impl SafeRead for Float2 {}
impl_GuestRet_for_large_struct!(Float2);
impl GuestArg for Float2 {
    const REG_COUNT: usize = 2;
    fn from_regs(regs: &[u32]) -> Self {
        Float2 {
            sinval: GuestArg::from_regs(&regs[0..1]),
            cosval: GuestArg::from_regs(&regs[1..2]),
        }
    }
    fn to_regs(self, regs: &mut [u32]) {
        self.sinval.to_regs(&mut regs[0..1]);
        self.cosval.to_regs(&mut regs[1..2]);
    }
}

/// Apple's `__double2` type from `<math.h>`:
///
/// ```c
/// typedef struct { double __sinval; double __cosval; } __double2;
/// ```
///
/// Returned by `__sincos_stret`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
#[repr(C, packed)]
pub struct Double2 {
    pub sinval: f64,
    pub cosval: f64,
}
unsafe impl SafeRead for Double2 {}
impl_GuestRet_for_large_struct!(Double2);

// TODO: move to `fenv.h`
type FERoundingDirection = i32;
const FE_TONEAREST: FERoundingDirection = 0x000000;
const FE_TOWARDZERO: FERoundingDirection = 0xc00000;
const FE_UPWARD: FERoundingDirection = 0x400000;
const FE_DOWNWARD: FERoundingDirection = 0x800000;
const FPSCR_ROUNDING_MODE_MASK: u32 = 0x00c0_0000;

fn current_rounding_direction(env: &Environment) -> FERoundingDirection {
    (env.cpu.fpscr() & FPSCR_ROUNDING_MODE_MASK) as FERoundingDirection
}

// The sections in this file are organized to match the C standard.

// FIXME: Many functions in this file should theoretically set errno or affect
//        the floating-point environment. We're hoping apps won't rely on that.

fn abs(_env: &mut Environment, arg: i32) -> i32 {
    arg.abs()
}
fn fabs(_env: &mut Environment, arg: f64) -> f64 {
    arg.abs()
}
fn fabsf(_env: &mut Environment, arg: f32) -> f32 {
    arg.abs()
}

// Keep the C errno contract identical for each float/double pair.
macro_rules! unary_math {
    ($double:ident, $single:ident => $method:ident) => {
        unary_math!($double, f64, $method);
        unary_math!($single, f32, $method);
    };
    ($name:ident, $float:ty, $method:ident) => {
        fn $name(env: &mut Environment, arg: $float) -> $float {
            set_errno(env, 0);
            let res = arg.$method();
            let input_is_nan = arg.is_nan();
            let input_is_inf = arg.is_infinite();
            if res.is_nan() && !input_is_nan {
                set_errno(env, crate::libc::errno::EDOM);
            } else if res.is_infinite() && !input_is_inf && !input_is_nan {
                set_errno(env, crate::libc::errno::ERANGE);
            }
            res
        }
    };
}

// Trigonometric functions

unary_math!(sin, sinf => sin);
unary_math!(cos, cosf => cos);
unary_math!(tan, tanf => tan);

// `void sincos(double x, double *sin, double *cos);`
// `void sincosf(float x, float *sin, float *cos);`
//
// Apple exposes both as a small optimisation over calling `sin`/`cos`
// separately. See `Apple/Libm: e_sin.c` and `<math.h>`.
fn sincos(env: &mut Environment, x: f64, sin_out: MutPtr<f64>, cos_out: MutPtr<f64>) {
    set_errno(env, 0);
    if !sin_out.is_null() {
        env.mem.write(sin_out, x.sin());
    }
    if !cos_out.is_null() {
        env.mem.write(cos_out, x.cos());
    }
}
fn sincosf(env: &mut Environment, x: f32, sin_out: MutPtr<f32>, cos_out: MutPtr<f32>) {
    set_errno(env, 0);
    if !sin_out.is_null() {
        env.mem.write(sin_out, x.sin());
    }
    if !cos_out.is_null() {
        env.mem.write(cos_out, x.cos());
    }
}

// `__float2 __sincosf_stret(float x);` (Apple-specific, libm).
// `__double2 __sincos_stret(double x);` (Apple-specific, libm).
//
// These return `{sin(x), cos(x)}` packed into the appropriate composite
// type. Per Apple's libm headers, these are intended as a faster
// alternative when the caller needs both values at once. The compiler
// can also lower a paired `sin`/`cos` call into the stret variant.
//
// The leading `_` in the exported symbol matches the C-mangling convention
// (`___sincosf_stret` shows up in dyld as `__sincosf_stret`).
#[allow(non_snake_case)]
fn __sincosf_stret(env: &mut Environment, x: f32) -> Float2 {
    set_errno(env, 0);
    Float2 {
        sinval: x.sin(),
        cosval: x.cos(),
    }
}
#[allow(non_snake_case)]
fn __sincos_stret(env: &mut Environment, x: f64) -> Double2 {
    set_errno(env, 0);
    Double2 {
        sinval: x.sin(),
        cosval: x.cos(),
    }
}

unary_math!(asin, asinf => asin);
unary_math!(acos, acosf => acos);
unary_math!(atan, atanf => atan);

fn atan2f(env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    set_errno(env, 0);
    let res = arg1.atan2(arg2);
    let input_is_nan = arg1.is_nan() || arg2.is_nan();
    let input_is_inf = arg1.is_infinite() || arg2.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}
fn atan2(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    set_errno(env, 0);
    let res = arg1.atan2(arg2);
    let input_is_nan = arg1.is_nan() || arg2.is_nan();
    let input_is_inf = arg1.is_infinite() || arg2.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}

// Hyperbolic functions

unary_math!(sinh, sinhf => sinh);
unary_math!(cosh, coshf => cosh);
unary_math!(tanh, tanhf => tanh);

unary_math!(asinh, asinhf => asinh);
unary_math!(acosh, acoshf => acosh);
unary_math!(atanh, atanhf => atanh);

// Exponential and logarithmic functions
unary_math!(log, logf => ln);
unary_math!(log1p, log1pf => ln_1p);
unary_math!(log2, log2f => log2);
unary_math!(log10, log10f => log10);
unary_math!(exp, expf => exp);
/// Apple libm `__exp10`: 10^x.
fn exp10_impl(_env: &mut Environment, arg: f64) -> f64 {
    10f64.powf(arg)
}
/// Apple libm `__exp10f`: 10^x.
fn exp10f_impl(_env: &mut Environment, arg: f32) -> f32 {
    10f32.powf(arg)
}
unary_math!(expm1, expm1f => exp_m1);
unary_math!(exp2, exp2f => exp2);
fn ilogb(env: &mut Environment, arg: f64) -> i32 {
    set_errno(env, 0);
    scalar::ilogb(arg)
}
fn ilogbf(env: &mut Environment, arg: f32) -> i32 {
    set_errno(env, 0);
    scalar::ilogbf(arg)
}

fn logb(env: &mut Environment, arg: f64) -> f64 {
    set_errno(env, 0);
    scalar::logb(arg)
}
fn logbf(env: &mut Environment, arg: f32) -> f32 {
    logb(env, arg as f64) as f32
}

// Both ABIs call the same floating-point operations. Keep guest register,
// memory and errno handling in the respective ABI wrappers.
pub(crate) mod scalar {
    pub use libm::{
        fdim, fdimf, frexp, frexpf, ilogb, ilogbf, modf, modff, remainder, remainderf, remquo,
        remquof, scalbn as ldexp, scalbnf as ldexpf,
    };

    pub fn logb(arg: f64) -> f64 {
        if arg == 0.0 {
            f64::NEG_INFINITY
        } else if !arg.is_finite() {
            arg.abs()
        } else {
            ilogb(arg) as f64
        }
    }
}

fn ldexp(_env: &mut Environment, arg: f64, n: i32) -> f64 {
    scalar::ldexp(arg, n)
}
fn ldexpf(_env: &mut Environment, arg: f32, n: i32) -> f32 {
    scalar::ldexpf(arg, n)
}
fn frexpf(env: &mut Environment, arg: f32, exp: MutPtr<i32>) -> f32 {
    let (fraction, exponent) = scalar::frexpf(arg);
    env.mem.write(exp, exponent);
    fraction
}
fn frexp(env: &mut Environment, arg: f64, exp: MutPtr<i32>) -> f64 {
    let (fraction, exponent) = scalar::frexp(arg);
    env.mem.write(exp, exponent);
    fraction
}

// Power functions
fn pow(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    set_errno(env, 0);
    let res = arg1.powf(arg2);
    let input_is_nan = arg1.is_nan() || arg2.is_nan();
    let input_is_inf = arg1.is_infinite() || arg2.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}
fn powf(env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    set_errno(env, 0);
    let res = arg1.powf(arg2);
    let input_is_nan = arg1.is_nan() || arg2.is_nan();
    let input_is_inf = arg1.is_infinite() || arg2.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}
unary_math!(sqrt, sqrtf => sqrt);

// fma computes a * b + c with a single rounding. Rust's mul_add maps to
// the host fused multiply-add where available and stays correctly rounded
// otherwise.
fn fma(_env: &mut Environment, a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}
fn fmaf(_env: &mut Environment, a: f32, b: f32, c: f32) -> f32 {
    a.mul_add(b, c)
}

// Nearest integer functions
unary_math!(ceil, ceilf => ceil);
unary_math!(floor, floorf => floor);
unary_math!(round, roundf => round);
fn lround(env: &mut Environment, arg: f64) -> i32 {
    set_errno(env, 0);
    arg.max(i32::MIN as f64).min(i32::MAX as f64).round() as i32
}
fn lroundf(env: &mut Environment, arg: f32) -> i32 {
    set_errno(env, 0);
    arg.max(i32::MIN as f32).min(i32::MAX as f32).round() as i32
}
fn trunc(_env: &mut Environment, arg: f64) -> f64 {
    arg.trunc()
}
fn truncf(_env: &mut Environment, arg: f32) -> f32 {
    arg.trunc()
}
fn modf(env: &mut Environment, val: f64, iptr: MutPtr<f64>) -> f64 {
    let (fraction, integral) = scalar::modf(val);
    env.mem.write(iptr, integral);
    fraction
}
fn modff(env: &mut Environment, val: f32, iptr: MutPtr<f32>) -> f32 {
    let (fraction, integral) = scalar::modff(val);
    env.mem.write(iptr, integral);
    fraction
}
fn rint(env: &mut Environment, arg: f64) -> f64 {
    set_errno(env, 0);
    let res = match current_rounding_direction(env) {
        FE_TONEAREST => {
            // As tested on both macOS and iOS Simulator, by default it
            // rounds to the nearest integer with ties on even
            arg.round_ties_even()
        }
        FE_TOWARDZERO => arg.trunc(),
        FE_UPWARD => arg.ceil(),
        FE_DOWNWARD => arg.floor(),
        other => {
            log!(
                "Warning: rint/nearbyint: unknown rounding mode {}; defaulting to round-to-nearest.",
                other
            );
            arg.round_ties_even()
        }
    };
    let input_is_nan = arg.is_nan();
    let input_is_inf = arg.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}
fn lrint(env: &mut Environment, arg: f64) -> i32 {
    set_errno(env, 0);
    let clamped = arg.clamp(i32::MIN as f64, i32::MAX as f64);
    match current_rounding_direction(env) {
        FE_TONEAREST => {
            // As tested on both macOS and iOS Simulator, by default it
            // rounds to the nearest integer with ties on even
            clamped.round_ties_even() as i32
        }
        FE_TOWARDZERO => clamped.trunc() as i32,
        other => {
            // Unknown rounding mode (the guest set FE_DOWNWARD / FE_UPWARD
            // via fesetround in a way we don't model yet). Real lrint() is
            // allowed to fall back to FE_TONEAREST in this case; do that
            // instead of crashing the host.
            log!(
                "Warning: lrint(): unsupported rounding direction {:#x}; falling back to round-to-nearest.",
                other
            );
            clamped.round_ties_even() as i32
        }
    }
}
fn lrintf(env: &mut Environment, arg: f32) -> i32 {
    lrint(env, arg.into())
}

// llrint rounds to an integer with the current rounding mode and returns
// it as a long long; saturate on overflow instead of panicking the host.
fn llrint_impl(env: &Environment, arg: f64) -> i64 {
    let rounded = match current_rounding_direction(env) {
        FE_TONEAREST => arg.round_ties_even(),
        FE_TOWARDZERO => arg.trunc(),
        FE_UPWARD => arg.ceil(),
        FE_DOWNWARD => arg.floor(),
        _ => arg.round_ties_even(),
    };
    if rounded.is_nan() {
        0
    } else {
        rounded.clamp(i64::MIN as f64, i64::MAX as f64) as i64
    }
}

fn llrint(env: &mut Environment, arg: f64) -> i64 {
    set_errno(env, 0);
    llrint_impl(env, arg)
}
fn llrintf(env: &mut Environment, arg: f32) -> i64 {
    set_errno(env, 0);
    llrint_impl(env, arg as f64)
}

// Rounding direction
fn fegetround(env: &mut Environment) -> i32 {
    current_rounding_direction(env)
}
fn fesetround(env: &mut Environment, round: i32) -> i32 {
    if round == FE_TONEAREST || round == FE_TOWARDZERO || round == FE_UPWARD || round == FE_DOWNWARD
    {
        let fpscr = env.cpu.fpscr();
        env.cpu
            .set_fpscr((fpscr & !FPSCR_ROUNDING_MODE_MASK) | round as u32);
        0
    } else {
        log!(
            "Warning: fesetround({:#x}): invalid rounding direction; ignoring.",
            round
        );
        1
    }
}

fn fegetenv(env: &mut Environment, envp: MutPtr<u32>) -> i32 {
    if envp.is_null() {
        set_errno(env, crate::libc::errno::EINVAL);
        return -1;
    }
    env.mem.write(envp, env.cpu.fpscr());
    env.mem.write(envp + 1, 0);
    0
}

fn fesetenv(env: &mut Environment, envp: ConstPtr<u32>) -> i32 {
    if envp.is_null() {
        set_errno(env, crate::libc::errno::EINVAL);
        return -1;
    }
    env.cpu.set_fpscr(env.mem.read(envp));
    0
}

// Remainder functions
fn fmod(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    set_errno(env, 0);
    let res = arg1 % arg2;
    let input_is_nan = arg1.is_nan() || arg2.is_nan();
    let input_is_inf = arg1.is_infinite() || arg2.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}
fn fmodf(env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    set_errno(env, 0);
    let res = arg1 % arg2;
    let input_is_nan = arg1.is_nan() || arg2.is_nan();
    let input_is_inf = arg1.is_infinite() || arg2.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}

fn remainder(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    set_errno(env, 0);
    scalar::remainder(arg1, arg2)
}
fn remainderf(env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    set_errno(env, 0);
    scalar::remainderf(arg1, arg2)
}

// Keep ARM32's three signed quotient bits. Reconstructing the quotient
// from (x - remainder) / y loses low bits for large ratios.
fn remquo(env: &mut Environment, x: f64, y: f64, quo: MutPtr<i32>) -> f64 {
    set_errno(env, 0);
    let (r, q) = scalar::remquo(x, y);
    if !quo.is_null() {
        env.mem.write(quo, q % 8);
    }
    r
}
fn remquof(env: &mut Environment, x: f32, y: f32, quo: MutPtr<i32>) -> f32 {
    set_errno(env, 0);
    let (r, q) = scalar::remquof(x, y);
    if !quo.is_null() {
        env.mem.write(quo, q % 8);
    }
    r
}

// BSD aliases for remainder(); still referenced by some older iOS code.
fn drem(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    remainder(env, arg1, arg2)
}
fn dremf(env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    remainderf(env, arg1, arg2)
}

// Maximum, minimum and positive difference functions
fn fdim(_env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    scalar::fdim(arg1, arg2)
}
fn fdimf(_env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    scalar::fdimf(arg1, arg2)
}
fn fmax(_env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    arg1.max(arg2)
}
fn fmaxf(_env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    arg1.max(arg2)
}
fn fmin(_env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    arg1.min(arg2)
}
fn fminf(_env: &mut Environment, arg1: f32, arg2: f32) -> f32 {
    arg1.min(arg2)
}

fn nearbyintf(env: &mut Environment, arg: f32) -> f32 {
    // nearbyint() rounds using the current rounding mode but never raises
    // the inexact exception; we do not model that exception anyway, so it
    // behaves the same as rintf(). (C99 7.20.6.3)
    set_errno(env, 0);
    rintf(env, arg)
}

fn nearbyint(env: &mut Environment, arg: f64) -> f64 {
    set_errno(env, 0);
    rint(env, arg)
}

fn llroundf(env: &mut Environment, arg: f32) -> i64 {
    // Per the C standard (C99 7.20.6.5), llround rounds its argument to the
    // nearest integer, halfway cases away from zero, regardless of the
    // current rounding mode. The result is saturated on overflow because a
    // domain error would need FE_INVALID handling we do not model.
    set_errno(env, 0);
    llround_impl(arg as f64)
}

fn llround(env: &mut Environment, arg: f64) -> i64 {
    set_errno(env, 0);
    llround_impl(arg)
}

fn llround_impl(arg: f64) -> i64 {
    if arg.is_nan() {
        // Domain error; the standard leaves the returned value unspecified.
        return 0;
    }
    // f64::round rounds halfway cases away from zero, which is exactly the
    // llround rule. Clamp so huge inputs saturate instead of wrapping.
    arg.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64
}

fn rintf(env: &mut Environment, arg: f32) -> f32 {
    set_errno(env, 0);
    let res = match current_rounding_direction(env) {
        FE_TONEAREST => arg.round_ties_even(),
        FE_TOWARDZERO => arg.trunc(),
        FE_UPWARD => arg.ceil(),
        FE_DOWNWARD => arg.floor(),
        other => {
            log!(
                "Warning: rint/nearbyint: unknown rounding mode {}; defaulting to round-to-nearest.",
                other
            );
            arg.round_ties_even()
        }
    };
    let input_is_nan = arg.is_nan();
    let input_is_inf = arg.is_infinite();
    if res.is_nan() && !input_is_nan {
        set_errno(env, crate::libc::errno::EDOM);
    } else if res.is_infinite() && !input_is_inf && !input_is_nan {
        set_errno(env, crate::libc::errno::ERANGE);
    }
    res
}

// Other
fn nan(env: &mut Environment, arg: ConstPtr<u8>) -> f64 {
    // C99 7.12.11: the sequence pointed to by `arg` is a taggponent —
    // hexadecimal digits (case-insensitive, possibly with a leading '0x')
    // forming the significand bits of the quiet NaN. Empty string means
    // an unspecified taggponent. We don't model the bit pattern beyond
    // returning a quiet NaN, but we must not panic on non-empty tags.
    let tag = env.mem.cstr_at_utf8(arg).unwrap_or_default().to_owned();
    if !tag.is_empty() {
        log_dbg!("nan(\"{tag}\"): taggponent ignored, returning quiet NaN");
    }
    f64::NAN
}

// nanf() is the float counterpart of nan().
fn nanf(env: &mut Environment, arg: ConstPtr<u8>) -> f32 {
    nan(env, arg) as f32
}

// Cube root. Unlike pow(x, 1.0/3.0), cbrt() is exact at +/-1.0 and 0.0,
// and it is odd: cbrt(-x) == -cbrt(x). We compute the magnitude via a
// Newton-Raphson iteration on a scaled argument to avoid pow()'s
// intermediate overflow for extreme inputs (C99 7.12.7.1).
fn cbrt(_env: &mut Environment, arg: f64) -> f64 {
    if !arg.is_finite() || arg == 0.0 {
        return arg; // ±0.0, ±inf, NaN pass through
    }
    let sign = arg.signum();
    let magnitude = cbrt_magnitude(arg.abs());
    sign * magnitude
}

fn cbrtf(env: &mut Environment, arg: f32) -> f32 {
    cbrt(env, arg as f64) as f32
}

// cbrt() of a positive, finite value, using exponent folding so the
// Newton iteration always starts in [1, 8) and converges in a few steps.
fn cbrt_magnitude(a: f64) -> f64 {
    debug_assert!(a.is_finite() && a > 0.0);
    // Split off a multiple of 8 so the scaled argument lies in [1, 8).
    let e = (a.log2().floor() / 3.0).floor() as i32;
    let scaled = a * 2f64.powi(-3 * e);
    // Initial guess: cubic through (1,1) and (8,2) on the log scale.
    let mut r = 0.5 * scaled + 0.5;
    for _ in 0..4 {
        r = (2.0 * r + scaled / (r * r)) / 3.0;
    }
    r * 2f64.powi(e)
}

fn hypot(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    if arg1.is_infinite() {
        return f64::INFINITY;
    }
    sqrt(env, arg1 * arg1 + arg2 * arg2)
}

fn hypotf(env: &mut Environment, arg1: f64, arg2: f64) -> f64 {
    if arg1.is_infinite() {
        return f64::INFINITY;
    }
    sqrt(env, arg1 * arg1 + arg2 * arg2)
}

/// This alias is for readability, POSIX just uses `int`.
type GuestFPCategory = i32;
const FP_NAN: GuestFPCategory = 1;
const FP_INFINITE: GuestFPCategory = 2;
const FP_ZERO: GuestFPCategory = 3;
const FP_NORMAL: GuestFPCategory = 4;
const FP_SUBNORMAL: GuestFPCategory = 5;

fn __fpclassifyf(_env: &mut Environment, arg: f32) -> GuestFPCategory {
    match arg.classify() {
        FpCategory::Nan => FP_NAN,
        FpCategory::Infinite => FP_INFINITE,
        FpCategory::Zero => FP_ZERO,
        FpCategory::Normal => FP_NORMAL,
        FpCategory::Subnormal => FP_SUBNORMAL,
    }
}

fn __fpclassifyd(_env: &mut Environment, arg: f64) -> GuestFPCategory {
    match arg.classify() {
        FpCategory::Nan => FP_NAN,
        FpCategory::Infinite => FP_INFINITE,
        FpCategory::Zero => FP_ZERO,
        FpCategory::Normal => FP_NORMAL,
        FpCategory::Subnormal => FP_SUBNORMAL,
    }
}

// The isfinite/isnormal/signbit macros on Darwin expand to these helpers
// for each width. signbit() is true even for -0.0 and negative NaN.
fn __isfinitef(_env: &mut Environment, arg: f32) -> i32 {
    arg.is_finite() as i32
}
fn __isfinited(_env: &mut Environment, arg: f64) -> i32 {
    arg.is_finite() as i32
}
fn __isnormalf(_env: &mut Environment, arg: f32) -> i32 {
    arg.is_normal() as i32
}
fn __isnormald(_env: &mut Environment, arg: f64) -> i32 {
    arg.is_normal() as i32
}
fn __signbitf(_env: &mut Environment, arg: f32) -> i32 {
    arg.is_sign_negative() as i32
}
fn __signbitd(_env: &mut Environment, arg: f64) -> i32 {
    arg.is_sign_negative() as i32
}

// Type-specific classification helpers from `<math.h>`. The standard
// `isnan`/`isinf` macros on Apple platforms (and glibc) expand to these
// underlying functions: `__isnanf`/`__isnand` for NaN tests and
// `__isinff`/`__isinfd` for infinity tests. Each returns a C `int`:
// `__isnan*` returns nonzero (1) for NaN, otherwise 0; `__isinf*` returns
// 1 for +inf, -1 for -inf, otherwise 0. See the `math.h` declarations
// `extern int __isnanf(float)`, `extern int __isnand(double)`,
// `extern int __isinff(float)`, `extern int __isinfd(double)`.
fn __isnanf(_env: &mut Environment, arg: f32) -> i32 {
    arg.is_nan() as i32
}

fn __isnand(_env: &mut Environment, arg: f64) -> i32 {
    arg.is_nan() as i32
}

fn __isinff(_env: &mut Environment, arg: f32) -> i32 {
    if arg.is_infinite() {
        if arg.is_sign_positive() {
            1
        } else {
            -1
        }
    } else {
        0
    }
}

fn __isinfd(_env: &mut Environment, arg: f64) -> i32 {
    if arg.is_infinite() {
        if arg.is_sign_positive() {
            1
        } else {
            -1
        }
    } else {
        0
    }
}

// 64-bit integer operations from the compiler runtime

// __udivdi3: unsigned long long / unsigned long long
fn __udivdi3(_env: &mut Environment, a: u64, b: u64) -> u64 {
    a.checked_div(b).unwrap_or_else(|| {
        log!("Warning: __udivdi3 division by zero!");
        0
    })
}

// __umoddi3: unsigned long long % unsigned long long
fn __umoddi3(_env: &mut Environment, a: u64, b: u64) -> u64 {
    if b == 0 {
        log!("Warning: __umoddi3 modulo by zero!");
        0
    } else {
        a % b
    }
}

// __divdi3: signed long long / signed long long
fn __divdi3(_env: &mut Environment, a: i64, b: i64) -> i64 {
    if b == 0 {
        log!("Warning: __divdi3 division by zero!");
        0
    } else {
        a / b
    }
}

// __moddi3: signed long long % signed long long
fn __moddi3(_env: &mut Environment, a: i64, b: i64) -> i64 {
    if b == 0 {
        log!("Warning: __moddi3 modulo by zero!");
        0
    } else {
        a % b
    }
}

// __udivsi3: unsigned int / unsigned int
fn __udivsi3(_env: &mut Environment, a: u32, b: u32) -> u32 {
    a.checked_div(b).unwrap_or_else(|| {
        log!("Warning: __udivsi3 division by zero!");
        0
    })
}

// __umodsi3: unsigned int % unsigned int
fn __umodsi3(_env: &mut Environment, a: u32, b: u32) -> u32 {
    if b == 0 {
        log!("Warning: __umodsi3 modulo by zero!");
        0
    } else {
        a % b
    }
}

// compiler-rt builtins for signed 32-bit integer division and modulo. These
// are emitted by older Apple compilers when no native ARM `sdiv`/`udiv`
// instruction is available (e.g. armv6 or armv7 without `idiv`).

// __divsi3: signed int / signed int
fn __divsi3(_env: &mut Environment, a: i32, b: i32) -> i32 {
    if b == 0 {
        log!("Warning: __divsi3 division by zero!");
        0
    } else {
        // Use wrapping_div so that i32::MIN / -1 doesn't panic in debug
        // builds; compiler-rt itself defines this case as undefined.
        a.wrapping_div(b)
    }
}

// __modsi3: signed int % signed int
fn __modsi3(_env: &mut Environment, a: i32, b: i32) -> i32 {
    if b == 0 {
        log!("Warning: __modsi3 modulo by zero!");
        0
    } else {
        a.wrapping_rem(b)
    }
}

// __divmodsi4: signed int / signed int, with remainder. Returns the quotient
// and stores the remainder at `*rem`.
fn __divmodsi4(env: &mut Environment, a: i32, b: i32, rem: MutPtr<i32>) -> i32 {
    if b == 0 {
        log!("Warning: __divmodsi4 division by zero!");
        if !rem.is_null() {
            env.mem.write(rem, 0);
        }
        0
    } else {
        let q = a.wrapping_div(b);
        let r = a.wrapping_rem(b);
        if !rem.is_null() {
            env.mem.write(rem, r);
        }
        q
    }
}

// __udivmodsi4: unsigned int / unsigned int, with remainder.
fn __udivmodsi4(env: &mut Environment, a: u32, b: u32, rem: MutPtr<u32>) -> u32 {
    if b == 0 {
        log!("Warning: __udivmodsi4 division by zero!");
        if !rem.is_null() {
            env.mem.write(rem, 0);
        }
        0
    } else {
        if !rem.is_null() {
            env.mem.write(rem, a % b);
        }
        a / b
    }
}

// compiler-rt builtins for 64-bit integer to floating-point conversion. These
// are emitted by ARM compilers because the hardware has no instruction that
// converts a 64-bit integer to a float in one step.

// __floatdisf: signed long long -> float
fn __floatdisf(_env: &mut Environment, a: i64) -> f32 {
    a as f32
}

// __floatundisf: unsigned long long -> float
fn __floatundisf(_env: &mut Environment, a: u64) -> f32 {
    a as f32
}

// __floatdidf: signed long long -> double
fn __floatdidf(_env: &mut Environment, a: i64) -> f64 {
    a as f64
}

// __floatundidf: unsigned long long -> double
fn __floatundidf(_env: &mut Environment, a: u64) -> f64 {
    a as f64
}

// Compiler-rt float-to-int conversion builtins. ARM has no single-instruction
// path for converting an IEEE 754 float / double to a 64-bit integer, so the
// older Apple toolchains lower these casts to library calls. Rust's `as` cast
// matches the LLVM compiler-rt semantics: NaN converts to 0, values outside
// the destination range saturate.

// __fixsfdi: float -> signed long long
fn __fixsfdi(_env: &mut Environment, a: f32) -> i64 {
    a as i64
}

// __fixunssfdi: float -> unsigned long long
fn __fixunssfdi(_env: &mut Environment, a: f32) -> u64 {
    a as u64
}

// __fixdfdi: double -> signed long long
fn __fixdfdi(_env: &mut Environment, a: f64) -> i64 {
    a as i64
}

// __fixunsdfdi: double -> unsigned long long
fn __fixunsdfdi(_env: &mut Environment, a: f64) -> u64 {
    a as u64
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(__divmodsi4(_, _, _)),
    export_c_func!(__udivmodsi4(_, _, _)),
    export_c_func!(abs(_)),
    export_c_func!(fabs(_)),
    export_c_func!(fabsf(_)),
    // Trigonometric functions
    export_c_func!(sin(_)),
    export_c_func!(sincos(_, _, _)),
    export_c_func!(sincosf(_, _, _)),
    export_c_func!(__sincosf_stret(_)),
    export_c_func!(__sincos_stret(_)),
    export_c_func!(sinf(_)),
    export_c_func!(cos(_)),
    export_c_func!(cosf(_)),
    export_c_func!(tan(_)),
    export_c_func!(tanf(_)),
    export_c_func!(asin(_)),
    export_c_func!(asinf(_)),
    export_c_func!(acos(_)),
    export_c_func!(acosf(_)),
    export_c_func!(atan(_)),
    export_c_func!(atanf(_)),
    export_c_func!(atan2(_, _)),
    export_c_func!(atan2f(_, _)),
    // `long double` is binary64 in the 32-bit iOS ABI
    export_c_func_aliased!("fabsl", fabs(_)),
    export_c_func_aliased!("sinl", sin(_)),
    export_c_func_aliased!("cosl", cos(_)),
    export_c_func_aliased!("tanl", tan(_)),
    export_c_func_aliased!("asinl", asin(_)),
    export_c_func_aliased!("acosl", acos(_)),
    export_c_func_aliased!("atanl", atan(_)),
    export_c_func_aliased!("atan2l", atan2(_, _)),
    export_c_func_aliased!("sinhl", sinh(_)),
    export_c_func_aliased!("coshl", cosh(_)),
    export_c_func_aliased!("tanhl", tanh(_)),
    export_c_func_aliased!("asinhl", asinh(_)),
    export_c_func_aliased!("acoshl", acosh(_)),
    export_c_func_aliased!("atanhl", atanh(_)),
    export_c_func_aliased!("expl", exp(_)),
    export_c_func_aliased!("exp2l", exp2(_)),
    export_c_func_aliased!("expm1l", expm1(_)),
    export_c_func_aliased!("logl", log(_)),
    export_c_func_aliased!("log1pl", log1p(_)),
    export_c_func_aliased!("log2l", log2(_)),
    export_c_func_aliased!("log10l", log10(_)),
    export_c_func_aliased!("powl", pow(_, _)),
    export_c_func_aliased!("sqrtl", sqrt(_)),
    export_c_func_aliased!("cbrtl", cbrt(_)),
    export_c_func_aliased!("hypotl", hypot(_, _)),
    export_c_func_aliased!("fmal", fma(_, _, _)),
    export_c_func_aliased!("ceill", ceil(_)),
    export_c_func_aliased!("floorl", floor(_)),
    export_c_func_aliased!("roundl", round(_)),
    export_c_func_aliased!("truncl", trunc(_)),
    export_c_func_aliased!("rintl", rint(_)),
    export_c_func_aliased!("nearbyintl", nearbyint(_)),
    export_c_func_aliased!("lroundl", lround(_)),
    export_c_func_aliased!("llroundl", llround(_)),
    export_c_func_aliased!("fmodl", fmod(_, _)),
    export_c_func_aliased!("remainderl", remainder(_, _)),
    export_c_func_aliased!("fmaxl", fmax(_, _)),
    export_c_func_aliased!("fminl", fmin(_, _)),
    export_c_func_aliased!("ldexpl", ldexp(_, _)),
    export_c_func_aliased!("frexpl", frexp(_, _)),
    export_c_func_aliased!("modfl", modf(_, _)),
    export_c_func_aliased!("logbl", logb(_)),
    // Hyperbolic functions
    export_c_func!(sinh(_)),
    export_c_func!(sinhf(_)),
    export_c_func!(cosh(_)),
    export_c_func!(coshf(_)),
    export_c_func!(tanh(_)),
    export_c_func!(tanhf(_)),
    export_c_func!(asinh(_)),
    export_c_func!(asinhf(_)),
    export_c_func!(acosh(_)),
    export_c_func!(acoshf(_)),
    export_c_func!(atanh(_)),
    export_c_func!(atanhf(_)),
    // Exponential and logarithmic functions
    export_c_func!(log(_)),
    export_c_func!(logf(_)),
    export_c_func!(log1p(_)),
    export_c_func!(log1pf(_)),
    export_c_func!(log2(_)),
    export_c_func!(log2f(_)),
    export_c_func!(log10(_)),
    export_c_func!(log10f(_)),
    export_c_func!(exp(_)),
    export_c_func!(expf(_)),
    // Apple's libm exports __exp10 and __exp10f; Mach-O prepends one
    // underscore.
    export_c_func_aliased!("__exp10", exp10_impl(_)),
    export_c_func_aliased!("__exp10f", exp10f_impl(_)),
    export_c_func!(expm1(_)),
    export_c_func!(expm1f(_)),
    export_c_func!(exp2(_)),
    export_c_func!(exp2f(_)),
    export_c_func!(ilogb(_)),
    export_c_func!(ilogbf(_)),
    export_c_func!(logb(_)),
    export_c_func!(logbf(_)),
    // ARM32 long and int exponents have the same ABI.
    export_c_func_aliased!("scalbn", ldexp(_, _)),
    export_c_func_aliased!("scalbnf", ldexpf(_, _)),
    export_c_func_aliased!("scalbln", ldexp(_, _)),
    export_c_func_aliased!("scalblnf", ldexpf(_, _)),
    export_c_func!(ldexp(_, _)),
    export_c_func!(ldexpf(_, _)),
    export_c_func!(frexpf(_, _)),
    export_c_func!(frexp(_, _)),
    // Power functions
    export_c_func!(pow(_, _)),
    export_c_func!(powf(_, _)),
    export_c_func!(sqrt(_)),
    export_c_func!(sqrtf(_)),
    export_c_func!(fma(_, _, _)),
    export_c_func!(fmaf(_, _, _)),
    // Nearest integer functions
    export_c_func!(ceil(_)),
    export_c_func!(ceilf(_)),
    export_c_func!(floor(_)),
    export_c_func!(floorf(_)),
    export_c_func!(round(_)),
    export_c_func!(roundf(_)),
    export_c_func!(lround(_)),
    export_c_func!(lroundf(_)),
    export_c_func!(llround(_)),
    export_c_func!(llroundf(_)),
    export_c_func!(trunc(_)),
    export_c_func!(truncf(_)),
    export_c_func!(modf(_, _)),
    export_c_func!(modff(_, _)),
    export_c_func!(rint(_)),
    export_c_func!(lrint(_)),
    export_c_func!(lrintf(_)),
    export_c_func!(llrint(_)),
    export_c_func!(llrintf(_)),
    // Rounding direction
    export_c_func!(fegetround()),
    export_c_func!(fesetround(_)),
    export_c_func!(fegetenv(_)),
    export_c_func!(fesetenv(_)),
    // Remainder functions
    export_c_func!(fmod(_, _)),
    export_c_func!(fmodf(_, _)),
    export_c_func!(remainder(_, _)),
    export_c_func!(remainderf(_, _)),
    export_c_func!(remquo(_, _, _)),
    export_c_func!(remquof(_, _, _)),
    export_c_func!(drem(_, _)),
    export_c_func!(dremf(_, _)),
    // Maximum, minimum and positive difference functions
    export_c_func!(fmax(_, _)),
    export_c_func!(fmaxf(_, _)),
    export_c_func!(fmin(_, _)),
    export_c_func!(fminf(_, _)),
    export_c_func!(fdim(_, _)),
    export_c_func!(fdimf(_, _)),
    // Other
    export_c_func!(rintf(_)),
    export_c_func!(nearbyint(_)),
    export_c_func!(nearbyintf(_)),
    export_c_func!(nan(_)),
    export_c_func!(nanf(_)),
    export_c_func!(hypot(_, _)),
    export_c_func!(hypotf(_, _)),
    export_c_func!(cbrt(_)),
    export_c_func!(cbrtf(_)),
    export_c_func!(__fpclassifyf(_)),
    export_c_func!(__fpclassifyd(_)),
    export_c_func!(__isfinitef(_)),
    export_c_func!(__isfinited(_)),
    export_c_func!(__isnormalf(_)),
    export_c_func!(__isnormald(_)),
    export_c_func!(__signbitf(_)),
    export_c_func!(__signbitd(_)),
    export_c_func!(__isnanf(_)),
    export_c_func!(__isnand(_)),
    export_c_func!(__isinff(_)),
    export_c_func!(__isinfd(_)),
    export_c_func!(__udivdi3(_, _)),
    export_c_func!(__umoddi3(_, _)),
    export_c_func!(__divdi3(_, _)),
    export_c_func!(__moddi3(_, _)),
    export_c_func!(__udivsi3(_, _)),
    export_c_func!(__umodsi3(_, _)),
    export_c_func!(__divsi3(_, _)),
    export_c_func!(__modsi3(_, _)),
    export_c_func!(__floatdisf(_)),
    export_c_func!(__floatundisf(_)),
    export_c_func!(__floatdidf(_)),
    export_c_func!(__floatundidf(_)),
    export_c_func!(__fixsfdi(_)),
    export_c_func!(__fixunssfdi(_)),
    export_c_func!(__fixdfdi(_)),
    export_c_func!(__fixunsdfdi(_)),
];

/// `<fenv.h>` constants.
///
/// Per Apple's `fenv.h`, `FE_DFL_ENV` is a macro defined as
/// `((const fenv_t *)&_FE_DFL_ENV)`, where `_FE_DFL_ENV` is the
/// C-level external sentinel object. With the Mach-O assembler's
/// leading-underscore convention this becomes the dynamic-loader
/// symbol `__FE_DFL_ENV` (two leading underscores). See
/// <https://developer.apple.com/documentation/kernel/fenv_h> and
/// the Open Group `fenv.h` reference
/// <https://pubs.opengroup.org/onlinepubs/9699919799/basedefs/fenv.h.html>.
///
/// PomeHLE exposes an 8-byte ARMv7 `fenv_t` containing `__fpscr` and a
/// reserved word. The zero-filled `FE_DFL_ENV` therefore selects the default
/// FPSCR environment with round-to-nearest and all exception flags clear.
pub const CONSTANTS: ConstantExports = &[(
    "__FE_DFL_ENV",
    HostConstant::Custom(|env| {
        let p: crate::mem::MutPtr<u64> = env.mem.alloc(8).cast();
        env.mem.write(p, 0u64);
        crate::mem::Ptr::from_bits(p.to_bits())
    }),
)];

#[test]
fn darwin_exponents_and_positive_difference() {
    for x in [0.0, -0.0, f64::NAN] {
        assert_eq!(scalar::ilogb(x), i32::MIN);
        assert_eq!(scalar::ilogbf(x as f32), i32::MIN);
    }
    assert_eq!(scalar::ilogb(f64::NEG_INFINITY), i32::MAX);
    assert_eq!(scalar::ilogbf(f32::INFINITY), i32::MAX);
    assert_eq!(scalar::ilogb(f64::from_bits(1)), -1074);
    assert_eq!(scalar::ilogbf(f32::from_bits(1)), -149);
    assert_eq!(scalar::fdim(f64::INFINITY, f64::INFINITY).to_bits(), 0);
    assert_eq!(scalar::fdimf(-0.0, 0.0).to_bits(), 0);
    assert!(scalar::fdim(f64::NAN, 1.0).is_nan());
    assert!(scalar::fdimf(1.0, f32::NAN).is_nan());
}

#[test]
fn ieee_remainder_and_quotient_bits() {
    let large = (1u128 << 80) as f64;
    for (x, y, r, low) in [
        (5.0, 2.0, 1.0f64, 2),
        (7.0, 2.0, -1.0, 4),
        (7.0, -2.0, -1.0, -4),
        (-7.0, -2.0, 1.0, 4),
        (-4.0, 2.0, -0.0, -2),
        (large, 3.0, 1.0, 5),
        (-large, 3.0, -1.0, -5),
    ] {
        let (rem, q) = scalar::remquo(x, y);
        let (remf, qf) = scalar::remquof(x as f32, y as f32);
        assert_eq!(q % 8, low);
        assert_eq!(qf % 8, low);
        assert_eq!(rem.to_bits(), r.to_bits());
        assert_eq!(remf.to_bits(), (r as f32).to_bits());
        assert_eq!(scalar::remainder(x, y).to_bits(), rem.to_bits());
        assert_eq!(
            scalar::remainderf(x as f32, y as f32).to_bits(),
            remf.to_bits()
        );
    }
    assert!(scalar::remainder(1.0, 0.0).is_nan());
    assert!(scalar::remainderf(f32::INFINITY, 2.0).is_nan());
}

#[test]
fn binary_math_ieee_edges() {
    use self::scalar::{frexp, frexpf, ldexp, ldexpf, logb, modf, modff};
    assert_eq!(ldexp(f64::from_bits(1), 1074), 1.0);
    assert_eq!(ldexpf(f32::from_bits(1), 149), 1.0);
    assert_eq!(ldexp(-0.0, i32::MAX).to_bits(), (-0.0f64).to_bits());
    assert_eq!(ldexpf(f32::NEG_INFINITY, i32::MIN), f32::NEG_INFINITY);
    assert_eq!(modf(f64::NEG_INFINITY).0.to_bits(), (-0.0f64).to_bits());
    assert_eq!(modff(-1.0).0.to_bits(), (-0.0f32).to_bits());
    assert_eq!(logb(f64::from_bits(1024.0f64.to_bits() - 1)), 9.0);
    assert_eq!(logb(f64::from_bits(1)), -1074.0);
    assert!(frexp(f64::NAN).0.is_nan());
    assert_eq!(frexpf(f32::INFINITY).0, f32::INFINITY);
    for x in [f64::from_bits(1), f64::MIN_POSITIVE, f64::MAX, -f64::MAX] {
        let (m, e) = frexp(x);
        assert!((0.5..1.0).contains(&m.abs()));
        assert_eq!(ldexp(m, e).to_bits(), x.to_bits());
    }
    for x in [f32::from_bits(1), f32::MIN_POSITIVE, f32::MAX, -f32::MAX] {
        let (m, e) = frexpf(x);
        assert!((0.5..1.0).contains(&m.abs()));
        assert_eq!(ldexpf(m, e).to_bits(), x.to_bits());
    }
}
