/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CAEAGLLayer`.

use super::ca_layer::CALayerHostObject;
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGRect, CGSize};
use crate::matrix::Matrix;
use crate::objc::{id, msg, msg_class, objc_classes, Class, ClassExports};
use crate::Environment;

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation CAEAGLLayer: CALayer

// EAGLDrawable implementation (the only one)

- (id)drawableProperties {
    // FIXME: do we need to return an empty dictionary rather than nil?
    env.objc.borrow::<CALayerHostObject>(this).drawable_properties
}

- (())setDrawableProperties:(id)props { // NSDictionary<NSString*, id>*
    let props: id = msg![env; props copy];
    env.objc.borrow_mut::<CALayerHostObject>(this).drawable_properties = props;
}

@end

};

/// If `transform` is a rotation by a whole number of quarter turns (e.g. a
/// landscape app's view rotated to cover the portrait screen), returns that
/// number (0 to 3, clockwise on screen).
fn quarter_turns(transform: &CGAffineTransform) -> Option<u8> {
    const EPSILON: f32 = 1e-5;
    let close = |a: f32, b: f32| (a - b).abs() < EPSILON;
    let &CGAffineTransform { a, b, c, d, tx, ty } = transform;
    if !close(tx, 0.0) || !close(ty, 0.0) {
        return None;
    }
    [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)]
        .iter()
        .position(|&(cos, sin)| close(a, cos) && close(b, sin) && close(c, -sin) && close(d, cos))
        .map(|turns| turns as u8)
}

/// See [find_fullscreen_eagl_layer_with_overlays].
pub struct FullscreenEaglLayer {
    /// The `CAEAGLLayer`.
    pub layer: id,
    /// Total rotation of the layer, in quarter turns clockwise on screen.
    pub quarter_turns: u8,
    /// Visible layers that are drawn on top of the `CAEAGLLayer` (e.g. UIKit
    /// buttons over a game's OpenGL ES view), in drawing order, each with the
    /// cumulative transform of its superlayer (as used for composition).
    pub overlays: Vec<(id, Matrix<4>)>,
}

pub(crate) fn is_red_alert_ipad(env: &Environment) -> bool {
    const CHECKS: &[(u32, &[u8])] = &[
        (
            0x000c_a050,
            &[
                0x90, 0xb5, 0x0d, 0x4b, 0x04, 0x1c, 0x7b, 0x44, 0x0c, 0x48, 0x0d, 0x49,
            ],
        ),
        (
            0x000c_a258,
            &[
                0xf0, 0xb5, 0x5e, 0x46, 0x55, 0x46, 0x44, 0x46, 0x70, 0xb4, 0x40, 0x49,
            ],
        ),
    ];
    env.bundle.bundle_identifier() == "com.ea.candcra.ipad.inc"
        && CHECKS.iter().all(|&(address, bytes)| {
            env.mem
                .get_bytes_fallible(crate::mem::ConstPtr::from_bits(address), bytes.len() as u32)
                == Some(bytes)
        })
}

/// Find an opaque `CAEAGLLayer` that covers the whole screen (possibly rotated
/// by quarter turns), so that everything drawn before it is hidden by it. The
/// layers drawn after it, if any, are returned as overlays.
///
/// To avoid a state management nightmare, we want to have an internal OpenGL ES
/// context for compositing, separate from any OpenGL ES contexts the app uses
/// for its rendering. When we have a `CAEAGLLayer` though, we need to transfer
/// a rendered frame from the app's context to the compositor's context, and
/// unfortunately the most practical way to do this is `glReadPixels()`, which
/// is highly inefficient. To make things efficient, then, we have a shortcut:
/// if there's a single full-screen layer, we skip transferring between contexts
/// and present it directly from the app's context, and then draw any overlays
/// on top of it. This function is used to determine when that will happen.
pub fn find_fullscreen_eagl_layer_with_overlays(
    env: &mut Environment,
) -> Option<FullscreenEaglLayer> {
    if env.options.force_composition {
        return None;
    }

    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    // Assumes the windows in the list are ordered back-to-front. Lower windows
    // are hidden by the layer if one is found in the top window.
    // TODO: this may not be correct once we support windowLevel.
    let top_window = windows
        .into_iter()
        .rev()
        .find(|&window| !msg![env; window isHidden])?;

    let screen_bounds: CGRect = {
        let screen: id = msg_class![env; UIScreen mainScreen];
        msg![env; screen bounds]
    };

    let root_layer: id = msg![env; top_window layer];
    let ca_eagl_layer_class: Class = msg_class![env; CAEAGLLayer class];
    let red_alert_ipad = is_red_alert_ipad(env);
    // Prefer a full-screen CAEAGLLayer that has actually presented frames over
    // a sibling EAGL layer that has never been presented to (apps sometimes
    // stack an unused or pre-created EAGL view above the active one).
    let mut found = search_for_fullscreen_eagl_layer(
        env,
        ca_eagl_layer_class,
        root_layer,
        screen_bounds.size,
        Matrix::identity(),
        0,
        red_alert_ipad,
        true,
    )
    .or_else(|| {
        search_for_fullscreen_eagl_layer(
            env,
            ca_eagl_layer_class,
            root_layer,
            screen_bounds.size,
            Matrix::identity(),
            0,
            red_alert_ipad,
            false,
        )
    })?;
    #[cfg(target_os = "android")]
    filter_android_native_text_preview_overlays(env, &mut found.overlays);
    Some(found)
}

/// On Android, an active `UITextView` input session is already shown in the
/// native floating preview bar (`PomeHleTextEdit.sPreviewBar`). Skip compositing
/// the guest's bottom-anchored `UITextView` (and any sibling `CAGradientLayer`
/// keyboard-accessory backdrop bar paired with it, e.g. MHP2G/MHFU's
/// `hxSoftwareKeyBoard`) over a full-screen `CAEAGLLayer` so it doesn't appear
/// as a clipped white strip at the bottom of the screen.
#[cfg(target_os = "android")]
fn filter_android_native_text_preview_overlays(
    env: &mut Environment,
    overlays: &mut Vec<(id, Matrix<4>)>,
) {
    use crate::objc::nil;

    if overlays.is_empty() {
        return;
    }
    let first_responder = env.framework_state.uikit.first_responder();
    if first_responder == nil {
        return;
    }
    let ui_text_view_class: Class = msg_class![env; UITextView class];
    let is_text_view: bool = msg![env; first_responder isKindOfClass:ui_text_view_class];
    if !is_text_view {
        return;
    }
    let text_view_layer: id = msg![env; first_responder layer];
    if !overlays.iter().any(|&(layer, _)| layer == text_view_layer) {
        return;
    }
    let gradient_class: Class = msg_class![env; CAGradientLayer class];
    let mut keep = Vec::with_capacity(overlays.len());
    for &(layer, transform) in overlays.iter() {
        if layer == text_view_layer {
            continue;
        }
        let is_gradient_backdrop = {
            let is_grad: bool = msg![env; layer isKindOfClass:gradient_class];
            if is_grad {
                true
            } else {
                let sublayers = env
                    .objc
                    .borrow::<CALayerHostObject>(layer)
                    .sublayers
                    .clone();
                sublayers
                    .into_iter()
                    .any(|sub| msg![env; sub isKindOfClass:gradient_class])
            }
        };
        if is_gradient_backdrop {
            continue;
        }
        keep.push((layer, transform));
    }
    *overlays = keep;
}

/// Recursive part of [find_fullscreen_eagl_layer_with_overlays]. `parent_size`
/// is the size of the superlayer's bounds, `parent_transform` its cumulative
/// transform and `parent_turns` its total rotation.
fn search_for_fullscreen_eagl_layer(
    env: &mut Environment,
    ca_eagl_layer_class: Class,
    layer: id,
    parent_size: CGSize,
    parent_transform: Matrix<4>,
    parent_turns: u8,
    red_alert_ipad: bool,
    require_presented: bool,
) -> Option<FullscreenEaglLayer> {
    let host_obj: &CALayerHostObject = env.objc.borrow(layer);

    // This is stricter than it should be. In theory we should accumulate
    // the transforms and handle different anchor points etc, but real apps
    // probably only use these common cases: no transform, or a rotation
    // by quarter turns (with the bounds' width and height swapped, so the
    // layer still covers the screen exactly).
    let turns = quarter_turns(&host_obj.affine_transform)?;
    let expected_size = if turns % 2 == 1 {
        CGSize {
            width: parent_size.height,
            height: parent_size.width,
        }
    } else {
        parent_size
    };
    // Floating-point trig in [CALayer setFrame:] after a 90° rotation
    // (cos(FRAC_PI_2) = -4.37e-8 in f32) introduces tiny rounding errors in
    // bounds.size and position (e.g. 320.00003 vs 320.0). Allow a small
    // tolerance so autorotated fullscreen layers still use the fast path.
    let geometry_eq = |a: f32, b: f32| (a - b).abs() <= 0.01;
    let total_turns = (parent_turns + turns) % 4;
    let bounds_size = host_obj.bounds.size;
    let has_expected_size = geometry_eq(bounds_size.width, expected_size.width)
        && geometry_eq(bounds_size.height, expected_size.height);
    // Red Alert cancels its controller's rotation inside the GL layer.
    // Its landscape drawable still covers the visible game viewport.
    let red_alert_drawable = red_alert_ipad
        && turns % 2 == 1
        && total_turns == 0
        && geometry_eq(bounds_size.width, parent_size.width)
        && geometry_eq(bounds_size.height, parent_size.height);
    if (!has_expected_size && !red_alert_drawable)
        || !geometry_eq(host_obj.bounds.origin.x, 0.0)
        || !geometry_eq(host_obj.bounds.origin.y, 0.0)
        || !geometry_eq(host_obj.anchor_point.x, 0.5)
        || !geometry_eq(host_obj.anchor_point.y, 0.5)
        || !geometry_eq(host_obj.position.x, parent_size.width / 2.0)
        || !geometry_eq(host_obj.position.y, parent_size.height / 2.0)
        || host_obj.hidden
        || host_obj.opacity != 1.0
    {
        return None;
    }
    // Same as in composition::composite_layer_recursive.
    let transform = <Matrix<4> as From<_>>::from(host_obj.superlayer_to_layer_transform())
        .multiply(&parent_transform);

    // Layers that are hidden or fully transparent don't affect what's shown
    // (apps often keep e.g. a hidden menu above their OpenGL view), so they're
    // skipped.
    let visible_sublayers: Vec<id> = host_obj
        .sublayers
        .iter()
        .copied()
        .filter(|&sublayer| {
            let sublayer = env.objc.borrow::<CALayerHostObject>(sublayer);
            !sublayer.hidden && sublayer.opacity > 0.0
        })
        .collect();
    let opaque = host_obj.opaque;
    let has_presented_eagl =
        host_obj.presented_pixels.is_some() || host_obj.last_direct_present.is_some();
    let is_opaque_drawable = opaque && msg![env; layer isKindOfClass:ca_eagl_layer_class];
    if !has_expected_size && !is_opaque_drawable {
        return None;
    }

    if is_opaque_drawable && (!require_presented || has_presented_eagl) {
        // Everything drawn after this layer is an overlay: its own sublayers.
        return Some(FullscreenEaglLayer {
            layer,
            quarter_turns: total_turns,
            overlays: visible_sublayers
                .into_iter()
                .map(|sublayer| (sublayer, transform))
                .collect(),
        });
    }

    // Look for the layer among the sublayers, starting from the top one (the
    // last one).
    // TODO: this is not correct once we support zPosition.
    for (i, &sublayer) in visible_sublayers.iter().enumerate().rev() {
        if let Some(mut found) = search_for_fullscreen_eagl_layer(
            env,
            ca_eagl_layer_class,
            sublayer,
            expected_size,
            transform,
            total_turns,
            red_alert_ipad,
            require_presented,
        ) {
            // The sublayers above it are drawn after it.
            found.overlays.extend(
                visible_sublayers[i + 1..]
                    .iter()
                    .map(|&sublayer| (sublayer, transform)),
            );
            return Some(found);
        }
    }
    None
}

/// For use by `EAGLContext` when presenting to a `CAEAGLLayer`:
/// [std::mem::take]s the buffer used to hold the pixels. It should be passed
/// back to [present_pixels] once it has been filled.
pub fn get_pixels_vec_for_presenting(env: &mut Environment, layer: id) -> Vec<u8> {
    env.objc
        .borrow_mut::<CALayerHostObject>(layer)
        .presented_pixels
        .take()
        .map(|(vec, _width, _height)| vec)
        .unwrap_or_default()
}

/// For use by `EAGLContext` when presenting to a `CAEAGLLayer`: provide the new
/// frame rendered by the app, so it can be used when compositing. The buffer
/// should have been obtained with [get_pixels_vec_for_presenting] before
/// filling. The data must be in RGBA8 format.
pub fn present_pixels(env: &mut Environment, layer: id, pixels: Vec<u8>, width: u32, height: u32) {
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(layer);
    host_obj.presented_pixels = Some((pixels, width, height));
    host_obj.last_direct_present = None;
    host_obj.gles_texture_is_up_to_date = false;
}

/// Clear any previously read-back pixels when a `CAEAGLLayer` switches back to
/// direct (fast-path) presentation.
pub fn clear_presented_pixels(env: &mut Environment, layer: id) {
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(layer);
    host_obj.presented_pixels = None;
}

/// Record that `layer` was just presented directly by an `EAGLContext`.
pub fn note_direct_present(env: &mut Environment, layer: id) {
    env.objc
        .borrow_mut::<CALayerHostObject>(layer)
        .last_direct_present = Some(std::time::Instant::now());
}

/// Whether `layer` is actively receiving direct (fast-path) presentations.
///
/// `presented_pixels.is_none()` alone is not sufficient: a layer that has never
/// presented also has `presented_pixels == None`. Treating such a layer as a
/// live direct-present fullscreen layer makes both the compositor and the EAGL
/// presenter defer to each other, producing a black screen.
pub fn is_direct_presenting(env: &mut Environment, layer: id) -> bool {
    if layer == crate::objc::nil {
        return false;
    }
    let host_obj = env.objc.borrow::<CALayerHostObject>(layer);
    host_obj.presented_pixels.is_none()
        && host_obj
            .last_direct_present
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1))
}

/// Compact human-readable summary of a layer's placement and backing state,
/// used for rate-limited presentation diagnostics.
pub fn describe_layer_for_diagnostics(env: &mut Environment, layer: id) -> String {
    if layer == crate::objc::nil {
        return "nil".to_string();
    }
    let (bounds, pos, hidden, opacity, opaque, has_px, has_cg, has_contents, n_sub) = {
        let host_obj = env.objc.borrow::<CALayerHostObject>(layer);
        (
            host_obj.bounds,
            host_obj.position,
            host_obj.hidden,
            host_obj.opacity,
            host_obj.opaque,
            host_obj.presented_pixels.is_some(),
            host_obj.cg_context.is_some(),
            host_obj.contents != crate::objc::nil,
            host_obj.sublayers.len(),
        )
    };
    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    let mut win_desc = String::from("window=none");
    for w in windows {
        let wl: id = msg![env; w layer];
        let mut cur = layer;
        for _ in 0..64 {
            if cur == crate::objc::nil {
                break;
            }
            if cur == wl {
                let hidden_w: bool = msg![env; w isHidden];
                win_desc = format!("window={w:?}(hidden={hidden_w})");
                break;
            }
            let parent: id = msg![env; cur superlayer];
            cur = parent;
        }
        if win_desc != "window=none" {
            break;
        }
    }
    let superlayer: id = msg![env; layer superlayer];
    let idx_str = if superlayer != crate::objc::nil {
        let siblings = env
            .objc
            .borrow::<CALayerHostObject>(superlayer)
            .sublayers
            .clone();
        siblings
            .iter()
            .position(|&s| s == layer)
            .map(|i| format!("{}/{}", i, siblings.len()))
            .unwrap_or_else(|| "not-in-super".to_string())
    } else {
        "no-superlayer".to_string()
    };
    let bw = bounds.size.width;
    let bh = bounds.size.height;
    let px_pos = pos.x;
    let py_pos = pos.y;
    format!(
        "{layer:?}[{win_desc} idx={idx_str} bounds={bw}x{bh} pos=({px_pos},{py_pos}) hid={hidden} a={opacity} opq={opaque} px={has_px} cg={has_cg} cnt={has_contents} sub={n_sub}]"
    )
}

/// Compact back-to-front window and layer tree summary for `--trace-fbo`.
pub fn window_tree_summary_for_diagnostics(env: &mut Environment) -> String {
    fn visit(
        env: &mut Environment,
        layer: id,
        label: &str,
        depth: usize,
        budget: &mut usize,
        out: &mut String,
    ) {
        if *budget == 0 || depth > 4 || layer == crate::objc::nil {
            return;
        }
        *budget -= 1;
        let (bounds, hidden, opaque, alpha, bg, px, cg, cnt, subs) = {
            let host_obj = env.objc.borrow::<CALayerHostObject>(layer);
            (
                host_obj.bounds,
                host_obj.hidden,
                host_obj.opaque,
                host_obj.opacity,
                host_obj
                    .background_color
                    .as_ref()
                    .map(|c| (c.r, c.g, c.b, c.a)),
                host_obj.presented_pixels.is_some(),
                host_obj.cg_context.is_some(),
                host_obj.contents != crate::objc::nil,
                host_obj.sublayers.clone(),
            )
        };
        let bw = bounds.size.width;
        let bh = bounds.size.height;
        let bg_s = match bg {
            Some((r, g, b, a)) if a > 0.01 => format!(" bg=({r:.2},{g:.2},{b:.2},{a:.2})"),
            _ => String::new(),
        };
        let px_s = if px { " px" } else { "" };
        let cg_s = if cg { " cg" } else { "" };
        let cnt_s = if cnt { " cnt" } else { "" };
        let hid = hidden as u8;
        let opq = opaque as u8;
        let n_sub = subs.len();
        out.push_str(&format!(
            " {label}:{layer:?} {bw}x{bh}{bg_s} hid={hid} a={alpha} opq={opq}{px_s}{cg_s}{cnt_s} sub={n_sub}"
        ));
        for (i, s) in subs.iter().enumerate() {
            visit(env, *s, &format!("{label}.{i}"), depth + 1, budget, out);
        }
    }

    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    let mut out = String::new();
    let mut budget = 80usize;
    for (wi, w) in windows.iter().enumerate() {
        if budget == 0 {
            break;
        }
        let w = *w;
        let hidden: bool = msg![env; w isHidden];
        let level: crate::frameworks::core_graphics::CGFloat = msg![env; w windowLevel];
        let root: id = msg![env; w layer];
        out.push_str(&format!(
            " W{wi}({w:?} hid={} lvl={level} root={root:?})",
            hidden as u8
        ));
        visit(env, root, &format!("w{wi}"), 1, &mut budget, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quarter_turns() {
        let rotation = |angle: f32| {
            let (sin, cos) = angle.sin_cos();
            CGAffineTransform {
                a: cos,
                b: sin,
                c: -sin,
                d: cos,
                tx: 0.0,
                ty: 0.0,
            }
        };
        use std::f32::consts::FRAC_PI_2;
        assert_eq!(quarter_turns(&rotation(0.0)), Some(0));
        // Not exact in floating point, as apps' rotations won't be either.
        assert_eq!(quarter_turns(&rotation(FRAC_PI_2)), Some(1));
        assert_eq!(quarter_turns(&rotation(2.0 * FRAC_PI_2)), Some(2));
        assert_eq!(quarter_turns(&rotation(3.0 * FRAC_PI_2)), Some(3));
        assert_eq!(quarter_turns(&rotation(-FRAC_PI_2)), Some(3));
        assert_eq!(quarter_turns(&rotation(0.5)), None);
        let mut translated = rotation(FRAC_PI_2);
        translated.tx = 10.0;
        assert_eq!(quarter_turns(&translated), None);
        let mut scaled = rotation(0.0);
        scaled.a = 2.0;
        assert_eq!(quarter_turns(&scaled), None);
    }
}
