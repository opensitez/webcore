//! Scrollbar dragging and wheel scrolling.

#![allow(unused_imports)]
use crate::renderer::raster_guard::CheckedInvert;
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;

/// How long a wheel or trackpad scroll target must stay quiet before its
/// scroll is complete and `scrollend` fires.
pub(crate) const USER_SCROLL_END_QUIET_PERIOD: std::time::Duration =
    std::time::Duration::from_millis(120);

impl Document {
    pub(crate) fn queue_scroll_event(&mut self, id: u32) {
        // css-conditional-5: a scroll that changes any scroll-state
        // container's snapshot (its own scrollable/scrolled state, or a
        // descendant's stuck/snapped state) re-evaluates `scroll-state()`.
        if crate::css::scroll_state::refresh(self) {
            self.style_dirty = true;
        }
        if !self.pending_scroll_events.contains(&id) {
            self.pending_scroll_events.push(id);
        }
    }

    pub(crate) fn pending_horizontal_input_scrolls(&self) -> impl Iterator<Item = u32> + '_ {
        self.pending_scroll_events.iter().copied().filter(move |&id| {
            id != 0 && self.find_webcore(id).is_some_and(crate::renderer::is_horizontal_text_input)
        })
    }

    pub(crate) fn has_pending_scroll_events(&self) -> bool {
        !self.pending_scroll_events.is_empty() || !self.pending_scrollend_events.is_empty()
            || self.has_pending_content_visibility_events()
    }

    /// CSSOM View "scroll completed": append the target to the pending
    /// scrollend targets. Callers only report scrolls that changed offsets,
    /// because a scroll that moves nothing fires no scrollend.
    pub(crate) fn queue_scrollend_event(&mut self, id: u32) {
        self.user_scroll_end_deadlines.retain(|&(target, _)| target != id);
        if !self.pending_scrollend_events.contains(&id) {
            self.pending_scrollend_events.push(id);
        }
    }

    /// An instant scroll that changed offsets completes immediately: its
    /// scroll and scrollend events fire in the same scroll steps.
    pub(crate) fn queue_completed_scroll(&mut self, id: u32) {
        self.queue_scroll_event(id);
        self.queue_scrollend_event(id);
    }

    /// A user scroll (wheel or trackpad) has no explicit end signal; it is
    /// complete once its target receives no further user scroll for a quiet
    /// period, like the gesture quiet period used for snapping.
    pub(crate) fn note_user_scroll(&mut self, id: u32, now: std::time::Instant) {
        let deadline = now + USER_SCROLL_END_QUIET_PERIOD;
        if let Some(entry) = self.user_scroll_end_deadlines.iter_mut().find(|(target, _)| *target == id) {
            entry.1 = deadline;
        } else {
            self.user_scroll_end_deadlines.push((id, deadline));
        }
    }

    /// A user scroll is waiting for its quiet period; hosts keep their frame
    /// clock running without reporting an animation (which would hold back
    /// prepared geometry admission).
    pub(crate) fn has_user_scroll_end_deadline(&self) -> bool {
        !self.user_scroll_end_deadlines.is_empty()
    }

    /// Completes quiet user scrolls. A target still animating (snap settle or
    /// smooth motion) completes when that motion finishes instead.
    pub(crate) fn settle_user_scroll_ends(&mut self, now: std::time::Instant) {
        if self.user_scroll_end_deadlines.is_empty() {
            return;
        }
        let mut deadlines = std::mem::take(&mut self.user_scroll_end_deadlines);
        deadlines.retain(|&(id, deadline)| {
            if now < deadline {
                return true;
            }
            if !self.smooth_scrolls.iter().any(|state| state.element_id == id)
                && !self.pending_scrollend_events.contains(&id)
            {
                self.pending_scrollend_events.push(id);
            }
            false
        });
        // A motion completing above may already have queued an entry.
        deadlines.append(&mut self.user_scroll_end_deadlines);
        self.user_scroll_end_deadlines = deadlines;
    }

    /// CSSOM View scroll steps. New events queued by handlers wait for the next
    /// update; offsets themselves are never delayed by this notification queue.
    /// Every pending scroll event fires before any pending scrollend event.
    /// Returns the number of scroll events dispatched.
    pub fn run_scroll_steps(&mut self) -> usize {
        if !self.running_scroll_steps && self.has_pending_content_visibility_events() {
            self.dispatch_content_visibility_events();
        }
        if self.running_scroll_steps
            || (self.pending_scroll_events.is_empty() && self.pending_scrollend_events.is_empty())
        {
            return 0;
        }
        self.running_scroll_steps = true;
        std::mem::swap(
            &mut self.pending_scroll_events,
            &mut self.active_scroll_events,
        );
        let scrollends = std::mem::take(&mut self.pending_scrollend_events);
        let count = self.active_scroll_events.len();
        for index in 0..count {
            let id = self.active_scroll_events[index];
            self.dispatch_scroll_step_event("scroll", id);
        }
        for &id in &scrollends {
            self.dispatch_scroll_step_event("scrollend", id);
        }
        self.running_scroll_steps = false;
        self.active_scroll_events.clear();
        if self.pending_scroll_events.is_empty() {
            std::mem::swap(
                &mut self.pending_scroll_events,
                &mut self.active_scroll_events,
            );
        }
        count
    }

    fn dispatch_scroll_step_event(&mut self, name: &str, id: u32) {
        let mut event = crate::dom::events::DomEvent::new(
            name,
            if id == 0 {
                crate::dom::events::DOCUMENT_TARGET
            } else {
                id
            },
        );
        event.bubbles = id == 0;
        self.dispatch_dom_event(&mut event);
    }

    pub(crate) fn resize_grip_at(&self, screen_x: f32, screen_y: f32) -> Option<ResizeDrag> {
        let node_id = self.pointer_hit((screen_x + self.scroll_x, screen_y + self.scroll_y), 0)?;
        self.resize_grip_for_target(node_id, screen_x, screen_y)
    }

    pub(crate) fn resize_grip_for_target(
        &self,
        mut node_id: u32,
        screen_x: f32,
        screen_y: f32,
    ) -> Option<ResizeDrag> {
        while node_id != 0 {
            let node = self.get_node(node_id)?;
            let rect = node.layout.border_rect;
            let grip = node.style.resize.grip_rect(rect, node.style.vertical_scrollbar_on_left());
            if node.style.has_resize_grip() && !node.is_pseudo_element() {
                let pointer_to_local = self.client_rect_transform(node_id)?.checked_invert()?;
                let mut point = tiny_skia::Point::from_xy(screen_x, screen_y);
                pointer_to_local.map_point(&mut point);
                if !grip.contains(point.x, point.y) {
                    node_id = self.parent_node(node_id);
                    continue;
                }
                let size = if node.style.box_.box_sizing == BoxSizing::BorderBox {
                    (rect.w, rect.h)
                } else {
                    (node.layout.content_rect.w, node.layout.content_rect.h)
                };
                let from_left = node.style.vertical_scrollbar_on_left();
                let grab_offset = (
                    if from_left { rect.x - point.x } else { point.x - (rect.x + rect.w) },
                    point.y - (rect.y + rect.h),
                );
                return Some(ResizeDrag {
                    node_id,
                    axes: node.style.resize.axes(node.style.text.writing_mode),
                    start_mouse: (screen_x, screen_y),
                    start_size: size,
                    from_left,
                    pointer_to_local,
                    grab_offset,
                });
            }
            node_id = self.parent_node(node_id);
        }
        None
    }

    /// Handle a mouse event for scrollbars (click, drag, release).
    ///
    /// Call this **before** `process_mouse_event` on every mouse down/move/up.
    /// Coordinates are in **screen-space logical pixels** (physical / scale),
    /// i.e. *without* any scroll offset added — the same values you get from
    /// `(position.x as f32 / scale, position.y as f32 / scale)`.
    ///
    /// `viewport_w` and `viewport_h` are the logical viewport dimensions.
    /// Returns `true` if the event was consumed by a scrollbar (no further
    /// processing needed).
    pub fn process_scrollbar_event(
        &mut self,
        etype: crate::dom::HtmlEventType,
        screen_x: f32,
        screen_y: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        use crate::dom::HtmlEventType::*;
        if self.open_select != 0 {
            return false;
        }
        let sbw = self.root.style.scrollbar_width_px();
        // Pointer coordinates and tracks are window-logical. The document
        // viewport supplies the visible CSS extent after page zoom.
        let view_w = if self.viewport_w > 0.0 { self.viewport_w } else { viewport_w };
        let view_h = if self.viewport_h > 0.0 { self.viewport_h } else { viewport_h };

        if let Some(drag) = self.resize_drag.clone() {
            match etype {
                MouseMove | MouseUp => {
                    // Blink's `PaintLayerScrollableArea::Resize`: map the
                    // pointer through the box's current transform and size
                    // the box so its corner keeps the press's grab offset.
                    let Some(node) = self.get_node(drag.node_id) else {
                        self.resize_drag = None;
                        return true;
                    };
                    let rect = node.layout.border_rect;
                    let border_box = node.style.box_.box_sizing == BoxSizing::BorderBox;
                    let extras = if border_box { (0.0, 0.0) } else {
                        (rect.w - node.layout.content_rect.w, rect.h - node.layout.content_rect.h)
                    };
                    let pointer_to_local = self.client_rect_transform(drag.node_id)
                        .and_then(|transform| transform.checked_invert())
                        .unwrap_or(drag.pointer_to_local);
                    let mut current = tiny_skia::Point::from_xy(screen_x, screen_y);
                    pointer_to_local.map_point(&mut current);
                    let border_w = if drag.from_left { rect.x + rect.w - current.x } else { current.x - rect.x }
                        - drag.grab_offset.0;
                    let border_h = current.y - rect.y - drag.grab_offset.1;
                    if drag.axes.0 {
                        let width = (border_w - extras.0).max(0.0);
                        self.set_style_property(drag.node_id, "width", &format!("{width}px"));
                    }
                    if drag.axes.1 {
                        let height = (border_h - extras.1).max(0.0);
                        self.set_style_property(drag.node_id, "height", &format!("{height}px"));
                    }
                    if etype == MouseUp {
                        self.resize_drag = None;
                    }
                    return true;
                }
                _ => {}
            }
        }

        if etype == MouseDown {
            if let Some(drag) = self.resize_grip_at(screen_x, screen_y) {
                self.resize_drag = Some(drag);
                return true;
            }
        }

        match etype {
            // ── MouseMove: continue drag ──────────────────────────────────────
            MouseMove => {
                if let Some(drag) = self.scrollbar_drag.clone() {
                    let id = match drag.kind {
                        ScrollbarDragKind::Viewport | ScrollbarDragKind::ViewportHorizontal => 0,
                        ScrollbarDragKind::ElementVertical(id)
                        | ScrollbarDragKind::ElementHorizontal(id) => id,
                    };
                    abort_smooth_scroll_for(&mut self.smooth_scrolls, id);
                    let dy = screen_y - drag.start_mouse_y;
                    let mut scrolled_element = None;
                    match drag.kind {
                        ScrollbarDragKind::Viewport | ScrollbarDragKind::ViewportHorizontal => {
                            let horizontal = matches!(drag.kind, ScrollbarDragKind::ViewportHorizontal);
                            let (delta, range, scroll) = if horizontal {
                                let range = self.viewport_scroll_x_range(view_w);
                                (screen_x - drag.start_mouse_x, range, &mut self.scroll_x)
                            } else {
                                let range = (0.0, (self.cached_scroll_height() - view_h).max(0.0));
                                (dy, range, &mut self.scroll_y)
                            };
                            let before = *scroll;
                            *scroll = (drag.start_scroll + delta * drag.scroll_per_px).clamp(range.0, range.1);
                            if (*scroll - before).abs() > 0.01 {
                                self.scrollbar_drag_scrolled = true;
                                self.note_scroll_action(0);
                                self.queue_scroll_event(0);
                            }
                        }
                        ScrollbarDragKind::ElementVertical(nid) => {
                            let new_scroll = drag.start_scroll + dy * drag.scroll_per_px;
                            if let Some(node) = self.get_box_by_id_mut(nid) {
                                let old_y = node.layout.scroll_top;
                                let (min_s, max_s) = node.scroll_range_y(node.scrollport_content_height());
                                node.layout.scroll_top = new_scroll.clamp(min_s, max_s);
                                if (node.layout.scroll_top - old_y).abs() > 0.01 {
                                    scrolled_element = Some(nid);
                                }
                            }
                        }
                        ScrollbarDragKind::ElementHorizontal(nid) => {
                            let dx = screen_x - drag.start_mouse_x;
                            let new_scroll = drag.start_scroll + dx * drag.scroll_per_px;
                            if let Some(node) = self.get_box_by_id_mut(nid) {
                                let old_x = node.layout.scroll_left;
                                let (min_s, max_s) =
                                    node.scroll_range_x(node.scrollport_content_width());
                                node.layout.scroll_left = new_scroll.clamp(min_s, max_s);
                                if (node.layout.scroll_left - old_x).abs() > 0.01 {
                                    scrolled_element = Some(nid);
                                }
                            }
                        }
                    }
                    if let Some(nid) = scrolled_element {
                        self.scrollbar_drag_scrolled = true;
                        self.note_scroll_action(nid);
                        self.queue_scroll_event(nid);
                    }
                    return true;
                }
                false
            }

            // ── MouseUp: end drag ─────────────────────────────────────────────
            MouseUp => {
                let Some(drag) = self.scrollbar_drag.take() else {
                    return false;
                };
                let context = ScrollSnapContext {
                    viewport_w: self.viewport_w,
                    viewport_h: self.viewport_h,
                    root_font_px: self.root_font_px(),
                };
                let snapped_element = match drag.kind {
                    ScrollbarDragKind::ElementVertical(nid) => {
                        self.get_box_by_id_mut(nid).and_then(|node| {
                            let before = node.layout.scroll_top;
                            apply_scroll_snap_y(node, before, context);
                            ((node.layout.scroll_top - before).abs() > 0.01).then_some(nid)
                        })
                    }
                    ScrollbarDragKind::ElementHorizontal(nid) => {
                        self.get_box_by_id_mut(nid).and_then(|node| {
                            let before = node.layout.scroll_left;
                            apply_scroll_snap_x(node, before, context);
                            ((node.layout.scroll_left - before).abs() > 0.01).then_some(nid)
                        })
                    }
                    ScrollbarDragKind::Viewport => {
                        let before = self.scroll_y;
                        let doc_h = self.cached_scroll_height();
                        self.scroll_y = snapped_viewport_scroll_y(
                            &self.root,
                            before,
                            before,
                            doc_h,
                            self.scroll_x,
                            context,
                        );
                        if (self.scroll_y - before).abs() > 0.01 {
                            self.queue_scroll_event(0);
                        }
                        None
                    }
                    ScrollbarDragKind::ViewportHorizontal => {
                        let before = self.scroll_x;
                        let range = self.viewport_scroll_x_range(context.viewport_w);
                        self.scroll_x = snapped_viewport_scroll_x(
                            &self.root, before, before, range, self.scroll_y, context);
                        if (self.scroll_x - before).abs() > 0.01 {
                            self.queue_scroll_event(0);
                        }
                        None
                    }
                };
                if let Some(nid) = snapped_element {
                    self.note_scroll_action(nid);
                    self.queue_scroll_event(nid);
                }
                // The press, drag and release snap form one scroll: it is
                // complete on release if any part of it moved the target.
                let drag_id = match drag.kind {
                    ScrollbarDragKind::Viewport | ScrollbarDragKind::ViewportHorizontal => 0,
                    ScrollbarDragKind::ElementVertical(id)
                    | ScrollbarDragKind::ElementHorizontal(id) => id,
                };
                if std::mem::take(&mut self.scrollbar_drag_scrolled)
                    || self.pending_scroll_events.contains(&drag_id)
                {
                    self.queue_scrollend_event(drag_id);
                }
                true
            }

            // ── MouseDown: hit-test scrollbars, start drag ────────────────────
            MouseDown => {
                // The right track keeps ownership of the corner when both
                // viewport bars are visible.
                let doc_h = self.cached_scroll_height();
                let vertical_bar = doc_h > view_h && sbw > 0.0 && !self.viewport_y_scroll_locked();
                let root_track = if vertical_bar
                    && screen_x >= viewport_w - sbw && screen_x < viewport_w
                    && screen_y >= 0.0 && screen_y < viewport_h
                {
                    Some((ScrollbarDragKind::Viewport, screen_y, viewport_h, view_h, doc_h))
                } else if sbw > 0.0 && screen_y >= (viewport_h - sbw).max(0.0) && screen_y < viewport_h {
                    let doc_w = self.cached_scroll_width();
                    let track_w = (viewport_w - if vertical_bar { sbw } else { 0.0 }).max(0.0);
                    (doc_w > view_w && !self.viewport_x_scroll_locked() && screen_x >= 0.0 && screen_x < track_w)
                        .then_some((ScrollbarDragKind::ViewportHorizontal, screen_x, track_w, view_w, doc_w))
                } else {
                    None
                };
                if let Some((kind, pointer, track, viewport, extent)) = root_track {
                    abort_smooth_scroll_for(&mut self.smooth_scrolls, 0);
                    let horizontal = matches!(kind, ScrollbarDragKind::ViewportHorizontal);
                    let before = if horizontal { self.scroll_x } else { self.scroll_y };
                    let range = if horizontal {
                        self.viewport_scroll_x_range(viewport)
                    } else {
                        (0.0, (extent - viewport).max(0.0))
                    };
                    let (thumb, thumb_start, scale) = super::scrollbar_hit::viewport_scrollbar_thumb(
                        track, viewport, extent, before - range.0);
                    let start_scroll = if pointer >= thumb_start && pointer < thumb_start + thumb {
                        before
                    } else {
                        let thumb_start = (pointer - thumb * 0.5).clamp(0.0, (track - thumb).max(0.0));
                        (range.0 + thumb_start * scale).clamp(range.0, range.1)
                    };
                    if horizontal { self.scroll_x = start_scroll; } else { self.scroll_y = start_scroll; }
                    let delta = start_scroll - before;
                    self.scrollbar_drag_scrolled = delta.abs() > 0.01;
                    if self.scrollbar_drag_scrolled {
                        // A track click is a relative scroll (css-conditional-5 `scrolled`).
                        if let Some(html) = crate::css::scroll_state::viewport_container(self) {
                            let (dx, dy) = if horizontal { (delta, 0.0) } else { (0.0, delta) };
                            crate::css::scroll_state::note_relative_scroll(self, html, dx, dy);
                        }
                        self.note_scroll_action(0);
                        self.queue_scroll_event(0);
                    }
                    self.scrollbar_drag = Some(ScrollbarDrag {
                        kind, start_mouse_x: screen_x, start_mouse_y: screen_y,
                        start_scroll, scroll_per_px: scale,
                    });
                    return true;
                }

                // Per-element scrollbars — walk tree looking for scrollbar hit.
                // We pass accumulated offsets (sx, sy) matching the renderer.
                let sy = self.scroll_y;
                let sx = self.scroll_x;
                let sticky_offsets =
                    crate::renderer::display_list_builder::sticky_input_offsets(self);
                if let Some(hit) =
                    scrollbar_hit_test(&mut self.root, screen_x, screen_y, sx, sy, &sticky_offsets)
                {
                    // A press in the two-bar scroll corner: consumed, no drag.
                    let Some(drag) = hit.drag else { return true };
                    let id = match drag.kind {
                        ScrollbarDragKind::Viewport | ScrollbarDragKind::ViewportHorizontal => 0,
                        ScrollbarDragKind::ElementVertical(id)
                        | ScrollbarDragKind::ElementHorizontal(id) => id,
                    };
                    abort_smooth_scroll_for(&mut self.smooth_scrolls, id);
                    self.scrollbar_drag = Some(drag);
                    self.scrollbar_drag_scrolled = hit.scrolled;
                    if hit.scrolled {
                        crate::css::scroll_state::note_relative_scroll(self, id, hit.moved.0, hit.moved.1);
                        self.note_scroll_action(id);
                        self.queue_scroll_event(id);
                    }
                    return true;
                }

                false
            }

            _ => false,
        }
    }

    /// Handle a wheel/scroll event.
    ///
    /// `doc_pt` is the cursor position in document coordinates.
    /// `delta_y` is the vertical scroll amount in logical pixels (negative = scroll down,
    /// positive = scroll up).  Horizontal scroll is handled internally by the renderer via
    /// `process_wheel_event_xy`.
    ///
    /// Finds the innermost scrollable box under the cursor and scrolls it.
    /// Respects `overscroll-behavior` to control scroll chaining.
    /// Returns `true` if any scroll position changed.
    pub fn process_wheel_event(&mut self, doc_pt: (f32, f32), delta_y: f32) -> bool {
        self.process_wheel_event_xy(doc_pt, 0.0, delta_y)
    }

    /// Like `process_wheel_event` but also accepts a horizontal delta.
    /// Used by the renderer when handling trackpad/horizontal wheel events.
    pub fn process_wheel_event_xy(
        &mut self,
        doc_pt: (f32, f32),
        delta_x: f32,
        delta_y: f32,
    ) -> bool {
        let target = self.pointer_hit(doc_pt, 0);
        self.process_wheel_event_for_target(doc_pt, delta_x, delta_y, target)
    }

    pub(crate) fn process_wheel_event_for_target(
        &mut self,
        doc_pt: (f32, f32),
        delta_x: f32,
        delta_y: f32,
        target: Option<u32>,
    ) -> bool {
        if let Some(popup) = self.select_popup() {
            if popup.contains(doc_pt) {
                let next = (popup.scroll - delta_y).clamp(0.0, popup.max_scroll);
                let changed = next != popup.scroll;
                self.dropdown_scroll = next;
                self.dropdown_hover_idx = -1;
                return changed;
            }
        }
        let snap_context = ScrollSnapContext {
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            root_font_px: self.root_font_px(),
        };
        let mut target_path = Vec::new();
        let has_target = target.is_some_and(|target| {
            wheel_target_path(
                &self.root,
                target,
                self.node_index.get(&target).map(Vec::as_slice),
                &mut target_path,
            )
        });
        let viewport_overflow_body = Self::viewport_overflow_body(&self.root);
        let viewport_root = self.root.node_id;
        let scrolls = &mut self.smooth_scrolls;
        let result = if has_target {
            scroll_box_at(
                &mut self.root,
                &target_path,
                delta_x,
                delta_y,
                snap_context,
                viewport_root,
                viewport_overflow_body,
                &mut |id| {
                    interrupt_scroll_animation_for(scrolls, id);
                },
            )
        } else {
            WheelScrollResult::None
        };
        match result {
            WheelScrollResult::Scrolled(node_id, before) => {
                let now = std::time::Instant::now();
                // A wheel scroll is a relative scroll (css-scroll-snap-1 §5.2).
                let moved = if node_id == 0 { Some((self.scroll_x - before.0, self.scroll_y - before.1)) }
                    else { self.find_webcore(node_id).map(|node|
                        (node.layout.scroll_left - before.0, node.layout.scroll_top - before.1)) };
                let scroller = if node_id == 0 { crate::css::scroll_state::viewport_container(self) } else { Some(node_id) };
                if let (Some((dx, dy)), Some(scroller)) = (moved, scroller) {
                    crate::css::scroll_state::note_relative_scroll(self, scroller, dx, dy);
                }
                self.queue_wheel_scroll_snap(node_id, before, now);
                self.note_user_scroll(node_id, now);
                self.note_scroll_action(node_id);
                if node_id != 0 {
                    self.queue_scroll_event(node_id);
                }
                return true;
            }
            WheelScrollResult::Blocked => return false,
            WheelScrollResult::None => {}
        }
        self.scroll_viewport_by_user(-delta_x, -delta_y, self.viewport_w, self.viewport_h)
    }

    pub(crate) fn scroll_viewport_by_user(
        &mut self,
        dx: f32,
        dy: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        let allow_x = !self.viewport_x_scroll_locked();
        let allow_y = !self.viewport_y_scroll_locked();
        if (dx.abs() > 0.01 && allow_x) || (dy.abs() > 0.01 && allow_y) {
            interrupt_scroll_animation_for(&mut self.smooth_scrolls, 0);
        }
        let old_x = self.scroll_x;
        let old_y = self.scroll_y;
        let context = ScrollSnapContext {
            viewport_w,
            viewport_h,
            root_font_px: self.root_font_px(),
        };
        let next_x = if dx.abs() > 0.01 && allow_x {
            let range = self.viewport_scroll_x_range(viewport_w);
            let candidate = (old_x + dx).clamp(range.0, range.1);
            if (candidate - old_x).abs() > 0.01 {
                user_scroll_snap_position(&self.root, (old_x, old_y), (candidate, old_y),
                    Rect::new(0.0, 0.0, viewport_w, viewport_h),
                    range, (0.0, 0.0), context, false).0
            } else {
                old_x
            }
        } else {
            old_x
        };
        let next_y = if dy.abs() > 0.01 && allow_y {
            let doc_h = self.cached_scroll_height();
            let candidate = (old_y + dy).clamp(0.0, (doc_h - viewport_h).max(0.0));
            if (candidate - old_y).abs() > 0.01 {
                user_scroll_snap_position(&self.root, (next_x, old_y), (next_x, candidate),
                    Rect::new(0.0, 0.0, viewport_w, viewport_h),
                    (0.0, 0.0), (0.0, (doc_h - viewport_h).max(0.0)), context, false).1
            } else {
                old_y
            }
        } else {
            old_y
        };
        self.scroll_x = next_x;
        self.scroll_y = next_y;
        let changed = self.scroll_x != old_x || self.scroll_y != old_y;
        if changed {
            if let Some(html) = crate::css::scroll_state::viewport_container(self) {
                crate::css::scroll_state::note_relative_scroll(self, html, next_x - old_x, next_y - old_y);
            }
            let now = std::time::Instant::now();
            self.queue_wheel_scroll_snap(0, (old_x, old_y), now);
            self.note_user_scroll(0, now);
            self.note_scroll_action(0);
            self.queue_scroll_event(0);
        }
        changed
    }

    pub(crate) fn queue_wheel_scroll_snap(&mut self, id: u32, before: (f32, f32), now: std::time::Instant) {
        const GESTURE_QUIET_PERIOD: std::time::Duration = std::time::Duration::from_millis(120);
        let Some(node) = (if id == 0 { Some(&self.root) } else { self.find_webcore(id) }) else { return; };
        let snap = node.style.scroll_snap_type;
        let current = if id == 0 { (self.scroll_x, self.scroll_y) }
            else { (node.layout.scroll_left, node.layout.scroll_top) };
        if !(snap.snaps_x(node.style.text.writing_mode) && current.0 != before.0
            || snap.snaps_y(node.style.text.writing_mode) && current.1 != before.1) { return; }
        if let Some(state) = self.smooth_scrolls.iter_mut().find(|state| state.element_id == id
            && matches!(state.phase, ScrollMotionPhase::WheelGesture { .. }))
        {
            if let ScrollMotionPhase::WheelGesture { origin_x, origin_y } = &mut state.phase {
                if (current.0 - before.0) * (before.0 - *origin_x) < 0.0 { *origin_x = before.0; }
                if (current.1 - before.1) * (before.1 - *origin_y) < 0.0 { *origin_y = before.1; }
            }
            state.start_x = current.0;
            state.start_y = current.1;
            state.target_x = current.0;
            state.target_y = current.1;
            state.start_time = now + GESTURE_QUIET_PERIOD;
        } else {
            self.smooth_scrolls.push(SmoothScrollState {
                element_id: id, start_x: current.0, start_y: current.1,
                target_x: current.0, target_y: current.1,
                start_time: now + GESTURE_QUIET_PERIOD, duration: std::time::Duration::ZERO,
                phase: ScrollMotionPhase::WheelGesture { origin_x: before.0, origin_y: before.1 },
            });
        }
        self.needs_animation_frame = true;
    }

    pub(crate) fn viewport_x_scroll_locked(&self) -> bool {
        let locks = |node: &WebCore| {
            matches!(node.style.box_.overflow_x, Overflow::Hidden | Overflow::Clip)
        };
        if locks(&self.root) {
            return true;
        }
        let html = if self.root.tag == "html" {
            &self.root
        } else {
            self.root.effective_children().iter()
                .find(|node| node.tag == "html")
                .unwrap_or(&self.root)
        };
        if locks(html) {
            return true;
        }
        // Use the same HTML/body propagation policy as scroll extents and
        // scrollIntoView. A non-propagated body's overflow is not viewport policy.
        let Some(body_id) = Self::viewport_overflow_body(&self.root) else {
            return false;
        };
        html.effective_children().iter()
            .find(|node| node.node_id == body_id)
            .is_some_and(locks)
    }
}
