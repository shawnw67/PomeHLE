/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UILabel`.

use crate::frameworks::core_graphics::cg_context::CGContextSetRGBFillColor;
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::foundation::NSInteger;
use crate::frameworks::uikit::ui_color;
use crate::frameworks::uikit::ui_font::{
    UILineBreakMode, UILineBreakModeTailTruncation, UITextAlignment, UITextAlignmentCenter,
    UITextAlignmentLeft, UITextAlignmentRight,
};
use crate::frameworks::uikit::ui_graphics::UIGraphicsGetCurrentContext;
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes, release,
    retain, todo_objc_setter, ClassExports, NSZonePtr,
};

type UIBaselineAdjustment = NSInteger;

pub struct UILabelHostObject {
    superclass: super::UIViewHostObject,
    /// `NSString*`
    text: id,
    /// `UIFont*`
    font: id,
    /// `UIColor*`
    text_color: id,
    /// `UIColor*`
    highlighted_text_color: id,
    /// `UIColor*`
    shadow_color: id,
    shadow_offset: CGSize,
    highlighted: bool,
    text_alignment: UITextAlignment,
    line_break_mode: UILineBreakMode,
    number_of_lines: NSInteger,
}
impl_HostObject_with_superclass!(UILabelHostObject);
impl Default for UILabelHostObject {
    fn default() -> Self {
        UILabelHostObject {
            // On iOS, UILabel defaults to userInteractionEnabled = NO so labels
            // placed over buttons or OpenGL views don't intercept touches.
            superclass: super::UIViewHostObject::with_user_interaction_enabled(false),
            text: nil,
            font: nil,
            text_color: nil,
            highlighted_text_color: nil,
            shadow_color: nil,
            // Apple UILabel default shadowOffset is (0, -1).
            shadow_offset: CGSize {
                width: 0.0,
                height: -1.0,
            },
            highlighted: false,
            text_alignment: UITextAlignmentLeft,
            line_break_mode: UILineBreakModeTailTruncation,
            number_of_lines: 1,
        }
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UILabel: UIView

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UILabelHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];

    // TODO: Decode other property values from the coder
    () = msg![env; this setFont:nil];

    let key_ns_string = get_static_str(env, "UIText");
    let text: id = msg![env; coder decodeObjectForKey:key_ns_string];
    () = msg![env; this setText:text];

    let key_ns_string = get_static_str(env, "UITextColor");
    let text_color: id = msg![env; coder decodeObjectForKey:key_ns_string];
    () = msg![env; this setTextColor:text_color];

    let key_ns_string = get_static_str(env, "UIBackgroundColor");
    let bg_color: id = msg![env; coder decodeObjectForKey:key_ns_string];
    let bg_color = if bg_color == nil {
        // Setting nil to the background color will fall back
        // to a white color, but testing with BoD screens,
        // it seems to use the transparent one
        msg_class![env; UIColor clearColor]
    } else {
        bg_color
    };
    () = msg![env; this setBackgroundColor:bg_color];

    // Built-in views don't have user-controlled opaqueness.
    () = msg_super![env; this setOpaque:false];
    let layer: id = msg![env; this layer];
    () = msg![env; layer setNeedsDisplayOnBoundsChange:true];
    this
}

- (id)initWithFrame:(CGRect)frame {
    let this: id = msg_super![env; this initWithFrame:frame];
    // These aren't redundant, the setters fetch the real defaults.
    () = msg![env; this setFont:nil];
    () = msg![env; this setTextColor:nil];
    if crate::frameworks::foundation::ns_run_loop::creating_bioshock_movie_subtitle(env) {
        // The iOS port leaves this label's background unset. Preserve the
        // video underneath it and use a Retina backing store for the text.
        let clear: id = msg_class![env; UIColor clearColor];
        () = msg![env; this setBackgroundColor:clear];
        () = msg![env; this setContentScaleFactor:(2.0 as CGFloat)];
    } else {
        () = msg![env; this setBackgroundColor:nil];
    }
    // Built-in views don't have user-controlled opaqueness.
    () = msg_super![env; this setOpaque:false];
    let layer: id = msg![env; this layer];
    () = msg![env; layer setNeedsDisplayOnBoundsChange:true];
    this
}

- (())dealloc {
    let &UILabelHostObject {
        superclass: _,
        text,
        font,
        text_color,
        highlighted_text_color,
        shadow_color,
        shadow_offset: _,
        highlighted: _,
        text_alignment: _,
        line_break_mode: _,
        number_of_lines: _,
    } = env.objc.borrow(this);
    release(env, text);
    release(env, font);
    release(env, text_color);
    release(env, highlighted_text_color);
    release(env, shadow_color);
    msg_super![env; this dealloc]
}

// TODO: initWithCoder:

- (id)text {
    env.objc.borrow::<UILabelHostObject>(this).text
}
- (())setText:(id)new_text { // NSString*
    let new_text: id = msg![env; new_text copy];
    let old_text = std::mem::replace(
        &mut env.objc.borrow_mut::<UILabelHostObject>(this).text,
        new_text
    );
    release(env, old_text);

    () = msg![env; this setNeedsDisplay];
}

- (id)font {
    env.objc.borrow::<UILabelHostObject>(this).font
}
- (())setFont:(id)new_font { // UIFont*
    let new_font: id = if new_font == nil {
        // reset to default
        let size: CGFloat = 17.0;
        msg_class![env; UIFont systemFontOfSize:size]
    } else {
        new_font
    };

    let old_font = std::mem::replace(
        &mut env.objc.borrow_mut::<UILabelHostObject>(this).font,
        new_font
    );
    retain(env, new_font);
    release(env, old_font);

    () = msg![env; this setNeedsDisplay];
}

- (bool)adjustsFontSizeToFitWidth {
    false // default value
}
- (())setAdjustsFontSizeToFitWidth:(bool)adjusts {
    // TODO: shrink the text to fit. Until then it's just drawn at full size.
    if adjusts {
        log!("TODO: ignoring [(UILabel*){:?} setAdjustsFontSizeToFitWidth:true]", this);
    }
}

- (())setMinimumFontSize:(CGFloat)size {
    todo_objc_setter!(this, size);
}

- (id)highlightedTextColor {
    env.objc.borrow::<UILabelHostObject>(this).highlighted_text_color
}
- (())setHighlightedTextColor:(id)color { // UIColor*
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UILabelHostObject>(this).highlighted_text_color,
        color,
    );
    retain(env, color);
    release(env, old);
    () = msg![env; this setNeedsDisplay];
}
- (bool)isHighlighted {
    env.objc.borrow::<UILabelHostObject>(this).highlighted
}
- (())setHighlighted:(bool)highlighted {
    env.objc.borrow_mut::<UILabelHostObject>(this).highlighted = highlighted;
    () = msg![env; this setNeedsDisplay];
}

- (id)textColor {
    env.objc.borrow::<UILabelHostObject>(this).text_color
}
- (())setTextColor:(id)new_text_color { // UIFont*
    let new_text_color: id = if new_text_color == nil {
        msg_class![env; UIColor blackColor]
    } else {
        new_text_color
    };

    let old_text_color = std::mem::replace(
        &mut env.objc.borrow_mut::<UILabelHostObject>(this).text_color,
        new_text_color
    );
    retain(env, new_text_color);
    release(env, old_text_color);

    () = msg![env; this setNeedsDisplay];
}

- (())setBackgroundColor:(id)color { // UIColor*
    // This overrides the standard setBackgroundColor: accessor on UIView.
    // UILabel seems to default to white, and setting the background color to
    // nil also just gives white, rather than the normal transparency. I don't
    // know how or why it does that, but overriding this setter seems like a
    // reasonable way to match that behavior.
    let color: id = if color == nil {
        msg_class![env; UIColor whiteColor]
    } else {
        color
    };
    msg_super![env; this setBackgroundColor:color]
}

- (id)shadowColor {
    env.objc.borrow::<UILabelHostObject>(this).shadow_color
}
- (())setShadowColor:(id)color { // UIColor*
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UILabelHostObject>(this).shadow_color,
        color,
    );
    retain(env, color);
    release(env, old);
    () = msg![env; this setNeedsDisplay];
}
- (CGSize)shadowOffset {
    env.objc.borrow::<UILabelHostObject>(this).shadow_offset
}
- (())setShadowOffset:(CGSize)value {
    env.objc.borrow_mut::<UILabelHostObject>(this).shadow_offset = value;
    () = msg![env; this setNeedsDisplay];
}

- (())setOpaque:(bool)_opaque {
    // Built-in views don't have user-controlled opaqueness.
}

- (UITextAlignment)textAlignment {
    env.objc.borrow::<UILabelHostObject>(this).text_alignment
}
- (())setTextAlignment:(UITextAlignment)text_alignment { // UIFont*
    env.objc.borrow_mut::<UILabelHostObject>(this).text_alignment = text_alignment;
    () = msg![env; this setNeedsDisplay];
}

- (UILineBreakMode)lineBreakMode {
    env.objc.borrow::<UILabelHostObject>(this).line_break_mode
}
- (())setLineBreakMode:(UILineBreakMode)line_break_mode { // UIFont*
    env.objc.borrow_mut::<UILabelHostObject>(this).line_break_mode = line_break_mode;
    () = msg![env; this setNeedsDisplay];
}

- (NSInteger)numberOfLines {
    env.objc.borrow::<UILabelHostObject>(this).number_of_lines
}
- (())setNumberOfLines:(NSInteger)number {
    env.objc.borrow_mut::<UILabelHostObject>(this).number_of_lines = number;
    if number != 0 && number != 1 {
        log!("TODO: UILabel numberOfLines > 1 (label {:?})", this);
    }
    () = msg![env; this setNeedsDisplay];
}

- (())setBaselineAdjustment:(UIBaselineAdjustment)value {
    todo_objc_setter!(this, value);
}

- (CGSize)sizeThatFits:(CGSize)size {
    let &UILabelHostObject {
        text,
        font,
        line_break_mode,
        number_of_lines,
        ..
    } = env.objc.borrow(this);
    if text == nil || font == nil {
        return CGSize {
            width: 0.0,
            height: 0.0,
        };
    }

    let fitted: CGSize = if number_of_lines == 1 || size.width <= 0.0 {
        msg![env; text sizeWithFont:font]
    } else {
        let constraint = CGSize {
            width: size.width,
            height: CGFloat::MAX,
        };
        let mut measured: CGSize = msg![env; text sizeWithFont:font
                                             constrainedToSize:constraint
                                                 lineBreakMode:line_break_mode];
        if number_of_lines > 1 {
            let line_height: CGFloat = msg![env; font lineHeight];
            let max_height = line_height * (number_of_lines as CGFloat);
            if max_height > 0.0 && measured.height > max_height {
                measured.height = max_height;
            }
        }
        measured
    };

    CGSize {
        width: fitted.width.ceil(),
        height: fitted.height.ceil(),
    }
}

- (())drawRect:(CGRect)_rect {
    let bounds: CGRect = msg![env; this bounds];
    let context = UIGraphicsGetCurrentContext(env);

    let &mut UILabelHostObject {
        superclass: _,
        text,
        font,
        text_color,
        highlighted_text_color,
        shadow_color,
        shadow_offset,
        highlighted,
        text_alignment,
        line_break_mode,
        number_of_lines,
    } = env.objc.borrow_mut(this);

    let color = if highlighted && highlighted_text_color != nil {
        highlighted_text_color
    } else {
        text_color
    };

    // TODO: handle line counts other than 0 and 1 properly. 0 = unlimited
    // (note the log message in setNumberOfLines:)
    let single_line = number_of_lines == 1;

    let calculated_size: CGSize = if single_line {
        msg![env; text sizeWithFont:font]
    } else {
        msg![env; text sizeWithFont:font
                  constrainedToSize:(bounds.size)
                      lineBreakMode:line_break_mode]
    };

    // UILabel always vertically centers text
    // (TODO: check whether this is actually a UILabel thing, or a property of
    // UIStringDrawing?)
    let rect = CGRect {
        origin: CGPoint {
            x: bounds.origin.x,
            y: bounds.origin.y + (bounds.size.height - calculated_size.height) / 2.0,
        },
        size: CGSize {
            width: bounds.size.width,
            // This is necessary for when the calculated size is actually larger
            // than the bounds.
            height: calculated_size.height,
        },
    };

    let draw_pass = |env: &mut crate::Environment, pass_color: id, offset: CGSize| {
        let (r, g, b, a) = ui_color::get_rgba(&env.objc, pass_color);
        CGContextSetRGBFillColor(env, context, r, g, b, a);
        let pass_rect = CGRect {
            origin: CGPoint {
                x: rect.origin.x + offset.width,
                y: rect.origin.y + offset.height,
            },
            size: rect.size,
        };
        let _size: CGSize = if single_line {
            let x_offset = match text_alignment {
                UITextAlignmentLeft => 0.0,
                UITextAlignmentCenter => 0.5,
                UITextAlignmentRight => 1.0,
                _ => unimplemented!(),
            };
            let point = CGPoint {
                x: pass_rect.origin.x + x_offset * (bounds.size.width - calculated_size.width),
                y: pass_rect.origin.y,
            };
            msg![env; text drawAtPoint:point
                              withFont:font]
        } else {
            msg![env; text drawInRect:pass_rect
                             withFont:font
                        lineBreakMode:line_break_mode
                            alignment:text_alignment]
        };
    };

    if shadow_color != nil {
        draw_pass(env, shadow_color, shadow_offset);
    }
    draw_pass(env, color, CGSize { width: 0.0, height: 0.0 });
}

@end

};

#[cfg(test)]
#[test]
fn ui_label_defaults_match_uikit() {
    let label = UILabelHostObject::default();
    assert!(!label.superclass.user_interaction_enabled);
    assert_eq!(
        label.shadow_offset,
        CGSize {
            width: 0.0,
            height: -1.0
        }
    );
    assert_eq!(label.number_of_lines, 1);
}
