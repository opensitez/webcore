//! `transform` values.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Transform ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CssTransform {
    pub ops: Vec<TransformOp>,
}

impl CssTransform {
    /// Transition snapshots must copy computed axes, not the authored token axes.
    pub(crate) fn computed_source(&self) -> String {
        use std::fmt::Write;
        fn length(out: &mut String, value: &CssLength) {
            let literal = match value {
                CssLength::Px(value) => Some((*value, "px")),
                CssLength::Vw(value) => Some((*value, "vw")),
                CssLength::Vh(value) => Some((*value, "vh")),
                CssLength::Percent(value) => Some((*value, "%")),
                CssLength::Em(value) => Some((*value, "em")),
                CssLength::Rem(value) => Some((*value, "rem")),
                CssLength::Zero => Some((0.0, "px")),
                _ => None,
            };
            if let Some((value, unit)) = literal {
                if value.is_finite() { let _ = write!(out, "{value}{unit}"); }
                else { out.push_str(&crate::css::serialize_math_literal(value, unit)); }
            } else { out.push_str(&crate::html::serializer::serialize_length(value)); }
        }
        let mut out = String::with_capacity(self.ops.len() * 24);
        for op in &self.ops {
            if !out.is_empty() { out.push(' '); }
            match op {
                TransformOp::Translate(x, y) => {
                    out.push_str("translate("); length(&mut out, x); out.push(',');
                    length(&mut out, y); out.push(')');
                },
                TransformOp::TranslateX(value) | TransformOp::TranslateY(value)
                | TransformOp::TranslateZ(value) => {
                    out.push_str(match op {
                        TransformOp::TranslateX(_) => "translateX(",
                        TransformOp::TranslateY(_) => "translateY(",
                        _ => "translateZ(",
                    });
                    length(&mut out, value); out.push(')');
                },
                TransformOp::Scale(x, y) => { let _ = write!(out, "scale({x},{y})"); },
                TransformOp::ScaleX(value) => { let _ = write!(out, "scaleX({value})"); },
                TransformOp::ScaleY(value) => { let _ = write!(out, "scaleY({value})"); },
                TransformOp::Rotate(value) => { let _ = write!(out, "rotate({value}deg)"); },
                TransformOp::SkewX(value) => { let _ = write!(out, "skewX({value}deg)"); },
                TransformOp::SkewY(value) => { let _ = write!(out, "skewY({value}deg)"); },
                TransformOp::Matrix(a, b, c, d, e, f) => { let _ = write!(out, "matrix({a},{b},{c},{d},{e},{f})"); },
            }
        }
        out
    }

    pub(crate) fn bind_viewport_axes(&mut self, axes: ViewportAxes) -> bool {
        let mut changed = false;
        for op in &mut self.ops {
            match op {
                TransformOp::Translate(x, y) => {
                    changed |= x.has_logical_viewport() || y.has_logical_viewport();
                    x.bind_viewport_axes(axes);
                    y.bind_viewport_axes(axes);
                },
                TransformOp::TranslateX(value) | TransformOp::TranslateY(value)
                | TransformOp::TranslateZ(value) => {
                    changed |= value.has_logical_viewport();
                    value.bind_viewport_axes(axes);
                },
                _ => {},
            }
        }
        changed
    }
}

/// What a transform needs to resolve its lengths: the element's own font size
/// and the root's (for `em`/`rem`) and the viewport (for `vw`/`vh`). The
/// reference box comes separately, as the rect passed alongside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformCtx {
    pub font_px: f32,
    pub root_font_px: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
}
impl Default for TransformCtx {
    fn default() -> Self {
        Self {
            font_px: 16.0,
            root_font_px: 16.0,
            viewport_w: 0.0,
            viewport_h: 0.0,
        }
    }
}

pub(crate) fn transformed_rect(rect: Rect, transform: tiny_skia::Transform) -> Rect {
    if transform.is_identity() {
        return rect;
    }
    let mut corners = [
        tiny_skia::Point::from_xy(rect.x, rect.y),
        tiny_skia::Point::from_xy(rect.right(), rect.y),
        tiny_skia::Point::from_xy(rect.x, rect.bottom()),
        tiny_skia::Point::from_xy(rect.right(), rect.bottom()),
    ];
    transform.map_points(&mut corners);
    let left = corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let top = corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let right = corners
        .iter()
        .map(|p| p.x)
        .fold(f32::NEG_INFINITY, f32::max);
    let bottom = corners
        .iter()
        .map(|p| p.y)
        .fold(f32::NEG_INFINITY, f32::max);
    Rect::new(left, top, right - left, bottom - top)
}

pub(crate) fn transform_reference_rect(node: &WebCore) -> Rect {
    transform_reference_rect_for_style(node, &node.style)
}

pub(crate) fn transform_reference_rect_for_style(node: &WebCore, style: &ComputedStyle) -> Rect {
    match style.transform_box.as_str() {
        "content-box" | "fill-box" => node.layout.content_rect,
        _ => node.layout.border_rect,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TransformOp {
    // ⛔ LENGTHS, not resolved pixels. A `translate()` argument is a
    // `<length-percentage>`, and its percentage refers to the REFERENCE BOX
    // (width for X, height for Y) — css-transforms-1 §transform-property — so
    // it cannot be resolved at parse time, when no box exists. Resolving with
    // a zero containing size and a zero viewport made `translate(-50%, -50%)`
    // move the element by exactly (0, 0), which mis-places every dialog,
    // tooltip and hero that centres itself with the standard idiom.
    Translate(CssLength, CssLength),
    TranslateX(CssLength),
    TranslateY(CssLength),
    TranslateZ(CssLength),
    Scale(f32, f32),
    ScaleX(f32),
    ScaleY(f32),
    Rotate(f32),                          // degrees
    SkewX(f32),                           // degrees
    SkewY(f32),                           // degrees
    Matrix(f32, f32, f32, f32, f32, f32), // a b c d e f
}
