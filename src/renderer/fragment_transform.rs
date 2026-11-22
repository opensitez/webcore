//! Transforms of fragmented boxes (css-break-3 §5): fragmentation comes
//! first, then a transform applies to each fragment on its own, "a
//! transform rotation applied to a fragmented box will calculate a rotation
//! origin for each fragment and independently rotate each fragment around
//! its respective origin". WPT css-break `transform-006`/`-007` draw each
//! fragment rotated around its own `transform-origin`.
//!
//! Nothing is stored: a fragment's reference box and the region of the
//! box's paint that belongs to it are derived from `box_fragments`, which the
//! column flow writes (`layout::block::apply_split_placement_at`). Paint
//! records the box once per fragment, clipped to that fragment's region
//! under its own matrix (`display_list_builder::build_for_box_contents`);
//! hit testing and client rects use the same geometry. Columns that hold
//! only the box's out-of-flow descendants add fragments of their own for
//! paint and hit testing, not for client rects (`fragments`,
//! `LayoutBox::transform_fragments`).
//!
//! Limits: content that overflows a fragment by more than half the gap to
//! the next fragment beside it is drawn with that fragment's neighbour.
//! 3D transforms keep the box whole (`layout::block::transform_keeps_whole`).

use crate::types::{ComputedStyle, Rect, WebCore, WritingMode};

/// How far past the box's fragments a region that is open on a side
/// reaches: far beyond any overflow worth drawing, yet within the
/// rasterizer's fixed-point range once transformed (a clip edge at 1e7
/// rotated through the canvas mis-covered edge pixels).
const OPEN: f32 = 4096.0;

/// The fragments the transform turns around: `box_fragments`, or with
/// out-of-flow descendants past them, `LayoutBox::transform_fragments`
/// (those first, then one per further column the descendants reach,
/// `layout::block::transformed_cb_oof_fragments`).
pub(crate) fn fragments(node: &WebCore) -> &[Rect] {
    let extra = node.layout.transform_fragments();
    if extra.is_empty() { &node.layout.box_fragments } else { extra }
}

/// How many of `fragments` are the box's own: the rest only carry its
/// out-of-flow descendants, with an empty reference box at their top.
fn own_count(node: &WebCore) -> usize {
    node.layout.box_fragments.len().max(1)
}

/// Whether `node` is a box split by a fragmentation context whose 2D
/// transform applies per fragment.
pub(crate) fn applies(node: &WebCore) -> bool {
    let fragments = fragments(node);
    fragments.len() >= 2
        && node.transform_applies() && node.style.has_transform()
        && (node.style.text.writing_mode == WritingMode::HorizontalTB || !node.layout.transform_fragments().is_empty())
        && crate::layout::block::fragmentable_display(node)
        && !crate::layout::block::transform_keeps_whole(node)
        && fragments.len() <= u16::MAX as usize
        && fragments.iter().all(|rect| [rect.x, rect.y, rect.w, rect.h].into_iter().all(f32::is_finite))
}

/// Fragment `k`'s transform reference box: the fragment's border box, or
/// with `transform-box: content-box` that box less the box's padding and
/// border on the sides where it has them (the first fragment's top, the
/// last's bottom: slice decoration, css-break-3 §5.4).
pub(crate) fn reference_rect(node: &WebCore, k: usize) -> Rect {
    let layout = &node.layout;
    let fragment = fragments(node)[k];
    // A column that holds only out-of-flow descendants gets an empty
    // reference at its block-start edge (CSS Break 3, transforms).
    let axis = FragmentAxis::of(&node.style);
    if k >= own_count(node) {
        let mut axes = axis.to_local(fragment);
        axes.h = 0.0;
        return axis.to_physical(axes);
    }
    let reference = crate::types::transform_reference_rect(node);
    let border = layout.border_rect;
    if reference == border { return fragment; }
    let left = reference.x - border.x;
    let right = border.right() - reference.right();
    let top = if k == 0 { reference.y - border.y } else { 0.0 };
    let bottom = if k + 1 == own_count(node) {
        layout.resolved_pad_bottom + layout.resolved_border_bottom
    } else { 0.0 };
    Rect::new(fragment.x + left, fragment.y + top, (fragment.w - left - right).max(0.0),
        (fragment.h - top - bottom).max(0.0))
}

/// The block axis a box fragments along, as a frame where it runs down:
/// `y` for horizontal boxes, physical x for vertical ones (rightward in
/// vertical-lr/sideways-lr, leftward in vertical-rl/sideways-rl; their
/// columns are cut along x by `vertical::layout_block_columns`). Slicing is
/// worked out in that frame and mapped back, so every mode shares one path.
#[derive(Clone, Copy)]
pub(super) enum FragmentAxis { Down, Right, Left }

impl FragmentAxis {
    pub(super) fn of(style: &ComputedStyle) -> Self {
        match style.text.writing_mode {
            crate::types::WritingMode::HorizontalTB => Self::Down,
            crate::types::WritingMode::VerticalLR | crate::types::WritingMode::SidewaysLR => Self::Right,
            crate::types::WritingMode::VerticalRL | crate::types::WritingMode::SidewaysRL => Self::Left,
        }
    }

    pub(super) fn to_local(self, rect: Rect) -> Rect {
        match self {
            Self::Down => rect,
            Self::Right => Rect::new(rect.y, rect.x, rect.h, rect.w),
            Self::Left => Rect::new(rect.y, -rect.right(), rect.h, rect.w),
        }
    }

    pub(super) fn to_physical(self, local: Rect) -> Rect {
        match self {
            Self::Down => local,
            Self::Right => Rect::new(local.y, local.x, local.h, local.w),
            Self::Left => Rect::new(-local.bottom(), local.x, local.h, local.w),
        }
    }
}

/// The part of the plane, before the transform, whose paint belongs to
/// fragment `k`, in layout coordinates: across, halfway to the fragments
/// beside it (their block ranges meet); down, from the fragment's top to the
/// top of a later fragment below it. A side with no such neighbour is open,
/// so no clip edge lies on the box's own edges (a clip there would
/// antialias them twice).
pub(crate) fn region(node: &WebCore, k: usize) -> Rect {
    let axis = FragmentAxis::of(&node.style);
    let fragments = fragments(node);
    let own = axis.to_local(fragments[k]);
    let union = fragments.iter().map(|&fragment| axis.to_local(fragment))
        .fold((f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
        |(x0, y0, x1, y1), rect| (x0.min(rect.x), y0.min(rect.y), x1.max(rect.right()), y1.max(rect.bottom())));
    let (mut left, mut right, mut top, mut bottom) = (union.0 - OPEN, union.2 + OPEN, union.1 - OPEN, union.3 + OPEN);
    let span = |rect: &Rect| (rect.y, rect.bottom().max(rect.y + 0.5));
    let (own_top, own_bottom) = span(&own);
    for (j, other) in fragments.iter().enumerate() {
        if j == k { continue; }
        let other = axis.to_local(*other);
        let (other_top, other_bottom) = span(&other);
        let beside = other_top < own_bottom - 0.01 && own_top < other_bottom - 0.01;
        if beside {
            if other.x > own.x + 0.01 {
                right = right.min((own.right() + other.x) / 2.0);
            } else if other.x < own.x - 0.01 {
                left = left.max((other.right() + own.x) / 2.0);
            }
        } else if other.x < own.right() && own.x < other.right() {
            if other_top >= own_bottom - 0.01 { bottom = bottom.min(other_top); }
            if other_bottom <= own_top + 0.01 { top = top.max(own_top); }
        }
    }
    let right = right.max(left);
    let bottom = bottom.max(top);
    axis.to_physical(Rect::new(left, top, right - left, bottom - top))
}

/// The point (in the box's parent's coordinates, as hit testing has it)
/// mapped into the box's local coordinates through the matrix of the
/// fragment whose region holds it; `matrix` gives a fragment's matrix from
/// its reference box. `None` when no fragment's region holds it.
pub(crate) fn local_point(node: &WebCore, pt: (f32, f32), matrix: impl Fn(&Rect) -> [f32; 6])
    -> Option<(f32, f32)> {
    let candidates: Vec<(usize, (f32, f32))> = (0..fragments(node).len()).filter_map(|k| {
        let m = matrix(&reference_rect(node, k));
        let det = m[0] * m[3] - m[1] * m[2];
        if !det.is_finite() || det.abs() < 1e-6 { return None; }
        let (x, y) = (pt.0 - m[4], pt.1 - m[5]);
        let local = ((m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det);
        let region = region(node, k);
        (local.0 >= region.x && local.0 < region.right() && local.1 >= region.y && local.1 < region.bottom())
            .then_some((k, local))
    }).collect();
    // Open regions overlap once each is turned by its own matrix: a point
    // drawn by one fragment's content may also map into another's region,
    // far from that fragment. The fragment whose own box holds the mapped
    // point wins (WPT css-break `transform-012`: the abspos parts in the
    // columns past the block's only fragment).
    let fragments = fragments(node);
    candidates.iter().find(|(k, local)| fragments[*k].contains(local.0, local.1))
        .or(candidates.first()).map(|&(_, local)| local)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(fragments: Vec<Rect>) -> WebCore {
        let mut node = WebCore::new("div");
        node.layout.border_rect = fragments[0];
        node.layout.box_fragments = fragments;
        node
    }

    #[test]
    fn regions_meet_halfway_between_fragments_and_stop_at_a_later_row() {
        // Two columns 100 wide, 20 apart, then a row below (a spanner
        // between): the first fragment starts 50px down its column.
        let node = boxed(vec![Rect::new(0.0, 50.0, 100.0, 50.0), Rect::new(120.0, 0.0, 100.0, 100.0),
            Rect::new(0.0, 150.0, 100.0, 30.0)]);
        assert_eq!(region(&node, 0), Rect::new(-OPEN, -OPEN, OPEN + 110.0, OPEN + 150.0));
        assert_eq!(region(&node, 1), Rect::new(110.0, -OPEN, OPEN + 110.0, 2.0 * OPEN + 180.0));
        assert_eq!(region(&node, 2), Rect::new(-OPEN, 150.0, 2.0 * OPEN + 220.0, OPEN + 30.0));
    }

    #[test]
    fn stacked_regions_meet_at_shared_edges_in_physical_order() {
        let own = vec![Rect::new(0.0, 100.0, 200.0, 100.0), Rect::new(0.0, 200.0, 200.0, 100.0)];
        let mut node = boxed(own.clone());
        let mut fragments = own;
        fragments.push(Rect::new(0.0, 0.0, 200.0, 100.0));
        fragments.push(Rect::new(0.0, 300.0, 200.0, 100.0));
        node.layout.set_transform_fragments(fragments);
        let first = region(&node, 0);
        let second = region(&node, 1);
        assert_eq!((first.y, first.bottom()), (100.0, 200.0));
        assert_eq!((second.y, second.bottom()), (200.0, 300.0));
        assert_eq!(region(&node, 2).bottom(), 100.0);
        assert_eq!(region(&node, 3).y, 300.0);
    }

    #[test]
    fn a_rotated_fragment_maps_points_through_its_own_origin() {
        let node = boxed(vec![Rect::new(0.0, 50.0, 100.0, 50.0), Rect::new(120.0, 0.0, 100.0, 100.0)]);
        // A translation by the reference box's own x: points of the second
        // fragment map back by 120 + 120.
        let local = local_point(&node, (360.0, 10.0), |rect| [1.0, 0.0, 0.0, 1.0, rect.x, 0.0]);
        assert_eq!(local, Some((240.0, 10.0)));
        // Regions are open outward: a point above and right of the box
        // belongs to the second fragment, up to OPEN past the fragments.
        assert_eq!(local_point(&node, (1120.0, -10.0), |rect| [1.0, 0.0, 0.0, 1.0, rect.x, 0.0]),
            Some((1000.0, -10.0)));
        assert_eq!(local_point(&node, (9000.0, -10.0), |rect| [1.0, 0.0, 0.0, 1.0, rect.x, 0.0]), None);
    }
}
