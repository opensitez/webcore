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
use super::view_transition::{INACTIVE_SELECTOR_STATE, ViewTransitionSelectorState};

const HAS_CACHE_MAX_ENTRIES: usize = 4096;
const HAS_CACHE_MAX_BYTES: usize = 512 * 1024;

#[derive(Default)]
struct HasMatchCache {
    results: HashMap<HasMatchKey, Vec<(Vec<SelectorPart>, bool)>, crate::layout::fast_hash::FastBuildHasher>,
    entries: usize,
    bytes: usize,
    #[cfg(test)]
    hits: usize,
}

#[derive(Clone, Hash, PartialEq, Eq)]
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
    fn new(node: &WebCore, selector: u64, index: usize, count: usize, ctx: &SelectorMatchContext<'_, '_>) -> Self {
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

impl HasMatchCache {
    fn get(&self, key: &HasMatchKey, parts: &[SelectorPart]) -> Option<bool> {
        self.results.get(key).and_then(|bucket| bucket.iter()
            .find(|(cached, _)| cached.as_slice() == parts).map(|(_, result)| *result))
    }

    fn insert(&mut self, key: HasMatchKey, parts: &[SelectorPart], result: bool) {
        self.insert_within(key, parts, result, 1);
    }

    /// `insert` for one of `shares` caches that split the limits evenly.
    fn insert_within(&mut self, key: HasMatchKey, parts: &[SelectorPart], result: bool, shares: usize) {
        if self.entries >= HAS_CACHE_MAX_ENTRIES / shares { return; }
        let bytes = selector_parts_storage(parts);
        if bytes > (HAS_CACHE_MAX_BYTES / shares).saturating_sub(self.bytes) { return; }
        self.results.entry(key).or_default().push((parts.to_vec(), result));
        self.entries += 1;
        self.bytes += bytes;
    }
}

/// `:has()` results shared by every batch and thread of one matching pass.
/// Its keys are node addresses, valid only while the pass holds the tree
/// immutable: the pass owns it, and batches see it only while they run.
///
/// Split into shards by key so matching threads rarely wait on each other;
/// the shards share the single cache's limits evenly.
#[derive(Default)]
pub(crate) struct SharedHasMatchCache([std::sync::Mutex<HasMatchCache>; HAS_CACHE_SHARDS]);

const HAS_CACHE_SHARDS: usize = 16;

impl SharedHasMatchCache {
    fn shard(&self, key: &HasMatchKey) -> &std::sync::Mutex<HasMatchCache> {
        &self.0[(key.selector ^ (key.anchor as u64).rotate_left(29)) as usize % HAS_CACHE_SHARDS]
    }
}

thread_local! {
    static HAS_MATCH_CACHE: RefCell<Option<HasMatchCache>> = const { RefCell::new(None) };
    static SHARED_HAS_MATCH_CACHE: RefCell<Option<std::sync::Arc<SharedHasMatchCache>>> =
        const { RefCell::new(None) };
    #[cfg(test)]
    static MANDATORY_ANCESTOR_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(test)]
    static HAS_CHILD_FORCE_DESCENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(test)]
    static HAS_SEARCH_SUBJECTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `url` is the document's own URL, or that URL without its fragment (the
/// document was loaded from it).
pub(crate) fn is_document_url(url: &str, document_url: &str) -> bool {
    url == document_url || document_url.split_once('#').is_some_and(|(base, _)| url == base)
}

/// Selectors 4 :any-link; :visited never matches anything else.
/// Visitedness itself is paint-time knowledge
/// (`display_list_builder::is_visited_link`); matching never consults it.
/// An SVG `<a>` is a link through `href` or, without it, the deprecated
/// `xlink:href` (SVG 2 §16.2; WPT svg/linking `href-a-element-attr-change`).
/// No namespace is known here, so an HTML `<a xlink:href>` counts too.
pub(crate) fn is_link(tag: &str, attrs: &crate::dom::attrs::AttrMap) -> bool {
    (attrs.contains_key("href") && matches!(tag, "a" | "area" | "link"))
        || (tag == "a" && attrs.contains_key("xlink:href"))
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

#[cfg(test)]
pub(crate) fn take_has_search_subjects() -> usize {
    HAS_SEARCH_SUBJECTS.replace(0)
}

/// A batch scope that also reads and fills its pass's shared results.
pub(crate) fn with_shared_has_match_cache<R>(enabled: bool,
    shared: &std::sync::Arc<SharedHasMatchCache>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<std::sync::Arc<SharedHasMatchCache>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SHARED_HAS_MATCH_CACHE.with(|cache| *cache.borrow_mut() = self.0.take());
        }
    }
    let previous = SHARED_HAS_MATCH_CACHE.with(|cache| cache.replace(enabled.then(|| shared.clone())));
    let _restore = Restore(previous);
    with_has_match_cache_enabled(enabled, f)
}

fn selector_parts_storage(parts: &[SelectorPart]) -> usize {
    let mut bytes = std::mem::size_of_val(parts);
    for part in parts {
        let extra = match part {
            SelectorPart::Tag(s) | SelectorPart::Id(s)
                | SelectorPart::PseudoClass(s) | SelectorPart::PseudoElement(s) => s.len(),
            SelectorPart::Class(s) => s.len(),
            SelectorPart::Namespace(super::selector::NamespaceConstraint::Uri(uri)) => uri.len(),
            SelectorPart::Attribute { namespace, name, value, .. } => name.len()
                .saturating_add(value.len()).saturating_add(match namespace {
                    super::selector::NamespaceConstraint::Uri(uri) => uri.len(), _ => 0,
                }),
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
        let mut hash = crate::layout::fast_hash::FastHasher::default();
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
    bits: [u64; 8], // 512 bits
}

impl AncestorBloom {
    pub fn new() -> Self {
        Self { bits: [0; 8] }
    }

    pub(crate) fn contains_filter(&self, required: &Self) -> bool {
        #[cfg(test)]
        if MANDATORY_ANCESTOR_REFERENCE.with(|flag| flag.get()) { return true; }
        self.bits.iter().zip(required.bits.iter())
            .all(|(available, required)| available & required == *required)
    }

    /// The class and id keys every ancestor chain of a matching subject
    /// holds: those of each compound followed by a child or descendant
    /// combinator. Siblings share their parent, so such a compound is an
    /// ancestor of the subject even across sibling combinators; a compound
    /// followed by a sibling combinator is a sibling, not an ancestor.
    /// Functional alternatives are not mandatory keys, and `||` relates
    /// columns to cells outside the ancestor chain.
    pub(crate) fn required_ancestor_keys(parts: &[SelectorPart]) -> Self {
        let mut required = Self::new();
        if parts.iter().any(|part| matches!(part, SelectorPart::Combinator(Combinator::Column))) {
            return required;
        }
        let mut compound: Vec<&str> = Vec::new();
        for part in parts {
            match part {
                SelectorPart::Class(key) => compound.push(key),
                SelectorPart::Id(key) => compound.push(key),
                SelectorPart::Combinator(Combinator::Child | Combinator::Descendant) => {
                    compound.drain(..).for_each(|key| required.add(key));
                }
                SelectorPart::Combinator(_) => compound.clear(),
                _ => {}
            }
        }
        required
    }

    pub(crate) fn from_ancestors(ancestors: &[AncestorInfo]) -> Self {
        let mut bloom = Self::new();
        for ancestor in ancestors { bloom.add_ancestor(&ancestor.attributes); }
        bloom
    }

    /// Adds the keys one ancestor contributes: its class tokens and its id.
    pub(crate) fn add_ancestor(&mut self, attributes: &crate::dom::attrs::AttrMap) {
        if let Some(classes) = attributes.get("class") {
            for class in classes.split_ascii_whitespace() { self.add(class); }
        }
        if let Some(id) = attributes.get("id") { self.add(id); }
    }

    #[inline]
    fn hash(s: &str) -> (usize, usize) {
        // Both bits from one 64-bit FNV-1a hash, mixed so its halves are independent.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in s.as_bytes() { hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3); }
        hash ^= hash >> 29;
        hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        hash ^= hash >> 32;
        ((hash & 511) as usize, ((hash >> 32) & 511) as usize)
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

    /// The keys both filters require.
    pub(crate) fn intersection(&self, other: &Self) -> Self {
        Self { bits: std::array::from_fn(|word| self.bits[word] & other.bits[word]) }
    }
}

/// One bit per ASCII-folded attribute local name. Folding on both sides keeps
/// it a superset test for HTML's case-insensitive names and XML's exact ones.
fn attribute_name_bit(name: &str) -> u64 {
    let mut hash: u32 = 0x811c9dc5;
    for &byte in name.as_bytes() {
        hash = (hash ^ byte.to_ascii_lowercase() as u32).wrapping_mul(0x01000193);
    }
    1 << (hash % 64)
}

/// Attribute names a selector's subject compound reads directly. An element
/// missing any of them cannot match; `:not()`/`:is()` arguments are not
/// required and are left out.
pub(crate) fn subject_attribute_mask(parts: &[SelectorPart]) -> u64 {
    parts.iter().rev()
        .take_while(|part| !matches!(part, SelectorPart::Combinator(_)))
        .fold(0, |mask, part| mask | match part {
            SelectorPart::Attribute { name, .. } => attribute_name_bit(name),
            SelectorPart::Id(_) => attribute_name_bit("id"),
            SelectorPart::Class(_) => attribute_name_bit("class"),
            _ => 0,
        })
}

/// Element states a subject pseudo-class requires: each bit is a necessary
/// condition of the pseudo-class's own match in `matches_selector_in_context`.
/// `:hover`, `:active` and `:visited` have none: the cascade files their rules
/// into state buckets by matching the selector without the state.
pub(crate) mod subject_state {
    /// `:focus` and `:focus-visible`: the element is the focused box.
    pub(crate) const FOCUSED: u8 = 1;
    /// `:focus-within`: some element has focus.
    pub(crate) const ANY_FOCUS: u8 = 2;
    pub(crate) const ROOT: u8 = 4;
    /// `:visited` without `:hover`/`:active`: only a link gets visited styles.
    pub(crate) const LINK: u8 = 8;
    /// `:modal`, `:popover-open`, `:fullscreen`: the element is in the top layer.
    pub(crate) const TOP_LAYER: u8 = 16;
}

/// Class atoms every match of this selector's subject compound requires.
/// Class atoms the subject compound requires: each `.class`, every token of a
/// case-sensitive `[class="a b"]` (the attribute then splits into exactly those
/// tokens) and the token of `[class~=a]`. A `class` attribute named in a
/// specific namespace is not the one `.class` reads, so it adds nothing.
pub(crate) fn subject_class_atoms(parts: &[SelectorPart]) -> Vec<crate::css::atoms::Atom> {
    use super::selector::{AttrOp, NamespaceConstraint};
    let mut atoms: Vec<_> = parts.iter().rev()
        .take_while(|part| !matches!(part, SelectorPart::Combinator(_)))
        .flat_map(|part| -> Vec<crate::css::atoms::Atom> { match part {
            SelectorPart::Class(class) => vec![class.atom()],
            SelectorPart::Attribute { namespace, name, op, value, case_sensitive }
                if name == "class" && *case_sensitive != Some(false)
                    && !matches!(namespace, NamespaceConstraint::Uri(_)) => match op {
                AttrOp::Eq => value.split_ascii_whitespace().map(crate::css::atoms::intern).collect(),
                AttrOp::Includes if !value.is_empty() && !value.bytes().any(|byte| byte.is_ascii_whitespace()) =>
                    vec![crate::css::atoms::intern(value)],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        } })
        .collect();
    atoms.sort_unstable();
    atoms.dedup();
    atoms
}

/// The `id` and `class` attribute values held anywhere in a tree, shadow
/// trees included. Every compound of a selector matches some element, so a
/// selector whose `[id…]` or `[class…]` test no value passes matches nothing.
pub(crate) struct TreeAttributeValues<'a> {
    id: Vec<&'a str>,
    class: Vec<&'a str>,
}

impl<'a> TreeAttributeValues<'a> {
    /// Whether some selector of the sheet tests `id` or `class` values.
    pub(crate) fn read_by(rules: &[super::rule::CssRule]) -> bool {
        rules.iter().any(|rule| rule.selectors.iter().any(|selector| selector.parts.iter().any(|part|
            matches!(part, SelectorPart::Attribute { name, .. } if Self::values_named(name).is_some()))))
    }

    fn values_named(name: &str) -> Option<bool> {
        if name.eq_ignore_ascii_case("id") { Some(true) }
        else if name.eq_ignore_ascii_case("class") { Some(false) }
        else { None }
    }

    pub(crate) fn collect(root: &'a crate::types::WebCore) -> Self {
        fn walk<'a>(node: &'a crate::types::WebCore, id: &mut HashSet<&'a str>, class: &mut HashSet<&'a str>) {
            for (name, value) in node.attributes.iter() {
                // A namespaced `xml:id` still has the local name `id`.
                match TreeAttributeValues::values_named(name.rsplit(':').next().unwrap_or(name)) {
                    Some(true) => { id.insert(value); }
                    Some(false) => { class.insert(value); }
                    None => {}
                }
            }
            for child in &node.children { walk(child, id, class); }
            if let Some(shadow) = &node.shadow_root {
                for child in &shadow.children { walk(child, id, class); }
            }
        }
        let (mut id, mut class) = (HashSet::new(), HashSet::new());
        walk(root, &mut id, &mut class);
        Self { id: id.into_iter().collect(), class: class.into_iter().collect() }
    }

    /// False only when one of the selector's `id`/`class` value tests holds
    /// on no value in the tree.
    pub(crate) fn admit(&self, parts: &[SelectorPart]) -> bool {
        parts.iter().all(|part| match part {
            SelectorPart::Attribute { name, op, value, case_sensitive, .. } => match Self::values_named(name) {
                Some(id) => (if id { &self.id } else { &self.class }).iter()
                    .any(|actual| attribute_value_matches(actual, op, value, *case_sensitive)),
                None => true,
            },
            _ => true,
        })
    }
}

/// The element's class atoms when they are what `.class` matching reads.
pub(crate) fn element_class_atoms(node: &crate::types::WebCore) -> Option<&[crate::css::atoms::Atom]> {
    (!node.namespaces.has_namespaced_attributes()).then(|| node.attributes.class_atoms())
}

pub(crate) fn subject_state_mask(parts: &[SelectorPart]) -> u8 {
    let subject = || parts.iter().rev().take_while(|part| !matches!(part, SelectorPart::Combinator(_)));
    // A `:hover`/`:active` subject also files its rule in the state buckets
    // whatever its other pseudo-classes say, so `:visited` gates only alone.
    let stateful = subject().any(|part| matches!(part, SelectorPart::PseudoClass(name)
        if matches!(name.as_str(), "hover" | "active")));
    subject().fold(0, |mask, part| mask | match part {
        SelectorPart::PseudoClass(name) => match name.as_str() {
            "focus" | "focus-visible" => subject_state::FOCUSED,
            "focus-within" => subject_state::ANY_FOCUS,
            "root" => subject_state::ROOT,
            // `is_link` sets LINK (an SVG `<a>` may link through a plain
            // `xlink:href` key, which no `href` attribute bit would admit).
            "visited" | "link" | "any-link" if !stateful => subject_state::LINK,
            "modal" | "popover-open" | "fullscreen" | "-webcore-in-top-layer"
                | "-webcore-modal-in-top-layer" => subject_state::TOP_LAYER,
            _ => 0,
        },
        _ => 0,
    })
}

/// The `subject_state` bits this element has in one matching pass.
pub(crate) fn element_state_mask(node: &crate::types::WebCore, focused_box: u32) -> u8 {
    let id = node.node_id;
    let mut mask = 0;
    if focused_box != 0 {
        mask |= subject_state::ANY_FOCUS;
        // A shadow host may match `:focus` through its own shadow tree
        // (`is_focus_host`); this gate only admits, the matcher decides.
        if id != 0 && (id == focused_box || node.shadow_root.is_some()) { mask |= subject_state::FOCUSED; }
    }
    if node.is_document_element() { mask |= subject_state::ROOT; }
    if is_link(&node.tag, &node.attributes) { mask |= subject_state::LINK; }
    if node.top_layer_kind.is_some() { mask |= subject_state::TOP_LAYER; }
    mask
}

/// The attribute local names an element carries, in any namespace.
pub(crate) fn element_attribute_mask(attrs: &crate::dom::attrs::AttrMap, metadata: &NamespaceMetadata) -> u64 {
    metadata.attributes_expanded(attrs).fold(0, |mask, (_, local, _)| mask | attribute_name_bit(local))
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
    pub namespaces: std::sync::Arc<crate::types::NamespaceMetadata>,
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
    /// The shadow host seen from inside its shadow tree. Selectors scoped to
    /// that tree see it as featureless (selectors-4 §3.6.1: only `:host`,
    /// `:host()` and `:host-context()` match it) and see none of its own
    /// ancestors except through `:host-context()`.
    pub shadow_host: bool,
    /// A shadow host whose own shadow tree holds the focused element, so it
    /// matches `:focus` (HTML §4.16.3 "focused area", WPT shadow-dom
    /// `focus-pseudo-on-shadow-host-2`). The sequential cascade matches
    /// ancestors without their boxes; this bit is `is_focus_host`, decided
    /// where the ancestor is pushed, and false whenever nothing is focused.
    pub focus_host: bool,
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
    pub namespaces: std::sync::Arc<crate::types::NamespaceMetadata>,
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
            namespaces: node.namespaces.clone(),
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
        if let Some(direction) = crate::layout::text::slot_assigned_direction(root) { return direction; }
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if crate::layout::text::auto_direction_skips(node, std::ptr::eq(node, root)) { continue; }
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
    /// Expanded names for compact ancestor/sibling contexts without a live box.
    pub namespaces: Option<&'a crate::types::NamespaceMetadata>,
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
struct SelectorMatchContext<'a, 'state> {
    base: MatchContext<'a>,
    tree_view: SelectorTreeView,
    host: HostScope,
    view_transition_state: &'state ViewTransitionSelectorState,
    /// `AncestorInfo::focus_host` of the ancestor being matched, which has
    /// no `html_box` in the sequential cascade.
    focus_host: bool,
}

/// How the element being matched relates to a shadow host marked in the
/// ancestor row (`AncestorInfo::shadow_host`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum HostScope {
    /// No marked host: `:host` keeps its compact-context answer.
    Unmarked,
    /// An element inside the host's shadow tree: `:host` never matches it.
    Inside,
    /// The marked host itself, featureless for the shadow tree's selectors.
    Featureless,
}

impl<'a, 'state> SelectorMatchContext<'a, 'state> {
    fn with_base<'b>(self, base: MatchContext<'b>) -> SelectorMatchContext<'b, 'state> {
        SelectorMatchContext {
            base, tree_view: self.tree_view, host: HostScope::Unmarked, focus_host: false,
            view_transition_state: self.view_transition_state,
        }
    }

    fn with_host(mut self, host: HostScope) -> Self {
        self.host = host;
        self
    }

    fn with_focus_host(mut self, focus_host: bool) -> Self {
        self.focus_host = focus_host;
        self
    }

    fn namespace_metadata(&self) -> &crate::types::NamespaceMetadata {
        static HTML: std::sync::LazyLock<crate::types::NamespaceMetadata> =
            std::sync::LazyLock::new(crate::types::NamespaceMetadata::default);
        self.html_box.map(|node| node.namespaces.as_ref())
            .or(self.namespaces).unwrap_or(&HTML)
    }
}
impl<'a> std::ops::Deref for SelectorMatchContext<'a, '_> {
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
    matches_selector_with_view_transition(parts, tag, attrs, child_index,
        sibling_count, ancestors, ctx, tree_view, &INACTIVE_SELECTOR_STATE)
}

pub(crate) fn matches_selector_with_view_transition(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &MatchContext<'_>,
    tree_view: SelectorTreeView,
    view_transition_state: &ViewTransitionSelectorState,
) -> bool {
    let context = SelectorMatchContext {
        base: *ctx, tree_view, host: HostScope::Unmarked, focus_host: false, view_transition_state,
    };
    matches_selector_in_context(parts, tag, attrs, child_index, sibling_count, ancestors, &context)
}

fn matches_selector_in_context(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    // selectors-4 §9.1: links are matched as unvisited (`:link` true,
    // `:visited` false) for the normal style, the one CSSOM reads; the
    // cascade matches again under `with_subject_visited` for the visited
    // variant painted while the link is visited.
    matches_selector_in_context_once(parts, tag, attrs, child_index, sibling_count, ancestors, ctx)
}

fn matches_selector_in_context_once(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    // A compound selector reads no ancestors, so it needs no ancestor-key memo.
    if !parts.iter().any(|part| matches!(part, SelectorPart::Combinator(_))) {
        return parts.is_empty()
            || matches_compound_with_context(parts, tag, attrs, child_index, sibling_count, ancestors, ctx);
    }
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
    fn contains(&mut self, part: &SelectorPart, ancestors: &[AncestorInfo], ctx: &SelectorMatchContext<'_, '_>) -> bool {
        let matches = |ancestor: &AncestorInfo| {
            let ancestor_ctx = ctx.with_base(MatchContext { html_box: None,
                namespaces: Some(&ancestor.namespaces), ..ctx.base });
            matches_part_in_context(part, &ancestor.tag, &ancestor.attributes,
                ancestor.child_index, ancestor.sibling_count, ancestors, &ancestor_ctx)
        };
        #[cfg(test)]
        if self.reference {
            return ancestors.iter().any(matches);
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
        let first = ancestors.iter().position(matches);
        self.facts[self.next] = Some(MandatoryAncestorFact {
            part, base: ancestors.as_ptr(), scanned: ancestors.len(), first,
        });
        self.next = (self.next + 1) % self.facts.len();
        first.is_some()
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static ANCESTOR_PREFILTER_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// False only when the rightmost compound of `parts` cannot match `ancestor`:
/// its tag, id or class parts disagree. Each check is the necessary condition
/// `matches_part_in_context` evaluates for an element without namespaced
/// attributes; other elements are always admitted.
fn ancestor_may_match(parts: &[SelectorPart], ancestor: &AncestorInfo) -> bool {
    #[cfg(test)]
    if ANCESTOR_PREFILTER_OFF.with(|off| off.get()) { return true; }
    let metadata = &ancestor.namespaces;
    if metadata.has_namespaced_attributes() { return true; }
    parts.iter().rev().take_while(|part| !matches!(part, SelectorPart::Combinator(_))).all(|part| match part {
        SelectorPart::Tag(tag) if tag != "*" => {
            let local = metadata.local_name(&ancestor.tag);
            if metadata.namespace_uri() == Some(crate::dom::HTML_NAMESPACE) {
                local.eq_ignore_ascii_case(tag)
            } else { local == tag }
        }
        SelectorPart::Id(id) => ancestor.attributes.get("id").is_some_and(|value| value == id),
        SelectorPart::Class(class) => ancestor.attributes.class_atoms().contains(&class.atom()),
        _ => true,
    })
}

fn matches_selector_with_ancestor_keys(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
    keys: &mut MandatoryAncestorKeys,
) -> bool {
    if parts.is_empty() {
        return true;
    }
    // Inside its shadow tree the host has no parent or siblings: a compound
    // that matched it cannot satisfy a combinator to its left.
    if ctx.host == HostScope::Featureless
        && parts.iter().any(|part| matches!(part, SelectorPart::Combinator(_)))
    {
        return false;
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
                    // A shadow tree's selectors stop at its host (§3.6.1).
                    let host_index = ancestors.iter().rposition(|ancestor| ancestor.shadow_host);
                    for (i, anc) in ancestors.iter().enumerate().skip(host_index.unwrap_or(0)) {
                        if !ancestor_may_match(left_parts, anc) { continue; }
                        let following = if needs_following_nodes {
                            following_logical_nodes(i.checked_sub(1).and_then(|index| ctx.ancestor_nodes.get(index)).copied(), anc.node_id, ctx.tree_view)
                        } else { Vec::new() };
                        let anc_ctx = ctx.with_base(MatchContext {
                            focused_box: ctx.focused_box,
                            keyboard_focus: ctx.keyboard_focus,
                            type_child_index: anc.type_child_index,
                            type_sibling_count: anc.type_sibling_count,
                            html_box: ctx.ancestor_nodes.get(i).copied(),
                            namespaces: Some(&anc.namespaces),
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
                        }).with_host(match host_index {
                            None => HostScope::Unmarked,
                            Some(host) if host == i => HostScope::Featureless,
                            Some(_) => HostScope::Inside,
                        }).with_focus_host(anc.focus_host);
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
                        if !ancestor_may_match(left_parts, parent) { return false; }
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
                            namespaces: Some(&parent.namespaces),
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
                        }).with_host(if parent.shadow_host {
                            HostScope::Featureless
                        } else if ctx.host == HostScope::Inside || parent_ancestors.iter().any(|ancestor| ancestor.shadow_host) {
                            HostScope::Inside
                        } else {
                            HostScope::Unmarked
                        }).with_focus_host(parent.focus_host);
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
                // selectors-4 §15: a cell belongs to every column it spans.
                // Needs the live ancestor boxes; contexts without them fail
                // closed rather than degrading `col || td` to `col td`.
                Combinator::Column => column_combinator_matches(left_parts, tag, ancestors, ctx, keys),
            })();
            relation_matches && right_parts.iter().filter(|part| matches!(part, SelectorPart::Has(_)))
                .all(|part| matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, ctx))
        }
    }
}

/// `left || cell`: whether some `col` covering one of the cell's grid columns
/// matches `left_parts`.
fn column_combinator_matches(
    left_parts: &[SelectorPart],
    tag: &str,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
    keys: &mut MandatoryAncestorKeys,
) -> bool {
    if !(tag.eq_ignore_ascii_case("td") || tag.eq_ignore_ascii_case("th"))
        || ctx.ancestor_nodes.len() != ancestors.len() {
        return false;
    }
    let Some(table_index) = ancestors.iter().rposition(|ancestor| ancestor.tag.eq_ignore_ascii_case("table")) else {
        return false;
    };
    let table = ctx.ancestor_nodes[table_index];
    let Some((first, span)) = table_cell_columns(table, ctx.element_id) else { return false; };
    let mut next_column = 0usize;
    let table_children: Vec<&crate::types::WebCore> = table.children.iter().filter(|child| child.is_element()).collect();
    let table_row = std::sync::Arc::new(table_children.iter().map(|child| SiblingInfo::from_node(child)).collect::<Vec<_>>());
    for (group_index, group) in table_children.iter().copied().enumerate() {
        if !group.tag.eq_ignore_ascii_case("colgroup") { continue; }
        let cols: Vec<&crate::types::WebCore> = group.children.iter()
            .filter(|child| child.is_element() && child.tag.eq_ignore_ascii_case("col")).collect();
        if cols.is_empty() {
            next_column += span_attribute(group, "span", 1000);
            continue;
        }
        let mut group_ancestors = ancestors[..=table_index].to_vec();
        let mut group_info = crate::css::cascade::projected_ancestor_info(group);
        group_info.child_index = group_index;
        group_info.sibling_count = table_children.len();
        group_info.siblings = table_row.clone();
        group_ancestors.push(group_info);
        let mut group_nodes = ctx.ancestor_nodes[..=table_index].to_vec();
        group_nodes.push(group);
        let col_row: Vec<SiblingInfo> = cols.iter().map(|col| SiblingInfo::from_node(col)).collect();
        for (col_index, col) in cols.iter().copied().enumerate() {
            let col_span = span_attribute(col, "span", 1000);
            let covers = next_column < first + span && first < next_column + col_span;
            next_column += col_span;
            if !covers { continue; }
            let col_ctx = ctx.with_base(MatchContext {
                type_child_index: col_index,
                type_sibling_count: cols.len(),
                html_box: Some(col),
                namespaces: Some(&col.namespaces),
                ancestor_nodes: &group_nodes,
                element_id: col.node_id,
                prev_siblings: &col_row[..col_index],
                siblings: &col_row,
                next_siblings: &col_row[col_index + 1..],
                next_sibling_nodes: &[],
                ..ctx.base
            });
            if matches_selector_with_ancestor_keys(left_parts, &col.tag, &col.attributes, col_index, cols.len(),
                &group_ancestors, &col_ctx, keys) {
                return true;
            }
        }
    }
    false
}

/// A `span`/`colspan`/`rowspan` attribute: a positive integer, else 1.
fn span_attribute(node: &crate::types::WebCore, name: &str, max: usize) -> usize {
    node.attributes.get(name).and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|&value| value > 0).unwrap_or(1).min(max)
}

/// The first grid column and column span of the cell `cell_id` in `table`,
/// by the HTML table-forming algorithm (row groups in source order;
/// `rowspan` stays within its group, and `rowspan=0` reaches its end).
fn table_cell_columns(table: &crate::types::WebCore, cell_id: u32) -> Option<(usize, usize)> {
    let is = |node: &crate::types::WebCore, name: &str| node.is_element() && node.tag.eq_ignore_ascii_case(name);
    // Consecutive direct `tr` children form one implicit group.
    let (mut groups, mut implicit_open): (Vec<Vec<&crate::types::WebCore>>, bool) = (Vec::new(), false);
    for child in &table.children {
        if is(child, "tr") {
            if !implicit_open { groups.push(Vec::new()); implicit_open = true; }
            groups.last_mut().unwrap().push(child);
        } else if is(child, "thead") || is(child, "tbody") || is(child, "tfoot") {
            groups.push(child.children.iter().filter(|row| is(row, "tr")).collect());
            implicit_open = false;
        }
    }
    for rows in groups {
        // Remaining rows each column is occupied for, by earlier rowspans.
        let mut occupied: Vec<usize> = Vec::new();
        for (row_index, row) in rows.iter().enumerate() {
            let mut column = 0;
            for cell in row.children.iter().filter(|cell| is(cell, "td") || is(cell, "th")) {
                while occupied.get(column).is_some_and(|&rows_left| rows_left > 0) { column += 1; }
                let colspan = span_attribute(cell, "colspan", 1000);
                if cell.node_id == cell_id { return Some((column, colspan)); }
                let rowspan = match cell.attributes.get("rowspan").and_then(|value| value.trim().parse::<usize>().ok()) {
                    Some(0) => rows.len() - row_index,
                    Some(value) => value.clamp(1, 65534),
                    None => 1,
                };
                if occupied.len() < column + colspan { occupied.resize(column + colspan, 0); }
                for slot in &mut occupied[column..column + colspan] { *slot = (*slot).max(rowspan); }
                column += colspan;
            }
            for slot in &mut occupied { *slot = slot.saturating_sub(1); }
        }
    }
    None
}

/// Selectors-4 §3.6.1: how a compound fares against the featureless shadow
/// host. `None` means it cannot match a featureless element at all (a type,
/// class, attribute or other feature selector, which `:not()` does not
/// rescue); `Some(matched)` otherwise. `:has()` constrains the host only next
/// to something that can match it on its own (`:host:has(x)`, not `:has(x)`),
/// and the default namespace is ignored.
fn featureless_compound(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> Option<bool> {
    let (mut matched, mut capable) = (true, false);
    for part in parts {
        match part {
            SelectorPart::Namespace(_) | SelectorPart::Has(_) => {}
            _ => {
                matched &= featureless_part(part, tag, attrs, child_index, sibling_count, ancestors, ctx)?;
                capable = true;
            }
        }
    }
    if !capable { return None; }
    let plain = ctx.with_host(HostScope::Unmarked);
    // css-scoping-1 §3.2.1: in its shadow tree the host's descendants are
    // the shadow tree, not its light children, and it has no siblings.
    // While its shadow tree is styled the host's shadow root is detached;
    // `enter_host_has_scope` answered those `:has()` lists beforehand.
    let shadow_host = ctx.html_box.filter(|host| host.shadow_root.is_some());
    Some(matched && parts.iter().all(|part| match (part, shadow_host) {
        (SelectorPart::Has(selectors), Some(host)) =>
            host_has_matches(host, selectors, child_index, sibling_count, ancestors, &plain),
        // Never the host's light children (css-scoping-1 §3.2.1): an
        // unanswered list (a restyle that did not enter through the host)
        // does not match.
        (SelectorPart::Has(selectors), None) => HOST_HAS_RESULTS.with(|results| results.borrow()
            .get(&(selectors.as_ptr() as usize)).copied()).unwrap_or(false),
        _ => true,
    }))
}

fn host_has_matches(
    host: &crate::types::WebCore,
    selectors: &[CssSelector],
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    selectors.iter().any(|selector| !matches!(selector.parts.first(),
        Some(SelectorPart::Combinator(Combinator::AdjacentSibling | Combinator::GeneralSibling | Combinator::Column)))
        && has_descendant_matching_in(host, selector, child_index, sibling_count, ancestors, ctx, true))
}

thread_local! {
    /// `:host:has()` answers for the shadow tree being styled, keyed by the
    /// address of the `:has()` argument list in its shadow stylesheet.
    static HOST_HAS_RESULTS: RefCell<HashMap<usize, bool>> = RefCell::new(HashMap::new());
    /// What `:has-slotted` reads: each slot's assigned nodes, flattened
    /// through slots of enclosing trees (DOM "find flattened slottables"),
    /// keyed by the slot's node id and recorded when the cascade enters its
    /// host. `flattened` is what the slot stands for when it is itself
    /// slotted: its assigned nodes, or its fallback children.
    static SLOT_ASSIGNED: RefCell<HashMap<u32, SlotAssignment>> = RefCell::new(HashMap::new());
    /// `:host(<compound>)` answers where the compound holds `:has()`, keyed
    /// by the pseudo-class text (`host(:has(section))`): the host is matched
    /// as an ordinary element whose descendants are its light children (WPT
    /// `host-has-001`..`003`), answered when the cascade enters the host.
    static HOST_ARG_RESULTS: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Default)]
struct SlotAssignment {
    assigned: Vec<SlottedSnapshot>,
    flattened: Vec<SlottedSnapshot>,
}

/// A flattened slottable as `:has-slotted()` matches it.
#[derive(Clone)]
struct SlottedSnapshot {
    tag: String,
    attributes: crate::dom::attrs::AttrMap,
    /// A text node: it counts for `:has-slotted`, never for the functional
    /// form.
    text: bool,
    /// The element row of its siblings in its own tree (the host's light
    /// children, or the slot's fallback children) and its index there:
    /// sibling combinators in the argument read the slottable's real
    /// siblings (`:has-slotted(div + div)`, WPT `has-slotted-functional-007`).
    siblings: std::sync::Arc<Vec<SiblingInfo>>,
    index: usize,
}


/// Record the assigned nodes of every slot in `host`'s shadow tree (not of
/// nested hosts, which record their own on entry) from its light children.
fn record_slot_assignments(host: &crate::types::WebCore) {
    let Some(root) = host.shadow_root.as_deref() else { return; };
    SLOT_ASSIGNED.with(|map| record_slots_in(&root.children, &host.children, &mut map.borrow_mut()));
}

fn record_slots_in(children: &[crate::types::WebCore], light: &[crate::types::WebCore],
    map: &mut HashMap<u32, SlotAssignment>)
{
    let element_row = |nodes: &[crate::types::WebCore]| std::sync::Arc::new(
        nodes.iter().filter(|node| node.is_element()).map(SiblingInfo::from_node).collect::<Vec<_>>());
    let light_row = element_row(light);
    for child in children {
        if child.tag == "slot" {
            let name = child.attributes.get("name").map(String::as_str).unwrap_or("");
            let mut assigned = Vec::new();
            let mut index = 0;
            for node in light {
                let slot = node.attributes.get("slot").map(String::as_str).unwrap_or("");
                if slot == name { push_flattened(node, map, &mut assigned, &light_row, index); }
                index += usize::from(node.is_element());
            }
            let mut flattened = assigned.clone();
            if flattened.is_empty() {
                let fallback_row = element_row(&child.children);
                let mut index = 0;
                for fallback in &child.children {
                    push_flattened(fallback, map, &mut flattened, &fallback_row, index);
                    index += usize::from(fallback.is_element());
                }
            }
            map.insert(child.node_id, SlotAssignment { assigned, flattened });
        }
        record_slots_in(&child.children, light, map);
    }
}

fn push_flattened(node: &crate::types::WebCore, map: &HashMap<u32, SlotAssignment>, out: &mut Vec<SlottedSnapshot>,
    siblings: &std::sync::Arc<Vec<SiblingInfo>>, index: usize)
{
    // Any text node counts, white space too, as for `assignedNodes()`
    // (css-shadow-1 §3.2.5).
    if node.is_text_node() {
        out.push(SlottedSnapshot { tag: String::new(), attributes: Default::default(), text: true,
            siblings: Default::default(), index: 0 });
        return;
    }
    // A `<template>` is an ordinary slottable element: its children are
    // its content, not light-tree nodes (HTML §4.12.3).
    if !node.is_element() { return; }
    if node.tag == "slot" {
        if let Some(entry) = map.get(&node.node_id) {
            out.extend(entry.flattened.iter().cloned());
            return;
        }
    }
    out.push(SlottedSnapshot { tag: node.tag.clone(), attributes: node.attributes.clone(), text: false,
        siblings: siblings.clone(), index });
}

/// `:has-slotted` / `:has-slotted(<selector-list>)` on the slot `element_id`
/// (css-scoping-1 §3.3): assigned nodes exist, or one of them (an element)
/// matches the argument.
fn has_slotted_matches(slot_id: u32, argument: Option<&str>, ctx: &SelectorMatchContext<'_, '_>) -> bool {
    SLOT_ASSIGNED.with(|map| {
        let map = map.borrow();
        let Some(entry) = map.get(&slot_id) else { return false; };
        let Some(argument) = argument else { return !entry.assigned.is_empty(); };
        let selectors: Vec<CssSelector> = super::parser::split_selectors(argument).into_iter()
            .map(parse_selector).filter(|selector| selector.valid && !selector.parts.is_empty()).collect();
        entry.assigned.iter().filter(|node| !node.text).any(|node| {
            let index = node.index.min(node.siblings.len());
            let compact = ctx.with_base(MatchContext {
                html_box: None, namespaces: None, ancestor_nodes: &[], element_id: 0,
                prev_siblings: &node.siblings[..index], siblings: &node.siblings,
                next_siblings: &node.siblings[index.saturating_add(1).min(node.siblings.len())..],
                next_sibling_nodes: &[], ..ctx.base
            });
            selectors.iter().any(|selector| matches_selector_in_context(&selector.parts, &node.tag,
                &node.attributes, index, node.siblings.len().max(1), &[], &compact))
        })
    })
}

/// Whether `selector`, from the host's own shadow stylesheet, matches the
/// featureless host (selectors-4 §3.6.1, css-scoping-1 §3.2.1): only
/// `:host`, `:host()` and `:host-context()` reach it, also through `:is()`,
/// `:where()` and `:not()`; `ancestors` are the host's own, which
/// `:host-context()` climbs.
pub(crate) fn host_matches_shadow_selector(
    host: &crate::types::WebCore,
    selector: &CssSelector,
    ancestors: &[AncestorInfo],
    ctx: &MatchContext<'_>,
) -> bool {
    let context = SelectorMatchContext { base: *ctx, tree_view: SelectorTreeView::Raw, host: HostScope::Featureless, focus_host: false, view_transition_state: &INACTIVE_SELECTOR_STATE };
    featureless_selector(&selector.parts, &host.tag, &host.attributes, 0, 1, ancestors, &context) == Some(true)
}

/// Restores the enclosing shadow tree's `:host:has()` answers.
pub(crate) struct HostHasScope(Option<HashMap<usize, bool>>, Option<HashMap<String, bool>>);

impl Drop for HostHasScope {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            HOST_HAS_RESULTS.with(|results| *results.borrow_mut() = previous);
        }
        if let Some(previous) = self.1.take() {
            HOST_ARG_RESULTS.with(|results| *results.borrow_mut() = previous);
        }
    }
}

/// `:host(<compound>)` with a `:has()` inside, matched against the host as
/// an ordinary element: its other simple selectors through the compact
/// path, its `:has()` lists over the host's light children.
fn host_argument_with_has_matches(
    host: &crate::types::WebCore,
    argument: &str,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    let parsed = parse_selector(argument.trim());
    if !parsed.valid || parsed.parts.is_empty()
        || parsed.parts.iter().any(|part| matches!(part, SelectorPart::Combinator(_))) {
        return false;
    }
    let compact = ctx.with_base(MatchContext { html_box: None, ..ctx.base });
    parsed.parts.iter().all(|part| match part {
        SelectorPart::Has(selectors) => selectors.iter().any(|selector| !matches!(selector.parts.first(),
            Some(SelectorPart::Combinator(Combinator::AdjacentSibling | Combinator::GeneralSibling | Combinator::Column)))
            && has_descendant_matching_in(host, selector, 0, 1, ancestors, &compact, false)),
        part => matches_part_in_context(part, &host.tag, &host.attributes, 0, 1, ancestors, &compact),
    })
}

/// The `:host(...)` pseudo-classes of `parts` whose argument holds `:has()`.
fn collect_host_has_arguments<'a>(parts: &'a [SelectorPart], out: &mut Vec<&'a str>) {
    for part in parts {
        match part {
            SelectorPart::PseudoClass(name) if name.starts_with("host(") && name.contains(":has(") => out.push(name),
            SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) =>
                list.iter().for_each(|selector| collect_host_has_arguments(&selector.parts, out)),
            SelectorPart::Not(selector) => collect_host_has_arguments(&selector.parts, out),
            _ => {}
        }
    }
}

/// Evaluate every `:has()` that sits next to `:host` in `selectors` (the
/// host's shadow stylesheet) against the host's shadow tree, while `host`
/// still holds its shadow root (css-scoping-1 §3.2.1, WPT `featureless-005`).
pub(crate) fn enter_host_has_scope<'s>(
    host: &crate::types::WebCore,
    selectors: impl Iterator<Item = &'s CssSelector>,
    ancestors: &[AncestorInfo],
    ctx: &MatchContext<'_>,
) -> HostHasScope {
    let mut lists: Vec<&[CssSelector]> = Vec::new();
    fn collect<'a>(parts: &'a [SelectorPart], lists: &mut Vec<&'a [CssSelector]>) {
        for compound in parts.split(|part| matches!(part, SelectorPart::Combinator(_))) {
            let hosted = compound.iter().any(|part| matches!(part, SelectorPart::PseudoClass(name)
                if name == "host" || name.starts_with("host(") || name.starts_with("host-context(")));
            for part in compound {
                match part {
                    SelectorPart::Has(list) if hosted => lists.push(list),
                    SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) =>
                        list.iter().for_each(|selector| collect(&selector.parts, lists)),
                    SelectorPart::Not(selector) => collect(&selector.parts, lists),
                    _ => {}
                }
            }
        }
    }
    let selectors: Vec<&CssSelector> = selectors.collect();
    // Every host records its slots' assignments: a nested host's light child
    // may be one of this tree's slots, which stands for its flattened nodes
    // in the nested tree's `:has-slotted` (WPT `has-slotted-flattened-003`).
    record_slot_assignments(host);
    let mut arguments: Vec<&str> = Vec::new();
    for selector in selectors {
        collect(&selector.parts, &mut lists);
        collect_host_has_arguments(&selector.parts, &mut arguments);
    }
    if lists.is_empty() && arguments.is_empty() { return HostHasScope(None, None); }
    let context = SelectorMatchContext { base: *ctx, tree_view: SelectorTreeView::Raw, host: HostScope::Unmarked, focus_host: false, view_transition_state: &INACTIVE_SELECTOR_STATE };
    let previous_arguments = (!arguments.is_empty()).then(|| {
        let results: HashMap<String, bool> = arguments.iter().map(|name| (name.to_string(),
            name.strip_prefix("host(").and_then(|rest| rest.strip_suffix(')'))
                .is_some_and(|argument| host_argument_with_has_matches(host, argument, ancestors, &context)))).collect();
        HOST_ARG_RESULTS.with(|current| std::mem::replace(&mut *current.borrow_mut(), results))
    });
    if lists.is_empty() { return HostHasScope(None, previous_arguments); }
    let results: HashMap<usize, bool> = lists.iter().map(|list| (list.as_ptr() as usize,
        host_has_matches(host, list, 0, 1, ancestors, &context))).collect();
    let previous = HOST_HAS_RESULTS.with(|current| std::mem::replace(&mut *current.borrow_mut(), results));
    HostHasScope(Some(previous), previous_arguments)
}

fn featureless_part(
    part: &SelectorPart,
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> Option<bool> {
    match part {
        SelectorPart::PseudoClass(name) if name == "host" => Some(true),
        SelectorPart::PseudoClass(name) if name.starts_with("host(") || name.starts_with("host-context(") => {
            // The argument is matched against the host's own features (and,
            // for `:host-context()`, its ancestors), through the compact path.
            let compact = ctx.with_base(MatchContext { html_box: None, ..ctx.base });
            Some(matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, &compact))
        }
        SelectorPart::Is(list) | SelectorPart::Where(list) => {
            let mut result = None;
            for selector in list {
                match featureless_selector(&selector.parts, tag, attrs, child_index, sibling_count, ancestors, ctx) {
                    Some(true) => return Some(true),
                    Some(false) => result = Some(false),
                    None => {}
                }
            }
            result
        }
        SelectorPart::Not(selector) => featureless_selector(&selector.parts, tag, attrs,
            child_index, sibling_count, ancestors, ctx).map(|matched| !matched),
        _ => None,
    }
}

/// A complex selector against the featureless host: only its rightmost
/// compound can reach the host, and nothing in the shadow tree lies to its left.
fn featureless_selector(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> Option<bool> {
    match parts.iter().rposition(|part| matches!(part, SelectorPart::Combinator(_))) {
        None => featureless_compound(parts, tag, attrs, child_index, sibling_count, ancestors, ctx),
        Some(last) => featureless_compound(&parts[last + 1..], tag, attrs, child_index, sibling_count, ancestors, ctx)
            .map(|_| false),
    }
}

fn matches_compound_with_context(
    parts: &[SelectorPart],
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    if ctx.host == HostScope::Featureless {
        return featureless_compound(parts, tag, attrs, child_index, sibling_count, ancestors, ctx) == Some(true);
    }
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
            namespaces: Some(&node.namespaces),
            ancestor_nodes: ancestors, hover_chain: state, focus_within_chain: state,
            active_chain: state, element_id: node.node_id, scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: node.node_id, document_url: "https://example.test/#target",
            prev_siblings: &[], next_siblings: &[], siblings: &[], next_sibling_nodes: &[],
        }
    }

    #[test]
    fn active_view_transition_match_checks_the_current_document_root() {
        let mut root = WebCore::new("html");
        root.node_id = 1;
        let mut child = WebCore::new("div");
        child.node_id = 2;
        let ancestors = [crate::css::cascade::projected_ancestor_info(&root)];
        let ancestor_nodes = [&root];
        let state = HashSet::new();
        let ctx = context(&child, &ancestor_nodes, &state);
        for (source, active, inactive) in [
            ("html:active-view-transition div", true, false),
            ("html:not(:active-view-transition) div", false, true),
            ("div:active-view-transition", false, false),
        ] {
            let selector = parse_selector(source);
            assert!(selector.valid, "{source}");
            let matched = |root_id| matches_selector_with_view_transition(
                &selector.parts, &child.tag, &child.attributes, 0, 1, &ancestors, &ctx,
                SelectorTreeView::Raw, &ViewTransitionSelectorState::new(root_id, &[]),
            );
            assert_eq!(matched(root.node_id), active, "{source}");
            assert_eq!(matched(0), inactive, "{source}");
        }
        assert!(!parse_selector(":active-view-transition()").valid);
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

    /// Compounds followed by a child or descendant combinator are ancestors
    /// of the subject across sibling combinators; their siblings are not.
    /// Requiring them rejects exactly what full ancestor matching rejects.
    #[test]
    fn sibling_selectors_require_the_ancestors_left_of_child_and_descendant_combinators() {
        let keys = |selector: &str| AncestorBloom::required_ancestor_keys(&parse_selector(selector).parts);
        let chain = |names: &[&str]| { let mut bloom = AncestorBloom::new(); names.iter().for_each(|name| bloom.add(name)); bloom };
        assert!(chain(&["v", "t"]).contains_filter(&keys(".v .t>*+*")));
        assert!(!chain(&["t"]).contains_filter(&keys(".v .t>*+*")), "`.v` is a mandatory ancestor");
        assert!(chain(&["b"]).contains_filter(&keys(".a+.b .c")), "`.a` is a sibling of an ancestor");
        assert!(!chain(&[]).contains_filter(&keys(".a+.b .c")), "`.b` is a mandatory ancestor");
        assert!(chain(&[]).contains_filter(&keys(".t col||td")), "a column is not an ancestor");
        let doc = crate::parse_html("<main class=v><div class=t><b>1</b><i>2</i><b class=x>3</b></div></main>\
            <section class=t><b>1</b><i>2</i><b class=x>3</b></section><p class=a></p><p class=b><span class=c>s</span></p>\
            <p class=b><span class=c>t</span></p><p class=a></p><div class=a><p class=b><span class=c>u</span></p></div>");
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(concat!(".v .t>*+*{color:red}.t>b~i{margin:1px}.a+.b .c{color:blue}",
            ".v .t b+i{padding:1px}.t>*+.x{opacity:.5}.a~.b>.c{border:1px solid}.a .b+.b .c{color:teal}"));
        sheet.rebuild_index();
        let prepared = crate::css::cascade_parallel::prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let none = HashSet::new();
        let (filtered, full) = pool.install(|| (prepared.matches(0, false, &none, &none, &none, 0, ""),
            reference(true, || prepared.matches(0, false, &none, &none, &none, 0, ""))));
        assert_eq!(filtered.len(), full.len());
        let mut matched = 0;
        for (id, sets) in &full {
            matched += sets.matched.len();
            assert!(crate::css::cascade_incremental::match_sets_equal(sets, &filtered[id]), "matches differ for {id}");
        }
        assert!(matched >= 8, "{matched} matches");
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
            host: HostScope::Unmarked,
            focus_host: false,
            view_transition_state: &INACTIVE_SELECTOR_STATE,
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
            SelectorPart::Class(format!("absent-{index}").into())).collect();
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
                let ctx = SelectorMatchContext { base: context(&input, &[], &state), tree_view, host: HostScope::Unmarked, focus_host: false, view_transition_state: &INACTIVE_SELECTOR_STATE };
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
    ctx: &SelectorMatchContext<'_, '_>,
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
                .filter(|other| other.namespaces.same_expanded_name(&other.tag, &sib.namespaces, &sib.tag))
                .count()
        } else {
            0
        },
        type_sibling_count: if !needs_type_position {
            0
        } else if ctx.namespace_metadata().same_expanded_name(subject_tag, &sib.namespaces, &sib.tag) {
            ctx.type_sibling_count
        } else if !ctx.siblings.is_empty() {
            ctx.siblings.iter().filter(|other|
                other.namespaces.same_expanded_name(&other.tag, &sib.namespaces, &sib.tag)).count()
        } else if let Some(parent) = ctx.ancestor_nodes.last() {
            let mut count = 0;
            if ctx.tree_view == SelectorTreeView::Raw {
                let _ = crate::dom::query::visit_logical_element_children(parent, &mut |child| {
                    count += usize::from(child.namespaces.same_expanded_name(&child.tag, &sib.namespaces, &sib.tag));
                    std::ops::ControlFlow::<()>::Continue(())
                });
            } else {
                for child in ctx.tree_view.element_children(parent) {
                    count += usize::from(child.namespaces.same_expanded_name(&child.tag, &sib.namespaces, &sib.tag));
                }
            }
            count
        } else {
            ctx.prev_siblings.iter().chain(ctx.next_siblings)
                .filter(|other| other.namespaces.same_expanded_name(&other.tag, &sib.namespaces, &sib.tag)).count()
                + usize::from(ctx.namespace_metadata().same_expanded_name(subject_tag, &sib.namespaces, &sib.tag))
        },
        html_box: sibling_node,
        namespaces: Some(&sib.namespaces),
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

pub(crate) fn attribute_value_matches(actual: &str, op: &AttrOp, value: &str,
    case_sensitive: Option<bool>) -> bool {
    let fold = case_sensitive == Some(false);
    let equals = |candidate: &str| {
        if fold { candidate.eq_ignore_ascii_case(value) }
        else { candidate == value }
    };
    let prefix = || actual.get(..value.len()).is_some_and(equals);
    match op {
        AttrOp::Exists => true,
        AttrOp::Eq => equals(actual),
        AttrOp::Includes => !value.is_empty() && actual.split_ascii_whitespace().any(equals),
        AttrOp::StartsWith => !value.is_empty() && prefix(),
        AttrOp::EndsWith => !value.is_empty() && actual.len().checked_sub(value.len())
            .and_then(|start| actual.get(start..)).is_some_and(equals),
        AttrOp::Contains => !value.is_empty() && if fold {
            actual.as_bytes().windows(value.len()).any(|part| part.eq_ignore_ascii_case(value.as_bytes()))
        } else { actual.contains(value) },
        AttrOp::DashMatch => equals(actual)
            || (prefix() && actual.as_bytes().get(value.len()) == Some(&b'-')),
    }
}

pub(crate) fn namespace_constraint_matches(constraint: &super::selector::NamespaceConstraint,
    uri: Option<&str>) -> bool {
    use super::selector::NamespaceConstraint;
    match constraint {
        NamespaceConstraint::Any => true,
        NamespaceConstraint::None => uri.is_none(),
        NamespaceConstraint::Uri(expected) => uri == Some(expected.as_str()),
    }
}

pub(crate) fn expanded_name_key<'a>(metadata: &'a crate::types::NamespaceMetadata,
    qualified: &'a str) -> (crate::types::Namespace, std::borrow::Cow<'a, str>) {
    let local = metadata.local_name(qualified);
    let local = if metadata.namespace_uri() == Some(crate::dom::HTML_NAMESPACE)
        && local.bytes().any(|byte| byte.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(local.to_ascii_lowercase())
    } else { std::borrow::Cow::Borrowed(local) };
    (metadata.namespace().clone(), local)
}

pub(crate) fn expanded_name_positions<'a>(nodes: impl IntoIterator<Item = &'a WebCore>)
    -> Vec<(usize, usize)> {
    expanded_name_key_positions(nodes.into_iter()
        .map(|node| expanded_name_key(&node.namespaces, &node.tag)))
}

pub(crate) fn expanded_name_key_positions<'a>(
    keys: impl IntoIterator<Item = (crate::types::Namespace, std::borrow::Cow<'a, str>)>)
    -> Vec<(usize, usize)> {
    let keys: Vec<_> = keys.into_iter().collect();
    let mut totals = HashMap::<_, _, crate::layout::fast_hash::FastBuildHasher>::default();
    let mut positions: Vec<_> = keys.iter().map(|key| {
        let count = totals.entry(key).or_insert(0usize);
        let index = *count;
        *count += 1;
        (index, 0)
    }).collect();
    for ((_, count), key) in positions.iter_mut().zip(&keys) {
        *count = totals[key];
    }
    positions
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
    let context = SelectorMatchContext { base: *ctx, tree_view: SelectorTreeView::Raw, host: HostScope::Unmarked, focus_host: false, view_transition_state: &INACTIVE_SELECTOR_STATE };
    matches_part_in_context(part, tag, attrs, child_index, sibling_count, ancestors, &context)
}

fn matches_part_in_context(
    part: &SelectorPart,
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    child_index: usize,
    sibling_count: usize,
    ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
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
        SelectorPart::Namespace(constraint) =>
            namespace_constraint_matches(constraint, ctx.namespace_metadata().namespace_uri()),
        SelectorPart::Tag(t) => {
            let metadata = ctx.namespace_metadata();
            let local = metadata.local_name(tag);
            if metadata.namespace_uri() == Some(crate::dom::HTML_NAMESPACE) {
                local.eq_ignore_ascii_case(t)
            } else { local == t }
        }
        SelectorPart::Id(id) => ctx.namespace_metadata().attribute_value(attrs, None, "id")
            .is_some_and(|value| value == id),
        // The map's own `class` entry carries its tokens as atoms.
        SelectorPart::Class(cls) => ctx.namespace_metadata().attribute_value(attrs, None, "class")
            .is_some_and(|value| if attrs.get("class").is_some_and(|own| std::ptr::eq(own.as_str(), value)) {
                attrs.class_atoms().contains(&cls.atom())
            } else {
                value.split_ascii_whitespace().any(|c| c == cls.as_str())
            }),
        SelectorPart::Attribute {
            namespace,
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
            let metadata = ctx.namespace_metadata();
            let fold_name = metadata.namespace_uri() == Some(crate::dom::HTML_NAMESPACE);
            // Selectors §6.3. An explicit `s` forces case-sensitive matching,
            // an explicit `i` forces case-insensitive; with no flag the value
            // is matched case-sensitively, which is what HTML asks for on every
            // attribute the UA sheet does not tag with `i`.
            metadata.attributes_expanded(attrs).any(|(uri, local, actual)| {
                namespace_constraint_matches(namespace, uri)
                    && if fold_name { local.eq_ignore_ascii_case(name) } else { local == name }
                    && attribute_value_matches(actual, op, value, *case_sensitive)
            })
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
                "root" => ctx.namespace_metadata().is_document_element(tag),
                // CSS View Transitions 2, #the-active-view-transition-pseudo.
                "active-view-transition" => ctx.view_transition_state.matches_owner(ctx.element_id),
                _ if pc.starts_with("active-view-transition-type(") => {
                    ctx.view_transition_state.types_for(ctx.element_id).is_some_and(|types|
                        !types.is_empty()
                            && pc.strip_prefix("active-view-transition-type(")
                                .and_then(|args| args.strip_suffix(')'))
                                .and_then(super::view_transition::type_selector_arguments)
                                .is_some_and(|arguments| arguments.iter().any(|argument|
                                    types.iter().any(|name| name == argument.as_ref()))))
                }
                // Selectors-4 §9.1: with no scoping root (a stylesheet rule
                // or a document-level query), `:scope` is `:root`.
                "scope" => {
                    if ctx.scope_root_id != 0 { ctx.element_id == ctx.scope_root_id }
                    else if let Some(anchor) = ctx.anonymous_scope_anchor {
                        ctx.element_id == 0 && (ctx.html_box.is_some_and(|node| std::ptr::eq(node, anchor.node))
                            || (!anchor.siblings.is_empty()
                                && std::ptr::eq(anchor.siblings, ctx.siblings) && child_index == anchor.index))
                    }
                    else { tag.eq_ignore_ascii_case("html") }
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
                            b.node_id != 0 && (b.node_id == ctx.focused_box
                                || focused_in_own_shadow_tree(b, ctx))
                        } else {
                            ctx.element_id != 0 && (ctx.element_id == ctx.focused_box || ctx.focus_host)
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
                // Selectors-4 §9.4: the focused element and its flat-tree
                // ancestors. `focus_within_chain` (`build_hover_chain`) is
                // the one fact every cascade path and query reads: it crosses
                // into shadow trees and follows slot assignment, so a host
                // whose shadow tree holds the focus matches, and so do the
                // slot and shadow ancestors of a focused slotted node.
                "focus-within" => {
                    let id = ctx.html_box.map_or(ctx.element_id, |b| b.node_id);
                    ctx.focused_box != 0 && id != 0
                        && (id == ctx.focused_box || ctx.focus_within_chain.contains(&id))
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
                "fullscreen" => matches!(
                    ctx.html_box.and_then(|b| b.top_layer_kind),
                    Some(crate::types::TopLayerKind::Fullscreen)
                ),
                // UA-sheet internals: in the top layer, pending removal
                // included (css-position-4 §3.2 `::backdrop` box), and a
                // modal dialog still in the top layer while it closes
                // (Chrome's `:-internal-dialog-in-top-layer`; WPT
                // css-position `overlay-transition-dialog` expects a
                // closing modal to keep its modal layout and backdrop).
                "-webcore-in-top-layer" => ctx.html_box.is_some_and(|b| b.top_layer_kind.is_some()),
                "-webcore-modal-in-top-layer" => matches!(
                    ctx.html_box.and_then(|b| b.top_layer_kind),
                    Some(crate::types::TopLayerKind::ModalDialog | crate::types::TopLayerKind::ClosingModalDialog)
                ),
                // HTML §4.16.3: `details` and `dialog` whose `open` attribute
                // is present (pickers of `select`/`input` have no open state
                // here). An `open` attribute on any other element, and an
                // open popover (`:popover-open`), do not match; Chrome 155
                // agrees for `<div open>` and a shown popover.
                "open" => matches!(tag, "details" | "dialog") && attrs.contains_key("open"),
                "closed" => matches!(tag, "details" | "dialog") && !attrs.contains_key("open"),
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
                "buffering" => is_media_element_tag(tag) && ctx.html_box.is_some_and(|b| b.media_buffering),
                // `:stalled` needs the "is currently stalled" flag, which the
                // media runtime does not track (no stall timeout); volume is
                // never locked by this user agent.
                "stalled" | "volume-locked" => false,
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
                "any-link" => is_link(tag, attrs),
                // selectors-4 §9.1: every link matches exactly one of `:link`
                // and `:visited`. Every link, the subject's ancestors and
                // siblings included, is unvisited in the normal style (the one
                // CSSOM and layout read: Chrome reports `a:link b` and never
                // `a:visited span`) and visited in the visited variant
                // (`with_subject_visited`), which only paint reads, and only
                // while the link is in history (`is-where-visited`).
                // Inside a `:has()` argument every link is unvisited.
                "link" => is_link(tag, attrs) && (in_has_argument() || !subject_visited()),
                "active" => ctx.active_chain.contains(&ctx.element_id),
                // The mirror of `:link` above.
                "visited" => !in_has_argument() && is_link(tag, attrs) && subject_visited(),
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
                // HTML's indeterminate flag affects selector matching for
                // checkboxes, even though all inputs expose the IDL property.
                "indeterminate" => tag == "input"
                    && attrs.get("type").is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox"))
                    && ctx.html_box.is_some_and(|b| b.data.get("indeterminate").is_some_and(|v| v == "true")),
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
                        let found = super::language::element_language(ctx.namespace_metadata(), attrs).or_else(|| {
                            ancestors
                                .iter()
                                .rev()
                                .find_map(|a| super::language::element_language(&a.namespaces, &a.attributes))
                        })
                            // HTML §3.2.6.2: then the pragma-set default
                            // language, carried by the document element.
                            .or_else(|| ctx.namespace_metadata().document_language())
                            .or_else(|| ancestors.iter().find_map(|a| a.namespaces.document_language()));
                        return super::language::matches(found, want);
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
                    if tag == "slot" && pc.starts_with("has-slotted") {
                        let argument = pc.strip_prefix("has-slotted(").and_then(|rest| rest.strip_suffix(')'));
                        if pc == "has-slotted" || argument.is_some() {
                            return has_slotted_matches(ctx.element_id, argument, ctx);
                        }
                    }
                    if pc == "host" {
                        return match ctx.host {
                            HostScope::Unmarked => ctx.html_box.is_none(),
                            HostScope::Inside => false,
                            HostScope::Featureless => true,
                        };
                    }
                    if ctx.host == HostScope::Inside && (pc.starts_with("host(") || pc.starts_with("host-context(")) {
                        return false;
                    }
                    if let Some(arg) = pc.strip_prefix("host(").and_then(|s| s.strip_suffix(')')) {
                        if ctx.html_box.is_some() {
                            return false;
                        }
                        // A `:has()` in the argument was answered over the
                        // host's light tree when the cascade entered it.
                        if arg.contains(":has(") {
                            return HOST_ARG_RESULTS.with(|results| results.borrow().get(pc).copied()).unwrap_or(false);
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
                                namespaces: Some(&anc.namespaces),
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
                            }).with_focus_host(anc.focus_host);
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
        || node.data.contains_key(crate::dom::validation_api::SUBMISSION_USER_VALIDITY)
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

/// HTML §4.16.3 / selectors-4 §9.2: `:focus` also matches a shadow host
/// whose shadow tree holds the focused element (WPT shadow-dom
/// `focus-pseudo-on-shadow-host-1/2`). The focus chain says the focused
/// element is in the host's flat subtree; it is in the shadow tree unless it
/// is a shadow-including descendant of a light child (a slotted node, or a
/// node in a slotted host's own shadow tree, which makes that host match).
fn focused_in_own_shadow_tree(host: &crate::types::WebCore, ctx: &MatchContext<'_>) -> bool {
    is_focus_host(host, ctx.focused_box, ctx.focus_within_chain)
}

/// The one test behind `:focus` on a shadow host, for a host matched with
/// its box (`focused_in_own_shadow_tree`) and for `AncestorInfo::focus_host`.
/// Nothing focused costs one comparison.
pub(crate) fn is_focus_host(host: &crate::types::WebCore, focused_box: u32,
    focus_within_chain: &std::collections::HashSet<u32>) -> bool {
    fn shadow_including_contains(nodes: &[crate::types::WebCore], target: u32) -> bool {
        nodes.iter().any(|node| node.node_id == target
            || shadow_including_contains(&node.children, target)
            || node.shadow_root.as_deref().is_some_and(|shadow| shadow_including_contains(&shadow.children, target)))
    }
    focused_box != 0 && host.node_id != 0 && host.shadow_root.is_some()
        && focus_within_chain.contains(&host.node_id)
        && !shadow_including_contains(&host.children, focused_box)
}

/// Whether a descendant of `b` is the node `target_id`.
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
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    has_descendant_matching_in(node, sel, child_index, sibling_count, parent_ancestors, ctx, false)
}

/// `shadow`: search the shadow tree of `node` (a featureless shadow host)
/// instead of its light children.
fn has_descendant_matching_in(
    node: &crate::types::WebCore,
    sel: &CssSelector,
    child_index: usize,
    sibling_count: usize,
    parent_ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
    shadow: bool,
) -> bool {
    // Only a single compound after '>' confines the terminal subject to this
    // child row. Later combinators (including '> A > B' and '> A + B') keep
    // the full search. Nested functional selectors retain their own contexts.
    let mut direct_children_only = matches!(sel.parts.first(), Some(SelectorPart::Combinator(Combinator::Child)));
    let mut parts = vec![SelectorPart::PseudoClass("scope".into())];
    if !matches!(sel.parts.first(), Some(SelectorPart::Combinator(_))) {
        parts.push(SelectorPart::Combinator(Combinator::Descendant));
    }
    if direct_children_only {
        parts.push(sel.parts[0].clone());
        // Classify the parsed top-level parts during their existing copy, not
        // with a separate scan or retained metadata that public edits can stale.
        parts.extend(sel.parts[1..].iter().cloned().inspect(|part| {
            direct_children_only &= !matches!(part, SelectorPart::Combinator(_));
        }));
    } else {
        parts.extend(sel.parts.iter().cloned());
    }
    #[cfg(test)]
    let direct_children_only = direct_children_only && !HAS_CHILD_FORCE_DESCENT.get();
    let mut ancestors = parent_ancestors.to_vec();
    let siblings = std::sync::Arc::new(ctx.siblings.to_vec());
    ancestors.push(AncestorInfo { shadow_host: false, focus_host: false,
        tag: node.tag.clone(),
        namespaces: node.namespaces.clone(),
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
    matches_children_or_descendant_in(node, &parts, &mut ancestors, &anchored, !direct_children_only, shadow)
}

fn matches_children_or_descendant(
    parent: &crate::types::WebCore,
    parts: &[SelectorPart],
    ancestors: &mut Vec<AncestorInfo>,
    ctx: &SelectorMatchContext<'_, '_>,
    descend: bool,
) -> bool {
    matches_children_or_descendant_in(parent, parts, ancestors, ctx, descend, false)
}

fn matches_children_or_descendant_in(
    parent: &crate::types::WebCore,
    parts: &[SelectorPart],
    ancestors: &mut Vec<AncestorInfo>,
    ctx: &SelectorMatchContext<'_, '_>,
    descend: bool,
    shadow: bool,
) -> bool {
    let children: Vec<&crate::types::WebCore> = match parent.shadow_root.as_ref().filter(|_| shadow) {
        Some(root) => root.children.iter().filter(|child| child.is_element()).collect(),
        None => ctx.tree_view.element_children(parent),
    };
    let siblings = if super::stylesheet::parts_are_sibling_sensitive(parts) {
        std::sync::Arc::new(children.iter().copied().map(SiblingInfo::from_node).collect::<Vec<_>>())
    } else {
        Default::default()
    };
    let positions = parts_need_type_position(parts)
        .then(|| expanded_name_positions(children.iter().copied()));
    for (index, child) in children.iter().copied().enumerate() {
        let child_ctx = ctx.with_base(MatchContext {
            type_child_index: positions.as_ref().map_or(0, |positions| positions[index].0),
            type_sibling_count: positions.as_ref().map_or(1, |positions| positions[index].1),
            html_box: Some(child),
            element_id: child.node_id,
            prev_siblings: siblings.get(..index).unwrap_or(&[]),
            siblings: &siblings,
            next_siblings: siblings.get(index + 1..).unwrap_or(&[]),
            next_sibling_nodes: &children[index + 1..],
            ..ctx.base
        });
        if matches_element_at_position(child, parts, ancestors, &child_ctx, index, children.len(), &siblings, descend) {
            return true;
        }
    }
    false
}

fn matches_element_at_position(
    elem: &crate::types::WebCore,
    parts: &[SelectorPart],
    ancestors: &mut Vec<AncestorInfo>,
    ctx: &SelectorMatchContext<'_, '_>,
    index: usize,
    count: usize,
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    descend: bool,
) -> bool {
    #[cfg(test)]
    HAS_SEARCH_SUBJECTS.set(HAS_SEARCH_SUBJECTS.get() + 1);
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
    if !descend { return false; }
    ancestors.push(AncestorInfo { shadow_host: false, focus_host: false,
        tag: elem.tag.clone(),
        namespaces: elem.namespaces.clone(),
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
    let matched = matches_children_or_descendant(elem, parts, ancestors, &descendant_ctx, true);
    ancestors.pop();
    matched
}

thread_local! {
    /// Depth of `:has()` argument evaluation on this thread. Inside an
    /// argument every link is unvisited: `:link` matches any link and
    /// `:visited` nothing (selectors-4 §9.1 privacy allowance; WPT
    /// `has-visited`, Chrome 155 and Firefox agree).
    static HAS_ARGUMENT_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// True while a `:has()` argument is being matched.
pub(crate) fn in_has_argument() -> bool {
    HAS_ARGUMENT_DEPTH.with(|depth| depth.get() != 0)
}

thread_local! {
    /// Set while the cascade matches a visited variant
    /// (`with_subject_visited`): every link's `:visited` is true, `:link` false.
    static SUBJECT_VISITED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn subject_visited() -> bool { SUBJECT_VISITED.with(std::cell::Cell::get) }

/// Run `f` with the subject link matched as visited (`:link` false,
/// `:visited` true): the visited-variant match of selectors-4 §9.1.
pub(crate) fn with_subject_visited<R>(f: impl FnOnce() -> R) -> R {
    let _visited = SubjectVisitedScope::enter();
    f()
}

struct SubjectVisitedScope(bool);
impl SubjectVisitedScope {
    fn enter() -> Self { Self(SUBJECT_VISITED.with(|visited| visited.replace(true))) }
}
impl Drop for SubjectVisitedScope {
    fn drop(&mut self) { SUBJECT_VISITED.with(|visited| visited.set(self.0)); }
}

struct HasArgumentScope;
impl HasArgumentScope {
    fn enter() -> Self {
        HAS_ARGUMENT_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}
impl Drop for HasArgumentScope {
    fn drop(&mut self) { HAS_ARGUMENT_DEPTH.with(|depth| depth.set(depth.get() - 1)); }
}

fn has_relative_matching(
    node: &crate::types::WebCore,
    sel: &CssSelector,
    child_index: usize,
    sibling_count: usize,
    parent_ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
) -> bool {
    let _argument = HasArgumentScope::enter();
    if !HAS_MATCH_CACHE.with(|cache| cache.borrow().is_some()) {
        return has_relative_matching_uncached(node, sel, child_index, sibling_count, parent_ancestors, ctx);
    }
    // A bucket hash only: lookups compare the parts themselves.
    let mut hash = crate::layout::fast_hash::FastHasher::default();
    sel.parts.hash(&mut hash);
    let key = HasMatchKey::new(node, hash.finish(), child_index, sibling_count, ctx);
    let cached = HAS_MATCH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let cache = cache.as_mut().unwrap();
        let result = cache.get(&key, &sel.parts);
        #[cfg(test)]
        if result.is_some() { cache.hits += 1; }
        result
    });
    if let Some(result) = cached { return result; }
    let shared = SHARED_HAS_MATCH_CACHE.with(|cache| cache.borrow().clone());
    let shared_result = shared.as_ref()
        .and_then(|shared| shared.shard(&key).lock().ok().and_then(|cache| cache.get(&key, &sel.parts)));
    // Release every borrow and lock before matching: relative selectors may
    // themselves contain relational filters. Hash collisions compare parts.
    let result = shared_result.unwrap_or_else(||
        has_relative_matching_uncached(node, sel, child_index, sibling_count, parent_ancestors, ctx));
    if shared_result.is_none()
        && let Some(shared) = &shared
        && let Ok(mut cache) = shared.shard(&key).lock()
    {
        cache.insert_within(key.clone(), &sel.parts, result, HAS_CACHE_SHARDS);
    }
    HAS_MATCH_CACHE.with(|cache| {
        if let Some(cache) = cache.borrow_mut().as_mut() { cache.insert(key, &sel.parts, result); }
    });
    result
}

fn has_relative_matching_uncached(
    node: &crate::types::WebCore,
    sel: &CssSelector,
    child_index: usize,
    sibling_count: usize,
    parent_ancestors: &[AncestorInfo],
    ctx: &SelectorMatchContext<'_, '_>,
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
                let type_positions = needs_type.then(|| expanded_name_key_positions(siblings.iter()
                    .map(|sibling| expanded_name_key(&sibling.namespaces, &sibling.tag))));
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
                        index, siblings.len(), &siblings, true) { return true; }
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
mod has_child_search_tests {
    use super::*;

    fn mode<R>(force_descent: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { HAS_CHILD_FORCE_DESCENT.set(self.0); }
        }
        let _restore = Restore(HAS_CHILD_FORCE_DESCENT.replace(force_descent));
        HAS_SEARCH_SUBJECTS.set(0);
        let result = run();
        (result, HAS_SEARCH_SUBJECTS.get())
    }

    fn matches(node: &WebCore, source: &str, view: SelectorTreeView) -> bool {
        let selector = parse_selector(source);
        assert!(selector.valid, "{source}");
        let empty = HashSet::new();
        let siblings = std::sync::Arc::new(Vec::new());
        let ctx = MatchContext {
            focused_box: 0, keyboard_focus: false,
            type_child_index: 0, type_sibling_count: 1,
            html_box: Some(node), namespaces: Some(&node.namespaces), ancestor_nodes: &[],
            hover_chain: &empty, focus_within_chain: &empty, active_chain: &empty,
            element_id: node.node_id, scope_root_id: 0, anonymous_scope_anchor: None,
            target_id: 0, document_url: "", prev_siblings: &[], siblings: &siblings,
            next_siblings: &[], next_sibling_nodes: &[],
        };
        matches_selector_with_ancestors_in_view(&selector.parts, &node.tag, &node.attributes,
            0, 1, &[], &ctx, view)
    }

    #[test]
    fn has_child_search_exact_subject_reduction_positive_negative_and_anonymous() {
        let leaves = "<b class=needle></b>".repeat(16);
        let row = format!("<section>{leaves}</section>").repeat(64);
        let doc = crate::parse_html(&format!("<main id=owner>{row}</main>"));
        let owner = doc.get_element_by_id("owner").unwrap();
        let input = doc.find_webcore(owner).unwrap();
        for anonymous in [false, true] {
            let mut node = input.clone();
            if anonymous { node.node_id = 0; }
            for positive in [false, true] {
                if positive {
                    node.children.last_mut().unwrap().attributes.insert("class", "needle");
                }
                for cached in [false, true] {
                    let run = |force| mode(force, || with_has_match_cache_enabled(cached, ||
                        matches(&node, "main:has(> .needle)", SelectorTreeView::Raw)));
                    let (expected, old_work) = run(true);
                    let (actual, new_work) = run(false);
                    assert_eq!(expected, positive);
                    assert_eq!(actual, expected);
                    assert_eq!(new_work, 64);
                    assert_eq!(old_work, if positive { 63 * 17 + 1 } else { 64 * 17 });
                }
            }
        }
    }

    #[test]
    fn has_child_search_matches_full_descent_for_functional_positional_and_complex_relations() {
        let doc = crate::parse_html("<main id=owner><section class=first><b class=needle></b></section><section class=second><input type=checkbox checked><i></i></section><aside></aside></main>");
        let input = doc.find_webcore(doc.get_element_by_id("owner").unwrap()).unwrap();
        for wrapped in [false, true] {
            let mut node = input.clone();
            if wrapped {
                let mut wrapper = WebCore::new("anonymous-block");
                wrapper.children = std::mem::take(&mut node.children);
                node.children.push(wrapper);
            }
            for view in [SelectorTreeView::Raw, SelectorTreeView::NormalizedFormatting] {
                for source in [
                    "main:has(> .needle)", "main:has(> .missing)",
                    "main:has(> section)", "main:has(> section:not(.first))",
                    "main:has(> :is(section.second, .missing))",
                    "main:has(> :where(main > section))",
                    "main:has(> section:nth-child(2))",
                    "main:has(> section:nth-last-child(2))",
                    "main:has(> section:nth-of-type(2))",
                    "main:has(> section:nth-child(2 of section))",
                    "main:has(> section:is(.first + .second))",
                    "main:has(> section:empty)", "main:has(> input:checked)",
                    "main:has(> section > b)", "main:has(> section b)",
                    "main:has(> section + section)", "main:has(> section ~ aside)",
                    "main:has(.needle)", "main:has(> section + section > input:checked)",
                    "main:has(> .missing, > aside)",
                ] {
                    let (expected, _) = mode(true, || matches(&node, source, view));
                    let (actual, _) = mode(false, || matches(&node, source, view));
                    assert_eq!(actual, expected, "{source} wrapped={wrapped} view={view:?}");
                }
            }
        }
        for source in ["main:has(> section > b)", "main:has(> section b)",
            "main:has(> section + section)", "main:has(> section ~ aside)"] {
            let (expected, old_work) = mode(true, || matches(input, source, SelectorTreeView::Raw));
            let (actual, new_work) = mode(false, || matches(input, source, SelectorTreeView::Raw));
            assert!(expected, "{source}");
            assert_eq!((actual, new_work), (expected, old_work), "complex fallback {source}");
        }
    }

    #[test]
    fn has_child_search_ast_lists_escapes_comments_and_relative_siblings_match_full_descent() {
        let doc = crate::parse_html("<div><main id=owner><section class='x>y' data-path='a > b'><b class=needle></b></section><aside></aside></main><article><b class=needle></b></article></div>");
        let owner = doc.get_element_by_id("owner").unwrap();
        for (source, wanted, unchanged_work) in [
            ("#owner:has(> .missing, .needle)", true, false),
            ("#owner:has(> .missing, + article .needle)", true, false),
            ("#owner:has(+ article .needle)", true, true),
            ("#owner:has(~ article > .needle)", true, true),
            ("#owner:has(> section/**/>/**/b)", true, true),
            ("#owner:has(> section/**/ b)", true, true),
            ("#owner:has(> section/**/.missing)", false, false),
            (r"#owner:has(> .x\>y)", true, false),
            (r"#owner:has(> .x\+y)", false, false),
            (r"#owner:has(> .x\3e y)", true, false),
            ("#owner:has(> [data-path='a > b'])", true, false),
            ("#owner:has(> :is(section > b, .missing))", false, false),
            ("#owner:has(> :not(:is(section > b, aside)))", true, false),
            ("#owner:has(> :where(section > b, aside))", true, false),
        ] {
            assert!(parse_selector(source).valid, "{source}");
            let (expected, old_work) = mode(true, || doc.query_selector_all(source));
            let (actual, new_work) = mode(false, || doc.query_selector_all(source));
            assert_eq!(expected, if wanted { vec![owner] } else { Vec::new() }, "{source}");
            assert_eq!(actual, expected, "{source}");
            if unchanged_work { assert_eq!(new_work, old_work, "fallback {source}"); }
        }
    }

    #[test]
    fn has_child_search_cold_cascade_inheritance_pseudos_and_mutations_match_full_descent() {
        fn exact(a: &WebCore, b: &WebCore) {
            assert_eq!(a.tag, b.tag);
            assert_eq!(a.text, b.text);
            assert_eq!(a.style, b.style);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { exact(a, b); }
        }
        let mut doc = crate::parse_html("<main id=owner><section id=child><b class=needle>Nested</b></section><input id=edit type=checkbox><span>Inherited</span></main>");
        let owner = doc.get_element_by_id("owner").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let edit = doc.get_element_by_id("edit").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("main{color:black}main:has(> .needle){color:red;--label:'direct'}main:has(> input:checked){color:green}main:has(> section > b){background:yellow}main:has(> .needle)::before{content:var(--label);color:blue}main:has(> .missing)::after{content:'absent'}");
        sheet.rebuild_index();
        for turn in 0..4 {
            doc.find_webcore_mut(child).unwrap().attributes.insert("class",
                if turn == 1 || turn == 2 { "needle" } else { "plain" });
            doc.find_webcore_mut(edit).unwrap().checkedness = turn == 2;
            let input = doc.find_webcore(owner).unwrap();
            let cascade = |force| mode(force, || {
                let mut output = input.clone();
                apply_cascade(&mut output, &sheet, None, 16.0);
                output
            });
            let (expected, _) = cascade(true);
            let (actual, _) = cascade(false);
            exact(&actual, &expected);
            assert_eq!(actual.style.text.color, match turn {
                1 => Color::rgb(255, 0, 0), 2 => Color::rgb(0, 128, 0),
                _ => Color::rgb(0, 0, 0),
            });
        }
    }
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
                    html_box: Some(node), namespaces: Some(&node.namespaces), ancestor_nodes: &ancestors,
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
        assert_eq!(frame.doc.get_box_by_id(first).unwrap().style.background.background_color,
            crate::types::Color::rgb(0, 128, 0));
        frame.feed_html_chunk(b"<span id=last></span></section>");
        frame.update_frame();
        let last = frame.doc.get_element_by_id("last").unwrap();
        assert_eq!(frame.doc.query_selector_all("span:nth-last-child(1 of :empty)"), vec![last]);
        assert_eq!(frame.doc.get_box_by_id(first).unwrap().style.background.background_color,
            crate::types::Color::rgb(255, 0, 0));
        assert_eq!(frame.doc.get_box_by_id(last).unwrap().style.background.background_color,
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
        assert_eq!(frame.doc.find_webcore(child).unwrap().style.text.color, Color::rgb(0,0,255));
        assert_eq!(frame.doc.find_webcore(outside).unwrap().style.text.color, Color::rgb(255,0,0));
        frame.doc.set_attribute(host, "contenteditable", "false");
        frame.update_frame();
        assert_eq!(frame.doc.find_webcore(child).unwrap().style.text.color, Color::rgb(255,0,0));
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
