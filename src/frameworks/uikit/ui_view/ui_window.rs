/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIWindow`.
//!
//! Useful resources:
//! - [Technical Q&A QA1588: Automatic orientation support for iPhone and iPad apps](https://developer.apple.com/library/archive/qa/qa1588/_index.html)
//! - [Technical Q&A QA1688: Why won't my UIViewController rotate with the device?](https://developer.apple.com/library/archive/qa/qa1688/_index.html)

use super::UIViewHostObject;
use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect};
use crate::frameworks::foundation::{ns_string, NSUInteger};
use crate::frameworks::uikit::ui_application::{
    UIInterfaceOrientationLandscapeLeft, UIInterfaceOrientationLandscapeRight,
    UIInterfaceOrientationPortraitUpsideDown,
};
use crate::frameworks::uikit::ui_device::{
    UIDeviceOrientationLandscapeLeft, UIDeviceOrientationLandscapeRight,
    UIDeviceOrientationPortraitUpsideDown,
};
use crate::objc::{
    id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports, ObjC,
};

#[derive(Default)]
pub struct State {
    /// List of visible windows for internal purposes. Non-retaining!
    ///
    /// This is public because Core Animation also uses it.
    pub windows: Vec<id>,
    /// The most recent window which received `makeKeyAndVisible` message.
    /// Non-retaining!
    pub key_window: Option<id>,
    root_view_controllers: std::collections::HashMap<id, id>,
    window_levels: std::collections::HashMap<id, CGFloat>,
}

/// Index at which a window with `level` should be inserted in the back-to-front
/// `windows` list so it sits above all windows of the same or lower level.
fn front_insert_pos(sorted_levels: &[CGFloat], level: CGFloat) -> usize {
    sorted_levels.partition_point(|&l| l <= level)
}

#[cfg(test)]
mod window_order_tests {
    use super::front_insert_pos;

    #[test]
    fn front_insertion_respects_levels_and_ties() {
        let levels = [0.0, 0.0, 1000.0, 1000.0];
        assert_eq!(front_insert_pos(&levels, -10.0), 0);
        assert_eq!(front_insert_pos(&levels, 0.0), 2);
        assert_eq!(front_insert_pos(&levels, 500.0), 2);
        assert_eq!(front_insert_pos(&levels, 1000.0), 4);
        assert_eq!(front_insert_pos(&levels, 3000.0), 4);
    }
}

fn window_level_of(env: &crate::Environment, window: id) -> CGFloat {
    env.framework_state
        .uikit
        .ui_view
        .ui_window
        .window_levels
        .get(&window)
        .copied()
        .unwrap_or(0.0)
}

/// Move an existing visible (or about-to-be-visible) window to the front of its
/// `windowLevel` band in the back-to-front `windows` list.
fn bring_window_to_front(env: &mut crate::Environment, window: id) {
    let level = window_level_of(env, window);
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    if let Some(pos) = state.windows.iter().position(|&w| w == window) {
        state.windows.remove(pos);
    }
    let levels: Vec<CGFloat> = state
        .windows
        .iter()
        .map(|&w| state.window_levels.get(&w).copied().unwrap_or(0.0))
        .collect();
    let idx = front_insert_pos(&levels, level);
    state.windows.insert(idx, window);
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIWindow: UIView

// TODO: more?

- (id)initWithFrame:(CGRect)frame {
    let this = msg_super![env; this initWithFrame:frame];
    // Undocumented: windows seem to be hidden by default on iOS, unlike views.
    // Super call to bypass the overriden setter on this class, which would post
    // a notification.
    () = msg_super![env; this setHidden:true];

    let list = &mut env.framework_state.uikit.ui_view.ui_window.windows;
    list.push(this);
    log_dbg!(
        "New window: {:?}. New list of all windows: {:?}",
        this,
        list,
    );

    this
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    let this = msg_super![env; this initWithCoder:coder];
    // A main window archived by Interface Builder may use another device's
    // dimensions. Fit it to the emulated screen before mounting its controller.
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    () = msg![env; this setFrame:bounds];
    // Undocumented: windows seem to be hidden by default on iOS, unlike views.
    // Super call to bypass the overriden setter on this class, which would post
    // a notification.
    () = msg_super![env; this setHidden:true];

    let list = &mut env.framework_state.uikit.ui_view.ui_window.windows;
    list.push(this);
    log_dbg!(
        "New window: {:?}. New list of all windows: {:?}",
        this,
        list,
    );

    this
}

- (())dealloc {
    if let Some(controller) = env.framework_state.uikit.ui_view.ui_window.root_view_controllers.remove(&this) {
        release(env, controller);
    }
    if let Some(key_window) = env.framework_state.uikit.ui_view.ui_window.key_window {
        if key_window == this {
            env.framework_state.uikit.ui_view.ui_window.key_window = None;
        }
    }
    {
        let state = &mut env.framework_state.uikit.ui_view.ui_window;
        let idx = state.windows.iter().position(|&w| w == this).unwrap();
        state.windows.remove(idx);
        state.window_levels.remove(&this);
        log_dbg!(
            "Deallocating window {:?}. New list of all windows: {:?}",
            this,
            state.windows
        );
    }
    msg_super![env; this dealloc]
}

- (())setHidden:(bool)is_hidden {
    let was_hidden: bool = msg![env; this isHidden];
    () = msg_super![env; this setHidden:is_hidden];
    if was_hidden && !is_hidden {
        bring_window_to_front(env, this);
        env.framework_state.uikit.ui_view.has_pending_layout = true;
    }

    // TODO: post UIWindowDidBecomeVisibleNotification,
    //            UIWindowDidBecomeHiddenNotification
    log_dbg!("[(UIWindow*){:?} setHidden:{:?}]", this, is_hidden);
}

- (())makeKeyWindow {
    // TODO: post UIWindowDidResignKeyNotification for previous key window
    env.framework_state.uikit.ui_view.ui_window.key_window = Some(this);
    bring_window_to_front(env, this);

    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    let notif_name = ns_string::get_static_str(env, UIWindowDidBecomeKeyNotification);
    () = msg![env; center postNotificationName:notif_name object:this userInfo:nil];
}

- (bool)isKeyWindow {
    env.framework_state.uikit.ui_view.ui_window.key_window == Some(this)
}

- (())makeKeyAndVisible {
    // TODO: We don't currently have send any non-touch events to windows,
    // so there's no meaning in it yet.

    () = msg![env; this makeKeyWindow];

    // TODO: post UIWindowDidBecomeVisibleNotification
    () = msg![env; this setHidden:false];
}

- (CGFloat)windowLevel {
    window_level_of(env, this)
}

- (())setWindowLevel:(CGFloat)level {
    env.framework_state
        .uikit
        .ui_view
        .ui_window
        .window_levels
        .insert(this, level);
    bring_window_to_front(env, this);
    log_dbg!("[(UIWindow*){:?} setWindowLevel:{}]", this, level);
}

- (id)rootViewController {
    env.framework_state.uikit.ui_view.ui_window.root_view_controllers.get(&this).copied().unwrap_or(nil)
}

- (())setRootViewController:(id)controller {
    let old: id = msg![env; this rootViewController];
    if old == controller { return; }
    retain(env, controller);
    if old != nil {
        let view: id = msg![env; old view];
        () = msg![env; view removeFromSuperview];
    }
    env.framework_state.uikit.ui_view.ui_window.root_view_controllers.remove(&this);
    release(env, old);
    if controller != nil {
        env.framework_state.uikit.ui_view.ui_window.root_view_controllers.insert(this, controller);
        let view: id = msg![env; controller view];
        let bounds: CGRect = msg![env; this bounds];
        () = msg![env; view setFrame:bounds];
        () = msg![env; this addSubview:view];
        () = msg![env; this insertSubview:view atIndex:0];
    }
}

// We only model the single main screen
- (id)screen {
    msg_class![env; UIScreen mainScreen]
}
- (())setScreen:(id)screen {
    log_dbg!("[(UIWindow*){:?} setScreen:{:?}]", this, screen);
    if screen != nil {
        let bounds: CGRect = msg![env; screen bounds];
        () = msg![env; this setFrame:bounds];
    }
}

// UIResponder implementation
// From the Apple UIView docs regarding [UIResponder nextResponder]:
// "UIWindow returns the application object."
- (id)nextResponder {
    msg_class![env; UIApplication sharedApplication]
}

- (())addSubview:(id)view {
    log_dbg!("[(UIWindow*){:?} addSubview:{:?}] => ()", this, view);

    if view == nil || env.objc.borrow::<UIViewHostObject>(view).view_controller == nil {
        () = msg_super![env; this addSubview:view];
        if view != nil {
            layout_subview_on_window_attach(env, view, false);
        }
        return;
    }

    // Below we treat a special case of adding view controller's view
    // to a window, in order to generate display related notifications

    if env.objc.borrow::<UIViewHostObject>(this).subviews.contains(&view) {
        // For the case of existing view hidden by another view,
        // we need to delay a below sequence up until obstructions are removed
        log!("TODO: case of existing view hidden by another view for sending view[Will,Did]Appear");
    }

    let vc = env.objc.borrow::<UIViewHostObject>(view).view_controller;
    // A status bar orientation requested while the controller was being
    // constructed can now be checked against the controller's supported
    // orientations before autorotation uses the device orientation.
    crate::frameworks::uikit::ui_application::apply_pending_status_bar_orientation(env, vc);
    () = msg![env; vc viewWillAppear:false];
    () = msg_super![env; this addSubview:view];
    () = msg![env; vc viewDidAppear:false];

    // Support auto-rotation. This is currently only for apps that request a
    // non-portrait interface orientation via Info.plist, as we do not yet
    // support changes of orientation caused by device rotation (TODO).
    // FIXME: It's unclear when and where this auto-rotation is supposed to
    //        happen. It must have something to do with mounting the view
    //        controller to a window, so we do it here. QA1688 (see top of file)
    //        mentions a breaking behaviour change in iOS 6 that makes
    //        auto-rotation rely on rootViewController (a property only found in
    //        iOS 6), so the current implementation is specific to iOS <= 5.
    // FIXME: Are we supposed to notify the view somehow of the rotation?
    // FIXME: What do we do if shouldAutorotateToInterfaceOrientation:
    //        returns false? The status bar has already been rotated…
    // FIXME: The device orientation stored on env.window can come from one of
    //        three places (user/default options, setStatusBarOrientation: etc,
    //        Info.plist UIInterfaceOrientation etc). It's not clear if these
    //        are really equivalent and should all trigger autorotation.
    let mut skip_attach_layout = false;
    if let Some(orientation) = match env.window.as_ref().unwrap().current_rotation() {
        crate::window::DeviceOrientation::PortraitUpsideDown => Some(UIDeviceOrientationPortraitUpsideDown),
        crate::window::DeviceOrientation::LandscapeLeft => Some(UIDeviceOrientationLandscapeLeft),
        crate::window::DeviceOrientation::LandscapeRight => Some(UIDeviceOrientationLandscapeRight),
        // Portrait is the default so we don't do anything here.
        crate::window::DeviceOrientation::Portrait => None,
    } {
        // (UIInterfaceOrientation and UIDeviceOrientation are compatible enums,
        //  here we use whichever is clearer contextually.)
        // iOS 6 replaced shouldAutorotateToInterfaceOrientation: with
        // shouldAutorotate and supportedInterfaceOrientations, and no longer
        // calls the old method. Use the new ones if the app implements them.
        let mut orientation = orientation;
        let mut should = view_controller_supports_orientation(env, vc, orientation);
        log_dbg!("[{:?} shouldAutorotateToInterfaceOrientation:{:?}] => {:?}", vc, orientation, should);
        // If Info.plist listed both landscape orientations (with LandscapeLeft
        // first) but the view controller only accepts the opposite landscape
        // orientation (e.g. LandscapeRight), switch the device orientation to
        // match so autorotation still succeeds instead of leaving the view
        // unrotated and stretched.
        if !should {
            let alt = match orientation {
                UIInterfaceOrientationLandscapeLeft => Some((
                    UIInterfaceOrientationLandscapeRight,
                    crate::window::DeviceOrientation::LandscapeLeft,
                )),
                UIInterfaceOrientationLandscapeRight => Some((
                    UIInterfaceOrientationLandscapeLeft,
                    crate::window::DeviceOrientation::LandscapeRight,
                )),
                _ => None,
            };
            if let Some((alt_interface, alt_device)) = alt {
                if view_controller_supports_orientation(env, vc, alt_interface) {
                    log_dbg!(
                        "[{:?}] rejected orientation {:?}, switching to supported landscape orientation {:?}",
                        vc,
                        orientation,
                        alt_interface
                    );
                    env.on_parent_stack_in_coroutine(|window, _| {
                        window.rotate_device(alt_device);
                    });
                    orientation = alt_interface;
                    should = true;
                }
            }
        }
        let is_ios7_or_later = env.options.effective_ios_version.is_at_least(7, 0);
        let is_ios8_or_later = env.options.effective_ios_version.is_at_least(8, 0);
        let view_layer: id = msg![env; view layer];
        let is_landscape = matches!(
            orientation,
            UIInterfaceOrientationLandscapeLeft | UIInterfaceOrientationLandscapeRight
        );
        let has_portrait_eagl_renderbuffer = env
            .framework_state
            .opengles
            .drawable_renderbuffer_sizes
            .get(&view_layer)
            .is_some_and(|&(w, h)| w > 0 && w < h);
        // Some iOS 6 EAGL views allocate a portrait buffer before the
        // controller attaches (root or modal). Give views with their own
        // layout implementation a chance to resize that buffer once the
        // landscape frame is set.
        let can_relayout_portrait_eagl = should
            && is_landscape
            && has_portrait_eagl_renderbuffer
            && env.options.effective_ios_version.is_at_least(6, 0)
            && !is_ios7_or_later
            && {
                let view_class = ObjC::read_isa(view, &env.mem);
                let base_class = env.objc.get_known_class("UIView", &mut env.mem);
                let layout = env.objc.lookup_selector("layoutSubviews").unwrap();
                env.objc.class_overrides_method_of_superclass(view_class, layout, base_class)
            };
        let skip_legacy_portrait_eagl = should_skip_legacy_portrait_eagl_autorotation(
            &env.options.effective_ios_version,
            is_landscape,
            has_portrait_eagl_renderbuffer,
            can_relayout_portrait_eagl,
        );
        if should && is_ios8_or_later {
            // On iOS 8.0+, UIScreen.bounds and UIWindow are already in the
            // interface orientation (e.g. 568×320 in landscape); the root view
            // keeps an identity transform and fills the window bounds directly.
            let screen: id = msg_class![env; UIScreen mainScreen];
            let screen_bounds: CGRect = msg![env; screen bounds];
            let window_frame: CGRect = msg![env; this frame];
            if (window_frame.size.width - screen_bounds.size.width).abs() > 0.01
                || (window_frame.size.height - screen_bounds.size.height).abs() > 0.01
            {
                () = msg![env; this setFrame:screen_bounds];
            }
            let target_frame: CGRect = msg![env; this bounds];
            () = msg![env; view setFrame:target_frame];
        } else if should && skip_legacy_portrait_eagl {
            skip_attach_layout = true;
            log!(
                "Skipping landscape autorotation for view {:?} under effective iOS {} (layer {:?} already allocated a portrait EAGL renderbuffer).",
                view,
                env.options.effective_ios_version.version_string,
                view_layer,
            );
        } else if should {
            log_dbg!("App requested autorotation; applying orientation transform to view {:?}.", view);
            let transform = match orientation {
                UIInterfaceOrientationPortraitUpsideDown => CGAffineTransform::make_rotation(-std::f32::consts::PI),
                UIInterfaceOrientationLandscapeLeft => CGAffineTransform::make_rotation(-std::f32::consts::FRAC_PI_2),
                UIInterfaceOrientationLandscapeRight => CGAffineTransform::make_rotation(std::f32::consts::FRAC_PI_2),
                _ => unimplemented!(),
            };

            let window_frame: CGRect = msg![env; this frame];
            log_dbg!("Window frame: {window_frame:?}");
            let view_frame: CGRect = msg![env; view frame];
            log_dbg!("Old view frame: {view_frame:?}");

            () = msg![env; view setTransform:transform];

            // Re-apply the view's old frame to compensate for the rotation
            // effectively offseting its center position and changing the size.
            // FIXME: I have no idea if this is how this should be solved, but
            //        it works for DMC4 Refrain at least.

            let view_frame: CGRect = msg![env; view frame];
            log_dbg!("Old view frame after transform: {view_frame:?}");

            () = msg![env; view setFrame:window_frame];

            let view_frame: CGRect = msg![env; view frame];
            log_dbg!("New view frame after re-applying old view frame: {view_frame:?}");
        }
    }
    layout_subview_on_window_attach(env, view, skip_attach_layout);
}

- (CGPoint)convertPoint:(CGPoint)point
             fromWindow:(id)other { // UIWindow*
    let this_layer: id = msg![env; this layer];
    // Resolves to nil if other is nil.
    let other_layer: id = msg![env; other layer];
    msg![env; this_layer convertPoint:point fromLayer:other_layer]
}
- (CGPoint)convertPoint:(CGPoint)point
               toWindow:(id)other { // UIWindow*
    let this_layer: id = msg![env; this layer];
    // Resolves to nil if other is nil.
    let other_layer: id = msg![env; other layer];
    msg![env; this_layer convertPoint:point toLayer:other_layer]
}

@end

};

/// Window life-cycle notifications
/// TODO: more notifications
const UIWindowDidBecomeKeyNotification: &str = "UIWindowDidBecomeKeyNotification";
/// Keyboard notifications
/// TODO: more keyboard notifications
pub const UIKeyboardWillShowNotification: &str = "UIKeyboardWillShowNotification";
pub const UIKeyboardDidShowNotification: &str = "UIKeyboardDidShowNotification";
pub const UIKeyboardWillHideNotification: &str = "UIKeyboardWillHideNotification";
pub const UIKeyboardDidHideNotification: &str = "UIKeyboardDidHideNotification";
#[allow(dead_code)]
pub const UIKeyboardBoundsUserInfoKey: &str = "UIKeyboardBoundsUserInfoKey";

pub const CONSTANTS: ConstantExports = &[(
    "_UIWindowDidBecomeKeyNotification",
    HostConstant::NSString(UIWindowDidBecomeKeyNotification),
)];

/// Ask a view controller whether it accepts an interface orientation, using
/// the iOS 6+ autorotation API when the controller overrides it and the legacy
/// pre-iOS 6 method otherwise.
pub(crate) fn view_controller_supports_orientation(
    env: &mut crate::Environment,
    vc: id,
    orientation: crate::frameworks::uikit::ui_application::UIInterfaceOrientation,
) -> bool {
    if env
        .objc
        .object_has_method_named(&env.mem, vc, "supportedInterfaceOrientations")
    {
        let should_autorotate: bool =
            if env
                .objc
                .object_has_method_named(&env.mem, vc, "shouldAutorotate")
            {
                msg![env; vc shouldAutorotate]
            } else {
                true
            };
        let mask: NSUInteger = msg![env; vc supportedInterfaceOrientations];
        should_autorotate && (mask & (1 << orientation)) != 0
    } else {
        msg![env; vc shouldAutorotateToInterfaceOrientation:orientation]
    }
}

/// Return the root view controller of the key window, or of the most recent
/// window that has one (a main window may receive its root view controller
/// before it is made key).
pub(crate) fn active_root_view_controller(env: &crate::Environment) -> Option<id> {
    let state = &env.framework_state.uikit.ui_view.ui_window;
    if let Some(window) = state.key_window {
        if let Some(&vc) = state.root_view_controllers.get(&window) {
            return Some(vc);
        }
    }
    if let Some(vc) = state
        .windows
        .iter()
        .rev()
        .find_map(|window| state.root_view_controllers.get(window).copied())
    {
        return Some(vc);
    }
    // Pre-iOS 6 apps often add the controller's view directly with
    // `-[UIWindow addSubview:]` instead of using `rootViewController`.
    let subviews: Vec<id> = state
        .windows
        .iter()
        .rev()
        .flat_map(|&window| {
            env.objc
                .borrow::<UIViewHostObject>(window)
                .subviews
                .iter()
                .rev()
                .copied()
        })
        .collect();
    subviews.into_iter().find_map(|view| {
        let vc = env.objc.borrow::<UIViewHostObject>(view).view_controller;
        (vc != nil).then_some(vc)
    })
}

/// Keep an already allocated portrait EAGL surface on pre-iOS-7 profiles
/// unless its view can relayout after rotating.
fn should_skip_legacy_portrait_eagl_autorotation(
    effective: &crate::ios_version::EffectiveIosVersion,
    is_landscape: bool,
    has_portrait_eagl_renderbuffer: bool,
    can_relayout: bool,
) -> bool {
    !effective.is_at_least(7, 0) && is_landscape && has_portrait_eagl_renderbuffer && !can_relayout
}

fn should_layout_on_window_attach(
    bounds: CGRect,
    skip_legacy_portrait_eagl: bool,
    defer_attach_layout: bool,
) -> bool {
    !defer_attach_layout
        && !skip_legacy_portrait_eagl
        && bounds.size.width > 0.0
        && bounds.size.height > 0.0
}

/// Flushes a view's pending layout pass when it is attached to a `UIWindow`
/// with non-empty bounds. Views such as `EAGLView` allocate their backing
/// renderbuffer inside `layoutSubviews` and immediately query renderbuffer
/// dimensions right after `[window addSubview:view]`.
fn layout_subview_on_window_attach(
    env: &mut crate::Environment,
    view: id,
    skip_legacy_portrait_eagl: bool,
) {
    let defer = env.framework_state.uikit.ui_view.defer_attach_layout_depth > 0;
    let bounds: CGRect = msg![env; view bounds];
    if should_layout_on_window_attach(bounds, skip_legacy_portrait_eagl, defer) {
        () = msg![env; view layoutIfNeeded];
    } else if defer {
        env.framework_state.uikit.ui_view.has_pending_layout = true;
    }
}

#[cfg(test)]
mod autorotation_version_boundary_tests {
    use super::{should_layout_on_window_attach, should_skip_legacy_portrait_eagl_autorotation};
    use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
    use crate::ios_version::{EffectiveIosVersion, IosVersion};

    #[test]
    fn window_attach_layouts_only_non_empty_unblocked_views() {
        let non_empty = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: 480.0,
                height: 320.0,
            },
        };
        let zero = CGRect::default();
        assert!(should_layout_on_window_attach(non_empty, false, false));
        assert!(!should_layout_on_window_attach(non_empty, true, false));
        assert!(!should_layout_on_window_attach(non_empty, false, true));
        assert!(!should_layout_on_window_attach(zero, false, false));
    }

    #[test]
    fn ios_6x_vs_70_autorotation_boundary() {
        let ios6 = EffectiveIosVersion::from_version(
            IosVersion::new(6, 1, 3),
            "6.1.3".to_string(),
            "test".to_string(),
        );
        let ios7 = EffectiveIosVersion::from_version(
            IosVersion::new(7, 0, 0),
            "7.0".to_string(),
            "test".to_string(),
        );
        let ios712 = EffectiveIosVersion::from_version(
            IosVersion::new(7, 1, 2),
            "7.1.2".to_string(),
            "test".to_string(),
        );

        // Keep the fallback for an iOS 6 view without custom layout.
        assert!(should_skip_legacy_portrait_eagl_autorotation(
            &ios6, true, true, false
        ));
        assert!(!should_skip_legacy_portrait_eagl_autorotation(
            &ios6, false, true, false
        ));
        assert!(!should_skip_legacy_portrait_eagl_autorotation(
            &ios6, true, false, false
        ));

        // An iOS 6 EAGL view with custom layout can rebuild its backing buffer.
        assert!(!should_skip_legacy_portrait_eagl_autorotation(
            &ios6, true, true, true
        ));

        // iOS 7.0+ always takes the normal iOS 7+ autorotation path.
        assert!(!should_skip_legacy_portrait_eagl_autorotation(
            &ios7, true, true, false
        ));
        assert!(!should_skip_legacy_portrait_eagl_autorotation(
            &ios712, true, true, false
        ));
    }
}
