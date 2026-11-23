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
                TransformOp::Matrix3d(m) => {
                    out.push_str("matrix3d(");
                    for (index, value) in m.iter().enumerate() {
                        if index > 0 { out.push(','); }
                        let _ = write!(out, "{value}");
                    }
                    out.push(')');
                },
                TransformOp::Rotate3d(x, y, z, degrees) => { let _ = write!(out, "rotate3d({x},{y},{z},{degrees}deg)"); },
                TransformOp::Perspective(depth) => {
                    out.push_str("perspective("); length(&mut out, depth); out.push(')');
                },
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
                | TransformOp::TranslateZ(value) | TransformOp::Perspective(value) => {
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
    match style.effects.transform_box.as_str() {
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
    /// A function out of the plane (`rotateX`/`rotateY`/`rotate3d`, a z
    /// scale, `matrix3d`), column-major as `matrix3d()` lists it.
    Matrix3d(Box<Matrix4>),
    /// The individual `rotate` property about an axis out of the plane
    /// (`rotate: x 45deg`, `rotate: 1 1 0 45deg`): the axis as specified
    /// (css-transforms-2 §6 keeps it for readback), then degrees.
    Rotate3d(f32, f32, f32, f32),
    /// `perspective(<length>)` whose depth needs the element's font or the
    /// viewport (`perspective(10em)`); pixel depths parse to `Matrix3d`.
    Perspective(CssLength),
}

impl TransformOp {
    /// Whether this function needs the 4x4 path (it is not a 2D affine map).
    pub(crate) fn is_3d(&self) -> bool {
        matches!(self, TransformOp::Matrix3d(_) | TransformOp::Rotate3d(..) | TransformOp::Perspective(_))
    }
}

/// A column-major 4x4 matrix: element (row r, column c) is at `c * 4 + r`.
pub type Matrix4 = [f32; 16];

pub(crate) const MATRIX4_IDENTITY: Matrix4 =
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// `a · b`, so `b` applies to a point first.
pub(crate) fn matrix4_multiply(a: &Matrix4, b: &Matrix4) -> Matrix4 {
    std::array::from_fn(|index| {
        let (column, row) = (index / 4, index % 4);
        (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum()
    })
}

/// Exact `(sin, cos)` of an angle that is a whole number of quarter turns,
/// as Blink snaps them: a float `sin(π/2)` pair leaves a ~1e-7 shear that
/// sends an axis-aligned box down the rotated, anti-aliased path (WPT
/// css-transforms `transform-rotate-007`).
pub(crate) fn quarter_turn_sin_cos(degrees: f32) -> Option<(f32, f32)> {
    let turn = degrees.rem_euclid(360.0);
    if turn == 0.0 { Some((0.0, 1.0)) }
    else if turn == 90.0 { Some((1.0, 0.0)) }
    else if turn == 180.0 { Some((0.0, -1.0)) }
    else if turn == 270.0 { Some((-1.0, 0.0)) }
    else { None }
}

/// css-transforms-2 §mathematical-description `rotate3d()`. A zero axis is
/// the identity.
pub(crate) fn rotate3d_matrix(x: f32, y: f32, z: f32, degrees: f32) -> Matrix4 {
    let length = (x * x + y * y + z * z).sqrt();
    if length == 0.0 || !length.is_finite() {
        return MATRIX4_IDENTITY;
    }
    // Whole turns are exact, as `rotate()` is: a float `sin(π)` left a ~1e-7
    // shear at `rotate3d(…, 360deg)` that sent text down the rotated path.
    if degrees.rem_euclid(360.0) == 0.0 {
        return MATRIX4_IDENTITY;
    }
    let (x, y, z) = (x / length, y / length, z / length);
    let half = degrees.to_radians() / 2.0;
    // sin(a/2)·cos(a/2) = sin(a)/2 and sin²(a/2) = (1 − cos(a))/2, exact at
    // quarter turns about z (the 2D `rotate()`). Quarter turns out of the
    // plane keep the float matrix: an exactly edge-on plane flattens to a
    // non-invertible 2D matrix, and paint then drops the `preserve-3d`
    // descendants that turn it back (WPT `transform-table-009`/`-010`).
    let about_z = x == 0.0 && y == 0.0;
    let (sc, sq) = match quarter_turn_sin_cos(degrees).filter(|_| about_z) {
        Some((sin, cos)) => (sin / 2.0, (1.0 - cos) / 2.0),
        None => (half.sin() * half.cos(), half.sin() * half.sin()),
    };
    let mut m = MATRIX4_IDENTITY;
    let mut set = |row: usize, column: usize, value: f32| m[column * 4 + row] = value;
    set(0, 0, 1.0 - 2.0 * (y * y + z * z) * sq);
    set(0, 1, 2.0 * (x * y * sq - z * sc));
    set(0, 2, 2.0 * (x * z * sq + y * sc));
    set(1, 0, 2.0 * (x * y * sq + z * sc));
    set(1, 1, 1.0 - 2.0 * (x * x + z * z) * sq);
    set(1, 2, 2.0 * (y * z * sq - x * sc));
    set(2, 0, 2.0 * (x * z * sq - y * sc));
    set(2, 1, 2.0 * (y * z * sq + x * sc));
    set(2, 2, 1.0 - 2.0 * (x * x + y * y) * sq);
    m
}

pub(crate) fn scale3d_matrix(x: f32, y: f32, z: f32) -> Matrix4 {
    let mut m = MATRIX4_IDENTITY;
    (m[0], m[5], m[10]) = (x, y, z);
    m
}

/// A 2D affine `[a, b, c, d, e, f]` as a 4x4 matrix.
pub(crate) fn matrix4_from_affine([a, b, c, d, e, f]: [f32; 6]) -> Matrix4 {
    let mut m = MATRIX4_IDENTITY;
    (m[0], m[1], m[4], m[5], m[12], m[13]) = (a, b, c, d, e, f);
    m
}

/// Flattening into the plane without perspective (`transform-style: flat`):
/// the x/y rows and columns, with z dropped.
pub(crate) fn matrix4_flatten(m: &Matrix4) -> [f32; 6] {
    [m[0], m[1], m[4], m[5], m[12], m[13]]
}

/// css-transforms-2 §backface-visibility-property: the transformed plane's
/// normal points away from the viewer. Its z component after the
/// inverse-transpose has the sign of the z cofactor over the determinant.
pub(crate) fn matrix4_back_facing(m: &Matrix4) -> bool {
    let at = |row: usize, column: usize| m[column * 4 + row];
    let cofactor = at(0, 0) * at(1, 1) - at(0, 1) * at(1, 0);
    let determinant = at(0, 0) * (at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1))
        - at(0, 1) * (at(1, 0) * at(2, 2) - at(1, 2) * at(2, 0))
        + at(0, 2) * (at(1, 0) * at(2, 1) - at(1, 1) * at(2, 0));
    determinant != 0.0 && cofactor / determinant < 0.0
}
