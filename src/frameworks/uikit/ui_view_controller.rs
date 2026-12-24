/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIViewController`.
//!
//! Resources:
//! - [View Controller Programming Guide for iOS (Legacy)](https://developer.apple.com/library/archive/documentation/WindowsViews/Conceptual/ViewControllerPGforiOSLegacy/BasicViewControllers/BasicViewControllers.html)

use crate::abi::CallFromHost;
use crate::frameworks::core_graphics::{CGRect, CGSize};
use crate::frameworks::foundation::ns_objc_runtime::NSStringFromClass;
use crate::frameworks::foundation::ns_string::{from_rust_string, get_static_str, to_rust_string};
use crate::frameworks::foundation::NSInteger;
use crate::frameworks::uikit::ui_application::{
    UIInterfaceOrientation, UIInterfaceOrientationPortrait,
};
use crate::frameworks::uikit::ui_view::set_view_controller;
use crate::objc::msg_super;
use crate::objc::{
    id, msg, msg_class, nil, objc_classes, release, retain, todo_objc_setter, Class, ClassExports,
    HostObject, NSZonePtr,
};
use crate::Environment;

pub mod ui_navigation_controller;

#[derive(Default)]
pub struct UIViewControllerHostObject {
    /// The `UIStoryboard` this came from, retained, or nil.
    pub(crate) storyboard: id,
    /// Bundle-relative directory of the storyboardc whose view nib `-loadView`
    /// uses, or empty.
    pub(crate) storyboard_view_nib_dir: String,
    /// The root view.
    /// `UIView*`
    pub(crate) view: id,
    /// Nib name to be used at the load
    /// of the root view, may be nil.
    /// `NSString*`
    nib_name: id,
    /// Bundle to be used for load
    /// of the nib by name, may be nil.
    /// `NSBundle*`
    bundle: id,
    /// Created on first use.
    /// `UINavigationItem*`
    navigation_item: id,
    /// Weak reference to enclosing `UINavigationController*`
    pub(super) navigation_controller: id,
    presented: id, // retained
    presenter: id, // weak
    preferred_content_size: CGSize,
    popover_content_size: CGSize,
}

/// Screen application frame adjusted for the current interface orientation.
pub(super) fn oriented_application_frame(env: &mut Environment) -> CGRect {
    let screen: id = msg_class![env; UIScreen mainScreen];
    let mut frame: CGRect = msg![env; screen applicationFrame];
    let app: id = msg_class![env; UIApplication sharedApplication];
    let orient: NSInteger = msg![env; app statusBarOrientation];
    // UIInterfaceOrientationLandscapeLeft (4) / LandscapeRight (3)
    if (orient == 3 || orient == 4) && frame.size.height > frame.size.width {
        let w = frame.size.width;
        let h = frame.size.height;
        frame.size.width = h;
        frame.size.height = w;
    }
    frame
}

/// Establish a decoded root view's runtime size before awakeFromNib.
pub(super) fn size_nib_view(env: &mut Environment, controller: id) {
    let view = env
        .objc
        .borrow::<UIViewControllerHostObject>(controller)
        .view;
    if view != nil {
        let frame = oriented_application_frame(env);
        let _: () = msg![env; view setFrame:frame];
    }
}
impl HostObject for UIViewControllerHostObject {}

type UIModalTransitionStyle = NSInteger;

/// Set the `UIStoryboard*` back-pointer on the view controller. The
/// storyboard is retained so the view controller can be returned without
/// the user having to keep a reference to it themselves.
pub(crate) fn set_storyboard(env: &mut Environment, vc: id, storyboard: id) {
    if storyboard != nil {
        retain(env, storyboard);
    }
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(vc);
    let old = host.storyboard;
    host.storyboard = storyboard;
    if old != nil {
        release(env, old);
    }
}

/// Attach the storyboardc directory (bundle-relative) that should be
/// consulted when the view controller's `-loadView` looks up its view
/// nib. Promoted from a `UIStoryboardPlaceholder` that was set as the
/// view via the scene nib's outlet connection.
pub(crate) fn promote_storyboard_placeholder(
    env: &mut Environment,
    vc: id,
    storyboardc_relative_dir: &str,
) {
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(vc);
    if host.storyboard_view_nib_dir.is_empty() {
        host.storyboard_view_nib_dir = storyboardc_relative_dir.to_string();
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIViewController: UIResponder

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UIViewControllerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())attemptRotationToDeviceOrientation {
    log!("TODO: +[UIViewController attemptRotationToDeviceOrientation] (ignored)");
}

// TODO: this should be a designated initializer
- (id)initWithNibName:(id)nib_name // NSString *
               bundle:(id)bundle { // NSBundle *
    retain(env, nib_name);
    retain(env, bundle);

    log_dbg!("[(UIViewController*){:?} initWithNibName:{:?} bundle:{:?}]", this, nib_name, bundle);

    env.objc.borrow_mut::<UIViewControllerHostObject>(this).nib_name = nib_name;
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).bundle = bundle;

    this
}

- (id)initWithCoder:(id)coder {
    let key_ns_string = get_static_str(env, "UIView");
    let view: id = msg![env; coder decodeObjectForKey:key_ns_string];

    // A view controller archived in a nib records the name of its own view
    // nib under `UINibName`; without this, `-loadView` falls back to a plain
    // UIView and the app's custom view/unarchiving hooks never run.
    let key_nib_name = get_static_str(env, "UINibName");
    let nib_name: id = msg![env; coder decodeObjectForKey:key_nib_name];
    if nib_name != nil {
        retain(env, nib_name);
        env.objc
            .borrow_mut::<UIViewControllerHostObject>(this)
            .nib_name = nib_name;
    }

    () = msg![env; this setView:view];

    if view != nil {
        let screen: id = msg_class![env; UIScreen mainScreen];
        let frame: CGRect = msg![env; screen applicationFrame];
        () = msg![env; view setFrame:frame];
    }

    this
}

- (())dealloc {
    let &UIViewControllerHostObject { view, nib_name, bundle, navigation_item, storyboard, presented, .. } = env.objc.borrow(this);

    if view != nil {
        set_view_controller(env, view, nil);
    }
    release(env, view);
    release(env, nib_name);
    release(env, bundle);
    release(env, navigation_item);
    if presented != nil {
        env.objc.borrow_mut::<UIViewControllerHostObject>(presented).presenter = nil;
        let modal = env.objc.borrow::<UIViewControllerHostObject>(presented).view;
        () = msg![env; modal removeFromSuperview];
        release(env, presented);
    }
    if storyboard != nil {
        release(env, storyboard);
    }

    env.objc.dealloc_object(this, &mut env.mem);
}

- (())loadView {
    let bundle: id = env.objc.borrow::<UIViewControllerHostObject>(this).bundle;
    let bundle: id = if bundle == nil {
        msg_class![env; NSBundle mainBundle]
    } else {
        bundle
    };

    let nib_name: id = get_nib_name(env, this, bundle);
    if nib_name != nil {
        // If we do have nib name, try to load it!
        log_dbg!(
            "Load {:?} view controller's view by nib, using name {}", this, to_rust_string(env, nib_name)
        );

        let nib: id = msg_class![env; UINib nibWithNibName:nib_name bundle:bundle];
        release(env, nib_name);

        // The NIB's File's Owner will be substituted by `this`,
        // implicitly loading the view as well
        let _: id = msg![env; nib instantiateWithOwner:this options:nil];

        let view = env.objc.borrow::<UIViewControllerHostObject>(this).view;
        // Having nil view at this point probably mean that
        // out nib's parsing is wrong.
        // Also we assume here the case of a "detached nib file"
        // TODO: support "integrated nib file"
        assert!(view != nil);

        // The archived frame is the size used in Interface Builder, which can
        // differ from this device. Establish the runtime frame before
        // viewDidLoad lets the app size its renderer.
        let frame = oriented_application_frame(env);
        () = msg![env; view setFrame:frame];

        return;
    };

    // As a last resort, use plain UIVIew for the root view
    let class: Class = msg![env; this class];
    log!("Unable to load {:?} {} view controller's view by nib, using plain UIView", this, env.objc.get_class_name(class).to_string());
    let view: id = msg_class![env; UIView alloc];
    // Docs are saying that "an empty UIView" is created,
    // but testing reveals that frame matches the screen one
    // (at least on the simulator)
    let app_frame = oriented_application_frame(env);
    let view: id = msg![env; view initWithFrame:app_frame];
    () = msg![env; this setView:view];
}

- (())setView:(id)new_view { // UIView*
    let host_obj = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
    let old_view = std::mem::replace(&mut host_obj.view, new_view);
    if old_view != nil {
        set_view_controller(env, old_view, nil);
    }
    if new_view != nil {
        set_view_controller(env, new_view, this);
    }
    retain(env, new_view);
    release(env, old_view);
}
- (NSInteger)interfaceOrientation {
    let app: id = msg_class![env; UIApplication sharedApplication];
    msg![env; app statusBarOrientation]
}

- (id)view {
    let view = env.objc.borrow_mut::<UIViewControllerHostObject>(this).view;
    if view == nil {
        () = msg![env; this loadView];
        let view = env.objc.borrow_mut::<UIViewControllerHostObject>(this).view;
        () = msg![env; this viewDidLoad];
        view
    } else {
        view
    }
}

// Usually overridden by the application
- (())viewDidLoad {
    log_dbg!("[(UIViewController*){:?} viewDidLoad]", this);
}
- (())viewWillAppear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewWillAppear:{}]", this, animated);
}
- (())viewDidAppear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewDidAppear:{}]", this, animated);
}
- (())viewWillDisappear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewWillDisappear:{}]", this, animated);
}
- (())viewDidDisappear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewDidDisappear:{}]", this, animated);
}

- (())setTitle:(id)title { // NSString *
    let nav_item: id = msg![env; this navigationItem];
    if nav_item != nil {
        () = msg![env; nav_item setTitle:title];
    }
}
- (())setEditing:(bool)editing {
    todo_objc_setter!(this, editing);
}
- (())setWantsFullScreenLayout:(bool)wants {
    todo_objc_setter!(this, wants);
}
- (())setHidesBottomBarWhenPushed:(bool)hides {
    todo_objc_setter!(this, hides);
}
- (())setModalTransitionStyle:(UIModalTransitionStyle)style {
    todo_objc_setter!(this, style);
}

- (CGSize)preferredContentSize {
    env.objc.borrow::<UIViewControllerHostObject>(this).preferred_content_size
}
- (())setPreferredContentSize:(CGSize)size {
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
    host.preferred_content_size = size;
    host.popover_content_size = size;
}
- (CGSize)contentSizeForViewInPopover {
    env.objc.borrow::<UIViewControllerHostObject>(this).popover_content_size
}
- (())setContentSizeForViewInPopover:(CGSize)size {
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
    host.popover_content_size = size;
    host.preferred_content_size = size;
}

- (())presentModalViewController:(id)controller animated:(bool)animated {
    eprintln!(
        "PomeHLE::vc: present this={:x} {} controller={:x} {:?}",
        this.to_bits(),
        env.objc.try_get_class_name(crate::objc::ObjC::read_isa(this, &env.mem)).unwrap_or("?"),
        controller.to_bits(),
        env.objc.try_get_class_name(crate::objc::ObjC::read_isa(controller, &env.mem))
    );
    if controller == nil || this == controller
        || env.objc.borrow::<UIViewControllerHostObject>(this).presented != nil
        || env.objc.borrow::<UIViewControllerHostObject>(controller).presenter != nil {
        return;
    }
    let mut ancestor = this;
    while ancestor != nil {
        if ancestor == controller { return; }
        ancestor = env.objc.borrow::<UIViewControllerHostObject>(ancestor).presenter;
    }
    let source: id = msg![env; this view];
    let mut window: id = msg![env; source window];
    if window == nil {
        let app: id = msg_class![env; UIApplication sharedApplication];
        window = msg![env; app keyWindow];
    }
    if window == nil { return; }

    // Synchronous full-screen presentation. Bind before appearance callbacks
    // because the presented controller can dismiss itself in viewDidAppear:.
    retain(env, controller);
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).presented = controller;
    env.objc.borrow_mut::<UIViewControllerHostObject>(controller).presenter = this;
    let view: id = msg![env; controller view];
    () = msg![env; this viewWillDisappear:animated];
    // UIWindow.addSubview sends appearance callbacks and applies autorotation
    // when mounting.
    if env.objc.borrow::<UIViewControllerHostObject>(this).presented != controller { return; }
    () = msg![env; window addSubview:view];
    if env.objc.borrow::<UIViewControllerHostObject>(this).presented != controller {
        return;
    }
    let bounds: CGRect = msg![env; window bounds];
    let frame_after: CGRect = msg![env; view frame];
    if (frame_after.size.width - bounds.size.width).abs() > 0.5
        || (frame_after.size.height - bounds.size.height).abs() > 0.5
    {
        () = msg![env; view setFrame:bounds];
    }
    () = msg![env; view layoutSubviews];
    let superview_after: id = msg![env; view superview];
    let hidden_after: bool = msg![env; view isHidden];
    let frame_after: CGRect = msg![env; view frame];
    let bounds_after: CGRect = msg![env; view bounds];
    eprintln!(
        "PomeHLE::vc: present after-add view={:x} superview={:x} window={:x} hidden={} frame={:?} bounds={:?}",
        view.to_bits(), superview_after.to_bits(), window.to_bits(), hidden_after, frame_after, bounds_after
    );
    () = msg![env; this viewDidDisappear:animated];
}
- (())presentViewController:(id)controller
                   animated:(bool)animated
                 completion:(id)completion { // block
    () = msg![env; this presentModalViewController:controller animated:animated];
    if completion != nil {
        let invoke = crate::libc::dispatch::block_invoke_function(env, completion.cast_const().cast());
        let () = invoke.call_from_host(env, (completion,));
    }
}
- (())dismissViewControllerAnimated:(bool)animated
                         completion:(id)completion { // block
    () = msg![env; this dismissModalViewControllerAnimated:animated];
    if completion != nil {
        let invoke = crate::libc::dispatch::block_invoke_function(env, completion.cast_const().cast());
        let () = invoke.call_from_host(env, (completion,));
    }
}
- (id)presentedViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).presented
}
- (id)presentingViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).presenter
}
- (id)modalViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).presented
}
- (id)navigationItem {
    let item = env.objc.borrow::<UIViewControllerHostObject>(this).navigation_item;
    if item != nil {
        return item;
    }
    let item: id = msg_class![env; UINavigationItem alloc];
    let item: id = msg![env; item init];
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).navigation_item = item;
    item
}

- (id)navigationController {
    env.objc.borrow::<UIViewControllerHostObject>(this).navigation_controller
}
- (id)parentViewController {
    let host = env.objc.borrow::<UIViewControllerHostObject>(this);
    if host.navigation_controller != nil {
        host.navigation_controller
    } else {
        host.presenter
    }
}
- (bool)isMovingFromParentViewController {
    false
}

- (())dismissModalViewControllerAnimated:(bool)animated {
    let (presented, presenter, nav) = {
        let host = env.objc.borrow::<UIViewControllerHostObject>(this);
        (host.presented, host.presenter, host.navigation_controller)
    };
    let presenter = if presented != nil {
        this
    } else if presenter != nil {
        presenter
    } else if nav != nil {
        let nav_host = env.objc.borrow::<UIViewControllerHostObject>(nav);
        if nav_host.presented != nil {
            nav
        } else {
            nav_host.presenter
        }
    } else {
        nil
    };
    if presenter == nil { return; }
    let modal = std::mem::replace(&mut env.objc.borrow_mut::<UIViewControllerHostObject>(presenter).presented, nil);
    if modal == nil { return; }
    env.objc.borrow_mut::<UIViewControllerHostObject>(modal).presenter = nil;
    let view = env.objc.borrow::<UIViewControllerHostObject>(modal).view;
    () = msg![env; modal viewWillDisappear:animated];
    () = msg![env; presenter viewWillAppear:animated];
    () = msg![env; view removeFromSuperview];
    () = msg![env; modal viewDidDisappear:animated];
    () = msg![env; presenter viewDidAppear:animated];
    crate::objc::autorelease(env, modal);
}
- (())dismissMoviePlayerViewControllerAnimated {
    () = msg![env; this dismissModalViewControllerAnimated:true];
}
- (())presentMoviePlayerViewControllerAnimated:(id)movie_player_view_controller {
    log!("TODO: [(UIViewController*){:?} presentMoviePlayerViewControllerAnimated:{:?}]", this, movie_player_view_controller);

    if movie_player_view_controller == nil {
        return;
    }

    () = msg![env; this presentModalViewController:movie_player_view_controller animated:true];

    // The presented controller is expected to be an
    // `MPMoviePlayerViewController`, so start playback when it was configured
    // to autoplay.
    let player: id = msg![env; movie_player_view_controller moviePlayer];
    if player != nil {
        let should_autoplay: bool = msg![env; player shouldAutoplay];
        if should_autoplay {
            () = msg![env; player play];
        }
    }
}

- (bool)shouldAutorotateToInterfaceOrientation:(UIInterfaceOrientation)interface_orientation {
    interface_orientation == UIInterfaceOrientationPortrait
}

// UIResponder implementation
// From the Apple UIView docs regarding [UIResponder nextResponder]:
// "UIViewController similarly implements the method
// and returns its view’s superview."
// https://developer.apple.com/documentation/uikit/uiresponder/next?language=objc
- (id)nextResponder {
    let view = msg![env; this view];
    let next_responder = msg![env; view superview];
    log_dbg!("[(UIView*){:?} nextResponder] => {:?}", this, next_responder);
    next_responder
}

@end

@implementation BarcodeReaderViewController: UIViewController

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    log!("[HACK] BarcodeReaderViewController auto-closing!");

    () = msg![env; this dismissModalViewControllerAnimated:false];
    let view: id = msg![env; this view];
    if view != nil {
        () = msg![env; view removeFromSuperview];
    }
}

@end

@implementation VideoViewController: UIViewController

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    log!("[HACK] VideoViewController auto-closing!");

    () = msg![env; this dismissModalViewControllerAnimated:false];
    let view: id = msg![env; this view];
    if view != nil {
        () = msg![env; view removeFromSuperview];
    }
}

@end

};

/// A helper function to resolve suitable NIB name for a `view_controller`
/// in the `bundle`. Returns nil if fails.
///
/// Note: It's a responsibility of a caller to release the returned name
/// if not-nil!
fn get_nib_name(env: &mut Environment, view_controller: id, bundle: id) -> id {
    let provider_nib_name: id = env
        .objc
        .borrow::<UIViewControllerHostObject>(view_controller)
        .nib_name;
    if provider_nib_name != nil {
        // TODO: it's not clear how to handle situation when
        // provided nib name do not exist in the bundle.
        // It probably means that our bundle resource loading
        // is faulty, to check
        assert!(check_nib_exists(env, bundle, provider_nib_name));

        retain(env, provider_nib_name);
        return provider_nib_name;
    };

    let class: Class = msg![env; view_controller class];
    let class_name: id = NSStringFromClass(env, class);
    let class_name_str = to_rust_string(env, class_name);

    if let Some(name) = class_name_str.strip_suffix("Controller") {
        let ns_name: id = from_rust_string(env, name.to_string());
        if check_nib_exists(env, bundle, ns_name) {
            release(env, class_name);
            return ns_name;
        }
    }

    if check_nib_exists(env, bundle, class_name) {
        class_name
    } else {
        release(env, class_name);
        nil
    }
}

/// A helper function to check if `nib_name` NIB actually
/// existing in the `bundle`
fn check_nib_exists(env: &mut Environment, bundle: id, nib_name: id) -> bool {
    let type_: id = get_static_str(env, "nib");
    let res: id = msg![env; bundle pathForResource:nib_name ofType:type_];
    res != nil
}
