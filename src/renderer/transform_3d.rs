//! css-transforms-2 3D rendering shared by paint, hit testing and CSSOM
//! geometry: the element's 4x4 plane matrix (its own transform about its
//! transform origin, under its parent's `perspective`, accumulated through
//! `transform-style: preserve-3d` ancestors) and the 3x3 homography that maps
//! the element's z=0 plane into the frame its 3D rendering context is drawn
//! in (§6 "The Transform Rendering Model", §13.1 "3D Transform Rendering").
//!
//! Matrices are column-major `Matrix4`s; homographies are row-major 3x3
//! with rows x, y, w and columns x, y, 1. A point is in front of the viewer
//! when its w is positive, so homographies are never scaled by a negative
//! number.

use crate::types::{
    matrix4_multiply, ComputedStyle, CssLength, Matrix4, Rect, TransformCtx, TransformOp, WebCore,
    MATRIX4_IDENTITY,
};

pub(crate) type Homography = [f32; 9];

pub(crate) const HOMOGRAPHY_IDENTITY: Homography = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Whether a transform list moves anything out of the z=0 plane.
pub(crate) fn has_depth_ops(style: &ComputedStyle) -> bool {
    style.effects.css_translate.ops.iter()
        .chain(style.effects.css_rotate.ops.iter())
        .chain(style.effects.css_scale.ops.iter())
        .chain(style.effects.css_transform.ops.iter())
        .any(|op| op.is_3d() || matches!(op, TransformOp::TranslateZ(_)))
}

/// css-transforms-2 §transform-style-property: the used value. The grouping
/// properties (§grouping-property-values) force `flat`. Paint containment,
/// `overflow: clip` and `backdrop-filter` also flatten here because they
/// group (clip or sample) the element's subtree in this renderer; the spec
/// lists `overflow` values other than `visible`/`clip` only.
pub(crate) fn used_preserve_3d(node: &WebCore) -> bool {
    node.style.transform_style_3d == "preserve-3d" && node.transform_applies()
        && !flattens_3d(node)
}

/// Whether a grouping property (css-transforms-2 §grouping-property-values,
/// plus the renderer's extra cases listed on [`used_preserve_3d`]) forces
/// `transform-style: flat` on `node`. The one place this rule lives.
pub(crate) fn flattens_3d(node: &WebCore) -> bool {
    use crate::types::{MixBlendMode, Overflow};
    let style = &node.style;
    let rare = style.rare();
    !(style.effects.opacity >= 1.0 && !style.effects.isolation
        && style.effects.mix_blend_mode == MixBlendMode::Normal
        && style.box_.overflow_x == Overflow::Visible && style.box_.overflow_y == Overflow::Visible
        && style.box_.clip_rect.is_none() && !style.effects.clip_path.is_set()
        && style.effects.css_filter.ops.is_empty()
        && (rare.filter.is_empty() || rare.filter == "none")
        && (rare.backdrop_filter.is_empty() || rare.backdrop_filter == "none")
        && !node.has_paint_containment()
        // css-view-transitions-1 §named-and-transitioning: named and
        // captured elements are flattened (WPT
        // `element-is-grouping-during-animation`).
        && !crate::css::view_transition::has_name(style)
        && !node.captured_in_view_transition()
        && rare.mask_image_url.is_empty() && rare.mask_image_set_source.is_none()
        && rare.mask_gradient.is_none()
        && rare.additional_mask_images.iter().all(|mask| mask.url.is_empty()
            && mask.image_set_source.is_none() && mask.gradient.is_none()))
}

/// Whether the children of `node` take part in the 3D rendering context
/// `node` is in rather than one of its own: `display: contents` generates
/// no box, and the anonymous table wrappers around a table part have no
/// style of their own (WPT `transform-table-011`: a `preserve-3d` cell's
/// context continues its authored parent's, as in Chrome).
pub(crate) fn passes_3d_context_through(node: &WebCore) -> bool {
    node.used_display() == crate::types::Display::Contents
        || (node.node_id == 0 && node.tag.starts_with("anonymous-table"))
}

/// Whether `node` could take part in 3D rendering at all (cheap style test).
pub(crate) fn style_may_render_3d(style: &ComputedStyle) -> bool {
    style.transform_style_3d == "preserve-3d"
        || !matches!(style.effects.perspective.trim(), "" | "none")
        || has_depth_ops(style)
}

fn translate4(x: f32, y: f32, z: f32) -> Matrix4 {
    let mut m = MATRIX4_IDENTITY;
    m[12] = x;
    m[13] = y;
    m[14] = z;
    m
}

/// css-transforms-2 §perspective-property / §perspective-origin-property:
/// `T(origin) · perspective(d) · T(-origin)` for the children of `parent`.
/// `offset` maps the parent's layout border box into the children's frame
/// (the origin stays fixed to the box while a scroll container scrolls).
pub(crate) fn perspective_matrix4(parent: &WebCore, offset: (f32, f32), ctx: &TransformCtx) -> Option<Matrix4> {
    let value = parent.style.effects.perspective.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") || !parent.transform_applies() {
        return None;
    }
    let font = parent.style.font_size_px(ctx.root_font_px, ctx.root_font_px);
    let resolve = |length: &CssLength, basis: f32| length.resolve_vp(font, basis, ctx.root_font_px,
        ctx.viewport_w, ctx.viewport_h);
    let depth = resolve(&crate::css::parse_length(value), 0.0);
    if !depth.is_finite() || depth < 0.0 {
        return None;
    }
    let border = parent.layout.border_rect;
    let (origin_x, origin_y) = parent.style.rare().perspective_origin.as_ref()
        .map_or((border.w * 0.5, border.h * 0.5),
            |origin| (resolve(&origin[0], border.w), resolve(&origin[1], border.h)));
    let (px, py) = (border.x + offset.0 + origin_x, border.y + offset.1 + origin_y);
    let mut perspective = MATRIX4_IDENTITY;
    // Depths below 1px render as 1px (css-transforms-2 §perspective-property).
    perspective[11] = -1.0 / depth.max(1.0);
    Some(matrix4_multiply(&matrix4_multiply(&translate4(px, py, 0.0), &perspective),
        &translate4(-px, -py, 0.0)))
}

/// The element's own transform about its transform origin (including the z
/// component), in the frame of `rect`. Lists without depth use the 2D
/// path (offset-path, individual properties); identity when untransformed.
pub(crate) fn local_matrix4(node: &WebCore, style: &ComputedStyle, rect: &Rect, ctx: &TransformCtx) -> Matrix4 {
    if !node.transform_applies() || !style.has_transform() {
        return MATRIX4_IDENTITY;
    }
    if style.has_offset_path() || !has_depth_ops(style) {
        return crate::types::matrix4_from_affine(
            crate::renderer::display_list_builder::node_transform_matrix(node, style, rect, ctx));
    }
    let half = CssLength::Percent(50.0);
    let zero = CssLength::Px(0.0);
    let (ox_len, oy_len, oz_len) = match &style.rare().transform_origin {
        Some(origin) => (&origin.x, &origin.y, &origin.z),
        None => (&half, &half, &zero),
    };
    let axes = crate::types::ViewportAxes::from(style.text.writing_mode);
    let resolve = |length: &CssLength, basis: f32|
        length.resolve_vp_in(ctx.font_px, basis, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h, axes);
    let ox = rect.x + resolve(ox_len, rect.w);
    let oy = rect.y + resolve(oy_len, rect.h);
    let oz = resolve(oz_len, 0.0);
    let oz = if oz.is_finite() { oz } else { 0.0 };
    matrix4_multiply(&matrix4_multiply(&translate4(ox, oy, oz),
        &crate::renderer::display_list_builder::transform_matrix4(style, rect.w, rect.h, ctx)),
        &translate4(-ox, -oy, -oz))
}

/// `context · perspective · local`: the accumulated 3D matrix of the element
/// in the frame its 3D rendering context is drawn in.
pub(crate) fn plane_matrix4(
    node: &WebCore,
    style: &ComputedStyle,
    rect: &Rect,
    ctx: &TransformCtx,
    perspective: Option<&Matrix4>,
    context: Option<&Matrix4>,
) -> Matrix4 {
    let local = local_matrix4(node, style, rect, ctx);
    let m = perspective.map_or(local, |p| matrix4_multiply(p, &local));
    context.map_or(m, |acc| matrix4_multiply(acc, &m))
}

/// The z=0 plane of `m` as a homography.
pub(crate) fn plane_homography(m: &Matrix4) -> Homography {
    let h = [m[0], m[4], m[12], m[1], m[5], m[13], m[3], m[7], m[15]];
    // Keep magnitudes near 1 without flipping the sign of w.
    let scale = m[15].abs();
    if scale > 1e-6 && scale.is_finite() && (scale - 1.0).abs() > 1e-6 {
        h.map(|value| value / scale)
    } else {
        h
    }
}

/// The affine `[a, b, c, d, e, f]` equal to `h`, when its w is constant and
/// positive (depth under perspective scales the plane uniformly).
pub(crate) fn homography_affine(h: &Homography) -> Option<[f32; 6]> {
    let w = h[8];
    let tolerance = 1e-7 * (h[0].abs() + h[1].abs() + h[3].abs() + h[4].abs()).max(1.0);
    if h[6].abs() > tolerance || h[7].abs() > tolerance || !(w > 1e-9) || !w.is_finite() {
        return None;
    }
    let affine = [h[0] / w, h[3] / w, h[1] / w, h[4] / w, h[2] / w, h[5] / w];
    affine.iter().all(|value| value.is_finite()).then_some(affine)
}

pub(crate) fn affine_homography([a, b, c, d, e, f]: [f32; 6]) -> Homography {
    [a, c, e, b, d, f, 0.0, 0.0, 1.0]
}

pub(crate) fn multiply_3x3(a: &Homography, b: &Homography) -> Homography {
    std::array::from_fn(|index| {
        let (row, column) = (index / 3, index % 3);
        (0..3).map(|k| a[row * 3 + k] * b[k * 3 + column]).sum()
    })
}

pub(crate) fn invert_3x3(m: &Homography) -> Option<Homography> {
    let m: [f64; 9] = m.map(f64::from);
    let cofactor = |r0: usize, r1: usize, c0: usize, c1: usize|
        m[r0 * 3 + c0] * m[r1 * 3 + c1] - m[r0 * 3 + c1] * m[r1 * 3 + c0];
    let adjugate = [
        cofactor(1, 2, 1, 2), -cofactor(0, 2, 1, 2), cofactor(0, 1, 1, 2),
        -cofactor(1, 2, 0, 2), cofactor(0, 2, 0, 2), -cofactor(0, 1, 0, 2),
        cofactor(1, 2, 0, 1), -cofactor(0, 2, 0, 1), cofactor(0, 1, 0, 1),
    ];
    let determinant = m[0] * adjugate[0] + m[1] * adjugate[3] + m[2] * adjugate[6];
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return None;
    }
    // A positive multiple of the inverse keeps the sign of w meaningful.
    let inverse = adjugate.map(|value| (value / determinant.abs()) as f32);
    let inverse = if determinant < 0.0 { inverse.map(|value| -value) } else { inverse };
    inverse.iter().all(|value| value.is_finite()).then_some(inverse)
}

/// `h` applied to a point; `None` at or behind the viewer (w ≤ 0).
pub(crate) fn map_point(h: &Homography, (x, y): (f32, f32)) -> Option<(f32, f32)> {
    let w = h[6] * x + h[7] * y + h[8];
    if !(w > 1e-6) {
        return None;
    }
    let point = ((h[0] * x + h[1] * y + h[2]) / w, (h[3] * x + h[4] * y + h[5]) / w);
    (point.0.is_finite() && point.1.is_finite()).then_some(point)
}

/// The bounding box of `rect` mapped through `h`, clipped to the part in
/// front of the viewer (w > 0); `None` when none of it is.
pub(crate) fn map_rect_bounds(h: &Homography, rect: Rect) -> Option<Rect> {
    const NEAR: f32 = 1e-5;
    let corners = [(rect.x, rect.y), (rect.right(), rect.y), (rect.right(), rect.bottom()),
        (rect.x, rect.bottom())];
    let homogeneous: Vec<[f32; 3]> = corners.iter().map(|&(x, y)| [
        h[0] * x + h[1] * y + h[2], h[3] * x + h[4] * y + h[5], h[6] * x + h[7] * y + h[8],
    ]).collect();
    // Sutherland-Hodgman against the w = NEAR plane.
    let mut clipped = Vec::with_capacity(8);
    for index in 0..4 {
        let (a, b) = (homogeneous[index], homogeneous[(index + 1) % 4]);
        let (a_in, b_in) = (a[2] > NEAR, b[2] > NEAR);
        if a_in {
            clipped.push(a);
        }
        if a_in != b_in {
            let t = (NEAR - a[2]) / (b[2] - a[2]);
            clipped.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, NEAR]);
        }
    }
    if clipped.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for [x, y, w] in clipped {
        let (x, y) = (x / w, y / w);
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    [x0, y0, x1, y1].iter().all(|value| value.is_finite())
        .then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

fn determinant4(m: &Matrix4) -> f64 {
    let at = |row: usize, column: usize| f64::from(m[column * 4 + row]);
    let minor = |skip_row: usize, skip_column: usize| {
        let rows: Vec<usize> = (0..4).filter(|&r| r != skip_row).collect();
        let columns: Vec<usize> = (0..4).filter(|&c| c != skip_column).collect();
        let e = |r: usize, c: usize| at(rows[r], columns[c]);
        e(0, 0) * (e(1, 1) * e(2, 2) - e(1, 2) * e(2, 1))
            - e(0, 1) * (e(1, 0) * e(2, 2) - e(1, 2) * e(2, 0))
            + e(0, 2) * (e(1, 0) * e(2, 1) - e(1, 1) * e(2, 0))
    };
    (0..4).map(|column| {
        let sign = if column % 2 == 0 { 1.0 } else { -1.0 };
        sign * at(0, column) * minor(0, column)
    }).sum()
}

/// css-transforms-2 §backface-visibility-property: the back face is toward
/// the viewer when the inverse of the accumulated 3D matrix has a negative
/// z-z component, the z cofactor (the x/y/w homography's determinant) over
/// the determinant. Perspective and translations count.
pub(crate) fn matrix4_back_facing_projective(m: &Matrix4) -> bool {
    let h = [m[0], m[4], m[12], m[1], m[5], m[13], m[3], m[7], m[15]].map(f64::from);
    let cofactor = h[0] * (h[4] * h[8] - h[5] * h[7]) - h[1] * (h[3] * h[8] - h[5] * h[6])
        + h[2] * (h[3] * h[7] - h[4] * h[6]);
    let determinant = determinant4(m);
    determinant != 0.0 && determinant.is_finite() && cofactor / determinant < 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_inverse_keeps_points_in_front_positive() {
        // A plane rotated by 60deg about y under 200px perspective.
        let mut m = crate::types::rotate3d_matrix(0.0, 1.0, 0.0, 60.0);
        let mut p = MATRIX4_IDENTITY;
        p[11] = -1.0 / 200.0;
        m = matrix4_multiply(&p, &m);
        let h = plane_homography(&m);
        let inverse = invert_3x3(&h).unwrap();
        let screen = map_point(&h, (20.0, 10.0)).unwrap();
        let back = map_point(&inverse, screen).unwrap();
        assert!((back.0 - 20.0).abs() < 1e-3 && (back.1 - 10.0).abs() < 1e-3, "{back:?}");
        // A point whose plane position lies behind the viewer does not map.
        assert!(map_point(&h, (-500.0, 0.0)).is_none());
        // Constant depth is affine: perspective(100px) translateZ(50px) doubles.
        let mut t = MATRIX4_IDENTITY;
        t[14] = 50.0;
        let mut p = MATRIX4_IDENTITY;
        p[11] = -1.0 / 100.0;
        let affine = homography_affine(&plane_homography(&matrix4_multiply(&p, &t))).unwrap();
        assert!((affine[0] - 2.0).abs() < 1e-5 && (affine[3] - 2.0).abs() < 1e-5, "{affine:?}");
        // Back-facing agrees with the affine test without perspective.
        assert!(matrix4_back_facing_projective(&crate::types::rotate3d_matrix(0.0, 1.0, 0.0, 180.0)));
        assert!(!matrix4_back_facing_projective(&crate::types::rotate3d_matrix(0.0, 1.0, 0.0, 30.0)));
        // A rect half behind the viewer keeps only its front part.
        let bounds = map_rect_bounds(&h, Rect::new(-500.0, 0.0, 600.0, 10.0)).unwrap();
        assert!(bounds.w.is_finite() && bounds.right() > 0.0);
    }
}
