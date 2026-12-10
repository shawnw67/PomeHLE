/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSNumberFormatter`.
//!
//! This is very basic: locales are ignored, and only the "no style",
//! "decimal" and "currency" styles are formatted differently.

use super::{ns_string, NSInteger};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};

type NSNumberFormatterStyle = NSInteger;
const NSNumberFormatterNoStyle: NSNumberFormatterStyle = 0;
const NSNumberFormatterDecimalStyle: NSNumberFormatterStyle = 1;
const NSNumberFormatterCurrencyStyle: NSNumberFormatterStyle = 2;

struct NSNumberFormatterHostObject {
    style: NSNumberFormatterStyle,
    /// `NSLocale*`
    locale: id,
    /// `NSString*`, e.g. ",". `nil` means "use the default for the locale".
    grouping_separator: id,
    /// `NSString*`, e.g. ".".
    decimal_separator: id,
    /// Digits per group, 0 disables grouping.
    grouping_size: NSInteger,
    uses_grouping_separator: bool,
    minimum_fraction_digits: NSInteger,
    maximum_fraction_digits: NSInteger,
}
impl HostObject for NSNumberFormatterHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSNumberFormatter: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSNumberFormatterHostObject {
        style: NSNumberFormatterNoStyle,
        locale: nil,
        grouping_separator: nil,
        decimal_separator: nil,
        grouping_size: 3,
        uses_grouping_separator: false,
        minimum_fraction_digits: 0,
        maximum_fraction_digits: 3,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())dealloc {
    let (locale, grouping_separator, decimal_separator) = {
        let host = env.objc.borrow::<NSNumberFormatterHostObject>(this);
        (host.locale, host.grouping_separator, host.decimal_separator)
    };
    release(env, locale);
    release(env, grouping_separator);
    release(env, decimal_separator);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (())setFormatterBehavior:(NSInteger)_behavior {
    // Only the "10.4+" behavior exists on iPhone OS (see NSDateFormatter).
}

- (id)numberFromString:(id)string { // NSString*
    if string == nil {
        return nil;
    }
    let raw = ns_string::to_rust_string(env, string);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return nil;
    }
    let (style, uses_grouping_separator, grouping_separator, decimal_separator) = {
        let host = env.objc.borrow::<NSNumberFormatterHostObject>(this);
        (
            host.style,
            host.uses_grouping_separator,
            host.grouping_separator,
            host.decimal_separator,
        )
    };
    let grouping_sep = if grouping_separator != nil {
        Some(ns_string::to_rust_string(env, grouping_separator).into_owned())
    } else if uses_grouping_separator || style == NSNumberFormatterDecimalStyle {
        Some(",".to_string())
    } else {
        None
    };
    let decimal_sep = if decimal_separator != nil {
        Some(ns_string::to_rust_string(env, decimal_separator).into_owned())
    } else {
        None
    };
    let mut normalized = trimmed.to_string();
    if let Some(sep) = grouping_sep.filter(|s| !s.is_empty()) {
        normalized = normalized.replace(&sep, "");
    }
    if let Some(sep) = decimal_sep.filter(|s| !s.is_empty() && s != ".") {
        normalized = normalized.replace(&sep, ".");
    }
    if let Ok(int_val) = normalized.parse::<i64>() {
        msg_class![env; NSNumber numberWithLongLong:int_val]
    } else if let Ok(float_val) = normalized.parse::<f64>() {
        if float_val.is_finite() {
            msg_class![env; NSNumber numberWithDouble:float_val]
        } else {
            nil
        }
    } else {
        nil
    }
}

- (NSNumberFormatterStyle)numberStyle {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).style
}
- (())setNumberStyle:(NSNumberFormatterStyle)style {
    env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).style = style;
}

- (id)locale {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).locale
}
- (())setLocale:(id)locale { // NSLocale*
    retain(env, locale);
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).locale,
        locale,
    );
    release(env, old);
}

- (id)groupingSeparator {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).grouping_separator
}
- (())setGroupingSeparator:(id)separator { // NSString*
    retain(env, separator);
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).grouping_separator,
        separator,
    );
    release(env, old);
}

- (id)decimalSeparator {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).decimal_separator
}
- (())setDecimalSeparator:(id)separator { // NSString*
    retain(env, separator);
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).decimal_separator,
        separator,
    );
    release(env, old);
}

- (NSInteger)groupingSize {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).grouping_size
}
- (())setGroupingSize:(NSInteger)size {
    env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).grouping_size = size;
}

- (bool)usesGroupingSeparator {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).uses_grouping_separator
}
- (())setUsesGroupingSeparator:(bool)uses {
    env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).uses_grouping_separator = uses;
}

- (NSInteger)minimumFractionDigits {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).minimum_fraction_digits
}
- (())setMinimumFractionDigits:(NSInteger)digits {
    env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).minimum_fraction_digits = digits;
}

- (NSInteger)maximumFractionDigits {
    env.objc.borrow::<NSNumberFormatterHostObject>(this).maximum_fraction_digits
}
- (())setMaximumFractionDigits:(NSInteger)digits {
    env.objc.borrow_mut::<NSNumberFormatterHostObject>(this).maximum_fraction_digits = digits;
}

- (id)stringForObjectValue:(id)object {
    // NSFormatter's generic entry point; we only ever format numbers.
    msg![env; this stringFromNumber:object]
}

- (id)stringFromNumber:(id)number { // NSNumber*
    if number == nil {
        return nil;
    }
    if let Some(text) = crate::frameworks::store_kit::sk_product::unavailable_price_text(env, number) {
        return ns_string::get_static_str(env, text);
    }
    let style = env.objc.borrow::<NSNumberFormatterHostObject>(this).style;
    let string = match style {
        NSNumberFormatterCurrencyStyle => {
            let value: f64 = msg![env; number doubleValue];
            // TODO: other currencies
            let locale = env.objc.borrow::<NSNumberFormatterHostObject>(this).locale;
            let is_us = locale != nil && {
                let identifier: id = msg![env; locale localeIdentifier];
                ns_string::to_rust_string(env, identifier).contains("US")
            };
            format!("{}{:.2}", if is_us { "$" } else { "" }, value)
        }
        NSNumberFormatterDecimalStyle => {
            let value: f64 = msg![env; number doubleValue];
            let (grouping_size, uses_grouping, min_fraction, max_fraction, grouping_separator, decimal_separator) = {
                let host = env.objc.borrow::<NSNumberFormatterHostObject>(this);
                (
                    host.grouping_size,
                    host.uses_grouping_separator,
                    host.minimum_fraction_digits,
                    host.maximum_fraction_digits,
                    host.grouping_separator,
                    host.decimal_separator,
                )
            };
            let grouping_separator = if grouping_separator == nil {
                ",".to_string()
            } else {
                ns_string::to_rust_string(env, grouping_separator).to_string()
            };
            let decimal_separator = if decimal_separator == nil {
                ".".to_string()
            } else {
                ns_string::to_rust_string(env, decimal_separator).to_string()
            };
            format_decimal(
                value,
                grouping_size,
                uses_grouping,
                &grouping_separator,
                &decimal_separator,
                min_fraction,
                max_fraction,
            )
        }
        _ => {
            if style != NSNumberFormatterNoStyle {
                log!("TODO: NSNumberFormatter style {}", style);
            }
            let description: id = msg![env; number stringValue];
            ns_string::to_rust_string(env, description).to_string()
        }
    };
    let string = ns_string::from_rust_string(env, string);
    autorelease(env, string)
}

@end

};

/// Formats `value` with the given grouping/fraction settings. Grouping is only
/// applied when `uses_grouping` is true and `grouping_size` is positive.
#[allow(clippy::too_many_arguments)]
fn format_decimal(
    value: f64,
    grouping_size: NSInteger,
    uses_grouping: bool,
    grouping_separator: &str,
    decimal_separator: &str,
    min_fraction: NSInteger,
    max_fraction: NSInteger,
) -> String {
    let max_fraction = max_fraction.clamp(0, 9) as usize;
    let min_fraction = min_fraction.clamp(0, max_fraction as NSInteger) as usize;
    let negative = value.is_sign_negative() && value != 0.0;
    let magnitude = value.abs();
    let mut text = format!("{magnitude:.max_fraction$}");
    let (mut integer, mut fraction) = match text.split_once('.') {
        Some((integer, fraction)) => (integer.to_string(), fraction.to_string()),
        None => (text.clone(), String::new()),
    };
    while fraction.len() > min_fraction && fraction.ends_with('0') {
        fraction.pop();
    }
    if !uses_grouping || grouping_size <= 0 {
        text = integer;
    } else {
        let size = grouping_size as usize;
        let digits: Vec<char> = integer.chars().collect();
        let mut grouped = String::with_capacity(digits.len() + digits.len() / size + 1);
        for (index, digit) in digits.iter().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(size) {
                grouped.push_str(grouping_separator);
            }
            grouped.push(*digit);
        }
        integer = grouped;
        text = integer;
    }
    if !fraction.is_empty() {
        text.push_str(decimal_separator);
        text.push_str(&fraction);
    }
    if negative {
        text.insert(0, '-');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::format_decimal;

    #[test]
    fn decimal_style_groups_and_trims() {
        assert_eq!(
            format_decimal(1234567.0, 3, true, ",", ".", 0, 3),
            "1,234,567"
        );
        assert_eq!(format_decimal(1234.5, 3, true, ",", ".", 0, 3), "1,234.5");
        assert_eq!(format_decimal(0.25, 3, true, ",", ".", 0, 3), "0.25");
        assert_eq!(
            format_decimal(-9876.125, 3, true, ",", ".", 0, 3),
            "-9,876.125"
        );
        // Grouping off / size 0 leaves the digits alone.
        assert_eq!(
            format_decimal(1234567.0, 3, false, ",", ".", 0, 3),
            "1234567"
        );
        assert_eq!(
            format_decimal(1234567.0, 0, true, ",", ".", 0, 3),
            "1234567"
        );
        // Grouping size 2 splits from the right, so the leading group is short.
        assert_eq!(
            format_decimal(1234567.0, 2, true, ",", ".", 2, 3),
            "1,23,45,67.00"
        );
    }
}
