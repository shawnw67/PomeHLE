/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSCalendar` and `NSDateComponents`.
//!
//! Only the Gregorian calendar is supported, and like the rest of PomeHLE's
//! date handling, everything is in GMT (see `NSTimeZone`).

use super::{ns_string, NSInteger, NSTimeInterval, NSUInteger};
use crate::dyld::{ConstantExports, HostConstant};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};

pub const NSGregorianCalendar: &str = "gregorian";
pub const NSBuddhistCalendar: &str = "buddhist";
pub const NSChineseCalendar: &str = "chinese";
pub const NSHebrewCalendar: &str = "hebrew";
pub const NSIslamicCalendar: &str = "islamic";
pub const NSIslamicCivilCalendar: &str = "islamic-civil";
pub const NSJapaneseCalendar: &str = "japanese";
pub const NSRepublicOfChinaCalendar: &str = "roc";
pub const NSPersianCalendar: &str = "persian";
pub const NSIndianCalendar: &str = "indian";
pub const NSISO8601Calendar: &str = "iso8601";

pub const CONSTANTS: ConstantExports = &[
    (
        "_NSGregorianCalendar",
        HostConstant::NSString(NSGregorianCalendar),
    ),
    (
        "_NSBuddhistCalendar",
        HostConstant::NSString(NSBuddhistCalendar),
    ),
    (
        "_NSChineseCalendar",
        HostConstant::NSString(NSChineseCalendar),
    ),
    (
        "_NSHebrewCalendar",
        HostConstant::NSString(NSHebrewCalendar),
    ),
    (
        "_NSIslamicCalendar",
        HostConstant::NSString(NSIslamicCalendar),
    ),
    (
        "_NSIslamicCivilCalendar",
        HostConstant::NSString(NSIslamicCivilCalendar),
    ),
    (
        "_NSJapaneseCalendar",
        HostConstant::NSString(NSJapaneseCalendar),
    ),
    (
        "_NSRepublicOfChinaCalendar",
        HostConstant::NSString(NSRepublicOfChinaCalendar),
    ),
    (
        "_NSPersianCalendar",
        HostConstant::NSString(NSPersianCalendar),
    ),
    (
        "_NSIndianCalendar",
        HostConstant::NSString(NSIndianCalendar),
    ),
    (
        "_NSISO8601Calendar",
        HostConstant::NSString(NSISO8601Calendar),
    ),
];

type NSCalendarUnit = NSUInteger;
const NSEraCalendarUnit: NSCalendarUnit = 1 << 1;
const NSYearCalendarUnit: NSCalendarUnit = 1 << 2;
const NSMonthCalendarUnit: NSCalendarUnit = 1 << 3;
const NSDayCalendarUnit: NSCalendarUnit = 1 << 4;
const NSHourCalendarUnit: NSCalendarUnit = 1 << 5;
const NSMinuteCalendarUnit: NSCalendarUnit = 1 << 6;
const NSSecondCalendarUnit: NSCalendarUnit = 1 << 7;
const NSWeekdayCalendarUnit: NSCalendarUnit = 1 << 9;

const NSUndefinedDateComponent: NSInteger = 0x7fffffff;
const NSWrapCalendarComponents: NSUInteger = 1 << 0;

const SECS_PER_DAY: i64 = 24 * 60 * 60;

struct NSCalendarHostObject {
    /// `NSString*`
    identifier: id,
}
impl HostObject for NSCalendarHostObject {}

#[derive(Clone, Copy)]
struct NSDateComponentsHostObject {
    era: NSInteger,
    year: NSInteger,
    month: NSInteger,
    day: NSInteger,
    hour: NSInteger,
    minute: NSInteger,
    second: NSInteger,
    weekday: NSInteger,
}
impl HostObject for NSDateComponentsHostObject {}
impl Default for NSDateComponentsHostObject {
    fn default() -> Self {
        NSDateComponentsHostObject {
            era: NSUndefinedDateComponent,
            year: NSUndefinedDateComponent,
            month: NSUndefinedDateComponent,
            day: NSUndefinedDateComponent,
            hour: NSUndefinedDateComponent,
            minute: NSUndefinedDateComponent,
            second: NSUndefinedDateComponent,
            weekday: NSUndefinedDateComponent,
        }
    }
}

/// Days since 1970-01-01 for a date in the proleptic Gregorian calendar.
/// From Howard Hinnant's `days_from_civil` algorithm.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The inverse of [days_from_civil].
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// Days from 1970-01-01 to the reference date (2001-01-01).
const REFERENCE_DATE_DAYS: i64 = 11323;

fn days_in_month(year: i64, month: i64) -> i64 {
    days_from_civil(year + month / 12, month % 12 + 1, 1) - days_from_civil(year, month, 1)
}

fn add_components(
    time: NSTimeInterval,
    c: NSDateComponentsHostObject,
    options: NSUInteger,
) -> NSTimeInterval {
    let delta = |value: NSInteger| {
        if value == NSUndefinedDateComponent {
            0
        } else {
            i64::from(value)
        }
    };
    let wrap = options & NSWrapCalendarComponents != 0;
    // For wrapping, limit the change to the current larger unit.
    let offset = |value: i64, change: NSInteger, range: i64| {
        if wrap {
            (value + delta(change)).rem_euclid(range) - value
        } else {
            delta(change)
        }
    };

    let seconds = time.floor() as i64;
    let days = seconds.div_euclid(SECS_PER_DAY) + REFERENCE_DATE_DAYS;
    let (mut year, month, mut day) = civil_from_days(days);
    // Apply larger components first, clamping the day after each change.
    let era = i64::from(year > 0);
    if (era + offset(era, c.era, 2)).clamp(0, 1) != era {
        year = 1 - year;
    }
    year += delta(c.year);
    day = day.min(days_in_month(year, month));
    let month_index = month - 1 + offset(month - 1, c.month, 12);
    year += month_index.div_euclid(12);
    let month = month_index.rem_euclid(12) + 1;
    let length = days_in_month(year, month);
    day = day.min(length);
    day += offset(day - 1, c.day, length);
    let mut target = days_from_civil(year, month, day);
    // Sunday starts the week. 1970-01-01 was a Thursday.
    target += offset((target + 4).rem_euclid(7), c.weekday, 7);

    // Add the whole-second difference to preserve the fractional second.
    let clock = seconds.rem_euclid(SECS_PER_DAY);
    let change = (target - days) * SECS_PER_DAY
        + offset(clock / 3600, c.hour, 24) * 3600
        + offset(clock / 60 % 60, c.minute, 60) * 60
        + offset(clock % 60, c.second, 60);
    time + change as NSTimeInterval
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSCalendar: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSCalendarHostObject { identifier: nil });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)currentCalendar {
    let identifier = ns_string::get_static_str(env, NSGregorianCalendar);
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithCalendarIdentifier:identifier];
    autorelease(env, new)
}

+ (id)autoupdatingCurrentCalendar {
    msg![env; this currentCalendar]
}

- (id)initWithCalendarIdentifier:(id)identifier { // NSString*
    let gregorian = ns_string::get_static_str(env, NSGregorianCalendar);
    if !msg![env; identifier isEqualToString:gregorian] {
        log!(
            "TODO: calendar {:?}, using the Gregorian calendar instead",
            ns_string::to_rust_string(env, identifier)
        );
    }
    let identifier: id = msg![env; identifier copy];
    env.objc.borrow_mut::<NSCalendarHostObject>(this).identifier = identifier;
    this
}

- (())dealloc {
    let identifier = env.objc.borrow::<NSCalendarHostObject>(this).identifier;
    release(env, identifier);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)calendarIdentifier {
    env.objc.borrow::<NSCalendarHostObject>(this).identifier
}

- (id)components:(NSCalendarUnit)units
        fromDate:(id)date { // NSDate*
    let time: NSTimeInterval = msg![env; date timeIntervalSinceReferenceDate];
    let secs = time.floor() as i64;
    let days = secs.div_euclid(SECS_PER_DAY) + REFERENCE_DATE_DAYS;
    let secs_of_day = secs.rem_euclid(SECS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was a Thursday. Sunday is 1.
    let weekday = (days + 4).rem_euclid(7) + 1;

    let mut c = NSDateComponentsHostObject::default();
    let wanted = |unit: NSCalendarUnit| units & unit != 0;
    if wanted(NSEraCalendarUnit) {
        c.era = if year > 0 { 1 } else { 0 };
    }
    if wanted(NSYearCalendarUnit) {
        c.year = year as NSInteger;
    }
    if wanted(NSMonthCalendarUnit) {
        c.month = month as NSInteger;
    }
    if wanted(NSDayCalendarUnit) {
        c.day = day as NSInteger;
    }
    if wanted(NSHourCalendarUnit) {
        c.hour = (secs_of_day / 3600) as NSInteger;
    }
    if wanted(NSMinuteCalendarUnit) {
        c.minute = (secs_of_day / 60 % 60) as NSInteger;
    }
    if wanted(NSSecondCalendarUnit) {
        c.second = (secs_of_day % 60) as NSInteger;
    }
    if wanted(NSWeekdayCalendarUnit) {
        c.weekday = weekday as NSInteger;
    }

    let components: id = msg_class![env; NSDateComponents new];
    *env.objc.borrow_mut::<NSDateComponentsHostObject>(components) = c;
    autorelease(env, components)
}

- (id)dateFromComponents:(id)components { // NSDateComponents*
    let c = *env.objc.borrow::<NSDateComponentsHostObject>(components);
    let or = |value: NSInteger, default: i64| {
        if value == NSUndefinedDateComponent { default } else { value as i64 }
    };
    let days = days_from_civil(or(c.year, 1), or(c.month, 1), or(c.day, 1));
    let secs = (days - REFERENCE_DATE_DAYS) * SECS_PER_DAY
        + or(c.hour, 0) * 3600
        + or(c.minute, 0) * 60
        + or(c.second, 0);
    msg_class![env; NSDate dateWithTimeIntervalSinceReferenceDate:(secs as NSTimeInterval)]
}

- (id)dateByAddingComponents:(id)components
                      toDate:(id)date
                     options:(NSUInteger)options {
    if components == nil || date == nil {
        return nil;
    }
    let c = *env.objc.borrow::<NSDateComponentsHostObject>(components);
    let time: NSTimeInterval = msg![env; date timeIntervalSinceReferenceDate];
    let result = add_components(time, c, options);
    msg_class![env; NSDate dateWithTimeIntervalSinceReferenceDate:result]
}

// NSCopying implementation
- (id)copyWithZone:(NSZonePtr)_zone {
    retain(env, this)
}

@end

@implementation NSDateComponents: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<NSDateComponentsHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (NSInteger)era { env.objc.borrow::<NSDateComponentsHostObject>(this).era }
- (NSInteger)year { env.objc.borrow::<NSDateComponentsHostObject>(this).year }
- (NSInteger)month { env.objc.borrow::<NSDateComponentsHostObject>(this).month }
- (NSInteger)day { env.objc.borrow::<NSDateComponentsHostObject>(this).day }
- (NSInteger)hour { env.objc.borrow::<NSDateComponentsHostObject>(this).hour }
- (NSInteger)minute { env.objc.borrow::<NSDateComponentsHostObject>(this).minute }
- (NSInteger)second { env.objc.borrow::<NSDateComponentsHostObject>(this).second }
- (NSInteger)weekday { env.objc.borrow::<NSDateComponentsHostObject>(this).weekday }

- (())setEra:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).era = value;
}
- (())setYear:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).year = value;
}
- (())setMonth:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).month = value;
}
- (())setDay:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).day = value;
}
- (())setHour:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).hour = value;
}
- (())setMinute:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).minute = value;
}
- (())setSecond:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).second = value;
}
- (())setWeekday:(NSInteger)value {
    env.objc.borrow_mut::<NSDateComponentsHostObject>(this).weekday = value;
}

// NSCopying implementation
- (id)copyWithZone:(NSZonePtr)_zone {
    let c = *env.objc.borrow::<NSDateComponentsHostObject>(this);
    let new: id = msg_class![env; NSDateComponents new];
    *env.objc.borrow_mut::<NSDateComponentsHostObject>(new) = c;
    new
}

@end

};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_civil_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2001, 1, 1), REFERENCE_DATE_DAYS);
        assert_eq!(civil_from_days(REFERENCE_DATE_DAYS), (2001, 1, 1));
        // A leap day
        let days = days_from_civil(2024, 2, 29);
        assert_eq!(civil_from_days(days), (2024, 2, 29));
        assert_eq!(civil_from_days(days + 1), (2024, 3, 1));
    }

    #[test]
    fn add_months_and_years_before_reference_date() {
        let midnight =
            |y, m, d| ((days_from_civil(y, m, d) - REFERENCE_DATE_DAYS) * SECS_PER_DAY) as f64;
        let months = NSDateComponentsHostObject {
            month: -11,
            ..Default::default()
        };
        let leap_day = add_components(midnight(2001, 1, 31), months, 0);
        assert_eq!(leap_day, midnight(2000, 2, 29));
        let year = NSDateComponentsHostObject {
            year: 1,
            ..Default::default()
        };
        assert_eq!(add_components(leap_day, year, 0), midnight(2001, 2, 28));
    }

    #[test]
    fn add_components_with_and_without_carry() {
        // One quarter second before 2001-01-01.
        let time = -0.25;
        assert_eq!(add_components(time, Default::default(), 0), time);
        let delta = NSDateComponentsHostObject {
            day: 1,
            hour: 1,
            minute: 1,
            second: 1,
            ..Default::default()
        };
        assert_eq!(add_components(time, delta, 0), time + 86400.0 + 3661.0);
        // Each field wraps independently to December 1 at 00:00:00.75.
        assert_eq!(
            add_components(time, delta, NSWrapCalendarComponents),
            -31.0 * 86400.0 + 0.75
        );
    }
}
