/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIImageView`.

use crate::frameworks::core_graphics::cg_image::CGImageRef;
use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::foundation::{NSInteger, NSTimeInterval};
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_super, nil, objc_classes, release, retain,
    todo_objc_setter, ClassExports, NSZonePtr,
};

struct UIImageViewHostObject {
    superclass: super::UIViewHostObject,
    /// `UIImage*`
    image: id,
    /// `UIImage*`
    highlighted_image: id,
    highlighted: bool,
    animation_duration: NSTimeInterval,
    animation_repeat_count: NSInteger,
    animating: bool,
}
impl_HostObject_with_superclass!(UIImageViewHostObject);
impl Default for UIImageViewHostObject {
    fn default() -> Self {
        UIImageViewHostObject {
            // On iOS, UIImageView defaults to userInteractionEnabled = NO so
            // decorative image views don't intercept touches meant for views
            // underneath.
            superclass: super::UIViewHostObject::with_user_interaction_enabled(false),
            image: nil,
            highlighted_image: nil,
            highlighted: false,
            animation_duration: 0.0,
            animation_repeat_count: 0,
            animating: false,
        }
    }
}

fn update_image_contents(env: &mut crate::Environment, this: id) {
    let host = env.objc.borrow::<UIImageViewHostObject>(this);
    let displayed = if host.highlighted && host.highlighted_image != nil {
        host.highlighted_image
    } else {
        host.image
    };
    let layer: id = msg![env; this layer];
    let cg_image: CGImageRef = msg![env; displayed CGImage];
    () = msg![env; layer setContents:cg_image];
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIImageView: UIView

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UIImageViewHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithFrame:(CGRect)frame {
    let this: id = msg_super![env; this initWithFrame:frame];
    // Not sure if UIImageView does this unconditionally, or only for images
    // with alpha channels.
    () = msg![env; this setOpaque:false];
    this
}

- (())dealloc {
    let &UIImageViewHostObject {
        superclass: _,
        image,
        highlighted_image,
        ..
    } = env.objc.borrow(this);
    release(env, image);
    release(env, highlighted_image);
    msg_super![env; this dealloc]
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];

    let key_ns_string = get_static_str(env, "UIImage");
    let image: id = msg![env; coder decodeObjectForKey:key_ns_string];
    () = msg![env; this setImage:image];

    let highlighted_key = get_static_str(env, "UIHighlightedImage");
    let highlighted_image: id = msg![env; coder decodeObjectForKey:highlighted_key];
    () = msg![env; this setHighlightedImage:highlighted_image];

    this
}

- (id)initWithImage:(id)image { // UIImage*
    let size: CGSize = msg![env; image size];
    let frame = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size
    };
    let this = msg_super![env; this initWithFrame:frame];
    () = msg![env; this setImage:image];
    // Not sure if UIImageView does this unconditionally, or only for images
    // with alpha channels.
    () = msg![env; this setOpaque:false];
    this
}

- (id)image {
    env.objc.borrow::<UIImageViewHostObject>(this).image
}

- (())setImage:(id)new_image { // UIImage*
    let host_obj = env.objc.borrow_mut::<UIImageViewHostObject>(this);
    let old_image = std::mem::replace(&mut host_obj.image, new_image);
    retain(env, new_image);
    release(env, old_image);
    update_image_contents(env, this);
}

- (())setAnimationImages:(id)images { // NSArray<UIImage *>*
    todo_objc_setter!(this, images);
    // TODO: Use all images in the array instead of just the first one
    let first_image: id = msg![env; images objectAtIndex:0u32];
    () = msg![env; this setImage:first_image];
}

- (NSTimeInterval)animationDuration {
    env.objc.borrow::<UIImageViewHostObject>(this).animation_duration
}

- (())setAnimationDuration:(NSTimeInterval)duration {
    env.objc.borrow_mut::<UIImageViewHostObject>(this).animation_duration = duration;
    todo_objc_setter!(this, duration);
}

- (NSInteger)animationRepeatCount {
    env.objc.borrow::<UIImageViewHostObject>(this).animation_repeat_count
}

- (())setAnimationRepeatCount:(NSInteger)repeat_count {
    env.objc.borrow_mut::<UIImageViewHostObject>(this).animation_repeat_count = repeat_count;
    todo_objc_setter!(this, repeat_count);
}

- (bool)isHighlighted {
    env.objc.borrow::<UIImageViewHostObject>(this).highlighted
}

- (())setHighlighted:(bool)highlighted {
    eprintln!("PomeHLE::image: setHighlighted this={:x} value={} hl_image={:x} image={:x}", this.to_bits(), highlighted, env.objc.borrow::<UIImageViewHostObject>(this).highlighted_image.to_bits(), env.objc.borrow::<UIImageViewHostObject>(this).image.to_bits());
    env.objc.borrow_mut::<UIImageViewHostObject>(this).highlighted = highlighted;
    update_image_contents(env, this);
}

- (id)highlightedImage {
    env.objc.borrow::<UIImageViewHostObject>(this).highlighted_image
}

- (())setHighlightedImage:(id)new_image {
    let host_obj = env.objc.borrow_mut::<UIImageViewHostObject>(this);
    let old_image = std::mem::replace(&mut host_obj.highlighted_image, new_image);
    retain(env, new_image);
    release(env, old_image);
    update_image_contents(env, this);
}

- (bool)isAnimating {
    env.objc.borrow::<UIImageViewHostObject>(this).animating
}

- (())startAnimating {
    env.objc.borrow_mut::<UIImageViewHostObject>(this).animating = true;
    log!("TODO: [(UIImageView*) {:?} startAnimating]", this);
}

- (())stopAnimating {
    env.objc.borrow_mut::<UIImageViewHostObject>(this).animating = false;
    log!("TODO: [(UIImageView*) {:?} stopAnimating]", this);
}

@end

};

#[cfg(test)]
#[test]
fn ui_image_view_defaults_to_non_interactive() {
    let image_view = UIImageViewHostObject::default();
    assert!(!image_view.superclass.user_interaction_enabled);
}
