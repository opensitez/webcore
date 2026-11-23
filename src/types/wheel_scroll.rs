//! Routing a wheel event to the box that should scroll.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── Wheel-event scroll dispatch ──────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WheelScrollResult {
    None,
    Scrolled(u32, (f32, f32)),
    Blocked,
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollSnapContext {
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub root_font_px: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum SnapIntent {
    Absolute,
    /// A relative programmatic scroll (`scrollBy`, keyboard steps, track
    /// clicks): css-scroll-snap-1 §6.1 directional snapping prefers snap
    /// positions past the start in the scroll direction (as Chrome's
    /// direction strategy does), falling back to the nearest one behind.
    Directional,
    WheelActive,
    WheelEnd,
}

#[derive(Clone, Copy)]
struct SnapPoint {
    /// The snap area's node.
    id: u32,
    position: f32,
    area: Rect,
    stop_always: bool,
}

pub(crate) fn abort_smooth_scroll_for(
    scrolls: &mut Vec<SmoothScrollState>,
    element_id: u32,
) -> bool {
    let before = scrolls.len();
    scrolls.retain(|scroll| scroll.element_id != element_id);
    before != scrolls.len()
}

pub(crate) fn interrupt_scroll_animation_for(scrolls: &mut Vec<SmoothScrollState>, element_id: u32) {
    scrolls.retain(|state| state.element_id != element_id
        || matches!(state.phase, ScrollMotionPhase::WheelGesture { .. }));
}

pub(crate) fn wheel_target_path(
    root: &WebCore,
    target: u32,
    indexed_path: Option<&[u32]>,
    path: &mut Vec<usize>,
) -> bool {
    if let Some(indexed_path) = indexed_path {
        let mut node = Some(root);
        for &index in indexed_path {
            node = node.and_then(|node| node.effective_children().get(index as usize));
        }
        if node.is_some_and(|node| node.node_id == target) {
            path.extend(indexed_path.iter().map(|&index| index as usize));
            return true;
        }
    }
    // An unindexed shadow subtree or a changed tree still uses the current
    // effective box tree. Never trust a stale cached path without its ID check.
    fn find(node: &WebCore, target: u32, path: &mut Vec<usize>) -> bool {
        if node.node_id == target {
            return true;
        }
        for (index, child) in node.effective_children().iter().enumerate() {
            path.push(index);
            if find(child, target, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    find(root, target, path)
}

/// Scroll the hit-tested box's innermost scrollable ancestor. Hit testing owns
/// transforms, clipping, stacking and top-layer eligibility; wheel routing must
/// not independently search untransformed layout rectangles.
pub(crate) fn scroll_box_at(
    node: &mut WebCore,
    target_path: &[usize],
    delta_x: f32,
    delta_y: f32,
    context: ScrollSnapContext,
    viewport_root: u32,
    viewport_overflow_body: Option<u32>,
    on_scroll_intent: &mut impl FnMut(u32),
) -> WheelScrollResult {
    if matches!(node.used_display(), Display::None) {
        return WheelScrollResult::None;
    }

    if let Some((&index, rest)) = target_path.split_first()
        && let Some(child) = node.effective_children_mut().get_mut(index)
    {
        let result = scroll_box_at(
            child,
            rest,
            delta_x,
            delta_y,
            context,
            viewport_root,
            viewport_overflow_body,
            on_scroll_intent,
        );
        if result != WheelScrollResult::None {
            return result;
        }
    }

    // The document root and propagated body overflow belong to the viewport,
    // whose offsets and events are owned by Document rather than LayoutBox.
    if node.node_id == viewport_root || viewport_overflow_body == Some(node.node_id) {
        return WheelScrollResult::None;
    }

    // Check whether *this* node is scrollable.
    let overflow = node.used_overflow();
    let can_v = node.style.text.visibility
        && delta_y.abs() > 0.1
        && matches!(overflow.1, Overflow::Scroll | Overflow::Auto)
        && node.layout.scroll_height > node.scrollport_content_height();
    let can_h = node.style.text.visibility
        && delta_x.abs() > 0.1
        && matches!(overflow.0, Overflow::Scroll | Overflow::Auto)
        && node.layout.scroll_width > node.scrollport_content_width();

    if node.style.text.visibility
        && ((delta_y.abs() > 0.1
            && matches!(overflow.1, Overflow::Scroll | Overflow::Auto))
            || (delta_x.abs() > 0.1
                && matches!(overflow.0, Overflow::Scroll | Overflow::Auto)))
    {
        // A gesture at a boundary can chain outward while still interrupting
        // this box's old smooth motion. Report before dispatching scroll events.
        on_scroll_intent(node.node_id);
    }

    let mut scrolled = false;
    let before = (node.layout.scroll_left, node.layout.scroll_top);

    if can_v {
        let (min_scroll, max_scroll) = node.scroll_range_y(node.scrollport_content_height());
        let before = node.layout.scroll_top;
        node.layout.scroll_top = (node.layout.scroll_top - delta_y).clamp(min_scroll, max_scroll);
        if (node.layout.scroll_top - before).abs() > 1e-3 {
            scrolled |= (node.layout.scroll_top - before).abs() > 1e-3;
        }
    }
    if can_h {
        let (min_scroll, max_scroll) = node.scroll_range_x(node.scrollport_content_width());
        let before = node.layout.scroll_left;
        node.layout.scroll_left = (node.layout.scroll_left - delta_x).clamp(min_scroll, max_scroll);
        if (node.layout.scroll_left - before).abs() > 1e-3 {
            scrolled |= (node.layout.scroll_left - before).abs() > 1e-3;
        }
    }

    if scrolled {
        let current = (node.layout.scroll_left, node.layout.scroll_top);
        let snapped = user_scroll_snap_position(node, before, current, node.scrollport_rect(),
            node.scroll_range_x(node.scrollport_content_width()),
            node.scroll_range_y(node.scrollport_content_height()), context, false);
        node.layout.scroll_left = snapped.0;
        node.layout.scroll_top = snapped.1;
        return WheelScrollResult::Scrolled(node.node_id, before);
    }

    // overscroll-behavior: if this element is a scroll container but couldn't
    // scroll (already at boundary), check whether it should swallow the event anyway.
    let is_v_container = matches!(overflow.1, Overflow::Scroll | Overflow::Auto);
    let is_h_container = matches!(overflow.0, Overflow::Scroll | Overflow::Auto);
    if node.style.text.visibility
        && delta_y.abs() > 0.1
        && is_v_container
        && node.style.overscroll_behavior_y != OverscrollBehavior::Auto
    {
        return WheelScrollResult::Blocked; // Contain/None: don't chain to parent.
    }
    if node.style.text.visibility
        && delta_x.abs() > 0.1
        && is_h_container
        && node.style.overscroll_behavior_x != OverscrollBehavior::Auto
    {
        return WheelScrollResult::Blocked;
    }

    WheelScrollResult::None
}

/// Snap the vertical scroll position of `node` to the nearest child snap point,
/// if the element has `scroll-snap-type` with a Y/Both axis.
pub(super) fn apply_scroll_snap_y(node: &mut WebCore, before: f32, context: ScrollSnapContext) {
    node.layout.scroll_top = snapped_scroll_y(node, before, node.layout.scroll_top, context);
}

pub(crate) fn snapped_scroll_y(
    node: &WebCore,
    before: f32,
    current: f32,
    context: ScrollSnapContext,
) -> f32 {
    let range = node.scroll_range_y(node.scrollport_content_height());
    snapped_scroll_y_in_port(
        node,
        before,
        current,
        node.scrollport_rect(),
        range,
        node.layout.scroll_left,
        context,
        programmatic_intent(before, current),
    )
}

/// css-scroll-snap-1 §6.2 re-snapping after layout. Each axis snaps with
/// the other's new offset; when neither axis finds an area visible at the
/// other's current offset (a target off-screen on both axes, WPT
/// `scroll-snap-initial-layout-000`), the x position is chosen without the
/// cross-axis check and kept only if both axes then agree on it.
pub(crate) fn resnapped_scroll_position(node: &WebCore, context: ScrollSnapContext) -> (f32, f32) {
    let (x, y) = (node.layout.scroll_left, node.layout.scroll_top);
    let (min_x, max_x) = node.scroll_range_x(node.scrollport_content_width());
    let (min_y, max_y) = node.scroll_range_y(node.scrollport_content_height());
    let overflow = node.used_overflow();
    let (scroll_x, scroll_y) = (overflow.0.allows_programmatic_scroll(), overflow.1.allows_programmatic_scroll());
    let port = node.scrollport_rect();
    let snap_x = |cross: f32| snapped_scroll_x_in_port(node, x, x, port, (min_x, max_x), cross, context,
        SnapIntent::Absolute).clamp(min_x, max_x);
    let snap_y = |cross: f32| snapped_scroll_y_in_port(node, y, y, port, (min_y, max_y), cross, context,
        SnapIntent::Absolute).clamp(min_y, max_y);
    let new_x = if scroll_x { snap_x(y) } else { x };
    let new_y = if scroll_y { snap_y(new_x) } else { y };
    let writing_mode = node.style.text.writing_mode;
    let both = node.style.scroll_snap_type.snaps_x(writing_mode) && node.style.scroll_snap_type.snaps_y(writing_mode);
    if both && scroll_x && scroll_y && new_x == x && new_y == y {
        let relaxed_x = snap_x(f32::NAN);
        let joint_y = snap_y(relaxed_x);
        if snap_x(joint_y) == relaxed_x {
            return (relaxed_x, joint_y);
        }
    }
    (new_x, new_y)
}

pub(crate) fn snapped_viewport_scroll_y(
    root: &WebCore,
    before: f32,
    current: f32,
    document_height: f32,
    cross_offset: f32,
    context: ScrollSnapContext,
) -> f32 {
    let scrollport = Rect::new(0.0, 0.0, context.viewport_w, context.viewport_h);
    let max_scroll = (document_height - context.viewport_h).max(0.0);
    snapped_scroll_y_in_port(
        root,
        before,
        current,
        scrollport,
        (0.0, max_scroll),
        cross_offset,
        context,
        programmatic_intent(before, current),
    )
}

fn snapped_scroll_y_in_port(
    node: &WebCore,
    before: f32,
    current: f32,
    scrollport: Rect,
    (min_scroll, max_scroll): (f32, f32),
    cross_offset: f32,
    context: ScrollSnapContext,
    intent: SnapIntent,
) -> f32 {
    if !node.style.scroll_snap_type.snaps_y(node.style.text.writing_mode) {
        return current;
    }
    let snapport = snapport_rect(node, scrollport, context);
    let mut selection = SnapSelection::new(before, current);
    for_each_snap_point(node, scrollport, snapport, context, false, |point| {
        let target = point.position.clamp(min_scroll, max_scroll);
        // A NaN cross offset skips the cross-axis check (`resnap_after_layout`).
        let visible = (cross_offset.is_nan() || overlaps(
            point.area.x - cross_offset,
            point.area.right() - cross_offset,
            snapport.x,
            snapport.right(),
        )) && overlaps(
            point.area.y - target,
            point.area.bottom() - target,
            snapport.y,
            snapport.bottom(),
        );
        if visible {
            selection.covers_snapport |= point.area.h > snapport.h
                && point.area.y - current <= snapport.y
                && point.area.bottom() - current >= snapport.bottom();
            selection.consider_for_intent(point, intent);
            if point.area.h > snapport.h {
                consider_covering_position(&mut selection, point,
                    (point.area.y - snapport.y, point.area.bottom() - snapport.bottom()),
                    current, (min_scroll, max_scroll), intent);
            }
        }
    });
    if !selection.has_candidate() { return current; }
    selection.finish_for_intent(snapport.h, node.style.scroll_snap_type.mandatory, intent)
    .clamp(min_scroll, max_scroll)
}

/// css-scroll-snap-1 §6.3: an area larger than the snapport also makes
/// every position where it covers the snapport valid. From outside that
/// range the nearest such position is a candidate (WPT
/// `scroll-snap-writing-mode-000`: an oversized area aligned by its own
/// writing mode settles at its near edge, as in Chrome 155); inside it the
/// `covers_snapport` panning rule applies.
fn consider_covering_position(selection: &mut SnapSelection, point: SnapPoint, (low, high): (f32, f32),
    current: f32, (min_scroll, max_scroll): (f32, f32), intent: SnapIntent)
{
    if !(low <= high) { return; }
    let covering = current.clamp(low, high);
    if covering != current {
        selection.consider_for_intent(SnapPoint { position: covering.clamp(min_scroll, max_scroll), ..point }, intent);
    }
}

/// Programmatic snapping: a request that moved from `before` is directional.
fn programmatic_intent(before: f32, current: f32) -> SnapIntent {
    if before == current { SnapIntent::Absolute } else { SnapIntent::Directional }
}

/// Snap the horizontal scroll position of `node`.
pub(super) fn apply_scroll_snap_x(node: &mut WebCore, before: f32, context: ScrollSnapContext) {
    node.layout.scroll_left = snapped_scroll_x(node, before, node.layout.scroll_left, context);
}

pub(crate) fn snapped_scroll_x(
    node: &WebCore,
    before: f32,
    current: f32,
    context: ScrollSnapContext,
) -> f32 {
    let range = node.scroll_range_x(node.scrollport_content_width());
    snapped_scroll_x_in_port(
        node,
        before,
        current,
        node.scrollport_rect(),
        range,
        node.layout.scroll_top,
        context,
        programmatic_intent(before, current),
    )
}

pub(crate) fn snapped_viewport_scroll_x(
    root: &WebCore,
    before: f32,
    current: f32,
    range: (f32, f32),
    cross_offset: f32,
    context: ScrollSnapContext,
) -> f32 {
    let scrollport = Rect::new(0.0, 0.0, context.viewport_w, context.viewport_h);
    snapped_scroll_x_in_port(
        root,
        before,
        current,
        scrollport,
        range,
        cross_offset,
        context,
        programmatic_intent(before, current),
    )
}

fn snapped_scroll_x_in_port(
    node: &WebCore,
    before: f32,
    current: f32,
    scrollport: Rect,
    (min_scroll, max_scroll): (f32, f32),
    cross_offset: f32,
    context: ScrollSnapContext,
    intent: SnapIntent,
) -> f32 {
    if !node.style.scroll_snap_type.snaps_x(node.style.text.writing_mode) {
        return current;
    }
    let snapport = snapport_rect(node, scrollport, context);
    let mut selection = SnapSelection::new(before, current);
    for_each_snap_point(node, scrollport, snapport, context, true, |point| {
        let target = point.position.clamp(min_scroll, max_scroll);
        let visible = overlaps(
            point.area.x - target,
            point.area.right() - target,
            snapport.x,
            snapport.right(),
        ) && (cross_offset.is_nan() || overlaps(
            point.area.y - cross_offset,
            point.area.bottom() - cross_offset,
            snapport.y,
            snapport.bottom(),
        ));
        if visible {
            selection.covers_snapport |= point.area.w > snapport.w
                && point.area.x - current <= snapport.x
                && point.area.right() - current >= snapport.right();
            selection.consider_for_intent(point, intent);
            if point.area.w > snapport.w {
                consider_covering_position(&mut selection, point,
                    (point.area.x - snapport.x, point.area.right() - snapport.right()),
                    current, (min_scroll, max_scroll), intent);
            }
        }
    });
    if !selection.has_candidate() { return current; }
    selection.finish_for_intent(snapport.w, node.style.scroll_snap_type.mandatory, intent)
    .clamp(min_scroll, max_scroll)
}

pub(crate) fn user_scroll_snap_position(
    node: &WebCore,
    before: (f32, f32),
    current: (f32, f32),
    port: Rect,
    range_x: (f32, f32),
    range_y: (f32, f32),
    context: ScrollSnapContext,
    settled: bool,
) -> (f32, f32) {
    let intent = if settled { SnapIntent::WheelEnd } else { SnapIntent::WheelActive };
    let x = if before.0 == current.0 { current.0 } else {
        snapped_scroll_x_in_port(node, before.0, current.0, port, range_x, current.1, context, intent)
    };
    let y = if before.1 == current.1 { current.1 } else {
        snapped_scroll_y_in_port(node, before.1, current.1, port, range_y, x, context, intent)
    };
    (x, y)
}

fn resolve_snap_length(
    length: &CssLength,
    style: &ComputedStyle,
    basis: f32,
    context: ScrollSnapContext,
) -> f32 {
    let font_px = style.font_size_px(context.root_font_px, context.root_font_px);
    length.resolve_vp(
        font_px,
        basis,
        context.root_font_px,
        context.viewport_w,
        context.viewport_h,
    )
}

fn for_each_snap_area(
    node: &WebCore,
    context: ScrollSnapContext,
    mut visit: impl FnMut(&WebCore, Option<tiny_skia::Transform>),
) {
    let mut pending: Vec<_> = node.children.iter().map(|child| (child, None)).collect();
    while let Some((child, inherited)) = pending.pop() {
        if matches!(child.used_display(), Display::None) {
            continue;
        }
        let transform = if child.transform_applies() && child.style.has_transform() {
            let [a, b, c, d, e, f] =
                crate::renderer::display_list_builder::compute_transform_matrix(
                    &child.style,
                    &transform_reference_rect(child),
                    &TransformCtx {
                        font_px: child
                            .style
                            .font_size_px(context.root_font_px, context.root_font_px),
                        root_font_px: context.root_font_px,
                        viewport_w: context.viewport_w,
                        viewport_h: context.viewport_h,
                    },
                );
            let own = tiny_skia::Transform::from_row(a, b, c, d, e, f);
            Some(inherited.map_or(own, |parent: tiny_skia::Transform| parent.pre_concat(own)))
        } else {
            inherited
        };
        visit(child, transform);
        if !owns_snap_scrollport(child) {
            pending.extend(child.children.iter().map(|child| (child, transform)));
        }
    }
}

/// Whether `node`'s descendants snap in its own scrollport rather than in
/// an ancestor's.
pub(crate) fn owns_snap_scrollport(node: &WebCore) -> bool {
    let scrolls_x = node.layout.scroll_width > node.scrollport_content_width();
    let scrolls_y = node.layout.scroll_height > node.scrollport_content_height();
    let overflow = node.used_overflow();
    matches!(overflow.0, Overflow::Scroll | Overflow::Hidden)
        || matches!(overflow.1, Overflow::Scroll | Overflow::Hidden)
        || overflow.0 == Overflow::Auto && scrolls_x
        || overflow.1 == Overflow::Auto && scrolls_y
}

/// css-conditional-5 `snapped`: per snapping axis of `owner`, the snap area
/// whose snap position the current offset rests on (the nearest unclamped
/// position wins when several clamp to the same offset), recorded into
/// `out` as `SNAP_X`/`SNAP_Y` bits.
pub(crate) fn current_snap_targets(
    owner: &WebCore,
    scrollport: Rect,
    offset: (f32, f32),
    range_x: (f32, f32),
    range_y: (f32, f32),
    context: ScrollSnapContext,
    out: &mut HashMap<u32, u8>,
) {
    use crate::css::scroll_state::{SNAP_X, SNAP_Y};
    let mode = owner.style.text.writing_mode;
    let snap = owner.style.scroll_snap_type;
    let snapport = snapport_rect(owner, scrollport, context);
    for (horizontal, bit) in [(true, SNAP_X), (false, SNAP_Y)] {
        if !(if horizontal { snap.snaps_x(mode) } else { snap.snaps_y(mode) }) { continue; }
        let ((min, max), current) = if horizontal { (range_x, offset.0) } else { (range_y, offset.1) };
        let mut best: Option<(f32, u32)> = None;
        for_each_snap_point(owner, scrollport, snapport, context, horizontal, |point| {
            if !point.position.is_finite() || (point.position.clamp(min, max) - current).abs() > 0.5 { return; }
            let visible = overlaps(point.area.x - offset.0, point.area.right() - offset.0, snapport.x, snapport.right())
                && overlaps(point.area.y - offset.1, point.area.bottom() - offset.1, snapport.y, snapport.bottom());
            let distance = (point.position - current).abs();
            if visible && best.is_none_or(|(nearest, _)| distance < nearest) {
                best = Some((distance, point.id));
            }
        });
        if let Some((_, id)) = best {
            *out.entry(id).or_insert(0) |= bit;
        }
    }
}

fn snap_align_for_axis(
    container: &ComputedStyle,
    child: &ComputedStyle,
    horizontal: bool,
    snap_area_size: f32,
    snapport_size: f32,
) -> ScrollSnapAlignValue {
    let container_vertical = !matches!(container.text.writing_mode, WritingMode::HorizontalTB);
    let align = if horizontal == container_vertical {
        child.scroll_snap_align.block()
    } else {
        child.scroll_snap_align.inline()
    };
    let reference = if snap_area_size > snapport_size {
        child
    } else {
        container
    };
    let start_is_high = if horizontal {
        match reference.text.writing_mode {
            WritingMode::HorizontalTB => reference.text.direction == Direction::RTL,
            WritingMode::VerticalRL | WritingMode::SidewaysRL => true,
            WritingMode::VerticalLR | WritingMode::SidewaysLR => false,
        }
    } else {
        !matches!(reference.text.writing_mode, WritingMode::HorizontalTB)
            && reference.text.direction == Direction::RTL
    };
    if start_is_high {
        match align {
            ScrollSnapAlignValue::Start => ScrollSnapAlignValue::End,
            ScrollSnapAlignValue::End => ScrollSnapAlignValue::Start,
            other => other,
        }
    } else {
        align
    }
}

fn snapport_rect(node: &WebCore, scrollport: Rect, context: ScrollSnapContext) -> Rect {
    let style = &node.style;
    let left = scrollport.x
        + resolve_snap_length(&style.scroll_padding_left, style, scrollport.w, context).max(0.0);
    let top = scrollport.y
        + resolve_snap_length(&style.scroll_padding_top, style, scrollport.h, context).max(0.0);
    let right = (scrollport.right()
        - resolve_snap_length(&style.scroll_padding_right, style, scrollport.w, context).max(0.0))
    .max(left);
    let bottom = (scrollport.bottom()
        - resolve_snap_length(&style.scroll_padding_bottom, style, scrollport.h, context).max(0.0))
    .max(top);
    Rect::new(left, top, right - left, bottom - top)
}

fn snap_area_rect(
    child: &WebCore,
    scrollport: Rect,
    context: ScrollSnapContext,
    transform: Option<tiny_skia::Transform>,
) -> Rect {
    let style = &child.style;
    let mut border = child.layout.border_rect;
    if let Some(transform) = transform {
        // Bound the composed transform once, then apply untransformed outsets.
        border = transformed_rect(border, transform);
    }
    let left =
        border.x - resolve_snap_length(&style.scroll_margin_left, style, scrollport.w, context);
    let top =
        border.y - resolve_snap_length(&style.scroll_margin_top, style, scrollport.h, context);
    let right = border.right()
        + resolve_snap_length(&style.scroll_margin_right, style, scrollport.w, context);
    let bottom = border.bottom()
        + resolve_snap_length(&style.scroll_margin_bottom, style, scrollport.h, context);
    Rect::new(left, top, right - left, bottom - top)
}

fn for_each_snap_point(
    node: &WebCore,
    scrollport: Rect,
    snapport: Rect,
    context: ScrollSnapContext,
    horizontal: bool,
    mut visit: impl FnMut(SnapPoint),
) {
    for_each_snap_area(node, context, |child, transform| {
        if child.style.scroll_snap_align == ScrollSnapAlign::None { return; }
        let area = snap_area_rect(child, scrollport, context, transform);
        let (start, end, port_start, port_end, size, port_size) = if horizontal {
            (area.x, area.right(), snapport.x, snapport.right(), area.w, snapport.w)
        } else {
            (area.y, area.bottom(), snapport.y, snapport.bottom(), area.h, snapport.h)
        };
        let align = snap_align_for_axis(&node.style, &child.style, horizontal, size, port_size);
        let position = match align {
            ScrollSnapAlignValue::Start => start - port_start,
            ScrollSnapAlignValue::End => end - port_end,
            ScrollSnapAlignValue::Center => (start + end - port_start - port_end) * 0.5,
            ScrollSnapAlignValue::None => return,
        };
        visit(SnapPoint {
            id: child.node_id,
            position,
            area,
            stop_always: child.style.scroll_snap_stop.eq_ignore_ascii_case("always"),
        });
    });
}

#[cfg(test)]
fn collect_snap_points_y(
    node: &WebCore,
    scrollport: Rect,
    snapport: Rect,
    context: ScrollSnapContext,
) -> Vec<SnapPoint> {
    let mut points = Vec::new();
    for_each_snap_point(node, scrollport, snapport, context, false, |point| points.push(point));
    points
}

fn overlaps(start: f32, end: f32, port_start: f32, port_end: f32) -> bool {
    start < port_end && end > port_start
}

/// Select during traversal instead of allocating and filtering a candidate list.
struct SnapSelection {
    before: f32,
    current: f32,
    nearest: Option<f32>,
    first_trap: Option<f32>,
    previous: Option<f32>,
    subsequent: Option<f32>,
    covers_snapport: bool,
    /// Directional intent: the nearest position at or behind the start.
    behind: Option<f32>,
}

impl SnapSelection {
    fn new(before: f32, current: f32) -> Self {
        Self { before, current, nearest: None, first_trap: None,
            previous: None, subsequent: None, covers_snapport: false, behind: None }
    }

    fn consider(&mut self, point: SnapPoint) {
        let position = point.position;
        if !position.is_finite() { return; }
        self.record_neighbor(position);
        if self.nearest.is_none_or(|nearest| (position - self.current).abs() < (nearest - self.current).abs()) {
            self.nearest = Some(position);
        }
        if point.stop_always {
            if self.current > self.before && position > self.before && position <= self.current {
                self.first_trap = Some(self.first_trap.map_or(position, |previous| previous.min(position)));
            } else if self.current <= self.before && position < self.before && position >= self.current {
                self.first_trap = Some(self.first_trap.map_or(position, |previous| previous.max(position)));
            }
        }
    }

    fn consider_for_intent(&mut self, point: SnapPoint, intent: SnapIntent) {
        if intent == SnapIntent::WheelEnd
            && ((self.current > self.before && point.position <= self.before)
                || (self.current < self.before && point.position >= self.before))
        {
            if point.position.is_finite() { self.record_neighbor(point.position); }
            return;
        }
        if intent == SnapIntent::Directional
            && ((self.current > self.before && point.position <= self.before + 0.5)
                || (self.current < self.before && point.position >= self.before - 0.5))
        {
            let position = point.position;
            if position.is_finite() {
                self.record_neighbor(position);
                if self.behind.is_none_or(|behind| (position - self.current).abs() < (behind - self.current).abs()) {
                    self.behind = Some(position);
                }
            }
            return;
        }
        self.consider(point);
    }

    fn has_candidate(&self) -> bool {
        self.nearest.is_some() || self.behind.is_some()
    }

    fn record_neighbor(&mut self, position: f32) {
        if position <= self.current {
            self.previous = Some(self.previous.map_or(position, |p| p.max(position)));
        }
        if position >= self.current {
            self.subsequent = Some(self.subsequent.map_or(position, |p| p.min(position)));
        }
    }

    fn finish_for_intent(self, viewport_size: f32, mandatory: bool, intent: SnapIntent) -> f32 {
        if intent == SnapIntent::WheelActive {
            return self.first_trap.unwrap_or(self.current);
        }
        let mut selection = self;
        if selection.nearest.is_none() { selection.nearest = selection.behind; }
        selection.finish(viewport_size, mandatory)
    }

    fn finish(self, viewport_size: f32, mandatory: bool) -> f32 {
        if let Some(trap) = self.first_trap { return trap; }
        if self.covers_snapport
            && self.subsequent.unwrap_or(f32::INFINITY)
                - self.previous.unwrap_or(f32::NEG_INFINITY) > viewport_size
        { return self.current; }
        self.nearest.filter(|nearest| mandatory || (*nearest - self.current).abs() <= viewport_size * 0.5)
            .unwrap_or(self.current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_snap_selection_preserves_direction_stops_ties_and_proximity() {
        for (before, current, candidates, mandatory, expected) in [
            (0.0, 150.0, vec![(100.0, false), (200.0, false)], true, 100.0),
            (0.0, 300.0, vec![(240.0, true), (100.0, true), (300.0, false)], true, 100.0),
            (300.0, 0.0, vec![(100.0, true), (240.0, true), (0.0, false)], true, 240.0),
            (100.0, 100.0, vec![(100.0, true), (200.0, true)], true, 100.0),
            (0.0, 160.0, vec![(100.0, false)], false, 160.0),
            (0.0, 150.0, vec![(100.0, false)], false, 100.0),
            (0.0, 20.0, vec![], true, 20.0),
            (0.0, 20.0, vec![(f32::NAN, true), (f32::INFINITY, true)], true, 20.0),
        ] {
            let mut selection = SnapSelection::new(before, current);
            for (position, stop_always) in candidates {
                selection.consider(SnapPoint { id: 0, position, stop_always, area: Rect::default() });
            }
            assert_eq!(selection.finish(100.0, mandatory), expected);
        }
    }

    #[test]
    fn directional_selection_prefers_positions_past_the_start() {
        for (before, current, candidates, expected) in [
            (-150.0, -190.0, vec![0.0, -150.0, -300.0], -300.0),
            (150.0, 190.0, vec![0.0, 150.0, 300.0], 300.0),
            (0.0, 100.0, vec![0.0, 150.0], 150.0),
            // Nothing ahead: fall back to the nearest behind.
            (300.0, 340.0, vec![0.0, 150.0, 300.0], 300.0),
        ] {
            let mut selection = SnapSelection::new(before, current);
            for position in candidates {
                selection.consider_for_intent(
                    SnapPoint { id: 0, position, stop_always: false, area: Rect::default() },
                    SnapIntent::Directional,
                );
            }
            assert!(selection.has_candidate());
            assert_eq!(selection.finish_for_intent(100.0, true, SnapIntent::Directional), expected);
        }
    }

    #[test]
    fn transformed_snap_bounds_compose_before_bounding_and_apply_outsets_last() {
        let context = ScrollSnapContext {
            viewport_w: 800.0,
            viewport_h: 600.0,
            root_font_px: 16.0,
        };
        let port = Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut container = WebCore::new("div");
        std::sync::Arc::make_mut(&mut container.style).box_.display = Display::Block;
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut container.style),
            "transform",
            "translateY(500px)",
        );
        let mut wrapper = WebCore::new("div");
        std::sync::Arc::make_mut(&mut wrapper.style).box_.display = Display::Block;
        wrapper.layout.border_rect = Rect::new(20.0, 30.0, 80.0, 40.0);
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut wrapper.style),
            "transform",
            "rotate(45deg)",
        );
        let mut target = WebCore::new("div");
        std::sync::Arc::make_mut(&mut target.style).box_.display = Display::Block;
        target.layout.border_rect = wrapper.layout.border_rect;
        for (property, value) in [
            ("transform", "rotate(-45deg)"),
            ("scroll-snap-align", "start"),
            ("scroll-margin", "3px 5px 7px 11px"),
        ] {
            crate::css::apply_property(
                std::sync::Arc::make_mut(&mut target.style),
                property,
                value,
            );
        }
        wrapper.children.push(target);
        container.children.push(wrapper);
        let points = collect_snap_points_y(&container, port, port, context);
        assert_eq!(points.len(), 1);
        let area = points[0].area;
        for (actual, expected) in [
            (area.x, 9.0),
            (area.y, 27.0),
            (area.w, 96.0),
            (area.h, 50.0),
        ] {
            assert!((actual - expected).abs() < 0.01, "{area:?}");
        }

        let wrapper = &mut container.children[0];
        for (property, value) in [("transform", "scale(2)"), ("transform-origin", "0 0")] {
            crate::css::apply_property(
                std::sync::Arc::make_mut(&mut wrapper.style),
                property,
                value,
            );
        }
        wrapper.layout.border_rect = port;
        let target = &mut wrapper.children[0];
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut target.style),
            "transform",
            "translateY(30px)",
        );
        target.layout.border_rect = Rect::new(0.0, 100.0, 80.0, 40.0);
        let points = collect_snap_points_y(&container, port, port, context);
        assert!((points[0].area.y - 257.0).abs() < 0.01);
        assert!((points[0].area.h - 90.0).abs() < 0.01);

        // Non-replaced inlines do not establish transform boxes, even when a
        // transform is declared. Direct nodes have no UA stylesheet applied.
        let wrapper = &mut container.children[0];
        std::sync::Arc::make_mut(&mut wrapper.style).box_.display = Display::Inline;
        std::sync::Arc::make_mut(&mut wrapper.children[0].style).box_.display = Display::Inline;
        let points = collect_snap_points_y(&container, port, port, context);
        assert!((points[0].area.y - 97.0).abs() < 0.01);
        assert!((points[0].area.h - 50.0).abs() < 0.01);
    }

    #[test]
    fn logical_snap_axes_follow_container_writing_mode() {
        let block = ScrollSnapType {
            axis: ScrollSnapAxis::Block,
            mandatory: true,
        };
        let inline = ScrollSnapType {
            axis: ScrollSnapAxis::Inline,
            mandatory: true,
        };
        assert!(block.snaps_y(WritingMode::HorizontalTB));
        assert!(!block.snaps_x(WritingMode::HorizontalTB));
        assert!(inline.snaps_x(WritingMode::HorizontalTB));
        assert!(block.snaps_x(WritingMode::VerticalRL));
        assert!(!block.snaps_y(WritingMode::VerticalRL));
        assert!(inline.snaps_y(WritingMode::VerticalLR));
        assert!(!inline.snaps_x(WritingMode::VerticalLR));
    }

    #[test]
    fn rtl_inline_start_and_end_reverse_horizontal_alignment() {
        let mut container = ComputedStyle::default();
        container.text.direction = Direction::RTL;
        let mut child = ComputedStyle::default();
        child.scroll_snap_align =
            ScrollSnapAlign::two(ScrollSnapAlignValue::None, ScrollSnapAlignValue::Start);
        assert_eq!(
            snap_align_for_axis(&container, &child, true, 50.0, 100.0),
            ScrollSnapAlignValue::End
        );
        child.scroll_snap_align =
            ScrollSnapAlign::two(ScrollSnapAlignValue::None, ScrollSnapAlignValue::End);
        assert_eq!(
            snap_align_for_axis(&container, &child, true, 50.0, 100.0),
            ScrollSnapAlignValue::Start
        );
    }

    #[test]
    fn oversized_snap_area_uses_its_own_direction() {
        let container = ComputedStyle::default();
        let mut child = ComputedStyle::default();
        child.text.direction = Direction::RTL;
        child.scroll_snap_align = ScrollSnapAlign::Start;
        assert_eq!(
            snap_align_for_axis(&container, &child, true, 101.0, 100.0),
            ScrollSnapAlignValue::End
        );
        assert_eq!(
            snap_align_for_axis(&container, &child, true, 100.0, 100.0),
            ScrollSnapAlignValue::Start
        );
    }

    #[test]
    fn vertical_writing_mode_uses_block_direction_for_x_and_inline_direction_for_y() {
        let mut container = ComputedStyle::default();
        container.text.writing_mode = WritingMode::VerticalRL;
        container.text.direction = Direction::RTL;
        let mut child = ComputedStyle::default();
        child.scroll_snap_align =
            ScrollSnapAlign::two(ScrollSnapAlignValue::Start, ScrollSnapAlignValue::End);
        assert_eq!(
            snap_align_for_axis(&container, &child, true, 50.0, 100.0),
            ScrollSnapAlignValue::End
        );
        assert_eq!(
            snap_align_for_axis(&container, &child, false, 50.0, 100.0),
            ScrollSnapAlignValue::Start
        );
    }
}
