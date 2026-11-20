//! Elements whose style inputs are equal compute equal styles, so a later
//! element takes an earlier one's style instead of applying its declarations.
//!
//! The inputs are the parent's computed style (compared by value), the
//! element's tag, attributes, selector state and matched rules, its
//! parser-assigned list index, and the cascade-wide context (stylesheet, root
//! font size, viewport, query container). An element whose result can read
//! anything else — ancestors past the parent, counters, generated content, its
//! previous style through `revert` — is neither stored nor looked up.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::{MatchSets, ShareCache, Stylesheet};
use crate::types::length::QueryContainerSizes;
use crate::types::var_map::VarMap;
use crate::types::{ComputedStyle, Display, WebCore};

const MAX_ENTRIES: usize = 8192;
const MAX_BUCKET: usize = 8;

/// Test switches and counters, process-wide: parallel subtrees cascade on
/// worker threads.
#[cfg(test)]
pub(crate) mod counts {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    pub(crate) static DISABLED: AtomicBool = AtomicBool::new(false);
    /// Drops the parent from the key, so the fixture can show its equality
    /// check failing.
    pub(crate) static IGNORE_PARENT: AtomicBool = AtomicBool::new(false);
    /// Lookups that returned a stored style, styles stored, then elements
    /// refused by each `REFUSALS` reason.
    pub(crate) static COUNTS: [AtomicUsize; 2 + super::REFUSALS.len()] = [const { AtomicUsize::new(0) }; 2 + super::REFUSALS.len()];
    pub(crate) fn add(index: usize) { COUNTS[index].fetch_add(1, Relaxed); }
    pub(crate) fn take() -> Vec<usize> { COUNTS.iter().map(|count| count.swap(0, Relaxed)).collect() }
    thread_local! {
        /// Off for one test thread, for tests whose documents cascade serially.
        pub(crate) static DISABLED_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    pub(crate) fn disabled() -> bool { DISABLED.load(Relaxed) || DISABLED_HERE.get() }
    pub(crate) fn set_disabled(disabled: bool) { DISABLED.store(disabled, Relaxed); }
    /// Parent checks answered by pointer, by the pair memo, and by a full
    /// comparison that found the styles equal, then unequal.
    pub(crate) static PARENT_CHECKS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
    pub(crate) fn add_parent_check(index: usize) { PARENT_CHECKS[index].fetch_add(1, Relaxed); }
    pub(crate) fn take_parent_checks() -> [usize; 4] { std::array::from_fn(|index| PARENT_CHECKS[index].swap(0, Relaxed)) }
    pub(crate) fn ignore_parent() -> bool { IGNORE_PARENT.load(Relaxed) }
    pub(crate) fn set_ignore_parent(ignore: bool) { IGNORE_PARENT.store(ignore, Relaxed); }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const REFUSALS: [&str; 7] = ["no parent", "context", "element", "variables",
    "unregistered parent", "result reads counters or generates content", "result reads its previous style"];

fn generates_marker(style: &ComputedStyle) -> bool {
    style.text.list_style_type != crate::types::ListStyleType::None
        || !style.text.list_style_image.is_empty()
        || style.marker_style.as_deref().is_some_and(|marker| !marker.rare().content.is_empty())
}

/// A pseudo-element style whose used content or counters read the counter or
/// quote state.
fn reads_counter_state(style: &ComputedStyle) -> bool {
    !style.counter_reset.is_empty() || !style.counter_increment.is_empty() || !style.counter_set.is_empty()
        || style.is_list_item()
        || !style.rare().content_template.is_empty()
        || !style.rare().resolved_counter_parts.is_empty()
}

fn refuse(_reason: usize) -> Option<Probe> {
    #[cfg(test)]
    counts::add(2 + _reason);
    None
}

#[derive(Default)]
pub(super) struct StyleCache {
    buckets: HashMap<u64, Vec<Entry>>,
    entries: usize,
    /// Whether two parent styles are equal, by the pair's addresses. Siblings
    /// probe with one parent, so each pair is compared once; the held `Arc`s
    /// keep both addresses and contents fixed.
    parent_equality: HashMap<(usize, usize), (Arc<ComputedStyle>, Arc<ComputedStyle>, bool)>,
}

const MAX_PARENT_PAIRS: usize = 4096;

fn same_parent(memo: &mut HashMap<(usize, usize), (Arc<ComputedStyle>, Arc<ComputedStyle>, bool)>,
    stored: &Arc<ComputedStyle>, probed: &Arc<ComputedStyle>) -> bool {
    if Arc::ptr_eq(stored, probed) {
        #[cfg(test)]
        counts::add_parent_check(0);
        return true;
    }
    let key = (Arc::as_ptr(stored) as usize, Arc::as_ptr(probed) as usize);
    if let Some((_, _, equal)) = memo.get(&key) {
        #[cfg(test)]
        counts::add_parent_check(1);
        return *equal;
    }
    // Most compared parents differ. The shared groups compare by pointer first,
    // so checking them before the derived comparison (which reaches the large
    // rare block early) rejects most pairs cheaply; equality still takes the
    // full comparison.
    let (a, b) = (&**stored, &**probed);
    let equal = a.box_ == b.box_ && a.font == b.font && a.text == b.text && a.layout == b.layout
        && a.spacing == b.spacing && a.border == b.border && a.background == b.background
        && a.effects == b.effects && a == b;
    #[cfg(test)]
    counts::add_parent_check(if equal { 2 } else { 3 });
    if memo.len() >= MAX_PARENT_PAIRS { memo.clear(); }
    memo.insert(key, (stored.clone(), probed.clone(), equal));
    equal
}

#[derive(Clone, PartialEq)]
struct Context {
    stylesheet: usize,
    root_font_px: u32,
    viewport: [u32; 2],
    query: [Option<QueryContainerSizes>; 2],
    list_index: i32,
}

struct Entry {
    parent: Arc<ComputedStyle>,
    context: Context,
    state: String,
    tag: String,
    attributes: crate::dom::attrs::AttrMap,
    sets: MatchSets,
    style: Arc<ComputedStyle>,
    local_vars: Option<Arc<VarMap>>,
}

/// One element's inputs, taken before its declarations are applied.
pub(super) struct Probe {
    hash: u64,
    parent: Arc<ComputedStyle>,
    context: Context,
    state: String,
    sets: Option<MatchSets>,
}

/// The element's inputs when its style depends on nothing outside them.
#[allow(clippy::too_many_arguments)]
pub(super) fn probe(
    root: &WebCore,
    stylesheet: &Stylesheet,
    parent: Option<&ComputedStyle>,
    inherited_vars: &VarMap,
    share_cache: &ShareCache,
    has_hint_source: bool,
    document_order: bool,
    focused_box: u32,
    root_font_px: f32,
    viewport: [f32; 2],
    sets: &MatchSets,
) -> Option<Probe> {
    #[cfg(test)]
    if counts::disabled() { return None; }
    let Some(parent) = parent else { return refuse(0); };
    if !document_order || has_hint_source || stylesheet.inspect_mode || share_cache.variable_refresh {
        return refuse(1);
    }
    let ns = &root.namespaces;
    // Table cells read the nearest table, SVG hints the nearest integration
    // boundary, and a form inside a table becomes `contents`: inputs past the parent.
    if matches!(root.tag.as_str(), "html" | "td" | "th" | "form") || root.tag.starts_with("::")
        || root.shadow_root.is_some() || root.top_layer_kind.is_some()
        || crate::types::slots::is_projected_slot_subtree(root)
        || *ns.namespace() != crate::types::Namespace::Html || ns.local_name(&root.tag) != root.tag
        || ns.has_namespaced_attributes() {
        return refuse(2);
    }
    // css-values-5 §9: `sibling-index()`/`sibling-count()` read the element's
    // position, which the key does not hold.
    if crate::css::arbitrary_substitution::element_reads_tree_position(stylesheet,
        [&sets.matched, &sets.before_matched, &sets.after_matched].into_iter()
            .flat_map(|matched| matched.iter().map(|&(_, index, _)| index))) {
        return refuse(2);
    }
    // The element reads `inherited_vars`; the key holds them as the parent's.
    if !std::ptr::eq(parent.custom_props.as_ref(), inherited_vars) && *parent.custom_props != *inherited_vars {
        return refuse(3);
    }
    let Some(parent) = share_cache.inherited_styles.registered_parent(parent) else { return refuse(4); };
    let parent = parent.clone();
    let context = Context {
        stylesheet: stylesheet as *const Stylesheet as usize,
        root_font_px: root_font_px.to_bits(),
        viewport: viewport.map(f32::to_bits),
        query: [share_cache.query_font, share_cache.pseudo_query_font],
        list_index: root.style.list_index,
    };
    let state = root.selector_state_key(focused_box);
    let mut hasher = crate::layout::fast_hash::FastHasher::default();
    (context.stylesheet, context.root_font_px, context.viewport, context.list_index).hash(&mut hasher);
    root.tag.hash(&mut hasher);
    for (name, value) in root.attributes.iter() { (name, value).hash(&mut hasher); }
    state.hash(&mut hasher);
    sets.hash(&mut hasher);
    Some(Probe { hash: hasher.finish(), parent, context, state, sets: None })
}

impl StyleCache {
    /// The stored style and variable scope for equal inputs; on a miss the
    /// probe keeps the matched rules so the computed result can be stored.
    pub(super) fn lookup(&mut self, probe: &mut Probe, root: &WebCore, sets: &MatchSets)
        -> Option<(Arc<ComputedStyle>, Option<Arc<VarMap>>)> {
        let memo = &mut self.parent_equality;
        let found = self.buckets.get(&probe.hash).and_then(|bucket| bucket.iter().find(|entry|
            entry.context == probe.context && entry.tag == root.tag && entry.state == probe.state
                && entry.attributes == root.attributes && entry.sets == *sets
                && (cfg!(test) && Self::parent_ignored() || same_parent(memo, &entry.parent, &probe.parent))));
        #[cfg(test)]
        if found.is_some() { counts::add(0); }
        if found.is_none() { probe.sets = Some(sets.clone()); }
        found.map(|entry| (entry.style.clone(), entry.local_vars.clone()))
    }

    fn parent_ignored() -> bool {
        #[cfg(test)]
        return counts::ignore_parent();
        #[cfg(not(test))]
        false
    }

    /// Store a computed style whose result read only the probe's inputs.
    /// `rolled_back`: the result needed a `revert` snapshot or deferred
    /// `::after` content, which read more than the probe holds.
    pub(super) fn store(&mut self, probe: Probe, root: &WebCore, local_vars: &Option<Arc<VarMap>>,
        rolled_back: bool) {
        let style = &root.style;
        let Some(sets) = probe.sets else { return; };
        // Counter properties, `list-item` markers and generated content that
        // reads counters or quotes depend on the counter state. A list item
        // without a marker and `::before`/`::after` with plain content do not.
        if !style.counter_reset.is_empty() || !style.counter_increment.is_empty()
            || !style.counter_set.is_empty()
            || (style.is_list_item() && generates_marker(style))
            || style.before_style.as_deref().is_some_and(reads_counter_state)
            || style.after_style.as_deref().is_some_and(reads_counter_state) {
            refuse(5);
            return;
        }
        if rolled_back {
            refuse(6);
            return;
        }
        if self.entries >= MAX_ENTRIES {
            self.buckets.clear();
            self.entries = 0;
        }
        let bucket = self.buckets.entry(probe.hash).or_default();
        if bucket.len() == MAX_BUCKET {
            bucket.remove(0);
        } else {
            self.entries += 1;
        }
        #[cfg(test)]
        counts::add(1);
        bucket.push(Entry {
            parent: probe.parent, context: probe.context, state: probe.state,
            tag: root.tag.clone(), attributes: root.attributes.clone(), sets,
            style: style.clone(), local_vars: local_vars.clone(),
        });
    }
}

#[cfg(test)]
mod generated_content_tests {
    use super::counts;

    /// Elements with plain generated content share styles; styles equal those
    /// computed without the cache, and counter-reading content is still
    /// computed per element. List items never share: the key holds their
    /// `list_index`.
    #[test]
    fn plain_generated_content_shares_equal_styles() {
        let css = "ul.plain{list-style:none}.plain li::before{content:'> ';color:red}.card::before{content:'> '}\
            ol li::before{content:counter(list-item) '. '}q::before{content:open-quote}\
            .tagged::after{content:attr(data-x)}li.m::marker{content:'* '}";
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(css);
        sheet.rebuild_index();
        let mut html = String::from("<ul class=plain>");
        for index in 0..12 { html.push_str(&format!("<li class=row>Row {index}</li>")); }
        html.push_str("</ul><ol>");
        for index in 0..6 { html.push_str(&format!("<li>Item {index} <q>quoted</q></li>")); }
        html.push_str("</ol><ul>");
        for index in 0..4 { html.push_str(&format!("<li class=m>M {index}</li><li>Disc {index}</li>")); }
        html.push_str("</ul>");
        for index in 0..4 { html.push_str(&format!("<p class=tagged data-x=v{}>P</p>", index % 2)); }
        for index in 0..8 { html.push_str(&format!("<div class=card>Card {index}</div>")); }
        let doc = crate::parse_html(&html);
        let styled = |disabled: bool| {
            counts::set_disabled(disabled);
            counts::take();
            let mut root = doc.root.clone();
            let hover = std::collections::HashSet::new();
            crate::css::apply_cascade_vp_hover_target_url_with_active(&mut root, &sheet, None,
                crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX, 800.0, 600.0, 0, false, &hover, 0, "", 0);
            counts::set_disabled(false);
            (root, counts::take())
        };
        let (off, _) = styled(true);
        let (on, counted) = styled(false);
        fn compare(off: &crate::types::WebCore, on: &crate::types::WebCore, compared: &mut usize) {
            if off.is_element() {
                *compared += 1;
                assert!(off.style == on.style, "<{} {:?}> differs", off.tag, off.attributes.iter().collect::<Vec<_>>());
                assert_eq!(off.style.marker_content, on.style.marker_content);
            }
            for (off, on) in off.children.iter().zip(&on.children) { compare(off, on, compared); }
        }
        let mut compared = 0;
        compare(&off, &on, &mut compared);
        assert!(compared > 40);
        assert!(counted[0] >= 7, "plain generated content hits the cache: {counted:?}");
    }
}
