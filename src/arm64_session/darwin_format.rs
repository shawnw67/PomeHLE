// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Byte-oriented Darwin ARM64 printf arguments. Each promoted scalar uses
//! one eight-byte stack slot, including the int operands of '*' directives.
use crate::mem64::Mem64;

pub(crate) const STRING_LIMIT: usize = super::LIBC_LENGTH_LIMIT as usize;

struct Output {
    bytes: Vec<u8>,
    limit: usize,
    count: usize,
}

impl Output {
    fn push(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(self.limit - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..n]);
        self.count = self.count.saturating_add(bytes.len());
    }

    fn repeat(&mut self, byte: u8, count: usize) {
        let n = count.min(self.limit - self.bytes.len());
        self.bytes.resize(self.bytes.len() + n, byte);
        self.count = self.count.saturating_add(count);
    }
}

fn number(input: &mut &[u8]) -> usize {
    let mut n = 0usize;
    while let [digit @ b'0'..=b'9', rest @ ..] = *input {
        n = n.saturating_mul(10).saturating_add((digit - b'0') as usize);
        *input = rest;
    }
    n.min(i32::MAX as usize)
}

// Read at most the precision, even for non-NUL terminated buffers. Only
// keep bytes that can reach the output. The length also determines padding.
fn string(mem: &Mem64, mut addr: u64, max: usize, keep: usize) -> (Vec<u8>, usize) {
    let mut value = Output {
        bytes: Vec::new(),
        limit: keep,
        count: 0,
    };
    if addr == 0 {
        value.push(&b"(null)"[..max.min(6)]);
    } else {
        while value.count < max {
            let Some(chunk) = mem.page_tail(addr) else {
                break;
            };
            let chunk = &chunk[..chunk.len().min(max - value.count)];
            if let Some(end) = chunk.iter().position(|&c| c == 0) {
                value.push(&chunk[..end]);
                break;
            }
            if chunk.is_empty() {
                break;
            }
            value.push(chunk);
            let Some(next) = addr.checked_add(chunk.len() as u64) else {
                break;
            };
            addr = next;
        }
    }
    (value.bytes, value.count)
}

// No binary64 fraction needs more than 1074 decimal places. Larger
// precisions add only zeros, counted/padded separately before the exponent.
fn float(x: f64, kind: u8, alternate: bool, precision: Option<usize>) -> (Vec<u8>, usize) {
    const EXACT: usize = 1074;
    let precision_arg = precision.map_or(-1, |p| p.min(EXACT) as i32);
    let extra = if x.is_finite() && (alternate || !matches!(kind, b'g' | b'G')) {
        precision.unwrap_or(0).saturating_sub(EXACT)
    } else {
        0
    };
    let mut out = [0u8; 1536];
    let mut spec = *b"%#.*f\0";
    // Generate a single typed directive. Never forward a guest format,
    // guest pointer, length modifier, or width to the host's varargs ABI.
    assert!(b"fFeEgGaA".contains(&kind));
    spec[4] = kind;
    let begin = usize::from(!alternate);
    spec[begin] = b'%';
    extern "C" {
        #[cfg_attr(windows, link_name = "_snprintf")]
        fn snprintf(dst: *mut std::ffi::c_char, n: usize, fmt: *const std::ffi::c_char, ...)
            -> i32;
    }
    // SAFETY: the generated format consumes one c_int and one double.
    // The output buffer holds the largest finite f64 plus EXACT decimals.
    let n = unsafe {
        snprintf(
            out.as_mut_ptr().cast(),
            out.len(),
            spec[begin..].as_ptr().cast(),
            precision_arg,
            x,
        )
    };
    (out.get(..n as usize).unwrap_or_default().to_vec(), extra)
}

// Keep format literals byte-exact, including non-UTF-8 game encodings.
pub(super) fn read_format(mem: &Mem64, address: u64) -> Option<Vec<u8>> {
    const MAX_FORMAT: usize = 1024 * 1024;
    if address == 0 {
        return None;
    }
    let (bytes, len) = string(mem, address, MAX_FORMAT, MAX_FORMAT);
    (len < MAX_FORMAT && mem.read_u8(address.checked_add(len as u64)?) == Some(0)).then_some(bytes)
}

// For fortified calls, object_size is independent of snprintf's requested
// length. Never write even the terminator when the object is too small.
pub(super) fn write_buffer(
    mem: &mut Mem64,
    destination: u64,
    requested: Option<u64>,
    object_size: u64,
    format_ptr: u64,
    args: u64,
) -> Result<i32, String> {
    let size = requested.unwrap_or(object_size);
    if size > object_size {
        return Err(format!(
            "guest snprintf length {size} exceeds object size {object_size}"
        ));
    }
    let Some(fmt) = read_format(mem, format_ptr) else {
        return Ok(-1);
    };
    let capacity = size.saturating_sub(1);
    let Some((mut bytes, count)) = format(
        mem,
        &fmt,
        stack_args(mem, args),
        capacity.min(super::LIBC_LENGTH_LIMIT) as usize,
        None,
    ) else {
        return Ok(-1);
    };
    if requested.is_none() && count as u64 >= object_size {
        return Err(format!(
            "guest sprintf needs {count} bytes plus NUL in {object_size}-byte object"
        ));
    }
    if super::env_present("POMEHLE_ARM64_UNKNOWN_TRACE") {
        eprintln!(
            "[arm64 printf] size={size} format={:?} -> {:?} ({count})",
            String::from_utf8_lossy(&fmt),
            String::from_utf8_lossy(&bytes)
        );
    }
    if count > i32::MAX as usize || bytes.len() as u64 != capacity.min(count as u64) {
        return Ok(-1);
    }
    if size != 0 {
        bytes.push(0);
        if destination == 0
            || destination.checked_add(bytes.len() as u64).is_none()
            || mem.write_bytes(destination, &bytes).is_none()
        {
            return Ok(-1);
        }
    }
    Ok(count as i32)
}

pub(crate) fn stack_args(mem: &Mem64, address: u64) -> impl Fn(usize) -> u64 + '_ {
    move |index| {
        (index as u64)
            .checked_mul(8)
            .and_then(|offset| address.checked_add(offset))
            .and_then(|ptr| mem.read_u64(ptr))
            .unwrap_or(0)
    }
}

// A decimal without '$' belongs to the flags or width. Leave it unconsumed.
fn position(input: &mut &[u8]) -> Option<usize> {
    let mut tail = *input;
    let n = number(&mut tail);
    if tail.len() == input.len() {
        return None;
    }
    *input = tail.strip_prefix(b"$")?;
    Some(n)
}

fn push_utf16(out: &mut Output, units: impl IntoIterator<Item = u16>) {
    for c in char::decode_utf16(units) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        out.push(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
}

// NSString %S is a NUL-terminated array of unichar, not host wchar_t.
// Count UTF-16 units for alignment, then stream UTF-8 into the bounded sink.
fn wide_string(out: &mut Output, mem: &Mem64, addr: u64, width: usize, left: bool) {
    let units = (0..STRING_LIMIT / 2)
        .map_while(|i| mem.read_u16(addr.checked_add(2 * i as u64)?))
        .take_while(|&u| u != 0);
    let padding = width - units.clone().take(width).count();
    if !left {
        out.repeat(b' ', padding);
    }
    push_utf16(out, units);
    if left {
        out.repeat(b' ', padding);
    }
}

struct Directive<'a> {
    argument: Option<usize>,
    flags: &'a [u8],
    left: bool,
    width: usize,
    precision: Option<usize>,
    length: &'a [u8],
    kind: u8,
}

fn directive<'a>(
    input: &mut &'a [u8],
    mut slot: impl FnMut(Option<usize>) -> u64,
) -> Option<Directive<'a>> {
    let mut format = *input;
    let argument = position(&mut format);
    let n = format.iter().take_while(|ch| b"-+ 0#".contains(ch)).count();
    let flags = &format[..n];
    format = &format[n..];
    let mut left = flags.contains(&b'-');
    let width = if let Some(rest) = format.strip_prefix(b"*") {
        format = rest;
        let w = slot(position(&mut format)) as i32;
        left |= w < 0;
        w.unsigned_abs() as usize
    } else {
        number(&mut format)
    };
    let precision = if let Some(rest) = format.strip_prefix(b".") {
        format = rest;
        if let Some(rest) = format.strip_prefix(b"*") {
            format = rest;
            usize::try_from(slot(position(&mut format)) as i32).ok()
        } else {
            Some(number(&mut format))
        }
    } else {
        None
    };
    let length = [
        b"hh".as_slice(),
        b"ll",
        b"h",
        b"l",
        b"j",
        b"z",
        b"t",
        b"q",
        b"L",
    ]
    .into_iter()
    .find(|m| format.starts_with(m))
    .unwrap_or_default();
    format = &format[length.len()..];
    let (&kind, rest) = format.split_first()?;
    *input = rest;

    Some(Directive {
        argument,
        flags,
        left,
        width,
        precision,
        length,
        kind,
    })
}

// Preflight only numbered formats. POSIX requires every position through
// the highest one to be used, including dynamic width and precision.
// Parse with a recording callback so a malformed '*' cannot read the stack.
fn valid_positions(mut input: &[u8]) -> bool {
    let mut seen = Vec::new();
    let mut sequential = false;
    let mut invalid = false;
    let limit = input.len();
    let mut record = |position| {
        match position {
            None => sequential = true,
            Some(n) if n > 0 && n <= limit => {
                if n > seen.len() {
                    seen.resize(n, false);
                }
                seen[n - 1] = true;
            }
            _ => invalid = true,
        }
        0u64
    };
    while let Some(at) = input.iter().position(|&b| b == b'%') {
        input = &input[at + 1..];
        if let Some(rest) = input.strip_prefix(b"%") {
            input = rest;
            continue;
        }
        let Some(spec) = directive(&mut input, &mut record) else {
            break;
        };
        record(spec.argument);
    }
    !invalid && (seen.is_empty() || (!sequential && seen.iter().all(|&x| x)))
}

pub(crate) fn format(
    mem: &Mem64,
    mut format: &[u8],
    read: impl Fn(usize) -> u64,
    limit: usize,
    objc: Option<&crate::objc64::Objc64Runtime>,
) -> Option<(Vec<u8>, usize)> {
    if format.contains(&b'$') && !valid_positions(format) {
        return None;
    }
    let mut next = 0;
    let mut slot = |position: Option<usize>| {
        let index = match position {
            Some(n) => n - 1,
            None => {
                next += 1;
                next - 1
            }
        };
        read(index)
    };
    let mut high_surrogate = None;
    let mut result = Output {
        bytes: Vec::new(),
        count: 0,
        limit,
    };
    while let Some((&byte, rest)) = format.split_first() {
        // Foundation rejects truncated results. Only C snprintf needs the
        // would-have-written byte count once the destination has filled.
        if objc.is_some() && result.count > result.limit {
            break;
        }
        format = rest;
        let spec = if byte != b'%' {
            None
        } else if let Some(rest) = format.strip_prefix(b"%") {
            format = rest;
            None
        } else {
            let spec = directive(&mut format, &mut slot);
            if spec.is_none() {
                format = &[];
            }
            spec
        };
        // Each %C contributes one UTF-16 code unit. Decode after joining
        // adjacent units so a surrogate pair produces a single scalar.
        if objc.is_some() {
            if let Some(Directive {
                kind: b'C',
                argument,
                ..
            }) = spec
            {
                let unit = slot(argument) as u16;
                if (0xd800..=0xdbff).contains(&unit) {
                    if high_surrogate.replace(unit).is_some() {
                        result.push("\u{fffd}".as_bytes());
                    }
                } else {
                    push_utf16(&mut result, high_surrogate.take().into_iter().chain([unit]));
                }
                continue;
            }
            if high_surrogate.take().is_some() {
                result.push("\u{fffd}".as_bytes());
            }
        }
        let Some(Directive {
            argument,
            flags,
            left,
            width,
            precision,
            length,
            kind,
        }) = spec
        else {
            result.push(&[byte]);
            continue;
        };
        let alt = flags.contains(&b'#');
        let mut zero = flags.contains(&b'0');
        if !(b"scdiuxXopfFeEgGaA".contains(&kind) || objc.is_some() && b"@S".contains(&kind)) {
            result.push(&[b'%', kind]);
            continue;
        }
        let raw = slot(argument);
        let mut prefix: &[u8] = b"";
        let mut leading = 0;
        let mut extra = 0;
        let mut body_size = None;
        let sign = |negative| -> &'static [u8] {
            if negative {
                b"-"
            } else if flags.contains(&b'+') {
                b"+"
            } else if flags.contains(&b' ') {
                b" "
            } else {
                b""
            }
        };
        if let (Some(runtime), b'@' | b's' | b'c' | b'S') = (objc, kind) {
            // On iOS field widths do not pad %@ or %C.
            let text = match kind {
                b'@' => {
                    result.push(runtime.format_object(mem, raw).as_bytes());
                    continue;
                }
                b'S' if raw != 0 => {
                    wide_string(&mut result, mem, raw, width, left);
                    continue;
                }
                b'c' => char::from_u32(raw as u32)
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
                    .to_string(),
                _ if raw == 0 => "(null)".to_owned(),
                _ => crate::objc64::read_cstr(mem, raw).unwrap_or_default(),
            };
            let text = if let (b's', Some(n)) = (kind, precision) {
                &text[..text.char_indices().nth(n).map_or(text.len(), |(at, _)| at)]
            } else {
                &text
            };
            let padding = width.saturating_sub(text.chars().count());
            if !left {
                result.repeat(b' ', padding);
            }
            result.push(text.as_bytes());
            if left {
                result.repeat(b' ', padding);
            }
            continue;
        }
        let body = match kind {
            b's' => {
                zero = false;
                let (bytes, len) = string(
                    mem,
                    raw,
                    precision.unwrap_or(usize::MAX),
                    limit - result.bytes.len(),
                );
                body_size = Some(len);
                bytes
            }
            b'c' => {
                zero = false;
                vec![raw as u8]
            }
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'p' => {
                let narrowed = match length {
                    b"hh" => raw as u8 as u64,
                    b"h" => raw as u16 as u64,
                    b"" if kind != b'p' => raw as u32 as u64,
                    _ => raw,
                };
                let value = if matches!(kind, b'd' | b'i') {
                    let signed = match length {
                        b"hh" => raw as i8 as i64,
                        b"h" => raw as i16 as i64,
                        b"" => raw as i32 as i64,
                        _ => raw as i64,
                    };
                    prefix = sign(signed < 0);
                    signed.unsigned_abs()
                } else {
                    narrowed
                };
                if kind == b'p' || (alt && value != 0 && matches!(kind, b'x' | b'X')) {
                    prefix = if kind == b'X' { b"0X" } else { b"0x" };
                }
                let digits = match kind {
                    _ if value == 0 && precision == Some(0) && kind != b'p' => String::new(),
                    b'o' => format!("{value:o}"),
                    b'x' | b'p' => format!("{value:x}"),
                    b'X' => format!("{value:X}"),
                    _ => value.to_string(),
                };
                leading = precision.unwrap_or(0).saturating_sub(digits.len());
                if alt && kind == b'o' && !digits.starts_with('0') {
                    leading = leading.max(1);
                }
                zero &= precision.is_none();
                digits.into_bytes()
            }
            b'f' | b'F' | b'g' | b'G' | b'e' | b'E' | b'a' | b'A' => {
                let x = f64::from_bits(raw);
                prefix = sign(x.is_sign_negative());
                zero &= x.is_finite();
                let (digits, zeros) = float(x.abs(), kind, alt, precision);
                extra = zeros;
                digits
            }
            _ => {
                result.push(&[b'%', kind]);
                continue;
            }
        };
        let len = body_size
            .unwrap_or(body.len())
            .saturating_add(prefix.len() + leading + extra);
        let padding = width.saturating_sub(len);
        if !left && !zero {
            result.repeat(b' ', padding);
        }
        result.push(prefix);
        let hex_prefix = if body.starts_with(b"0x") || body.starts_with(b"0X") {
            2
        } else {
            0
        };
        result.push(&body[..hex_prefix]);
        if !left && zero {
            result.repeat(b'0', padding);
        }
        result.repeat(b'0', leading);
        let exponent = if extra == 0 {
            body.len()
        } else {
            let marker = if matches!(kind, b'a' | b'A') {
                b'p'
            } else {
                b'e'
            };
            body.iter()
                .position(|c| c.to_ascii_lowercase() == marker)
                .unwrap_or(body.len())
        };
        result.push(&body[hex_prefix..exponent]);
        result.repeat(b'0', extra);
        result.push(&body[exponent..]);
        // A truncated %s may have been scanned without retaining its tail.
        if let Some(full_size) = body_size {
            result.count = result.count.saturating_add(full_size - body.len());
        }
        if left {
            result.repeat(b' ', padding);
        }
    }
    if high_surrogate.is_some() {
        result.push("\u{fffd}".as_bytes());
    }
    Some((result.bytes, result.count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(fmt: &[u8], args: &[u64], limit: usize) -> (Vec<u8>, usize) {
        let mut mem = Mem64::new();
        mem.map(0x10000, b"\xe4\xb8\xad\xff\0").unwrap();
        mem.map_zeroed_range(0x20000, 256).unwrap();
        for (i, arg) in args.iter().enumerate() {
            mem.write_u64(0x20000 + 8 * i as u64, *arg).unwrap();
        }
        format(&mem, fmt, stack_args(&mem, 0x20000), limit, None).unwrap()
    }

    #[test]
    fn numbered_arguments_read_only_referenced_slots() {
        let mem = Mem64::new();
        let fmt = b"%3$*2$.*1$f|%1$d|%%";
        let args = [2, (-7i32) as u64, 1.25f64.to_bits()];
        assert_eq!(
            format(&mem, fmt, |i| args[i], 9, None).unwrap(),
            (b"1.25   |2".to_vec(), 11)
        );
        assert_eq!(run(b"%1$d:%1$d", &[123], 0), (Vec::new(), 7));
        for invalid in [
            b"%0$d".as_slice(),
            b"%4$d",
            b"%1$*6$d",
            b"%1$.*7$d",
            b"%2$d%2$d",
            b"%1$d%d",
            b"%999999999999999999999$d",
        ] {
            assert!(format(&mem, invalid, |_| panic!("invalid slot read"), 32, None).is_none());
        }
        assert_eq!(run(b"$ %04d %%", &[21], 32).0, b"$ 0021 %");
        assert_eq!(run(b"%1$Q", &[], 32).0, b"%Q");
        assert_eq!(stack_args(&mem, u64::MAX - 3)(1), 0);
    }

    #[test]
    fn foundation_combines_only_adjacent_surrogates() {
        let mut mem = Mem64::new();
        let runtime = crate::objc64::Objc64Runtime::new(&mut mem).unwrap();
        let args = [0xd83d, 0xdc08];
        for (spec, text) in [
            ("%C%C", "\u{1f408}"),
            ("%1$C%1$C%2$C", "\u{fffd}\u{1f408}"),
            ("%C/%C", "\u{fffd}/\u{fffd}"),
            ("%C%%%C", "\u{fffd}%\u{fffd}"),
            ("%C", "\u{fffd}"),
        ] {
            let out = format(&mem, spec.as_bytes(), |i| args[i], 32, Some(&runtime)).unwrap();
            assert_eq!(out, (text.as_bytes().to_vec(), text.len()), "{spec}");
        }
        assert_eq!(run(b"%c%c", &[0xd83d, 0xdc08], 8).0, [0x3d, 8]);
    }

    #[test]
    fn foundation_unichars_across_guest_pages() {
        let mut mem = Mem64::new();
        let runtime = crate::objc64::Objc64Runtime::new(&mut mem).unwrap();
        let start = 0x1_2345_0000 + crate::mem64::PAGE_SIZE as u64 - 2;
        mem.map(start, &[0x3d, 0xd8, 0x08, 0xdc, 0, 0]).unwrap();
        let args = [start, 0x732b];
        let result = format(&mem, b"%2$4C|%1$4S|%1$-3S", |i| args[i], 64, Some(&runtime)).unwrap();
        assert_eq!(result.0, "\u{732b}|  \u{1f408}|\u{1f408} ".as_bytes());
        assert_eq!(result.0.len(), result.1);
        let tail = start + 4 * crate::mem64::PAGE_SIZE as u64;
        mem.map(tail, &[0x3d, 0xd8]).unwrap();
        assert_eq!(
            format(&mem, b"%S", |_| tail, 0, Some(&runtime)).unwrap(),
            (Vec::new(), 3)
        );
    }

    #[test]
    fn bytes_and_stars() {
        let mut mem = Mem64::new();
        mem.map(0x10000, b"\xff:%s\0").unwrap();
        assert_eq!(read_format(&mem, 0x10000).unwrap(), b"\xff:%s");
        assert_eq!(read_format(&mem, 0), None);
        assert_eq!(run(b"<%s>!", &[0x10000], 0), (vec![], 7));
        assert_eq!(run(b"%-8s!", &[0x10000], 1), (vec![0xe4], 9));
        assert_eq!(run(b"%8s!", &[0x10000], 1), (vec![b' '], 9));
        assert_eq!(
            run(b"%*.*s:%c%c", &[(-4i32) as u64, 2, 0x10000, 0, 255], 32),
            (b"\xe4\xb8  :\0\xff".to_vec(), 7)
        );
        assert_eq!(
            run(b"%hhd/%#08x/%+.4ld", &[0x181, 26, 7], 32).0,
            b"-127/0x00001a/+0007"
        );
        assert_eq!(run(b"%.0d|%#.0o|%.0x", &[0, 0, 0], 32).0, b"|0|");
    }

    #[test]
    fn checked_buffer_respects_object_size_before_writing() {
        let mut mem = Mem64::new();
        mem.map(0x10000, b"\xffABC\0").unwrap();
        mem.map(0x20000, &[0xa5; 8]).unwrap();
        for (requested, object) in [(Some(5), 4), (None, 4), (None, 0)] {
            assert!(write_buffer(&mut mem, 0x20000, requested, object, 0x10000, 0).is_err());
            assert_eq!(mem.read_bytes(0x20000, 8).unwrap(), [0xa5; 8]);
        }
        assert_eq!(write_buffer(&mut mem, 0, Some(0), 0, 0x10000, 0), Ok(4));
        assert_eq!(
            write_buffer(&mut mem, 0x20000, Some(4), 4, 0x10000, 0),
            Ok(4)
        );
        assert_eq!(mem.read_bytes(0x20000, 5).unwrap(), b"\xffAB\0\xa5");
        assert_eq!(write_buffer(&mut mem, 0x20000, None, 5, 0x10000, 0), Ok(4));
        assert_eq!(mem.read_bytes(0x20000, 6).unwrap(), b"\xffABC\0\xa5");
    }

    #[test]
    fn bounded_count_and_floats() {
        assert_eq!(
            run(b"%1000000000d!", &[1], 3),
            (b"   ".to_vec(), 1000000001)
        );
        assert_eq!(
            run(b"%.*f", &[1000000000, 1f64.to_bits()], 0),
            (vec![], 1000000002)
        );
        assert_eq!(
            run(
                b"%+08.2f %.2a %.3g",
                &[(-1.25f64).to_bits(), 0.125f64.to_bits(), 12345f64.to_bits()],
                64
            )
            .0,
            b"-0001.25 0x1.00p-3 1.23e+04"
        );
    }
}
