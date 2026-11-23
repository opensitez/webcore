use std::sync::Arc;

use crate::types::{ComputedStyle, Display, Document, Overflow, Position, Rect, WebCore};

/// A text node's anchoring box (css-scroll-anchoring-1 §2.1: text nodes are
/// candidates; Chrome measures a `LayoutText` by its line fragments): the
/// union of the physical line boxes of `owner` (an inline formatting
/// context) that hold its text, or `None` when it has none.
fn text_rect_in_ifc(owner: &WebCore, text_id: u32) -> Option<Rect> {
    let lines = &owner.layout.line_cache;
    if lines.is_empty() {
        return None;
    }
    let mut union: Option<Rect> = None;
    for run in &owner.layout.inline_runs {
        let mut node = owner;
        for &index in &run.path {
            let Some(child) = node.children.get(index) else { break; };
            node = child;
        }
        if node.node_id != text_id || run.length == 0 {
            continue;
        }
        let (start, end) = (run.text_offset, run.text_offset + run.length);
        for line in lines {
            let (line_start, line_end) = (line.text_start, line.text_start + line.text_length);
            if line_start < end && start < line_end {
                let rect = owner.layout.physical_line_rect(line);
                union = Some(union.map_or(rect, |union| {
                    let (right, bottom) = (union.right().max(rect.right()), union.bottom().max(rect.bottom()));
                    let (x, y) = (union.x.min(rect.x), union.y.min(rect.y));
                    Rect::new(x, y, right - x, bottom - y)
                }));
            }
        }
    }
    union
}

/// `text_rect_in_ifc` for whichever inline formatting context in `scope`
/// lays out text node `text_id`.
fn text_rect_in(scope: &WebCore, text_id: u32) -> Option<Rect> {
    let mut pending = vec![scope];
    while let Some(node) = pending.pop() {
        if let Some(rect) = text_rect_in_ifc(node, text_id) {
            return Some(rect);
        }
        pending.extend(node.children.iter().filter(|child| !child.is_text_node()));
    }
    None
}

fn is_scroll_container(node: &WebCore) -> bool {
    matches!(
        node.used_overflow().1,
        Overflow::Auto | Overflow::Scroll | Overflow::Hidden
    )
}

fn optimal_region(
    style: &ComputedStyle,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    font_px: f32,
    root_font_px: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32, f32, f32) {
    let resolve = |length: &crate::types::CssLength, basis| {
        length
            .resolve_vp(font_px, basis, root_font_px, viewport_w, viewport_h)
            .max(0.0)
    };
    let region_left = left + resolve(&style.scroll_padding_left, width);
    let region_top = top + resolve(&style.scroll_padding_top, height);
    let region_right =
        (left + width - resolve(&style.scroll_padding_right, width)).max(region_left);
    let region_bottom =
        (top + height - resolve(&style.scroll_padding_bottom, height)).max(region_top);
    (region_left, region_right, region_top, region_bottom)
}

#[derive(Clone, Copy)]
struct Candidate<'a> {
    node: &'a WebCore,
    parent: Option<usize>,
    /// The anchoring box: the border box, or a text node's line boxes.
    rect: Rect,
    /// The nearest inline formatting context at or above `node`.
    ifc: Option<&'a WebCore>,
    clip_left: f32,
    clip_right: f32,
    clip_top: f32,
    clip_bottom: f32,
}

impl<'a> Candidate<'a> {
    fn new(node: &'a WebCore, parent: Option<(usize, &Candidate<'a>)>,
        (clip_left, clip_right, clip_top, clip_bottom): (f32, f32, f32, f32)) -> Self {
        let inherited = parent.and_then(|(_, parent)| parent.ifc);
        let ifc = if node.layout.line_cache.is_empty() { inherited } else { Some(node) };
        // A text node is measured when examined (`measure_text`), so the
        // siblings after the anchor never are.
        let rect = if node.is_text_node() { Rect::default() } else { node.layout.border_rect };
        Self { node, parent: parent.map(|(index, _)| index), rect, ifc,
            clip_left, clip_right, clip_top, clip_bottom }
    }

    /// Measure a text node from its inline formatting context's lines.
    fn measure_text(&mut self) {
        if self.node.is_text_node() {
            self.rect = self.ifc.and_then(|owner| text_rect_in_ifc(owner, self.node.node_id))
                .unwrap_or_default();
        }
    }

    /// Whether this candidate can be the anchor itself: an element box or a
    /// text node with line boxes (anonymous boxes cannot).
    fn can_anchor(self) -> bool {
        self.node.node_id != 0 && (!self.node.is_text_node() || self.rect.w > 0.0 || self.rect.h > 0.0)
    }

    fn is_viable(self, exclude_position: bool, ignore_geometry: bool) -> bool {
        let node = self.node;
        if node.used_display() == Display::None
            || node.style.overflow_anchor == "none"
            || (exclude_position
                && matches!(
                    node.style.box_.position,
                    Position::Fixed | Position::Sticky | Position::Absolute
                ))
            || self.clip_left >= self.clip_right
            || self.clip_top >= self.clip_bottom
        {
            return false;
        }
        if ignore_geometry {
            return true;
        }
        if node.used_display() == Display::Contents {
            return true;
        }
        let rect = self.rect;
        rect.w > 0.0
            && rect.h > 0.0
            && rect.x < self.clip_right
            && rect.x + rect.w > self.clip_left
            && rect.y < self.clip_bottom
            && rect.y + rect.h > self.clip_top
    }

    fn is_fully_visible(self) -> bool {
        let rect = self.rect;
        rect.x >= self.clip_left
            && rect.x + rect.w <= self.clip_right
            && rect.y >= self.clip_top
            && rect.y + rect.h <= self.clip_bottom
    }

    /// The clip a nested scroll container gives its children, in their
    /// own (unscrolled) layout coordinates: the parent clip met with the
    /// scrollport (its padding box), moved by the scroll offset, since a
    /// child at layout `y` shows at `y - scroll_top`.
    fn scroller_child_clip(self) -> (f32, f32, f32, f32) {
        let port = self.node.layout.padding_rect;
        let (dx, dy) = (self.node.layout.scroll_left, self.node.layout.scroll_top);
        (self.clip_left.max(port.x) + dx, self.clip_right.min(port.x + port.w) + dx,
            self.clip_top.max(port.y) + dy, self.clip_bottom.min(port.y + port.h) + dy)
    }

    fn child_clip(self) -> (f32, f32, f32, f32) {
        let node = self.node;
        let (left, right) = if node.style.box_.overflow_x == Overflow::Clip {
            (
                self.clip_left.max(node.layout.content_rect.x),
                self.clip_right
                    .min(node.layout.content_rect.x + node.layout.content_rect.w),
            )
        } else {
            (self.clip_left, self.clip_right)
        };
        let (top, bottom) = if node.style.box_.overflow_y == Overflow::Clip {
            (
                self.clip_top.max(node.layout.content_rect.y),
                self.clip_bottom
                    .min(node.layout.content_rect.y + node.layout.content_rect.h),
            )
        } else {
            (self.clip_top, self.clip_bottom)
        };
        (left, right, top, bottom)
    }
}

/// The scroller's block-start edge, whose movement anchoring compensates
/// (css-scroll-anchoring-1 §2.2: adjustments are on the block axis only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockEdge {
    Top,
    Left,
    Right,
}

impl BlockEdge {
    fn of_writing_mode(mode: crate::types::WritingMode) -> Self {
        use crate::types::WritingMode;
        match mode {
            WritingMode::HorizontalTB => Self::Top,
            WritingMode::VerticalLR | WritingMode::SidewaysLR => Self::Left,
            WritingMode::VerticalRL | WritingMode::SidewaysRL => Self::Right,
        }
    }

    fn of(self, rect: crate::types::Rect) -> f32 {
        match self {
            Self::Top => rect.y,
            Self::Left => rect.x,
            Self::Right => rect.x + rect.w,
        }
    }
}

pub(super) struct ViewportAnchor {
    node_id: u32,
    /// The anchor's block-start edge coordinate on the scroller's block axis
    /// (its top in horizontal writing modes).
    old_y: f32,
    /// The scroller's offset on that axis.
    old_scroll_y: f32,
    edge: BlockEdge,
    /// For a text anchor, the nearest element above it, whose subtree holds
    /// the inline formatting context that measures it.
    text_scope: Option<u32>,
    /// A smooth scroll or wheel snap was moving the scroller at capture. Its
    /// frame tick inside the layout moves the offset; that motion is not an
    /// explicit scroll, so the adjustment applies on top of it.
    in_motion: bool,
    path: Vec<(u32, Arc<ComputedStyle>)>,
}

impl ViewportAnchor {
    pub(super) fn capture(doc: &Document, viewport_w: f32, viewport_h: f32) -> Option<Self> {
        // The viewport's block axis follows the principal writing mode: in a
        // vertical one it is horizontal and anchoring adjusts `scrollX`.
        let edge = BlockEdge::of_writing_mode(principal_writing_mode(doc));
        let block_offset = if edge == BlockEdge::Top { doc.scroll_y } else { doc.scroll_x };
        if block_offset == 0.0
            || viewport_h <= 0.0
            || (doc.viewport_w - viewport_w).abs() > 0.5
            || (doc.viewport_h - viewport_h).abs() > 0.5
        {
            return None;
        }
        let root_font_px = doc.root.style.font_size_px(
            ComputedStyle::INITIAL_FONT_SIZE_PX,
            ComputedStyle::INITIAL_FONT_SIZE_PX,
        );
        let (left, right, top, bottom) = optimal_region(
            &doc.root.style,
            doc.scroll_x,
            doc.scroll_y,
            viewport_w,
            viewport_h,
            root_font_px,
            root_font_px,
            viewport_w,
            viewport_h,
        );
        let anchor = editable_focus(doc)
            .and_then(|focused| Self::capture_priority(&doc.root, focused, left, right, top, bottom, doc.scroll_y))
            .or_else(|| Self::capture_in(&doc.root, left, right, top, bottom, true, doc.scroll_y))?;
        let mut anchor = anchor.with_motion(doc, 0);
        if edge != BlockEdge::Top {
            anchor.old_y = edge.of(anchor.current_rect(doc)?);
            anchor.old_scroll_y = doc.scroll_x;
            anchor.edge = edge;
        }
        Some(anchor)
    }

    fn with_motion(mut self, doc: &Document, scroller: u32) -> Self {
        self.in_motion = doc.smooth_scrolls.iter().any(|motion| motion.element_id == scroller);
        self
    }

    fn capture_priority(
        root: &WebCore,
        focused: u32,
        left: f32,
        right: f32,
        top: f32,
        bottom: f32,
        scroll_y: f32,
    ) -> Option<Self> {
        if root.node_id == focused {
            return None;
        }
        let mut candidates = vec![Candidate::new(root, None, (left, right, top, bottom))];
        let mut pending = vec![0usize];
        while let Some(index) = pending.pop() {
            let candidate = candidates[index];
            let node = candidate.node;
            if !candidate.is_viable(index != 0, index == 0 && is_scroll_container(node)) {
                continue;
            }
            if node.node_id == focused {
                let mut anchor = Self::capture_in(
                    node,
                    candidate.clip_left,
                    candidate.clip_right,
                    candidate.clip_top,
                    candidate.clip_bottom,
                    true,
                    scroll_y,
                )?;
                let mut path = Vec::new();
                let mut parent = candidate.parent;
                while let Some(parent_index) = parent {
                    let ancestor = &candidates[parent_index];
                    path.push((ancestor.node.node_id, ancestor.node.style.clone()));
                    parent = ancestor.parent;
                }
                path.reverse();
                path.append(&mut anchor.path);
                anchor.path = path;
                return Some(anchor);
            }
            // css-scroll-anchoring-1 §2.2: a partially visible candidate's
            // DOM children are examined even when it is a scroll container
            // itself (WPT `nested-overflow-subtree-layout`), in its scrolled
            // frame.
            let clip = if index != 0 && is_scroll_container(node) {
                candidate.scroller_child_clip()
            } else {
                candidate.child_clip()
            };
            for child in node.children.iter().rev() {
                let child_index = candidates.len();
                candidates.push(Candidate::new(child, Some((index, &candidate)), clip));
                pending.push(child_index);
            }
        }
        None
    }

    fn capture_in(
        root: &WebCore,
        left: f32,
        right: f32,
        top: f32,
        bottom: f32,
        include_root: bool,
        scroll_y: f32,
    ) -> Option<Self> {
        let mut candidates = vec![Candidate::new(root, None, (left, right, top, bottom))];
        let mut pending = vec![(0usize, false)];
        while let Some((index, fallback)) = pending.pop() {
            if !fallback {
                candidates[index].measure_text();
            }
            let candidate = candidates[index];
            let node = candidate.node;
            if fallback {
                if candidate.can_anchor() {
                    return Some(Self::from_candidate(&candidates, index, scroll_y));
                }
                continue;
            }
            // A scrollport's children use scrolled content coordinates. Its own
            // border box need not intersect that viewing region.
            // The viewport's root box need not intersect the viewport either
            // (a vertical root's inline size can be zero while its content
            // overflows it).
            if !candidate.is_viable(include_root || index != 0, index == 0) {
                continue;
            }
            let contents = node.used_display() == Display::Contents;
            if !contents
                && candidate.is_fully_visible()
                && (include_root || index != 0)
                && candidate.can_anchor()
            {
                return Some(Self::from_candidate(&candidates, index, scroll_y));
            }
            if !contents && (include_root || index != 0) {
                pending.push((index, true));
            }
            if node.is_text_node() {
                continue;
            }
            // css-scroll-anchoring-1 §2.2: a partially visible candidate's
            // DOM children are examined even when it is a scroll container
            // itself (WPT `nested-overflow-subtree-layout`), in its scrolled
            // frame.
            let clip = if index != 0 && is_scroll_container(node) {
                candidate.scroller_child_clip()
            } else {
                candidate.child_clip()
            };
            for child in node.children.iter().rev() {
                let child_index = candidates.len();
                candidates.push(Candidate::new(child, Some((index, &candidate)), clip));
                pending.push((child_index, false));
            }
        }
        None
    }

    fn from_candidate(candidates: &[Candidate<'_>], index: usize, scroll_y: f32) -> Self {
        let node = candidates[index].node;
        let text_scope = node.is_text_node().then(|| {
            let mut parent = candidates[index].parent;
            while let Some(index) = parent {
                if candidates[index].node.node_id != 0 {
                    return Some(candidates[index].node.node_id);
                }
                parent = candidates[index].parent;
            }
            None
        }).flatten();
        let mut path = Vec::new();
        let mut current = Some(index);
        while let Some(index) = current {
            let candidate = &candidates[index];
            path.push((candidate.node.node_id, candidate.node.style.clone()));
            current = candidate.parent;
        }
        path.reverse();
        // The anchor's position in the selecting scroller's frame: nested
        // scroll containers between them move it by their scroll offsets.
        let mut nested_y = 0.0;
        let mut ancestor = candidates[index].parent;
        while let Some(ancestor_index) = ancestor.filter(|&ancestor_index| ancestor_index != 0) {
            let scroller = candidates[ancestor_index].node;
            if is_scroll_container(scroller) { nested_y += scroller.layout.scroll_top; }
            ancestor = candidates[ancestor_index].parent;
        }
        Self {
            node_id: node.node_id,
            old_y: candidates[index].rect.y - nested_y,
            old_scroll_y: scroll_y,
            edge: BlockEdge::Top,
            text_scope,
            in_motion: false,
            path,
        }
    }

    pub(super) fn adjust(self, doc: &mut Document, viewport_h: f32) {
        if self.edge != BlockEdge::Top {
            return self.adjust_horizontal(doc);
        }
        if ((doc.scroll_y - self.old_scroll_y).abs() > 0.01 && !self.in_motion)
            || doc.scroll_y <= 0.0
            || !self.path_is_valid(doc)
        {
            return;
        }
        let Some(delta) = self.movement(doc) else {
            return;
        };
        let max_scroll = (Document::scroll_height(&doc.root) - viewport_h).max(0.0);
        let next = (doc.scroll_y + delta).clamp(0.0, max_scroll);
        if (next - doc.scroll_y).abs() >= 0.01 {
            shift_scroll_motion(doc, 0, next - doc.scroll_y);
            doc.scroll_y = next;
            doc.queue_scroll_event(0);
        }
    }

    /// `adjust` for a vertical principal writing mode: the block-start edge
    /// is the anchor's left (`-lr`) or right (`-rl`) side and `scrollX`
    /// compensates its movement.
    fn adjust_horizontal(self, doc: &mut Document) {
        if ((doc.scroll_x - self.old_scroll_y).abs() > 0.01 && !self.in_motion)
            || doc.scroll_x == 0.0
            || !self.path_is_valid(doc)
        {
            return;
        }
        let Some(delta) = self.movement(doc) else {
            return;
        };
        let bounds = Document::viewport_content_rect(&doc.root, doc.viewport_w, doc.viewport_h);
        let next = (doc.scroll_x + delta).clamp(bounds.x, (bounds.right() - doc.viewport_w).max(0.0));
        if (next - doc.scroll_x).abs() >= 0.01 {
            shift_scroll_motion_x(doc, 0, next - doc.scroll_x);
            doc.scroll_x = next;
            doc.queue_scroll_event(0);
        }
    }

    fn path_is_valid(&self, doc: &Document) -> bool {
        for (id, old_style) in &self.path {
            let current = if *id == 0 {
                &doc.root
            } else if let Some(node) = doc.get_box_by_id(*id) {
                node
            } else {
                return false;
            };
            if current.used_display() == Display::None
                || current.style.overflow_anchor == "none"
                || anchoring_suppressed_by_style(old_style, &current.style)
            {
                return false;
            }
        }
        true
    }

    /// The anchor's current anchoring box, in the selecting scroller's
    /// frame: moved by the current offsets of the scroll containers on the
    /// path between them (not the scroller itself, nor the anchor).
    fn current_rect(&self, doc: &Document) -> Option<Rect> {
        let anchor = doc.get_box_by_id(self.node_id)?;
        let rect = if !anchor.is_text_node() {
            anchor.layout.border_rect
        } else {
            let scope = match self.text_scope {
                Some(id) => doc.get_box_by_id(id)?,
                None => &doc.root,
            };
            text_rect_in(scope, self.node_id)?
        };
        let (mut dx, mut dy) = (0.0, 0.0);
        let inner = self.path.len().saturating_sub(1);
        for (id, _) in self.path.iter().take(inner).skip(1).filter(|(id, _)| *id != 0) {
            if let Some(scroller) = doc.get_box_by_id(*id).filter(|node| is_scroll_container(node)) {
                dx += scroller.layout.scroll_left;
                dy += scroller.layout.scroll_top;
            }
        }
        Some(Rect { x: rect.x - dx, y: rect.y - dy, ..rect })
    }

    fn movement(&self, doc: &Document) -> Option<f32> {
        let delta = self.edge.of(self.current_rect(doc)?) - self.old_y;
        if !delta.is_finite() || delta.abs() < 0.01 {
            return None;
        }
        Some(delta)
    }
}

struct ElementAnchor {
    scroller_id: u32,
    old_content_y: f32,
    scroll_action_serial: u64,
    anchor: ViewportAnchor,
}

pub(super) struct ElementAnchors(Vec<ElementAnchor>);

impl ElementAnchors {
    pub(super) fn capture(doc: &Document) -> Self {
        if doc.scroll_action_serial.is_empty() {
            return Self(Vec::new());
        }
        let mut anchors = Vec::new();
        let focused = editable_focus(doc);
        let root_font_px = doc.root.style.font_size_px(
            ComputedStyle::INITIAL_FONT_SIZE_PX,
            ComputedStyle::INITIAL_FONT_SIZE_PX,
        );
        let focus_ancestors = focused
            .and_then(|id| doc.node_index.get(&id).map(|path| (id, path)))
            .and_then(|(id, path)| {
                let mut node = &doc.root;
                let mut ancestors = Vec::with_capacity(path.len());
                for step in path {
                    ancestors.push(node.node_id);
                    node = node.children.get(*step as usize)?;
                }
                (node.node_id == id).then_some(ancestors)
            });
        for (&id, &serial) in &doc.scroll_action_serial {
            if id == 0 {
                continue;
            }
            let Some(path) = doc.node_index.get(&id) else {
                continue;
            };
            let mut node = &doc.root;
            let mut parent_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
            let mut hidden = false;
            for step in path {
                if node.used_display() == Display::None {
                    hidden = true;
                    break;
                }
                parent_font_px = node.style.font_size_px(parent_font_px, root_font_px);
                let Some(child) = node.children.get(*step as usize) else {
                    hidden = true;
                    break;
                };
                node = child;
            }
            if hidden || node.node_id != id || node.used_display() == Display::None {
                continue;
            }
            let font_px = node.style.font_size_px(parent_font_px, root_font_px);
            // A vertical writing mode's block axis is horizontal; its scroll
            // origin is at the left (`-lr`) or right (`-rl`, negative offsets).
            let edge = BlockEdge::of_writing_mode(node.style.text.writing_mode);
            let block_offset = if edge == BlockEdge::Top {
                node.layout.scroll_top
            } else {
                node.layout.scroll_left.abs()
            };
            if is_scroll_container(node)
                && node.style.overflow_anchor != "none"
                && block_offset > 0.0
                && node.layout.content_rect.h > 0.0
            {
                let (left, right, top, bottom) = optimal_region(
                    &node.style,
                    node.layout.content_rect.x + node.layout.scroll_left,
                    node.layout.content_rect.y + node.layout.scroll_top,
                    node.layout.content_rect.w,
                    node.layout.content_rect.h,
                    font_px,
                    root_font_px,
                    doc.viewport_w,
                    doc.viewport_h,
                );
                let priority_focus = focused.filter(|_| {
                    focus_ancestors
                        .as_ref()
                        .is_none_or(|ancestors| ancestors.contains(&node.node_id))
                });
                let anchor = priority_focus
                    .and_then(|id| {
                        ViewportAnchor::capture_priority(
                            node,
                            id,
                            left,
                            right,
                            top,
                            bottom,
                            node.layout.scroll_top,
                        )
                    })
                    .or_else(|| {
                        ViewportAnchor::capture_in(
                            node,
                            left,
                            right,
                            top,
                            bottom,
                            false,
                            node.layout.scroll_top,
                        )
                    });
                let anchor = anchor.and_then(|mut anchor| {
                    if edge != BlockEdge::Top {
                        let rect = anchor.current_rect(doc)?;
                        anchor.edge = edge;
                        anchor.old_y = edge.of(rect);
                        anchor.old_scroll_y = node.layout.scroll_left;
                    }
                    Some(anchor.with_motion(doc, node.node_id))
                });
                if let Some(anchor) = anchor {
                    anchors.push(ElementAnchor {
                        scroller_id: node.node_id,
                        old_content_y: if edge == BlockEdge::Top {
                            node.layout.content_rect.y
                        } else {
                            node.layout.content_rect.x
                        },
                        scroll_action_serial: serial,
                        anchor,
                    });
                }
            }
        }
        Self(anchors)
    }

    /// Deeper scrollers adjust first, so an outer scroller whose anchor
    /// lies inside a nested one sees the nested offset already compensated.
    pub(super) fn adjust(mut self, doc: &mut Document) {
        if self.0.len() > 1 {
            self.0.sort_by_key(|entry| std::cmp::Reverse(
                doc.node_index.get(&entry.scroller_id).map_or(0, |path| path.len())));
        }
        for entry in self.0 {
            if doc
                .scroll_action_serial
                .get(&entry.scroller_id)
                .copied()
                .unwrap_or(0)
                != entry.scroll_action_serial
                && !entry.anchor.in_motion
            {
                continue;
            }
            if !entry.anchor.path_is_valid(doc) {
                continue;
            }
            let Some(scroller) = doc.get_box_by_id(entry.scroller_id) else {
                continue;
            };
            if !is_scroll_container(scroller) || scroller.style.overflow_anchor == "none" {
                continue;
            }
            let edge = entry.anchor.edge;
            let horizontal = edge != BlockEdge::Top;
            let base = if !entry.anchor.in_motion {
                entry.anchor.old_scroll_y
            } else if horizontal {
                scroller.layout.scroll_left
            } else {
                scroller.layout.scroll_top
            };
            let (current_content_y, (min_scroll, max_scroll)) = if horizontal {
                (scroller.layout.content_rect.x,
                    scroller.scroll_range_x(scroller.scrollport_content_width()))
            } else {
                (scroller.layout.content_rect.y,
                    (0.0, (scroller.layout.scroll_height - scroller.layout.content_rect.h).max(0.0)))
            };
            let Some(anchor_rect) = entry.anchor.current_rect(doc) else {
                continue;
            };
            let old_relative_y = entry.anchor.old_y - entry.old_content_y;
            let new_relative_y = edge.of(anchor_rect) - current_content_y;
            let delta = new_relative_y - old_relative_y;
            if !delta.is_finite() || delta.abs() < 0.01 {
                continue;
            }
            let next = (base + delta).clamp(min_scroll, max_scroll);
            let Some(scroller) = doc.get_box_by_id_mut(entry.scroller_id) else {
                continue;
            };
            let offset = if horizontal {
                &mut scroller.layout.scroll_left
            } else {
                &mut scroller.layout.scroll_top
            };
            if (next - *offset).abs() >= 0.01 {
                let shift = next - *offset;
                *offset = next;
                if horizontal {
                    shift_scroll_motion_x(doc, entry.scroller_id, shift);
                } else {
                    shift_scroll_motion(doc, entry.scroller_id, shift);
                }
                doc.queue_scroll_event(entry.scroller_id);
            }
        }
    }
}

/// Carry an anchoring adjustment of `id`'s vertical offset into its running
/// smooth scroll or pending wheel snap, so the next frame continues from the
/// adjusted offset instead of interpolating back to the content it left
/// (Chrome likewise adjusts the running scroll animation).
fn shift_scroll_motion(doc: &mut Document, id: u32, dy: f32) {
    for motion in doc.smooth_scrolls.iter_mut().filter(|motion| motion.element_id == id) {
        motion.start_y += dy;
        motion.target_y += dy;
        if let crate::types::ScrollMotionPhase::WheelGesture { origin_y, .. } = &mut motion.phase {
            *origin_y += dy;
        }
    }
}

/// `shift_scroll_motion` for a horizontal block axis.
fn shift_scroll_motion_x(doc: &mut Document, id: u32, dx: f32) {
    for motion in doc.smooth_scrolls.iter_mut().filter(|motion| motion.element_id == id) {
        motion.start_x += dx;
        motion.target_x += dx;
        if let crate::types::ScrollMotionPhase::WheelGesture { origin_x, .. } = &mut motion.phase {
            *origin_x += dx;
        }
    }
}

/// The root element's writing mode, which the viewport takes
/// (css-writing-modes-4 §8, principal writing mode).
fn principal_writing_mode(doc: &Document) -> crate::types::WritingMode {
    let html = if doc.root.tag == "html" {
        Some(&doc.root)
    } else {
        doc.root.effective_children().iter().find(|child| child.tag == "html")
    };
    html.unwrap_or(&doc.root).style.text.writing_mode
}

fn editable_focus(doc: &Document) -> Option<u32> {
    let node = doc.get_box_by_id(doc.focused_box)?;
    let editable = match node.tag.as_str() {
        "textarea" => true,
        "input" => node.attributes.get("type").is_none_or(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "text" | "search" | "tel" | "url" | "email" | "password" | "number"
            )
        }),
        _ => node.attributes.get("contenteditable").is_some_and(|value| {
            value.is_empty()
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("plaintext-only")
        }),
    };
    editable.then_some(node.node_id)
}

fn anchoring_suppressed_by_style(old: &ComputedStyle, new: &ComputedStyle) -> bool {
    old.box_.position != new.box_.position
        || old.box_.top != new.box_.top
        || old.box_.right != new.box_.right
        || old.box_.bottom != new.box_.bottom
        || old.box_.left != new.box_.left
        || old.spacing.margin_top != new.spacing.margin_top
        || old.spacing.margin_right != new.spacing.margin_right
        || old.spacing.margin_bottom != new.spacing.margin_bottom
        || old.spacing.margin_left != new.spacing.margin_left
        || old.spacing.padding_top != new.spacing.padding_top
        || old.spacing.padding_right != new.spacing.padding_right
        || old.spacing.padding_bottom != new.spacing.padding_bottom
        || old.spacing.padding_left != new.spacing.padding_left
        || old.box_.width != new.box_.width
        || old.box_.height != new.box_.height
        || old.box_.min_width != new.box_.min_width
        || old.box_.max_width != new.box_.max_width
        || old.box_.min_height != new.box_.min_height
        || old.box_.max_height != new.box_.max_height
        || old.effects.transform != new.effects.transform
        // `translate`, `rotate` and `scale` change the transform as surely.
        || old.effects.css_translate != new.effects.css_translate
        || old.effects.css_rotate != new.effects.css_rotate
        || old.effects.css_scale != new.effects.css_scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LayoutEngine;

    fn page(root_style: &str) -> (LayoutEngine, Document, u32, u32) {
        let html = format!(
            "<style>html,body{{margin:0}}html{{{root_style}}}\
             #before{{height:100px}}#anchor{{height:100px}}#after{{height:1200px}}</style>\
             <div id='before'></div><div id='anchor'></div><div id='after'></div>"
        );
        let mut doc = crate::html::parse_html(&html);
        let before = doc.query_selector("#before").unwrap();
        let anchor = doc.query_selector("#anchor").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 400.0);
        (engine, doc, before, anchor)
    }

    #[test]
    fn growth_above_the_viewport_keeps_the_anchor_in_place() {
        let (mut engine, mut doc, before, anchor) = page("");
        doc.scroll_y = 120.0;
        let old_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y - doc.scroll_y;
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        let new_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y - doc.scroll_y;
        assert!((new_view_y - old_view_y).abs() < 0.5);
        assert!((doc.scroll_y - 180.0).abs() < 0.5);
    }

    #[test]
    fn anchoring_shifts_a_running_smooth_scroll() {
        let (mut engine, mut doc, before, anchor) = page("");
        doc.scroll_y = 120.0;
        // A smooth scroll already under way: the layout's own frame tick
        // moves the offset before anchoring compensates on top of it.
        let start = std::time::Instant::now() - std::time::Duration::from_millis(50);
        doc.smooth_scrolls.push(crate::types::SmoothScrollState {
            element_id: 0, start_x: 0.0, start_y: 120.0, target_x: 0.0, target_y: 300.0,
            start_time: start, duration: std::time::Duration::from_secs(60),
            phase: crate::types::ScrollMotionPhase::Animation,
        });
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!(doc.scroll_y >= 180.0 - 0.5 && doc.scroll_y < 190.0, "{}", doc.scroll_y);
        let motion = doc.smooth_scrolls.iter().find(|m| m.element_id == 0).unwrap();
        assert!((motion.start_y - 180.0).abs() < 0.5 && (motion.target_y - 360.0).abs() < 0.5);
        // Later frames continue from the adjusted motion rather than jumping
        // back 60px, and the scroll still ends 60px further on.
        let y = doc.scroll_y;
        doc.tick_smooth_scrolls(std::time::Instant::now());
        assert!(doc.scroll_y >= y - 0.01, "{y} -> {}", doc.scroll_y);
        doc.tick_smooth_scrolls(start + std::time::Duration::from_secs(61));
        assert!((doc.scroll_y - 360.0).abs() < 0.5, "{}", doc.scroll_y);
        let _ = anchor;
    }

    #[test]
    fn vertical_rl_scroller_anchors_on_the_horizontal_block_axis() {
        // WPT css-scroll-anchoring/text-anchor-in-vertical-rl and
        // start-edge-in-block-layout-direction, with block anchors.
        let mut doc = crate::html::parse_html(
            "<style>body{margin:0}#s{writing-mode:vertical-rl;overflow:auto;width:300px;height:300px}\
             #before{width:100px}#anchor{width:100px}#after{width:1000px}</style>\
             <div id='s'><div id='before'></div><div id='anchor'></div><div id='after'></div></div>",
        );
        let scroller = doc.query_selector("#s").unwrap();
        let before = doc.query_selector("#before").unwrap();
        let anchor = doc.query_selector("#anchor").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 600.0;
        engine.layout(&mut doc, 800.0);
        doc.element_scroll_to(scroller, -120.0, 0.0);
        assert_eq!(doc.element_scroll_left(scroller), -120.0);
        let visual = |doc: &Document| doc.get_box_by_id(anchor).unwrap().layout.border_rect.x
            - doc.get_box_by_id(scroller).unwrap().layout.scroll_left;
        let old = visual(&doc);
        doc.set_style_property(before, "width", "160px");
        engine.layout(&mut doc, 800.0);
        assert!((doc.element_scroll_left(scroller) + 180.0).abs() < 0.5,
            "{}", doc.element_scroll_left(scroller));
        assert!((visual(&doc) - old).abs() < 0.5);
        assert_eq!(doc.element_scroll_top(scroller), 0.0, "no inline-axis adjustment");
    }

    /// WPT css-scroll-anchoring/text-anchor-in-vertical-rl: the anchor is
    /// the text node on the line at the scrollport's edge, not the 400px
    /// block holding it, so lines inserted before it in the same block move
    /// the scroll offset by their 100px.
    #[test]
    fn text_line_anchor_in_a_vertical_rl_scroller() {
        let mut doc = crate::html::parse_html(
            "<div id=container style='writing-mode:vertical-rl; overflow:auto; width:300px; height:300px;'>\
             <div style='width:300px; background:red;'></div>\
             <div style='width:400px; font-size:16px; line-height:25px;'>\
             <span id=displayMe style='color:red; display:none;'>FAIL<br>FAIL<br>FAIL<br>FAIL<br></span>\
             line<br></div>\
             <div id=displayMeToo style='display:none; width:300px; background:red;'></div></div>",
        );
        let container = doc.query_selector("#container").unwrap();
        let display_me = doc.query_selector("#displayMe").unwrap();
        let display_me_too = doc.query_selector("#displayMeToo").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 600.0;
        engine.layout(&mut doc, 800.0);
        doc.element_scroll_to(container, -300.0, 0.0);
        assert_eq!(doc.element_scroll_left(container), -300.0);
        doc.set_style_property(display_me, "display", "inline");
        doc.set_style_property(display_me_too, "display", "block");
        engine.layout(&mut doc, 800.0);
        assert_eq!(doc.element_scroll_left(container), -400.0);
    }

    /// A paragraph straddling the viewport's top edge anchors on its text,
    /// so a line inserted above the visible one keeps the visible line put.
    #[test]
    fn text_node_anchor_follows_its_line_in_horizontal_flow() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}p{margin:0;font:16px/20px sans-serif;width:300px}</style>\
             <p id=p><span id=x style='display:none'>new<br></span>one<br>two<br>three<br>four</p>\
             <div style='height:2000px'></div>",
        );
        let p = doc.query_selector("#p").unwrap();
        let x = doc.query_selector("#x").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 400.0);
        doc.scroll_y = 30.0;
        let selected = ViewportAnchor::capture(&doc, 400.0, 200.0).unwrap();
        assert_ne!(selected.node_id, p, "the partially visible paragraph descends to its text");
        assert!(doc.get_box_by_id(selected.node_id).unwrap().is_text_node());
        doc.set_style_property(x, "display", "inline");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_y - 50.0).abs() < 0.5, "{}", doc.scroll_y);
    }

    /// A vertical principal writing mode puts the viewport's block axis on x:
    /// anchoring adjusts `scrollX` by the anchor's block-start (left) edge.
    #[test]
    fn vertical_lr_viewport_anchors_on_scroll_x() {
        let mut doc = crate::html::parse_html(
            "<style>html{writing-mode:vertical-lr}html,body{margin:0}\
             div{height:100px}#before{width:100px}#anchor{width:100px}#after{width:2000px}</style>\
             <div id='before'></div><div id='anchor'></div><div id='after'></div>",
        );
        let before = doc.query_selector("#before").unwrap();
        let anchor = doc.query_selector("#anchor").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        doc.viewport_w = 400.0;
        doc.viewport_h = 200.0;
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.get_box_by_id(anchor).unwrap().layout.border_rect.x, 100.0);
        doc.scroll_x = 120.0;
        let captured = ViewportAnchor::capture(&doc, 400.0, 200.0).unwrap();
        assert_eq!((captured.node_id, captured.edge), (anchor, BlockEdge::Left));
        doc.set_style_property(before, "width", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_x - 180.0).abs() < 0.5, "{}", doc.scroll_x);
        assert_eq!(doc.scroll_y, 0.0, "no inline-axis adjustment");
    }

    #[test]
    fn individual_transform_changes_suppress_adjustment() {
        for (property, value) in [("translate", "10px"), ("rotate", "5deg"), ("scale", "1.1")] {
            let (mut engine, mut doc, before, anchor) = page("");
            doc.scroll_y = 120.0;
            doc.set_style_property(before, "height", "160px");
            doc.set_style_property(anchor, property, value);
            engine.layout(&mut doc, 400.0);
            assert!((doc.scroll_y - 120.0).abs() < 0.5, "{property}: {}", doc.scroll_y);
        }
    }

    #[test]
    fn overflow_anchor_none_disables_viewport_adjustment() {
        let (mut engine, mut doc, before, _) = page("overflow-anchor:none");
        doc.scroll_y = 120.0;
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_y - 120.0).abs() < 0.5);
    }

    #[test]
    fn changing_the_anchor_geometry_suppresses_adjustment() {
        let (mut engine, mut doc, before, anchor) = page("");
        doc.scroll_y = 120.0;
        doc.set_style_property(before, "height", "160px");
        doc.set_style_property(anchor, "height", "140px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_y - 120.0).abs() < 0.5);
    }

    #[test]
    fn excluded_subtree_is_not_selected_as_anchor() {
        let (_, mut doc, _, anchor) = page("");
        doc.scroll_y = 120.0;
        doc.set_style_property(anchor, "overflow-anchor", "none");
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 400.0);
        let selected = ViewportAnchor::capture(&doc, 400.0, 200.0).unwrap();
        assert_ne!(selected.node_id, anchor);
    }

    #[test]
    fn text_growth_above_viewport_anchors_no_cascade_layout() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#before{width:100px;font-size:20px;line-height:20px}\
             #anchor{height:100px}#after{height:1200px}</style>\
             <div id='before'>Short</div><div id='anchor'></div><div id='after'></div>",
        );
        let before = doc.query_selector("#before").unwrap();
        let anchor = doc.query_selector("#anchor").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 400.0);
        doc.scroll_y = 30.0;
        let old_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y - doc.scroll_y;
        doc.set_text_content(
            before,
            "Short text grows across several wrapped lines above us",
        );
        engine.layout_no_cascade(&mut doc, 400.0);
        let new_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y - doc.scroll_y;
        assert!((new_view_y - old_view_y).abs() < 0.5);
        assert!(doc.scroll_y > 30.0);
    }

    fn nested_page(scroller_style: &str) -> (LayoutEngine, Document, u32, u32, u32, u32) {
        let html = format!(
            "<style>html,body{{margin:0}}#above{{height:100px}}\
             #scroller{{height:150px;width:200px;overflow:auto;{scroller_style}}}\
             #before{{height:100px}}#anchor{{height:100px}}#after{{height:500px}}\
             #tail{{height:1000px}}</style>\
             <div id='above'></div><div id='scroller'>\
             <div id='before'></div><div id='anchor'></div><div id='after'></div>\
             </div><div id='tail'></div>"
        );
        let mut doc = crate::html::parse_html(&html);
        let above = doc.query_selector("#above").unwrap();
        let scroller = doc.query_selector("#scroller").unwrap();
        let before = doc.query_selector("#before").unwrap();
        let anchor = doc.query_selector("#anchor").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc.element_scroll_to(scroller, 0.0, 120.0);
        (engine, doc, above, scroller, before, anchor)
    }

    #[test]
    fn growth_inside_scroller_preserves_visible_child() {
        let (mut engine, mut doc, _, scroller, before, anchor) = nested_page("");
        let old_top = doc.element_scroll_top(scroller);
        let old_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y
            - doc.get_box_by_id(scroller).unwrap().layout.content_rect.y
            - old_top;
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        let new_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y
            - doc.get_box_by_id(scroller).unwrap().layout.content_rect.y
            - doc.element_scroll_top(scroller);
        assert!((new_view_y - old_view_y).abs() < 0.5);
        assert!((doc.element_scroll_top(scroller) - 180.0).abs() < 0.5);
        assert_eq!(doc.scroll_y, 0.0);
    }

    #[test]
    fn moving_the_whole_scroller_does_not_change_its_scroll_top() {
        let (mut engine, mut doc, above, scroller, _, _) = nested_page("");
        doc.set_style_property(above, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(scroller) - 120.0).abs() < 0.5);
    }

    #[test]
    fn scroll_container_overflow_anchor_none_opts_out() {
        let (mut engine, mut doc, _, scroller, before, _) = nested_page("overflow-anchor:none");
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(scroller) - 120.0).abs() < 0.5);
    }

    #[test]
    fn explicit_nested_scroll_suppresses_pending_anchor_adjustment() {
        let (_, mut doc, _, scroller, _, anchor) = nested_page("");
        let anchors = ElementAnchors::capture(&doc);
        assert_eq!(anchors.0.len(), 1);
        doc.element_scroll_to(scroller, 0.0, 180.0);
        doc.get_box_by_id_mut(anchor).unwrap().layout.border_rect.y += 60.0;
        anchors.adjust(&mut doc);
        assert!((doc.element_scroll_top(scroller) - 180.0).abs() < 0.5);
    }

    #[test]
    fn scrolling_one_element_does_not_suppress_other_element_anchor() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}.port{height:100px;width:200px;overflow:auto}\
             .before{height:100px}.anchor{height:100px}.after{height:500px}</style>\
             <div id='a' class='port'><div class='before'></div><div id='aa' class='anchor'></div>\
             <div class='after'></div></div>\
             <div id='b' class='port'><div class='before'></div><div id='ba' class='anchor'></div>\
             <div class='after'></div></div>",
        );
        let a = doc.query_selector("#a").unwrap();
        let b = doc.query_selector("#b").unwrap();
        let aa = doc.query_selector("#aa").unwrap();
        let ba = doc.query_selector("#ba").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc.element_scroll_to(a, 0.0, 120.0);
        doc.element_scroll_to(b, 0.0, 120.0);
        let anchors = ElementAnchors::capture(&doc);
        assert_eq!(anchors.0.len(), 2);
        assert!(anchors.0.iter().any(|entry| entry.anchor.node_id == aa));
        assert!(anchors.0.iter().any(|entry| entry.anchor.node_id == ba));
        doc.element_scroll_to(a, 0.0, 180.0);
        doc.get_box_by_id_mut(aa).unwrap().layout.border_rect.y += 30.0;
        doc.get_box_by_id_mut(ba).unwrap().layout.border_rect.y += 30.0;
        anchors.adjust(&mut doc);
        assert!((doc.element_scroll_top(a) - 180.0).abs() < 0.5);
        assert!((doc.element_scroll_top(b) - 150.0).abs() < 0.5);
    }

    #[test]
    fn nested_growth_does_not_move_the_viewport() {
        let (mut engine, mut doc, _, scroller, before, _) = nested_page("");
        doc.scroll_y = 50.0;
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_y - 50.0).abs() < 0.5);
        assert!((doc.element_scroll_top(scroller) - 180.0).abs() < 0.5);
    }

    #[test]
    fn positioned_scroller_still_anchors_its_own_contents() {
        let (mut engine, mut doc, _, scroller, before, _) =
            nested_page("position:absolute;top:100px");
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(scroller) - 180.0).abs() < 0.5);
    }

    fn nested_scrollers_page() -> (LayoutEngine, Document, u32, u32, u32) {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#outer{overflow:hidden;width:300px;height:300px}\
             #inner{overflow:auto;width:300px;height:1200px}#before{height:0}\
             #anchor{height:100px}#after{height:2000px}</style>\
             <div id='outer'><div id='inner'><div id='before'></div>\
             <div id='anchor'></div><div id='after'></div></div></div>",
        );
        let outer = doc.query_selector("#outer").unwrap();
        let inner = doc.query_selector("#inner").unwrap();
        let before = doc.query_selector("#before").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 400.0;
        engine.layout(&mut doc, 400.0);
        (engine, doc, outer, inner, before)
    }

    /// css-scroll-anchoring-1 §2.2 (WPT `nested-overflow-subtree-layout`):
    /// a partially visible nested scroller is descended into, so the outer
    /// scroller anchors on content inside an unscrolled inner one.
    #[test]
    fn outer_scroller_anchors_inside_an_unscrolled_nested_scroller() {
        let (mut engine, mut doc, outer, inner, before) = nested_scrollers_page();
        doc.element_scroll_to(outer, 0.0, 70.0);
        doc.set_style_property(before, "height", "90px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(outer) - 160.0).abs() < 0.5,
            "outer {}", doc.element_scroll_top(outer));
        assert_eq!(doc.element_scroll_top(inner), 0.0);
    }

    /// When the inner scroller compensates the growth itself, the outer one
    /// sees no movement: inner offsets count in the outer's frame and deeper
    /// scrollers adjust first.
    #[test]
    fn nested_scroller_compensation_is_not_applied_twice() {
        let (mut engine, mut doc, outer, inner, before) = nested_scrollers_page();
        doc.element_scroll_to(inner, 0.0, 40.0);
        doc.element_scroll_to(outer, 0.0, 70.0);
        doc.set_style_property(before, "height", "90px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(inner) - 130.0).abs() < 0.5,
            "inner {}", doc.element_scroll_top(inner));
        assert!((doc.element_scroll_top(outer) - 70.0).abs() < 0.5,
            "outer {}", doc.element_scroll_top(outer));
    }

    #[test]
    fn programmatically_scrolled_hidden_overflow_survives_relayout() {
        let (mut engine, mut doc, _, scroller, before, _) = nested_page("overflow:hidden");
        assert!((doc.element_scroll_top(scroller) - 120.0).abs() < 0.5);
        doc.set_style_property(before, "height", "160px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(scroller) - 180.0).abs() < 0.5);
    }

    #[test]
    fn nested_text_growth_anchors_no_cascade_layout() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#scroller{height:120px;width:200px;overflow:auto}\
             #before{width:100px;font-size:20px;line-height:20px}\
             #anchor{height:100px}#after{height:500px}</style>\
             <div id='scroller'><div id='before'>Short</div>\
             <div id='anchor'></div><div id='after'></div></div>",
        );
        let scroller = doc.query_selector("#scroller").unwrap();
        let before = doc.query_selector("#before").unwrap();
        let anchor = doc.query_selector("#anchor").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc.element_scroll_to(scroller, 0.0, 30.0);
        let old_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y
            - doc.get_box_by_id(scroller).unwrap().layout.content_rect.y
            - doc.element_scroll_top(scroller);
        doc.set_text_content(
            before,
            "Short text grows across several wrapped lines above us",
        );
        engine.layout_no_cascade(&mut doc, 400.0);
        let new_view_y = doc.get_box_by_id(anchor).unwrap().layout.border_rect.y
            - doc.get_box_by_id(scroller).unwrap().layout.content_rect.y
            - doc.element_scroll_top(scroller);
        assert!((new_view_y - old_view_y).abs() < 0.5);
        assert!(doc.element_scroll_top(scroller) > 30.0);
    }

    #[test]
    fn clipped_descendant_cannot_become_viewport_anchor() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#clip{height:50px;overflow:clip}\
             #hidden{position:relative;top:60px;height:100px}\
             #tail{height:1000px}</style>\
             <div id='clip'><div id='hidden'></div></div><div id='tail'></div>",
        );
        let clip = doc.query_selector("#clip").unwrap();
        let hidden = doc.query_selector("#hidden").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 100.0;
        engine.layout(&mut doc, 400.0);
        doc.scroll_y = 30.0;
        let selected = ViewportAnchor::capture(&doc, 400.0, 100.0).unwrap();
        assert_eq!(selected.node_id, clip);
        assert_ne!(selected.node_id, hidden);
    }

    #[test]
    fn horizontally_offscreen_candidate_is_not_selected() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#off{position:relative;left:600px;width:100px;height:50px}\
             #visible{width:100px;height:100px}#tail{height:1000px}</style>\
             <div id='off'></div><div id='visible'></div><div id='tail'></div>",
        );
        let off = doc.query_selector("#off").unwrap();
        let visible = doc.query_selector("#visible").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 100.0;
        engine.layout(&mut doc, 400.0);
        doc.scroll_y = 30.0;
        let selected = ViewportAnchor::capture(&doc, 400.0, 100.0).unwrap();
        assert_ne!(selected.node_id, off);
        assert_eq!(selected.node_id, visible);
    }

    #[test]
    fn editable_focus_takes_priority_over_earlier_visible_box() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#before{height:50px}#after{height:1000px}</style>\
             <div id='before'></div><input id='focus'><div id='after'></div>",
        );
        let before = doc.query_selector("#before").unwrap();
        let focus = doc.query_selector("#focus").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 100.0;
        engine.layout(&mut doc, 400.0);
        doc.scroll_y = 20.0;
        doc.focused_box = before;
        let non_editable = ViewportAnchor::capture(&doc, 400.0, 100.0).unwrap();
        assert_ne!(non_editable.node_id, focus);
        doc.focused_box = focus;
        let selected = ViewportAnchor::capture(&doc, 400.0, 100.0).unwrap();
        assert_eq!(selected.node_id, focus);
        doc.set_style_property(before, "height", "80px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_y - 50.0).abs() < 0.5);
    }

    #[test]
    fn editable_focus_inside_nested_scroller_takes_priority() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#scroller{height:100px;width:200px;overflow:auto}\
             #before{height:100px}#after{height:600px}</style>\
             <div id='scroller'><div id='before'></div><input id='focus'>\
             <div id='after'></div></div>",
        );
        let scroller = doc.query_selector("#scroller").unwrap();
        let before = doc.query_selector("#before").unwrap();
        let focus = doc.query_selector("#focus").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc.element_scroll_to(scroller, 0.0, 80.0);
        doc.focused_box = focus;
        let anchors = ElementAnchors::capture(&doc);
        assert_eq!(anchors.0.len(), 1);
        assert_eq!(anchors.0[0].anchor.node_id, focus);
        doc.set_style_property(before, "height", "130px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(scroller) - 110.0).abs() < 0.5);
    }

    #[test]
    fn editable_focus_inside_deeply_scrolled_port_takes_priority() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#scroller{height:100px;width:200px;overflow:auto}\
             #before{height:130px}#after{height:600px}</style>\
             <div id='scroller'><div id='before'></div><input id='focus'>\
             <div id='after'></div></div>",
        );
        let scroller = doc.query_selector("#scroller").unwrap();
        let focus = doc.query_selector("#focus").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc.element_scroll_to(scroller, 0.0, 120.0);
        doc.focused_box = focus;
        let anchors = ElementAnchors::capture(&doc);
        assert_eq!(anchors.0.len(), 1);
        assert_eq!(anchors.0[0].anchor.node_id, focus);
    }

    #[test]
    fn viewport_scroll_padding_changes_anchor_selection() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}html{scroll-padding-top:40px}\
             #before{height:60px}#visible{height:20px}#after{height:1000px}</style>\
             <div id='before'></div><div id='visible'></div><div id='after'></div>",
        );
        let before = doc.query_selector("#before").unwrap();
        let visible = doc.query_selector("#visible").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 100.0;
        engine.layout(&mut doc, 400.0);
        doc.scroll_y = 30.0;
        assert_eq!(
            ViewportAnchor::capture(&doc, 400.0, 100.0).unwrap().node_id,
            visible
        );
        doc.set_style_property(before, "height", "90px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.scroll_y - 60.0).abs() < 0.5);
    }

    #[test]
    fn nested_scroll_padding_percent_changes_anchor_selection() {
        let mut doc = crate::html::parse_html(
            "<style>html,body{margin:0}#scroller{height:100px;width:200px;overflow:auto;\
             scroll-padding-top:40%}#before{height:60px}#visible{height:20px}\
             #after{height:500px}</style><div id='scroller'>\
             <div id='before'></div><div id='visible'></div><div id='after'></div></div>",
        );
        let scroller = doc.query_selector("#scroller").unwrap();
        let before = doc.query_selector("#before").unwrap();
        let visible = doc.query_selector("#visible").unwrap();
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc.element_scroll_to(scroller, 0.0, 30.0);
        let anchors = ElementAnchors::capture(&doc);
        assert_eq!(anchors.0.len(), 1);
        assert_eq!(anchors.0[0].anchor.node_id, visible);
        doc.set_style_property(before, "height", "90px");
        engine.layout(&mut doc, 400.0);
        assert!((doc.element_scroll_top(scroller) - 60.0).abs() < 0.5);
    }
}
