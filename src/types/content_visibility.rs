//! `content-visibility: auto` relevance (css-contain-2 §4.1, §4.2).
//!
//! An auto box skips its contents while it is not relevant to the user. The
//! box starts as not relevant, so a first layout does no work for offscreen
//! contents; `LayoutEngine` then determines relevance from the laid-out
//! geometry and re-lays out the boxes that turned out to be relevant, all in
//! the same `layout()` call. Later, scrolling, focus, caret and top-layer
//! changes re-check only the registered auto boxes and mark the ones that
//! toggled dirty, so the next frame relays out just those subtrees.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;

/// The UA's "proximity to the viewport": a box within half a viewport of the
/// visible area is relevant. Chrome uses the same 50% margin.
pub(crate) const CONTENT_VISIBILITY_VIEWPORT_MARGIN: f32 = 0.5;

/// Inputs other than geometry that decide relevance; a change in any of them
/// requires another check even without scrolling.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ContentVisibilityRelevanceKey {
    scroll: (f32, f32),
    viewport: (f32, f32),
    focused: u32,
    caret: Option<u32>,
    selection: Option<(u32, usize, u32, usize)>,
    top_layer: usize,
    scroll_actions: u64,
    forced: u32,
}

impl Document {
    /// Re-registers every auto box that can be laid out (not inside skipped
    /// contents or display:none) and determines its relevance. Called after
    /// layout. Returns whether any box toggled.
    pub(crate) fn determine_content_visibility_relevance(&mut self) -> bool {
        let previous: std::collections::HashSet<u32> =
            self.content_visibility_auto_ids.drain(..).collect();
        let mut ids = std::mem::take(&mut self.content_visibility_auto_ids);
        collect_auto_boxes(&self.root, &mut ids);
        // Chrome reports the first observation of every auto box as skipped,
        // since that is the state it starts in, before any toggle to relevant.
        for &id in &ids {
            if !previous.contains(&id)
                && self.find_webcore(id).is_some_and(|node| !node.layout.content_visibility_relevant)
            {
                self.content_visibility_events.push((id, true, true));
            }
        }
        self.content_visibility_auto_ids = ids;
        self.content_visibility_key = None;
        self.refresh_content_visibility_relevance()
    }

    /// Re-checks the registered auto boxes when scrolling, focus, the caret or
    /// the top layer changed since the last check. Toggled boxes are marked
    /// dirty for layout; returns whether any toggled.
    pub(crate) fn refresh_content_visibility_relevance(&mut self) -> bool {
        if self.content_visibility_auto_ids.is_empty() {
            return false;
        }
        if self.smooth_scrolls.is_empty() {
            self.content_visibility_smooth_target = 0;
        }
        let key = self.content_visibility_relevance_key();
        if self.content_visibility_key == Some(key) {
            return false;
        }
        self.content_visibility_key = Some(key);
        let mut toggled = false;
        for index in 0..self.content_visibility_auto_ids.len() {
            let id = self.content_visibility_auto_ids[index];
            let Some(node) = self.find_webcore(id) else { continue };
            if node.style.box_.content_visibility != ContentVisibility::Auto
                || !node.content_visibility_applies()
            {
                continue;
            }
            let was_relevant = node.layout.content_visibility_relevant;
            let relevant = self.content_visibility_relevant_to_user(id);
            if relevant == was_relevant {
                continue;
            }
            let Some(node) = self.find_webcore_mut(id) else { continue };
            node.layout.content_visibility_relevant = relevant;
            if relevant {
                // Skipped contents have no current geometry.
                crate::css::cascade::mark_layout_subtree_dirty(node);
            } else {
                crate::dom::mark_layout_dirty(node);
            }
            self.propagate_dirty_layout(id);
            // A second toggle before dispatch restores the reported state.
            match self.content_visibility_events.iter()
                .position(|&(target, _, initial)| target == id && !initial)
            {
                Some(index) => {
                    self.content_visibility_events.remove(index);
                }
                None => self.content_visibility_events.push((id, !relevant, false)),
            }
            toggled = true;
        }
        toggled
    }

    fn content_visibility_relevance_key(&self) -> ContentVisibilityRelevanceKey {
        ContentVisibilityRelevanceKey {
            scroll: (self.scroll_x, self.scroll_y),
            viewport: (self.viewport_w, self.viewport_h),
            focused: self.focused_box,
            caret: self.editor.caret_box,
            selection: self.selection_range_points(),
            top_layer: self.top_layer.len(),
            // Nested scroll containers move their contents without moving the viewport.
            scroll_actions: self.scroll_action_serial.values()
                .fold(0u64, |sum, &serial| sum.wrapping_add(serial)),
            forced: self.content_visibility_forced,
        }
    }

    /// css-contain-2 §4.1 "relevant to the user": on screen (with a margin),
    /// containing focus or the selection, or in the top layer.
    fn content_visibility_relevant_to_user(&self, id: u32) -> bool {
        // css-contain-2 §4.1: every page of a paged (printed) document is
        // presented, so every `auto` box is relevant to the user.
        if self.paged_layout.is_some() { return true; }
        let inclusive = |other: u32| other != 0 && (other == id || self.contains(id, other));
        if inclusive(self.focused_box)
            || inclusive(self.content_visibility_forced)
            || (!self.smooth_scrolls.is_empty() && inclusive(self.content_visibility_smooth_target))
            || self.editor.caret_box.is_some_and(inclusive)
            // Part of the element or its contents is in the selection, even
            // when neither boundary point is inside it.
            || self.selection_range_intersects(id)
            || self.top_layer.iter().any(|&layer| inclusive(layer))
        {
            return true;
        }
        let Some(rect) = self.get_bounding_client_rect(id) else { return false };
        // The intersection counts the box's ink overflow up to its clip edge
        // (paint containment clips there), so an `overflow-clip-margin` keeps
        // a box relevant while its clipped overflow is on screen (Chrome 156;
        // WPT css-overflow `overflow-clip-margin-007/-012`: a 10000px margin
        // around a 100px auto box scrolled 1800px away still paints).
        let rect = self.find_webcore(id).map_or(rect, |node| {
            let root_font_px = self.root_font_px();
            let font_px = node.style.font_size_px(root_font_px, root_font_px);
            let clip = crate::css::overflow_clip_rect_for_node(node, 0.0, 0.0, font_px, root_font_px);
            let border = node.layout.border_rect;
            let (left, top) = ((border.x - clip.x).max(0.0), (border.y - clip.y).max(0.0));
            let (right, bottom) = ((clip.right() - border.right()).max(0.0), (clip.bottom() - border.bottom()).max(0.0));
            crate::types::Rect::new(rect.x - left, rect.y - top, rect.w + left + right, rect.h + top + bottom)
        });
        // The viewport presents the document at its scroll offset clamped to
        // the new scroll range: a page that shrank under its offset is shown
        // scrolled back up (`Renderer::render_in_viewport` clamps), so an
        // auto box judged at the stale offset would paint skipped (WPT
        // `content-visibility-animation-and-scroll`: a 300vh spacer drops to
        // 0px after a `scrollIntoView`; Chrome 156 shows the box).
        let max_y = (Self::scroll_height(&self.root) - self.viewport_h).max(0.0);
        let rect = crate::types::Rect { y: rect.y + (self.scroll_y - max_y).max(0.0), ..rect };
        let (width, height) = (self.viewport_w, self.viewport_h);
        let margin_x = width * CONTENT_VISIBILITY_VIEWPORT_MARGIN;
        let margin_y = height * CONTENT_VISIBILITY_VIEWPORT_MARGIN;
        rect.x <= width + margin_x
            && rect.right() >= -margin_x
            && rect.y <= height + margin_y
            && rect.bottom() >= -margin_y
    }

    /// css-contain-2 §4.1: `scrollIntoView()` on an element inside skipped
    /// `content-visibility:auto` contents makes those ancestors relevant (the
    /// target counts as relevant like a focused element) and defers the
    /// scroll to the end of the next layout, which gives the target geometry.
    /// The document owns no font system, so it cannot lay out synchronously.
    /// Returns whether the scroll was deferred.
    pub(crate) fn defer_scroll_into_skipped_contents(&mut self, id: u32) -> bool {
        let mut skipped = Vec::new();
        let mut current = self.scroll_into_view_parent_id(id);
        while current != 0 {
            let Some(node) = self.find_webcore(current) else { break };
            if node.skips_contents() {
                // `hidden` and other non-relevance skips keep the target unreachable.
                if node.style.box_.content_visibility != ContentVisibility::Auto { return false; }
                skipped.push(current);
            }
            current = self.scroll_into_view_parent_id(current);
        }
        if skipped.is_empty() { return false; }
        for ancestor in skipped {
            let Some(node) = self.find_webcore_mut(ancestor) else { continue };
            node.layout.content_visibility_relevant = true;
            crate::css::cascade::mark_layout_subtree_dirty(node);
            self.propagate_dirty_layout(ancestor);
            match self.content_visibility_events.iter()
                .position(|&(target, _, initial)| target == ancestor && !initial)
            {
                Some(index) => { self.content_visibility_events.remove(index); }
                None => self.content_visibility_events.push((ancestor, false, false)),
            }
        }
        self.content_visibility_forced = id;
        self.content_visibility_key = None;
        true
    }

    /// Runs a scroll deferred by [`Self::defer_scroll_into_skipped_contents`]
    /// once layout gave the target geometry. The target is then on screen,
    /// which keeps its ancestors relevant without the override.
    pub(crate) fn complete_forced_scroll_into_view(&mut self) {
        let id = std::mem::take(&mut self.content_visibility_forced);
        let nearest = std::mem::take(&mut self.content_visibility_forced_nearest);
        if id == 0 { return; }
        self.content_visibility_key = None;
        if self.is_connected(id) {
            // Focus scrolls "if needed" to the nearest edge, as it does for
            // a target outside skipped contents (WPT `content-visibility-064`:
            // the focused box ends at the viewport's bottom, like its
            // reference without `content-visibility`).
            self.scroll_into_view_inner_aligned(id, nearest);
            // A smooth scroll reaches the target only at its end; until
            // then the target keeps its ancestors relevant.
            if !self.smooth_scrolls.is_empty() {
                self.content_visibility_smooth_target = id;
            }
        }
        // The forced relevance ends with the scroll: relevance is determined
        // again at the new offset now, not only when an embedder's event loop
        // next checks it, so a box the scroll left far offscreen is skipped
        // by the next layout before later mutations can resize it (WPT
        // `content-visibility-vs-scrollIntoView-002`: the target lies in the
        // clipped overflow of `#e3`, the scroll clamps to the page end, which
        // leaves `#e3` 9108px above the viewport's 300px proximity margin, and
        // a later `height: auto` on its clipped child must not grow the
        // skipped box).
        self.refresh_content_visibility_relevance();
    }

    pub(crate) fn has_pending_content_visibility_events(&self) -> bool {
        !self.content_visibility_events.is_empty()
    }

    /// Fires `contentvisibilityautostatechange` for boxes whose skipped state
    /// changed since the last update (css-contain-2 §4.1). Layout determines
    /// the change; this event loop step reports it.
    pub(crate) fn dispatch_content_visibility_events(&mut self) {
        for (id, skipped, _) in std::mem::take(&mut self.content_visibility_events) {
            let mut event = crate::dom::events::DomEvent::new("contentvisibilityautostatechange", id);
            event.skipped = skipped;
            self.dispatch_dom_event(&mut event);
        }
    }
}

fn collect_auto_boxes(node: &WebCore, ids: &mut Vec<u32>) {
    if node.used_display() == Display::None {
        return;
    }
    if node.style.box_.content_visibility == ContentVisibility::Auto
        && node.content_visibility_applies()
    {
        ids.push(node.node_id);
    }
    if node.skips_contents() {
        return;
    }
    for child in node.effective_children() {
        collect_auto_boxes(child, ids);
    }
}
