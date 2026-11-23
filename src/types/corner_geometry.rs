//! css-borders-4 §3.9.4 corner-shape geometry: the one contour builder that
//! every consumer of a non-`round` `corner-shape` reads. Border (outer and
//! inner edge), background clip, box-shadow spread, outline, overflow clip,
//! replaced-content clip and hit testing all call [`contour`] with their own
//! inset, so paint and hit testing cannot drift apart.
//!
//! The geometry follows the WPT oracle `css-borders/corner-shape/resources/
//! render-corner-shape.js` (`corner_clip_out_path`, `draw_contoured_path`),
//! which is Chrome's algorithm: a superellipse `|x|^n + |y|^n = 1` with
//! `n = 2^|K|` per corner, mirrored for concave `K < 0`; an inset contour
//! keeps the curve's normal offset (the inner border edge of a bevel is a
//! parallel line, not a smaller bevel), and an outset (spread, outline)
//! offsets it the same way, outward.
//!
//! Boxes whose corners are all `round` never come here: they keep the
//! elliptical-arc path of `renderer::display_list_replay`.

type P = (f64, f64);

fn add(a: P, b: P) -> P { (a.0 + b.0, a.1 + b.1) }
fn scale(v: P, s: f64) -> P { (v.0 * s, v.1 * s) }
fn sub(to: P, from: P) -> P { (to.0 - from.0, to.1 - from.1) }
fn dot(a: P, b: P) -> f64 { a.0 * b.0 + a.1 * b.1 }
fn cross(a: P, b: P) -> f64 { a.0 * b.1 - a.1 * b.0 }
fn perpendicular(v: P) -> P { (-v.1, v.0) }
fn normalized(v: P) -> P {
    let length = v.0.hypot(v.1);
    if length > 0.0 { scale(v, 1.0 / length) } else { v }
}

fn line_intersection((a0, a1): (P, P), (b0, b1): (P, P)) -> Option<P> {
    let (a, b) = (sub(a1, a0), sub(b1, b0));
    let denominator = cross(a, b);
    if denominator.abs() < 1e-6 {
        return None;
    }
    Some(add(a0, scale(a, cross(sub(b0, a0), b) / denominator)))
}

fn segment_line_intersection((a0, a1): (P, P), (b0, b1): (P, P)) -> Option<P> {
    let (a, b) = (sub(a1, a0), sub(b1, b0));
    let denominator = cross(a, b);
    if denominator.abs() < 1e-6 {
        return None;
    }
    let offset = sub(b0, a0);
    let a_scale = cross(offset, b) / denominator;
    if (0.0..=1.0).contains(&a_scale) {
        return Some(add(a0, scale(a, a_scale)));
    }
    let b_scale = cross(offset, a) / denominator;
    (0.0..=1.0).contains(&b_scale).then(|| add(b0, scale(b, b_scale)))
}

fn half_corner(k: f64) -> f64 {
    let n = 2f64.powf(k.abs());
    let convex = 0.5f64.powf(1.0 / n);
    if k < 0.0 { 1.0 - convex } else { convex }
}

/// CSS Borders 4 §3.9.6 interpolates the normalized half-corner position.
pub(crate) fn interpolate_superellipse(from: f32, to: f32, progress: f32) -> f32 {
    if progress == 0.0 || from == to { return from; }
    if progress == 1.0 { return to; }
    let from = half_corner(f64::from(from));
    let to = half_corner(f64::from(to));
    let sample = from + (to - from) * f64::from(progress);
    if sample <= 0.0 { return f32::NEG_INFINITY; }
    if sample >= 1.0 { return f32::INFINITY; }
    let convex = sample.max(1.0 - sample);
    let curvature = (0.5f64.ln() / convex.ln()).log2() as f32;
    if sample < 0.5 { -curvature } else { curvature }
}

/// The points of one corner of the contour, clockwise from the side before
/// it to the side after it, or `None` for a square corner (the target
/// rectangle's own corner).
#[allow(clippy::too_many_arguments)]
fn corner_points(
    start_radius: f64,
    end_radius: f64,
    start_inset: f64,
    end_inset: f64,
    target_outer: P,
    v3: P,
    v2: P,
    k: f64,
    out: &mut Vec<P>,
) -> bool {
    if start_radius <= 0.0 || end_radius <= 0.0 || k == f64::INFINITY {
        return false;
    }
    let original_outer = add(add(target_outer, scale(v3, -end_inset)), scale(v2, -start_inset));
    let original_start = add(original_outer, scale(v3, end_radius));
    let original_end = add(original_outer, scale(v2, start_radius));
    let control_x = (half_corner(k) / (std::f64::consts::SQRT_2 - 1.0) - std::f64::consts::FRAC_1_SQRT_2)
        .clamp(0.0, 1.0);
    let inset_diff = (end_inset - start_inset).clamp(-start_radius, end_radius);
    if k <= 0.0 && (inset_diff == -start_radius || inset_diff == end_radius) {
        return false;
    }
    let (mut start_control, mut end_control) = (control_x, control_x);
    if inset_diff != 0.0 {
        let delta = (start_radius.powi(2) + end_radius.powi(2) - inset_diff.powi(2)).max(0.0).sqrt();
        let normal_x = end_radius * inset_diff + start_radius * delta;
        let normal_y = -start_radius * inset_diff + end_radius * delta;
        let bevel = start_radius * normal_y / (start_radius * normal_y + end_radius * normal_x);
        start_control = if k < 0.0 { bevel * (2.0 * control_x) } else { 1.0 - (1.0 - bevel) * (2.0 * (1.0 - control_x)) };
        end_control = 2.0 * control_x - start_control;
    }
    let start_unmapped = normalized(((1.0 - start_control) * start_radius, start_control * end_radius));
    let end_unmapped = normalized((end_control * start_radius, (1.0 - end_control) * end_radius));
    let start_normal = add(scale(v3, start_unmapped.0), scale(v2, start_unmapped.1));
    let end_normal = add(scale(v3, end_unmapped.0), scale(v2, end_unmapped.1));
    let mut start = add(original_start, scale(start_normal, start_inset));
    let mut end = add(original_end, scale(end_normal, end_inset));
    let start_tangent = scale(perpendicular(start_normal), -1.0);
    let end_tangent = perpendicular(end_normal);
    let (mut miter_start, mut miter_end) = (start, end);
    if start_inset < 0.0 {
        miter_start = line_intersection((start, add(start, start_tangent)), (add(target_outer, v3), target_outer))
            .unwrap_or(start);
        if k >= 0.0 { start = miter_start; }
    }
    if end_inset < 0.0 {
        miter_end = line_intersection((end, add(end, end_tangent)), (add(target_outer, v2), target_outer))
            .unwrap_or(end);
        if k >= 0.0 { end = miter_end; }
    }
    let height = dot(sub(end, start), v2);
    let outer = add(end, scale(v2, -height));
    let center = add(start, scale(v2, height));
    let map = |x: f64, y: f64, center: P| add(add(center, scale(sub(end, center), x)), scale(sub(start, center), y));
    let self_intersection = (k < 0.0 && start_inset < 0.0 && end_inset < 0.0
        && (-end_inset >= start_radius || -start_inset >= end_radius))
        .then(|| segment_line_intersection((miter_start, start), (miter_end, end)))
        .flatten();
    out.push(miter_start);
    if let Some(point) = self_intersection {
        out.push(point);
    } else if k == f64::NEG_INFINITY {
        out.push(center);
    } else if k.is_finite() && k != 0.0 && k.abs() != 1.0 {
        // Chrome draws a superellipse that is neither round nor a bevel as
        // two cubic Béziers meeting at the 45° point (Blink `path_builder.cc`
        // `ApproximateSuperellipseHalfCornerAsBezierCurve`); WPT's static
        // references (`corner-shape-squircle`, `-superellipse-concave`) are
        // drawn from that curve, so it is followed here (a concave corner is
        // the convex one about the outer point, Blink's `Corner::Inverse`;
        // the oracle script's tangent construction for -1 < K < 0 is not
        // what Chrome or those references draw).
        let curve_center = if k < 0.0 { outer } else { center };
        let [p1, p2, p3] = superellipse_half_corner_bezier(2f64.powf(k.abs()));
        let segments = ((sub(end, start).0.hypot(sub(end, start).1) / 2.0).ceil() as usize).clamp(4, 64);
        let halves = [[(0.0, 1.0), p1, p2, p3], [p3, (p2.1, p2.0), (p1.1, p1.0), (1.0, 0.0)]];
        for (half, controls) in halves.iter().enumerate() {
            for step in usize::from(half > 0)..=segments {
                let t = step as f64 / segments as f64;
                let u = 1.0 - t;
                let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                let point = controls.iter().zip(weights).fold((0.0, 0.0), |sum, (c, w)| add(sum, scale(*c, w)));
                out.push(map(point.0, point.1, curve_center));
            }
        }
    } else if k > 0.0 || k <= -1.0 {
        // round (an ellipse) and scoop (an ellipse about the outer point),
        // sampled by angle with chords of at most about a pixel, so the
        // polygon stays within 1/(8r) px of the arc everywhere. The
        // oracle's pixel-crossing parameters (its `t_arr`) leave chords
        // several pixels long where the arc meets the side, which pulls the
        // contour a quarter pixel inside a plain rounded border there.
        let curve_center = if k < 0.0 { outer } else { center };
        let reach = |to: P| { let v = sub(to, curve_center); v.0.hypot(v.1) };
        let radius = reach(start).max(reach(end));
        let segments = ((radius * std::f64::consts::FRAC_PI_2).ceil() as usize).clamp(4, 1024);
        for step in 0..=segments {
            let angle = step as f64 / segments as f64 * std::f64::consts::FRAC_PI_2;
            out.push(map(angle.sin(), angle.cos(), curve_center));
        }
    }
    out.push(miter_end);
    true
}

/// Blink's fit of half a convex superellipse corner (`curvature` = n >= 1)
/// as one cubic Bézier in the unit corner, from (0, 1) to the 45° point.
fn superellipse_half_corner_bezier(curvature: f64) -> [P; 3] {
    const P: [f64; 7] = [1.2430920942724248, 2.010479023614843, 0.32922901179443753,
        0.2823023142212073, 1.3473704261055421, 2.9149468637949814, 0.9106507102917086];
    let s = curvature.log2();
    let slope = P[0] + (P[6] - P[0]) * 0.5 * (1.0 + (P[5] * (s - P[1])).tanh());
    let base = 1.0 / (1.0 + (-slope * (0.0 - P[1])).exp());
    let logistic = 1.0 / (1.0 + (-slope * (s - P[1])).exp());
    let a = (logistic - base) / (1.0 - base);
    let b = P[2] * (-P[3] * s.powf(P[4])).exp();
    let half = 0.5f64.powf(1.0 / curvature);
    [(a, 1.0), (half - b, half + b), (half, half)]
}

/// Non-zero winding test that also counts points on the boundary.
fn region_holds(region: &[P], outer: P, p: P) -> bool {
    let count = region.len() + 1;
    let at = |i: usize| if i < region.len() { region[i] } else { outer };
    let mut winding = 0i32;
    for i in 0..count {
        let (a, b) = (at(i), at((i + 1) % count));
        let side = cross(sub(b, a), sub(p, a));
        let length = sub(b, a).0.hypot(sub(b, a).1);
        if length < 1e-9 {
            // A repeated vertex: only the point itself is on it.
            if sub(p, a).0.hypot(sub(p, a).1) < 1e-9 { return true; }
            continue;
        }
        if side.abs() <= 1e-6 * length.max(1.0)
            && dot(sub(p, a), sub(b, a)) >= -1e-9 && dot(sub(p, b), sub(a, b)) >= -1e-9 {
            return true;
        }
        if a.1 <= p.1 {
            if b.1 > p.1 && side > 0.0 { winding += 1; }
        } else if b.1 <= p.1 && side < 0.0 {
            winding -= 1;
        }
    }
    winding != 0
}

fn segment_intersection((a0, a1): (P, P), (b0, b1): (P, P)) -> Option<P> {
    let (a, b) = (sub(a1, a0), sub(b1, b0));
    let denominator = cross(a, b);
    if denominator.abs() < 1e-12 {
        return None;
    }
    let offset = sub(b0, a0);
    let (s, t) = (cross(offset, b) / denominator, cross(offset, a) / denominator);
    ((-1e-9..=1.0 + 1e-9).contains(&s) && (-1e-9..=1.0 + 1e-9).contains(&t)).then(|| add(a0, scale(a, s)))
}

/// Adjacent corners whose clip-out regions overlap (concave or large
/// corners meeting along one side, or an inset pushing a scoop's ends past
/// its radius) would fold the joined chains over each other. The inside is
/// the box minus the union of the regions (the oracle clips each one out),
/// so each chain is cut where it enters its neighbour's region.
fn resolve_overlap(a: &mut (Vec<P>, P), b: &mut (Vec<P>, P)) {
    if a.0.len() < 2 && b.0.len() < 2 {
        return;
    }
    // Both cuts are measured against the neighbour's whole region.
    let mut a_keep = a.0.len();
    while a_keep > 1 && b.0.len() > 1 && region_holds(&b.0, b.1, a.0[a_keep - 1]) {
        a_keep -= 1;
    }
    let mut b_cut = 0;
    while b_cut + 1 < b.0.len() && a.0.len() > 1 && region_holds(&a.0, a.1, b.0[b_cut]) {
        b_cut += 1;
    }
    if a_keep == a.0.len() && b_cut == 0 {
        return;
    }
    // Where `a`, leaving its last kept point, crosses `b`'s chain.
    let crossing = (a_keep < a.0.len()).then(|| {
        a.0[a_keep - 1..].windows(2).find_map(|pair|
            b.0.windows(2).find_map(|other| segment_intersection((pair[0], pair[1]), (other[0], other[1]))))
    }).flatten().or_else(|| (b_cut > 0).then(|| {
        a.0.windows(2).find_map(|pair| segment_intersection((pair[0], pair[1]), (b.0[b_cut - 1], b.0[b_cut])))
    }).flatten());
    a.0.truncate(a_keep);
    b.0.drain(..b_cut);
    if let Some(point) = crossing {
        a.0.push(point);
    }
}

/// Clip an open polyline to an axis-aligned rectangle: outside runs drop
/// out and the crossings remain, so a run that leaves and re-enters through
/// one edge continues along it. A chain wholly outside is clamped instead.
fn clip_chain_to_rect(chain: Vec<P>, (left, top, right, bottom): (f64, f64, f64, f64)) -> Vec<P> {
    if chain.iter().all(|p| p.0 >= left - 1e-9 && p.0 <= right + 1e-9 && p.1 >= top - 1e-9 && p.1 <= bottom + 1e-9) {
        return chain;
    }
    let mut points = chain.clone();
    for edge in 0..4 {
        let inside = |p: P| match edge {
            0 => p.0 >= left - 1e-9,
            1 => p.0 <= right + 1e-9,
            2 => p.1 >= top - 1e-9,
            _ => p.1 <= bottom + 1e-9,
        };
        let cut = |a: P, b: P| {
            let t = match edge {
                0 => (left - a.0) / (b.0 - a.0),
                1 => (right - a.0) / (b.0 - a.0),
                2 => (top - a.1) / (b.1 - a.1),
                _ => (bottom - a.1) / (b.1 - a.1),
            };
            add(a, scale(sub(b, a), t))
        };
        let mut next = Vec::with_capacity(points.len() + 2);
        for i in 0..points.len() {
            if i > 0 && inside(points[i - 1]) != inside(points[i]) {
                next.push(cut(points[i - 1], points[i]));
            }
            if inside(points[i]) {
                next.push(points[i]);
            }
        }
        points = next;
    }
    if points.is_empty() {
        return chain.into_iter().map(|p| (p.0.clamp(left, right), p.1.clamp(top, bottom))).collect();
    }
    points
}

/// Clip a polygon to an axis-aligned rectangle (Sutherland–Hodgman).
fn clip_to_rect(points: Vec<P>, (left, top, right, bottom): (f64, f64, f64, f64)) -> Vec<P> {
    let mut polygon = points;
    for edge in 0..4 {
        if polygon.is_empty() {
            break;
        }
        let inside = |p: P| match edge {
            0 => p.0 >= left - 1e-9,
            1 => p.0 <= right + 1e-9,
            2 => p.1 >= top - 1e-9,
            _ => p.1 <= bottom + 1e-9,
        };
        let cut = |a: P, b: P| {
            let t = match edge {
                0 => (left - a.0) / (b.0 - a.0),
                1 => (right - a.0) / (b.0 - a.0),
                2 => (top - a.1) / (b.1 - a.1),
                _ => (bottom - a.1) / (b.1 - a.1),
            };
            add(a, scale(sub(b, a), t))
        };
        let mut next = Vec::with_capacity(polygon.len() + 4);
        for i in 0..polygon.len() {
            let current = polygon[i];
            let previous = polygon[(i + polygon.len() - 1) % polygon.len()];
            match (inside(previous), inside(current)) {
                (true, true) => next.push(current),
                (true, false) => next.push(cut(previous, current)),
                (false, true) => {
                    next.push(cut(previous, current));
                    next.push(current);
                }
                (false, false) => {}
            }
        }
        polygon = next;
    }
    polygon
}

/// The contour of a box with shaped corners, as a clockwise polygon.
///
/// `rect` is the border box `(x, y, w, h)`; `radii_x`/`radii_y` its used
/// (overlap-reduced) border radii and `shapes` its superellipse parameters,
/// both top-left, top-right, bottom-right, bottom-left. `inset` (top, right,
/// bottom, left) moves the contour inward (border widths for the padding
/// edge) or, negative, outward (box-shadow spread, outline offset,
/// overflow-clip-margin).
pub(crate) fn contour(
    rect: (f32, f32, f32, f32),
    radii_x: [f32; 4],
    radii_y: [f32; 4],
    shapes: [f32; 4],
    inset: [f32; 4],
) -> Vec<(f32, f32)> {
    let (x, y, w, h) = (rect.0 as f64, rect.1 as f64, rect.2 as f64, rect.3 as f64);
    let [top, right, bottom, left] = inset.map(|v| v as f64);
    let (l, t, r, b) = (x + left, y + top, x + w - right, y + h - bottom);
    if !(r > l && b > t) || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    // An outset (spread, outline) offsets the curve along its normal, like
    // an inset: WPT's static references (`corner-shape-box-shadow-spread-
    // bevel`, `-elliptical`, `corner-shape-outline-offset-*`, matching Chrome)
    // keep the bevel parallel to the border's. The oracle script's
    // css-backgrounds-3 §7.2 radius adjustment differs only where a radius is
    // below the outset, and those static references do not apply it.
    let radius = |corner: usize| (radii_x[corner].max(0.0) as f64, radii_y[corner].max(0.0) as f64);
    // Each corner's chain, and the region it clips out (the chain closed
    // through the target corner), as in the oracle's `corner_clip_out_path`.
    let corner = |index: usize, inset_x: f64, inset_y: f64, outer: P, v3: P, v2: P, x_first: bool| {
        let (rx, ry) = radius(index);
        let k = shapes[index] as f64;
        let mut chain = Vec::new();
        let drawn = if x_first {
            corner_points(rx, ry, inset_x, inset_y, outer, v3, v2, k, &mut chain)
        } else {
            corner_points(ry, rx, inset_y, inset_x, outer, v3, v2, k, &mut chain)
        };
        if !drawn {
            chain.clear();
            chain.push(outer);
        }
        // The oracle clips each corner to the target rectangle; an inset
        // can push a chain's ends past its edges.
        (clip_chain_to_rect(chain, (l, t, r, b)), outer)
    };
    let mut corners = [
        corner(0, left, top, (l, t), (0.0, 1.0), (1.0, 0.0), true),
        corner(1, right, top, (r, t), (-1.0, 0.0), (0.0, 1.0), false),
        corner(2, right, bottom, (r, b), (0.0, -1.0), (-1.0, 0.0), true),
        corner(3, left, bottom, (l, b), (1.0, 0.0), (0.0, -1.0), false),
    ];
    for index in 0..4 {
        let next = (index + 1) % 4;
        let (a, b) = if next == 0 {
            let (tail, head) = corners.split_at_mut(1);
            (&mut head[2], &mut tail[0])
        } else {
            let (head, tail) = corners.split_at_mut(next);
            (&mut head[index], &mut tail[0])
        };
        resolve_overlap(a, b);
    }
    let points: Vec<P> = corners.into_iter().flat_map(|(chain, _)| chain).collect();
    clip_to_rect(points, (l, t, r, b)).into_iter().map(|(x, y)| (x as f32, y as f32)).collect()
}

/// The contour of `target` (a box edge at or around the border box, such
/// as the overflow clip edge) for a style with shaped corners, from the
/// layout's border box and the style's used border radii. Hit testing reads
/// this; paint calls [`contour`] with the builder's snapped radii.
pub(crate) fn style_contour(
    style: &super::ComputedStyle,
    layout: &super::LayoutBox,
    target: super::Rect,
    root_font_px: f32,
) -> Option<Vec<(f32, f32)>> {
    let shapes = style.corner_shapes()?;
    let border = layout.border_rect;
    if ![target.x, target.y, target.w, target.h].iter().all(|v| v.is_finite()) {
        return None;
    }
    let font_px = style.font_size_px(root_font_px, root_font_px);
    let b = &style.border;
    let rx = [&b.border_top_left_radius, &b.border_top_right_radius,
        &b.border_bottom_right_radius, &b.border_bottom_left_radius]
        .map(|radius| radius.resolve(font_px, border.w, root_font_px));
    let ry = [&b.border_top_left_radius_y, &b.border_top_right_radius_y,
        &b.border_bottom_right_radius_y, &b.border_bottom_left_radius_y]
        .map(|radius| radius.resolve(font_px, border.h, root_font_px));
    let (rx, ry) = super::reduce_shape_box_radii(border.w, border.h, rx, ry);
    let inset = [target.y - border.y, border.right() - target.right(), border.bottom() - target.bottom(),
        target.x - border.x];
    Some(contour((border.x, border.y, border.w, border.h), rx, ry, shapes, inset))
}

/// Non-zero point-in-polygon test for hit testing a [`contour`].
pub(crate) fn contains(polygon: &[(f32, f32)], (px, py): (f32, f32)) -> bool {
    let mut winding = 0i32;
    for i in 0..polygon.len() {
        let (x0, y0) = polygon[i];
        let (x1, y1) = polygon[(i + 1) % polygon.len()];
        let side = (x1 - x0) * (py - y0) - (px - x0) * (y1 - y0);
        if y0 <= py {
            if y1 > py && side > 0.0 { winding += 1; }
        } else if y1 <= py && side < 0.0 {
            winding -= 1;
        }
    }
    winding != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(points: &[(f32, f32)], expected: (f32, f32)) -> bool {
        points.iter().any(|p| (p.0 - expected.0).abs() < 0.01 && (p.1 - expected.1).abs() < 0.01)
    }

    #[test]
    fn bevel_inner_edge_is_the_parallel_offset_line() {
        // WPT corner-shape-bevel-ref: 100px box, 25px radius, 5px border.
        let outer = contour((0.0, 0.0, 100.0, 100.0), [25.0; 4], [25.0; 4], [0.0; 4], [0.0; 4]);
        for p in [(25.0, 0.0), (75.0, 0.0), (100.0, 25.0), (0.0, 75.0)] {
            assert!(near(&outer, p), "{p:?} in {outer:?}");
        }
        let inner = contour((0.0, 0.0, 100.0, 100.0), [25.0; 4], [25.0; 4], [0.0; 4], [5.0; 4]);
        for p in [(27.071, 5.0), (72.929, 5.0), (95.0, 27.071), (5.0, 72.929)] {
            assert!(near(&inner, p), "{p:?} in {inner:?}");
        }
        assert!(contains(&outer, (50.0, 50.0)) && !contains(&outer, (2.0, 2.0)));
    }

    #[test]
    fn overlapping_corner_regions_cut_instead_of_folding() {
        // WPT corner-shape-img-border: the content edge of a 50% scoop meets
        // the notch below it; the band between them stays outside.
        let inner = contour((0.0, 0.0, 200.0, 200.0), [100.0; 4], [100.0; 4],
            [0.0, -1.0, f32::NEG_INFINITY, f32::INFINITY], [20.0; 4]);
        assert!(!contains(&inner, (170.0, 100.0)), "{inner:?}");
        assert!(!contains(&inner, (90.0, 25.0)), "{inner:?}");
        assert!(contains(&inner, (60.0, 120.0)) && contains(&inner, (75.0, 100.0)), "{inner:?}");
        // Round 50% corners meet without losing the shared point.
        let circle = contour((0.0, 0.0, 100.0, 100.0), [50.0; 4], [50.0; 4], [2.0; 4], [0.0; 4]);
        assert!(contains(&circle, (50.0, 50.0)) && contains(&circle, (1.0, 50.0)), "{circle:?}");
    }

    #[test]
    fn outset_bevel_stays_parallel_to_the_border() {
        // WPT corner-shape-outline-offset-bevel-ref: 80px box at 40,40,
        // radius 8px / 30px, outline outer edge 25px out.
        let outer = contour((40.0, 40.0, 80.0, 80.0), [8.0; 4], [30.0; 4], [0.0; 4], [-25.0; 4]);
        // The bevel stays parallel to the border's (8 by 30): its miters on
        // the outset edges, with (136.156, 33.558) on the line between.
        for p in [(131.207, 15.0), (145.0, 66.724)] {
            assert!(near(&outer, p), "{p:?} in {outer:?}");
        }
        assert!(contains(&outer, (136.0, 33.558)) && !contains(&outer, (136.4, 33.558)), "{outer:?}");
    }

    #[test]
    fn notch_and_square_corners() {
        let notch = contour((0.0, 0.0, 100.0, 100.0), [25.0; 4], [25.0; 4], [f32::NEG_INFINITY; 4], [0.0; 4]);
        assert!(near(&notch, (25.0, 25.0)) && !contains(&notch, (10.0, 10.0)));
        let square = contour((0.0, 0.0, 100.0, 100.0), [25.0; 4], [25.0; 4], [f32::INFINITY; 4], [0.0; 4]);
        assert!(contains(&square, (1.0, 1.0)));
        let scoop = contour((0.0, 0.0, 100.0, 100.0), [25.0; 4], [25.0; 4], [-1.0; 4], [0.0; 4]);
        // The scoop's arc is centred on the box corner.
        assert!(!contains(&scoop, (10.0, 10.0)) && contains(&scoop, (20.0, 20.0)));
    }

    #[test]
    fn round_contour_stays_on_the_arc_between_its_points() {
        // Every chord midpoint of a 50px round corner (and its 1px outset,
        // an outline ring's edge) lies within 0.02px of the circle; the
        // pixel-crossing sampling left chords up to a quarter pixel inside
        // next to the sides (WPT `border-shape-outline-auto` against a
        // plain rounded outline).
        for inset in [0.0f32, -1.0, 4.0] {
            let round = contour((0.0, 0.0, 100.0, 100.0), [50.0; 4], [50.0; 4], [1.0; 4], [inset; 4]);
            let radius = 50.0 - inset;
            for i in 0..round.len() {
                let (a, b) = (round[i], round[(i + 1) % round.len()]);
                let middle = ((a.0 + b.0) * 0.5 - 50.0, (a.1 + b.1) * 0.5 - 50.0);
                let off = radius - middle.0.hypot(middle.1);
                assert!(off < 0.02, "inset {inset}: chord {a:?}-{b:?} is {off}px inside");
            }
        }
    }

    #[test]
    fn round_contour_matches_an_ellipse() {
        let round = contour((0.0, 0.0, 100.0, 100.0), [50.0; 4], [50.0; 4], [1.0; 4], [0.0; 4]);
        assert!(contains(&round, (50.0, 1.0)) && !contains(&round, (10.0, 10.0)));
        assert!(contains(&round, (50.0 - 35.0, 50.0 - 35.0)));
    }
}
