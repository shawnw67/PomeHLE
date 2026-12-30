/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! PomeHLE is a high-level emulator (HLE) for early iOS apps.
//!
//! In various places, the terms "guest" and "host" are used to distinguish
//! between the emulated application (the "guest") and the emulator itself (the
//! "host"), and more generally, their different environments.
//! For example:
//! - The guest is a 32-bit application, so a "guest pointer" is 32 bits.
//! - The host is a 64-bit application, so a "host pointer" is 64 bits.
//! - The guest can only directly access "guest memory".
//! - The host can access both "guest memory" and "host memory".
//! - A "guest function" is emulated Arm code, usually from the app binary.
//! - A "host function" is a Rust function that is part of this emulator.

// Allow the crate to have a non-snake-case name (PomeHLE).
// This also allows items in the crate to have non-snake-case names.
#![allow(non_snake_case)]
// The documentation for this crate is intended to include private items.
// rustdoc complains about some public macros that link to private items, but
// we're forced to make those macros public by the weird macro scoping rules,
// so this warning is unhelpful.
#![allow(rustdoc::private_intra_doc_links)]

#[macro_use]
mod log;
mod abi;
mod android_jni;
#[cfg(target_os = "android")]
mod android_launcher;
mod android_media;
mod android_text_input;
mod arch;
mod arm64_metal;
mod arm64_metal_common;
#[cfg(any(
    target_os = "android",
    all(target_os = "macos", target_arch = "aarch64")
))]
mod arm64_metal_vulkan;
mod arm64_msl;
mod arm64_native;
mod arm64_session;
mod arm64_sqlite;
mod arm64_unwind;
#[cfg(any(target_os = "macos", target_os = "android"))]
mod arm64_window;
mod audio;
mod bundle;
mod cpu;
mod debug;
mod device_profiles;
mod dyld;
mod dyld64;
mod env_flags;
mod environment;
mod fast_hash;
mod font;
mod font_policy;
mod frameworks;
mod fs;
mod gdb;
mod gles;
mod gles64;
mod host_fonts;
mod image;
pub mod ios_version;
pub mod lan;
mod libc;
mod licenses;
mod mach_o;
mod mach_o64;
mod matrix;
mod mem;
mod mem64;
mod network_trace;
mod nib64;
mod objc;
mod objc64;
mod options;
mod parallel_jit;
mod paths;
mod performance;
mod save_research;
mod stack;
pub mod transport;
mod window;
mod xml64;

// Environment is used very frequently used and used to be in this module, so
// it is re-exported to avoid having to update lots of imports. The other things
// probably shouldn't be, but they need a new home (TODO).
// Unlike its siblings, this module should be considered private and only used
// via re-exports.
use environment::{Environment, MutexId, MutexType, ThreadId, PTHREAD_MUTEX_DEFAULT};

use std::path::PathBuf;

pub use PomeHLE_version::*;

/// This is the true entry point on Android (SDLActivity calls it after
/// initialization). On other platforms the true entry point is in src/bin.rs.
#[cfg(target_os = "android")]
#[no_mangle]
// SDL always passes a valid argv.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn SDL_main(
    argc: std::ffi::c_int,
    argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    // Rust's default panic handler prints to stderr, but on Android that just
    // gets discarded, so we set a custom hook to make debugging easier.
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            s
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s
        } else {
            "(non-string payload)"
        };
        if let Some(location) = info.location() {
            echo!("Panic at {}: {}", location, payload);
        } else {
            echo!("Panic: {}", payload);
        }
    }));

    // The launcher (LauncherActivity.java) passes the app path and options
    // as arguments (see MainActivity.getArguments()). Empty args: brings up
    // the app picker.
    let args: Vec<String> = (0..argc.max(1))
        .map(|i| unsafe {
            let arg = if argv.is_null() {
                std::ptr::null()
            } else {
                *argv.offset(i as isize)
            };
            if arg.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(arg).to_string_lossy().into_owned()
            }
        })
        .collect();
    match main(args.into_iter()) {
        Ok(_) => echo!("PomeHLE finished"),
        Err(e) => echo!("PomeHLE errored: {e:?}"),
    }
    0
}

const USAGE: &str = "\
Usage:
    PomeHLE [PATH] [OPTIONS]

PATH should be a path to a .app bundle or .ipa file.

If no app path or special option is specified, a GUI app picker is displayed.

Special options:
    --multiplayer host|browse|join [OPTIONS]
        Standalone LAN transport console (must be the first option).
        Use --multiplayer --help for details. No GameKit integration yet.

    --help
        Display this help text.

    --copyright
        Display copyright, authorship and license information.

    --info
        Print basic information about the app bundle without running the app.
";

/// Whether the app bundle's main executable contains a 64-bit ARM (`arm64`)
/// Mach-O slice. Used to route both 64-bit-only and dual-architecture
/// (32-bit + 64-bit fat) apps to the ARM64 backend by default, while pure
/// 32-bit apps continue using the 32-bit emulator.
#[cfg(any(target_os = "android", target_os = "macos"))]
fn bundle_has_arm64(bundle_path: &std::path::Path) -> bool {
    const CPU_TYPE_ARM64: u32 = 0x0100_000c;
    fn cpu_types(bytes: &[u8]) -> Vec<u32> {
        let le = |data: &[u8]| u32::from_le_bytes(data.try_into().unwrap());
        let be = |data: &[u8]| u32::from_be_bytes(data.try_into().unwrap());
        match bytes.get(..4) {
            Some([0xca, 0xfe, 0xba, 0xbe]) | Some([0xca, 0xfe, 0xba, 0xbf]) => {
                if bytes.len() < 8 {
                    return Vec::new();
                }
                let count = be(&bytes[4..8]) as usize;
                let wide = bytes[3] == 0xbf;
                let entry_size = if wide { 32 } else { 20 };
                if count > bytes.len().saturating_sub(8) / entry_size {
                    return Vec::new();
                }
                bytes[8..8 + count * entry_size]
                    .chunks_exact(entry_size)
                    .map(|entry| be(&entry[..4]))
                    .collect()
            }
            Some([0xbe, 0xba, 0xfe, 0xca]) | Some([0xbf, 0xba, 0xfe, 0xca]) => {
                if bytes.len() < 8 {
                    return Vec::new();
                }
                let count = le(&bytes[4..8]) as usize;
                let wide = bytes[3] == 0xbf;
                let entry_size = if wide { 32 } else { 20 };
                if count > bytes.len().saturating_sub(8) / entry_size {
                    return Vec::new();
                }
                bytes[8..8 + count * entry_size]
                    .chunks_exact(entry_size)
                    .map(|entry| le(&entry[..4]))
                    .collect()
            }
            Some([0xce, 0xfa, 0xed, 0xfe]) | Some([0xcf, 0xfa, 0xed, 0xfe]) => {
                if bytes.len() < 8 {
                    return Vec::new();
                }
                vec![le(&bytes[4..8])]
            }
            Some([0xfe, 0xed, 0xfa, 0xce]) | Some([0xfe, 0xed, 0xfa, 0xcf]) => {
                if bytes.len() < 8 {
                    return Vec::new();
                }
                vec![be(&bytes[4..8])]
            }
            _ => Vec::new(),
        }
    }
    let Ok(plist) = plist::Value::from_file(bundle_path.join("Info.plist")) else {
        return false;
    };
    let Some(executable) = plist
        .as_dictionary()
        .and_then(|dict| dict.get("CFBundleExecutable"))
        .and_then(|value| value.as_string())
    else {
        return false;
    };
    let Ok(bytes) = std::fs::read(bundle_path.join(executable)) else {
        return false;
    };
    let cpus = cpu_types(&bytes);
    cpus.contains(&CPU_TYPE_ARM64)
}

pub fn main<T: Iterator<Item = String>>(mut args: T) -> Result<(), String> {
    echo!("PomeHLE {} — https://github.com/shawnw67/PomeHLE", VERSION);
    if GITHUB_RUN_ID.is_some() && !branding().is_empty() {
        echo!(
            "Built from branch {:?} of {:?} by GitHub Actions workflow run {}/{}/actions/runs/{}.",
            GITHUB_REF_NAME.unwrap(),
            GITHUB_REPOSITORY.unwrap(),
            GITHUB_SERVER_URL.unwrap(),
            GITHUB_REPOSITORY.unwrap(),
            GITHUB_RUN_ID.unwrap()
        );
    }
    echo!();

    {
        let base_path = paths::user_data_base_path();
        log!("Base path for PomeHLE files: {}", base_path.display());
        paths::prepopulate_user_data_dir();
    }

    let _ = args.next().unwrap(); // skip argv[0]

    let mut bundle_path: Option<PathBuf> = None;
    let mut just_info = false;
    let mut option_args = Vec::new();
    let mut options = options::Options::default();
    let mut app_args = None::<Vec<String>>;

    for arg in args {
        if let Some(ref mut app_args) = app_args {
            app_args.push(arg);
        } else if arg == "--args" {
            app_args = Some(Vec::new());
        } else if arg == "--help" {
            echo!("{}", USAGE);
            echo!("{}", options::OPTIONS_HELP);
            return Ok(());
        } else if arg == "--copyright" {
            echo!("{}", licenses::get_text());
            return Ok(());
        } else if arg == "--info" {
            just_info = true;
        } else if let Some(backend) = arg.strip_prefix("--arm64-metal-backend=") {
            // Android's launcher passes this as an argv option because the
            // app process cannot be given environment variables by adb.
            std::env::set_var("POMEHLE_ARM64_METAL_BACKEND", backend);
        } else if arg == "--arm64-vk-profile" {
            std::env::set_var("POMEHLE_ARM64_VK_PROFILE", "1");
        } else if arg == "--arm64-tick-profile" {
            std::env::set_var("POMEHLE_ARM64_TICK_PROFILE", "1");
        } else if arg == "--prefer-32bit" {
            std::env::set_var("POMEHLE_ARM64_EXPERIMENTAL", "0");
        } else if arg == "--arm64-hle-profile" {
            std::env::set_var("POMEHLE_ARM64_HLE_PROFILE", "1");
        } else if arg == "--arm64-metal-trace" {
            std::env::set_var("POMEHLE_ARM64_METAL_TRACE", "1");
        } else if arg == "--arm64-metal-draw-trace" {
            std::env::set_var("POMEHLE_ARM64_METAL_DRAW_TRACE", "1");
        } else if arg == "--arm64-metal-frames" {
            std::env::set_var("POMEHLE_ARM64_METAL_FRAMES", "1");
        } else if arg == "--arm64-gles-tgt-trace" {
            std::env::set_var("POMEHLE_ARM64_GLES_TGT_TRACE", "1");
        } else if arg == "--arm64-gles-dump-shaders" {
            std::env::set_var("POMEHLE_ARM64_GLES_DUMP_SHADERS", "1");
        } else if let Some(spec) = arg.strip_prefix("--arm64-il2cpp-probe=") {
            std::env::set_var("POMEHLE_ARM64_IL2CPP_PROBE", spec);
        } else if let Some(spec) = arg.strip_prefix("--arm64-auto-touch=") {
            std::env::set_var("POMEHLE_ARM64_AUTO_TOUCH", spec);
        } else if let Some(spec) = arg.strip_prefix("--arm64-il2cpp-class-filter=") {
            std::env::set_var("POMEHLE_ARM64_IL2CPP_CLASS_FILTER", spec);
        // Parse an option and store a backup in option_args so that we can
        // reapply them after file options are loaded. This ensures that
        // command line options take precedence over file options.
        } else if options.parse_argument(&arg)? {
            option_args.push(arg);
        } else if bundle_path.is_none() {
            bundle_path = Some(PathBuf::from(arg));
        } else {
            echo!("{}", USAGE);
            echo!("{}", options::OPTIONS_HELP);
            return Err(format!("Unexpected argument: {arg:?}"));
        }
    }

    if options.dumping_options.symbols {
        let mut file = std::fs::File::create(&options.dumping_file).map_err(|e| e.to_string())?;
        dyld::Dyld::dump_host_symbols(&mut file).unwrap();
        return Ok(());
    }

    let bundle_path = if let Some(bundle_path) = bundle_path {
        bundle_path
    } else {
        let mut options = options::Options::default();
        // Apply command-line options only (no app-specific options apply)
        for option_arg in &option_args {
            let parse_result = options.parse_argument(option_arg);
            assert!(parse_result == Ok(true));
        }
        if options.headless {
            return Err(
                "No app specified. Use the --help flag to see command-line usage.".to_string(),
            );
        }
        echo!(
            "No app specified, opening app picker. Use the --help flag to see command-line usage."
        );
        let (bundle_path, mut extra_options) = environment::app_picker::app_picker(options)?;
        option_args.append(&mut extra_options);
        bundle_path
    };

    // When PowerShell does tab-completion on a directory, for some reason it
    // expands it to `'..\My Bundle.app\'` and that trailing \ seems to
    // get interpreted as escaping a double quotation mark?
    #[cfg(windows)]
    if let Some(fixed) = bundle_path.to_str().and_then(|s| s.strip_suffix('"')) {
        log!("Warning: The bundle path has a trailing quotation mark! This often happens accidentally on Windows when tab-completing, because '\\\"' gets interpreted by Rust in the wrong way. Did you meant to write {:?}?", fixed);
    }

    #[cfg(target_os = "android")]
    let bundle_data = {
        if bundle_path
            .extension()
            .is_none_or(|extension| extension != "app")
            || !bundle_path.is_dir()
        {
            return Err("Open a game by importing its IPA from the Android launcher first.".into());
        }
        fs::BundleData::open_host_dir(&bundle_path)
    };
    #[cfg(not(target_os = "android"))]
    let bundle_data = fs::BundleData::open_any(&bundle_path);
    let bundle_data = bundle_data.map_err(|e| format!("Could not open app bundle: {e}"))?;
    let (bundle, fs) = match bundle::Bundle::new_bundle_and_fs_from_host_path(
        bundle_data,
        /* read_only_mode: */ false,
    ) {
        Ok(bundle) => bundle,
        Err(err) => {
            return Err(format!("Application bundle error: {err}"));
        }
    };

    let app_id = bundle.bundle_identifier();
    let minimum_os_version = bundle.minimum_os_version();
    let required_device_capabilities = bundle.required_device_capabilities();
    let device_family = bundle.device_family_array();

    echo!("App bundle info:");
    echo!("- Display name: {}", bundle.display_name());
    echo!("- Version: {}", bundle.bundle_version());
    echo!("- Identifier: {}", app_id);
    if let Some(canonical_name) = bundle.canonical_bundle_name() {
        echo!("- Internal name (canonical): {}.app", canonical_name);
    } else {
        echo!("- Internal name (from FS): {}.app", bundle.bundle_name());
    }
    echo!(
        "- Minimum OS version: {}",
        minimum_os_version.unwrap_or("(not specified)")
    );
    echo!(
        "- Required device capabilities: {}",
        if !required_device_capabilities.is_empty() {
            required_device_capabilities.join(", ")
        } else {
            "(not specified)".to_string()
        }
    );
    echo!(
        "- Device family: {}",
        if !device_family.is_empty() {
            device_family
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            "(not specified)".to_string()
        }
    );
    echo!();

    // Apply options from files
    fn apply_options<F: std::io::Read, P: std::fmt::Display>(
        file: F,
        path: P,
        options: &mut options::Options,
        app_id: &str,
    ) -> Result<(), String> {
        match options::get_options_from_file(file, app_id) {
            Ok(Some(options_string)) => {
                echo!(
                    "Using options from {} for this app: {}",
                    path,
                    options_string
                );
                for option_arg in options_string.split_ascii_whitespace() {
                    match options.parse_argument(option_arg) {
                        Ok(true) => (),
                        Ok(false) => return Err(format!("Unknown option {option_arg:?}")),
                        Err(err) => return Err(format!("Invalid option {option_arg:?}: {err}")),
                    }
                }
            }
            Ok(None) => {
                echo!("No options found for this app in {}", path);
            }
            Err(e) => {
                echo!("Warning: {}", e);
            }
        }
        Ok(())
    }
    let default_options_path = paths::DEFAULT_OPTIONS_FILE;
    match paths::ResourceFile::open(default_options_path) {
        Ok(mut file) => apply_options(file.get(), default_options_path, &mut options, app_id)?,
        Err(err) => echo!("Warning: Could not open {}: {}", default_options_path, err),
    }
    let user_options_path = paths::user_data_base_path().join(paths::USER_OPTIONS_FILE);
    match std::fs::File::open(&user_options_path) {
        Ok(file) => apply_options(file, user_options_path.display(), &mut options, app_id)?,
        Err(err) => echo!(
            "Warning: Could not open {}: {}",
            user_options_path.display(),
            err
        ),
    }
    echo!();

    // Apply command-line options
    for option_arg in option_args {
        let parse_result = options.parse_argument(&option_arg);
        assert!(parse_result == Ok(true));
    }

    #[cfg(any(target_os = "macos", target_os = "android"))]
    if arm64_session::Arm64Session::experimental_enabled() && bundle_has_arm64(&bundle_path) {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            arm64_window::run(&bundle_path, &mut options)
        }));
        return match res {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                if options.popup_errors {
                    window::show_error_messagebox(None, e.as_str());
                }
                Err(e)
            }
            Err(e) => {
                if options.popup_errors {
                    let error_string = if let Some(s) = e.downcast_ref::<&str>() {
                        s
                    } else if let Some(s) = e.downcast_ref::<String>() {
                        s
                    } else {
                        "(non-string payload)"
                    };
                    window::show_error_messagebox(None, error_string);
                }
                std::panic::resume_unwind(e)
            }
        };
    }

    if required_device_capabilities.contains(&"opengles-2")
        || required_device_capabilities.contains(&"opengles-3")
    {
        echo!("Warning: app requires OpenGL ES 2.0+ support. Only OpenGL ES 1.1 is currently supported.");
    }

    if just_info {
        return Ok(());
    }

    let plist_versions = ios_version::AppPlistVersions {
        minimum_os_version,
        dt_platform_version: bundle.dt_platform_version(),
        dt_sdk_name: bundle.dt_sdk_name(),
    };
    echo!(
        "App Info.plist version fields: DTPlatformVersion={}, DTSDKName={}, MinimumOSVersion={}",
        plist_versions.dt_platform_version.unwrap_or("(none)"),
        plist_versions.dt_sdk_name.unwrap_or("(none)"),
        plist_versions.minimum_os_version.unwrap_or("(none)"),
    );
    options.resolve_effective_ios_version(plist_versions)?;
    let eff = &options.effective_ios_version;
    if let Some(notice) = &eff.fallback_notice {
        echo!("Warning: {}", notice);
    }
    echo!(
        "Effective iOS version: {} (profile {}, Darwin {}, Build {}, CF {:.2}, NSFoundation {:.2}, libc++={})",
        eff.version_string,
        eff.profile.canonical,
        eff.profile.darwin_release,
        eff.profile.build_number,
        eff.profile.cf_version_number,
        eff.profile.foundation_version_number,
        eff.has_libcxx(),
    );
    echo!("iOS version selection reason: {}", eff.reason);
    echo!();

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Environment::new(bundle, fs, options.clone(), app_args.unwrap_or_default())
    }));
    let env = match res {
        Ok(ret) => match ret {
            Ok(env) => env,
            Err(e) => {
                if options.popup_errors {
                    window::show_error_messagebox(None, e.as_str());
                }
                return Err(e);
            }
        },
        Err(e) => {
            if options.popup_errors {
                let error_string = if let Some(s) = e.downcast_ref::<&str>() {
                    s
                } else if let Some(s) = e.downcast_ref::<String>() {
                    s
                } else {
                    "(non-string payload)"
                };
                window::show_error_messagebox(None, error_string);
            }
            std::panic::resume_unwind(e)
        }
    };
    env.run();
    Ok(())
}
