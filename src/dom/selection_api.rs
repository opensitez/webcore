//! The document's `Selection` (Selection API, W3C WD 2024 / Chrome 155).
//!
//! A selection holds at most one range, kept in the document's live
//! [`RangeStore`](crate::dom::range::RangeStore), so DOM mutations move its
//! boundary points like any other live range, and `getRangeAt(0)` hands out
//! that same range: changing it changes the selection.
//!
//! Painting stays with the [`Editor`](crate::dom::Editor), which draws
//! selections in rendered-text ("flat") byte offsets of the box that owns the
//! line geometry. Every change made here is pushed into the editor (DOM
//! boundary → owner box + flat offset), and a selection the user made with
//! the mouse or keyboard is pulled back into DOM boundary points the next
//! time script asks. The two directions align a text node's data with its
//! rendered text character by character, so collapsed white space and
//! newlines map to the rendered space they became.
//!
//! Return values follow the rest of the DOM API: `false`/`None` is the
//! exception the IDL would throw (`IndexSizeError`, `InvalidNodeTypeError`,
//! `InvalidStateError`, `NotFoundError`).

use crate::dom::range::RangeState;
use crate::types::{Display, Document, WebCore};
use std::cmp::Ordering;

/// What the editor looked like when the DOM selection last matched it.
type EditorSnapshot = (Option<u32>, usize, Option<u32>, usize, usize, usize);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DomSelection {
    /// The selection's range in `Document::ranges`.
    range: Option<u32>,
    /// `None` for a selection that was never given a direction (`collapse`).
    backward: Option<bool>,
    synced: Option<EditorSnapshot>,
}

const DOCUMENT_TYPE_NODE: u16 = 10;

fn editor_snapshot(doc: &Document) -> EditorSnapshot {
    let editor = &doc.editor;
    (editor.caret_box, editor.caret_local, editor.selection_anchor_box, editor.sel_anchor,
        editor.sel_start, editor.sel_end)
}

/// `(raw byte, flat byte)` pairs at every char boundary of `raw`, aligning a
/// text node's data with the rendered text it produced. Collapsed white
/// space maps to the flat position after the space it collapsed into.
fn align(raw: &str, flat: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(raw.len() + 1);
    let mut position = 0;
    for (index, ch) in raw.char_indices() {
        out.push((index, position));
        let Some(rendered) = flat[position..].chars().next() else { continue };
        let same = rendered == ch
            || (ch.is_whitespace() && rendered.is_whitespace())
            || ch.to_lowercase().eq(rendered.to_lowercase());
        if same || !ch.is_whitespace() {
            position += rendered.len_utf8();
        }
    }
    out.push((raw.len(), position));
    out
}

fn utf16_to_byte(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (index, ch) in text.char_indices() {
        if seen >= units {
            return index;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

/// Does this box lay out its own lines (an inline formatting context root)?
/// A text node laid out as its own box (a bare flex or grid item, with its
/// own lines) owns them too (WPT css-highlight-api
/// `custom-highlight-painting-display-types`).
fn owns_lines(node: &WebCore) -> bool {
    node.node_id != 0 && if node.is_text_node() {
        !node.layout.line_cache.is_empty()
    } else {
        !matches!(node.used_display(), Display::Inline | Display::Contents | Display::None)
    }
}

/// Whether an anonymous box below `node` (at any depth) lays out lines.
fn anonymous_box_with_lines(node: &WebCore) -> bool {
    node.children.iter().any(|child| child.node_id == 0
        && (!child.layout.line_cache.is_empty() || anonymous_box_with_lines(child)))
}

/// `target`'s `[start, end)` in `owner`'s flat text, at any depth:
/// `flat_text_child_range` answers only for direct children, so a nested
/// node adds its offset within each inline ancestor.
fn nested_flat_range(owner: &WebCore, target: &WebCore) -> Option<(usize, usize)> {
    fn contains(node: &WebCore, target: &WebCore) -> bool {
        std::ptr::eq(node, target) || node.children.iter().any(|child| contains(child, target))
    }
    if std::ptr::eq(owner, target) {
        return Some((0, crate::layout::inline_layout::collect_flat_text(target).len()));
    }
    if owner.children.iter().any(|child| std::ptr::eq(child, target)) {
        return crate::layout::inline_layout::flat_text_child_range(owner, target);
    }
    let child = owner.children.iter().find(|child| contains(child, target))?;
    let (start, _) = crate::layout::inline_layout::flat_text_child_range(owner, child)?;
    let (lo, hi) = nested_flat_range(child, target)?;
    Some((start + lo, start + hi))
}

impl Document {
    /// The box whose flat text holds `id`: the nearest block container
    /// ancestor-or-self.
    fn selection_owner(&self, id: u32) -> Option<u32> {
        let mut current = id;
        for _ in 0..4096 {
            if current == 0 {
                return None;
            }
            if let Some(node) = self.get_node(current)
                && owns_lines(node)
            {
                return Some(current);
            }
            current = self.parent_node(current);
        }
        None
    }

    /// A DOM boundary point as `(owner box, flat byte offset)`.
    fn boundary_to_flat(&self, node: u32, offset: usize) -> Option<(u32, usize)> {
        let kind = self.node_type(node);
        if kind == 3 || kind == 4 {
            // The text node itself when it lays out its own lines.
            let owner = self.selection_owner(node)?;
            let owner_node = self.get_node(owner)?;
            // An owner without line boxes (a block of blocks or floats, whose
            // only text is the white space between them) renders none of
            // this text: no position in it (the caller moves on to a
            // sibling with rendered text; WPT `active-selection-031`).
            if owner_node.layout.line_cache.is_empty() && !anonymous_box_with_lines(owner_node) {
                return None;
            }
            let text_node = self.get_node(node)?;
            // White space between block-level siblings (blocks, floats)
            // renders nothing either, even when the owner keeps a line for
            // it: the position is in the sibling's text instead.
            if text_node.text.chars().all(char::is_whitespace)
                && self.get_node(self.parent_node(node)).is_some_and(|parent| parent.children.iter()
                    .any(|sibling| owns_lines(sibling) && sibling.used_display() != Display::InlineBlock))
            {
                return None;
            }
            let (start, end) = nested_flat_range(owner_node, text_node)?;
            let flat = crate::layout::inline_layout::collect_flat_text(owner_node);
            let raw = &text_node.text;
            let byte = utf16_to_byte(raw, offset);
            let rendered = flat.get(start..end).unwrap_or("");
            let mapped = align(raw, rendered).into_iter()
                .find(|&(raw_byte, _)| raw_byte >= byte).map_or(rendered.len(), |(_, flat)| flat);
            return Some((owner, start + mapped));
        }
        let children = self.child_nodes(node);
        let offset = offset.min(children.len());
        // Before child `offset`: the first text position inside it, or where
        // the child itself sits in its owner's text. A child with no rendered
        // text (white space between block children, as `selectNodeContents`
        // of a container of floats starts on; WPT `active-selection-031`)
        // passes to the next one; a text child that maps to no position is
        // skipped rather than pinned to the container's own flat text.
        for &child in &children[offset..] {
            if let Some(found) = self.child_edge_to_flat(child, true) {
                return Some(found);
            }
        }
        // After the last child (or the last one before `offset` with a
        // rendered position).
        for &child in children[..offset].iter().rev() {
            if let Some(found) = self.child_edge_to_flat(child, false) {
                return Some(found);
            }
        }
        self.node_edge_to_flat(node, offset == 0)
    }

    /// The start (or end) of a container's child as a flat position: its
    /// first (or last) rendered text, else the child's own edge; a text
    /// child that renders no text yields none.
    fn child_edge_to_flat(&self, child: u32, start: bool) -> Option<(u32, usize)> {
        let kind = self.node_type(child);
        if kind == 3 || kind == 4 {
            return self.boundary_to_flat(child, if start { 0 } else { self.node_length(child) });
        }
        if let Some(text) = self.first_text_in(child, start)
            && let Some(found) = self.boundary_to_flat(text, if start { 0 } else { self.node_length(text) })
        {
            return Some(found);
        }
        // A child with no box (`display: none`, a body's trailing
        // `<script>`) has no edge to stand on: the caller moves on to the
        // previous (or next) sibling's text instead of pinning the
        // boundary to the container's own flat text.
        if self.get_node(child).is_some_and(|n| n.used_display() == Display::None) {
            return None;
        }
        self.node_edge_to_flat(child, start)
    }

    /// The start (or end) of `node`'s own range in its owner's flat text.
    fn node_edge_to_flat(&self, node: u32, start: bool) -> Option<(u32, usize)> {
        let target = self.get_node(node)?;
        if owns_lines(target) {
            let len = crate::layout::inline_layout::collect_flat_text(target).len();
            return Some((node, if start { 0 } else { len }));
        }
        let owner = self.selection_owner(self.parent_node(node))?;
        let (lo, hi) = nested_flat_range(self.get_node(owner)?, target)?;
        Some((owner, if start { lo } else { hi }))
    }

    /// The first (or last) rendered text node in `node`'s subtree.
    fn first_text_in(&self, node: u32, first: bool) -> Option<u32> {
        let kind = self.node_type(node);
        if kind == 3 || kind == 4 {
            return Some(node);
        }
        // A node with no box (`display: none`, or a `<script>` the render
        // tree dropped) renders no text: a selection ending after a body's
        // trailing `<script>` (WPT css-text-decor
        // `text-decoration-color-selection-pseudo-01`) ends in the text
        // before it, not in the script's source.
        if self.get_node(node).is_none_or(|n| n.used_display() == Display::None) {
            return None;
        }
        let mut children = self.child_nodes(node);
        if !first {
            children.reverse();
        }
        children.into_iter().find_map(|child| self.first_text_in(child, first))
    }

    /// `(owner box, flat offset)` back to a DOM boundary point: the text node
    /// whose rendered text holds the offset.
    fn flat_to_boundary(&self, owner: u32, flat_offset: usize) -> Option<(u32, usize)> {
        fn texts<'a>(node: &'a WebCore, out: &mut Vec<&'a WebCore>) {
            for child in &node.children {
                if child.is_text_node() {
                    out.push(child);
                } else if child.used_display() != Display::None
                    && (child.node_id == 0 || !owns_lines(child))
                {
                    texts(child, out);
                }
            }
        }
        let owner_node = self.get_node(owner)?;
        let flat = crate::layout::inline_layout::collect_flat_text(owner_node);
        let mut nodes = Vec::new();
        texts(owner_node, &mut nodes);
        let mut best = None;
        for text in nodes.into_iter().take(4096) {
            let Some((start, end)) = nested_flat_range(owner_node, text)
            else { continue };
            if flat_offset < start || flat_offset > end {
                continue;
            }
            let rendered = flat.get(start..end).unwrap_or("");
            let local = flat_offset - start;
            let raw = align(&text.text, rendered).into_iter()
                .find(|&(_, flat)| flat >= local).map_or(text.text.len(), |(raw, _)| raw);
            best = Some((text.node_id, byte_to_utf16(&text.text, raw)));
            if flat_offset < end {
                break;
            }
        }
        best.or(Some((owner, 0)).filter(|_| flat_offset == 0))
    }

    /// Convert the native editor's current anchor and focus to DOM boundaries.
    fn editor_selection_range(&self) -> Option<(RangeState, bool)> {
        let focus_box = self.editor.caret_box?;
        if self.get_node(focus_box).is_some_and(crate::types::is_text_input) {
            return None;
        }
        let anchor_box = self.editor.selection_anchor_box.unwrap_or(focus_box);
        let (anchor_offset, focus_offset) = if self.editor.has_selection() {
            (self.editor.sel_anchor, self.editor.caret_local)
        } else {
            (self.editor.caret_local, self.editor.caret_local)
        };
        let anchor = self.flat_to_boundary(anchor_box, anchor_offset)?;
        let focus = self.flat_to_boundary(focus_box, focus_offset)?;
        let backward = self.compare_points(focus.0, focus.1, anchor.0, anchor.1) == Some(Ordering::Less);
        let (start, end) = if backward { (focus, anchor) } else { (anchor, focus) };
        Some((RangeState {
            start_container: start.0, start_offset: start.1,
            end_container: end.0, end_offset: end.1,
        }, backward))
    }

    /// Bring the DOM selection up to date with a selection the user made.
    fn pull_editor_selection(&mut self) {
        let snapshot = editor_snapshot(self);
        if self.editor.dom_selection.synced == Some(snapshot) {
            return;
        }
        self.editor.dom_selection.synced = Some(snapshot);
        if self.editor.caret_box.is_none() {
            self.editor.dom_selection.range = None;
            self.editor.dom_selection.backward = None;
            return;
        }
        let Some((range, backward)) = self.editor_selection_range() else { return };
        self.editor.dom_selection.range = Some(self.ranges.insert(range));
        self.editor.dom_selection.backward = Some(backward);
    }

    /// Paint what the DOM selection now holds.
    fn push_selection_to_editor(&mut self) {
        let state = self.selection_state();
        let mapped = state.and_then(|(range, backward)| {
            let start = self.boundary_to_flat(range.start_container, range.start_offset)?;
            let end = self.boundary_to_flat(range.end_container, range.end_offset)?;
            Some(if backward { (end, start) } else { (start, end) })
        });
        let editor = &mut self.editor;
        match mapped {
            Some(((anchor_box, anchor), (focus_box, focus))) => {
                editor.selection_anchor_box = Some(anchor_box);
                editor.caret_box = Some(focus_box);
                editor.sel_anchor = anchor;
                editor.caret_local = focus;
                editor.sel_start = anchor.min(focus);
                editor.sel_end = anchor.max(focus);
                editor.caret_at_line_start = false;
                editor.selection_only = !editor.is_editable(&self.root, focus_box);
            }
            None => {
                editor.caret_box = None;
                editor.selection_anchor_box = None;
                editor.sel_start = 0;
                editor.sel_end = 0;
                editor.sel_anchor = 0;
                editor.caret_local = 0;
            }
        }
        self.editor.dom_selection.synced = Some(editor_snapshot(self));
    }

    /// The selection's range and whether it is backward.
    fn selection_state(&self) -> Option<(RangeState, bool)> {
        let selection = self.editor.dom_selection;
        let range = self.ranges.get(selection.range?)?;
        Some((range, selection.backward.unwrap_or(false)))
    }

    /// The selection's range after pulling a mouse or keyboard selection
    /// from the editor.
    pub(crate) fn pulled_selection_range(&mut self) -> Option<RangeState> {
        self.pull_editor_selection();
        self.selection_state().map(|(range, _)| range)
    }

    /// The selection range's boundary points as last set by script or pulled
    /// from the editor, without pulling (a change-detection key).
    pub(crate) fn selection_range_points(&self) -> Option<(u32, usize, u32, usize)> {
        self.selection_state().map(|(range, _)|
            (range.start_container, range.start_offset, range.end_container, range.end_offset))
    }

    /// Whether the selection's range selects some of `node`'s contents,
    /// without pulling a mouse selection. The
    /// css-contain-2 §4.1 relevance check calls this from `&self`.
    pub(crate) fn selection_range_intersects(&self, node: u32) -> bool {
        let Some((range, _)) = self.selection_state() else { return false };
        if !self.in_document(node) || self.tree_root(range.start_container) != self.document_node() {
            return false;
        }
        let length = self.node_length(node);
        // Strict: a boundary point exactly at the node's start or end selects
        // none of its contents.
        self.compare_points(range.start_container, range.start_offset, node, length)
            .is_some_and(|order| order == Ordering::Less)
            && self.compare_points(range.end_container, range.end_offset, node, 0)
                .is_some_and(|order| order == Ordering::Greater)
    }

    fn in_document(&self, node: u32) -> bool {
        node != 0 && self.tree_root(node) == self.document_node()
    }

    /// The stretches the `text=` directives of a fragment directive match:
    /// for each, the first case-insensitive match of its start text, or from
    /// there to the first match of its end text. Prefix and suffix terms
    /// (`prefix-,` / `,-suffix`) and word-boundary checks are not applied.
    pub(crate) fn text_directive_segments(&self, directive: &str) -> Vec<(u32, usize, usize)> {
        // Only boxes that lay out lines: an outer block's flat text can
        // repeat its descendants' text.
        fn owners(node: &WebCore, out: &mut Vec<u32>) {
            if node.used_display() == Display::None { return; }
            if owns_lines(node) && (!node.layout.line_cache.is_empty() || node.children.iter()
                .any(|child| child.node_id == 0 && !child.layout.line_cache.is_empty()))
            {
                out.push(node.node_id);
            }
            for child in &node.children { owners(child, out); }
        }
        let mut boxes = Vec::new();
        owners(&self.root, &mut boxes);
        // A box's flat text repeats its block descendants' text; a box that
        // owns lines only through anonymous children (a `white-space: pre`
        // body's line breaks around its paragraphs) matches only inside
        // those children's own text, so a paragraph's words are found in
        // the paragraph (WPT css-pseudo `highlight-painting-shadows-*`).
        // The texts are searched folded (URL Fragment Text Directives
        // §3.3.1 "find a string in range" compares case-insensitively with
        // white space collapsed: a no-break space or a run of spaces is one
        // space; WPT css-pseudo `target-text-007`); `map` takes a folded
        // byte offset back to the flat text, a run's end to the run's end.
        let texts: Vec<(u32, String, Vec<usize>, Option<Vec<(usize, usize)>>)> = boxes.into_iter().filter_map(|id| {
            let node = self.get_node(id)?;
            let own = node.layout.line_cache.is_empty().then(|| node.children.iter()
                .filter(|child| child.node_id == 0 && !child.layout.line_cache.is_empty())
                .filter_map(|child| crate::layout::inline_layout::flat_text_child_range(node, child)).collect());
            let (folded, map) = fold_directive_text(&crate::layout::inline_layout::collect_flat_text(node));
            Some((id, folded, map, own))
        }).collect();
        // URL Fragment Text Directives §3.3.1 "find a string in range": a
        // term matches only at word boundaries (`me` does not match inside
        // `segments`; WPT css-pseudo `target-text-003`).
        let find = |needle: &str, from: (usize, usize)| -> Option<(usize, usize, usize)> {
            (from.0..texts.len()).find_map(|index| {
                let start = if index == from.0 { from.1 } else { 0 };
                let (_, text, map, own) = &texts[index];
                let boundary = |at: usize| text[..at].chars().next_back().is_none_or(|ch| !ch.is_alphanumeric());
                let boundary_after = |at: usize| text[at..].chars().next().is_none_or(|ch| !ch.is_alphanumeric());
                let owned = |at: usize| own.as_ref().is_none_or(|ranges| ranges.iter()
                    .any(|&(lo, hi)| lo <= map[at] && map[at + needle.len()] <= hi));
                text.get(start..)?.match_indices(needle).map(|(at, _)| start + at)
                    .find(|&at| owned(at) && boundary(at) && boundary_after(at + needle.len()))
                    .map(|at| (index, at, at + needle.len()))
            })
        };
        let mut out = Vec::new();
        for item in directive.split('&') {
            let Some(value) = item.strip_prefix("text=") else { continue };
            let terms: Vec<String> = value.split(',')
                .map(|term| fold_directive_text(&crate::dom::url::decode_fragment(term)).0).collect();
            let terms: Vec<&String> = terms.iter().enumerate().filter(|(index, term)|
                !(*index == 0 && term.ends_with('-') && terms.len() > 1)
                    && !(term.starts_with('-') && *index > 0)).map(|(_, term)| term).collect();
            let Some(start_text) = terms.first().filter(|term| !term.is_empty()) else { continue };
            let Some((first, at, start_end)) = find(start_text, (0, 0)) else { continue };
            let (last, end) = match terms.get(1).filter(|term| !term.is_empty()) {
                Some(end_text) => match find(end_text, (first, start_end)) {
                    Some((last, _, end_at)) => (last, end_at),
                    None => continue,
                },
                None => (first, start_end),
            };
            for (index, (id, _, map, _)) in texts.iter().enumerate().take(last + 1).skip(first) {
                let lo = if index == first { map[at] } else { 0 };
                let hi = if index == last { map[end] } else { map[map.len() - 1] };
                if lo < hi { out.push((*id, lo, hi)); }
            }
        }
        out
    }

    /// A range as painted stretches `(owner box, flat start, flat end)`, in
    /// tree order across every line-owning box between its ends. Unlike a
    /// user selection, `user-select` does not cut it (custom highlights).
    pub(crate) fn range_paint_segments(&self, range: RangeState) -> Vec<(u32, usize, usize)> {
        if !self.in_document(range.start_container) || !self.in_document(range.end_container) {
            return Vec::new();
        }
        let (Some((first, lo)), Some((last, hi))) = (
            self.boundary_to_flat(range.start_container, range.start_offset),
            self.boundary_to_flat(range.end_container, range.end_offset),
        ) else { return Vec::new() };
        if first == last {
            return if lo < hi { vec![(first, lo, hi)] } else { Vec::new() };
        }
        fn owners(node: &WebCore, out: &mut Vec<u32>) {
            if node.used_display() == Display::None { return; }
            if owns_lines(node) { out.push(node.node_id); }
            for child in &node.children { owners(child, out); }
        }
        let mut boxes = Vec::new();
        owners(&self.root, &mut boxes);
        let (Some(a), Some(b)) = (boxes.iter().position(|&id| id == first), boxes.iter().position(|&id| id == last))
        else { return Vec::new() };
        if a > b { return Vec::new(); }
        boxes[a..=b].iter().filter_map(|&id| {
            let len = crate::layout::inline_layout::collect_flat_text(self.get_node(id)?).len();
            let start = if id == first { lo.min(len) } else { 0 };
            let end = if id == last { hi.min(len) } else { len };
            (start < end).then_some((id, start, end))
        }).collect()
    }

    fn set_dom_selection_range(&mut self, state: RangeState, backward: Option<bool>) {
        let range = self.ranges.insert(state);
        self.editor.dom_selection.range = Some(range);
        self.editor.dom_selection.backward = backward;
        self.push_selection_to_editor();
    }

    // ─── Attributes ─────────────────────────────────────────────────────────

    /// `selection.rangeCount`.
    pub fn selection_range_count(&mut self) -> usize {
        self.pull_editor_selection();
        usize::from(self.selection_state().is_some())
    }

    /// `selection.getRangeAt(index)`: the selection's own live range.
    pub fn selection_get_range_at(&mut self, index: usize) -> Option<u32> {
        self.pull_editor_selection();
        self.selection_state()?;
        (index == 0).then_some(self.editor.dom_selection.range?)
    }

    /// `(selection.anchorNode, selection.anchorOffset)`; `None` is null.
    pub fn selection_anchor(&mut self) -> Option<(u32, usize)> {
        self.pull_editor_selection();
        let (range, backward) = self.selection_state()?;
        Some(if backward { (range.end_container, range.end_offset) }
            else { (range.start_container, range.start_offset) })
    }

    /// `(selection.focusNode, selection.focusOffset)`.
    pub fn selection_focus(&mut self) -> Option<(u32, usize)> {
        self.pull_editor_selection();
        let (range, backward) = self.selection_state()?;
        Some(if backward { (range.start_container, range.start_offset) }
            else { (range.end_container, range.end_offset) })
    }

    /// `selection.isCollapsed`: true with no range.
    pub fn selection_is_collapsed(&mut self) -> bool {
        self.pull_editor_selection();
        self.selection_state().is_none_or(|(range, _)|
            range.start_container == range.end_container && range.start_offset == range.end_offset)
    }

    /// `selection.type`: `"None"`, `"Caret"` or `"Range"`.
    pub fn selection_type(&mut self) -> &'static str {
        if self.selection_range_count() == 0 { "None" }
        else if self.selection_is_collapsed() { "Caret" }
        else { "Range" }
    }

    /// `selection.direction`: `"none"`, `"forward"` or `"backward"`.
    pub fn selection_api_direction(&mut self) -> &'static str {
        self.pull_editor_selection();
        if self.selection_state().is_none() || self.selection_is_collapsed() {
            return "none";
        }
        match self.editor.dom_selection.backward {
            Some(true) => "backward",
            Some(false) => "forward",
            None => "none",
        }
    }

    // ─── Methods ────────────────────────────────────────────────────────────

    /// The selection's range in `Document::ranges`, as script last set it
    /// (read by the SVG text painter, `svg::paint::selected_svg_text_elements`).
    /// `None` once the editor's selection moved on since the range was last
    /// synced (a click or drag elsewhere), so a stale range never paints.
    pub(crate) fn dom_selection_range(&self) -> Option<u32> {
        let range = self.editor.dom_selection.range?;
        (self.editor.dom_selection.synced == Some(editor_snapshot(self))).then_some(range)
    }

    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn dom_selection_snapshot(&self) -> Option<(RangeState, Option<bool>)> {
        if self.editor.dom_selection.synced == Some(editor_snapshot(self)) {
            let range = self.ranges.get(self.editor.dom_selection.range?)?;
            return Some((range, self.editor.dom_selection.backward));
        }
        self.editor_selection_range().map(|(range, backward)| (range, Some(backward)))
    }

    /// Restore captured state without running addRange()'s editing-host focus steps.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn restore_dom_selection(&mut self, range: RangeState, backward: Option<bool>) {
        self.set_dom_selection_range(range, backward);
    }

    /// `selection.addRange(range)`: ignored while the selection has a range
    /// or when the range is not in this document.
    pub fn selection_add_range(&mut self, range: u32) {
        self.pull_editor_selection();
        let Some(state) = self.ranges.get(range) else { return };
        if !self.in_document(state.start_container) || self.selection_state().is_some() {
            return;
        }
        let start = state.start_container;
        self.editor.dom_selection.range = Some(range);
        // Chrome 155 reports `direction == "none"` after `addRange`.
        self.editor.dom_selection.backward = None;
        self.push_selection_to_editor();
        self.focus_editing_host_of(start);
    }

    /// A selection placed inside an editing host by script focuses the host,
    /// as Chrome does (WPT css-pseudo `selection-contenteditable-011`, whose
    /// reference calls `focus()` for the same ring); Firefox leaves focus
    /// where it was.
    fn focus_editing_host_of(&mut self, mut node: u32) {
        while node != 0 && !crate::dom::events::is_document_target(node) {
            if self.find_webcore(node)
                .is_some_and(|host| crate::html::forms::content_editable_override(&host.attributes) == Some(true))
            {
                self.focus(node);
                return;
            }
            node = self.parent_node(node);
        }
    }

    /// `selection.removeRange(range)`; `false` is `NotFoundError`.
    pub fn selection_remove_range(&mut self, range: u32) -> bool {
        self.pull_editor_selection();
        if self.editor.dom_selection.range != Some(range) || self.selection_state().is_none() {
            return false;
        }
        self.selection_remove_all_ranges();
        true
    }

    /// `selection.removeAllRanges()` / `selection.empty()`.
    pub fn selection_remove_all_ranges(&mut self) {
        self.editor.dom_selection.range = None;
        self.editor.dom_selection.backward = None;
        self.push_selection_to_editor();
    }

    /// `selection.collapse(node, offset)` / `setPosition`. `node == 0` is
    /// null and empties the selection. `false` is `InvalidNodeTypeError` (a
    /// doctype) or `IndexSizeError`.
    pub fn selection_collapse(&mut self, node: u32, offset: usize) -> bool {
        if node == 0 {
            self.selection_remove_all_ranges();
            return true;
        }
        if self.node_type(node) == DOCUMENT_TYPE_NODE || offset > self.node_length(node) {
            return false;
        }
        if !self.in_document(node) {
            return true;
        }
        self.set_dom_selection_range(RangeState {
            start_container: node, start_offset: offset, end_container: node, end_offset: offset,
        }, None);
        true
    }

    /// `selection.collapseToStart()`; `false` is `InvalidStateError`.
    pub fn selection_collapse_to_start(&mut self) -> bool {
        self.pull_editor_selection();
        let Some((range, _)) = self.selection_state() else { return false };
        self.selection_collapse(range.start_container, range.start_offset)
    }

    /// `selection.collapseToEnd()`; `false` is `InvalidStateError`.
    pub fn selection_collapse_to_end(&mut self) -> bool {
        self.pull_editor_selection();
        let Some((range, _)) = self.selection_state() else { return false };
        self.selection_collapse(range.end_container, range.end_offset)
    }

    /// `selection.extend(node, offset)`: moves the focus, keeping the anchor.
    /// `false` is `InvalidStateError` (no range) or `IndexSizeError`.
    pub fn selection_extend(&mut self, node: u32, offset: usize) -> bool {
        self.pull_editor_selection();
        if !self.in_document(node) {
            return true;
        }
        let Some(anchor) = self.selection_anchor() else { return false };
        if offset > self.node_length(node) {
            return false;
        }
        let order = self.compare_points(anchor.0, anchor.1, node, offset);
        let backward = order == Some(Ordering::Greater);
        let (start, end) = match order {
            None => ((node, offset), (node, offset)),
            Some(Ordering::Greater) => ((node, offset), anchor),
            _ => (anchor, (node, offset)),
        };
        self.set_dom_selection_range(RangeState {
            start_container: start.0, start_offset: start.1, end_container: end.0, end_offset: end.1,
        }, Some(backward));
        true
    }

    /// `selection.setBaseAndExtent(anchorNode, anchorOffset, focusNode,
    /// focusOffset)`; `false` is `IndexSizeError`.
    pub fn selection_set_base_and_extent(&mut self, anchor: u32, anchor_offset: usize,
        focus: u32, focus_offset: usize) -> bool {
        if anchor_offset > self.node_length(anchor) || focus_offset > self.node_length(focus) {
            return false;
        }
        if !self.in_document(anchor) || !self.in_document(focus) {
            return true;
        }
        let backward = self.compare_points(focus, focus_offset, anchor, anchor_offset) == Some(Ordering::Less);
        let ((start, start_offset), (end, end_offset)) = if backward {
            ((focus, focus_offset), (anchor, anchor_offset))
        } else {
            ((anchor, anchor_offset), (focus, focus_offset))
        };
        self.set_dom_selection_range(RangeState {
            start_container: start, start_offset, end_container: end, end_offset,
        }, Some(backward));
        true
    }

    /// `selection.selectAllChildren(node)`; `false` is `InvalidNodeTypeError`.
    pub fn selection_select_all_children(&mut self, node: u32) -> bool {
        if self.node_type(node) == DOCUMENT_TYPE_NODE {
            return false;
        }
        if !self.in_document(node) {
            return true;
        }
        let count = self.child_nodes(node).len();
        self.set_dom_selection_range(RangeState {
            start_container: node, start_offset: 0, end_container: node, end_offset: count,
        }, Some(false));
        true
    }

    /// `selection.deleteFromDocument()`.
    pub fn selection_delete_from_document(&mut self) {
        self.pull_editor_selection();
        if let Some(range) = self.editor.dom_selection.range.filter(|_| self.selection_state().is_some()) {
            self.delete_contents(range);
            self.push_selection_to_editor();
        }
    }

    /// `selection.containsNode(node, allowPartialContainment)`.
    pub fn selection_contains_node(&mut self, node: u32, allow_partial: bool) -> bool {
        self.pull_editor_selection();
        let Some((range, _)) = self.selection_state() else { return false };
        if !self.in_document(node) || self.tree_root(range.start_container) != self.document_node() {
            return false;
        }
        let length = self.node_length(node);
        let start_vs_node_start = self.compare_points(range.start_container, range.start_offset, node, 0);
        let end_vs_node_end = self.compare_points(range.end_container, range.end_offset, node, length);
        if allow_partial {
            let start_vs_node_end = self.compare_points(range.start_container, range.start_offset, node, length);
            let end_vs_node_start = self.compare_points(range.end_container, range.end_offset, node, 0);
            start_vs_node_end.is_some_and(|o| o != Ordering::Greater)
                && end_vs_node_start.is_some_and(|o| o != Ordering::Less)
        } else {
            start_vs_node_start.is_some_and(|o| o != Ordering::Greater)
                && end_vs_node_end.is_some_and(|o| o != Ordering::Less)
        }
    }

    /// `selection.toString()`: the range's text.
    pub fn selection_to_string(&mut self) -> String {
        self.pull_editor_selection();
        match self.editor.dom_selection.range.filter(|_| self.selection_state().is_some()) {
            Some(range) => self.range_to_string(range),
            None => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::align;

    #[test]
    fn alignment_maps_collapsed_white_space_to_the_rendered_space() {
        let map = align("a  \n b", "a b");
        let flat = |raw: usize| map.iter().find(|&&(r, _)| r == raw).unwrap().1;
        assert_eq!((flat(0), flat(1), flat(2), flat(3), flat(5), flat(6)), (0, 1, 2, 2, 2, 3));
        let leading = align("\n  hi", "hi");
        assert_eq!(leading.last(), Some(&(5, 2)));
        assert_eq!(leading.iter().find(|&&(r, _)| r == 3).unwrap().1, 0);
    }
}

/// Fold text for a text directive search: ASCII-lowercased, with each run
/// of white space (no-break spaces included) one space. Returns the folded
/// text and, for every folded byte offset `0..=len`, the flat-text offset it
/// stands for: a space maps to its run's start, and the offset after it to
/// the run's end.
pub(crate) fn fold_directive_text(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut in_space = false;
    for (at, ch) in text.char_indices() {
        if ch.is_whitespace() || ch == '\u{a0}' || ch == '\u{200b}' {
            if !in_space {
                in_space = true;
                map.push(at);
                folded.push(' ');
            }
            continue;
        }
        in_space = false;
        let lower = ch.to_ascii_lowercase();
        for _ in 0..lower.len_utf8() { map.push(at); }
        folded.push(lower);
    }
    map.push(text.len());
    (folded, map)
}
