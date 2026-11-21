//! The custom highlight registry (`CSS.highlights`, CSS Custom Highlight
//! API 1). A [`Highlight`] is a set of ranges, live (a handle in the
//! document's [`RangeStore`](crate::dom::range::RangeStore)) or static, with a
//! priority and a type; the registry maps names to highlights in
//! registration order. Text in a registered highlight paints with the
//! cascaded `::highlight(name)` style of its element.
//!
//! Painting order (§4.1 "Priority of overlapping highlights"): a higher
//! `priority` paints above a lower one; equal priorities paint in
//! registration order, the later on top. The `::selection` overlay always
//! paints above custom highlights (css-pseudo-4 §3.4).

use crate::dom::range::RangeState;
use crate::types::{Document, WebCore};

/// One range of a highlight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightRange {
    /// A live `Range` in `Document::ranges`, which follows DOM mutations.
    Live(u32),
    /// A `StaticRange`: fixed boundary points.
    Static(RangeState),
}

/// `HighlightType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HighlightType {
    #[default]
    Highlight,
    SpellingError,
    GrammarError,
}

/// A `Highlight` object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Highlight {
    pub ranges: Vec<HighlightRange>,
    pub priority: i32,
    pub kind: HighlightType,
}

impl Highlight {
    pub fn new(ranges: Vec<HighlightRange>) -> Self {
        Self { ranges, ..Self::default() }
    }
}

/// `HighlightRegistry`: names to highlights, in registration order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HighlightRegistry {
    entries: Vec<(String, Highlight)>,
    /// The URL's fragment directive (after `:~:`), whose `text=` directives
    /// make the `::target-text` highlight (URL Fragment Text Directives).
    text_directive: Option<String>,
}

/// A painted stretch of one highlight: `(name, paint order, owner box,
/// flat start, flat end)`. Lower paint orders paint first.
pub(crate) type HighlightSegment = (u32, usize, u32, usize, usize);

impl HighlightRegistry {
    pub fn is_empty(&self) -> bool { self.entries.is_empty() && self.text_directive.is_none() }
    pub fn text_directive(&self) -> Option<&str> { self.text_directive.as_deref() }
    pub fn len(&self) -> usize { self.entries.len() }
    /// The registered names' count; `size` of the maplike.
    pub fn size(&self) -> usize { self.entries.len() }
    /// `set(name, highlight)`: replaces in place, so the registration order
    /// of an existing name is kept (it is a maplike).
    pub fn set(&mut self, name: &str, highlight: Highlight) {
        match self.entries.iter_mut().find(|(key, _)| key == name) {
            Some((_, slot)) => *slot = highlight,
            None => self.entries.push((name.to_owned(), highlight)),
        }
    }
    pub fn get(&self, name: &str) -> Option<&Highlight> {
        self.entries.iter().find(|(key, _)| key == name).map(|(_, highlight)| highlight)
    }
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Highlight> {
        self.entries.iter_mut().find(|(key, _)| key == name).map(|(_, highlight)| highlight)
    }
    pub fn has(&self, name: &str) -> bool { self.get(name).is_some() }
    pub fn delete(&mut self, name: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(key, _)| key != name);
        before != self.entries.len()
    }
    pub fn clear(&mut self) { self.entries.clear(); }
    pub fn names(&self) -> Vec<String> { self.entries.iter().map(|(name, _)| name.clone()).collect() }

    /// Names in paint order, bottom first: priority, then registration.
    pub fn paint_order(&self) -> Vec<(&str, &Highlight)> {
        let mut order: Vec<(usize, &(String, Highlight))> = self.entries.iter().enumerate().collect();
        order.sort_by_key(|(index, (_, highlight))| (highlight.priority, *index));
        order.into_iter().map(|(_, (name, highlight))| (name.as_str(), highlight)).collect()
    }
}

/// A replaced element that a highlight coats rather than recolours
/// (css-pseudo-4 §3.6.1): it paints no text of its own.
pub(crate) fn highlight_washed_replaced(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "img" | "video" | "canvas" | "svg" | "iframe" | "embed")
        || (node.tag == "object" && node.image_data.is_some())
        || node.has_css_replacement_image()
}

impl Document {
    /// The painted stretches of every registered highlight, bottom first.
    pub(crate) fn highlight_paint_segments(&self) -> Vec<HighlightSegment> {
        if self.highlights.is_empty() { return Vec::new(); }
        let mut out = Vec::new();
        for (order, (name, highlight)) in self.highlights.paint_order().into_iter().enumerate() {
            let id = crate::css::cascade::highlight::intern(name);
            for range in &highlight.ranges {
                let state = match *range {
                    HighlightRange::Live(handle) => match self.ranges.get(handle) {
                        Some(state) => state,
                        None => continue,
                    },
                    // An invalid static range (reversed, out of range or
                    // not in the document) paints nothing (§4; WPT
                    // `custom-highlight-painting-staticrange-001`).
                    HighlightRange::Static(state) => if self.static_range_valid(state) { state } else { continue },
                };
                for (owner, start, end) in self.range_paint_segments(state) {
                    out.push((id, order, owner, start, end));
                }
            }
        }
        // `::target-text` paints above custom highlights, below `::selection`.
        if let Some(directive) = self.highlights.text_directive() {
            let id = crate::css::cascade::highlight::intern(crate::css::cascade::highlight::TARGET_TEXT);
            let order = self.highlights.entries.len();
            for (owner, start, end) in self.text_directive_segments(directive) {
                out.push((id, order, owner, start, end));
            }
        }
        out
    }

    /// css-pseudo-4 §3.6.1: the replaced elements that a highlight's ranges
    /// or the selection's range contain whole, as `(highlight name, or
    /// `None` for the selection; paint order; element)`. They have no text
    /// (`collect_flat_text` skips atomic inlines), so the paint segments
    /// miss them; `display_list_builder::replaced_highlight_washes` coats
    /// them with the highlights' backgrounds instead (WPT css-highlight-api
    /// `highlight-image-*`, css-pseudo `active-selection-041`).
    pub(crate) fn highlight_replaced_targets(&mut self) -> Vec<(Option<u32>, usize, u32)> {
        let selection = self.pulled_selection_range();
        if self.highlights.is_empty() && selection.is_none() { return Vec::new(); }
        let mut ranges: Vec<(Option<u32>, usize, RangeState)> = Vec::new();
        for (order, (name, highlight)) in self.highlights.paint_order().into_iter().enumerate() {
            let id = crate::css::cascade::highlight::intern(name);
            for range in &highlight.ranges {
                let state = match *range {
                    HighlightRange::Live(handle) => match self.ranges.get(handle) {
                        Some(state) => state,
                        None => continue,
                    },
                    HighlightRange::Static(state) => if self.static_range_valid(state) { state } else { continue },
                };
                ranges.push((Some(id), order, state));
            }
        }
        if let Some(state) = selection { ranges.push((None, usize::MAX, state)); }
        if ranges.is_empty() { return Vec::new(); }
        // (element, parent, index among the parent's DOM children)
        let mut replaced: Vec<(u32, u32, usize)> = Vec::new();
        fn collect(doc: &Document, parent: u32, out: &mut Vec<(u32, u32, usize)>) {
            for (index, id) in doc.child_nodes(parent).into_iter().enumerate() {
                let Some(node) = doc.get_node(id) else { continue };
                if node.used_display() == crate::types::Display::None { continue; }
                if highlight_washed_replaced(node) { out.push((id, parent, index)); continue; }
                collect(doc, id, out);
            }
        }
        collect(self, self.root.node_id, &mut replaced);
        let mut out = Vec::new();
        for &(id, parent, index) in &replaced {
            for &(name, order, state) in &ranges {
                let before_or_at = |a: u32, a_off: usize, b: u32, b_off: usize| matches!(
                    self.compare_points(a, a_off, b, b_off),
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal));
                if before_or_at(state.start_container, state.start_offset, parent, index)
                    && before_or_at(parent, index + 1, state.end_container, state.end_offset)
                {
                    out.push((name, order, id));
                }
            }
        }
        out
    }

    /// DOM "valid" for a `StaticRange`: both containers in the document, with
    /// offsets no greater than their lengths, and the start not after the end.
    fn static_range_valid(&self, state: RangeState) -> bool {
        let in_document = |node: u32| node != 0 && self.tree_root(node) == self.document_node();
        in_document(state.start_container) && in_document(state.end_container)
            && state.start_offset <= self.node_length(state.start_container)
            && state.end_offset <= self.node_length(state.end_container)
            && self.compare_points(state.start_container, state.start_offset, state.end_container, state.end_offset)
                .is_some_and(|order| order != std::cmp::Ordering::Greater)
    }

    /// Navigate to `#fragment` within the document (`location.hash = ...`):
    /// the URL keeps the fragment without its `:~:` directive, which is kept
    /// for `::target-text` instead (URL Fragment Text Directives §3.3).
    pub fn set_url_fragment(&mut self, fragment: &str) {
        let fragment = fragment.strip_prefix('#').unwrap_or(fragment);
        let (fragment, directive) = match fragment.find(":~:") {
            Some(at) => (&fragment[..at], Some(fragment[at + 3..].to_owned())),
            None => (fragment, None),
        };
        let base = self.document_uri().split('#').next().unwrap_or("").to_owned();
        self.navigation_url = Some(format!("{base}#{fragment}"));
        self.highlights.text_directive = directive.filter(|directive| !directive.is_empty());
        if let Some(directive) = self.highlights.text_directive.clone() {
            self.reveal_until_found_text_directive_matches(&directive);
        }
        self.style_dirty = true;
    }

    /// HTML "ancestor revealing algorithm" for a text directive: a
    /// `hidden=until-found` element whose text holds a directive term loses
    /// its `hidden` attribute, so the match is rendered and highlighted (WPT
    /// css-pseudo `target-text-010`). The `beforematch` event is not fired.
    fn reveal_until_found_text_directive_matches(&mut self, directive: &str) {
        let terms: Vec<String> = directive.split('&')
            .filter_map(|item| item.strip_prefix("text="))
            .flat_map(|value| value.split(',').map(|term|
                crate::dom::selection_api::fold_directive_text(&crate::dom::url::decode_fragment(term)).0))
            .filter(|term| !term.is_empty() && !term.starts_with('-') && !term.ends_with('-'))
            .collect();
        if terms.is_empty() { return; }
        fn collect(node: &WebCore, terms: &[String], out: &mut Vec<u32>) {
            if node.node_id != 0 && node.attributes.get("hidden").is_some_and(|value| value.eq_ignore_ascii_case("until-found")) {
                let text = crate::dom::selection_api::fold_directive_text(
                    &crate::layout::inline_layout::collect_flat_text(node)).0;
                if terms.iter().any(|term| text.contains(term.as_str())) { out.push(node.node_id); }
            }
            for child in &node.children { collect(child, terms, out); }
        }
        let mut reveal = Vec::new();
        collect(&self.root, &terms, &mut reveal);
        for id in reveal { self.remove_attribute(id, "hidden"); }
    }
}
