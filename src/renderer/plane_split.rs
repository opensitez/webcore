//! css-transforms-2 §6 "3D rendering contexts": participants are rendered in
//! depth order, and planes that intersect are split along their line of
//! intersection so that each piece is ordered on its own (Newell's algorithm,
//! as WPT `transform3d-sorting-006` and `ttwf-css-3d-polygon-cycle` require).
//! This orders the planes with a BSP tree in the context's projected space
//! (x/w, y/w, z/w; the viewer looks down -z, so larger z is nearer).
//!
//! A piece is described by half-planes in the participant's own (local,
//! unprojected) coordinates: `a·u + b·v + c >= 0`. Because the plane matrix
//! is projective, the side of a splitting plane a local point lies on is
//! the sign of a function linear in (u, v) wherever w > 0, so the clip is a
//! straight line in the participant's frame, applied before its warp. Only
//! the participant's border box decides where it lies; content overflowing
//! the box is ordered with it and clipped by the same lines.

use crate::types::{Matrix4, Rect};

pub(crate) type Point3 = [f32; 3];
/// `a·u + b·v + c >= 0` in a participant's local coordinates.
pub(crate) type HalfPlane = [f32; 3];

/// Distances below this (in projected CSS pixels) count as on the plane.
const PLANE_EPSILON: f32 = 0.01;
/// Larger contexts keep the centre-depth sort (a BSP is quadratic at worst).
pub(crate) const MAX_SPLIT_PARTICIPANTS: usize = 64;

/// One participant (or a piece of one) to order.
#[derive(Clone, Debug)]
pub(crate) struct PlaneFragment {
    /// The caller's index of the participant.
    pub(crate) entry: usize,
    /// The local-to-projective plane matrix (column-major, w > 0 in front).
    pub(crate) matrix: Matrix4,
    /// The piece's outline in projected space.
    pub(crate) polygon: Vec<Point3>,
    /// Its plane (unit normal, offset): `n·p + d = 0`; `None` when the box
    /// has no area, so it is ordered by its centroid and never splits others.
    pub(crate) plane: Option<(Point3, f32)>,
    /// Whether it may be cut. A participant extending the context holds
    /// planes of its own, which a cut along its plane would not respect.
    pub(crate) splittable: bool,
    /// The half-planes that select this piece of the participant.
    pub(crate) clips: Vec<HalfPlane>,
}

fn sub(a: Point3, b: Point3) -> Point3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn dot(a: Point3, b: Point3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

/// `m · (u, v, 0, 1)` divided by w, or `None` at or behind the viewer.
pub(crate) fn project(m: &Matrix4, u: f32, v: f32) -> Option<Point3> {
    let w = m[3] * u + m[7] * v + m[15];
    if !(w > 1e-4) {
        return None;
    }
    let p = [(m[0] * u + m[4] * v + m[12]) / w, (m[1] * u + m[5] * v + m[13]) / w,
        (m[2] * u + m[6] * v + m[14]) / w];
    p.iter().all(|c| c.is_finite()).then_some(p)
}

/// The fragment of a participant whose plane matrix is `matrix` and whose
/// reference box is `rect` (local coordinates), or `None` when part of the
/// box lies at or behind the viewer.
pub(crate) fn fragment(entry: usize, matrix: Matrix4, rect: Rect, splittable: bool) -> Option<PlaneFragment> {
    let polygon = [(rect.x, rect.y), (rect.right(), rect.y), (rect.right(), rect.bottom()), (rect.x, rect.bottom())]
        .iter().map(|&(u, v)| project(&matrix, u, v)).collect::<Option<Vec<_>>>()?;
    let plane = plane_of(&polygon);
    Some(PlaneFragment { entry, matrix, polygon, plane, splittable, clips: Vec::new() })
}

/// The plane through a polygon (Newell's method), unit normal.
pub(crate) fn plane_of(polygon: &[Point3]) -> Option<(Point3, f32)> {
    let mut n = [0.0f32; 3];
    for (i, a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let length = dot(n, n).sqrt();
    if !(length > 1e-3) {
        return None;
    }
    let n = [n[0] / length, n[1] / length, n[2] / length];
    let centroid = centroid(polygon);
    Some((n, -dot(n, centroid)))
}

fn centroid(polygon: &[Point3]) -> Point3 {
    let count = polygon.len().max(1) as f32;
    let sum = polygon.iter().fold([0.0; 3], |s, p| [s[0] + p[0], s[1] + p[1], s[2] + p[2]]);
    [sum[0] / count, sum[1] / count, sum[2] / count]
}

/// The local half-plane of `m`'s plane on the side of `(n, d)` that `sign`
/// selects (positive: `n·p + d >= 0`).
pub(crate) fn local_half_plane(m: &Matrix4, (n, d): (Point3, f32), sign: f32) -> HalfPlane {
    let column = |c: usize| n[0] * m[c * 4] + n[1] * m[c * 4 + 1] + n[2] * m[c * 4 + 2] + d * m[c * 4 + 3];
    [sign * column(0), sign * column(1), sign * column(3)]
}

/// Cuts a convex polygon by a plane into its front (`n·p + d >= 0`) and back.
fn split_polygon(polygon: &[Point3], (n, d): (Point3, f32)) -> (Vec<Point3>, Vec<Point3>) {
    let (mut front, mut back) = (Vec::new(), Vec::new());
    for (i, &a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        let (da, db) = (dot(n, a) + d, dot(n, b) + d);
        if da >= 0.0 { front.push(a); }
        if da <= 0.0 { back.push(a); }
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            let t = da / (da - db);
            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
            front.push(p);
            back.push(p);
        }
    }
    (front, back)
}

enum Side { Front, Back, On, Both }

fn classify(fragment: &PlaneFragment, (n, d): (Point3, f32)) -> Side {
    let (mut front, mut back) = (false, false);
    for &p in &fragment.polygon {
        let distance = dot(n, p) + d;
        front |= distance > PLANE_EPSILON;
        back |= distance < -PLANE_EPSILON;
    }
    match (front, back) {
        (true, true) => Side::Both,
        (true, false) => Side::Front,
        (false, true) => Side::Back,
        (false, false) => Side::On,
    }
}

/// Which side of `plane` a fragment lies on: `Less` behind (all of it on
/// the negative side), `Greater` in front or on it, `Equal` across it.
pub(crate) fn side_of(fragment: &PlaneFragment, plane: (Point3, f32)) -> std::cmp::Ordering {
    match classify(fragment, plane) {
        Side::Back => std::cmp::Ordering::Less,
        Side::Front | Side::On => std::cmp::Ordering::Greater,
        Side::Both => std::cmp::Ordering::Equal,
    }
}

/// Keeps the part of a fragment on one side of `plane` (`sign` positive:
/// `n·p + d >= 0`).
pub(crate) fn restrict(fragment: &mut PlaneFragment, plane: (Point3, f32), sign: f32) {
    let (front, back) = split_polygon(&fragment.polygon, plane);
    fragment.polygon = if sign >= 0.0 { front } else { back };
    fragment.clips.push(local_half_plane(&fragment.matrix, plane, sign));
}

/// Appends `fragments` to `out` back to front. Coplanar pieces keep their
/// given (tree) order.
pub(crate) fn order_back_to_front(fragments: Vec<PlaneFragment>, out: &mut Vec<PlaneFragment>) {
    let Some(root_index) = fragments.iter().position(|fragment| fragment.plane.is_some()) else {
        // No plane left to split by: order by centroid depth (stable).
        let mut fragments = fragments;
        fragments.sort_by(|a, b| centroid(&a.polygon)[2].total_cmp(&centroid(&b.polygon)[2]));
        out.extend(fragments);
        return;
    };
    let plane = fragments[root_index].plane.unwrap();
    let (mut front, mut back, mut on) = (Vec::new(), Vec::new(), Vec::new());
    for (index, fragment) in fragments.into_iter().enumerate() {
        if index == root_index {
            on.push(fragment);
            continue;
        }
        match classify(&fragment, plane) {
            Side::Front => front.push(fragment),
            Side::Back => back.push(fragment),
            Side::On => on.push(fragment),
            Side::Both if fragment.splittable && fragment.plane.is_some() => {
                let (front_polygon, back_polygon) = split_polygon(&fragment.polygon, plane);
                let mut back_piece = fragment.clone();
                back_piece.clips.push(local_half_plane(&fragment.matrix, plane, -1.0));
                back_piece.polygon = back_polygon;
                let mut front_piece = fragment;
                front_piece.clips.push(local_half_plane(&front_piece.matrix, plane, 1.0));
                front_piece.polygon = front_polygon;
                back.push(back_piece);
                front.push(front_piece);
            }
            Side::Both => {
                if dot(plane.0, centroid(&fragment.polygon)) + plane.1 >= 0.0 {
                    front.push(fragment);
                } else {
                    back.push(fragment);
                }
            }
        }
    }
    // The viewer is on the front side when the normal points toward +z.
    let (first, second) = if plane.0[2] >= 0.0 { (back, front) } else { (front, back) };
    order_back_to_front(first, out);
    // Coplanar pieces: tree order (the root came first in the input order).
    out.extend(on);
    order_back_to_front(second, out);
}

/// The polygon a piece's half-planes leave of a large square, in local
/// coordinates, or `None` when nothing is left. An empty `clips` is no clip.
pub(crate) fn clip_polygon(clips: &[HalfPlane]) -> Option<Vec<(f32, f32)>> {
    const FAR: f32 = 1.0e5;
    let mut polygon = vec![(-FAR, -FAR), (FAR, -FAR), (FAR, FAR), (-FAR, FAR)];
    for &[a, b, c] in clips {
        let inside = |p: (f32, f32)| a * p.0 + b * p.1 + c;
        let mut next = Vec::with_capacity(polygon.len() + 1);
        for (i, &p) in polygon.iter().enumerate() {
            let q = polygon[(i + 1) % polygon.len()];
            let (dp, dq) = (inside(p), inside(q));
            if dp >= 0.0 { next.push(p); }
            if (dp > 0.0 && dq < 0.0) || (dp < 0.0 && dq > 0.0) {
                let t = dp / (dp - dq);
                next.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
            }
        }
        polygon = next;
        if polygon.len() < 3 {
            return None;
        }
    }
    Some(polygon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotate_y(degrees: f32, cx: f32) -> Matrix4 {
        // T(cx) · rotateY · T(-cx), column-major.
        let (s, c) = degrees.to_radians().sin_cos();
        [c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, cx - c * cx, 0.0, s * cx, 1.0]
    }

    /// Two planes crossing at x = 50 (css-transform-3d-transform-style's
    /// geometry): each is split there and the halves interleave.
    #[test]
    fn crossing_planes_split_along_their_intersection() {
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let a = fragment(0, rotate_y(-60.0, 50.0), rect, true).unwrap();
        let b = fragment(1, rotate_y(60.0, 50.0), rect, true).unwrap();
        let mut out = Vec::new();
        order_back_to_front(vec![a, b], &mut out);
        let order: Vec<(usize, usize)> = out.iter().map(|f| (f.entry, f.clips.len())).collect();
        assert_eq!(order, [(1, 1), (0, 0), (1, 1)], "{out:?}");
        // The first piece of plane 1 is its right half (behind plane 0).
        let [a, _, c] = out[0].clips[0];
        assert!(a * 90.0 + c > 0.0 && a * 10.0 + c < 0.0, "{:?}", out[0].clips);
        let polygon = clip_polygon(&out[0].clips).unwrap();
        assert!(polygon.iter().all(|p| p.0 >= 49.9), "{polygon:?}");
    }

    /// Parallel planes order by depth; coplanar ones keep their order.
    #[test]
    fn parallel_and_coplanar_planes_keep_painters_order() {
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let at = |z: f32| { let mut m = crate::types::MATRIX4_IDENTITY; m[14] = z; m };
        let fragments = vec![fragment(0, at(10.0), rect, true).unwrap(), fragment(1, at(-10.0), rect, true).unwrap(),
            fragment(2, at(10.0), rect, true).unwrap(), fragment(3, at(0.0), rect, true).unwrap()];
        let mut out = Vec::new();
        order_back_to_front(fragments, &mut out);
        assert_eq!(out.iter().map(|f| f.entry).collect::<Vec<_>>(), [1, 3, 0, 2]);
        assert!(out.iter().all(|f| f.clips.is_empty()));
    }
}
