//! Per-element scrollbar hit-testing.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;

// The track is opaque, like Chrome's classic rgb(241,241,241) track, so a
// scroller's own background never shows through its scrollbar (WPT
// css-writing-modes `scrollbar-vertical-rl` paints a red background under
// the bar and a blue one in the reference). The browser sets themed colours.
const DEFAULT_SCROLLBAR_COLORS: u64 = u64::from_be_bytes([128,128,128,160,241,241,241,255]);
static SCROLLBAR_COLORS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(DEFAULT_SCROLLBAR_COLORS);

pub(crate) fn set_default_scrollbar_colors(thumb: Color, track: Color) {
    SCROLLBAR_COLORS.store(u64::from_be_bytes([thumb.r,thumb.g,thumb.b,thumb.a,track.r,track.g,track.b,track.a]), std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn default_scrollbar_colors() -> (Color, Color) {
    let [r,g,b,a,tr,tg,tb,ta] = SCROLLBAR_COLORS.load(std::sync::atomic::Ordering::Relaxed).to_be_bytes();
    (Color::rgba(r,g,b,a), Color::rgba(tr,tg,tb,ta))
}

// ─── Per-element scrollbar hit-test ──────────────────────────────────────────

pub(crate) fn viewport_scrollbar_thumb(
    track_h: f32,
    visible_h: f32,
    document_h: f32,
    scroll_y: f32,
) -> (f32, f32, f32) {
    if track_h <= 0.0 || visible_h <= 0.0 || document_h <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let thumb_h = (track_h * visible_h / document_h.max(visible_h))
        .max(20.0)
        .min(track_h);
    let travel = (track_h - thumb_h).max(0.0);
    let max_scroll = (document_h - visible_h).max(0.0);
    let thumb_y = if max_scroll > 0.0 {
        scroll_y.clamp(0.0, max_scroll) * travel / max_scroll
    } else {
        0.0
    };
    let scroll_per_px = if travel > 0.0 {
        max_scroll / travel
    } else {
        0.0
    };
    (thumb_h, thumb_y, scroll_per_px)
}

#[cfg(test)]
mod tests {
    use super::viewport_scrollbar_thumb;

    #[test]
    fn viewport_thumb_stays_inside_short_tracks() {
        for scroll_y in [0.0, 5.0, 10.0] {
            let (height, y, per_pixel) = viewport_scrollbar_thumb(12.0, 12.0, 22.0, scroll_y);
            assert_eq!((height, y, per_pixel), (12.0, 0.0, 0.0));
        }
        assert_eq!(
            viewport_scrollbar_thumb(0.0, 0.0, 0.0, 0.0),
            (0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn viewport_thumb_position_and_drag_scale_share_geometry() {
        let (height, y, per_pixel) = viewport_scrollbar_thumb(200.0, 200.0, 800.0, 300.0);
        assert_eq!(height, 50.0);
        assert_eq!(y, 75.0);
        assert_eq!(per_pixel, 4.0);
    }
}

/// Walk the box tree and hit-test per-element scrollbars.
///
/// `sx`/`sy` are the accumulated scroll offsets for this node's ancestors,
/// matching the renderer's coordinate system (`draw_scrollbars(node, pixmap, sx, sy)`).
/// Screen-space position of a node's content area: `cx = cr.x - sx`, `cy = cr.y - sy`.
///
/// Recurses depth-first (children first) so the innermost scrollable element wins.
/// On hit: optionally jump-scrolls and returns the drag and its offset change.
pub(crate) struct ScrollbarHit {
    /// `None` for a press in the scroll corner, which nothing drags.
    pub drag: Option<ScrollbarDrag>,
    pub scrolled: bool,
    /// The track click's `(dx, dy)` jump, a relative scroll.
    pub moved: (f32, f32),
}

pub(crate) fn scrollbar_hit_test(
    node: &mut WebCore,
    screen_x: f32,
    screen_y: f32,
    sx: f32,
    sy: f32,
    sticky_offsets: &std::collections::HashMap<u32, (f32, f32)>,
) -> Option<ScrollbarHit> {
    if matches!(node.used_display(), Display::None) {
        return None;
    }

    let offset = sticky_offsets
        .get(&node.node_id)
        .copied()
        .unwrap_or_default();
    let (sx, sy) = (sx - offset.0, sy - offset.1);
    // Children are rendered with the parent's scroll added.
    let child_sx = sx + node.layout.scroll_left;
    let child_sy = sy + node.layout.scroll_top;

    for child in node.children.iter_mut() {
        if let Some(hit) = scrollbar_hit_test(
            child,
            screen_x,
            screen_y,
            child_sx,
            child_sy,
            sticky_offsets,
        ) {
            return Some(hit);
        }
    }

    let cr = node.layout.content_rect;
    let pr = node.layout.padding_rect;
    let prx = pr.x - sx;
    let pry = pr.y - sy;

    let overflow = node.used_overflow();
    let show_v = overflow.1 == Overflow::Scroll
        || (overflow.1 == Overflow::Auto && node.layout.scroll_height > node.vertical_overflow_threshold());
    let scrollport_w = node.scrollport_content_width();
    let show_h = overflow.0 == Overflow::Scroll
        || (overflow.0 == Overflow::Auto && node.layout.scroll_width > scrollport_w);
    let sbw = node.style.scrollbar_width_px();
    let bar_left = node.style.vertical_scrollbar_on_left();
    if show_v && sbw > 0.0 {
        // Scrollbar is at the right edge of the padding box, or the left
        // for horizontal `rtl` (matches `build_element_scrollbar`).
        let track_x = if bar_left { prx } else { prx + pr.w - sbw };
        let track_h = (pr.h - if show_h { sbw } else { 0.0 }).max(0.0);
        if track_h > 0.0
            && screen_x >= track_x
            && screen_x < track_x + sbw
            && screen_y >= pry
            && screen_y < pry + track_h
        {
            let scrollable_h = node.layout.scroll_height.max(cr.h) + (pr.h - cr.h).max(0.0);
            let thumb_h = (track_h * pr.h / scrollable_h).max(20.0).min(track_h);
            let (min_s, max_s) = node.scroll_range_y(node.scrollport_content_height());
            let scroll_per_px = if track_h - thumb_h > 0.0 {
                (max_s - min_s) / (track_h - thumb_h)
            } else {
                0.0
            };
            let thumb_y = if max_s > min_s {
                (node.layout.scroll_top - min_s) * (track_h - thumb_h) / (max_s - min_s)
            } else {
                0.0
            };
            let local_y = screen_y - pry;
            let before = node.layout.scroll_top;

            // Jump-scroll if click is outside the thumb.
            if !(local_y >= thumb_y && local_y < thumb_y + thumb_h) {
                let new_thumb_y = (local_y - thumb_h * 0.5).clamp(0.0, track_h - thumb_h);
                node.layout.scroll_top = (min_s + new_thumb_y * scroll_per_px).clamp(min_s, max_s);
            }

            return Some(ScrollbarHit {
                drag: Some(ScrollbarDrag {
                    kind: ScrollbarDragKind::ElementVertical(node.node_id),
                    start_mouse_x: screen_x,
                    start_mouse_y: screen_y,
                    start_scroll: node.layout.scroll_top,
                    scroll_per_px,
                }),
                scrolled: (node.layout.scroll_top - before).abs() > 0.01,
                moved: (0.0, node.layout.scroll_top - before),
            });
        }
    }

    if show_h && sbw > 0.0 {
        let (left_gutter, right_gutter) = node.style.scrollbar_gutter_edges(show_v);
        let track_x = prx + if left_gutter { sbw } else { 0.0 };
        let track_w =
            (pr.w - if left_gutter { sbw } else { 0.0 } - if right_gutter { sbw } else { 0.0 })
                .max(0.0);
        let track_y = pry + pr.h - sbw;
        if track_w > 0.0
            && screen_x >= track_x
            && screen_x < track_x + track_w
            && screen_y >= track_y
            && screen_y < track_y + sbw
        {
            let scrollable_w =
                node.layout.scroll_width.max(scrollport_w) + (track_w - scrollport_w).max(0.0);
            let thumb_w = (track_w * track_w / scrollable_w).max(20.0).min(track_w);
            let (min_s, max_s) = node.scroll_range_x(scrollport_w);
            let scroll_per_px = if track_w - thumb_w > 0.0 {
                (max_s - min_s) / (track_w - thumb_w)
            } else {
                0.0
            };
            let thumb_x = if max_s > min_s {
                (node.layout.scroll_left - min_s) * (track_w - thumb_w) / (max_s - min_s)
            } else {
                0.0
            };
            let local_x = screen_x - track_x;
            let before = node.layout.scroll_left;

            if !(local_x >= thumb_x && local_x < thumb_x + thumb_w) {
                let new_thumb_x = (local_x - thumb_w * 0.5).clamp(0.0, track_w - thumb_w);
                node.layout.scroll_left = (min_s + new_thumb_x * scroll_per_px).clamp(min_s, max_s);
            }

            return Some(ScrollbarHit {
                drag: Some(ScrollbarDrag {
                    kind: ScrollbarDragKind::ElementHorizontal(node.node_id),
                    start_mouse_x: screen_x,
                    start_mouse_y: screen_y,
                    start_scroll: node.layout.scroll_left,
                    scroll_per_px,
                }),
                scrolled: (node.layout.scroll_left - before).abs() > 0.01,
                moved: (node.layout.scroll_left - before, 0.0),
            });
        }
    }

    // The scroll corner where both bars meet (css-overflow-3 §3) belongs to
    // the scroller's controls, not its content: Blink hit-tests it as the
    // scroll corner part and starts no drag, and the content it covers is
    // clipped away under it. Consume the press without a drag.
    if show_v && show_h && sbw > 0.0 {
        let corner_x = if bar_left { prx } else { prx + pr.w - sbw };
        let corner_y = pry + pr.h - sbw;
        if screen_x >= corner_x && screen_x < corner_x + sbw && screen_y >= corner_y && screen_y < corner_y + sbw {
            return Some(ScrollbarHit { drag: None, scrolled: false, moved: (0.0, 0.0) });
        }
    }

    None
}
