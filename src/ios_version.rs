/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Unified effective iOS version resolution and per-version system profiles.
//!
//! At startup, PomeHLE resolves a single [`EffectiveIosVersion`] for the
//! launched app. Every version-facing surface (`UIDevice -systemVersion`,
//! `_kCFCoreFoundationVersionNumber`, `_NSFoundationVersionNumber`,
//! `sysctl` `kern.osrelease`/`kern.osversion`, `uname`, `NSProcessInfo`,
//! version-gated libraries, and UIKit behavior such as iOS 7+ autorotation)
//! reads from that single resolved version.

use std::fmt;

/// Parsed numeric iOS version (`major.minor.patch`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct IosVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl IosVersion {
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Parse 1 to 3 dot-separated ASCII unsigned integers (`"7"`, `"6.1"`,
    /// `"7.1.2"`).
    pub fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split('.');
        let parse_part = |part: &str| -> Option<u16> {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u16>().ok()
        };
        let major = parse_part(parts.next()?)?;
        let minor = match parts.next() {
            Some(part) => parse_part(part)?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(part) => parse_part(part)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    pub const fn is_at_least(self, major: u16, minor: u16) -> bool {
        self.major > major || (self.major == major && self.minor >= minor)
    }
}

impl fmt::Display for IosVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.patch == 0 {
            write!(f, "{}.{}", self.major, self.minor)
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

/// Real-device system identity and capability profile for an implemented iOS
/// release.
#[derive(Copy, Clone, Debug)]
pub struct IosVersionProfile {
    pub version: IosVersion,
    pub canonical: &'static str,
    /// `kern.osrelease` and `utsname.release`.
    pub darwin_release: &'static str,
    /// `kern.osversion` and `utsname.version`.
    pub build_number: &'static str,
    /// `kern.version` banner string.
    pub kernel_version: &'static str,
    /// `_kCFCoreFoundationVersionNumber`.
    pub cf_version_number: f64,
    /// `_NSFoundationVersionNumber`.
    pub foundation_version_number: f64,
}

/// Global default simulated iOS version.
pub const GLOBAL_DEFAULT_IOS_VERSION: IosVersion = IosVersion::new(7, 1, 2);
pub const GLOBAL_DEFAULT_IOS_VERSION_STR: &str = "7.1.2";

/// Lowest and highest iOS versions implemented by PomeHLE.
///
/// PomeHLE emulates iOS 2.0 through iOS 11.2.
/// iOS 2.0–7.1.2 use portrait-oriented `UIScreen.bounds`; iOS 8.0–11.2 use
/// orientation-dependent `UIScreen.bounds` with fixed-portrait `nativeBounds`.
pub const MIN_IMPLEMENTED_IOS_VERSION: IosVersion = IosVersion::new(2, 0, 0);
pub const MAX_IMPLEMENTED_IOS_VERSION: IosVersion = IosVersion::new(11, 2, 0);

/// Implemented iOS releases in ascending version order.
pub const IMPLEMENTED_IOS_VERSIONS: &[IosVersionProfile] = &[
    IosVersionProfile {
        version: IosVersion::new(2, 0, 0),
        canonical: "2.0",
        darwin_release: "9.4.1",
        build_number: "5A347",
        kernel_version: "Darwin Kernel Version 9.4.1: Mon Jun 9 19:30:53 PDT 2008; root:xnu-1228.7.27~16/RELEASE_ARM_S5L8900X",
        cf_version_number: 478.23,
        foundation_version_number: 678.24,
    },
    IosVersionProfile {
        version: IosVersion::new(2, 1, 0),
        canonical: "2.1",
        darwin_release: "9.4.1",
        build_number: "5F136",
        kernel_version: "Darwin Kernel Version 9.4.1: Mon Aug 11 21:16:34 PDT 2008; root:xnu-1228.7.37~4/RELEASE_ARM_S5L8900X",
        cf_version_number: 478.26,
        foundation_version_number: 678.26,
    },
    IosVersionProfile {
        version: IosVersion::new(2, 2, 1),
        canonical: "2.2.1",
        darwin_release: "9.4.1",
        build_number: "5H11",
        kernel_version: "Darwin Kernel Version 9.4.1: Tue Nov 4 21:08:42 PST 2008; root:xnu-1228.7.37~14/RELEASE_ARM_S5L8900X",
        cf_version_number: 478.29,
        foundation_version_number: 678.29,
    },
    IosVersionProfile {
        version: IosVersion::new(3, 0, 0),
        canonical: "3.0",
        darwin_release: "10.0.0d3",
        build_number: "7A341",
        kernel_version: "Darwin Kernel Version 10.0.0d3: Wed May 13 22:11:58 PDT 2009; root:xnu-1357.2.89~4/RELEASE_ARM_S5L8900X",
        cf_version_number: 478.47,
        foundation_version_number: 678.47,
    },
    IosVersionProfile {
        version: IosVersion::new(3, 1, 3),
        canonical: "3.1.3",
        darwin_release: "10.0.0d3",
        build_number: "7E18",
        kernel_version: "Darwin Kernel Version 10.0.0d3: Tue Jan 12 22:08:11 PST 2010; root:xnu-1357.5.30~3/RELEASE_ARM_S5L8900X",
        cf_version_number: 478.52,
        foundation_version_number: 678.51,
    },
    IosVersionProfile {
        version: IosVersion::new(3, 2, 0),
        canonical: "3.2",
        darwin_release: "10.3.1",
        build_number: "7B367",
        kernel_version: "Darwin Kernel Version 10.3.1: Wed Mar 17 21:20:39 PDT 2010; root:xnu-1504.50.73~2/RELEASE_ARM_S5L8930X",
        cf_version_number: 478.61,
        foundation_version_number: 678.60,
    },
    IosVersionProfile {
        version: IosVersion::new(4, 0, 0),
        canonical: "4.0",
        darwin_release: "10.3.1",
        build_number: "8A293",
        kernel_version: "Darwin Kernel Version 10.3.1: Wed May 26 22:20:21 PDT 2010; root:xnu-1504.55.33~10/RELEASE_ARM_S5L8930X",
        cf_version_number: 550.32,
        foundation_version_number: 751.32,
    },
    IosVersionProfile {
        version: IosVersion::new(4, 1, 0),
        canonical: "4.1",
        darwin_release: "10.3.1",
        build_number: "8B117",
        kernel_version: "Darwin Kernel Version 10.3.1: Wed Aug 4 22:35:51 PDT 2010; root:xnu-1504.57.12~4/RELEASE_ARM_S5L8930X",
        cf_version_number: 550.38,
        foundation_version_number: 751.37,
    },
    IosVersionProfile {
        version: IosVersion::new(4, 2, 1),
        canonical: "4.2.1",
        darwin_release: "10.4.0",
        build_number: "8C148",
        kernel_version: "Darwin Kernel Version 10.4.0: Wed Oct 20 20:08:31 PDT 2010; root:xnu-1504.58.28~3/RELEASE_ARM_S5L8930X",
        cf_version_number: 550.52,
        foundation_version_number: 751.49,
    },
    IosVersionProfile {
        version: IosVersion::new(4, 3, 5),
        canonical: "4.3.5",
        darwin_release: "11.0.0",
        build_number: "8L1",
        kernel_version: "Darwin Kernel Version 11.0.0: Sun Jul 10 21:05:19 PDT 2011; root:xnu-1735.46~10/RELEASE_ARM_S5L8930X",
        cf_version_number: 550.58,
        foundation_version_number: 751.58,
    },
    IosVersionProfile {
        version: IosVersion::new(5, 0, 1),
        canonical: "5.0.1",
        darwin_release: "11.0.0",
        build_number: "9A405",
        kernel_version: "Darwin Kernel Version 11.0.0: Tue Nov 1 20:33:58 PDT 2011; root:xnu-1878.4.46~1/RELEASE_ARM_S5L8940X",
        cf_version_number: 675.00,
        foundation_version_number: 881.00,
    },
    IosVersionProfile {
        version: IosVersion::new(5, 1, 1),
        canonical: "5.1.1",
        darwin_release: "11.0.0",
        build_number: "9B206",
        kernel_version: "Darwin Kernel Version 11.0.0: Sun Apr 8 21:51:47 PDT 2012; root:xnu-1878.11.10~1/RELEASE_ARM_S5L8940X",
        cf_version_number: 690.10,
        foundation_version_number: 890.10,
    },
    IosVersionProfile {
        version: IosVersion::new(6, 0, 0),
        canonical: "6.0",
        darwin_release: "13.0.0",
        build_number: "10A403",
        kernel_version: "Darwin Kernel Version 13.0.0: Sun Aug 19 00:28:05 PDT 2012; root:xnu-2107.2.33~4/RELEASE_ARM_S5L8950X",
        cf_version_number: 793.00,
        foundation_version_number: 992.00,
    },
    IosVersionProfile {
        version: IosVersion::new(6, 1, 3),
        canonical: "6.1.3",
        darwin_release: "13.0.0",
        build_number: "10B329",
        kernel_version: "Darwin Kernel Version 13.0.0: Wed Feb 13 21:35:02 PST 2013; root:xnu-2107.7.55~10/RELEASE_ARM_S5L8950X",
        cf_version_number: 793.00,
        foundation_version_number: 993.00,
    },
    IosVersionProfile {
        version: IosVersion::new(7, 0, 0),
        canonical: "7.0",
        darwin_release: "14.0.0",
        build_number: "11A465",
        kernel_version: "Darwin Kernel Version 14.0.0: Fri Aug 16 21:08:42 PDT 2013; root:xnu-2423.1.91~1/RELEASE_ARM_S5L8950X",
        cf_version_number: 847.20,
        foundation_version_number: 1047.20,
    },
    IosVersionProfile {
        version: IosVersion::new(7, 1, 2),
        canonical: "7.1.2",
        darwin_release: "14.0.0",
        build_number: "11D257",
        kernel_version: "Darwin Kernel Version 14.0.0: Thu May 15 23:25:17 PDT 2014; root:xnu-2423.10.71~1/RELEASE_ARM_S5L8950X",
        cf_version_number: 847.27,
        foundation_version_number: 1047.25,
    },
    IosVersionProfile {
        version: IosVersion::new(8, 0, 0),
        canonical: "8.0",
        darwin_release: "14.0.0",
        build_number: "12A365",
        kernel_version: "Darwin Kernel Version 14.0.0: Tue Aug 5 19:24:30 PDT 2014; root:xnu-2783.1.72~8/RELEASE_ARM_S5L8950X",
        cf_version_number: 1140.10,
        foundation_version_number: 1140.11,
    },
    IosVersionProfile {
        version: IosVersion::new(8, 1, 0),
        canonical: "8.1",
        darwin_release: "14.0.0",
        build_number: "12B411",
        kernel_version: "Darwin Kernel Version 14.0.0: Wed Oct 8 23:42:55 PDT 2014; root:xnu-2783.3.13~4/RELEASE_ARM_S5L8950X",
        cf_version_number: 1141.14,
        foundation_version_number: 1141.14,
    },
    IosVersionProfile {
        version: IosVersion::new(8, 4, 1),
        canonical: "8.4.1",
        darwin_release: "14.0.0",
        build_number: "12H321",
        kernel_version: "Darwin Kernel Version 14.0.0: Wed Jul 15 16:55:01 PDT 2015; root:xnu-2784.30.7~30/RELEASE_ARM_S5L8950X",
        cf_version_number: 1145.15,
        foundation_version_number: 1145.15,
    },
    IosVersionProfile {
        version: IosVersion::new(9, 0, 0),
        canonical: "9.0",
        darwin_release: "15.0.0",
        build_number: "13A344",
        kernel_version: "Darwin Kernel Version 15.0.0: Wed Aug 26 16:57:20 PDT 2015; root:xnu-3248.1.3~1/RELEASE_ARM_S5L8950X",
        cf_version_number: 1240.10,
        foundation_version_number: 1240.10,
    },
    IosVersionProfile {
        version: IosVersion::new(9, 3, 5),
        canonical: "9.3.5",
        darwin_release: "15.6.0",
        build_number: "13G36",
        kernel_version: "Darwin Kernel Version 15.6.0: Fri Aug 19 10:37:55 PDT 2016; root:xnu-3248.61.1~1/RELEASE_ARM_S5L8950X",
        cf_version_number: 1280.30,
        foundation_version_number: 1280.38,
    },
    IosVersionProfile {
        version: IosVersion::new(10, 0, 0),
        canonical: "10.0",
        darwin_release: "16.0.0",
        build_number: "14A403",
        kernel_version: "Darwin Kernel Version 16.0.0: Sun Aug 28 20:36:55 PDT 2016; root:xnu-3789.2.4~3/RELEASE_ARM_S5L8950X",
        cf_version_number: 1348.00,
        foundation_version_number: 1348.00,
    },
    IosVersionProfile {
        version: IosVersion::new(10, 3, 3),
        canonical: "10.3.3",
        darwin_release: "16.7.0",
        build_number: "14G60",
        kernel_version: "Darwin Kernel Version 16.7.0: Thu Jun 15 18:33:36 PDT 2017; root:xnu-3789.70.16~4/RELEASE_ARM_S5L8950X",
        cf_version_number: 1349.70,
        foundation_version_number: 1349.70,
    },
    IosVersionProfile {
        version: IosVersion::new(11, 0, 0),
        canonical: "11.0",
        darwin_release: "17.0.0",
        build_number: "15A372",
        kernel_version: "Darwin Kernel Version 17.0.0: Tue Aug 29 19:16:08 PDT 2017; root:xnu-4570.2.5~1/RELEASE_ARM64_T8010",
        cf_version_number: 1443.00,
        foundation_version_number: 1443.00,
    },
    IosVersionProfile {
        version: IosVersion::new(11, 2, 0),
        canonical: "11.2",
        darwin_release: "17.3.0",
        build_number: "15C114",
        kernel_version: "Darwin Kernel Version 17.3.0: Thu Nov 9 18:09:22 PST 2017; root:xnu-4570.32.1~1/RELEASE_ARM64_T8010",
        cf_version_number: 1450.14,
        foundation_version_number: 1450.14,
    },
];

/// Return the profile for the highest implemented release at or below
/// `version`.
pub fn profile_for_version(version: IosVersion) -> &'static IosVersionProfile {
    IMPLEMENTED_IOS_VERSIONS
        .iter()
        .rev()
        .find(|p| p.version <= version)
        .unwrap_or(&IMPLEMENTED_IOS_VERSIONS[0])
}

/// Parse an iPhoneOS SDK name such as `"iphoneos7.1"` or `"iPhoneOS6.1"`
/// into `(IosVersion, version_slice)`. Non-iPhoneOS names
/// (e.g. `"iphonesimulator7.1"`, `"macosx10.9"`) and malformed suffixes
/// return `None`.
pub fn parse_iphoneos_sdk_name(sdk_name: &str) -> Option<(IosVersion, &str)> {
    const PREFIX: &str = "iphoneos";
    let trimmed = sdk_name.trim();
    if trimmed.len() <= PREFIX.len() {
        return None;
    }
    if !trimmed[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let suffix = &trimmed[PREFIX.len()..];
    let version = IosVersion::parse(suffix)?;
    Some((version, suffix))
}

/// Raw version fields read from an app's `Info.plist`.
#[derive(Copy, Clone, Debug, Default)]
pub struct AppPlistVersions<'a> {
    pub minimum_os_version: Option<&'a str>,
    pub dt_platform_version: Option<&'a str>,
    pub dt_sdk_name: Option<&'a str>,
}

/// An explicit, credible compatibility upper bound for an app.
///
/// Must NEVER be derived from `MinimumOSVersion` or build SDK metadata
/// (`DTPlatformVersion` / `DTSDKName`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompatUpperBound {
    pub version: IosVersion,
    pub source: String,
}

/// Resolved effective iOS version used throughout a PomeHLE run.
#[derive(Clone, Debug)]
pub struct EffectiveIosVersion {
    pub version: IosVersion,
    pub version_string: String,
    pub profile: &'static IosVersionProfile,
    pub reason: String,
    /// Non-`None` when the selected version was not yet implemented by PomeHLE
    /// and an explicit fallback to an implemented profile was applied.
    pub fallback_notice: Option<String>,
}

impl Default for EffectiveIosVersion {
    fn default() -> Self {
        let profile = profile_for_version(GLOBAL_DEFAULT_IOS_VERSION);
        Self {
            version: GLOBAL_DEFAULT_IOS_VERSION,
            version_string: GLOBAL_DEFAULT_IOS_VERSION_STR.to_string(),
            profile,
            reason: "global default".to_string(),
            fallback_notice: None,
        }
    }
}

impl EffectiveIosVersion {
    pub fn from_version(version: IosVersion, version_string: String, reason: String) -> Self {
        Self {
            version,
            version_string,
            profile: profile_for_version(version),
            reason,
            fallback_notice: None,
        }
    }

    pub const fn is_at_least(&self, major: u16, minor: u16) -> bool {
        self.version.is_at_least(major, minor)
    }

    /// libc++ ships from iOS 5.0 onward, including releases that use a nearby
    /// profile for kernel and framework version numbers.
    pub const fn has_libcxx(&self) -> bool {
        self.is_at_least(5, 0)
    }
}

/// Resolve the single effective iOS version for an app at startup.
///
/// Selection order:
/// 1. Explicit user override (`--system-version=`), validated against
///    implemented profiles and `MinimumOSVersion`.
/// 2. Valid `DTPlatformVersion` from `Info.plist` (used as auto-selection,
///    never as a compatibility upper bound, and never truncated just because
///    `global_default` is lower).
/// 3. Valid iPhoneOS SDK version parsed from `DTSDKName` (e.g.
///    `"iphoneos7.1"` -> `7.1`) when `DTPlatformVersion` is missing or invalid.
/// 4. `global_default` when neither `DTPlatformVersion` nor `DTSDKName` yields
///    a valid version.
///
/// Afterwards:
/// - Any explicit credible `upper_bound` (`--max-ios-version=`) lower than the
///   selected version downgrades to the highest implemented release that still
///   satisfies `MinimumOSVersion`.
/// - If the auto-selected version exceeds PomeHLE's implemented profiles
///   (`MIN_IMPLEMENTED_IOS_VERSION..=MAX_IMPLEMENTED_IOS_VERSION`), PomeHLE
///   records an explicit `fallback_notice` and falls back to the nearest
///   implemented profile rather than silently faking an unimplemented version.
/// - `MinimumOSVersion` is always enforced; conflicts return `Err`.
pub fn resolve_effective_ios_version(
    global_default: IosVersion,
    explicit_override: Option<(IosVersion, &str)>,
    plist: AppPlistVersions<'_>,
    upper_bound: Option<&CompatUpperBound>,
) -> Result<EffectiveIosVersion, String> {
    let min_os_version = plist
        .minimum_os_version
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(IosVersion::parse);

    if let Some((ver, raw)) = explicit_override {
        if ver < MIN_IMPLEMENTED_IOS_VERSION || ver > MAX_IMPLEMENTED_IOS_VERSION {
            return Err(format!(
                "Requested iOS version {raw} is outside PomeHLE's implemented range \
                 ({MIN_IMPLEMENTED_IOS_VERSION}..={MAX_IMPLEMENTED_IOS_VERSION})."
            ));
        }
        if let Some(min) = min_os_version {
            if ver < min {
                return Err(format!(
                    "Requested iOS version {raw} is lower than app's MinimumOSVersion {min}; \
                     refusing to fake an incompatible version."
                ));
            }
        }
        return Ok(EffectiveIosVersion::from_version(
            ver,
            raw.to_string(),
            format!("explicit --system-version={raw} override"),
        ));
    }

    if let Some(min) = min_os_version {
        if min > MAX_IMPLEMENTED_IOS_VERSION {
            return Err(format!(
                "App requires MinimumOSVersion {min}, which exceeds PomeHLE's highest \
                 implemented iOS version ({MAX_IMPLEMENTED_IOS_VERSION})."
            ));
        }
    }

    // Auto-select from Info.plist: DTPlatformVersion -> DTSDKName ->
    // global_default.
    let (mut selected_ver, mut selected_str, mut reason) = if let Some((ver, raw)) = plist
        .dt_platform_version
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| IosVersion::parse(s).map(|v| (v, s)))
    {
        (
            ver,
            raw.to_string(),
            format!("Info.plist DTPlatformVersion={raw:?}"),
        )
    } else if let Some((ver, raw)) = plist.dt_sdk_name.and_then(parse_iphoneos_sdk_name) {
        let platform_note = match plist.dt_platform_version {
            Some(bad) => format!(" (DTPlatformVersion={bad:?} invalid)"),
            None => " (DTPlatformVersion missing)".to_string(),
        };
        (
            ver,
            raw.to_string(),
            format!(
                "Info.plist DTSDKName={:?} -> {raw}{platform_note}",
                plist.dt_sdk_name.unwrap_or_default()
            ),
        )
    } else {
        (
            global_default,
            global_default.to_string(),
            format!(
                "global default {global_default} \
                     (DTPlatformVersion={:?}, DTSDKName={:?} unavailable or invalid)",
                plist.dt_platform_version, plist.dt_sdk_name
            ),
        )
    };

    // Apply explicit, credible compatibility upper bound if provided.
    if let Some(bound) = upper_bound {
        if bound.version < selected_ver {
            let candidate = IMPLEMENTED_IOS_VERSIONS.iter().rev().find(|p| {
                p.version <= bound.version && min_os_version.is_none_or(|min| p.version >= min)
            });
            match candidate {
                Some(profile) => {
                    return Ok(EffectiveIosVersion {
                        version: profile.version,
                        version_string: profile.canonical.to_string(),
                        profile,
                        reason: format!(
                            "downgraded from {selected_str} ({reason}) to {} \
                             to respect compatibility upper bound <= {} ({})",
                            profile.canonical, bound.version, bound.source
                        ),
                        fallback_notice: None,
                    });
                }
                None => {
                    let min_desc = min_os_version
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| MIN_IMPLEMENTED_IOS_VERSION.to_string());
                    return Err(format!(
                        "No implemented iOS version satisfies MinimumOSVersion {min_desc} \
                         and compatibility upper bound <= {} ({}).",
                        bound.version, bound.source
                    ));
                }
            }
        }
    }

    // Handle auto-selected versions outside PomeHLE's implemented profiles with
    // an explicit logged fallback (never silently fake an unimplemented
    // version).
    let mut fallback_notice = None;
    if selected_ver > MAX_IMPLEMENTED_IOS_VERSION {
        let profile = profile_for_version(MAX_IMPLEMENTED_IOS_VERSION);
        let notice = format!(
            "Auto-selected iOS version {selected_str} from {reason} is not yet implemented \
             (highest implemented profile is {}); falling back to {}.",
            profile.canonical, profile.canonical
        );
        selected_ver = profile.version;
        selected_str = profile.canonical.to_string();
        reason = format!(
            "fallback to highest implemented profile {} ({reason} is not yet implemented)",
            profile.canonical
        );
        fallback_notice = Some(notice);
    } else if selected_ver < MIN_IMPLEMENTED_IOS_VERSION {
        let profile = profile_for_version(MIN_IMPLEMENTED_IOS_VERSION);
        let notice = format!(
            "Auto-selected iOS version {selected_str} from {reason} is below lowest \
             implemented profile ({}); falling back to {}.",
            profile.canonical, profile.canonical
        );
        selected_ver = profile.version;
        selected_str = profile.canonical.to_string();
        reason = format!(
            "fallback to lowest implemented profile {} ({reason} is below implemented range)",
            profile.canonical
        );
        fallback_notice = Some(notice);
    }

    // Enforce MinimumOSVersion floor.
    if let Some(min) = min_os_version {
        if selected_ver < min {
            let candidate = IMPLEMENTED_IOS_VERSIONS
                .iter()
                .find(|p| p.version >= min)
                .ok_or_else(|| {
                    format!(
                        "App requires MinimumOSVersion {min}, which cannot be satisfied by \
                         implemented versions up to {MAX_IMPLEMENTED_IOS_VERSION}."
                    )
                })?;
            return Ok(EffectiveIosVersion {
                version: candidate.version,
                version_string: candidate.canonical.to_string(),
                profile: candidate,
                reason: format!(
                    "raised from {selected_str} ({reason}) to {} to meet MinimumOSVersion {min}",
                    candidate.canonical
                ),
                fallback_notice,
            });
        }
    }

    let profile = profile_for_version(selected_ver);
    Ok(EffectiveIosVersion {
        version: selected_ver,
        version_string: selected_str,
        profile,
        reason,
        fallback_notice,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dt_platform_version_takes_priority_over_dt_sdk_name() {
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: Some("6.1"),
                dt_sdk_name: Some("iphoneos7.1"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(6, 1, 0));
        assert_eq!(resolved.version_string, "6.1");
        assert!(!resolved.is_at_least(7, 0));
        assert!(resolved.fallback_notice.is_none());
        assert!(resolved.reason.contains("DTPlatformVersion"));
    }

    #[test]
    fn missing_or_invalid_platform_version_falls_back_to_dt_sdk_name() {
        // Missing DTPlatformVersion -> parses iphoneos7.1 -> 7.1.
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: None,
                dt_sdk_name: Some("iphoneos7.1"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(7, 1, 0));
        assert_eq!(resolved.version_string, "7.1");
        assert!(resolved.is_at_least(7, 0));
        assert!(resolved.fallback_notice.is_none());
        assert!(resolved.reason.contains("DTSDKName"));

        // Invalid DTPlatformVersion -> falls back to case-insensitive
        // DTSDKName.
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: Some("not-a-version"),
                dt_sdk_name: Some("iPhoneOS6.1"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(6, 1, 0));
        assert_eq!(resolved.version_string, "6.1");
        assert!(!resolved.is_at_least(7, 0));
    }

    #[test]
    fn both_missing_or_invalid_fall_back_to_global_default() {
        for (platform, sdk) in [
            (None, None),
            (Some(""), Some("")),
            (Some("bad"), Some("iphonesimulator7.1")),
            (Some("1.2.3.4"), Some("macosx10.9")),
            (None, Some("iphoneos")),
            (None, Some("iphoneos7.x")),
        ] {
            let resolved = resolve_effective_ios_version(
                GLOBAL_DEFAULT_IOS_VERSION,
                None,
                AppPlistVersions {
                    minimum_os_version: Some("4.3"),
                    dt_platform_version: platform,
                    dt_sdk_name: sdk,
                },
                None,
            )
            .unwrap();
            assert_eq!(resolved.version, GLOBAL_DEFAULT_IOS_VERSION);
            assert_eq!(resolved.version_string, "7.1.2");
            assert!(resolved.reason.contains("global default"));
        }
    }

    #[test]
    fn parsed_sdk_version_is_not_truncated_by_lower_global_default() {
        let lower_default = IosVersion::new(6, 1, 3);
        let resolved = resolve_effective_ios_version(
            lower_default,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: Some("7.1"),
                dt_sdk_name: Some("iphoneos7.1"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(7, 1, 0));
        assert_eq!(resolved.version_string, "7.1");
        assert!(resolved.is_at_least(7, 0));
        assert!(resolved.fallback_notice.is_none());
    }

    #[test]
    fn ios_9_profile_selected_for_sdk_9_0() {
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("6.1"),
                dt_platform_version: Some("9.0"),
                dt_sdk_name: Some("iphoneos9.0"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(9, 0, 0));
        assert_eq!(resolved.version_string, "9.0");
        assert!(resolved.is_at_least(8, 0));
        assert!(resolved.is_at_least(9, 0));
        assert_eq!(resolved.profile.canonical, "9.0");
        assert_eq!(resolved.profile.darwin_release, "15.0.0");
        assert_eq!(resolved.profile.build_number, "13A344");
        assert_eq!(resolved.profile.cf_version_number, 1240.10);
        assert_eq!(resolved.profile.foundation_version_number, 1240.10);
        assert!(resolved.fallback_notice.is_none());
    }

    #[test]
    fn ios_11_2_profile_selected_for_sdk_11_2() {
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("8.0"),
                dt_platform_version: Some("11.2"),
                dt_sdk_name: Some("iphoneos11.2"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(11, 2, 0));
        assert_eq!(resolved.version_string, "11.2");
        assert_eq!(resolved.profile.canonical, "11.2");
        assert_eq!(resolved.profile.darwin_release, "17.3.0");
        assert_eq!(resolved.profile.build_number, "15C114");
        assert_eq!(resolved.profile.cf_version_number, 1450.14);
        assert_eq!(resolved.profile.foundation_version_number, 1450.14);
        assert!(resolved.fallback_notice.is_none());
    }

    #[test]
    fn unimplemented_sdk_version_records_explicit_fallback() {
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("8.0"),
                dt_platform_version: Some("12.0"),
                dt_sdk_name: Some("iphoneos12.0"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, MAX_IMPLEMENTED_IOS_VERSION);
        assert_eq!(resolved.version_string, "11.2");
        assert!(resolved.fallback_notice.is_some());
        let notice = resolved.fallback_notice.unwrap();
        assert!(notice.contains("12.0"));
        assert!(notice.contains("11.2"));
    }

    #[test]
    fn explicit_override_takes_precedence_and_validates_min_os() {
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            Some((IosVersion::new(6, 1, 3), "6.1.3")),
            AppPlistVersions {
                minimum_os_version: Some("6.1"),
                dt_platform_version: Some("9.0"),
                dt_sdk_name: Some("iphoneos9.0"),
            },
            None,
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(6, 1, 3));
        assert_eq!(resolved.version_string, "6.1.3");
        assert!(resolved.reason.contains("explicit --system-version=6.1.3"));

        let err = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            Some((IosVersion::new(4, 3, 0), "4.3")),
            AppPlistVersions {
                minimum_os_version: Some("6.1"),
                dt_platform_version: Some("9.0"),
                dt_sdk_name: Some("iphoneos9.0"),
            },
            None,
        )
        .unwrap_err();
        assert!(err.contains("4.3"));
        assert!(err.contains("6.1"));
    }

    #[test]
    fn credible_upper_bound_and_min_os_conflicts() {
        let bound = CompatUpperBound {
            version: IosVersion::new(6, 5, 0),
            source: "verified compatibility cap".to_string(),
        };
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: Some("7.1"),
                dt_sdk_name: None,
            },
            Some(&bound),
        )
        .unwrap();
        assert_eq!(resolved.version, IosVersion::new(6, 1, 3));
        assert!(!resolved.is_at_least(7, 0));

        let conflict = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("7.0"),
                dt_platform_version: None,
                dt_sdk_name: None,
            },
            Some(&CompatUpperBound {
                version: IosVersion::new(6, 1, 3),
                source: "verified cap".to_string(),
            }),
        )
        .unwrap_err();
        assert!(conflict.contains("MinimumOSVersion 7.0"));

        let unimpl_min = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("12.0"),
                dt_platform_version: Some("12.0"),
                dt_sdk_name: None,
            },
            None,
        )
        .unwrap_err();
        assert!(unimpl_min.contains("MinimumOSVersion 12.0"));
    }

    #[test]
    fn ios_6x_vs_70_branch_boundary() {
        let ios6 = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: Some("6.1.3"),
                dt_sdk_name: None,
            },
            None,
        )
        .unwrap();
        let ios7 = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("4.3"),
                dt_platform_version: Some("7.0"),
                dt_sdk_name: None,
            },
            None,
        )
        .unwrap();
        assert!(!ios6.is_at_least(7, 0));
        assert!(ios7.is_at_least(7, 0));
        assert_eq!(ios6.profile.darwin_release, "13.0.0");
        assert_eq!(ios7.profile.darwin_release, "14.0.0");
        assert!(ios6.profile.cf_version_number < ios7.profile.cf_version_number);
        assert!(ios6.profile.foundation_version_number < ios7.profile.foundation_version_number);
    }

    #[test]
    fn major_only_minimum_os_version_is_enforced() {
        let resolved = resolve_effective_ios_version(
            GLOBAL_DEFAULT_IOS_VERSION,
            None,
            AppPlistVersions {
                minimum_os_version: Some("6"),
                dt_platform_version: Some("4.3"),
                dt_sdk_name: None,
            },
            None,
        )
        .unwrap();

        assert_eq!(resolved.version_string, "6.0");
        assert!(resolved.reason.contains("MinimumOSVersion 6.0"));
    }

    #[test]
    fn libcxx_availability_boundary_at_ios_5_0() {
        for (platform, has_libcxx) in [("4.3.5", false), ("5.0", true), ("5.0.1", true)] {
            let resolved = resolve_effective_ios_version(
                GLOBAL_DEFAULT_IOS_VERSION,
                None,
                AppPlistVersions {
                    dt_platform_version: Some(platform),
                    ..Default::default()
                },
                None,
            )
            .unwrap();

            assert_eq!(resolved.version_string, platform);
            assert_eq!(resolved.has_libcxx(), has_libcxx);
        }
    }
}
