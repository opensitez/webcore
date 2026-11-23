//! Keyboard scrolling: the UA default action of the scrolling keys.
//!
//! Arrow keys scroll by a line, PageUp/PageDown/Space (Shift+Space upward) by
//! a page and Home/End to an edge, of the innermost user-scrollable box
//! (`overflow: auto | scroll`) around the focused element, or the last
//! selection point when nothing is focused, that can still move that way,
//! and otherwise of the viewport. The step sizes are UA-defined; these follow
//! Chrome: 40 px a line and 87.5% of the scrollport a page. Line and page
//! steps are relative scrolls (css-scroll-snap-1 §5.2 directional snapping,
//! css-conditional-5 `scrolled`); Home and End are absolute scrolls. As in
//! Chrome, key scrolls animate whatever `scroll-behavior` says (that property
//! governs programmatic scrolls only, css-overflow-3 §5.1): an ease-in-out
//! motion whose duration follows Chrome's inverse-delta curve (12 frames for
//! up to 120 px, 6 frames from 480 px, linear between), and a key pressed
//! while one runs steps from its target, so held keys accumulate. `scroll`
//! fires each frame and `scrollend` when the motion completes. A box with
//! `overscroll-behavior` other than `auto` on the scrolled axis does not
//! chain to its ancestors.

use super::*;
use crate::dom::api::{ScrollBehavior as RequestBehavior, ScrollToOptions};

/// Chrome's `kPixelsPerLineStep`.
const LINE_STEP: f32 = 40.0;
/// Chrome's `kMinFractionToStepWhenPaging`.
const PAGE_FRACTION: f32 = 0.875;

/// Chrome's `ScrollOffsetAnimationCurve` `kInverseDelta` duration: 12 frames
/// at 60 Hz for moves up to 120 px, 6 frames from 480 px, linear between.
pub(crate) fn key_scroll_duration(distance: f32) -> std::time::Duration {
    const RAMP_START: f32 = 120.0;
    const RAMP_END: f32 = 480.0;
    const MIN_FRAMES: f32 = 6.0;
    const MAX_FRAMES: f32 = 12.0;
    let slope = (MIN_FRAMES - MAX_FRAMES) / (RAMP_END - RAMP_START);
    let frames = (MAX_FRAMES + (distance.abs() - RAMP_START) * slope).clamp(MIN_FRAMES, MAX_FRAMES);
    std::time::Duration::from_secs_f32(frames / 60.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyScroll {
    /// A relative line step `(dx, dy)`.
    Line(f32, f32),
    /// A relative vertical page step in the sign's direction.
    Page(f32),
    /// An absolute vertical scroll to the end (`true`) or start edge.
    Edge(bool),
}

fn key_scroll(key_code: u32, shift: bool) -> Option<KeyScroll> {
    Some(match (key_code, shift) {
        (32, shift) => KeyScroll::Page(if shift { -1.0 } else { 1.0 }),
        (33, false) => KeyScroll::Page(-1.0),
        (34, false) => KeyScroll::Page(1.0),
        (35, false) => KeyScroll::Edge(true),
        (36, false) => KeyScroll::Edge(false),
        (37, false) => KeyScroll::Line(-LINE_STEP, 0.0),
        (38, false) => KeyScroll::Line(0.0, -LINE_STEP),
        (39, false) => KeyScroll::Line(LINE_STEP, 0.0),
        (40, false) => KeyScroll::Line(0.0, LINE_STEP),
        _ => return None,
    })
}

/// The target `(x, y)` and relativity of `action` for a scrollport at
/// `(x, y)` with the given ranges and height, or `None` when it cannot move.
fn key_scroll_target(
    action: KeyScroll,
    (x, y): (f32, f32),
    (min_x, max_x): (f32, f32),
    (min_y, max_y): (f32, f32),
    page: f32,
) -> Option<((f32, f32), bool)> {
    let (target, relative) = match action {
        KeyScroll::Line(dx, dy) => ((x + dx, y + dy), true),
        KeyScroll::Page(sign) => ((x, y + sign * (page * PAGE_FRACTION).max(1.0)), true),
        KeyScroll::Edge(end) => ((x, if end { max_y } else { min_y }), false),
    };
    let target = (target.0.clamp(min_x, max_x.max(min_x)), target.1.clamp(min_y, max_y.max(min_y)));
    ((target.0 - x).abs() > 0.01 || (target.1 - y).abs() > 0.01).then_some((target, relative))
}

impl Document {
    /// Run the keyboard-scrolling default for `key_code`. Returns whether a
    /// scroll offset changed.
    pub(crate) fn keyboard_scroll(&mut self, key_code: u32, shift: bool) -> bool {
        let Some(action) = key_scroll(key_code, shift) else { return false; };
        let horizontal = matches!(action, KeyScroll::Line(dx, _) if dx != 0.0);
        let origin = if self.focused_box != 0 {
            self.focused_box
        } else {
            self.editor.caret_box.unwrap_or(0)
        };
        // The origin and its ancestors, outermost first.
        let mut chain = Vec::new();
        if origin != 0 {
            render_path(&self.root, origin, &mut chain);
        }
        let viewport_body = Self::viewport_overflow_body(&self.root);
        for &id in chain.iter().rev() {
            if id == 0
                || id == self.root.node_id
                || viewport_body == Some(id)
                || self.cssom_viewport_scroll_owner(id)
            {
                continue;
            }
            let Some(node) = self.find_webcore(id) else { continue; };
            if !node.style.text.visibility
                || matches!(node.used_display(), Display::None | Display::Contents)
            {
                continue;
            }
            let overflow = if horizontal { node.used_overflow().0 } else { node.used_overflow().1 };
            if !matches!(overflow, Overflow::Auto | Overflow::Scroll) {
                continue;
            }
            let range_x = node.scroll_range_x(node.scrollport_content_width());
            let range_y = node.scroll_range_y(node.scrollport_content_height());
            let current = (node.layout.scroll_left, node.layout.scroll_top);
            let position = self.key_scroll_base(id, current);
            let ranges = if horizontal { (range_x, (position.1, position.1)) }
                else { ((position.0, position.0), range_y) };
            if let Some(((x, y), relative)) =
                key_scroll_target(action, position, ranges.0, ranges.1, node.layout.content_rect.h)
            {
                self.scroll_box_to_impl(id, x, y, relative, RequestBehavior::Smooth);
                if self.retime_key_scroll(id, current) {
                    return true;
                }
                let moved = self.find_webcore(id).is_some_and(|node|
                    node.layout.scroll_left != current.0 || node.layout.scroll_top != current.1);
                if moved {
                    return true;
                }
            }
            let contained = if horizontal {
                node_overscroll(self, id).0
            } else {
                node_overscroll(self, id).1
            };
            if contained {
                return false;
            }
        }
        let locked = if horizontal { self.viewport_x_scroll_locked() } else { self.viewport_y_scroll_locked() };
        if locked {
            return false;
        }
        let (viewport_w, viewport_h) = (self.viewport_w, self.viewport_h);
        let current = (self.scroll_x, self.scroll_y);
        let position = self.key_scroll_base(0, current);
        let range_x = self.viewport_scroll_x_range(viewport_w);
        let range_y = (0.0, (self.cached_scroll_height() - viewport_h).max(0.0));
        let ranges = if horizontal { (range_x, (position.1, position.1)) }
            else { ((position.0, position.0), range_y) };
        let Some(((x, y), relative)) =
            key_scroll_target(action, position, ranges.0, ranges.1, viewport_h)
        else {
            return false;
        };
        let smooth = RequestBehavior::Smooth;
        let changed = if relative {
            self.viewport_scroll_by_with_options(
                ScrollToOptions { left: Some(x - current.0), top: Some(y - current.1), behavior: smooth },
                viewport_w,
                viewport_h,
            )
        } else {
            self.viewport_scroll_to_with_options(
                ScrollToOptions { left: Some(x), top: Some(y), behavior: smooth },
                viewport_w,
                viewport_h,
            )
        };
        self.retime_key_scroll(0, current);
        changed
    }

    /// Where a key scroll of box `id` (0: the viewport) steps from: the
    /// target of a running animated scroll, else the current offset.
    fn key_scroll_base(&self, id: u32, current: (f32, f32)) -> (f32, f32) {
        self.smooth_scrolls.iter()
            .find(|state| state.element_id == id && matches!(state.phase, crate::types::ScrollMotionPhase::Animation))
            .map_or(current, |state| (state.target_x, state.target_y))
    }

    /// Give the motion just started for `id` the key-scroll duration; whether
    /// one is running.
    fn retime_key_scroll(&mut self, id: u32, current: (f32, f32)) -> bool {
        let Some(state) = self.smooth_scrolls.iter_mut()
            .find(|state| state.element_id == id && matches!(state.phase, crate::types::ScrollMotionPhase::Animation))
        else { return false; };
        let distance = (state.target_x - current.0).abs().max((state.target_y - current.1).abs());
        state.duration = key_scroll_duration(distance);
        true
    }
}

/// Push the ids from `node` down to `id` onto `path`; whether `id` was found.
fn render_path(node: &WebCore, id: u32, path: &mut Vec<u32>) -> bool {
    path.push(node.node_id);
    if node.node_id == id || node.children.iter().any(|child| render_path(child, id, path)) {
        return true;
    }
    path.pop();
    false
}

/// Whether `id`'s `overscroll-behavior` stops chaining on each axis.
fn node_overscroll(doc: &Document, id: u32) -> (bool, bool) {
    doc.find_webcore(id).map_or((false, false), |node| {
        (
            node.style.overscroll_behavior_x != OverscrollBehavior::Auto,
            node.style.overscroll_behavior_y != OverscrollBehavior::Auto,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_steps_follow_the_ua_line_and_page_sizes() {
        let range = (0.0, 1000.0);
        assert_eq!(key_scroll_target(KeyScroll::Line(0.0, 40.0), (0.0, 0.0), (0.0, 0.0), range, 200.0),
            Some(((0.0, 40.0), true)));
        assert_eq!(key_scroll_target(KeyScroll::Page(1.0), (0.0, 10.0), (0.0, 0.0), range, 200.0),
            Some(((0.0, 185.0), true)));
        assert_eq!(key_scroll_target(KeyScroll::Edge(true), (0.0, 10.0), (0.0, 0.0), range, 200.0),
            Some(((0.0, 1000.0), false)));
        assert_eq!(key_scroll_target(KeyScroll::Edge(false), (0.0, 0.0), (0.0, 0.0), range, 200.0), None);
        assert_eq!(key_scroll(32, true), Some(KeyScroll::Page(-1.0)));
        assert_eq!(key_scroll(40, true), None);
    }

    #[test]
    fn key_scroll_duration_follows_chromes_inverse_delta_ramp() {
        let ms = |d: f32| (key_scroll_duration(d).as_secs_f32() * 1000.0).round();
        assert_eq!(ms(40.0), 200.0);
        assert_eq!(ms(120.0), 200.0);
        assert_eq!(ms(300.0), 150.0);
        assert_eq!(ms(480.0), 100.0);
        assert_eq!(ms(5000.0), 100.0);
    }
}
