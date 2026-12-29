//! Experimental macOS window/event-loop host for the ARM64 backend.
//!
//! This is deliberately gated off by default (the caller checks both
//! `POMEHLE_ARM64_EXPERIMENTAL` and `POMEHLE_ARM64_WINDOW`). It does not touch
//! the ARMv6/ARMv7 launch path.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::arm64_session::{Arm64Session, TextInputKind, TouchPhase};
use crate::options::Options;
use crate::window::{DeviceOrientation, Event, GLVersion, TextInputEvent, Window};

/// Run an ARM64 app in a real SDL window. Timers advance from the monotonic
/// clock and mouse presses become real UITouch/UIEvent objects delivered
/// through the guest UIResponder chain.
pub fn run(bundle_path: &Path, options: &mut Options) -> Result<(), String> {
    // Fieldrunners and most games from this era declare a landscape-only
    // interface. Honour it before booting UIKit so that the guest's
    // `_screenDimensions`, window and touch coordinates agree.
    let (orientation, screen_size, interface_orientation) = bundle_orientation(bundle_path);
    options.initial_orientation = orientation;
    // `Window::new` expects `device_screen_size` in portrait (short, long)
    // orientation and rotates it according to `initial_orientation`.
    options.device_screen_size = Some((
        screen_size.0.min(screen_size.1),
        screen_size.0.max(screen_size.1),
    ));
    options.touch_map_size = None;

    // On Android the guest's UIScreen.scale decides how many pixels Unity
    // renders the scene at (METAL drawable size = bounds * scale). The default
    // of 1 renders a 480x320 image which the host then stretches to the
    // physical display, so text and sprites look blurry. Keep an SDL video
    // reference alive and use the real display size to render at (nearly)
    // native resolution unless the user overrides it.
    #[cfg(target_os = "android")]
    let (_sdl_keepalive, _video_keepalive, android_display) = {
        let mut sdl = None;
        let mut video = None;
        let mut size = None;
        if let Ok(s) = sdl2::init() {
            if let Ok(v) = s.video() {
                if let Ok(bounds) = v.display_bounds(0) {
                    size = Some(crate::window::rotate_fullscreen_size(
                        orientation,
                        bounds.size(),
                    ));
                }
                video = Some(v);
            }
            sdl = Some(s);
        }
        (sdl, video, size)
    };
    let env_screen_scale: Option<f64> = std::env::var("POMEHLE_ARM64_SCREEN_SCALE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|s: &f64| (1.0..=6.0).contains(s));
    #[cfg(target_os = "android")]
    let screen_scale: f64 = env_screen_scale.unwrap_or_else(|| {
        let Some((display_w, display_h)) = android_display else {
            return 1.0;
        };
        let fit = (display_w as f64 / f64::from(screen_size.0))
            .min(display_h as f64 / f64::from(screen_size.1));
        fit.floor().clamp(1.0, 2.0)
    });
    #[cfg(not(target_os = "android"))]
    let screen_scale: f64 = env_screen_scale.unwrap_or(1.0);
    let mut session = Arm64Session::boot_app(bundle_path)?;
    let mut languages = options
        .preferred_languages
        .clone()
        .unwrap_or_else(crate::window::system_language_codes);
    languages.retain(|lang| !lang.is_empty());
    if !languages.is_empty() {
        session.objc.languages = languages;
    }
    session.objc.region = sdl2::locale::get_preferred_locales().find_map(|loc| loc.country);
    session.set_screen_size(screen_size);
    session.set_screen_scale(screen_scale);
    session.set_status_bar_orientation(interface_orientation);

    let use_vulkan_window = session.uses_metal() && session.vulkan_instance_handle().is_some();
    let mut window = if use_vulkan_window {
        Window::new_vulkan("PomeHLE ARM64 (experimental)", None, None, options, None)
    } else {
        Window::new("PomeHLE ARM64 (experimental)", None, None, options, None)
    };
    // ARM64 targets iOS 11; its guest framebuffer is already rotated to the
    // interface orientation, so mouse coordinates must not be rotated again.
    window.set_ios8_coords(true);

    let portable_gl = if use_vulkan_window {
        let vk_instance = session
            .vulkan_instance_handle()
            .ok_or_else(|| "Vulkan instance missing for Vulkan window".to_string())?;
        let surface = window
            .create_vulkan_surface(vk_instance)
            .map_err(|e| format!("Could not create Vulkan surface: {e}"))?;
        let ((draw_w, draw_h), _) = window.drawable_and_viewport();
        session.attach_vulkan_surface(surface, (draw_w as u32, draw_h as u32))?;
        None
    } else if session.uses_metal() {
        None
    } else {
        #[cfg(target_os = "android")]
        let programmable = session.dyld.uses_programmable_gles();
        #[cfg(target_os = "android")]
        let version = if programmable {
            GLVersion::GLES30
        } else {
            GLVersion::GLES11
        };
        #[cfg(not(target_os = "android"))]
        let version = GLVersion::GL21Compat;
        let gl_ctx = window
            .create_gl_context(version)
            .map_err(|e| format!("Could not create ARM64 native GLES context: {e}"))?;
        unsafe {
            window.make_gl_context_current(&gl_ctx);
        }
        #[cfg(target_os = "android")]
        {
            if programmable {
                PomeHLE_gl_bindings::gles30::load_with(|s| window.gl_get_proc_address(s));
                session.gles.enable_programmable();
                crate::gles64::init_android_host_egl();
                log!("[arm64-gles] programmable hardware path (ES3 context)");
            } else {
                PomeHLE_gl_bindings::gles11::load_with(|s| window.gl_get_proc_address(s));
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            PomeHLE_gl_bindings::gl21compat::load_with(|s| window.gl_get_proc_address(s));
        }
        session.gles.enable_native_gles();
        log!("[arm64-gles] native hardware GLES enabled");
        Some(gl_ctx)
    };

    session.with_native_session_lock(|s| s.run_main())?;

    let mut last_frame = Instant::now();
    let mut fps_log_time = Instant::now();
    let mut fps_log_frames: u32 = 0;
    let mut fps_present_total = Duration::ZERO;
    let mut fps_presents: u32 = 0;
    let mut fps_tick_total = Duration::ZERO;
    let trace = std::env::var("POMEHLE_ARM64_WINDOW_TRACE").as_deref() == Ok("1");
    let game_trace = trace && std::env::var("POMEHLE_ARM64_GAME_TRACE").as_deref() == Ok("1");
    let mut last_good_frame: Option<Vec<u8>> = None;
    let mut frame_number: u64 = 0;
    let mut text_input_started = false;
    let mut last_text_preview: Option<String> = None;
    let mut redraw_after_resume = false;
    loop {
        window.poll_for_events(options);

        let mut pending_move: Option<(f64, f64)> = None;
        while let Some(event) = window.pop_event() {
            match event {
                Event::Quit | Event::AppWillTerminate => {
                    if text_input_started {
                        window.stop_text_input();
                    }
                    return Ok(());
                }
                Event::AppWillResignActive => {
                    // SDL suspends event polling until we acknowledge the background
                    // transition. Swapping against the old Android surface loses frames.
                    crate::audio::openal::pause_all_devices();
                    let resumed = window.wait_until_active(options);
                    crate::audio::openal::resume_all_devices();
                    if !resumed {
                        if text_input_started {
                            window.stop_text_input();
                        }
                        return Ok(());
                    }
                    redraw_after_resume = true;
                    last_frame = Instant::now();
                }
                Event::TouchesDown(points) => {
                    if let Some(loc) = pending_move.take() {
                        session.with_native_session_lock(|s| {
                            s.dispatch_touch(TouchPhase::Move, loc)
                        })?;
                    }
                    for (_, (x, y)) in points {
                        if trace {
                            eprintln!("[arm64-window] touch down ({x},{y})");
                        }
                        session.with_native_session_lock(|s| {
                            s.dispatch_touch(TouchPhase::Down, (x as f64, y as f64))
                        })?;
                    }
                }
                Event::TouchesMove(points) => {
                    // Coalesce high-rate digitizer moves (120-240 Hz on Android) to
                    // one move per display frame, matching iOS UIApplication delivery
                    // and avoiding repeated per-move pathfinding/hit-testing bursts.
                    if let Some((_, (x, y))) = points.into_iter().last() {
                        pending_move = Some((x as f64, y as f64));
                    }
                }
                Event::TouchesUp(points) => {
                    if let Some(loc) = pending_move.take() {
                        session.with_native_session_lock(|s| {
                            s.dispatch_touch(TouchPhase::Move, loc)
                        })?;
                    }
                    for (_, (x, y)) in points {
                        if trace {
                            eprintln!("[arm64-window] touch up ({x},{y})");
                        }
                        session.with_native_session_lock(|s| {
                            s.dispatch_touch(TouchPhase::Up, (x as f64, y as f64))
                        })?;
                    }
                }
                Event::TextInput(event) => {
                    let event = match event {
                        TextInputEvent::Text(text) => TextInputKind::Text(text),
                        TextInputEvent::Backspace => TextInputKind::Backspace,
                        TextInputEvent::Return => TextInputKind::Return,
                    };
                    session.with_native_session_lock(|s| s.text_input(event))?;
                }
                _ => {}
            }
        }
        if let Some(loc) = pending_move {
            if trace {
                eprintln!("[arm64-window] touch move ({},{})", loc.0, loc.1);
            }
            session.with_native_session_lock(|s| s.dispatch_touch(TouchPhase::Move, loc))?;
        }
        let current_text_preview = session.with_native_session_lock(|s| s.active_text_input_text());
        let wants_text_input = current_text_preview.is_some();
        if wants_text_input != text_input_started {
            if wants_text_input {
                window.start_text_input();
            } else {
                window.stop_text_input();
            }
            text_input_started = wants_text_input;
        }
        if current_text_preview != last_text_preview {
            window.set_text_input_preview(current_text_preview.as_deref());
            last_text_preview = current_text_preview;
        }

        // Keep the guest timer clock tied to the wall clock; never busy-wait or
        // force updateView directly.
        if let Some(gl_ctx) = &portable_gl {
            // Preserve a current guest context across frames. On resume SDL
            // must restore its window surface before reattaching the guest.
            #[cfg(target_os = "android")]
            let rebind = redraw_after_resume || !crate::gles64::selected_egl_is_current();
            #[cfg(not(target_os = "android"))]
            let rebind = true;
            if rebind {
                unsafe { window.make_gl_context_current(gl_ctx) };
            }
        }
        session.gles.begin_frame()?;
        let tick_started = Instant::now();
        session.with_native_session_lock(|s| s.tick())?;
        fps_tick_total += tick_started.elapsed();
        if let Ok(dir) = std::env::var("POMEHLE_ARM64_SAVE_TEXTURES") {
            if frame_number.is_multiple_of(60) {
                let _ = std::fs::create_dir_all(&dir);
                for id in session.gles.texture_ids() {
                    let path = format!("{dir}/texture-{id}.png");
                    let _ = session.gles.save_texture_png(id, &path);
                }
            }
        }
        let trace_frame = trace && frame_number.is_multiple_of(60);
        let mut game_snapshot = None;
        let (debug_forms, debug_timers) = session.with_native_session_lock(|s| {
            if trace_frame {
                (Some(s.debug_form_names()), Some(s.timer_debug()))
            } else {
                (None, None)
            }
        });
        // Gameplay diagnostics are read-only getters. In addition to the
        // 60-frame window trace, log them every 5 frames when GAME_TRACE=1 so
        // short-lived projectile/damage events remain observable in a real
        // window run.
        let debug_hud = session.with_native_session_lock(|s| {
            if trace_frame || (game_trace && frame_number.is_multiple_of(5)) {
                let snapshot = s.debug_hud_state();
                if !trace_frame {
                    game_snapshot = snapshot.clone();
                }
                snapshot
            } else {
                None
            }
        });
        let gl_state = if trace_frame {
            Some(session.gles.debug_state())
        } else {
            None
        };
        let last_timer_fire =
            session.with_native_session_lock(|s| s.last_timer_fire().map(str::to_owned));
        let (width, height, pixels) = session.gles.framebuffer();
        // Scanning the whole software framebuffer (e.g. 1980x1320) every frame
        // just to detect an all-clear frame costs milliseconds on Android.
        // Only do it for diagnostic frames or when the software framebuffer is
        // actually going to be presented (non-direct-present fallback).
        let mut colors: Option<usize> = trace_frame.then(|| count_framebuffer_colors(pixels));
        if let (Some(forms), Some(timers)) = (debug_forms, debug_timers) {
            let draw_diag = if std::env::var("POMEHLE_ARM64_GLES_RECENT").as_deref() == Ok("1") {
                session.gles.draw_diagnostics(trace_frame)
            } else {
                String::new()
            };
            eprintln!(
                "[arm64-window] frame={frame_number} fb={}x{} colors={} calls={} unknown={} gl_state={gl_state:?} forms={forms:?} timers={timers:?} first_draw={:?} timer={:?} hud={:?} {draw_diag}",
                width,
                height,
                colors.unwrap_or(0),
                session.gles.calls,
                session.gles.unknown.len(),
                session.gles.first_draw,
                last_timer_fire,
                debug_hud
            );
        } else if let Some(hud) = game_snapshot {
            eprintln!("[arm64-game] frame={frame_number} {hud}");
        }
        frame_number = frame_number.wrapping_add(1);
        // Some iOS 11 apps clear the single software framebuffer on every
        // updateView and only draw on the first frame after a form change.
        // Presenting that clear would blank the window, so retain the last
        // frame that actually contained rendered pixels.
        let present_started = Instant::now();
        if session.gles.is_native_active() {
            if session.gles.take_presented() || redraw_after_resume {
                redraw_after_resume = false;
                let (drawable, viewport) = window.drawable_and_viewport();
                session.gles.blit_to_window(drawable, viewport);
                window.swap_buffers();
                fps_presents += 1;
            }
        } else if session.has_vulkan_swapchain() {
            let ((draw_w, draw_h), viewport) = window.drawable_and_viewport();
            if let Err(e) = session.present_vulkan_frame((draw_w as u32, draw_h as u32), viewport) {
                log!("[arm64-window] vulkan present failed: {e}");
            }
        } else if let Some((metal_width, metal_height, metal_pixels)) = session.metal_frame_ref() {
            window.present_arm64_frame(metal_width, metal_height, metal_pixels);
        } else if !pixels.is_empty() {
            let colors = *colors.get_or_insert_with(|| count_framebuffer_colors(pixels));
            let present_pixels: &[u8] = if colors > 1 {
                last_good_frame = Some(pixels.to_vec());
                pixels
            } else {
                last_good_frame.as_deref().unwrap_or(pixels)
            };
            window.present_arm64_frame(width as usize, height as usize, present_pixels);
        }
        fps_present_total += present_started.elapsed();

        // Periodic frame-rate log (visible in PomeHLE_log.txt on Android) so
        // guest render scale changes can be checked against real hardware.
        fps_log_frames += 1;
        let fps_elapsed = fps_log_time.elapsed();
        if fps_elapsed >= Duration::from_secs(5) {
            let seconds = fps_elapsed.as_secs_f64();
            log!(
                "[arm64-window] fps {:.1} ({} frames in {:.1}s) tick={:.1}ms present={:.1}ms scale={} gl_calls={} presents={} diag=({})",
                f64::from(fps_log_frames) / seconds,
                fps_log_frames,
                seconds,
                fps_tick_total.as_secs_f64() * 1000.0 / f64::from(fps_log_frames.max(1)),
                fps_present_total.as_secs_f64() * 1000.0 / f64::from(fps_log_frames.max(1)),
                screen_scale,
                session.gles.calls,
                fps_presents,
                session.gles.draw_diagnostics(trace)
            );
            if trace {
                log!(
                    "arm64 window gl_callers:{}",
                    crate::arm64_session::arm64_gl_caller_summary()
                );
            }
            fps_log_time = Instant::now();
            fps_log_frames = 0;
            fps_presents = 0;
            fps_present_total = Duration::ZERO;
            fps_tick_total = Duration::ZERO;
        }

        let target = last_frame + Duration::from_millis(16);
        let now = Instant::now();
        if now < target {
            std::thread::sleep(target - now);
            last_frame = target;
        } else {
            last_frame = now;
        }
    }
}

fn count_framebuffer_colors(pixels: &[u8]) -> usize {
    let mut colors = std::collections::HashSet::new();
    for pixel in pixels.as_chunks::<4>().0 {
        colors.insert((pixel[0], pixel[1], pixel[2]));
    }
    colors.len()
}

/// Optional debug override for the guest screen size, `WxH` in interface
/// orientation (e.g. `POMEHLE_ARM64_SCREEN_SIZE=568x320`). Used to check how
/// apps lay out on other iOS 11+ device geometries without rebuilding.
fn env_screen_size() -> Option<(u32, u32)> {
    let raw = std::env::var("POMEHLE_ARM64_SCREEN_SIZE").ok()?;
    let (w, h) = raw.split_once('x').or_else(|| raw.split_once('X'))?;
    let w: u32 = w.trim().parse().ok()?;
    let h: u32 = h.trim().parse().ok()?;
    (w >= 16 && h >= 16).then_some((w, h))
}

/// Check whether the bundle opts into 16:9 widescreen (568-point iPhone 5+
/// geometry) via launch-image files or Info.plist declarations, matching
/// `Bundle::supports_widescreen` in the 32-bit runtime.
fn bundle_supports_widescreen(bundle_path: &Path, dictionary: Option<&plist::Dictionary>) -> bool {
    let base = dictionary
        .and_then(|d| d.get("UILaunchImageFile"))
        .and_then(plist::Value::as_string)
        .unwrap_or("Default");
    let base = base.strip_suffix(".png").unwrap_or(base);
    let candidates = [
        format!("{base}-568h@2x.png"),
        "Default-568h@2x.png".to_string(),
        "LaunchImage-568h@2x.png".to_string(),
        "LaunchImage-700-568h@2x.png".to_string(),
    ];
    if candidates
        .iter()
        .any(|name| bundle_path.join(name).is_file())
    {
        return true;
    }
    let Some(dict) = dictionary else {
        return false;
    };
    if dict
        .get("UILaunchStoryboardName")
        .and_then(plist::Value::as_string)
        .is_some_and(|s| !s.is_empty())
    {
        return true;
    }
    for key in ["UILaunchImages", "UILaunchImages~iphone"] {
        let Some(entries) = dict.get(key).and_then(plist::Value::as_array) else {
            continue;
        };
        for entry in entries {
            let Some(size) = entry
                .as_dictionary()
                .and_then(|d| d.get("UILaunchImageSize"))
                .and_then(plist::Value::as_string)
            else {
                continue;
            };
            if size.contains("568") || size.contains("667") || size.contains("736") {
                return true;
            }
        }
    }
    false
}

/// Read the app's declared interface orientation without touching the game.
pub(crate) fn bundle_orientation(bundle_path: &Path) -> (DeviceOrientation, (u32, u32), i64) {
    let override_size = env_screen_size();
    let mut initial = "UIInterfaceOrientationPortrait".to_string();
    let mut supported = Vec::new();
    let plist_value = plist::Value::from_file(bundle_path.join("Info.plist")).ok();
    let dictionary = plist_value.as_ref().and_then(plist::Value::as_dictionary);
    if let Some(dictionary) = dictionary {
        if let Some(value) = dictionary
            .get("UIInterfaceOrientation")
            .and_then(plist::Value::as_string)
        {
            initial = value.to_string();
        }
        if let Some(values) = dictionary
            .get("UISupportedInterfaceOrientations")
            .and_then(plist::Value::as_array)
        {
            supported = values
                .iter()
                .filter_map(plist::Value::as_string)
                .map(str::to_string)
                .collect();
        }
    }
    let widescreen = bundle_supports_widescreen(bundle_path, dictionary);
    let long_side = if widescreen { 568 } else { 480 };
    let landscape =
        initial.contains("Landscape") || supported.iter().any(|value| value.contains("Landscape"));
    if landscape {
        // iOS orientation constants: 3 = landscape-left, 4 = landscape-right.
        // The app's declared initial interface orientation matters: rendering
        // assumes that orientation, so reporting the wrong side rotates the
        // whole guest scene by 90 degrees even when the window is landscape.
        let interface_orientation = if initial.contains("LandscapeRight") {
            4
        } else if initial.contains("LandscapeLeft") {
            3
        } else if supported
            .iter()
            .any(|value| value.contains("LandscapeRight"))
        {
            4
        } else {
            3
        };
        // Interface orientation rotates opposite to the corresponding device
        // orientation, matching the existing 32-bit bundle logic.
        (
            DeviceOrientation::LandscapeLeft,
            override_size.unwrap_or((long_side, 320)),
            interface_orientation,
        )
    } else {
        (
            DeviceOrientation::Portrait,
            override_size.unwrap_or((320, long_side)),
            1,
        )
    }
}
