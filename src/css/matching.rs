//! Selector MATCHING: the ancestor Bloom filter that rejects most selectors
//! without a tree walk, the match context, and the matcher itself.
//!
//! ⛔ Named for the Bloom filter when it was split out, which described 50 of
//! its 770 lines. A file name that does not say what is in it is the same
//! problem as a `mod.rs` that holds everything.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::cell::RefCell;
use std::hash::{Hash, Hasher};

const HAS_CACHE_MAX_ENTRIES: usize = 4096;
const HAS_CACHE_MAX_BYTES: usize = 512 * 1024;

#[derive(Default)]
struct HasMatchCache {
    results: HashMap<HasMatchKey, Vec<(Vec<SelectorPart>, bool)>>,
    entries: usize,
    bytes: usize,
    #[cfg(test)]
    hits: usize,
}

#[derive(Hash, PartialEq, Eq)]
struct HasMatchKey {
    anchor: usize,
    selector: u64,
    position: [usize; 4],
    ancestors: usize,
    parent: usize,
    following: usize,
    tree_view: SelectorTreeView,
}

impl HasMatchKey {
    fn new(node: &WebCore, selector: u64, index: usize, count: usize, ctx: &SelectorMatchContext<'_>) -> Self {
        Self {
            anchor: node as *const _ as usize,
            selector,
            position: [index, count, ctx.type_child_index, ctx.type_sibling_count],
            ancestors: ctx.ancestor_nodes.len(),
            parent: ctx.ancestor_nodes.last().map_or(0, |node| *node as *const _ as usize),
            following: ctx.next_sibling_nodes.len(),
            tree_view: ctx.tree_view,
        }
    }
}

thread_local! {
    static HAS_MATCH_CACHE: RefCell<Option<HasMatchCache>> = const { RefCell::new(None) };
    #[cfg(test)]
    static MANDATORY_ANCESTOR_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// The scope belongs to one immutable matching batch, never to a DOM or a
// stylesheet lifetime. Dropping it also clears results after a panic.
#[cfg(test)]
fn with_has_match_cache<R>(f: impl FnOnce() -> R) -> R {
    with_has_match_cache_enabled(true, f)
}

pub(crate) fn with_has_match_cache_enabled<R>(enabled: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<HasMatchCache>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HAS_MATCH_CACHE.with(|cache| *cache.borrow_mut() = self.0.take());
        }
    }
    let previous = HAS_MATCH_CACHE.with(|cache| cache.replace(enabled.then(HasMatchCache::default)));
    let _restore = Restore(previous);
    f()
}

fn selector_parts_storage(parts: &[SelectorPart]) -> usize {
    let mut bytes = std::mem::size_of_val(parts);
    for part in parts {
        let extra = match part {
            SelectorPart::Tag(s) | SelectorPart::Id(s) | SelectorPart::Class(s)
                | SelectorPart::PseudoClass(s) | SelectorPart::PseudoElement(s) => s.len(),
            SelectorPart::Attribute { name, value, .. } => name.len().saturating_add(value.len()),
            SelectorPart::Not(selector) => selector_storage(selector),
            SelectorPart::Has(selectors) | SelectorPart::Is(selectors)
                | SelectorPart::Where(selectors) | SelectorPart::NthFiltered { selectors, .. } =>
                selectors.iter().fold(0usize, |n, selector| n.saturating_add(selector_storage(selector))),
            _ => 0,
        };
        bytes = bytes.saturating_add(extra);
    }
    bytes
}

fn selector_storage(selector: &CssSelector) -> usize {
    std::mem::size_of::<CssSelector>()
        .saturating_add(selector_parts_storage(&selector.parts))
        .saturating_add(selector_parts_storage(&selector.base_parts))
}

#[cfg(test)]
mod has_cache_tests {
    use super::*;

    #[test]
    fn anonymous_relative_anchor_keeps_descendant_identity_with_and_without_cache() {
        let doc = crate::parse_html("<main id=owner><section><b class=badge>Live</b></section></main>");
        let mut node = doc.find_webcore(doc.get_element_by_id("owner").unwrap()).unwrap().clone();
        node.node_id = 0;
        for cached in [false, true] {
            with_has_match_cache_enabled(cached, || {
                for (selector, expected) in [
                    ("main:has(.badge)", true),
                    ("main:has(> section > b)", true),
                    ("main:has(> b)", false),
                    ("main:has(.missing)", false),
                ] {
                    assert_eq!(parse_selector(selector).matches_box(&node), expected, "{selector}");
                }
            });
        }
    }

    #[test]
    fn has_cache_reuses_positive_negative_and_shared_arguments() {
        let doc = crate::parse_html("<main id=owner class=owner><span class=badge></span></main>");
        let node = doc.find_webcore(doc.get_element_by_id("owner").unwrap()).unwrap();
        let positive = parse_selector(".owner:has(.badge)");
        let shared = parse_selector("#owner:has(.badge)");
        let negative = parse_selector(".owner:has(.missing)");
        with_has_match_cache(|| {
            assert!(positive.matches_box(node));
            assert!(shared.matches_box(node));
            assert!(!negative.matches_box(node));
            assert!(!negative.matches_box(node));
            HAS_MATCH_CACHE.with(|cache| {
                let cache = cache.borrow();
                let cache = cache.as_ref().unwrap();
                assert_eq!(cache.entries, 2);
                assert_eq!(cache.hits, 2);
            });
        });
        assert!(HAS_MATCH_CACHE.with(|cache| cache.borrow().is_none()));
    }

    #[test]
    fn has_cache_skips_search_when_trailing_subject_predicate_rejects() {
        let doc = crate::parse_html("<main id=owner><span class=badge></span></main>");
        let node = doc.find_webcore(doc.get_element_by_id("owner").unwrap()).unwrap();
        with_has_match_cache(|| {
            for source in ["main:has(.badge):focus", "main:has(.badge).missing", "main:has(.badge)[missing]"] {
                assert!(!parse_selector(source).matches_box(node));
            }
            assert_eq!(HAS_MATCH_CACHE.with(|cache| cache.borrow().as_ref().unwrap().entries), 0);
            assert!(parse_selector("main:has(.badge):has(span)").matches_box(node));
            assert_eq!(HAS_MATCH_CACHE.with(|cache| cache.borrow().as_ref().unwrap().entries), 2);
        });
    }

    #[test]
    fn has_cache_skips_subject_search_when_left_relation_rejects() {
        let doc = crate::parse_html("<main class=owner><p class=before></p><section id=anchor><span class=badge></span></section></main>");
        with_has_match_cache(|| {
            for source in [
                ".missing #anchor:has(.badge)",
                ".missing > #anchor:has(.badge)",
                ".missing + #anchor:has(.badge)",
                ".missing ~ #anchor:has(.badge)",
                ".owner > .missing + #anchor:has(.badge)",
            ] {
                assert!(doc.query_selector_all(source).is_empty(), "{source}");
            }
            assert_eq!(HAS_MATCH_CACHE.with(|cache| cache.borrow().as_ref().unwrap().entries), 0);
            for source in [
                ".owner #anchor:has(.badge)",
                ".owner > #anchor:has(.badge):has(span)",
                ".before + #anchor:has(.badge)",
                ".before ~ #anchor:has(.badge)",
                ".owner > .before + #anchor:has(.badge)",
            ] {
                assert_eq!(doc.query_selector_all(source), vec![doc.get_element_by_id("anchor").unwrap()], "{source}");
            }
            assert!(doc.query_selector_all(".owner #anchor:has(.missing)").is_empty());
        });
    }

    #[test]
    fn has_cache_expires_before_dom_and_form_state_changes() {
        let mut doc = crate::parse_html("<main id=owner><input id=edit type=checkbox><span id=badge></span></main>");
        let owner = doc.get_element_by_id("owner").unwrap();
        let edit = doc.get_element_by_id("edit").unwrap();
        let badge = doc.get_element_by_id("badge").unwrap();
        let selectors = [parse_selector("main:has(.badge)"), parse_selector("main:has(input:checked)")];
        with_has_match_cache(|| {
            let node = doc.find_webcore(owner).unwrap();
            for selector in &selectors { assert!(!selector.matches_box(node)); }
        });
        doc.set_attribute(badge, "class", "badge");
        doc.find_webcore_mut(edit).unwrap().checkedness = true;
        with_has_match_cache(|| {
            let node = doc.find_webcore(owner).unwrap();
            for selector in &selectors { assert!(selector.matches_box(node)); }
        });
        doc.remove_child(badge);
        doc.find_webcore_mut(edit).unwrap().checkedness = false;
        with_has_match_cache(|| {
            let node = doc.find_webcore(owner).unwrap();
            for selector in &selectors { assert!(!selector.matches_box(node)); }
        });
    }

    #[test]
    fn has_cache_limits_and_hash_collisions_fall_back_to_matching() {
        let doc = crate::parse_html("<main id=owner><span class=badge></span></main>");
        let node = doc.find_webcore(doc.get_element_by_id("owner").unwrap()).unwrap();
        let selector = parse_selector("main:has(.badge)");
        let SelectorPart::Has(arguments) = &selector.parts[1] else { panic!("expected has"); };
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        arguments[0].parts.hash(&mut hash);
        with_has_match_cache(|| {
            // matches_box supplies an unpositioned subject context.
            let key = HasMatchKey { tree_view: SelectorTreeView::Raw, anchor: node as *const _ as usize, selector: hash.finish(),
                position: [0, 1, 0, 1], ancestors: 0, parent: 0, following: 0 };
            HAS_MATCH_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let cache = cache.as_mut().unwrap();
                cache.results.insert(key, vec![(parse_selector(".missing").parts.to_vec(), false)]);
                cache.entries = HAS_CACHE_MAX_ENTRIES;
            });
            assert!(selector.matches_box(node), "a colliding entry is not a match");
            HAS_MATCH_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let cache = cache.as_mut().unwrap();
                cache.entries = 0;
                cache.bytes = HAS_CACHE_MAX_BYTES;
            });
            assert!(selector.matches_box(node), "a full cache must not reject a selector");
            assert_eq!(HAS_MATCH_CACHE.with(|cache| cache.borrow().as_ref().unwrap().results.len()), 1);
        });
    }

    #[test]
    fn has_cache_restores_nested_scopes_and_clears_after_panic() {
        with_has_match_cache(|| {
            HAS_MATCH_CACHE.with(|cache| cache.borrow_mut().as_mut().unwrap().hits = 7);
            let panic = std::panic::catch_unwind(|| with_has_match_cache(|| panic!("scope test")));
            assert!(panic.is_err());
            assert_eq!(HAS_MATCH_CACHE.with(|cache| cache.borrow().as_ref().unwrap().hits), 7);
        });
        assert!(HAS_MATCH_CACHE.with(|cache| cache.borrow().is_none()));
    }
}

// ─── Bloom filter for fast ancestor rejection ────────────────────────────────

/// A compact Bloom filter for ancestor tag/class names.
/// Used to quickly reject selectors that require an ancestor with a specific
/// tag or class that no ancestor has. False positives are OK (full match catches them),
/// false negatives are not (would incorrectly skip matching rules).
#[derive(Clone, PartialEq, Hash)]
pub struct AncestorBloom {
    bits: [u64; 4], // 256 bits
}

impl AncestorBloom {
    pub fn new() -> Self {
        Self { bits: [0; 4] }
    }

    pub(crate) fn contains_filter(&self, required: &Self) -> bool {
        #[cfg(test)]
        if MANDATORY_ANCESTOR_REFERENCE.with(|flag| flag.get()) { return true; }
        self.bits.iter().zip(required.bits.iter())
            .all(|(available, required)| available & required == *required)
    }

    pub(crate) fn required_ancestor_keys(parts: &[SelectorPart]) -> Self {
        let mut required = Self::new();
        let Some(last) = parts.iter().rposition(|part|
            matches!(part, SelectorPart::Combinator(_))) else { return required; };
        // A sibling subject can depend on a key outside its ancestor chain.
        // Functional alternatives are not mandatory keys either.
        if parts[..=last].iter().any(|part| matches!(part,
            SelectorPart::Combinator(combinator)
                if !matches!(combinator, Combinator::Child | Combinator::Descendant))) {
            return required;
        }
        for part in &parts[..last] {
            if let SelectorPart::Class(key) | SelectorPart::Id(key) = part {
                required.add(key);
            }
        }
        required
    }

    pub(crate) fn from_ancestors(ancestors: &[AncestorInfo]) -> Self {
        let mut bloom = Self::new();
        for ancestor in ancestors {
            if let Some(classes) = ancestor.attributes.get("class") {
                for class in classes.split_ascii_whitespace() { bloom.add(class); }
            }
            if let Some(id) = ancestor.attributes.get("id") { bloom.add(id); }
        }
        bloom
    }

    #[inline]
    fn hash(s: &str) -> (usize, usize) {
        // Two simple hash functions for double-hashing
        let mut h1: u32 = 0x811c9dc5;
        let mut h2: u32 = 0;
        for &b in s.as_bytes() {
            h1 = h1.wrapping_mul(0x01000193) ^ (b as u32);
            h2 = h2.wrapping_add(b as u32).wrapping_mul(31);
        }
        ((h1 as usize) % 256, (h2 as usize) % 256)
    }

    #[inline]
    pub fn add(&mut self, s: &str) {
        let (h1, h2) = Self::hash(s);
        self.bits[h1 / 64] |= 1 << (h1 % 64);
        self.bits[h2 / 64] |= 1 << (h2 % 64);
    }

    /// Add a node's tag and class names to the filter.
    pub fn add_element(&mut self, tag: &str, attrs: &std::collections::HashMap<String, String>) {
        self.add(tag);
        if let Some(cls) = attrs.get("class") {
            for c in cls.split_ascii_whitespace() {
                self.add(c);
            }
        }
        if let Some(id) = attrs.get("id") {
            self.add(id);
        }
    }

    #[inline]
    pub fn might_contain(&self, s: &str) -> bool {
        let (h1, h2) = Self::hash(s);
        (self.bits[h1 / 64] & (1 << (h1 % 64))) != 0 && (self.bits[h2 / 64] & (1 << (h2 % 64))) != 0
    }
}

impl Default for AncestorBloom {
    fn default() -> Self {
        Self::new()
    }
}
impl std::fmt::Debug for AncestorBloom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AncestorBloom({} bits set)",
            self.bits.iter().map(|w| w.count_ones()).sum::<u32>()
        )
    }
}

/// Info about one ancestor box, threaded through the cascade for selector matching.
#[derive(Clone, Debug, Default)]
pub struct AncestorInfo {
    pub tag: String,
    pub attributes: std::sync::Arc<crate::dom::attrs::AttrMap>,
    pub child_index: usize,        // 0-based position among parent's children
    pub sibling_count: usize,      // total children of parent
    pub type_child_index: usize,   // 0-based among same-tag siblings
    pub type_sibling_count: usize, // count of same-tag siblings
    pub node_id: u32,              // stable node id for hover chain check
    pub auto_direction: Option<crate::types::Direction>,
    /// Fallback only when `siblings` cannot supply `..child_index`.
    /// Otherwise this may share the complete row instead of copying its prefix.
    pub prev_siblings: std::sync::Arc<Vec<SiblingInfo>>,
    pub siblings: std::sync::Arc<Vec<SiblingInfo>>,
}

pub(crate) fn ancestor_sibling_fallback(
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    child_index: usize,
    previous: &[SiblingInfo],
) -> std::sync::Arc<Vec<SiblingInfo>> {
    if siblings.get(..child_index).is_some() {
        siblings.clone()
    } else {
        std::sync::Arc::new(previous.to_vec())
    }
}

pub(crate) fn auto_direction(node: &crate::types::WebCore) -> Option<crate::types::Direction> {
    auto_direction_in_view(node, SelectorTreeView::Raw)
}

pub(crate) fn auto_direction_in_view(node: &crate::types::WebCore, view: SelectorTreeView) -> Option<crate::types::Direction> {
    let dir = node.attributes.get("dir").map(String::as_str);
    let is_auto = dir.is_some_and(|dir| dir.eq_ignore_ascii_case("auto"))
        || (node.tag == "bdi"
            && !dir.is_some_and(|dir| {
                dir.eq_ignore_ascii_case("ltr") || dir.eq_ignore_ascii_case("rtl")
            }));
    is_auto.then(|| view.auto_direction(node))
}

pub(crate) fn default_ltr_telephone(tag: &str, attrs: &crate::dom::attrs::AttrMap) -> bool {
    tag == "input"
        && attrs
            .get("type")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("tel"))
        && !attrs.get("dir").is_some_and(|dir| {
            dir.eq_ignore_ascii_case("ltr")
                || dir.eq_ignore_ascii_case("rtl")
                || dir.eq_ignore_ascii_case("auto")
        })
}

/// Previous/following element sibling state used by sibling combinators.
///
/// Selectors such as `input:checked ~ .menu` need the sibling's live form state,
/// not only its tag/class/id attributes. Keeping this as a compact record avoids
/// handing full DOM nodes through every combinator path while preserving the
/// state pseudo-classes and attribute selectors on sibling rows.
#[derive(Clone, Debug, Default)]
pub struct SiblingInfo {
    pub tag: String,
    pub id: String,
    pub class_attr: String,
    pub attributes: crate::dom::attrs::AttrMap,
    pub node_id: u32,
    pub checkedness: bool,
    pub selectedness: bool,
}

impl SiblingInfo {
    pub fn from_node(node: &crate::types::WebCore) -> Self {
        Self {
            tag: node.tag.clone(),
            id: node.attributes.get("id").cloned().unwrap_or_default(),
            class_attr: node.attributes.get("class").cloned().unwrap_or_default(),
            attributes: node.attributes.clone(),
            node_id: node.node_id,
            checkedness: node.checkedness,
            selectedness: node.selectedness,
        }
    }
}

/// Call-local identity for a relative selector rooted at a box without a DOM ID.
#[derive(Debug)]
pub struct AnonymousScopeAnchor<'a> {
    node: &'a crate::types::WebCore,
    siblings: &'a [SiblingInfo],
    index: usize,
}

/// Call-local child interpretation; never changes public DOM query behavior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SelectorTreeView {
    #[default]
    Raw,
    NormalizedFormatting,
}

pub(crate) enum SelectorChildRow<'a> {
    Raw(&'a [crate::types::WebCore]),
    Normalized(Vec<&'a crate::types::WebCore>),
}

pub(crate) enum SelectorChildIter<'a, 'b> {
    Raw(std::slice::Iter<'a, crate::types::WebCore>),
    Normalized(std::slice::Iter<'b, &'a crate::types::WebCore>),
}

impl<'a, 'b> Iterator for SelectorChildIter<'a, 'b> {
    type Item = &'a crate::types::WebCore;
    fn next(&mut self) -> Option<Self::Item> {
        match self { Self::Raw(nodes) => nodes.next(), Self::Normalized(nodes) => nodes.next().copied() }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self { Self::Raw(nodes) => nodes.size_hint(), Self::Normalized(nodes) => nodes.size_hint() }
    }
}

impl<'a, 'b> DoubleEndedIterator for SelectorChildIter<'a, 'b> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match self {
            Self::Raw(nodes) => nodes.next_back(),
            Self::Normalized(nodes) => nodes.next_back().copied(),
        }
    }
}

impl<'a> SelectorChildRow<'a> {
    pub(crate) fn iter(&self) -> SelectorChildIter<'a, '_> {
        // Both variants borrow for this row's lifetime; no iterator allocation.
        match self {
            Self::Raw(nodes) => SelectorChildIter::Raw((*nodes).iter()),
            Self::Normalized(nodes) => SelectorChildIter::Normalized(nodes.iter()),
        }
    }
    pub(crate) fn len(&self) -> usize {
        match self { Self::Raw(nodes) => nodes.len(), Self::Normalized(nodes) => nodes.len() }
    }
}

impl SelectorTreeView {
    fn transparent(self, node: &crate::types::WebCore) -> bool {
        self == Self::NormalizedFormatting && matches!(node.tag.as_str(),
            "anonymous-block" | "anonymous-table" | "anonymous-table-row" | "anonymous-table-cell")
    }

    pub(crate) fn children(self, node: &crate::types::WebCore) -> Vec<&crate::types::WebCore> {
        if self == Self::Raw { return node.children.iter().collect(); }
        let mut children = Vec::new();
        let mut pending: Vec<_> = node.children.iter().rev().collect();
        while let Some(child) = pending.pop() {
            if self.transparent(child) { pending.extend(child.children.iter().rev()); }
            else { children.push(child); }
        }
        children
    }

    pub(crate) fn child_row(self, node: &crate::types::WebCore) -> SelectorChildRow<'_> {
        if self == Self::Raw || !node.children.iter().any(|child| self.transparent(child)) {
            SelectorChildRow::Raw(&node.children)
        } else { SelectorChildRow::Normalized(self.children(node)) }
    }

    pub(crate) fn element_children(self, node: &crate::types::WebCore) -> Vec<&crate::types::WebCore> {
        if self == Self::Raw {
            let mut children = Vec::new();
            crate::dom::query::logical_element_children(node, &mut children);
            return children;
        }
        // Preserve the existing logical DOM query's zero-ID behavior *after*
        // canonical formatting removal, including non-formatting zero-ID nodes.
        let mut children = Vec::new();
        let mut pending = self.children(node);
        pending.reverse();
        while let Some(child) = pending.pop() {
            if child.is_element() && child.node_id != 0 { children.push(child); }
            else if child.node_id == 0 {
                pending.extend(self.children(child).into_iter().rev());
            }
        }
        children
    }

    pub(crate) fn empty(self, node: &crate::types::WebCore) -> bool {
        if self == Self::Raw {
            return !node.children.iter().any(|child|
                child.is_element() || child.is_text_node() && !child.text.is_empty());
        }
        !self.children(node).iter().any(|child|
            child.is_element() || child.is_text_node() && !child.text.is_empty())
    }

    pub(crate) fn box_value(self, node: &crate::types::WebCore) -> std::borrow::Cow<'_, str> {
        if self == Self::Raw { return selector_box_value(node); }
        if let Some(value) = &node.value_state { return std::borrow::Cow::Borrowed(value); }
        if node.tag == "textarea" {
            return std::borrow::Cow::Owned(self.children(node).iter().filter(|child| child.tag == "#text")
                .map(|child| child.text.as_str()).collect());
        }
        node.attributes.get("value").map(|value| std::borrow::Cow::Borrowed(value.as_str())).unwrap_or_default()
    }

    pub(crate) fn auto_direction(self, root: &crate::types::WebCore) -> crate::types::Direction {
        if self == Self::Raw || root.tag == "input"
            || root.tag == "textarea" && root.value_state.is_some()
        { return crate::layout::text::html_auto_direction(root); }
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if matches!(node.tag.as_str(), "script" | "style" | "#comment")
                || !std::ptr::eq(node, root) && (matches!(node.tag.as_str(), "bdi" | "textarea")
                    || node.attributes.get("dir").is_some_and(|dir|
                        dir.eq_ignore_ascii_case("ltr") || dir.eq_ignore_ascii_case("rtl")
                            || dir.eq_ignore_ascii_case("auto")))
            { continue; }
            if let Some(direction) = crate::layout::text::first_strong_direction(&node.text) {
                return direction;
            }
            pending.extend(self.children(node).into_iter().rev());
        }
        crate::types::Direction::LTR
    }
}

#[cfg(test)]
mod selector_tree_view_tests {
    use super::*;
    use crate::types::WebCore;

    #[test]
    fn selector_control_values_borrow_live_and_attribute_storage() {
        use std::borrow::Cow;
        for tag in ["input", "textarea"] {
            let mut node = WebCore::new(tag);
            node.attributes.insert("value", "markup");
            node.value_state = Some("live value".repeat(128));
            for view in [SelectorTreeView::Raw, SelectorTreeView::NormalizedFormatting] {
                let value = view.box_value(&node);
                assert!(matches!(value, Cow::Borrowed(_)));
                assert!(std::ptr::eq(value.as_ptr(), node.value_state.as_ref().unwrap().as_ptr()));
            }
        }
        let mut input = WebCore::new("input");
        input.attributes.insert("value", "markup");
        for view in [SelectorTreeView::Raw, SelectorTreeView::NormalizedFormatting] {
            assert!(matches!(view.box_value(&input), Cow::Borrowed("markup")));
        }
    }

    fn assert_readers(source: &WebCore, expected: &WebCore, view: SelectorTreeView) {
        let copies = crate::css::cascade_incremental::matching_snapshot_node_copies();
        let children = view.children(source);
        assert_eq!(children.len(), expected.children.len(), "{} children", source.tag);
        let mut expected_elements = Vec::new();
        crate::dom::query::logical_element_children(expected, &mut expected_elements);
        let actual_elements = view.element_children(source);
        assert_eq!(actual_elements.iter().map(|node| (node.node_id, &node.tag)).collect::<Vec<_>>(),
            expected_elements.iter().map(|node| (node.node_id, &node.tag)).collect::<Vec<_>>());
        assert_eq!(view.empty(source), !expected.children.iter().any(|child|
            child.is_element() || child.is_text_node() && !child.text.is_empty()));
        assert_eq!(view.box_value(source), selector_box_value(expected));
        assert_eq!(view.auto_direction(source), crate::layout::text::html_auto_direction(expected));
        for (actual, expected) in children.into_iter().zip(&expected.children) {
            assert_eq!((actual.node_id, &actual.tag, &actual.text, &actual.attributes),
                (expected.node_id, &expected.tag, &expected.text, &expected.attributes));
            assert_readers(actual, expected, view);
        }
        assert_eq!(crate::css::cascade_incremental::matching_snapshot_node_copies(), copies);
    }

    #[test]
    fn normalized_child_rows_borrow_unfragmented_storage_and_flatten_only_wrappers() {
        let view = SelectorTreeView::NormalizedFormatting;
        let mut root = WebCore::new("section");
        for (id, tag) in [(1, "#text"), (2, "#comment"), (3, "div"), (0, "span")] {
            let mut child = WebCore::new(tag);
            child.node_id = id;
            root.children.push(child);
        }
        let row = view.child_row(&root);
        assert!(matches!(&row, SelectorChildRow::Raw(nodes)
            if nodes.as_ptr() == root.children.as_ptr()));
        assert_eq!(row.iter().map(|node| node.node_id).collect::<Vec<_>>(), [1, 2, 3, 0]);
        assert_eq!(row.iter().rev().map(|node| node.node_id).collect::<Vec<_>>(), [0, 3, 2, 1]);
        assert_eq!(row.len(), 4);
        for tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
            let mut wrapped = WebCore::new("section");
            let mut wrapper = WebCore::new(tag);
            wrapper.node_id = 99;
            wrapper.children = root.children.clone();
            wrapped.children.push(wrapper);
            let row = view.child_row(&wrapped);
            assert!(matches!(&row, SelectorChildRow::Normalized(_)));
            assert_eq!(row.iter().map(|node| node.node_id).collect::<Vec<_>>(), [1, 2, 3, 0]);
            let mut oracle = wrapped.clone();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut oracle);
            assert_readers(&wrapped, &oracle, view);
        }
    }

    #[test]
    fn borrowed_selector_tree_view_children_match_copy_unwrap_with_nonzero_fragments() {
        let mut root = WebCore::new("section");
        root.node_id = 1;
        let mut comment = WebCore::new("#comment");
        comment.text = "Comment".into();
        root.children.push(comment);
        for (index, tag) in ["anonymous-block", "anonymous-table", "anonymous-table-row",
            "anonymous-table-cell"].into_iter().enumerate() {
            let mut outer = WebCore::new(tag);
            outer.node_id = 100 + index as u32;
            outer.text = "discarded wrapper text".into();
            outer.attributes.insert("dir", "rtl");
            let mut nested = WebCore::new("anonymous-block");
            let mut text = WebCore::new("#text");
            text.node_id = 200 + index as u32;
            text.text = if index == 0 { "" } else { "Text" }.into();
            let mut element = WebCore::new(if index % 2 == 0 { "span" } else { "input" });
            element.node_id = 300 + index as u32;
            nested.children = vec![text, element];
            outer.children.push(nested);
            root.children.push(outer);
        }
        let mut unrelated = WebCore::new("custom-wrapper");
        let mut child = WebCore::new("label");
        child.node_id = 400;
        unrelated.children.push(child);
        root.children.push(unrelated);
        let before = format!("{root:?}");
        assert_readers(&root, &root, SelectorTreeView::Raw);
        let mut oracle = root.clone();
        crate::layout::block::unwrap_all_anonymous_blocks(&mut oracle);
        assert_readers(&root, &oracle, SelectorTreeView::NormalizedFormatting);
        let borrowed = SelectorTreeView::NormalizedFormatting.children(&root);
        assert!(std::ptr::eq(borrowed[1], &root.children[1].children[0].children[0]));
        assert!(std::ptr::eq(borrowed[2], &root.children[1].children[0].children[1]));
        assert!(std::ptr::eq(*borrowed.last().unwrap(), root.children.last().unwrap()));
        assert_eq!(format!("{root:?}"), before);
    }

    #[test]
    fn borrowed_selector_tree_view_empty_textarea_and_direction_match_copy_unwrap() {
        for text in ["", " ", "English", "\u{0627}\u{0644}\u{0639}\u{0631}\u{0628}\u{064a}\u{0629}"] {
            for tag in ["div", "textarea"] {
                let mut root = WebCore::new(tag);
                root.node_id = 1;
                let mut wrapper = WebCore::new("anonymous-table-cell");
                wrapper.node_id = 9;
                wrapper.text = "\u{0627}".into();
                wrapper.attributes.insert("dir", "rtl");
                let mut child = WebCore::new("#text");
                child.text = text.into();
                wrapper.children.push(child);
                root.children.push(wrapper);
                for live_value in [None, Some(""), Some("English"), Some("\u{0627}")] {
                    root.value_state = live_value.map(str::to_owned);
                    let mut oracle = root.clone();
                    crate::layout::block::unwrap_all_anonymous_blocks(&mut oracle);
                    assert_readers(&root, &oracle, SelectorTreeView::NormalizedFormatting);
                    assert_readers(&root, &root, SelectorTreeView::Raw);
                }
            }
        }
    }
}

/// Extra context passed down through selector matching.
#[derive(Clone, Copy, Debug)]
pub struct MatchContext<'a> {
    /// Node ID of the focused element (0 = none).
    pub focused_box: u32,
    /// True when focus was moved by keyboard (Tab/Shift+Tab) — drives :focus-visible.
    pub keyboard_focus: bool,
    /// 0-based position among same-tag siblings.
    pub type_child_index: usize,
    /// Count of same-tag siblings (including this element).
    pub type_sibling_count: usize,
    /// Raw pointer to the WebCore being matched (for :has()).
    pub html_box: Option<&'a crate::types::WebCore>,
    /// Read-only ancestor nodes during the selector pass, parallel to `ancestors`.
    pub ancestor_nodes: &'a [&'a crate::types::WebCore],
    /// Set of node IDs on the hover chain (hovered element + all ancestors).
    /// When non-empty, :hover pseudo-class matches elements in this set.
    pub hover_chain: &'a std::collections::HashSet<u32>,
    /// Set of node IDs on the focus-within chain (focused element + all ancestors).
    ///
    /// Combinator matching often checks an ancestor through an `AncestorInfo`
    /// snapshot, where `html_box` is intentionally unavailable. Stateful
    /// pseudo-classes still need to answer for that ancestor.
    pub focus_within_chain: &'a std::collections::HashSet<u32>,
    /// Pressed element and its ancestors, shared by every selector context.
    pub active_chain: &'a std::collections::HashSet<u32>,
    /// Node ID of the element currently being matched (for :hover on ancestors).
    pub element_id: u32,
    /// Node ID of the selector scope root for `:scope` (0 = no scoped query).
    pub scope_root_id: u32,
    /// Borrowed relative-selector anchor when its box has no DOM ID. Compact
    /// sibling contexts retain the complete row and anchor's position in it.
    pub anonymous_scope_anchor: Option<&'a AnonymousScopeAnchor<'a>>,
    /// Node ID named by the document URL fragment for `:target` selectors.
    pub target_id: u32,
    /// Document URL used by URL-state selectors such as `:local-link`.
    pub document_url: &'a str,
    /// Previous non-text sibling info for `+` and `~` combinators.
    pub prev_siblings: &'a [SiblingInfo],
    /// Following non-text sibling info for right-to-left selectors such as
    /// `:nth-last-child(An+B of S)`.
    pub next_siblings: &'a [SiblingInfo],
    /// Complete element sibling row, shared with positional and relational filters.
    pub siblings: &'a [SiblingInfo],
    /// Following sibling DOM element nodes for forward-looking relative selectors
    /// such as `:has(+ S)` and `:has(~ S)`.
    pub next_sibling_nodes: &'a [&'a crate::types::WebCore],
}


#[derive(Clone, Copy)]
struct SelectorMatchContext<'a> {
    base: MatchContext<'a>,
    tree_view: SelectorTreeView,
}
impl<'a> SelectorMatchContext<'a> {
    fn with_base<'b>(self, base: MatchContext<'b>) -> SelectorMatchContext<'b> {
        SelectorMatchContext { base, tree_view: self.tree_view }
    }
}
impl<'a> std::ops::Deref for SelectorMatchContext<'a> {
    type Target = MatchContext<'a>;
    fn deref(&self) -> &Self::Target { &self.base }
}

/// Recursively match a selector (parts slice) against a subject element + its ancestor chain.
/// Works right-to-left: the last segment matches the subject, preceding segments
/// must match ancestors according to the combinator between them.
pub fn matches_selector_with_ancestors(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &MatchContext<'_>,
) -> bool {
    matches_selector_with_ancestors_in_view(parts, tag, attrs, child_index, sibling_count, ancestors, ctx, SelectorTreeView::Raw)
}

pub(crate) fn matches_selector_with_ancestors_in_view(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &MatchContext<'_>,
    tree_view: SelectorTreeView,
) -> bool {
    let context = SelectorMatchContext { base: *ctx, tree_view };
    matches_selector_in_context(parts, tag, attrs, child_index, sibling_count, ancestors, &context)
}

fn matches_selector_in_context(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    let mut keys = MandatoryAncestorKeys::default();
    #[cfg(test)]
    { keys.reference = MANDATORY_ANCESTOR_REFERENCE.with(|flag| flag.get()); }
    matches_selector_with_ancestor_keys(parts, tag, attrs, child_index, sibling_count,
        ancestors, ctx, &mut keys)

}
#[derive(Clone, Copy)]
struct MandatoryAncestorFact {
    part: *const SelectorPart,
    base: *const AncestorInfo,
    scanned: usize,
    first: Option<usize>,
}

#[derive(Default)]
struct MandatoryAncestorKeys {
    facts: [Option<MandatoryAncestorFact>; 8],
    next: usize,
    #[cfg(test)]
    reference: bool,
    #[cfg(test)]
    scans: usize,
    #[cfg(test)]
    hits: usize,
}

impl MandatoryAncestorKeys {
    fn contains(&mut self, part: &SelectorPart, ancestors: &[AncestorInfo], ctx: &SelectorMatchContext<'_>) -> bool {
        #[cfg(test)]
        if self.reference {
            return ancestors.iter().any(|ancestor| matches_part_in_context(
                part, &ancestor.tag, &ancestor.attributes, ancestor.child_index,
                ancestor.sibling_count, ancestors, ctx));
        }
        // Recursive descendant/child calls borrow prefixes of this same immutable
        // row. Facts never escape the outer call or dereference stored addresses.
        for fact in self.facts.iter().flatten() {
            if std::ptr::eq(fact.part, part) && fact.base == ancestors.as_ptr()
                && (ancestors.len() <= fact.scanned || fact.first.is_some())
            {
                #[cfg(test)]
                { self.hits += 1; }
                return fact.first.is_some_and(|index| index < ancestors.len());
            }
        }
        #[cfg(test)]
        { self.scans += 1; }
        let first = ancestors.iter().position(|ancestor| matches_part_in_context(
            part, &ancestor.tag, &ancestor.attributes, ancestor.child_index,
            ancestor.sibling_count, ancestors, ctx));
        self.facts[self.next] = Some(MandatoryAncestorFact {
            part, base: ancestors.as_ptr(), scanned: ancestors.len(), first,
        });
        self.next = (self.next + 1) % self.facts.len();
        first.is_some()
    }
}

fn matches_selector_with_ancestor_keys(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
    keys: &mut MandatoryAncestorKeys,
) -> bool {
    if parts.is_empty() {
        return true;
    }

    // Find the rightmost combinator in `parts`
    let last_comb_pos = parts
        .iter()
        .rposition(|p| matches!(p, SelectorPart::Combinator(_)));

    match last_comb_pos {
        None => {
            // No combinator — all parts must match the subject
            matches_compound_with_context(parts, tag, attrs, child_index, sibling_count, ancestors, ctx)
        }
        Some(pos) => {
            let combinator = match &parts[pos] {
                SelectorPart::Combinator(c) => c.clone(),
                _ => unreachable!(),
            };
            let left_parts = &parts[..pos];
            let right_parts = &parts[pos + 1..];

            // Direct :has() terms are independent conjunctions. Check the
            // subject's cheap predicates and left relation before searching.
            if !right_parts.iter().filter(|part| !matches!(part, SelectorPart::Has(_)))
                .all(|part| matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, ctx)) {
                return false;
            }

            // Later mandatory keys tend to identify a component rather than
            // a shared page root. Keep the budget at two membership probes.
            if left_parts.len() >= 5
                && matches!(combinator, Combinator::Descendant | Combinator::Child)
                && left_parts.iter().all(|part| !matches!(part,
                    SelectorPart::Combinator(c) if !matches!(c, Combinator::Descendant | Combinator::Child)))
            {
                let mut checked = 0;
                for offset in 0..left_parts.len() {
                    let index = left_parts.len() - 1 - offset;
                    #[cfg(test)]
                    let index = if keys.reference { offset } else { index };
                    let part = &left_parts[index];
                    if !matches!(part, SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)) {
                        continue;
                    }
                    if !keys.contains(part, ancestors, ctx) { return false; }
                    checked += 1;
                    if checked == 2 { break; }
                }
            }

            let relation_matches = (|| match combinator {
                Combinator::Descendant => {
                    // Left parts must match any ancestor
                    let needs_following_nodes = parts_may_need_forward_has_nodes(left_parts);
                    for (i, anc) in ancestors.iter().enumerate() {
                        let following = if needs_following_nodes {
                            following_logical_nodes(i.checked_sub(1).and_then(|index| ctx.ancestor_nodes.get(index)).copied(), anc.node_id, ctx.tree_view)
                        } else { Vec::new() };
                        let anc_ctx = ctx.with_base(MatchContext {
                            focused_box: ctx.focused_box,
                            keyboard_focus: ctx.keyboard_focus,
                            type_child_index: anc.type_child_index,
                            type_sibling_count: anc.type_sibling_count,
                            html_box: ctx.ancestor_nodes.get(i).copied(),
                            ancestor_nodes: &ctx.ancestor_nodes[..i.min(ctx.ancestor_nodes.len())],
                            hover_chain: ctx.hover_chain,
                            focus_within_chain: ctx.focus_within_chain,
                            active_chain: ctx.active_chain,
                            element_id: anc.node_id,
                            scope_root_id: ctx.scope_root_id,
                            anonymous_scope_anchor: ctx.anonymous_scope_anchor,
                            target_id: ctx.target_id,
                            document_url: ctx.document_url,
                            prev_siblings: anc.siblings.get(..anc.child_index).unwrap_or(&anc.prev_siblings),
                            siblings: &anc.siblings,
                            next_siblings: anc.siblings.get(anc.child_index + 1..).unwrap_or(&[]),
                            next_sibling_nodes: &following,
                        });
                        if matches_selector_with_ancestor_keys(
                            left_parts,
                            &anc.tag,
                            &anc.attributes,
                            anc.child_index,
                            anc.sibling_count,
                            &ancestors[..i],
                            &anc_ctx,
                            keys,
                        ) {
                            return true;
                        }
                    }
                    false
                }
                Combinator::Child => {
                    // Left parts must match the direct parent (last ancestor)
                    if let Some(parent) = ancestors.last() {
                        let parent_ancestors = &ancestors[..ancestors.len() - 1];
                        let following = if parts_may_need_forward_has_nodes(left_parts) {
                            following_logical_nodes(ctx.ancestor_nodes.len().checked_sub(2)
                                .and_then(|index| ctx.ancestor_nodes.get(index)).copied(), parent.node_id, ctx.tree_view)
                        } else { Vec::new() };
                        let parent_ctx = ctx.with_base(MatchContext {
                            focused_box: ctx.focused_box,
                            keyboard_focus: ctx.keyboard_focus,
                            type_child_index: parent.type_child_index,
                            type_sibling_count: parent.type_sibling_count,
                            html_box: ctx.ancestor_nodes.last().copied(),
                            ancestor_nodes: &ctx.ancestor_nodes
                                [..ctx.ancestor_nodes.len().saturating_sub(1)],
                            hover_chain: ctx.hover_chain,
                            focus_within_chain: ctx.focus_within_chain,
                            active_chain: ctx.active_chain,
                            element_id: parent.node_id,
                            scope_root_id: ctx.scope_root_id,
                            anonymous_scope_anchor: ctx.anonymous_scope_anchor,
                            target_id: ctx.target_id,
                            document_url: ctx.document_url,
                            prev_siblings: parent.siblings.get(..parent.child_index).unwrap_or(&parent.prev_siblings),
                            siblings: &parent.siblings,
                            next_siblings: parent.siblings.get(parent.child_index + 1..).unwrap_or(&[]),
                            next_sibling_nodes: &following,
                        });
                        matches_selector_with_ancestor_keys(
                            left_parts,
                            &parent.tag,
                            &parent.attributes,
                            parent.child_index,
                            parent.sibling_count,
                            parent_ancestors,
                            &parent_ctx,
                            keys,
                        )
                    } else {
                        false
                    }
                }
                // ⛔ Both sibling branches RECURSE. They used to match
                // `left_parts` as a flat compound directly against the sibling,
                // which is only correct when `left_parts` contains no further
                // combinator — and `matches_part_with_context` answers `true`
                // for a `Combinator` part, so anything to its left was then
                // tested against the SIBLING instead of the sibling's ancestor.
                //
                // The effect: sibling combinators worked alone and failed the
                // moment anything preceded them. `i + i` matched; `#p i + i`
                // and `#p > i + i` did not — so `.container > li + li` and
                // `.card h2 + p`, which are everyday selectors, silently never
                // applied.
                Combinator::AdjacentSibling => match ctx.prev_siblings.split_last() {
                    Some((last, before)) => {
                        matches_sibling(left_parts, last, before, sibling_count, tag, ancestors, ctx)
                    }
                    None => false,
                },
                Combinator::GeneralSibling => {
                    // Any previous sibling, each seen with only ITS OWN
                    // preceding siblings — so a nested `a ~ b + c` is judged
                    // against the right list rather than the subject's.
                    (0..ctx.prev_siblings.len()).any(|i| {
                        matches_sibling(
                            left_parts,
                            &ctx.prev_siblings[i],
                            &ctx.prev_siblings[..i],
                            sibling_count,
                            tag,
                            ancestors,
                            ctx,
                        )
                    })
                }
                // Column combinators need table-column association data in the
                // match context. Until that exists, fail closed instead of
                // degrading `col || td` to `col td` and styling every cell.
                Combinator::Column => false,
            })();
            relation_matches && right_parts.iter().filter(|part| matches!(part, SelectorPart::Has(_)))
                .all(|part| matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, ctx))
        }
    }
}

fn matches_compound_with_context(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    for (index, part) in parts.iter().enumerate() {
        if matches!(part, SelectorPart::Has(_)) {
            // Compounds are conjunctions. Reject cheap trailing predicates
            // before a relational search, without allocating reordered parts.
            let remaining = &parts[index..];
            return remaining.iter().filter(|part| !matches!(part, SelectorPart::Has(_)))
                .all(|part| matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, ctx))
                && remaining.iter().filter(|part| matches!(part, SelectorPart::Has(_)))
                    .all(|part| matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, ctx));
        }
        if !matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, ctx) {
            return false;
        }
    }
    true
}

// Only leading +/~ in a :has() argument consumes the anchor's following DOM
// nodes. Recurse conservatively even when a nested :has() uses another anchor.
fn parts_may_need_forward_has_nodes(parts: &[SelectorPart]) -> bool {
    parts.iter().any(|part| match part {
        SelectorPart::Has(selectors) => selectors.iter().any(|selector| {
            matches!(selector.parts.first(), Some(SelectorPart::Combinator(
                Combinator::AdjacentSibling | Combinator::GeneralSibling
            ))) || parts_may_need_forward_has_nodes(&selector.parts)
        }),
        SelectorPart::Not(selector) => parts_may_need_forward_has_nodes(&selector.parts),
        SelectorPart::Is(selectors) | SelectorPart::Where(selectors)
            | SelectorPart::NthFiltered { selectors, .. } => selectors.iter()
                .any(|selector| parts_may_need_forward_has_nodes(&selector.parts)),
        _ => false,
    })
}

#[cfg(test)]
mod mandatory_ancestor_tests {
    use super::*;

    fn reference<R>(enabled: bool, f: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { MANDATORY_ANCESTOR_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let previous = MANDATORY_ANCESTOR_REFERENCE.with(|flag| flag.replace(enabled));
        let _restore = Restore(previous);
        f()
    }

    fn context<'a>(node: &'a WebCore, ancestors: &'a [&'a WebCore], state: &'a HashSet<u32>) -> MatchContext<'a> {
        MatchContext {
            focused_box: node.node_id, keyboard_focus: true,
            type_child_index: 0, type_sibling_count: 1, html_box: Some(node),
            ancestor_nodes: ancestors, hover_chain: state, focus_within_chain: state,
            active_chain: state, element_id: node.node_id, scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: node.node_id, document_url: "https://example.test/#target",
            prev_siblings: &[], next_siblings: &[], siblings: &[], next_sibling_nodes: &[],
        }
    }

    #[test]
    fn anonymous_scope_identity_does_not_alias_other_zero_id_boxes_or_rows() {
        let mut node = WebCore::new("div");
        node.node_id = 0;
        let other = node.clone();
        let row = [SiblingInfo::from_node(&node), SiblingInfo::from_node(&other)];
        let other_row = row.clone();
        let anchor = AnonymousScopeAnchor { node: &node, siblings: &row, index: 0 };
        let state = HashSet::new();
        let mut ctx = context(&node, &[], &state);
        ctx.anonymous_scope_anchor = Some(&anchor);
        ctx.siblings = &row;
        let selector = parse_selector(":scope");
        let matches = |ctx: &MatchContext<'_>, index| matches_selector_with_ancestors(
            &selector.parts, "div", &node.attributes, index, row.len(), &[], ctx);
        assert!(matches(&ctx, 0));
        ctx.html_box = None;
        assert!(matches(&ctx, 0), "compact sibling context retains identity");
        assert!(!matches(&ctx, 1), "another zero-ID sibling is not the anchor");
        ctx.html_box = Some(&other);
        ctx.siblings = &other_row;
        assert!(!matches(&ctx, 0), "an identical row must not alias the borrowed row");
        ctx.anonymous_scope_anchor = None;
        assert!(!matches(&ctx, 0), "zero is still no public query scope");
    }

    fn fixture() -> (Vec<WebCore>, WebCore) {
        let mut ancestors = Vec::new();
        for (index, class) in ["lia-body common", "common", "later common", "common"].iter().enumerate() {
            let mut node = WebCore::new("div");
            node.node_id = index as u32 + 1;
            node.attributes.insert("class", *class);
            if index == 2 { node.attributes.insert("id", "owner"); }
            ancestors.push(node);
        }
        let mut target = WebCore::new("input");
        target.node_id = 10;
        target.attributes.insert("class", "target");
        target.checkedness = true;
        (ancestors, target)
    }

    #[test]
    fn ancestor_bloom_rejection_preserves_matcher_and_state_parts() {
        let (nodes, target) = fixture();
        let infos: Vec<_> = nodes.iter().map(crate::css::cascade::projected_ancestor_info).collect();
        let ancestors: Vec<_> = nodes.iter().collect();
        let state = HashSet::from([1, 2, 3, 4, 10]);
        let ctx = context(&target, &ancestors, &state);
        for length in 0..=infos.len() {
            let bloom = AncestorBloom::from_ancestors(&infos[..length]);
            for source in [
                ".lia-body .common .later .target", ".absent .target",
                "#owner > .common > .target", "#missing .target",
                ".lia-body .target:hover", ".lia-body .target:not(:hover)",
                ":is(.absent,.lia-body) .target", ":where(.absent,.lia-body) .target",
                ":not(.absent) .target", ".lia-body :is(.absent,.target)",
                ".absent + .target", ".absent ~ .common .target",
                ".lia-body > .absent + .target", "DIV .target", "input.target",
            ] {
                let selector = parse_selector(source);
                assert!(selector.valid, "{source}");
                let allowed = bloom.contains_filter(&selector.required_ancestors);
                for parts in [&selector.parts[..], &selector.base_parts[..]] {
                    if parts.is_empty() { continue; }
                    let expected = matches_selector_with_ancestors(parts, &target.tag,
                        &target.attributes, 0, 1, &infos[..length], &ctx);
                    assert_eq!(allowed && expected, expected, "{source} ancestors={length}");
                }
            }
        }
        let absent = parse_selector(".absent .target");
        assert!(!AncestorBloom::from_ancestors(&infos).contains_filter(&absent.required_ancestors));
        let sibling = parse_selector(".absent + .target");
        assert!(AncestorBloom::new().contains_filter(&sibling.required_ancestors));
        // New DOM facts must be read afresh, not cached across a mutation.
        let mut changed = infos.clone();
        std::sync::Arc::make_mut(&mut changed[0].attributes).insert("class", "absent");
        assert!(AncestorBloom::from_ancestors(&changed).contains_filter(&absent.required_ancestors));
    }

    #[test]
    fn mandatory_ancestor_reference_parity_preserves_wrappers_and_mixed_relations() {
        let (nodes, target) = fixture();
        let infos: Vec<_> = nodes.iter().map(crate::css::cascade::projected_ancestor_info).collect();
        let ancestors: Vec<_> = nodes.iter().collect();
        let state = HashSet::from([1, 2, 3, 4, 10]);
        let ctx = context(&target, &ancestors, &state);
        for source in [
            ".lia-body .common .later .target", ".lia-body .common .absent .target",
            ".lia-body .common #owner > .common > .target",
            ".lia-body .common .common .common .target",
            ".absent .common .later .target", ".lia-body .later .common .target",
            ".lia-body :is(.absent,.common) .later .target",
            ".lia-body :where(.absent,.common) .later .target",
            ".lia-body :not(.absent) .later .target",
            ".lia-body .common :nth-child(1 of .later) .target",
            ".lia-body .common :has(.badge) .target",
            ".lia-body .common:hover .later .target:checked",
            ".lia-body .common .later .target:not(:hover)",
            ".lia-body .common + .later .target",
            ".lia-body .common ~ .later .target",
        ] {
            let selector = parse_selector(source);
            assert!(selector.valid, "{source}");
            for parts in [&selector.parts[..], &selector.base_parts[..]] {
                for prefix in 0..=infos.len() {
                    let prefix_ctx = MatchContext { ancestor_nodes: &ancestors[..prefix], ..ctx };
                    let run = || matches_selector_with_ancestors(parts, &target.tag,
                        &target.attributes, 0, 1, &infos[..prefix], &prefix_ctx);
                    assert_eq!(reference(false, run), reference(true, run), "{source}, prefix={prefix}");
                }
            }
        }
    }

    #[test]
    fn mandatory_ancestor_facts_reuse_only_exact_keys_and_immutable_prefixes() {
        let (nodes, target) = fixture();
        let infos: Vec<_> = nodes.iter().map(crate::css::cascade::projected_ancestor_info).collect();
        let ancestors: Vec<_> = nodes.iter().collect();
        let state = HashSet::new();
        let ctx = SelectorMatchContext {
            base: context(&target, &ancestors, &state),
            tree_view: SelectorTreeView::Raw,
        };
        let key = SelectorPart::Class("later".into());
        let missing = SelectorPart::Class("absent".into());
        let mut memo = MandatoryAncestorKeys::default();
        assert!(memo.contains(&key, &infos, &ctx));
        assert!(!memo.contains(&key, &infos[..2], &ctx));
        assert!(memo.contains(&key, &infos[..3], &ctx));
        assert!(!memo.contains(&missing, &infos, &ctx));
        assert!(!memo.contains(&missing, &infos[..1], &ctx));
        assert_eq!(memo.scans, 2);
        assert_eq!(memo.hits, 3);
        // A different row with the same length/positions cannot borrow a fact.
        let mut changed = infos.clone();
        changed[2].attributes = std::sync::Arc::new(crate::dom::attrs::AttrMap::new());
        assert!(!memo.contains(&key, &changed, &ctx));
        let parts: Vec<_> = (0..32).map(|index|
            SelectorPart::Class(format!("absent-{index}"))).collect();
        let mut bounded = MandatoryAncestorKeys::default();
        for part in &parts {
            assert!(!bounded.contains(&part, &infos, &ctx));
        }
        assert_eq!(bounded.facts.iter().flatten().count(), 8);
        assert_eq!(bounded.scans, 32);
        assert!(!bounded.contains(&parts[0], &infos, &ctx));
        assert_eq!(bounded.scans, 33, "eviction falls back to the exact scan");
        let mut fresh = MandatoryAncestorKeys::default();
        assert!(!fresh.contains(&key, &changed, &ctx));
        assert_eq!(fresh.hits, 0, "a new selector call cannot inherit old facts");
    }

    #[test]
    fn blank_selector_uses_the_current_control_value_in_both_tree_views() {
        let mut input = WebCore::new("input");
        input.node_id = 1;
        input.attributes.insert("value", "markup");
        let state = HashSet::new();
        let part = SelectorPart::PseudoClass("blank".into());
        for value in ["", "typed"] {
            input.value_state = Some(value.into());
            for tree_view in [SelectorTreeView::Raw, SelectorTreeView::NormalizedFormatting] {
                let ctx = SelectorMatchContext { base: context(&input, &[], &state), tree_view };
                assert_eq!(matches_part_in_context(&part, "input", &input.attributes,
                    0, 1, &[], &ctx), value.is_empty());
            }
        }
    }

    #[test]
    fn mandatory_ancestor_canonical_rule_buckets_match_reference() {
        use crate::css::cascade::{MatchSets, match_rules};
        fn buckets(sets: MatchSets) -> [Vec<(u32, usize, Option<u32>)>; 16] {
            [sets.matched, sets.hover_matched, sets.active_matched, sets.visited_matched,
                sets.before_matched, sets.after_matched, sets.selection_matched,
                sets.placeholder_matched, sets.marker_matched, sets.backdrop_matched,
                sets.file_selector_button_matched, sets.details_content_matched,
                sets.spelling_error_matched, sets.grammar_error_matched,
                sets.first_line_matched, sets.first_letter_matched]
        }
        let (nodes, target) = fixture();
        let infos: Vec<_> = nodes.iter().map(crate::css::cascade::projected_ancestor_info).collect();
        let ancestors: Vec<_> = nodes.iter().collect();
        let mut sheet = Stylesheet::default();
        for suffix in ["", ":hover", ":active", ":visited", ":not(:hover)",
            "::before", "::after", "::selection", "::placeholder", "::marker",
            "::backdrop", "::file-selector-button", "::details-content",
            "::spelling-error", "::grammar-error", "::first-line", "::first-letter"] {
            sheet.parse_and_add_author(&format!(
                ".lia-body .common .later .target{suffix}{{color:red;content:'x'}}\
                 .lia-body .common .absent .target{suffix}{{color:blue}}"));
        }
        sheet.rebuild_index();
        let siblings = std::sync::Arc::new(vec![SiblingInfo::from_node(&target)]);
        for state in [HashSet::new(), HashSet::from([1, 2, 3, 4, 10])] {
            let run = || {
                let mut candidates = Vec::new();
                buckets(match_rules(&target, &sheet, &infos, &ancestors, 0, 1, 0, 1,
                    1280.0, 720.0, target.node_id, true, &state, &state, &state,
                    target.node_id, "https://example.test/#target", &[], &siblings,
                    &[], &[], &mut candidates, None))
            };
            assert_eq!(reference(false, run), reference(true, run));
        }
    }

    #[test]
    #[ignore = "manual saved-SAP selector A/B benchmark; no resource fetching"]
    fn mandatory_ancestor_saved_sap_benchmark() {
        let path = std::env::var("WEBCORE_SAP_CSS").unwrap_or_else(|_| "/Users/youness/www/html/websites/sapcommunity_files/sapglow.css".into());
        let source = std::fs::read_to_string(path).expect("saved SAP stylesheet");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(&source);
        sheet.rebuild_index();
        let (nodes, mut target) = fixture();
        let infos: Vec<_> = nodes.iter().map(crate::css::cascade::projected_ancestor_info).collect();
        let ancestors: Vec<_> = nodes.iter().collect();
        target.tag = "a".into();
        target.attributes.insert("class", "lia-link-navigation lia-form-label board-title lia-quilt-column-right");
        let state = HashSet::new();
        let ctx = context(&target, &ancestors, &state);
        let mut candidates = Vec::new();
        sheet.candidate_rules(&target.tag, None,
            target.attributes.get("class").unwrap().split_ascii_whitespace(), &mut candidates);
        let bloom = AncestorBloom::from_ancestors(&infos);
        let run = || candidates.iter().flat_map(|index| sheet.rules[*index].selectors.iter())
            .map(|selector| bloom.contains_filter(&selector.required_ancestors)
                && matches_selector_with_ancestors(&selector.parts,
                    &target.tag, &target.attributes, 0, 1, &infos, &ctx)).collect::<Vec<_>>();
        assert_eq!(reference(false, run), reference(true, run));
        for baseline in [true, false, false, true] {
            let start = std::time::Instant::now();
            reference(baseline, || {
                for _ in 0..100 { std::hint::black_box(run()); }
            });
            eprintln!("SAP rules={} candidates={} reference={} iterations=100 elapsed={:?}",
                sheet.rules.len(), candidates.len(), baseline, start.elapsed());
        }
    }
}

#[cfg(test)]
mod forward_has_dependency_tests {
    use super::*;

    #[test]
    fn forward_has_dependency_retains_wrappers_mixed_lists_and_complex_has() {
        for source in [
            ":has(+ .next)", ":has(~ .next)",
            ":not(:has(+ .next))", ":is(.other,:has(+ .next))",
            ":where(:has(~ .next))", ":nth-child(1 of :has(+ .next))",
            ":nth-last-child(1 of :where(:not(:has(~ .next))))",
            ":has(.missing,+ .next)", ":has(> .missing,~ .next)",
            ":has(+ .next > .child)",
        ] {
            let selector = parse_selector(source);
            assert!(selector.valid, "{source}");
            assert!(parts_may_need_forward_has_nodes(&selector.parts), "{source}");
        }
    }

    #[test]
    fn forward_has_dependency_omits_descendant_and_ordinary_sibling_relations() {
        for source in [
            ".a + .b", ".a ~ .b", ":has(.badge)", ":has(> .a > .b)",
            ":has(.a + .b)", ":has(.a ~ .b)", ":has(.a,> .b)",
            ":not(:has(.a + .b))", ":is(.other,:has(.badge))",
            ":where(:has(> .badge))", ":nth-child(1 of :has(.a + .b))",
            ":has(.child > .badge)",
        ] {
            let selector = parse_selector(source);
            assert!(selector.valid, "{source}");
            assert!(!parts_may_need_forward_has_nodes(&selector.parts), "{source}");
        }
    }
}

/// Match the left-hand side of a sibling combinator against one sibling.
///
/// Recurses through `matches_selector_with_ancestors` so any further
/// combinator inside `left_parts` is resolved against that sibling's own
/// context: the siblings that precede IT, and the ancestors it shares with the
/// subject.
fn following_logical_nodes(parent: Option<&crate::types::WebCore>, node_id: u32, view: SelectorTreeView) -> Vec<&crate::types::WebCore> {
    let mut nodes = Vec::new();
    if let Some(parent) = parent {
        nodes = view.element_children(parent);
        if let Some(index) = nodes.iter().position(|node| node.node_id == node_id) {
            nodes.drain(..=index);
        } else {
            nodes.clear();
        }
    }
    nodes
}

fn matches_sibling(
    left_parts: &[SelectorPart],
    sib: &SiblingInfo,
    sib_prev: &[SiblingInfo],
    sibling_count: usize,
    subject_tag: &str,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    let sibling_node = ctx.ancestor_nodes.last().and_then(|parent| {
        if sib.node_id == 0 { return None; }
        if ctx.tree_view == SelectorTreeView::Raw {
            return crate::dom::query::visit_logical_element_children(parent, &mut |child| {
                if child.node_id == sib.node_id { std::ops::ControlFlow::Break(child) }
                else { std::ops::ControlFlow::Continue(()) }
            }).break_value();
        }
        ctx.tree_view.element_children(parent).into_iter().find(|child| child.node_id == sib.node_id)
    });
    let attrs = if sibling_node.is_some() {
        std::borrow::Cow::Borrowed(&sib.attributes)
    } else if sib.checkedness || sib.selectedness {
        let mut attrs = sib.attributes.clone();
        if sib.checkedness {
            attrs.insert("checked".to_string(), String::new());
        }
        if sib.selectedness {
            attrs.insert("selected".to_string(), String::new());
        }
        std::borrow::Cow::Owned(attrs)
    } else {
        std::borrow::Cow::Borrowed(&sib.attributes)
    };
    let needs_type_position = parts_need_type_position(left_parts);
    let following = if parts_may_need_forward_has_nodes(left_parts) {
        following_logical_nodes(ctx.ancestor_nodes.last().copied(), sib.node_id, ctx.tree_view)
    } else {
        Vec::new()
    };
    let sib_ctx = ctx.with_base(MatchContext {
        focused_box: ctx.focused_box,
        keyboard_focus: ctx.keyboard_focus,
        type_child_index: if needs_type_position {
            sib_prev.iter()
                .filter(|other| other.tag.eq_ignore_ascii_case(&sib.tag))
                .count()
        } else {
            0
        },
        type_sibling_count: if !needs_type_position {
            0
        } else if subject_tag.eq_ignore_ascii_case(&sib.tag) {
            ctx.type_sibling_count
        } else if !ctx.siblings.is_empty() {
            ctx.siblings.iter().filter(|other| other.tag.eq_ignore_ascii_case(&sib.tag)).count()
        } else if let Some(parent) = ctx.ancestor_nodes.last() {
            let mut count = 0;
            if ctx.tree_view == SelectorTreeView::Raw {
                let _ = crate::dom::query::visit_logical_element_children(parent, &mut |child| {
                    count += usize::from(child.tag.eq_ignore_ascii_case(&sib.tag));
                    std::ops::ControlFlow::<()>::Continue(())
                });
            } else {
                for child in ctx.tree_view.element_children(parent) {
                    count += usize::from(child.tag.eq_ignore_ascii_case(&sib.tag));
                }
            }
            count
        } else {
            ctx.prev_siblings.iter().chain(ctx.next_siblings)
                .filter(|other| other.tag.eq_ignore_ascii_case(&sib.tag)).count()
                + usize::from(subject_tag.eq_ignore_ascii_case(&sib.tag))
        },
        html_box: sibling_node,
        ancestor_nodes: ctx.ancestor_nodes,
        hover_chain: ctx.hover_chain,
        focus_within_chain: ctx.focus_within_chain,
        active_chain: ctx.active_chain,
        element_id: sib.node_id,
        scope_root_id: ctx.scope_root_id,
        anonymous_scope_anchor: ctx.anonymous_scope_anchor,
        target_id: ctx.target_id,
        document_url: ctx.document_url,
        prev_siblings: sib_prev,
        siblings: ctx.siblings,
        next_siblings: ctx.siblings.get(sib_prev.len() + 1..).unwrap_or(&[]),
        next_sibling_nodes: &following,
    });
    matches_selector_in_context(
        left_parts,
        &sib.tag,
        &attrs,
        sib_prev.len(),
        sibling_count,
        ancestors,
        &sib_ctx,
    )
}

fn parts_need_type_position(parts: &[SelectorPart]) -> bool {
    parts.iter().any(|part| match part {
        SelectorPart::Nth { of_type, .. } => *of_type,
        SelectorPart::NthFiltered { selectors, .. } => selectors.iter().any(|selector|
            parts_need_type_position(&selector.parts)),
        SelectorPart::PseudoClass(name) => matches!(name.split('(').next().unwrap_or(name),
            "first-of-type" | "last-of-type" | "only-of-type" | "nth-of-type" | "nth-last-of-type"),
        SelectorPart::Not(inner) => parts_need_type_position(&inner.parts),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) =>
            list.iter().any(|selector| parts_need_type_position(&selector.parts)),
        _ => false,
    })
}

pub(crate) fn matches_part_with_context(
    part: &SelectorPart,
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &MatchContext<'_>,
) -> bool {
    let context = SelectorMatchContext { base: *ctx, tree_view: SelectorTreeView::Raw };
    matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, &context)
}

fn matches_part_in_context(
    part: &SelectorPart,
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    match part {
        SelectorPart::Universal => true,
        SelectorPart::NthFiltered { a, b, from_end, selectors } => {
            if !selectors.iter().any(|selector| matches_selector_in_context(
                &selector.parts, tag, attrs, child_index, sibling_count, ancestors, ctx)) {
                return false;
            }
            let range = if *from_end {
                child_index.saturating_add(1)..ctx.siblings.len()
            } else {
                0..child_index.min(ctx.siblings.len())
            };
            let position = range.filter(|index| selectors.iter().any(|selector|
                matches_sibling(&selector.parts, &ctx.siblings[*index], &ctx.siblings[..*index],
                    sibling_count, tag, ancestors, ctx))).count() + 1;
            nth_position_matches(*a, *b, position)
        }
        SelectorPart::Nth { a, b, from_end, of_type } => {
            let (index, count) = if *of_type {
                (ctx.type_child_index, ctx.type_sibling_count)
            } else {
                (child_index, sibling_count)
            };
            let position = if *from_end {
                let Some(position) = count.checked_sub(index) else { return false; };
                position
            } else {
                index + 1
            };
            nth_position_matches(*a, *b, position)
        }
        SelectorPart::Tag(t) => tag.eq_ignore_ascii_case(t),
        SelectorPart::Id(id) => attrs.get("id").map(|s| s == id).unwrap_or(false),
        SelectorPart::Class(cls) => attrs
            .get("class")
            .map(|s| s.split_ascii_whitespace().any(|c| c == cls))
            .unwrap_or(false),
        SelectorPart::Attribute {
            name,
            op,
            value,
            case_sensitive,
        } => {
            // **An attribute NAME in a selector is ASCII case-insensitive for
            // an HTML document.** HTML folds attribute names on the way in, so
            // `[DATA-Foo]` and `[data-foo]` name the same attribute — and a
            // page that writes `setAttribute("DATA-Foo", …)` and then styles
            // `[DATA-Foo]` is one a browser handles without comment.
            //
            // Exact FIRST, fold only on a miss — the same shape the namespace
            // tree settled on, and it leaves an XML document (whose attribute
            // names keep their case) matching exactly as it must.
            //
            // The tag name already worked this way (`eq_ignore_ascii_case`);
            // the attribute name was the half nobody folded, so `[DATA-foo]`
            // silently matched nothing.
            let found = attrs.get(name).or_else(|| {
                attrs
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v)
            });
            // Selectors §6.3. An explicit `s` forces case-sensitive matching,
            // an explicit `i` forces case-insensitive; with no flag the value
            // is matched case-sensitively, which is what HTML asks for on every
            // attribute the UA sheet does not tag with `i`.
            let fold = case_sensitive == &Some(false);
            let Some(av) = found else { return false; };
            let equals = |candidate: &str| {
                if fold { candidate.eq_ignore_ascii_case(value) }
                else { candidate == value }
            };
            let prefix = || av.get(..value.len()).is_some_and(equals);
            match op {
                AttrOp::Exists => true,
                AttrOp::Eq => equals(av),
                AttrOp::Includes => !value.is_empty() && av.split_ascii_whitespace().any(equals),
                AttrOp::StartsWith => !value.is_empty() && prefix(),
                AttrOp::EndsWith => !value.is_empty() && av.len().checked_sub(value.len())
                    .and_then(|start| av.get(start..)).is_some_and(equals),
                AttrOp::Contains => !value.is_empty() && if fold {
                    av.as_bytes().windows(value.len()).any(|part| part.eq_ignore_ascii_case(value.as_bytes()))
                } else { av.contains(value.as_str()) },
                AttrOp::DashMatch => {
                    equals(av) || (prefix() && av.as_bytes().get(value.len()) == Some(&b'-'))
                }
            }
        }
        SelectorPart::Not(inner) => !matches_selector_in_context(&inner.parts, tag, attrs, child_index, sibling_count, ancestors, ctx),
        SelectorPart::Is(list) => list.iter().any(|sel| {
            matches_selector_in_context(&sel.parts, tag, attrs, child_index, sibling_count, ancestors, ctx)
        }),
        SelectorPart::Where(list) => list.iter().any(|sel| {
            matches_selector_in_context(&sel.parts, tag, attrs, child_index, sibling_count, ancestors, ctx)
        }),
        SelectorPart::Has(inner) => {
            if let Some(b) = ctx.html_box {
                inner.iter().any(|sel| has_relative_matching(b, sel, child_index, sibling_count, ancestors, ctx))
            } else {
                false
            }
        }
        SelectorPart::PseudoClass(pc) => {
            let pc = pc.as_str();
            match pc {
                "defined" => !crate::types::custom_elements::valid_custom_element_name(tag)
                    || ctx.html_box.is_some_and(|node| node.custom_element_upgraded),
                "first-child" => child_index == 0,
                "last-child" => child_index + 1 == sibling_count,
                "only-child" => sibling_count == 1,
                "first-of-type" => ctx.type_child_index == 0,
                "last-of-type" => ctx.type_child_index + 1 == ctx.type_sibling_count,
                "only-of-type" => ctx.type_sibling_count == 1,
                "root" => tag.eq_ignore_ascii_case("html"),
                "scope" => {
                    if ctx.scope_root_id != 0 { ctx.element_id == ctx.scope_root_id }
                    else { ctx.element_id == 0 && ctx.anonymous_scope_anchor.is_some_and(|anchor| {
                        ctx.html_box.is_some_and(|node| std::ptr::eq(node, anchor.node))
                            || (!anchor.siblings.is_empty()
                                && std::ptr::eq(anchor.siblings, ctx.siblings) && child_index == anchor.index)
                    }) }
                }
                // Selectors §14.3 — no element children and no TEXT children.
                // Comments and processing instructions do not count, which is
                // why this asks `is_element`/`is_text_node` rather than
                // `children.is_empty()`: since comments became real nodes,
                // `<div><!--x--></div>` has a child and is still `:empty`.
                //
                // `html_box` is `None` when the subject is an ANCESTOR being
                // matched for a combinator, and false is the right answer
                // there: an `:empty` element has no descendants for the rest of
                // the selector to have matched.
                "empty" => match ctx.html_box {
                    Some(b) => ctx.tree_view.empty(b),
                    None => false,
                },
                // Focus
                "focus" => {
                    if ctx.focused_box != 0 {
                        if let Some(b) = ctx.html_box {
                            b.node_id != 0 && b.node_id == ctx.focused_box
                        } else {
                            ctx.element_id != 0 && ctx.element_id == ctx.focused_box
                        }
                    } else {
                        false
                    }
                }
                // :focus-visible matches when focus arrived via keyboard, OR when the
                // element is a text-entry control (input, textarea, contenteditable) —
                // matching browser behaviour where the caret always needs a visible ring.
                "focus-visible" => {
                    if ctx.focused_box == 0 {
                        return false;
                    }
                    if let Some(b) = ctx.html_box {
                        if b.node_id == 0 || b.node_id != ctx.focused_box {
                            return false;
                        }
                        ctx.keyboard_focus || is_text_entry(b)
                    } else {
                        // Fallback: use element_id when html_box not available
                        ctx.element_id != 0
                            && ctx.element_id == ctx.focused_box
                            && ctx.keyboard_focus
                    }
                }
                "focus-within" => {
                    if ctx.focused_box != 0 {
                        if let Some(b) = ctx.html_box {
                            // Is this box itself focused, or does it contain the focused element?
                            (b.node_id != 0 && b.node_id == ctx.focused_box)
                                || is_or_contains_focused(b, ctx.focused_box, ctx.tree_view)
                        } else {
                            ctx.element_id != 0 && ctx.focus_within_chain.contains(&ctx.element_id)
                        }
                    } else {
                        false
                    }
                }
                // Form state
                // `:checked` matches CHECKEDNESS (Selectors §11.1: "elements
                // that are checked"), not the `checked` attribute. Matching the
                // attribute meant a box the user ticked kept the unchecked
                // styling while the painter drew a tick — the selector and the
                // paint disagreeing about one box.
                // Top-layer membership (CSS Position §6). Both of these were
                // in `is_known_pseudo_class` — so they PARSED — with no arm
                // here at all: recognised names that matched nothing, which is
                // indistinguishable from a rule that never applies.
                "modal" => matches!(
                    ctx.html_box.and_then(|b| b.top_layer_kind),
                    Some(crate::types::TopLayerKind::ModalDialog)
                ),
                "popover-open" => matches!(
                    ctx.html_box.and_then(|b| b.top_layer_kind),
                    Some(crate::types::TopLayerKind::Popover)
                ),
                "open" => {
                    attrs.contains_key("open")
                        || matches!(ctx.html_box.and_then(|b| b.top_layer_kind), Some(_))
                }
                "closed" => {
                    matches!(tag, "details" | "dialog")
                        && !attrs.contains_key("open")
                        && ctx.html_box.and_then(|b| b.top_layer_kind).is_none()
                }
                "playing" => {
                    is_media_element_tag(tag)
                        && ctx
                            .html_box
                            .is_some_and(|b| !b.media_paused && !b.media_ended)
                }
                "paused" => {
                    is_media_element_tag(tag) && ctx.html_box.is_some_and(|b| b.media_paused)
                }
                "seeking" => {
                    is_media_element_tag(tag) && ctx.html_box.is_some_and(|b| b.media_seeking)
                }
                "muted" => is_media_element_tag(tag) && ctx.html_box.is_some_and(|b| b.media_muted),
                "buffering" | "stalled" | "volume-locked" => false,
                "checked" => {
                    if tag == "option" {
                        ctx.html_box
                            .map(|b| b.selectedness)
                            .unwrap_or_else(|| attrs.contains_key("selected"))
                    } else {
                        ctx.html_box
                            .map(|b| b.checkedness)
                            .unwrap_or_else(|| attrs.contains_key("checked"))
                    }
                }
                // Disabledness is INHERITED from a disabled `<fieldset>`
                // (HTML §4.10.19.6), so the attribute on the element itself is
                // only half the question. The ancestor chain carries each
                // ancestor's attributes, which is what makes the second half
                // answerable on the raw tag+attrs path as well as the box path.
                "disabled" => is_actually_disabled(tag, attrs, ancestors),
                "enabled" => is_form_control(tag) && !is_actually_disabled(tag, attrs, ancestors),
                "read-only" => !is_read_write(tag, attrs, ancestors),
                "read-write" => is_read_write(tag, attrs, ancestors),
                // Link
                "any-link" | "link" => {
                    attrs.contains_key("href") && matches!(tag, "a" | "area" | "link")
                }
                "active" => ctx.active_chain.contains(&ctx.element_id),
                "visited" => false,
                "hover" => {
                    // :hover matches when the element being matched is in the
                    // hover chain (the hovered element + all its ancestors).
                    if !ctx.hover_chain.is_empty() && ctx.element_id != 0 {
                        ctx.hover_chain.contains(&ctx.element_id)
                    } else {
                        false
                    }
                }
                // HTML §4.16.3. `required`/`optional` are a partition over the
                // controls that CAN be required — a `<div required>` is
                // neither, and neither is an `<input type=button required>`.
                "required" => is_requirable(tag, attrs) && attrs.contains_key("required"),
                "optional" => is_requirable(tag, attrs) && !attrs.contains_key("required"),
                // The placeholder is showing when there IS one and the control
                // is empty. The box carries the live value; `value` is the
                // fallback for the paths that match on bare tag+attrs.
                "placeholder-shown" => {
                    let has_placeholder = attrs
                        .get("placeholder")
                        .map(|p| !p.is_empty())
                        .unwrap_or(false);
                    if !has_placeholder || !matches!(tag, "input" | "textarea") {
                        return false;
                    }
                    match ctx.html_box.and_then(|b| b.value_state.as_ref()) {
                        Some(v) => v.is_empty(),
                        None => attrs.get("value").map(|v| v.is_empty()).unwrap_or(true),
                    }
                }
                // A checkbox or radio put in the indeterminate state by script.
                // It is NOT the `indeterminate` content attribute — there isn't
                // one — so a box is the only place the answer can come from.
                "indeterminate" => ctx
                    .html_box
                    .map(|b| {
                        b.data
                            .get("indeterminate")
                            .map(|v| v == "true")
                            .unwrap_or(false)
                    })
                    .unwrap_or(false),
                // Checked/selected defaults use markup, not live state. Submit
                // defaults require the full form-owner/tree-order context.
                "default" => match tag {
                    "button" | "input" if ctx.html_box.is_some_and(is_submit_button) => {
                        let root = ctx.ancestor_nodes.first().copied().or(ctx.html_box);
                        root.is_some_and(|root| form_owner_id(root, ctx.element_id)
                            .is_some_and(|owner| default_submit_button(root, owner) == Some(ctx.element_id)))
                    }
                    "input" => attrs.get("type").is_some_and(|kind|
                        kind.eq_ignore_ascii_case("checkbox") || kind.eq_ignore_ascii_case("radio"))
                        && attrs.contains_key("checked"),
                    "option" => attrs.contains_key("selected"),
                    _ => false,
                },
                "valid" => {
                    selector_validity(tag, attrs, ctx.html_box, ancestors, ctx.tree_view).is_some_and(|v| v.valid)
                }
                "invalid" => {
                    selector_validity(tag, attrs, ctx.html_box, ancestors, ctx.tree_view).is_some_and(|v| !v.valid)
                }
                "in-range" => selector_validity(tag, attrs, ctx.html_box, ancestors, ctx.tree_view)
                    .is_some_and(|v| v.range_applicable && !v.range_underflow && !v.range_overflow),
                "out-of-range" => selector_validity(tag, attrs, ctx.html_box, ancestors, ctx.tree_view)
                    .is_some_and(|v| v.range_underflow || v.range_overflow),
                "user-valid" => {
                    ctx.html_box.is_some_and(selector_has_user_input)
                        && selector_validity(tag, attrs, ctx.html_box, ancestors, ctx.tree_view)
                            .is_some_and(|v| v.valid)
                }
                "user-invalid" => {
                    ctx.html_box.is_some_and(selector_has_user_input)
                        && selector_validity(tag, attrs, ctx.html_box, ancestors, ctx.tree_view)
                            .is_some_and(|v| !v.valid)
                }
                "autofill" => ctx.html_box.is_some_and(|node| node.autofilled),
                "blank" => ctx
                    .html_box
                    .map(|node| ctx.tree_view.box_value(node))
                    .unwrap_or_default()
                    .is_empty(),
                _ => {
                    // Embedders may construct raw pseudo parts; parsed stylesheets
                    // already retain Nth/NthFiltered and never enter this fallback.
                    if pc.starts_with("nth-child(") || pc.starts_with("nth-last-child(") {
                        let selector = parse_selector(&format!(":{pc}"));
                        return selector.valid && selector.parts.len() == 1
                            && matches!(selector.parts[0], SelectorPart::Nth { .. }
                                | SelectorPart::NthFiltered { .. })
                            && matches_part_in_context(&selector.parts[0], tag, attrs,
                                child_index, sibling_count, ancestors, ctx);
                    }
                    if let Some(inner) = pc
                        .strip_prefix("nth-of-type(")
                        .and_then(|s| s.strip_suffix(')'))
                    {
                        return nth_matches(inner, ctx.type_child_index + 1);
                    }
                    if let Some(inner) = pc
                        .strip_prefix("nth-last-of-type(")
                        .and_then(|s| s.strip_suffix(')'))
                    {
                        let from_end = ctx.type_sibling_count - ctx.type_child_index;
                        return nth_matches(inner, from_end);
                    }
                    // Shadow DOM pseudo-classes: never match in non-shadow context
                    // Language and directionality come from HTML semantics, not CSS `direction`.
                    if let Some(want) = pc.strip_prefix("lang(").and_then(|s| s.strip_suffix(')')) {
                        let found = attrs.get("lang").or_else(|| {
                            ancestors
                                .iter()
                                .rev()
                                .find_map(|a| a.attributes.get("lang"))
                        });
                        return super::language::matches(found.map(String::as_str), want);
                    }
                    if let Some(want) = pc.strip_prefix("dir(").and_then(|s| s.strip_suffix(')')) {
                        let want = want.trim();
                        if !want.eq_ignore_ascii_case("ltr") && !want.eq_ignore_ascii_case("rtl") {
                            return false;
                        }
                        let resolve = |dir: &str, node: Option<&crate::types::WebCore>| {
                            if dir.eq_ignore_ascii_case("rtl") {
                                Some(crate::types::Direction::RTL)
                            } else if dir.eq_ignore_ascii_case("ltr") {
                                Some(crate::types::Direction::LTR)
                            } else if dir.eq_ignore_ascii_case("auto") {
                                Some(
                                    node.map(|node| ctx.tree_view.auto_direction(node))
                                        .unwrap_or(crate::types::Direction::LTR),
                                )
                            } else {
                                None
                            }
                        };
                        let direction = attrs
                            .get("dir")
                            .and_then(|dir| resolve(dir, ctx.html_box))
                            .or_else(|| {
                                (tag == "bdi").then(|| {
                                    ctx.html_box.map(|node| ctx.tree_view.auto_direction(node))
                                        .unwrap_or(crate::types::Direction::LTR)
                                })
                            })
                            .or_else(|| {
                                default_ltr_telephone(tag, attrs)
                                    .then_some(crate::types::Direction::LTR)
                            })
                            .or_else(|| {
                                ancestors.iter().enumerate().rev().find_map(|(i, ancestor)| {
                                    ancestor.attributes.get("dir").and_then(|dir| {
                                        if dir.eq_ignore_ascii_case("auto") {
                                            Some(ancestor.auto_direction.unwrap_or_else(|| {
                                                ctx.ancestor_nodes
                                                    .get(i)
                                                    .map(|node| ctx.tree_view.auto_direction(node))
                                                    .unwrap_or(crate::types::Direction::LTR)
                                            }))
                                        } else {
                                            resolve(dir, ctx.ancestor_nodes.get(i).copied())
                                        }
                                    })
                                    .or_else(|| (ancestor.tag == "bdi").then_some(
                                        ancestor.auto_direction.unwrap_or(crate::types::Direction::LTR)
                                    ))
                                })
                            })
                            .unwrap_or(crate::types::Direction::LTR);
                        return match direction {
                            crate::types::Direction::LTR => want.eq_ignore_ascii_case("ltr"),
                            crate::types::Direction::RTL => want.eq_ignore_ascii_case("rtl"),
                        };
                    }
                    if pc == "host" {
                        return ctx.html_box.is_none();
                    }
                    if let Some(arg) = pc.strip_prefix("host(").and_then(|s| s.strip_suffix(')')) {
                        if ctx.html_box.is_some() {
                            return false;
                        }
                        let parsed = parse_selector(arg.trim());
                        if parsed.parts.is_empty() {
                            return false;
                        }
                        return matches_selector_in_context(&parsed.parts, tag, attrs, child_index, sibling_count, ancestors, ctx);
                    }
                    if let Some(arg) = pc
                        .strip_prefix("host-context(")
                        .and_then(|s| s.strip_suffix(')'))
                    {
                        if ctx.html_box.is_some() {
                            return false;
                        }
                        let parsed = parse_selector(arg.trim());
                        if parsed.parts.is_empty() {
                            return false;
                        }
                        if matches_selector_in_context(&parsed.parts, tag, attrs, child_index, sibling_count, ancestors, ctx) {
                            return true;
                        }
                        return ancestors.iter().enumerate().any(|(i, anc)| {
                            let anc_ctx = ctx.with_base(MatchContext {
                                focused_box: ctx.focused_box,
                                keyboard_focus: ctx.keyboard_focus,
                                type_child_index: anc.type_child_index,
                                type_sibling_count: anc.type_sibling_count,
                                html_box: None,
                                ancestor_nodes: &ctx.ancestor_nodes
                                    [..i.min(ctx.ancestor_nodes.len())],
                                hover_chain: ctx.hover_chain,
                                focus_within_chain: ctx.focus_within_chain,
                                active_chain: ctx.active_chain,
                                element_id: anc.node_id,
                                scope_root_id: ctx.scope_root_id,
                                anonymous_scope_anchor: ctx.anonymous_scope_anchor,
                                target_id: ctx.target_id,
                                document_url: ctx.document_url,
                                prev_siblings: &[],
                                siblings: &[],
                                next_siblings: &[],
                                next_sibling_nodes: &[],
                            });
                            matches_selector_in_context(&parsed.parts, &anc.tag, &anc.attributes, anc.child_index, anc.sibling_count, &ancestors[..i], &anc_ctx)
                        });
                    }
                    if pc == "target" {
                        return ctx.target_id != 0 && ctx.element_id == ctx.target_id;
                    }
                    if pc == "target-within" {
                        return ctx.target_id != 0
                            && (ctx.element_id == ctx.target_id
                                || ctx
                                    .html_box
                                    .is_some_and(|b| contains_node_id(b, ctx.target_id, ctx.tree_view)));
                    }
                    if pc == "local-link" {
                        return is_local_link(tag, attrs, ctx.document_url);
                    }

                    // Everything left is a pseudo-class this engine recognises
                    // but has no state for — for example `:fullscreen`. It does
                    // not match.
                    //
                    // This used to `return true` "for forward compat", which
                    // meant `:target` matched EVERY element and any typo styled
                    // the whole document. Selectors are validated at parse time
                    // now (`is_known_pseudo_class`), so an unrecognised name has
                    // already taken its rule down before reaching the matcher
                    // and there is nothing left here to be lenient about.
                    false
                }
            }
        }
        SelectorPart::PseudoElement(_) => false, // pseudo-elements never match real elements
        SelectorPart::Combinator(_) => true,
    }
}

/// The elements `:enabled` / `:disabled` are defined over (HTML §4.16.3):
/// form controls, plus `<fieldset>`, `<optgroup>` and `<option>`.
fn is_form_control(tag: &str) -> bool {
    matches!(
        tag,
        "input" | "button" | "select" | "textarea" | "fieldset" | "optgroup" | "option"
    )
}

fn is_media_element_tag(tag: &str) -> bool {
    matches!(tag, "audio" | "video")
}

/// Is this element disabled, counting a disabled `<fieldset>` ancestor?
///
/// HTML §4.10.19.6: a control inside a disabled `<fieldset>` is itself
/// disabled, unless it sits in that fieldset's FIRST `<legend>`. The legend
/// exemption needs to know which legend is first among its siblings, which the
/// ancestor chain does record — `child_index` on the legend's own entry.
fn is_actually_disabled(
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    ancestors: &[AncestorInfo],
) -> bool {
    if !is_form_control(tag) {
        return false;
    }
    if attrs.contains_key("disabled") {
        return true;
    }
    // Walk from the element outwards. A `<legend>` seen on the way up shields
    // the element from the fieldset that legend belongs to — but only if it is
    // that fieldset's first legend, and only for the fieldset immediately
    // outside it.
    let mut shielded_by_legend = false;
    for anc in ancestors.iter().rev() {
        if anc.tag == "legend" {
            // The FIRST `<legend>` child, not the first child: in
            // `<fieldset disabled><p>x</p><legend><input></legend>` the legend
            // is child 1 and still shields. `type_child_index` counts among
            // same-tag siblings, which is exactly that question.
            shielded_by_legend = anc.type_child_index == 0;
            continue;
        }
        if anc.tag == "fieldset" && anc.attributes.contains_key("disabled") && !shielded_by_legend {
            return true;
        }
        shielded_by_legend = false;
    }
    false
}

/// Can this element be `required`? Only the controls that take the attribute —
/// `:optional` is "requirable but not required", so a `<div>` is neither.
fn is_requirable(tag: &str, attrs: &crate::dom::attrs::AttrMap) -> bool {
    match tag {
        "select" | "textarea" => true,
        "input" => !matches!(
            attrs.get("type").map(|s| s.to_ascii_lowercase()).as_deref(),
            Some("hidden")
                | Some("range")
                | Some("color")
                | Some("submit")
                | Some("image")
                | Some("reset")
                | Some("button")
        ),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct SelectorValidity {
    valid: bool,
    range_applicable: bool,
    range_underflow: bool,
    range_overflow: bool,
}

fn selector_validity(
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    html_box: Option<&crate::types::WebCore>,
    ancestors: &[AncestorInfo],
    view: SelectorTreeView,
) -> Option<SelectorValidity> {
    if !is_form_control(tag) || is_actually_disabled(tag, attrs, ancestors) {
        return None;
    }
    let input_type = if tag == "input" {
        attrs
            .get("type")
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "text".to_string())
    } else {
        String::new()
    };
    if matches!(
        input_type.as_str(),
        "hidden" | "button" | "submit" | "reset" | "image" | "color"
    ) {
        return None;
    }
    if attrs.contains_key("readonly") && crate::html::temporal::step_domain(&input_type).is_some() {
        return None;
    }

    let value = html_box
        .map(|node| view.box_value(node))
        .or_else(|| attrs.get("value").map(|value| std::borrow::Cow::Borrowed(value.as_str())))
        .unwrap_or_default();
    let mut out = SelectorValidity {
        valid: true,
        ..SelectorValidity::default()
    };
    if let Some(state) = crate::html::temporal::constraints(
        &input_type,
        &value,
        attrs.get("min").map(String::as_str),
        attrs.get("max").map(String::as_str),
        attrs.get("step").map(String::as_str),
        attrs.get("value").map(String::as_str),
    ) {
        out.range_applicable = state.range_applicable;
        out.range_underflow = state.underflow;
        out.range_overflow = state.overflow;
        out.valid = !state.underflow && !state.overflow && !state.step_mismatch;
    }
    if attrs.contains_key("required") {
        let missing = match input_type.as_str() {
            "checkbox" | "radio" => !html_box.map(|b| b.checkedness).unwrap_or(false),
            _ => value.is_empty(),
        };
        if missing {
            out.valid = false;
        }
    }
    if value.is_empty() {
        return Some(out);
    }
    if matches!(input_type.as_str(), "number" | "range") {
        out.range_applicable = true;
        match crate::html::forms::parse_floating_point(&value) {
            Some(n) => {
                if let Some(min) = attrs
                    .get("min")
                    .and_then(|s| crate::html::forms::parse_floating_point(s))
                {
                    out.range_underflow = n < min;
                }
                if let Some(max) = attrs
                    .get("max")
                    .and_then(|s| crate::html::forms::parse_floating_point(s))
                {
                    out.range_overflow = n > max;
                }
                if out.range_underflow || out.range_overflow {
                    out.valid = false;
                }
            }
            None => out.valid = false,
        }
    }
    Some(out)
}

fn selector_has_user_input(node: &crate::types::WebCore) -> bool {
    node.dirty_value || node.dirty_checked || node.dirty_selectedness
}

fn selector_box_value(b: &crate::types::WebCore) -> std::borrow::Cow<'_, str> {
    if let Some(value) = &b.value_state {
        return std::borrow::Cow::Borrowed(value);
    }
    if b.tag == "textarea" {
        return std::borrow::Cow::Owned(b
            .children
            .iter()
            .filter(|c| c.tag == "#text")
            .map(|c| c.text.as_str())
            .collect::<String>());
    }
    b.attributes.get("value").map(|value| std::borrow::Cow::Borrowed(value.as_str())).unwrap_or_default()
}

/// Returns true for text-entry controls — these always show :focus-visible even
/// when focused by mouse, because the cursor position needs to be visible.
fn is_text_entry(b: &crate::types::WebCore) -> bool {
    match b.tag.as_str() {
        "textarea" => true,
        "input" => !matches!(
            b.attributes.get("type").map(|s| s.as_str()),
            Some(
                "button" | "submit" | "reset" | "checkbox" | "radio" | "range" | "color" | "hidden"
            )
        ),
        _ => b
            .attributes
            .get("contenteditable")
            .map(|v| v == "true" || v.is_empty())
            .unwrap_or(false),
    }
}

fn is_read_write(tag: &str, attrs: &crate::dom::attrs::AttrMap, ancestors: &[AncestorInfo]) -> bool {
    if matches!(tag, "input" | "textarea") {
        return (tag == "textarea" || crate::html::forms::input_readonly_applies(
            attrs.get("type").map(String::as_str).unwrap_or("")))
            && !attrs.contains_key("readonly") && !is_actually_disabled(tag, attrs, ancestors);
    }
    crate::html::forms::content_editable_override(attrs).or_else(|| ancestors.iter().rev()
        .find_map(|ancestor| crate::html::forms::content_editable_override(&ancestor.attributes)))
        .unwrap_or(false)
}

/// Check if `b` or any of its descendants is the focused element.
fn is_or_contains_focused(b: &crate::types::WebCore, focused: u32, view: SelectorTreeView) -> bool {
    if view == SelectorTreeView::Raw {
        return b.children.iter().any(|child|
            child.node_id != 0 && child.node_id == focused
                || is_or_contains_focused(child, focused, view));
    }
    for child in view.child_row(b).iter() {
        if child.node_id != 0 && child.node_id == focused {
            return true;
        }
        if is_or_contains_focused(child, focused, view) {
            return true;
        }
    }
    false
}

fn contains_node_id(b: &crate::types::WebCore, target_id: u32, view: SelectorTreeView) -> bool {
    if view == SelectorTreeView::Raw {
        return b.children.iter().any(|child|
            child.node_id != 0 && child.node_id == target_id
                || contains_node_id(child, target_id, view));
    }
    for child in view.child_row(b).iter() {
        if child.node_id != 0 && child.node_id == target_id {
            return true;
        }
        if contains_node_id(child, target_id, view) {
            return true;
        }
    }
    false
}

fn is_local_link(tag: &str, attrs: &crate::dom::attrs::AttrMap, document_url: &str) -> bool {
    if !matches!(tag, "a" | "area" | "link") {
        return false;
    }
    let Some(href) = attrs.get("href") else {
        return false;
    };
    let Some(base) = crate::dom::url::parse(document_url, None) else {
        return false;
    };
    let Some(link) = crate::dom::url::parse(href, Some(&base)) else {
        return false;
    };
    link.origin() == base.origin() && link.pathname() == base.pathname() && link.query == base.query
}

/// Check if any descendant of `node` matches `sel`.
/// Does anything in `node`'s subtree satisfy the relative selector `sel`?
///
/// ⛔ A `:has()` argument is a RELATIVE selector (Selectors 4 §4.5): a leading
/// combinator relates to the ANCHOR — the element `:has()` is written on — not
/// to some ancestor of it. `:has(> em)` asks for a DIRECT CHILD that is an
/// `<em>`, and this matched the argument against every descendant with an
/// empty ancestor list, so the leading `>` had nothing to relate to and the
/// whole selector never matched.
fn has_descendant_matching(
    node: &crate::types::WebCore,
    sel: &CssSelector,
    child_index: usize,
    sibling_count: usize,
    parent_ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    // Match the terminal compound at every descendant, but anchor the first
    // relation to this node. Restricting candidates to immediate children
    // incorrectly rejects :has(> A > B) because B is not an immediate child.
    let mut parts = vec![SelectorPart::PseudoClass("scope".into())];
    if !matches!(sel.parts.first(), Some(SelectorPart::Combinator(_))) {
        parts.push(SelectorPart::Combinator(Combinator::Descendant));
    }
    parts.extend(sel.parts.iter().cloned());
    let mut ancestors = parent_ancestors.to_vec();
    let siblings = std::sync::Arc::new(ctx.siblings.to_vec());
    ancestors.push(AncestorInfo {
        tag: node.tag.clone(),
        attributes: std::sync::Arc::new(node.attributes.clone()),
        auto_direction: auto_direction_in_view(node, ctx.tree_view),
        child_index,
        sibling_count,
        type_child_index: ctx.type_child_index,
        type_sibling_count: ctx.type_sibling_count,
        node_id: node.node_id,
        prev_siblings: ancestor_sibling_fallback(&siblings, child_index, ctx.prev_siblings),
        siblings: siblings.clone(),
    });
    let mut ancestor_nodes = ctx.ancestor_nodes.to_vec();
    ancestor_nodes.push(node);
    let anonymous_anchor = AnonymousScopeAnchor { node, siblings: &siblings, index: child_index };
    let anchored = ctx.with_base(MatchContext {
        scope_root_id: node.node_id,
        anonymous_scope_anchor: (node.node_id == 0).then_some(&anonymous_anchor),
        ancestor_nodes: &ancestor_nodes,
        ..ctx.base
    });
    matches_children_or_descendant(node, &parts, &mut ancestors, &anchored)
}

fn matches_children_or_descendant(
    parent: &crate::types::WebCore,
    parts: &[SelectorPart],
    ancestors: &mut Vec<AncestorInfo>,
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    let children = ctx.tree_view.element_children(parent);
    let siblings = if super::stylesheet::parts_are_sibling_sensitive(parts) {
        std::sync::Arc::new(children.iter().copied().map(SiblingInfo::from_node).collect::<Vec<_>>())
    } else {
        Default::default()
    };
    let mut totals = std::collections::HashMap::new();
    if parts_need_type_position(parts) {
        for child in &children {
            *totals.entry(child.tag.as_str()).or_insert(0usize) += 1;
        }
    }
    let mut running = std::collections::HashMap::new();
    for (index, child) in children.iter().copied().enumerate() {
        let type_index = running.entry(child.tag.as_str()).or_insert(0usize);
        let child_ctx = ctx.with_base(MatchContext {
            type_child_index: *type_index,
            type_sibling_count: totals.get(child.tag.as_str()).copied().unwrap_or(1),
            html_box: Some(child),
            element_id: child.node_id,
            prev_siblings: siblings.get(..index).unwrap_or(&[]),
            siblings: &siblings,
            next_siblings: siblings.get(index + 1..).unwrap_or(&[]),
            next_sibling_nodes: &children[index + 1..],
            ..ctx.base
        });
        *type_index += 1;
        if matches_element_at_position(child, parts, ancestors, &child_ctx, index, children.len(), &siblings) {
            return true;
        }
    }
    false
}

fn matches_element_at_position(
    elem: &crate::types::WebCore,
    parts: &[SelectorPart],
    ancestors: &mut Vec<AncestorInfo>,
    ctx: &SelectorMatchContext<'_>,
    index: usize,
    count: usize,
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
) -> bool {
    if matches_selector_in_context(
        parts,
        &elem.tag,
        &elem.attributes,
        index,
        count,
        ancestors,
        ctx,
    ) {
        return true;
    }
    ancestors.push(AncestorInfo {
        tag: elem.tag.clone(),
        attributes: std::sync::Arc::new(elem.attributes.clone()),
        auto_direction: auto_direction_in_view(elem, ctx.tree_view),
        child_index: index,
        sibling_count: count,
        type_child_index: ctx.type_child_index,
        type_sibling_count: ctx.type_sibling_count,
        node_id: elem.node_id,
        siblings: siblings.clone(),
        prev_siblings: std::sync::Arc::new(Vec::new()),
    });
    let mut ancestor_nodes = ctx.ancestor_nodes.to_vec();
    ancestor_nodes.push(elem);
    let descendant_ctx = ctx.with_base(MatchContext { ancestor_nodes: &ancestor_nodes, ..ctx.base });
    let matched = matches_children_or_descendant(elem, parts, ancestors, &descendant_ctx);
    ancestors.pop();
    matched
}

fn has_relative_matching(
    node: &crate::types::WebCore,
    sel: &CssSelector,
    child_index: usize,
    sibling_count: usize,
    parent_ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    if !HAS_MATCH_CACHE.with(|cache| cache.borrow().is_some()) {
        return has_relative_matching_uncached(node, sel, child_index, sibling_count, parent_ancestors, ctx);
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    sel.parts.hash(&mut hash);
    let key = HasMatchKey::new(node, hash.finish(), child_index, sibling_count, ctx);
    let cached = HAS_MATCH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let cache = cache.as_mut().unwrap();
        let result = cache.results.get(&key).and_then(|bucket| bucket.iter()
            .find(|(parts, _)| parts.as_slice() == sel.parts.as_slice()).map(|(_, result)| *result));
        #[cfg(test)]
        if result.is_some() { cache.hits += 1; }
        result
    });
    if let Some(result) = cached { return result; }
    // Release the RefCell borrow before matching: relative selectors may
    // themselves contain relational filters. Hash collisions compare parts.
    let result = has_relative_matching_uncached(node, sel, child_index, sibling_count, parent_ancestors, ctx);
    HAS_MATCH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let cache = cache.as_mut().unwrap();
        if cache.entries >= HAS_CACHE_MAX_ENTRIES { return; }
        let bytes = selector_parts_storage(&sel.parts);
        if bytes > HAS_CACHE_MAX_BYTES.saturating_sub(cache.bytes) { return; }
        cache.results.entry(key).or_default().push((sel.parts.to_vec(), result));
        cache.entries += 1;
        cache.bytes += bytes;
    });
    result
}

fn has_relative_matching_uncached(
    node: &crate::types::WebCore,
    sel: &CssSelector,
    child_index: usize,
    sibling_count: usize,
    parent_ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_>,
) -> bool {
    if let Some(SelectorPart::Combinator(c)) = sel.parts.first() {
        match c {
            Combinator::AdjacentSibling | Combinator::GeneralSibling => {
                let mut parts = vec![SelectorPart::PseudoClass("scope".into())];
                parts.extend(sel.parts.iter().cloned());
                // Keep the anchor relation: a terminal compound may be on a
                // later sibling or its descendant, but cannot start elsewhere.
                let siblings = if ctx.siblings.is_empty() {
                    let mut row = ctx.prev_siblings.to_vec();
                    row.push(SiblingInfo::from_node(node));
                    row.extend(ctx.next_sibling_nodes.iter().filter(|s| s.is_element())
                        .map(|s| SiblingInfo::from_node(s)));
                    std::sync::Arc::new(row)
                } else {
                    std::sync::Arc::new(ctx.siblings.to_vec())
                };
                let mut ancestors = parent_ancestors.to_vec();
                let anchor_index = if ctx.siblings.is_empty() { ctx.prev_siblings.len() } else { child_index };
                let needs_type = parts_need_type_position(&parts);
                let type_positions = needs_type.then(|| {
                    let mut totals = std::collections::HashMap::new();
                    for sibling in siblings.iter() {
                        *totals.entry(sibling.tag.as_str()).or_insert(0usize) += 1;
                    }
                    let mut running = std::collections::HashMap::new();
                    siblings.iter().map(|sibling| {
                        let position = running.entry(sibling.tag.as_str()).or_insert(0usize);
                        let result = (*position, totals[sibling.tag.as_str()]);
                        *position += 1;
                        result
                    }).collect::<Vec<_>>()
                });
                let anonymous_anchor = AnonymousScopeAnchor { node, siblings: &siblings, index: anchor_index };
                let mut next_index = anchor_index + 1;
                for (offset, sibling) in ctx.next_sibling_nodes.iter().copied().enumerate() {
                    if !sibling.is_element() { continue; }
                    // Both views retain logical sibling order; positions do
                    // not require DOM IDs or a freshly allocated lookup map.
                    let index = next_index;
                    next_index += 1;
                    if index >= siblings.len() { break; }
                    let sibling_ctx = ctx.with_base(MatchContext {
                        type_child_index: type_positions.as_ref().map_or(0, |positions| positions[index].0),
                        type_sibling_count: type_positions.as_ref().map_or(1, |positions| positions[index].1),
                        html_box: Some(sibling),
                        element_id: sibling.node_id,
                        scope_root_id: node.node_id,
                        anonymous_scope_anchor: (node.node_id == 0).then_some(&anonymous_anchor),
                        prev_siblings: &siblings[..index],
                        siblings: &siblings,
                        next_siblings: &siblings[index + 1..],
                        next_sibling_nodes: &ctx.next_sibling_nodes[offset + 1..],
                        ..ctx.base
                    });
                    if matches_element_at_position(sibling, &parts, &mut ancestors, &sibling_ctx,
                        index, siblings.len(), &siblings) { return true; }
                }
                return false;
            }
            Combinator::Child => {
                return has_descendant_matching(node, sel, child_index, sibling_count, parent_ancestors, ctx);
            }
            Combinator::Column => return false,
            Combinator::Descendant => {
                return has_descendant_matching(node, sel, child_index, sibling_count, parent_ancestors, ctx);
            }
        }
    }
    has_descendant_matching(node, sel, child_index, sibling_count, parent_ancestors, ctx)
}

/// Evaluate CSS An+B formula against a 1-based position.
pub(crate) fn nth_matches(expr: &str, pos: usize) -> bool {
    let Some((a, b)) = super::syntax::an_plus_b(expr) else {
        return false;
    };
    nth_position_matches(a, b, pos)
}

pub(crate) fn nth_position_matches(a: i64, b: i64, pos: usize) -> bool {
    if pos == 0 { return false; }
    let diff = pos as i128 - i128::from(b);
    let a = i128::from(a);
    if a == 0 {
        diff == 0
    } else {
        diff % a == 0 && diff / a >= 0
    }
}

pub(crate) fn nth_arguments_valid(name: &str, args: &str, strict_support: bool) -> bool {
    if let Some((nth, selectors)) = split_nth_of(args) {
        matches!(name, "nth-child" | "nth-last-child")
            && super::syntax::an_plus_b(nth).is_some()
            && if strict_support {
                crate::css::parser::parse_selector_for_support(selectors).valid
            } else {
                crate::css::parser::parse_selector(selectors).valid
            }
    } else {
        super::syntax::an_plus_b(args).is_some()
    }
}

/// Split `"2 of .pick"` into `("2", ".pick")`. `None` when there is no `of`.
///
/// Match a decoded top-level keyword; the caller validates both borrowed sides.
/// Nested blocks and strings cannot supply the separator.
pub(crate) fn split_nth_of(inner: &str) -> Option<(&str, &str)> {
    let mut at = None;
    super::syntax::visit_top_level_idents(inner, |start, end, name| {
        if at.is_none() && name.eq_ignore_ascii_case("of") {
            at = Some((start, end));
        }
    })?;
    let (start, end) = at?;
    let nth = inner[..start].trim();
    let sel = inner[end..].trim();
    if nth.is_empty() || sel.is_empty() {
        return None;
    }
    Some((nth, sel))
}

#[cfg(test)]
mod nth_static_functional_tests {
    use super::*;

    #[test]
    fn raw_filtered_nth_uses_full_compiled_sibling_context() {
        let doc = crate::parse_html("<section id=row class=row><span id=first data-pick></span><input id=second type=checkbox checked data-pick><span id=third data-pick><b></b></span></section>");
        let parent = crate::dom::query_selector(&doc.root, "#row").unwrap();
        let mut nodes = Vec::new();
        crate::dom::query::logical_element_children(parent, &mut nodes);
        let siblings = nodes.iter().map(|node| SiblingInfo::from_node(node)).collect::<Vec<_>>();
        let infos = [crate::css::cascade::projected_ancestor_info(parent)];
        let ancestors = [parent];
        let state = std::collections::HashSet::new();
        for (source, expected) in [
            ("nth-child(2 of [data-pick])", "second"),
            ("nth-last-child(2 of [data-pick])", "second"),
            ("nth-child(1 of :checked)", "second"),
            ("nth-last-child(2 of :empty)", "first"),
            ("nth-last-child(1 of :has(> b))", "third"),
            ("nth-child(1 of :has(+ input))", "first"),
            ("nth-last-child(1 of .row > span)", "third"),
        ] {
            let compiled = parse_selector(&format!(":{source}"));
            assert!(compiled.valid, "{source}");
            for (index, node) in nodes.iter().enumerate() {
                let ctx = MatchContext {
                    focused_box: 0, keyboard_focus: false,
                    type_child_index: nodes[..index].iter().filter(|other| other.tag == node.tag).count(),
                    type_sibling_count: nodes.iter().filter(|other| other.tag == node.tag).count(),
                    html_box: Some(node), ancestor_nodes: &ancestors,
                    hover_chain: &state, focus_within_chain: &state, active_chain: &state,
                    element_id: node.node_id, scope_root_id: 0, anonymous_scope_anchor: None,
                    target_id: 0, document_url: "", prev_siblings: &siblings[..index],
                    next_siblings: &siblings[index + 1..], siblings: &siblings,
                    next_sibling_nodes: &nodes[index + 1..],
                };
                let matches = |part| matches_part_with_context(part, &node.tag, &node.attributes,
                    index, nodes.len(), &infos, &ctx);
                let wanted = node.attributes.get("id").is_some_and(|id| id == expected);
                assert_eq!(matches(&compiled.parts[0]), wanted, "compiled {source} at {index}");
                assert_eq!(matches(&SelectorPart::PseudoClass(source.into())), wanted,
                    "raw {source} at {index}");
            }
        }
    }

    #[test]
    fn streamed_filtered_nth_positions_update_as_siblings_arrive() {
        let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>span{display:inline-block;width:40px;height:24px;background:red}span:nth-last-child(1 of :empty){background:green}</style><section><span id=first></span><div>Block</div>"#);
        frame.update_frame();
        let first = frame.doc.get_element_by_id("first").unwrap();
        assert_eq!(frame.doc.query_selector_all("span:nth-last-child(1 of :empty)"), vec![first]);
        assert_eq!(frame.doc.get_box_by_id(first).unwrap().style.background_color,
            crate::types::Color::rgb(0, 128, 0));
        frame.feed_html_chunk(b"<span id=last></span></section>");
        frame.update_frame();
        let last = frame.doc.get_element_by_id("last").unwrap();
        assert_eq!(frame.doc.query_selector_all("span:nth-last-child(1 of :empty)"), vec![last]);
        assert_eq!(frame.doc.get_box_by_id(first).unwrap().style.background_color,
            crate::types::Color::rgb(255, 0, 0));
        assert_eq!(frame.doc.get_box_by_id(last).unwrap().style.background_color,
            crate::types::Color::rgb(0, 128, 0));
    }

    #[test]
    fn nth_of_static_is_where_compounds_match_flat_siblings() {
        let doc = crate::parse_html("<section class=row><span class=pick id=first></span><input id=second><p id=excluded></p><label id=third></label></section>");
        let third = doc.get_element_by_id("third").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        for selector in ["label:nth-child(3 of :is(span.pick,input,label))",
            "label:nth-child(3 of :where(:is(span.pick,input),label))",
            "label:nth-last-child(1 of :is(span.pick,input,label))",
            "label:nth-last-child(1 of :where(:is(span.pick,input),label))"] {
            assert_eq!(doc.query_selector_all(selector), vec![third], "{selector}");
        }
        assert_eq!(doc.query_selector_all("input:nth-last-child(2 of :is(span.pick,input,label))"),
            vec![second]);
        assert!(doc.query_selector_all("label:nth-child(4 of :is(span.pick,input,label))").is_empty());
    }
}

#[cfg(test)]
mod mutability_selector_tests {
    use super::*;

    #[test]
    fn mutability_cascade_reacts_to_ancestor_editability_changes() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .sample:read-only{color:red}.sample:read-write{color:blue}
            </style><div id=host contenteditable=true><span id=child class=sample>Child</span></div>
            <span id=outside class=sample>Outside</span>"#), 400.0, 300.0);
        frame.update_frame();
        let host = frame.doc.get_element_by_id("host").unwrap();
        let child = frame.doc.get_element_by_id("child").unwrap();
        let outside = frame.doc.get_element_by_id("outside").unwrap();
        assert_eq!(frame.doc.find_webcore(child).unwrap().style.color, Color::rgb(0,0,255));
        assert_eq!(frame.doc.find_webcore(outside).unwrap().style.color, Color::rgb(255,0,0));
        frame.doc.set_attribute(host, "contenteditable", "false");
        frame.update_frame();
        assert_eq!(frame.doc.find_webcore(child).unwrap().style.color, Color::rgb(255,0,0));
    }

    #[test]
    fn mutability_selectors_follow_control_state_and_editing_ancestry() {
        let doc = crate::parse_html(r#"<input id=text><input id=readonly readonly>
            <input id=disabled disabled><input id=unknown type=unknown><input id=upper type=NUMBER>
            <input id=checkbox type=checkbox><input id=range type=range><button id=button>Button</button>
            <select id=select><option>Choice</option></select><textarea id=area></textarea>
            <fieldset disabled><legend><input id=legend></legend><input id=fieldset></fieldset>
            <div id=host contenteditable=plaintext-only><span id=child>Text</span>
            <div id=invalid contenteditable=invalid>Inherited</div>
            <div id=barrier contenteditable=false><span id=blocked>Read only</span>
            <span id=override contenteditable=TRUE>Editable</span></div>
            <input id=edit-disabled disabled contenteditable=true></div>"#);
        let expected = ["text", "unknown", "upper", "area", "legend", "host", "child", "invalid", "override"];
        for id in expected.into_iter().chain(["readonly", "disabled", "checkbox", "range", "button",
            "select", "fieldset", "barrier", "blocked", "edit-disabled"]) {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.query_selector_all(":read-write").contains(&node), expected.contains(&id), "{id}");
            assert_eq!(doc.query_selector_all(":read-only").contains(&node), !expected.contains(&id), "{id}");
        }
    }

    #[test]
    fn mutability_selector_updates_after_type_and_ancestor_attribute_changes() {
        let mut doc = crate::parse_html("<div id=host><span id=child>Child</span></div><input id=input type=checkbox>");
        let host = doc.get_element_by_id("host").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let input = doc.get_element_by_id("input").unwrap();
        assert!(!doc.query_selector_all(":read-write").contains(&child));
        doc.set_attribute(host, "contenteditable", "true");
        assert!(doc.query_selector_all(":read-write").contains(&child));
        assert!(crate::dom::is_in_contenteditable_by_id(&doc.root, child));
        doc.set_attribute(host, "contenteditable", "false");
        assert!(!doc.query_selector_all(":read-write").contains(&child));
        doc.set_attribute(input, "type", "email");
        assert!(doc.query_selector_all(":read-write").contains(&input));
        doc.set_attribute(input, "type", " checkbox ");
        assert_eq!(doc.input_type(input), "text");
        assert!(doc.query_selector_all(":read-write").contains(&input));
        doc.set_attribute(input, "readonly", "");
        assert!(doc.query_selector_all(":read-only").contains(&input));
    }
}
