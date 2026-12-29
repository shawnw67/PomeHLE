/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UISegmentedControl`.

use super::UIControlEventValueChanged;
use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::foundation::{NSInteger, NSUInteger};
use crate::frameworks::uikit::ui_font::UITextAlignmentCenter;
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes, release,
    retain, ClassExports, NSZonePtr,
};
use crate::Environment;

const UISegmentedControlNoSegment: NSInteger = -1;

struct UISegmentedControlHostObject {
    superclass: super::UIControlHostObject,
    /// Segment titles (`NSString*`, retained)
    titles: Vec<id>,
    enabled_flags: Vec<bool>,
    selected_index: NSInteger,
    style: NSInteger,
    momentary: bool,
    tint_color: id,
    /// Visual `UILabel*` subviews for each segment (retained here)
    segment_labels: Vec<id>,
}
impl_HostObject_with_superclass!(UISegmentedControlHostObject);
impl Default for UISegmentedControlHostObject {
    fn default() -> Self {
        Self {
            superclass: Default::default(),
            titles: Vec::new(),
            enabled_flags: Vec::new(),
            selected_index: UISegmentedControlNoSegment,
            style: 0,
            momentary: false,
            tint_color: nil,
            segment_labels: Vec::new(),
        }
    }
}

#[derive(Default)]
struct UISegmentHostObject {
    superclass: super::UIControlHostObject,
    /// `NSString*` or `UIImage*` decoded from `UISegmentInfo`
    info: id,
}
impl_HostObject_with_superclass!(UISegmentHostObject);

fn rebuild_visuals(env: &mut Environment, this: id) {
    let old_labels = std::mem::take(
        &mut env
            .objc
            .borrow_mut::<UISegmentedControlHostObject>(this)
            .segment_labels,
    );
    for label in old_labels {
        () = msg![env; label removeFromSuperview];
        release(env, label);
    }
    let (titles, selected_index) = {
        let host = env.objc.borrow::<UISegmentedControlHostObject>(this);
        (host.titles.clone(), host.selected_index)
    };
    if titles.is_empty() {
        return;
    }
    let container_bg: id =
        msg_class![env; UIColor colorWithRed:0.15f32 green:0.15f32 blue:0.18f32 alpha:0.95f32];
    () = msg![env; this setBackgroundColor:container_bg];
    let container_layer: id = msg![env; this layer];
    () = msg![env; container_layer setCornerRadius:5.0f32];

    let font: id = msg_class![env; UIFont boldSystemFontOfSize:13.0f32];
    let white: id = msg_class![env; UIColor whiteColor];
    let sel_bg: id =
        msg_class![env; UIColor colorWithRed:0.15f32 green:0.50f32 blue:0.95f32 alpha:1.0f32];
    let unsel_bg: id =
        msg_class![env; UIColor colorWithRed:0.26f32 green:0.26f32 blue:0.30f32 alpha:0.95f32];

    let mut labels = Vec::with_capacity(titles.len());
    let ns_string_class = env.objc.get_known_class("NSString", &mut env.mem);
    for (i, &title) in titles.iter().enumerate() {
        let label: id = msg_class![env; UILabel new];
        () = msg![env; label setFont:font];
        () = msg![env; label setTextColor:white];
        () = msg![env; label setTextAlignment:UITextAlignmentCenter];
        let is_sel = selected_index >= 0 && selected_index as usize == i;
        let bg = if is_sel { sel_bg } else { unsel_bg };
        () = msg![env; label setBackgroundColor:bg];
        let layer: id = msg![env; label layer];
        () = msg![env; layer setCornerRadius:4.0f32];
        if title != nil && msg![env; title isKindOfClass:ns_string_class] {
            () = msg![env; label setText:title];
        }
        () = msg![env; this addSubview:label];
        labels.push(label);
    }
    env.objc
        .borrow_mut::<UISegmentedControlHostObject>(this)
        .segment_labels = labels;
    layout_visuals(env, this);
}

fn update_selection_colors(env: &mut Environment, this: id) {
    let (labels, selected_index) = {
        let host = env.objc.borrow::<UISegmentedControlHostObject>(this);
        (host.segment_labels.clone(), host.selected_index)
    };
    if labels.is_empty() {
        return;
    }
    let sel_bg: id =
        msg_class![env; UIColor colorWithRed:0.15f32 green:0.50f32 blue:0.95f32 alpha:1.0f32];
    let unsel_bg: id =
        msg_class![env; UIColor colorWithRed:0.26f32 green:0.26f32 blue:0.30f32 alpha:0.95f32];
    for (i, label) in labels.into_iter().enumerate() {
        let is_sel = selected_index >= 0 && selected_index as usize == i;
        let bg = if is_sel { sel_bg } else { unsel_bg };
        () = msg![env; label setBackgroundColor:bg];
    }
}

fn layout_visuals(env: &mut Environment, this: id) {
    let labels = env
        .objc
        .borrow::<UISegmentedControlHostObject>(this)
        .segment_labels
        .clone();
    if labels.is_empty() {
        return;
    }
    let bounds: CGRect = msg![env; this bounds];
    if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return;
    }
    let count = labels.len() as f32;
    let pad = 2.0f32;
    let gap = 2.0f32;
    let total_gap = gap * (count - 1.0).max(0.0);
    let seg_w = ((bounds.size.width - pad * 2.0 - total_gap) / count).max(1.0);
    let seg_h = (bounds.size.height - pad * 2.0).max(1.0);
    for (i, label) in labels.into_iter().enumerate() {
        let frame = CGRect {
            origin: CGPoint {
                x: bounds.origin.x + pad + (i as f32) * (seg_w + gap),
                y: bounds.origin.y + pad,
            },
            size: CGSize {
                width: seg_w,
                height: seg_h,
            },
        };
        () = msg![env; label setFrame:frame];
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UISegmentedControl: UIControl

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UISegmentedControlHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithFrame:(CGRect)frame {
    msg_super![env; this initWithFrame:frame]
}

- (id)initWithItems:(id)items { // NSArray*
    let this: id = msg_super![env; this init];
    if this != nil && items != nil {
        let count: NSUInteger = msg![env; items count];
        for i in 0..count {
            let item: id = msg![env; items objectAtIndex:i];
            retain(env, item);
            let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
            host.titles.push(item);
            host.enabled_flags.push(true);
        }
        rebuild_visuals(env, this);
    }
    this
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];
    if this != nil && coder != nil {
        let k_segments = get_static_str(env, "UISegments");
        let k_titles = get_static_str(env, "UISegmentTitles");
        if msg![env; coder containsValueForKey:k_segments] {
            let arr: id = msg![env; coder decodeObjectForKey:k_segments];
            if arr != nil {
                let count: NSUInteger = msg![env; arr count];
                let seg_class = env.objc.get_known_class("UISegment", &mut env.mem);
                for i in 0..count {
                    let seg: id = msg![env; arr objectAtIndex:i];
                    let title = if seg != nil && msg![env; seg isKindOfClass:seg_class] {
                        env.objc.borrow::<UISegmentHostObject>(seg).info
                    } else {
                        seg
                    };
                    retain(env, title);
                    let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
                    host.titles.push(title);
                    host.enabled_flags.push(true);
                }
            }
        } else if msg![env; coder containsValueForKey:k_titles] {
            let arr: id = msg![env; coder decodeObjectForKey:k_titles];
            if arr != nil {
                let count: NSUInteger = msg![env; arr count];
                for i in 0..count {
                    let t: id = msg![env; arr objectAtIndex:i];
                    retain(env, t);
                    let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
                    host.titles.push(t);
                    host.enabled_flags.push(true);
                }
            }
        }
        let k_sel = get_static_str(env, "UISelectedSegmentIndex");
        if msg![env; coder containsValueForKey:k_sel] {
            let idx: NSInteger = msg![env; coder decodeIntegerForKey:k_sel];
            env.objc
                .borrow_mut::<UISegmentedControlHostObject>(this)
                .selected_index = idx;
        }
        let k_mom = get_static_str(env, "UIMomentary");
        if msg![env; coder containsValueForKey:k_mom] {
            let m: bool = msg![env; coder decodeBoolForKey:k_mom];
            env.objc
                .borrow_mut::<UISegmentedControlHostObject>(this)
                .momentary = m;
        }
        rebuild_visuals(env, this);
    }
    this
}

- (())dealloc {
    let (titles, labels, tint_color) = {
        let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
        (
            std::mem::take(&mut host.titles),
            std::mem::take(&mut host.segment_labels),
            host.tint_color,
        )
    };
    for t in titles {
        release(env, t);
    }
    for l in labels {
        release(env, l);
    }
    release(env, tint_color);
    msg_super![env; this dealloc]
}

- (())setFrame:(CGRect)frame {
    () = msg_super![env; this setFrame:frame];
    layout_visuals(env, this);
}

- (())layoutSubviews {
    () = msg_super![env; this layoutSubviews];
    layout_visuals(env, this);
}

- (NSUInteger)numberOfSegments {
    env.objc.borrow::<UISegmentedControlHostObject>(this).titles.len() as NSUInteger
}

- (NSInteger)selectedSegmentIndex {
    env.objc
        .borrow::<UISegmentedControlHostObject>(this)
        .selected_index
}
- (())setSelectedSegmentIndex:(NSInteger)index {
    env.objc
        .borrow_mut::<UISegmentedControlHostObject>(this)
        .selected_index = index;
    update_selection_colors(env, this);
}

- (NSInteger)segmentedControlStyle {
    env.objc.borrow::<UISegmentedControlHostObject>(this).style
}
- (())setSegmentedControlStyle:(NSInteger)style {
    env.objc.borrow_mut::<UISegmentedControlHostObject>(this).style = style;
}

- (bool)isMomentary {
    env.objc.borrow::<UISegmentedControlHostObject>(this).momentary
}
- (())setMomentary:(bool)momentary {
    env.objc.borrow_mut::<UISegmentedControlHostObject>(this).momentary = momentary;
}

- (id)tintColor {
    env.objc.borrow::<UISegmentedControlHostObject>(this).tint_color
}
- (())setTintColor:(id)color {
    retain(env, color);
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UISegmentedControlHostObject>(this).tint_color,
        color,
    );
    release(env, old);
}

- (id)titleForSegmentAtIndex:(NSUInteger)segment {
    env.objc
        .borrow::<UISegmentedControlHostObject>(this)
        .titles
        .get(segment as usize)
        .copied()
        .unwrap_or(nil)
}
- (())setTitle:(id)title forSegmentAtIndex:(NSUInteger)segment {
    retain(env, title);
    let old = {
        let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
        let idx = segment as usize;
        if idx < host.titles.len() {
            std::mem::replace(&mut host.titles[idx], title)
        } else {
            nil
        }
    };
    release(env, old);
    rebuild_visuals(env, this);
}

- (bool)isEnabledForSegmentAtIndex:(NSUInteger)segment {
    env.objc
        .borrow::<UISegmentedControlHostObject>(this)
        .enabled_flags
        .get(segment as usize)
        .copied()
        .unwrap_or(false)
}
- (())setEnabled:(bool)enabled forSegmentAtIndex:(NSUInteger)segment {
    let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
    let idx = segment as usize;
    if idx < host.enabled_flags.len() {
        host.enabled_flags[idx] = enabled;
    }
}

- (())insertSegmentWithTitle:(id)title atIndex:(NSUInteger)segment animated:(bool)_animated {
    retain(env, title);
    let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
    let idx = (segment as usize).min(host.titles.len());
    host.titles.insert(idx, title);
    host.enabled_flags.insert(idx, true);
    rebuild_visuals(env, this);
}

- (())removeSegmentAtIndex:(NSUInteger)segment animated:(bool)_animated {
    let removed = {
        let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
        let idx = segment as usize;
        if idx < host.titles.len() {
            host.enabled_flags.remove(idx);
            Some(host.titles.remove(idx))
        } else {
            None
        }
    };
    if let Some(t) = removed {
        release(env, t);
    }
    rebuild_visuals(env, this);
}

- (())removeAllSegments {
    let old = {
        let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
        host.enabled_flags.clear();
        host.selected_index = UISegmentedControlNoSegment;
        std::mem::take(&mut host.titles)
    };
    for t in old {
        release(env, t);
    }
    rebuild_visuals(env, this);
}

- (bool)beginTrackingWithTouch:(id)touch withEvent:(id)_event {
    let count = env
        .objc
        .borrow::<UISegmentedControlHostObject>(this)
        .titles
        .len();
    if touch == nil || count == 0 {
        return false;
    }
    let pt: CGPoint = msg![env; touch locationInView:this];
    let bounds: CGRect = msg![env; this bounds];
    if bounds.size.width <= 0.0 {
        return false;
    }
    let seg_w = bounds.size.width / (count as f32);
    let idx = (((pt.x - bounds.origin.x) / seg_w).floor() as isize).clamp(0, (count - 1) as isize)
        as NSInteger;
    let enabled = env
        .objc
        .borrow::<UISegmentedControlHostObject>(this)
        .enabled_flags
        .get(idx as usize)
        .copied()
        .unwrap_or(true);
    if !enabled {
        return false;
    }
    let changed = {
        let host = env.objc.borrow_mut::<UISegmentedControlHostObject>(this);
        let c = host.selected_index != idx || host.momentary;
        host.selected_index = idx;
        c
    };
    if changed {
        update_selection_colors(env, this);
        super::send_actions(env, this, nil, UIControlEventValueChanged);
    }
    true
}

@end

// Undocumented class used by UISegmentedControl
@implementation UISegment: UIControl

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UISegmentHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithFrame:(CGRect)frame {
    log!("[(UISegment*){:?} initWithFrame:{:?}] Attempted to initialize undocumented class from outside of the NIB.", this, frame);
    unreachable!()
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];
    if this != nil && coder != nil {
        let k_info = get_static_str(env, "UISegmentInfo");
        if msg![env; coder containsValueForKey:k_info] {
            let info: id = msg![env; coder decodeObjectForKey:k_info];
            retain(env, info);
            env.objc.borrow_mut::<UISegmentHostObject>(this).info = info;
        }
    }
    if this != nil {
        // NIB-archived UISegment subviews must not swallow touches intended for
        // their parent UISegmentedControl.
        () = msg![env; this setUserInteractionEnabled:false];
        () = msg![env; this setHidden:true];
    }
    this
}

- (())dealloc {
    let info = env.objc.borrow::<UISegmentHostObject>(this).info;
    release(env, info);
    msg_super![env; this dealloc]
}

@end

};
