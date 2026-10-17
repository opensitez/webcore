//! The parallel cascade pass.
//!
//! ⛔ THE MATCHING ONLY. This file used to carry a second copy of the whole
//! cascade — presentational attributes, `!important` ordering, the variable
//! scope, counters, pseudo-elements, shadow DOM — and the two copies drifted:
//! a large page rendered one way on load (here) and another way the moment a
//! hover re-cascaded it through `cascade.rs`. What is parallel about the
//! parallel cascade is running the SELECTORS off-thread; everything downstream
//! of "which rules matched" is `cascade::apply_cascade_inner`, once.

#![allow(unused_imports)]
use super::*;
use crate::css::cascade::{MatchMap, MatchSets, RuleMatchDiagnostics, match_rules, match_rules_with_diagnostics};
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) fn sibling_type_tag(tag: &str) -> std::borrow::Cow<'_, str> {
    if tag.bytes().any(|byte| byte.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(tag.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(tag)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CascadeCancelled;

pub(crate) struct CascadeCancellation<'a> {
    flag: Option<&'a AtomicBool>,
    #[cfg(test)]
    probe: Option<&'a CancellationProbe>,
}

impl<'a> CascadeCancellation<'a> {
    pub(crate) fn new(flag: Option<&'a AtomicBool>) -> Self {
        Self { flag, #[cfg(test)] probe: None }
    }

    #[inline]
    pub(crate) fn check<const CANCELLABLE: bool>(&self) -> Result<(), CascadeCancelled> {
        if !CANCELLABLE { return Ok(()); }
        #[cfg(test)]
        if let Some(probe) = self.probe { probe.flag_checks.fetch_add(1, Ordering::Relaxed); }
        if self.flag.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            Err(CascadeCancelled)
        } else { Ok(()) }
    }

    fn flatten_checkpoint<const CANCELLABLE: bool>(&self) -> Result<(), CascadeCancelled> {
        if !CANCELLABLE { return Ok(()); }
        self.check::<CANCELLABLE>()?;
        #[cfg(test)]
        if let Some(probe) = self.probe {
            let visits = probe.flatten_visits.fetch_add(1, Ordering::Relaxed) + 1;
            if probe.cancel_flatten_at == Some(visits) {
                self.flag.expect("test cancellation flag").store(true, Ordering::Release);
            }
        }
        self.check::<CANCELLABLE>()
    }

    #[cfg(test)]
    fn matched_subject(&self) {
        if let Some(probe) = self.probe {
            let _completion = probe.completion.lock().unwrap();
            let visits = probe.match_visits.fetch_add(1, Ordering::Relaxed) + 1;
            if probe.cancel_match_at == Some(visits) {
                self.flag.expect("test cancellation flag").store(true, Ordering::Release);
            }
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct CancellationProbe {
    flag_checks: std::sync::atomic::AtomicUsize,
    completion: std::sync::Mutex<()>,
    flatten_visits: std::sync::atomic::AtomicUsize,
    match_visits: std::sync::atomic::AtomicUsize,
    cancel_flatten_at: Option<usize>,
    cancel_match_at: Option<usize>,
}

// The plain specialization keeps an ordinary map/collect, with no per-item
// Result carrier. Both policies apply the identical metadata callback.
fn collect_preparation<const CANCELLABLE: bool, T, U>(
    items: impl Iterator<Item = T>, cancellation: &CascadeCancellation<'_>,
    mut map: impl FnMut(T) -> U,
) -> Result<Vec<U>, CascadeCancelled> {
    if CANCELLABLE {
        let mut values = Vec::with_capacity(items.size_hint().0);
        for item in items { cancellation.check::<CANCELLABLE>()?; values.push(map(item)); }
        Ok(values)
    } else {
        Ok(items.map(map).collect())
    }
}

// ─── Parallel Cascade ────────────────────────────────────────────────────────

/// A borrowed element the matching pass may read from any thread.
///
/// `WebCore` is not `Sync`, and the single reason is `LayoutBox`'s
/// `cached_intrinsic_w: Cell<f32>` — a layout memo. Three facts make sharing it
/// across the matching pass sound:
///
/// * `apply_cascade_parallel` holds the tree by `&mut`, so the shared reborrow
///   handed to this pass has no concurrent writer anywhere.
/// * **Selector matching reads DOM and element state — `tag`, `attributes`,
///   `children`, `text`, `node_id`, `checkedness`, `value_state`, `data`,
///   `top_layer_kind` — and never reads or writes `layout`.** That is the rule
///   this claim rests on; a matcher that reaches into `layout` voids it.
/// * Every matcher entry point takes `&WebCore`, so the cell is the only way to
///   write through one at all, and nothing on the match path touches it.
///
/// The wrapper is around the BORROW, not the work item: a future field that is
/// genuinely not `Sync` then fails to compile instead of being blessed by this.
#[derive(Clone, Copy)]
struct MatchNode<'a>(&'a crate::types::WebCore);
unsafe impl Send for MatchNode<'_> {}
unsafe impl Sync for MatchNode<'_> {}

/// Shared sibling references for selector matching. The same read-only DOM
/// borrow invariant as `MatchNode` applies to the references in this list.
struct MatchSiblingNodes<'a>(Vec<&'a crate::types::WebCore>);
unsafe impl Send for MatchSiblingNodes<'_> {}
unsafe impl Sync for MatchSiblingNodes<'_> {}

/// One element to match, with everything the matcher needs about its position.
///
/// It borrows the node so the matcher can be handed a real `html_box`: `:has()`,
/// `:empty`, `:focus`, `:focus-within`, `:checked` and friends all read the box,
/// and a matcher without one silently answers false.
struct CascadeWorkItem<'a> {
    node: MatchNode<'a>,
    ancestors: Vec<AncestorInfo>,
    ancestor_nodes: Vec<MatchNode<'a>>,
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    /// The parent's element children, in order, shared by every sibling — one
    /// list per parent rather than a private copy each.
    /// `sibling_pos` is where this element sits in it, so the slice before that
    /// is what `+` and `~` look at.
    siblings: std::sync::Arc<Vec<SiblingInfo>>,
    sibling_pos: usize,
    sibling_nodes: std::sync::Arc<MatchSiblingNodes<'a>>,
    raw_child_index: usize,
    sharing_candidate_admission: std::sync::atomic::AtomicU8,
    #[cfg(test)]
    candidate_collections: std::sync::atomic::AtomicUsize,
}

pub(super) struct PreparedChildRow {
    pub count: usize,
    pub element_count: usize,
    pub element_indices: Vec<usize>,
    pub type_indices: Vec<usize>,
    pub type_totals: Vec<usize>,
    pub siblings: std::sync::Arc<Vec<SiblingInfo>>,
    pub sharing_candidate_admission: Vec<Option<bool>>,
    #[cfg(test)]
    pub candidate_collections: Vec<usize>,
    child_ids: Vec<u32>,
}

impl PreparedChildRow {
    pub(super) fn matches_children(&self, children: &[WebCore]) -> bool {
        self.count == children.len() && self.element_indices.len() == self.count
            && self.type_indices.len() == self.count && self.type_totals.len() == self.count
            && self.element_count == self.siblings.len() && self.child_ids.len() == children.len()
            && self.sharing_candidate_admission.len() == self.count
            && self.child_ids.iter().zip(children).all(|(id, child)| *id != 0 && *id == child.node_id)
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static TRACKED_CURSOR_ROW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    pub(super) static CURSOR_ROW_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
pub(super) fn record_cursor_row_work(parent: u32, elements: usize) {
    if TRACKED_CURSOR_ROW.get() != 0 && TRACKED_CURSOR_ROW.get() == parent {
        CURSOR_ROW_WORK.set([CURSOR_ROW_WORK.get()[0] + 1, CURSOR_ROW_WORK.get()[1] + elements]);
    }
}

struct ProbeCandidateFilter<'a> {
    sheet: &'a Stylesheet,
    subjects_filter: Option<&'a ProbeSubjectFilter<'a>>,
    candidates: Vec<usize>,
    subjects: u64,
    pruned: u64,
    ancestry_only: bool,
    traversal: Option<ProbeTraversal>,
}

struct ProbeTraversal {
    subjects: HashSet<u32>,
    paths: HashSet<u32>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static PROBE_PLANNER_CANDIDATE_LOOKUPS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

impl ProbeCandidateFilter<'_> {
    fn includes_subject(&mut self, node: &WebCore) -> bool {
        self.subjects += 1;
        #[cfg(test)]
        PROBE_PLANNER_CANDIDATE_LOOKUPS.with(|count| count.set(count.get() + 1));
        self.sheet.candidate_rules(&node.tag,
            node.attributes.get("id").map(String::as_str),
            node.attributes.get("class").map_or("", String::as_str).split_ascii_whitespace(),
            &mut self.candidates);
        let eligible = self.candidates.iter().any(|index| {
            self.subjects_filter.is_none_or(|subjects| subjects.allows(*index, node.node_id))
        });
        if !eligible { self.pruned += 1; }
        eligible
    }
}

// Plan against this immutable borrow before allocating selector contexts.
// Context for retained subjects still comes from the complete sibling row.
fn plan_probe_traversal(node: &WebCore, depth: usize, match_nodes: Option<&HashSet<u32>>, filter: &mut ProbeCandidateFilter<'_>, plan: &mut ProbeTraversal, tree_view: crate::css::matching::SelectorTreeView) -> bool {
    if depth >= MAX_CASCADE_DEPTH || !node.is_element()
        || matches!(node.tag.as_str(), "::before" | "::after") {
        return false;
    }
    let own = node.node_id != 0
        && match_nodes.is_none_or(|ids| ids.contains(&node.node_id))
        && filter.includes_subject(node);
    if own { plan.subjects.insert(node.node_id); }
    let mut descendant = false;
    for child in tree_view.child_row(node).iter() {
        descendant |= plan_probe_traversal(child, depth + 1, match_nodes, filter, plan, tree_view);
    }
    if own || descendant { plan.paths.insert(node.node_id); }
    own || descendant
}

fn ancestry_only_probe_sheet(sheet: &Stylesheet) -> bool {
    !sheet.rules.is_empty() && sheet.counter_styles.is_empty() && sheet.rules.iter().all(|rule| {
        rule.scope_selector.is_none() && rule.scope_limit_selector.is_none()
            && rule.scopes.is_empty() && rule.container_condition.is_empty()
            && rule.nested_container_conditions.is_empty() && !rule.is_slotted
            && rule.slotted_slot_selector.is_none() && rule.pseudo_element == PseudoElement::None
            && !rule.selectors.is_empty() && rule.selectors.iter().all(|selector| {
                selector.valid && selector.parts.iter().all(|part| match part {
                    SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                        | SelectorPart::Universal | SelectorPart::Attribute { .. } => true,
                    SelectorPart::Combinator(Combinator::Child | Combinator::Descendant) => true,
                    SelectorPart::PseudoClass(name) => matches!(name.as_str(),
                        "hover" | "active" | "focus" | "focus-visible"),
                    _ => false,
                })
            })
    })
}

pub(crate) struct ProbeSubjectFilter<'a> {
    // Caller proves changing-state dependencies occur only on the subject.
    pub(crate) local_rules: &'a HashSet<usize>,
    pub(crate) affected_nodes: &'a HashSet<u32>,
    pub(crate) ancestor_hover: Option<(&'a HashSet<usize>, &'a HashSet<u32>)>,
    pub(crate) context_free: bool,
}

impl ProbeSubjectFilter<'_> {
    fn allows(&self, rule: usize, node: u32) -> bool {
        if self.local_rules.contains(&rule) { return self.affected_nodes.contains(&node); }
        if let Some((rules, descendants)) = self.ancestor_hover {
            if rules.contains(&rule) { return descendants.contains(&node); }
        }
        true
    }
}

fn flatten_local_probe<'a>(
    root: &'a WebCore,
    filter: &mut ProbeCandidateFilter<'_>,
    match_nodes: Option<&HashSet<u32>>,
    out: &mut Vec<CascadeWorkItem<'a>>,
    tree_view: crate::css::matching::SelectorTreeView,
) {
    let siblings = std::sync::Arc::new(Vec::new());
    let sibling_nodes = std::sync::Arc::new(MatchSiblingNodes(Vec::new()));
    let affected = filter.subjects_filter.unwrap().affected_nodes;
    let mut pending = vec![(root, 0)];
    while let Some((node, depth)) = pending.pop() {
        if depth >= MAX_CASCADE_DEPTH || !node.is_element()
            || matches!(node.tag.as_str(), "::before" | "::after") {
            continue;
        }
        if node.node_id != 0 && match_nodes.is_none_or(|ids| ids.contains(&node.node_id)) {
            filter.subjects += 1;
            let eligible = if affected.contains(&node.node_id) {
                filter.sheet.candidate_rules(&node.tag,
                    node.attributes.get("id").map(String::as_str),
                    node.attributes.get("class").map_or("", String::as_str).split_ascii_whitespace(),
                    &mut filter.candidates);
                !filter.candidates.is_empty()
            } else { false };
            if eligible {
                out.push(CascadeWorkItem {
                    node: MatchNode(node), ancestors: Vec::new(), ancestor_nodes: Vec::new(),
                    child_index: 0, sibling_count: 1, type_child_index: 0, type_sibling_count: 1,
                    siblings: siblings.clone(), sibling_pos: 0,
                    sibling_nodes: sibling_nodes.clone(), raw_child_index: 0,
                    sharing_candidate_admission: std::sync::atomic::AtomicU8::new(0),
                    #[cfg(test)]
                    candidate_collections: std::sync::atomic::AtomicUsize::new(0),
                });
            } else { filter.pruned += 1; }
        }
        pending.extend(tree_view.child_row(node).iter().rev().map(|child| (child, depth + 1)));
    }
}

/// Pass 1: flatten the DOM tree into a work list.
/// Each element gets its ancestor chain snapshot (needed for descendant selectors).
fn flatten_tree_for_cascade<'a, const CANCELLABLE: bool>(
    node: &'a crate::types::WebCore,
    ancestors: &mut Vec<AncestorInfo>,
    ancestor_nodes: &mut Vec<MatchNode<'a>>,
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    sibling_pos: usize,
    sibling_nodes: &std::sync::Arc<MatchSiblingNodes<'a>>,
    raw_child_index: usize,
    out: &mut Vec<CascadeWorkItem<'a>>,
    match_nodes: Option<&HashSet<u32>>,
    mut candidate_filter: Option<&mut ProbeCandidateFilter<'_>>,
    cancellation: &CascadeCancellation<'_>,
    tree_view: crate::css::matching::SelectorTreeView,
    mut cursor_rows: Option<&mut HashMap<u32, PreparedChildRow>>,
) -> Result<(), CascadeCancelled> {
    cancellation.flatten_checkpoint::<CANCELLABLE>()?;
    let children = tree_view.child_row(node);
    if ancestors.len() >= MAX_CASCADE_DEPTH {
        return Ok(());
    }
    // Non-elements and pseudo-elements never match a selector.
    if !node.is_element() || node.tag == "::before" || node.tag == "::after" {
        return Ok(());
    }
    if candidate_filter.as_ref().and_then(|filter| filter.traversal.as_ref())
        .is_some_and(|plan| !plan.paths.contains(&node.node_id)) {
        return Ok(());
    }
    // Results are keyed by `node_id`; a box with no DOM node behind it has none,
    // so it is left to the apply walk to match inline.
    if node.node_id != 0 && match_nodes.is_none_or(|ids| ids.contains(&node.node_id)) {
        let eligible = candidate_filter.as_deref_mut().is_none_or(|filter| {
            if let Some(plan) = &filter.traversal {
                plan.subjects.contains(&node.node_id)
            } else {
                filter.includes_subject(node)
            }
        });
        // Do not prune traversal: non-candidates may be selector ancestors or
        // siblings of candidates, including scoped and relational selectors.
        if eligible { out.push(CascadeWorkItem {
            node: MatchNode(node),
            ancestors: ancestors.clone(),
            ancestor_nodes: ancestor_nodes.clone(),
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            siblings: siblings.clone(),
            sibling_pos,
            sibling_nodes: sibling_nodes.clone(),
            raw_child_index,
            sharing_candidate_admission: std::sync::atomic::AtomicU8::new(0),
            #[cfg(test)]
            candidate_collections: std::sync::atomic::AtomicUsize::new(0),
        }); }
    }

    // The subject's own context is already recorded. Only traversable
    // descendants need this node's ancestor snapshot and sibling prefix.
    if !children.iter().any(|child| child.is_element()
        && !matches!(child.tag.as_str(), "::before" | "::after")
        && candidate_filter.as_ref().and_then(|filter| filter.traversal.as_ref())
            .is_none_or(|plan| plan.paths.contains(&child.node_id))) {
        return Ok(());
    }

    let ancestry_only = candidate_filter.as_ref().is_some_and(|filter| filter.ancestry_only);
    ancestors.push(AncestorInfo {
        tag: node.tag.clone(),
        attributes: std::sync::Arc::new(node.attributes.clone()),
        auto_direction: super::matching::auto_direction_in_view(node, tree_view),
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        node_id: node.node_id,
        siblings: siblings.clone(),
        prev_siblings: if ancestry_only { siblings.clone() }
            else { super::matching::ancestor_sibling_fallback(siblings, child_index, &siblings[..sibling_pos]) },
    });
    ancestor_nodes.push(MatchNode(node));

    // This proof excludes sibling/positional/relational/scope selectors.
    // Keep real ancestry and element positions, but avoid constructing type
    // tables and sibling snapshots that none of these rules can observe.
    if ancestry_only {
        let count = children.iter().filter(|child| child.is_element()).count();
        let mut position = 0;
        for child in children.iter() {
            if !child.is_element() { continue; }
            flatten_tree_for_cascade::<CANCELLABLE>(child, ancestors, ancestor_nodes, position, count, 0, 1, siblings, 0, sibling_nodes, 0, out, match_nodes, candidate_filter.as_deref_mut(), cancellation, tree_view, cursor_rows.as_deref_mut())?;
            position += 1;
        }
        ancestors.pop();
        ancestor_nodes.pop();
        return Ok(());
    }

    let n_children = children.len();
    if n_children > 0 {
        let child_tags = collect_preparation::<CANCELLABLE, _, _>(children.iter(),
            cancellation, |c| sibling_type_tag(&c.tag))?;
        let mut type_running: HashMap<&str, usize> = HashMap::new();
        let type_counts = collect_preparation::<CANCELLABLE, _, _>(child_tags.iter(), cancellation,
            |tag| {
                let slot = type_running.entry(tag.as_ref()).or_insert(0);
                let idx = *slot;
                *slot += 1;
                idx
            })?;
        let type_totals = collect_preparation::<CANCELLABLE, _, _>(child_tags.iter(), cancellation,
            |tag| *type_running.get(tag.as_ref()).unwrap_or(&0))?;
        let n_elem_children = children.iter().filter(|c| c.is_element()).count();
        let mut elem_pos = 0usize;
        let elem_indices = collect_preparation::<CANCELLABLE, _, _>(children.iter(), cancellation,
            |c| {
                if !c.is_element() {
                    0
                } else {
                    let p = elem_pos;
                    elem_pos += 1;
                    p
                }
            })?;

        // Built once for the whole sibling row: `+` and `~` read a prefix of it.
        #[cfg(test)]
        record_cursor_row_work(node.node_id, n_elem_children);
        let child_siblings = std::sync::Arc::new(
            collect_preparation::<CANCELLABLE, _, _>(children.iter().filter(|c| c.is_element()),
                cancellation, SiblingInfo::from_node)?,
        );
        let child_nodes = std::sync::Arc::new(MatchSiblingNodes(children.iter().collect()));
        for (i, child) in children.iter().enumerate() {
            let (ci, ns) = if !child.is_element() {
                (i, n_children)
            } else {
                (elem_indices[i], n_elem_children)
            };
            flatten_tree_for_cascade::<CANCELLABLE>(child, ancestors, ancestor_nodes, ci, ns, type_counts[i], type_totals[i], &child_siblings, elem_indices[i], &child_nodes, i, out, match_nodes, candidate_filter.as_deref_mut(), cancellation, tree_view, cursor_rows.as_deref_mut())?;
        }
        // Cursor application changes styles, not this row's authored identities.
        // Keep only owned metadata; zero-ID rows retain canonical reconstruction.
        if let Some(rows) = cursor_rows
            && node.node_id != 0 && children.iter().all(|child| child.node_id != 0)
        {
            rows.insert(node.node_id, PreparedChildRow {
                count: n_children, element_count: n_elem_children,
                element_indices: elem_indices, type_indices: type_counts,
                type_totals, siblings: child_siblings,
                sharing_candidate_admission: vec![None; n_children],
                #[cfg(test)]
                candidate_collections: vec![0; n_children],
                child_ids: collect_preparation::<CANCELLABLE, _, _>(children.iter(),
                    cancellation, |child| child.node_id)?,
            });
        }
    }

    ancestors.pop();
    ancestor_nodes.pop();
    Ok(())
}

/// Parallel cascade: match every element's selectors off-thread, then run the
/// ordinary cascade walk with the answers already in hand.
///
/// 1. Flatten the DOM into a work list with ancestor snapshots (sequential)
/// 2. Match selectors via Rayon (parallel)
/// 3. `apply_cascade_inner` — the same walk the small-sheet path runs
pub fn apply_cascade_parallel(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
) {
    apply_cascade_parallel_with_active(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        focus_within_chain,
        &std::collections::HashSet::new(),
        target_id,
        document_url,
    );
}

pub fn apply_cascade_parallel_with_active(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
) {
    // The work items borrow `root`, so passes 1 and 2 are scoped: the immutable
    // borrow has to end before pass 3 takes the tree mutably.
    let mut match_map = match_tree_with_ancestor_nodes(
        root,
        stylesheet,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        focus_within_chain,
        active_chain,
        target_id,
        document_url,
    );

    let _apply_profile = crate::profile::span(crate::profile::Phase::CascadeApply);
    let mut ancestors: Vec<AncestorInfo> = Vec::new();
    let mut candidates_buf: Vec<usize> = Vec::new();
    let mut counters = crate::css::cascade::CounterState::default();
    let mut share_cache = crate::css::cascade::ShareCache::new();
    apply_cascade_inner(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        &mut ancestors,
        0,
        1,
        0,
        1,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        target_id,
        document_url,
        &stylesheet.variables,
        &mut candidates_buf,
        &mut counters,
        hover_chain,
        focus_within_chain,
        active_chain,
        &[],
        &Default::default(),
        &[],
        &[],
        &mut share_cache,
        Some(&mut match_map),
    );
    crate::css::cascade::resolve_document_generated_content(root, stylesheet);
}

pub(crate) fn match_tree_with_ancestor_nodes(
    root: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
) -> MatchMap {
    match_tree_with_ancestor_nodes_filtered(
        root,
        stylesheet,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        focus_within_chain,
        active_chain,
        target_id,
        document_url,
        None,
        false,
    )
}

pub(crate) fn match_tree_with_ancestor_nodes_filtered(
    root: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    match_nodes: Option<&std::collections::HashSet<u32>>,
    candidates_only: bool,
) -> MatchMap {
    prepare_cascade_match(root, stylesheet, vw, vh, match_nodes, candidates_only)
        .matches(focused_box, keyboard_focus, hover_chain, focus_within_chain,
            active_chain, target_id, document_url)
}

pub(crate) struct PreparedCascadeMatch<'a> {
    tree_view: crate::css::matching::SelectorTreeView,
    work_items: Vec<CascadeWorkItem<'a>>,
    stylesheet: &'a Stylesheet,
    // Filtered results are delta-only, not complete cascade application maps.
    subjects_filter: Option<&'a ProbeSubjectFilter<'a>>,
    media_matches: Vec<bool>,
    vw: f32,
    vh: f32,
    cursor_rows: Option<HashMap<u32, PreparedChildRow>>,
}

/// State probes may share DOM contexts while their immutable tree borrow lasts.
pub(crate) fn prepare_cascade_match<'a>(
    root: &'a WebCore,
    stylesheet: &'a Stylesheet,
    vw: f32,
    vh: f32,
    match_nodes: Option<&HashSet<u32>>,
    candidates_only: bool,
) -> PreparedCascadeMatch<'a> {
    prepare_cascade_probe(root, stylesheet, vw, vh, match_nodes, candidates_only, None)
}

pub(crate) fn prepare_cascade_match_cancellable<'a>(
    root: &'a WebCore, stylesheet: &'a Stylesheet, vw: f32, vh: f32,
    cancellation: &CascadeCancellation<'_>,
) -> Result<PreparedCascadeMatch<'a>, CascadeCancelled> {
    prepare_cascade_probe_impl::<true>(root, stylesheet, vw, vh, None, false, None, cancellation, crate::css::matching::SelectorTreeView::Raw, false)
}

pub(super) fn prepare_cascade_match_for_cursor<'a, const CANCELLABLE: bool>(
    root: &'a WebCore, stylesheet: &'a Stylesheet, vw: f32, vh: f32,
    cancellation: &CascadeCancellation<'_>,
) -> Result<PreparedCascadeMatch<'a>, CascadeCancelled> {
    prepare_cascade_probe_impl::<CANCELLABLE>(root, stylesheet, vw, vh, None, false, None,
        cancellation, crate::css::matching::SelectorTreeView::Raw, true)
}

pub(crate) fn prepare_cascade_probe<'a>(
    root: &'a WebCore,
    stylesheet: &'a Stylesheet,
    vw: f32,
    vh: f32,
    match_nodes: Option<&HashSet<u32>>,
    candidates_only: bool,
    subjects_filter: Option<&'a ProbeSubjectFilter<'a>>,
) -> PreparedCascadeMatch<'a> {
    prepare_cascade_probe_impl::<false>(root, stylesheet, vw, vh, match_nodes, candidates_only, subjects_filter, &CascadeCancellation::new(None), crate::css::matching::SelectorTreeView::Raw, false).expect("uncancelled cascade preparation")
}

pub(crate) fn prepare_cascade_probe_in_view<'a>(
    root: &'a WebCore,
    stylesheet: &'a Stylesheet,
    vw: f32,
    vh: f32,
    match_nodes: Option<&HashSet<u32>>,
    candidates_only: bool,
    subjects_filter: Option<&'a ProbeSubjectFilter<'a>>,
    tree_view: crate::css::matching::SelectorTreeView,
) -> PreparedCascadeMatch<'a> {
    prepare_cascade_probe_impl::<false>(root, stylesheet, vw, vh, match_nodes, candidates_only, subjects_filter, &CascadeCancellation::new(None), tree_view, false).expect("uncancelled cascade preparation")
}


fn prepare_cascade_probe_impl<'a, const CANCELLABLE: bool>(
    root: &'a WebCore, stylesheet: &'a Stylesheet, vw: f32, vh: f32,
    match_nodes: Option<&HashSet<u32>>, candidates_only: bool,
    subjects_filter: Option<&'a ProbeSubjectFilter<'a>>,
    cancellation: &CascadeCancellation<'_>,
    tree_view: crate::css::matching::SelectorTreeView,
    capture_cursor_rows: bool,
) -> Result<PreparedCascadeMatch<'a>, CascadeCancelled> {
    cancellation.check::<CANCELLABLE>()?;
    let _flatten_profile = crate::profile::span(crate::profile::Phase::CascadeFlatten);
    let mut work_items: Vec<CascadeWorkItem> = Vec::new();
    let mut ancestors: Vec<AncestorInfo> = Vec::new();
    let mut ancestor_nodes = Vec::new();
    let mut cursor_rows = capture_cursor_rows.then(HashMap::new);
    let no_siblings = std::sync::Arc::new(Vec::new());
    let no_sibling_nodes = std::sync::Arc::new(MatchSiblingNodes(Vec::new()));
    let mut candidate_filter = candidates_only.then(|| ProbeCandidateFilter {
        sheet: stylesheet, subjects_filter, candidates: Vec::new(), subjects: 0, pruned: 0,
        ancestry_only: subjects_filter.is_some() && ancestry_only_probe_sheet(stylesheet),
        traversal: None,
    });
    if let Some(filter) = candidate_filter.as_mut().filter(|filter|
        !stylesheet.rules.is_empty() && filter.subjects_filter.is_some_and(|subjects|
            subjects.context_free
                && (0..stylesheet.rules.len()).all(|index| subjects.local_rules.contains(&index)))) {
        flatten_local_probe(root, filter, match_nodes, &mut work_items, tree_view);
    } else {
        if let Some(filter) = candidate_filter.as_mut() {
            let mut plan = ProbeTraversal { subjects: HashSet::new(), paths: HashSet::new() };
            plan_probe_traversal(root, 0, match_nodes, filter, &mut plan, tree_view);
            filter.traversal = Some(plan);
        }
        flatten_tree_for_cascade::<CANCELLABLE>(root, &mut ancestors, &mut ancestor_nodes, 0, 1, 0, 1, &no_siblings, 0, &no_sibling_nodes, 0, &mut work_items, match_nodes, candidate_filter.as_mut(), cancellation, tree_view, cursor_rows.as_mut())?;
    }
    if let Some(filter) = &candidate_filter {
        crate::profile::record_count(crate::profile::Phase::CascadeProbeSubjects, filter.subjects);
        crate::profile::record_count(crate::profile::Phase::CascadeProbePrunedSubjects, filter.pruned);
    }

    let mut media_cache = HashMap::new();
    let media_matches = collect_preparation::<CANCELLABLE, _, _>(stylesheet.rules.iter(), cancellation,
        |rule| {
            let condition = &rule.media_condition;
            condition.is_empty()
                || *media_cache
                    .entry(condition)
                    .or_insert_with(|| stylesheet.media_matches(condition, vw, vh))
        })?;
    cancellation.check::<CANCELLABLE>()?;
    Ok(PreparedCascadeMatch { tree_view, work_items, stylesheet, subjects_filter, media_matches, vw, vh, cursor_rows })
}

fn has_match_cache_enabled() -> bool {
    static CACHE_DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !*CACHE_DISABLED.get_or_init(||
        std::env::var("WEBCORE_DISABLE_HAS_CACHE").as_deref() == Ok("1"))
}

struct CascadeMatchInputs<'a> {
    focused_box: u32,
    keyboard_focus: bool,
    hover: &'a HashSet<u32>,
    focus: &'a HashSet<u32>,
    active: &'a HashSet<u32>,
    target: u32,
    url: &'a str,
    rule_filter: Option<&'a (dyn Fn(usize, u32) -> bool + Sync)>,
}

// Only batching/error transport differs between policies. Subject context and
// the canonical selector matcher stay in one place for normal and diagnostics.
fn match_cascade_subject<'a, const DIAGNOSTICS: bool, const CANCELLABLE: bool>(
    item: &CascadeWorkItem<'a>, prepared: &PreparedCascadeMatch<'a>,
    inputs: &CascadeMatchInputs<'_>, candidates: &mut Vec<usize>,
    ancestor_nodes: &mut Vec<&'a WebCore>, diagnostics: Option<&mut RuleMatchDiagnostics>,
    cancellation: &CascadeCancellation<'_>,
) -> (u32, MatchSets) {
    ancestor_nodes.clear();
    ancestor_nodes.extend(item.ancestor_nodes.iter().map(|node| node.0));
    let sets = crate::css::cascade::match_rules_with_diagnostics_in_view::<DIAGNOSTICS>(item.node.0, prepared.stylesheet, &item.ancestors, ancestor_nodes, item.child_index, item.sibling_count, item.type_child_index, item.type_sibling_count, prepared.vw, prepared.vh, inputs.focused_box, inputs.keyboard_focus, inputs.hover, inputs.focus, inputs.active, inputs.target, inputs.url, &item.siblings[..item.sibling_pos], &item.siblings, &item.siblings[item.sibling_pos.saturating_add(1).min(item.siblings.len())..], item.sibling_nodes.0.get(item.raw_child_index + 1..).unwrap_or(&[]), candidates, Some(&prepared.media_matches), diagnostics, inputs.rule_filter, prepared.tree_view);
    if prepared.cursor_rows.is_some() && item.ancestors.last().is_some_and(|parent|
        crate::css::cascade::child_can_request_sharing(item.node.0, parent.node_id,
            inputs.hover, inputs.active))
    {
        // The canonical matcher leaves its complete indexed candidates intact,
        // including rules excluded by media/CQ or selector matching.
        let admission = crate::css::cascade::candidate_rules_allow_child_sharing(prepared.stylesheet, candidates);
        item.sharing_candidate_admission.store(if admission { 2 } else { 1 }, Ordering::Relaxed);
        #[cfg(test)]
        item.candidate_collections.fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(test)]
    if CANCELLABLE { cancellation.matched_subject(); }
    #[cfg(not(test))]
    let _ = cancellation;
    (item.node.0.node_id, sets)
}

impl PreparedCascadeMatch<'_> {
    pub(super) fn into_cursor_rows(mut self) -> HashMap<u32, PreparedChildRow> {
        if let Some(rows) = &mut self.cursor_rows {
            for item in &self.work_items {
                let admission = match item.sharing_candidate_admission.load(Ordering::Relaxed) {
                    1 => Some(false), 2 => Some(true), _ => continue,
                };
                if let Some(parent) = item.ancestors.last()
                    && let Some(row) = rows.get_mut(&parent.node_id)
                    && row.child_ids.get(item.raw_child_index) == Some(&item.node.0.node_id)
                {
                    row.sharing_candidate_admission[item.raw_child_index] = admission;
                    #[cfg(test)]
                    { row.candidate_collections[item.raw_child_index] = item.candidate_collections.load(Ordering::Relaxed); }
                }
            }
        }
        self.cursor_rows.unwrap_or_default()
    }

    pub(crate) fn matches(
        &self,
        focused_box: u32,
        keyboard_focus: bool,
        hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>,
        active_chain: &HashSet<u32>,
        target_id: u32,
        document_url: &str,
    ) -> MatchMap {
        self.matches_with_cache(focused_box, keyboard_focus, hover_chain, focus_within_chain,
            active_chain, target_id, document_url, has_match_cache_enabled())
    }

    pub(crate) fn matches_cancellable(
        &self, focused_box: u32, keyboard_focus: bool, hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
        target_id: u32, document_url: &str, cancellation: &CascadeCancellation<'_>,
    ) -> Result<MatchMap, CascadeCancelled> {
        self.matches_with_cache_cancellable(focused_box, keyboard_focus, hover_chain,
            focus_within_chain, active_chain, target_id, document_url,
            has_match_cache_enabled(), cancellation)
    }

    fn matches_with_cache(
        &self,
        focused_box: u32,
        keyboard_focus: bool,
        hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>,
        active_chain: &HashSet<u32>,
        target_id: u32,
        document_url: &str,
        cache_enabled: bool,
    ) -> MatchMap {
        self.matches_with_cache_impl::<false>(focused_box, keyboard_focus, hover_chain,
            focus_within_chain, active_chain, target_id, document_url, cache_enabled,
            &CascadeCancellation::new(None)).expect("uncancelled cascade matching")
    }

    fn matches_with_cache_cancellable(
        &self, focused_box: u32, keyboard_focus: bool, hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
        target_id: u32, document_url: &str, cache_enabled: bool,
        cancellation: &CascadeCancellation<'_>,
    ) -> Result<MatchMap, CascadeCancelled> {
        self.matches_with_cache_impl::<true>(focused_box, keyboard_focus, hover_chain,
            focus_within_chain, active_chain, target_id, document_url, cache_enabled, cancellation)
    }

    fn matches_with_cache_impl<const CANCELLABLE: bool>(
        &self, focused_box: u32, keyboard_focus: bool, hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
        target_id: u32, document_url: &str, cache_enabled: bool,
        cancellation: &CascadeCancellation<'_>,
    ) -> Result<MatchMap, CascadeCancelled> {
        cancellation.check::<CANCELLABLE>()?;
        let stylesheet = self.stylesheet;
        let profile_epoch = crate::profile::is_enabled().then(crate::profile::epoch);
        let diagnose_rules = profile_epoch.is_some()
            && std::env::var("WEBCORE_PROFILE_CASCADE_RULES").as_deref() == Ok("1");
        let match_started = profile_epoch.map(|_| std::time::Instant::now());
        let allows = |rule, node| self.subjects_filter.unwrap().allows(rule, node);
        let rule_filter = self.subjects_filter.map(|_| &allows as &(dyn Fn(usize, u32) -> bool + Sync));
        let inputs = CascadeMatchInputs { focused_box, keyboard_focus, hover: hover_chain,
            focus: focus_within_chain, active: active_chain, target: target_id, url: document_url, rule_filter };
        let (matches, diagnostics) = if diagnose_rules {
            let (matches, diagnostics) = self.matches_with_rule_diagnostics_impl::<CANCELLABLE>(
                focused_box, keyboard_focus, hover_chain, focus_within_chain,
                active_chain, target_id, document_url, cache_enabled, cancellation,
            )?;
            (matches, Some(diagnostics))
        } else {
            let parallel_jobs = rayon::current_num_threads().saturating_mul(8).max(1);
            let batch_size = self.work_items.len().div_ceil(parallel_jobs).clamp(1, 64);
            let matches = if CANCELLABLE { self.work_items
                .par_chunks(batch_size)
                .flat_map_iter(|items| super::matching::with_has_match_cache_enabled(cache_enabled, || {
                    if let Err(cancelled) = cancellation.check::<CANCELLABLE>() { return vec![Err(cancelled)]; }
                    let mut candidates_buf = Vec::<usize>::new();
                    let mut ancestor_nodes = Vec::new();
                    let mut results = Vec::with_capacity(items.len());
                    for item in items {
                        if let Err(cancelled) = cancellation.check::<CANCELLABLE>() {
                            results.push(Err(cancelled));
                            break;
                        }
                        results.push(Ok(match_cascade_subject::<false, CANCELLABLE>(item, self,
                            &inputs, &mut candidates_buf, &mut ancestor_nodes, None, cancellation)));
                    }
                    results
                }))
                .collect::<Result<MatchMap, CascadeCancelled>>()?
            } else {
                self.work_items.par_chunks(batch_size).flat_map_iter(|items|
                    super::matching::with_has_match_cache_enabled(cache_enabled, || {
                        let mut candidates = Vec::new();
                        let mut ancestor_nodes = Vec::new();
                        items.iter().map(|item| match_cascade_subject::<false, CANCELLABLE>(
                            item, self, &inputs, &mut candidates, &mut ancestor_nodes, None, cancellation,
                        )).collect::<Vec<_>>()
                    })
                ).collect::<MatchMap>()
            };
            cancellation.check::<CANCELLABLE>()?;
            (matches, None)
        };
        let match_elapsed = match_started.map(|started| started.elapsed()).unwrap_or_default();
        if match_started.is_some() {
            crate::profile::record(crate::profile::Phase::CascadeMatch, match_elapsed);
        }
        if let Some(epoch) = profile_epoch
            && match_elapsed >= std::time::Duration::from_millis(1)
        {
            crate::profile::record_resource_for(
                epoch,
                "cascade-match",
                &format!("{document_url} nodes:{} rules:{}",
                    self.work_items.len(), stylesheet.rules.len()),
                "parallel-match",
                0,
                match_elapsed,
            );
        }
        if let (Some(epoch), Some(diagnostics)) = (profile_epoch, diagnostics) {
            diagnostics.record(epoch, document_url, stylesheet);
        }
        cancellation.check::<CANCELLABLE>()?;
        Ok(matches)
    }

    /// Diagnostics use at most 32 jobs, each with a 65,536-rule counter prefix.
    /// At the limit, job counters plus the merged counters occupy at most 33 MiB.
    /// They die with this pass; no DOM references/results enter the profile store.
    /// This changes diagnostic scheduling and adds two clock reads per attempt,
    /// so summed elapsed times include preemption and are not pass wall time.
    #[cfg(test)]
    fn matches_with_rule_diagnostics(
        &self,
        focused_box: u32,
        keyboard_focus: bool,
        hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>,
        active_chain: &HashSet<u32>,
        target_id: u32,
        document_url: &str,
        cache_enabled: bool,
    ) -> (MatchMap, RuleMatchDiagnostics) {
        self.matches_with_rule_diagnostics_impl::<false>(focused_box, keyboard_focus,
            hover_chain, focus_within_chain, active_chain, target_id, document_url,
            cache_enabled, &CascadeCancellation::new(None)).expect("uncancelled cascade diagnostics")
    }

    #[cfg(test)]
    fn matches_with_rule_diagnostics_cancellable(
        &self, focused_box: u32, keyboard_focus: bool, hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
        target_id: u32, document_url: &str, cache_enabled: bool,
        cancellation: &CascadeCancellation<'_>,
    ) -> Result<(MatchMap, RuleMatchDiagnostics), CascadeCancelled> {
        self.matches_with_rule_diagnostics_impl::<true>(focused_box, keyboard_focus,
            hover_chain, focus_within_chain, active_chain, target_id, document_url, cache_enabled, cancellation)
    }

    fn matches_with_rule_diagnostics_impl<const CANCELLABLE: bool>(
        &self, focused_box: u32, keyboard_focus: bool, hover_chain: &HashSet<u32>,
        focus_within_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
        target_id: u32, document_url: &str, cache_enabled: bool,
        cancellation: &CascadeCancellation<'_>,
    ) -> Result<(MatchMap, RuleMatchDiagnostics), CascadeCancelled> {
        cancellation.check::<CANCELLABLE>()?;
        let allows = |rule, node| self.subjects_filter.unwrap().allows(rule, node);
        let rule_filter = self.subjects_filter.map(|_| &allows as &(dyn Fn(usize, u32) -> bool + Sync));
        let inputs = CascadeMatchInputs { focused_box, keyboard_focus, hover: hover_chain,
            focus: focus_within_chain, active: active_chain, target: target_id, url: document_url, rule_filter };
        let jobs = rayon::current_num_threads().clamp(1, 32);
        let chunk_size = self.work_items.len().div_ceil(jobs).max(1);
        let batches = if CANCELLABLE { self.work_items.par_chunks(chunk_size).map(|items| super::matching::with_has_match_cache_enabled(cache_enabled, || {
            cancellation.check::<CANCELLABLE>()?;
            let mut candidates = Vec::new();
            let mut ancestor_nodes = Vec::new();
            let mut diagnostics = RuleMatchDiagnostics::new(self.stylesheet.rules.len());
            let matches: MatchMap = items.iter().map(|item| {
                cancellation.check::<CANCELLABLE>()?;
                Ok(match_cascade_subject::<true, CANCELLABLE>(item, self, &inputs,
                    &mut candidates, &mut ancestor_nodes, Some(&mut diagnostics), cancellation))
            }).collect::<Result<_, CascadeCancelled>>()?;
            Ok((matches, diagnostics))
        })).collect::<Result<Vec<_>, CascadeCancelled>>()?
        } else {
            self.work_items.par_chunks(chunk_size).map(|items|
                super::matching::with_has_match_cache_enabled(cache_enabled, || {
                    let mut candidates = Vec::new();
                    let mut ancestor_nodes = Vec::new();
                    let mut diagnostics = RuleMatchDiagnostics::new(self.stylesheet.rules.len());
                    let matches = items.iter().map(|item| match_cascade_subject::<true, CANCELLABLE>(
                        item, self, &inputs, &mut candidates, &mut ancestor_nodes, Some(&mut diagnostics), cancellation,
                    )).collect::<MatchMap>();
                    (matches, diagnostics)
                })
            ).collect::<Vec<_>>()
        };
        cancellation.check::<CANCELLABLE>()?;
        let mut matches = MatchMap::default();
        let mut diagnostics = RuleMatchDiagnostics::new(self.stylesheet.rules.len());
        for (batch, costs) in batches {
            cancellation.check::<CANCELLABLE>()?;
            matches.extend(batch);
            diagnostics.merge(&costs);
        }
        Ok((matches, diagnostics))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancellation_fixture() -> Document {
        let nodes = (0..256).map(|index| format!(
            "<section class=row><input id=input-{index} type=checkbox checked><span class=leaf>{index}</span></section>"
        )).collect::<String>();
        crate::parse_html(&format!("<main class=owner>{nodes}</main>"))
    }

    #[test]
    fn cascade_specialization_plain_has_zero_checks_and_exact_map_parity() {
        let doc = cancellation_fixture();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner .leaf{color:red}.row:has(input:checked)>.leaf::before{content:'x'}input:checked+.leaf{font-weight:700}");
        sheet.rebuild_index();
        let flag = AtomicBool::new(true);
        let probe = CancellationProbe { cancel_flatten_at: Some(1), cancel_match_at: Some(1), ..Default::default() };
        let cancellation = CascadeCancellation { flag: Some(&flag), probe: Some(&probe) };
        let prepared = prepare_cascade_probe_impl::<false>(&doc.root, &sheet, 400.0, 300.0, None, false, None, &cancellation, crate::css::matching::SelectorTreeView::Raw, false).unwrap();
        let empty = HashSet::new();
        let expected = prepared.matches(0, false, &empty, &empty, &empty, 0, "");
        for cache in [false, true] {
            let actual = prepared.matches_with_cache_impl::<false>(0, false,
                &empty, &empty, &empty, 0, "", cache, &cancellation).unwrap();
            let (diagnosed, _) = prepared.matches_with_rule_diagnostics_impl::<false>(0, false,
                &empty, &empty, &empty, 0, "", cache, &cancellation).unwrap();
            for map in [&actual, &diagnosed] {
                assert_eq!(map.len(), expected.len());
                for (id, sets) in &expected {
                    assert!(crate::css::cascade_incremental::match_sets_equal(sets, &map[id]), "node={id}");
                }
            }
        }
        assert!(expected.values().any(|sets| !sets.before_matched.is_empty()));
        assert_eq!(probe.flag_checks.load(Ordering::Relaxed), 0);
        assert_eq!(probe.flatten_visits.load(Ordering::Relaxed), 0);
        assert_eq!(probe.match_visits.load(Ordering::Relaxed), 0);
        flag.store(false, Ordering::Release);
        let active_probe = CancellationProbe::default();
        let active = CascadeCancellation { flag: Some(&flag), probe: Some(&active_probe) };
        let actual = prepared.matches_with_cache_impl::<true>(0, false,
            &empty, &empty, &empty, 0, "", true, &active).unwrap();
        assert_eq!(active_probe.match_visits.load(Ordering::Relaxed), expected.len());
        assert!(active_probe.flag_checks.load(Ordering::Relaxed) >= expected.len());
        assert_eq!(actual.len(), expected.len());
        for (id, sets) in &expected {
            assert!(crate::css::cascade_incremental::match_sets_equal(sets, &actual[id]));
        }
    }

    #[test]
    fn cascade_cancellation_pre_cancelled_has_zero_flatten_and_match_visits() {
        let doc = cancellation_fixture();
        let flag = AtomicBool::new(true);
        let probe = CancellationProbe::default();
        let cancellation = CascadeCancellation { flag: Some(&flag), probe: Some(&probe) };
        assert_eq!(prepare_cascade_match_cancellable(&doc.root, &doc.stylesheet,
            400.0, 300.0, &cancellation).err(), Some(CascadeCancelled));
        let prepared = prepare_cascade_match(&doc.root, &doc.stylesheet, 400.0, 300.0, None, false);
        let empty = HashSet::new();
        assert_eq!(prepared.matches_cancellable(0, false, &empty, &empty, &empty,
            0, "", &cancellation).err(), Some(CascadeCancelled));
        assert_eq!(probe.flatten_visits.load(Ordering::Relaxed), 0);
        assert_eq!(probe.match_visits.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn cascade_cancellation_during_flatten_returns_no_prepared_prefix() {
        let doc = cancellation_fixture();
        for limit in [1, 7, 64] {
            let flag = AtomicBool::new(false);
            let probe = CancellationProbe { cancel_flatten_at: Some(limit), ..Default::default() };
            let cancellation = CascadeCancellation { flag: Some(&flag), probe: Some(&probe) };
            assert_eq!(prepare_cascade_match_cancellable(&doc.root, &doc.stylesheet,
                400.0, 300.0, &cancellation).err(), Some(CascadeCancelled));
            assert_eq!(probe.flatten_visits.load(Ordering::Relaxed), limit);
            assert_eq!(probe.match_visits.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn cascade_cancellation_during_matching_bounds_subjects_and_rejects_partial_maps() {
        let doc = cancellation_fixture();
        let prepared = prepare_cascade_match(&doc.root, &doc.stylesheet, 400.0, 300.0, None, false);
        let empty = HashSet::new();
        for threads in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            for diagnostics in [false, true] {
                let flag = AtomicBool::new(false);
                let probe = CancellationProbe { cancel_match_at: Some(7), ..Default::default() };
                let cancellation = CascadeCancellation { flag: Some(&flag), probe: Some(&probe) };
                let result = pool.install(|| {
                    if diagnostics {
                        prepared.matches_with_rule_diagnostics_cancellable(0, false,
                            &empty, &empty, &empty, 0, "", true, &cancellation).map(|(matches, _)| matches)
                    } else {
                        prepared.matches_with_cache_cancellable(0, false,
                            &empty, &empty, &empty, 0, "", true, &cancellation)
                    }
                });
                assert_eq!(result.err(), Some(CascadeCancelled), "threads={threads} diagnostics={diagnostics}");
                let visits = probe.match_visits.load(Ordering::Relaxed);
                assert!((7..=7 + threads - 1).contains(&visits), "visits={visits} threads={threads}");
                assert!(visits < prepared.work_items.len() / 8);
            }
        }
    }

    #[test]
    fn cascade_cancellation_uninterrupted_preserves_complete_context_maps() {
        let doc = cancellation_fixture();
        for css in [
            ".owner .leaf{color:red}.row:nth-child(odd)>.leaf{background:blue}",
            "input:checked + .leaf{color:green}.row:has(input:checked) .leaf{font-weight:700}",
            "@scope (.owner){.row + .row .leaf::before{content:'badge'}}.row:nth-child(2 of :has(input:checked)) .leaf{color:red}",
            "@media(min-width:300px){.leaf{color:purple}}.row:focus-within .leaf{background:red}.row:hover .leaf{outline-color:blue}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            let flag = AtomicBool::new(false);
            let probe = CancellationProbe::default();
            let cancellation = CascadeCancellation { flag: Some(&flag), probe: Some(&probe) };
            let prepared = prepare_cascade_match_cancellable(&doc.root, &sheet,
                400.0, 300.0, &cancellation).unwrap();
            let empty = HashSet::new();
            let focused = doc.get_element_by_id("input-1").unwrap();
            let chain = build_hover_chain(&doc.root, focused);
            let expected = match_tree_with_ancestor_nodes(&doc.root, &sheet,
                400.0, 300.0, focused, true, &chain, &chain, &empty, 0, "");
            for cache in [false, true] {
                let actual = prepared.matches_with_cache_cancellable(focused, true,
                    &chain, &chain, &empty, 0, "", cache, &cancellation).unwrap();
                assert_eq!(actual.len(), expected.len(), "{css}");
                assert!(actual.values().any(|sets| !sets.matched.is_empty()
                    || !sets.hover_matched.is_empty() || !sets.before_matched.is_empty()), "fixture must match: {css}");
                for (id, sets) in &expected {
                    assert!(crate::css::cascade_incremental::match_sets_equal(sets, &actual[id]), "{css} node={id}");
                }
                let (diagnosed, _) = prepared.matches_with_rule_diagnostics_cancellable(focused, true,
                    &chain, &chain, &empty, 0, "", cache, &cancellation).unwrap();
                assert_eq!(diagnosed.len(), expected.len());
                for (id, sets) in &expected {
                    assert!(crate::css::cascade_incremental::match_sets_equal(sets, &diagnosed[id]), "diagnostics {css} node={id}");
                }
            }
            assert!(!flag.load(Ordering::Acquire));
        }
    }

    #[test]
    fn ancestor_sibling_fallback_shares_complete_rows_and_keeps_partial_context() {
        let row = std::sync::Arc::new(vec![
            SiblingInfo { tag: "input".into(), checkedness: true, ..Default::default() },
            SiblingInfo { tag: "section".into(), ..Default::default() },
        ]);
        for index in 0..=row.len() {
            let fallback = super::super::matching::ancestor_sibling_fallback(&row, index, &row[..index]);
            assert!(std::sync::Arc::ptr_eq(&fallback, &row));
        }
        let missing = std::sync::Arc::new(Vec::new());
        let fallback = super::super::matching::ancestor_sibling_fallback(&missing, 1, &row[..1]);
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].tag, "input");
        assert!(fallback[0].checkedness);
    }

    #[test]
    fn ancestor_sibling_fallback_preserves_legacy_match_maps() {
        let doc = crate::parse_html("<main class=owner><input type=checkbox checked>text<section class=row><span class=leaf></span></section><!-- gap --><section class=row><span class=leaf></span></section><section class=row><span class=leaf></span></section></main>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("input:checked + section .leaf{color:red}input:checked ~ section .leaf{background:blue}section:nth-child(3) > .leaf{border-color:green}section:has(+section .leaf) > .leaf{font-weight:700}.owner:has(input:checked) .leaf{color:purple}@scope (.owner){section ~ section > .leaf::before{content:'scoped'}}");
        sheet.rebuild_index();
        let mut prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
        assert!(prepared.work_items.iter().flat_map(|item| &item.ancestors)
            .any(|ancestor| ancestor.child_index > 0 && std::sync::Arc::ptr_eq(&ancestor.siblings, &ancestor.prev_siblings)));
        let none = HashSet::new();
        let actual = prepared.matches(0, false, &none, &none, &none, 0, "");
        assert!(actual.values().any(|sets| !sets.before_matched.is_empty()));
        for item in &mut prepared.work_items {
            for ancestor in &mut item.ancestors {
                if let Some(previous) = ancestor.siblings.get(..ancestor.child_index) {
                    ancestor.prev_siblings = std::sync::Arc::new(previous.to_vec());
                }
            }
        }
        let legacy = prepared.matches(0, false, &none, &none, &none, 0, "");
        assert_eq!(actual.len(), legacy.len());
        for (id, sets) in &actual {
            assert!(crate::css::cascade_incremental::match_sets_equal(sets, &legacy[id]), "node {id}");
        }
    }

    #[test]
    #[ignore = "release-only alternating ancestor sibling storage benchmark"]
    fn ancestor_sibling_fallback_release_benchmark() {
        use std::hint::black_box;
        let row = std::sync::Arc::new((0..512).map(|index| {
            let mut node = WebCore::new("section");
            node.node_id = index + 1;
            node.attributes.insert("class", "row");
            node.attributes.insert("title", "Retained sibling state");
            SiblingInfo::from_node(&node)
        }).collect::<Vec<_>>());
        let mut full_times = Vec::new();
        let mut shared_times = Vec::new();
        for trial in 0..10 {
            for shared in if trial % 2 == 0 { [false, true] } else { [true, false] } {
                let started = std::time::Instant::now();
                let prefixes = (0..row.len()).map(|index| {
                    if shared { super::super::matching::ancestor_sibling_fallback(black_box(&row), index, &row[..index]) }
                    else { std::sync::Arc::new(black_box(&row[..index]).to_vec()) }
                }).collect::<Vec<_>>();
                black_box(&prefixes);
                drop(prefixes);
                if trial >= 2 {
                    let times = if shared { &mut shared_times } else { &mut full_times };
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
        }
        full_times.sort_by(f64::total_cmp);
        shared_times.sort_by(f64::total_cmp);
        let full = (full_times[3] + full_times[4]) / 2.0;
        let shared = (shared_times[3] + shared_times[4]) / 2.0;
        eprintln!("ancestor sibling prepare+drop: old_ms={full:.4} shared_ms={shared:.4} eliminated_sibling_copies={}", row.len() * (row.len() - 1) / 2);
    }

    fn fresh_scratch_matches(
        prepared: &PreparedCascadeMatch<'_>,
        focused: u32,
        keyboard: bool,
        hover: &HashSet<u32>,
        focus: &HashSet<u32>,
        active: &HashSet<u32>,
        target: u32,
    ) -> MatchMap {
        prepared.work_items.iter().map(|item| {
            let mut candidates = Vec::new();
            let ancestors: Vec<_> = item.ancestor_nodes.iter().map(|node| node.0).collect();
            let sets = match_rules(
                item.node.0, prepared.stylesheet, &item.ancestors, &ancestors,
                item.child_index, item.sibling_count, item.type_child_index,
                item.type_sibling_count, prepared.vw, prepared.vh, focused, keyboard,
                hover, focus, active, target, "https://example.test/#edit",
                &item.siblings[..item.sibling_pos], &item.siblings,
                &item.siblings[item.sibling_pos.saturating_add(1).min(item.siblings.len())..],
                item.sibling_nodes.0.get(item.raw_child_index + 1..).unwrap_or(&[]),
                &mut candidates, Some(&prepared.media_matches),
            );
            (item.node.0.node_id, sets)
        }).collect()
    }

    fn assert_scratch_match_parity(
        prepared: &PreparedCascadeMatch<'_>, focused: u32, keyboard: bool,
        hover: &HashSet<u32>, focus: &HashSet<u32>, active: &HashSet<u32>, target: u32,
    ) -> MatchMap {
        let expected = fresh_scratch_matches(prepared, focused, keyboard, hover, focus, active, target);
        let actual = prepared.matches(focused, keyboard, hover, focus, active, target,
            "https://example.test/#edit");
        assert_eq!(expected.len(), actual.len());
        for (id, sets) in &expected {
            assert!(crate::css::cascade_incremental::match_sets_equal(sets, &actual[id]),
                "fresh and reused scratch must preserve every match bucket for {id}");
        }
        actual
    }

    #[test]
    fn relational_cache_preserves_matches_across_nodes_and_state_probes() {
        let mut doc = crate::parse_html("<main class=owner id=owner><input id=edit type=checkbox checked><section id=first><span class=badge></span><i></i></section><section id=second><span class=other></span><i></i></section><section id=last></section></main>");
        let edit = doc.get_element_by_id("edit").unwrap();
        let owner = doc.get_element_by_id("owner").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:has(input:checked) section{color:red}.owner:has(input:hover) i{color:blue}.owner:has(input:focus) i{color:green}section:has(>.badge){color:orange}section:has(+section .other){color:purple}section:has(~section:empty){color:black}section:not(:has(.missing)){background:red}section:is(:has(.badge),:has(.other))::before{content:'badge'}section:where(:has(.badge)){border:1px solid}section:nth-child(1 of :has(.badge)){color:cyan}@scope (.owner){section:has(.badge){color:magenta}}");
        sheet.rebuild_index();
        for checked in [true, false] {
            doc.find_webcore_mut(edit).unwrap().checkedness = checked;
            let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
            for id in [0, edit, owner] {
                let chain = build_hover_chain(&doc.root, id);
                assert_scratch_match_parity(&prepared, id, true, &chain, &chain, &chain, id);
            }
        }
    }

    #[test]
    fn mutability_selector_parallel_matching_keeps_ancestor_state() {
        let doc = crate::parse_html("<div contenteditable=true><span id=editable class=item>Editable</span></div><div contenteditable=false><span id=readonly class=item>Read only</span></div>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".item:read-write{color:blue}.item:read-only{color:red}");
        sheet.rebuild_index();
        let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
        let none = HashSet::new();
        let matches = assert_scratch_match_parity(&prepared, 0, false, &none, &none, &none, 0);
        for (id, rule) in [("editable", 0), ("readonly", 1)] {
            let id = doc.get_element_by_id(id).unwrap();
            assert_eq!(matches[&id].matched.len(), 1);
            assert_eq!(matches[&id].matched[0].1, rule);
        }
    }

    #[test]
    fn class_token_boundaries_match_parallel_and_serial_candidates() {
        let doc = crate::parse_html("<section class='alpha&#160;beta'><span id=child>Child</span></section><span id=single class='alpha&#160;beta'>Single</span>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".alpha,.beta{color:red}.alpha\\a0 beta{color:green}.alpha\\a0 beta>span{color:blue}");
        sheet.rebuild_index();
        let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
        let none = HashSet::new();
        let matches = assert_scratch_match_parity(&prepared, 0, false, &none, &none, &none, 0);
        for (id, rule) in [("child", 3), ("single", 2)] {
            let id = doc.get_element_by_id(id).unwrap();
            assert_eq!(matches[&id].matched.len(), 1);
            assert_eq!(matches[&id].matched[0].1, rule);
        }
    }

    #[test]
    fn relational_cache_forward_siblings_are_independent_of_priming_and_batch_boundaries() {
        for padding in [0, 61, 62, 63, 64, 65] {
            let doc = crate::parse_html(&format!("<main>{}<section id=a></section><section id=b><span class=badge></span></section><section id=c></section></main>", "<i></i>".repeat(padding)));
            let b = doc.get_element_by_id("b").unwrap();
            for reverse in [false, true] {
                let mut sheet = Stylesheet::default();
                let prime = "#a:has(+ #b){color:red}";
                let dependent = "#a:has(+ #b) + #b{background:green}";
                sheet.parse_and_add_author(&if reverse { format!("{dependent}{prime}") } else { format!("{prime}{dependent}") });
                sheet.parse_and_add_author("section:nth-child(2 of :has(+section)){color:blue}section:nth-last-child(2 of :has(~section)){color:orange}");
                sheet.rebuild_index();
                let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
                let none = HashSet::new();
                let actual = assert_scratch_match_parity(&prepared, 0, false, &none, &none, &none, 0);
                let dependent_index = usize::from(!reverse);
                assert!(actual[&b].matched.iter().any(|(_, index, _)| *index == dependent_index),
                    "forward sibling relation must match without priming: padding={padding} reverse={reverse}");
            }
        }
    }

    #[test]
    #[ignore = "manual same-process relational-cache A/B benchmark"]
    fn benchmark_relational_cache_gmail() {
        let html = std::fs::read_to_string("websites/gmailjs.html").unwrap();
        let doc = crate::parse_html(&html);
        let sheet = &doc.stylesheet;
        let prepared = prepare_cascade_match(&doc.root, sheet, 1280.0, 740.0, None, false);
        assert!(prepared.work_items.len() > 1000);
        assert!(sheet.rules.len() > 10000);
        let none = HashSet::new();
        let mut cached_times = Vec::new();
        let mut uncached_times = Vec::new();
        for round in 0..7 {
            let order = if round % 2 == 0 { [false, true] } else { [true, false] };
            let mut results = Vec::new();
            for cache in order {
                let start = std::time::Instant::now();
                let matches = prepared.matches_with_cache(0, false, &none, &none, &none, 0, "", cache);
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                if round != 0 { if cache { cached_times.push(ms); } else { uncached_times.push(ms); } }
                results.push(matches);
            }
            assert_eq!(results[0].len(), results[1].len());
            for (id, sets) in &results[0] {
                assert!(crate::css::cascade_incremental::match_sets_equal(sets, &results[1][id]));
            }
        }
        cached_times.sort_by(f64::total_cmp);
        uncached_times.sort_by(f64::total_cmp);
        eprintln!("gmail nodes={} rules={} cache_ms={cached_times:?} uncached_ms={uncached_times:?}", prepared.work_items.len(), sheet.rules.len());
    }

    #[test]
    fn parallel_rule_match_diagnostics_empty_pass_has_no_attempts() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("*{color:red}");
        sheet.rebuild_index();
        let prepared = PreparedCascadeMatch {
            tree_view: crate::css::matching::SelectorTreeView::Raw,
            work_items: Vec::new(), stylesheet: &sheet,
            subjects_filter: None,
            cursor_rows: None,
            media_matches: vec![true; sheet.rules.len()], vw: 400.0, vh: 300.0,
        };
        let none = HashSet::new();
        let (matches, diagnostics) = prepared.matches_with_rule_diagnostics(
            0, false, &none, &none, &none, 0, "https://example.test/empty", true);
        assert!(matches.is_empty());
        assert_eq!(diagnostics.counts(), vec![0; sheet.rules.len()]);
    }

    #[test]
    fn parallel_rule_match_diagnostics_preserve_buckets_and_aggregate_attempts() {
        let doc = crate::parse_html("<main class=owner><input id=edit type=checkbox checked><section><span class=target>Text</span><span class=target></span></section><span class=target></span></main>");
        let edit = doc.get_element_by_id("edit").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:has(input:checked) .target{color:red}.target:hover{color:orange}.target:not(:hover){color:blue}.target:active{color:green}.target:visited{color:purple}.target::before{content:'before'}.target::after{content:'after'}.target::selection{color:red}.target:has(.missing){color:red}.target:nth-child(2){color:red}@scope (.missing){.target{color:red}}@media (min-width:2000px){.target{color:red}}@container (min-width:1px){.target{color:red}}input:focus-visible{color:red}#edit:target{color:red}");
        sheet.rebuild_index();
        let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
        let mut expected_counts = vec![0; sheet.rules.len()];
        let mut candidates = Vec::new();
        for item in &prepared.work_items {
            let node = item.node.0;
            sheet.candidate_rules(&node.tag, node.attributes.get("id").map(String::as_str),
                node.attributes.get("class").map(String::as_str).unwrap_or("").split_ascii_whitespace(),
                &mut candidates);
            for &idx in &candidates {
                if prepared.media_matches[idx] && sheet.rules[idx].container_condition.is_empty() {
                    expected_counts[idx] += 1;
                }
            }
        }
        assert!(sheet.rules.iter().enumerate().any(|(idx, rule)|
            !rule.scopes.is_empty() && expected_counts[idx] > 0));
        assert!(sheet.rules.iter().enumerate().any(|(idx, rule)|
            !rule.media_condition.is_empty() && expected_counts[idx] == 0));
        let chain = build_hover_chain(&doc.root, edit);
        let none = HashSet::new();
        for threads in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| {
                for interacting in [false, true, false] {
                    let state = if interacting { &chain } else { &none };
                    let focused = if interacting { edit } else { 0 };
                    let expected = fresh_scratch_matches(&prepared, focused, interacting,
                        state, state, state, focused);
                    let (actual, diagnostics) = prepared.matches_with_rule_diagnostics(
                        focused, interacting, state, state, state, focused,
                        "https://example.test/#edit", true);
                    assert_eq!(actual.len(), expected.len());
                    for (id, sets) in &expected {
                        assert!(crate::css::cascade_incremental::match_sets_equal(sets, &actual[id]),
                            "diagnostics must preserve all match buckets for {id}");
                    }
                    assert_eq!(diagnostics.counts(), expected_counts,
                        "counts include scope/selector failures but exclude media/container skips");
                }
            });
        }
    }

    #[test]
    fn parallel_scratch_reuse_preserves_exact_contextual_and_state_matches() {
        let mut html = "<main id=owner class=owner><input id=edit placeholder=Search>".to_string();
        for _ in 0..64 {
            html.push_str("<i class=prefix></i><section><span class=target>Text</span><input type=checkbox checked></section><span class=target></span><aside></aside>");
        }
        html.push_str("</main><span class=target>Outside</span>");
        let doc = crate::parse_html(&html);
        let edit = doc.get_element_by_id("edit").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".prefix + section > .target{color:red}.prefix ~ .target:nth-child(even){background:blue}section:has(> input:checked) > .target{border-color:green}.target:empty{font-weight:700}.owner:focus-within .target{color:purple}.target:hover{color:orange}.target:not(:hover){background:white}input:focus-visible{outline-color:red}input:active{color:blue}#edit:target{color:green}@scope (.owner){.target::before{content:'scoped'}}@media (min-width:300px){.target{font-size:19px}}");
        sheet.rebuild_index();
        let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
        let chain = build_hover_chain(&doc.root, edit);
        // One worker guarantees scratch crosses deep/shallow and dense/empty subjects.
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        pool.install(|| {
            let none = HashSet::new();
            let idle = assert_scratch_match_parity(&prepared, 0, false, &none, &none, &none, 0);
            assert!(idle.values().any(|sets| !sets.before_matched.is_empty()));
            assert!(idle.values().any(|sets| !sets.hover_matched.is_empty()));
            assert!(idle[&edit].matched.is_empty());
            let interacting = assert_scratch_match_parity(&prepared, edit, true,
                &chain, &chain, &chain, edit);
            assert!(!interacting[&edit].matched.is_empty());
            assert_scratch_match_parity(&prepared, 0, false, &none, &none, &none, 0);
        });
        let none = HashSet::new();
        assert_scratch_match_parity(&prepared, edit, true, &none,
            &chain, &none, edit);
    }

    #[test]
    fn parallel_scratch_reuse_does_not_retain_tree_stylesheet_or_native_state() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let mut sheet = Stylesheet::default();
        for (html, css, checked) in [
            ("<section class=old><input id=edit type=checkbox checked><span></span></section>",
                ".old:has(input:checked) > input:checked{color:red}input:focus{background:blue}", true),
            ("<main><div class=new><input id=edit type=checkbox><span></span></div></main>",
                ".new > input:not(:checked){color:green}input:focus{background:red}", false),
        ] {
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            let doc = crate::parse_html(html);
            let edit = doc.get_element_by_id("edit").unwrap();
            let prepared = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, false);
            let focus = build_hover_chain(&doc.root, edit);
            pool.install(|| {
                let none = HashSet::new();
                let idle = assert_scratch_match_parity(&prepared, 0, false, &none, &none, &none, 0);
                assert_eq!(idle[&edit].matched.len(), 1, "checked={checked}");
                let focused = assert_scratch_match_parity(&prepared, edit, true, &none, &focus, &none, 0);
                assert_eq!(focused[&edit].matched.len(), if checked { 2 } else { 3 });
            });
        }
    }

    #[test]
    fn full_cascade_leaf_shortcut_matches_serial_wide_rows_and_nested_contexts() {
        let mut html = "<main class=owner>".to_string();
        for _ in 0..256 {
            html.push_str("<i class=prefix></i><span class=leaf>Text</span>");
        }
        html.push_str("<section class=prefix></section><section><b class=inside>Nested</b></section></main>");
        let doc = crate::parse_html(&html);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner > .leaf{color:red}.prefix + .leaf{background:blue}.prefix ~ .leaf{border-color:green}.leaf:nth-child(even){font-weight:700}section + section .inside{color:purple}.owner .inside{font-size:19px}");
        sheet.rebuild_index();
        let mut serial = doc.root.clone();
        let mut parallel = doc.root.clone();
        let none = HashSet::new();
        crate::css::cascade::apply_cascade_vp_hover_target_url_with_active(
            &mut serial, &sheet, None, 16.0, 800.0, 600.0, 0, false, &none, 0, "", 0);
        apply_cascade_parallel_with_active(
            &mut parallel, &sheet, None, 16.0, 800.0, 600.0, 0, false,
            &none, &none, &none, 0, "");
        let styles = |root: &WebCore| {
            let mut result = Vec::new();
            Document::walk_all(root, &mut |node| result.push((node.node_id, format!("{:?}", node.style))));
            result
        };
        assert_eq!(styles(&serial), styles(&parallel));
    }

    #[test]
    fn full_cascade_leaf_shortcut_keeps_empty_has_and_ancestor_sibling_matches() {
        let doc = crate::parse_html("<main><section class=prefix></section><section id=nested><i id=empty></i><b id=text>Text</b></section></main>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("#empty:empty{color:red}#text:empty{color:blue}#nested:has(> b){color:green}.prefix + section > i{background:purple}.prefix ~ section > b{font-weight:700}");
        sheet.rebuild_index();
        let empty = doc.get_element_by_id("empty").unwrap();
        let text = doc.get_element_by_id("text").unwrap();
        let nested = doc.get_element_by_id("nested").unwrap();
        let full = probe_matches(&doc.root, &sheet, 0, &HashSet::new(), false);
        assert_eq!(full[&empty].matched.len(), 2);
        assert_eq!(full[&text].matched.len(), 1);
        assert_eq!(full[&nested].matched.len(), 1);
        let selected = HashSet::from([empty, text, nested]);
        let filtered = match_tree_with_ancestor_nodes_filtered(&doc.root, &sheet,
            800.0, 600.0, 0, false, &HashSet::new(), &HashSet::new(),
            &HashSet::new(), 0, "", Some(&selected), false);
        for id in selected {
            assert!(crate::css::cascade_incremental::match_sets_equal(&full[&id], &filtered[&id]));
        }
    }

    #[test]
    fn ancestry_only_probe_omits_sibling_payload_but_matches_full_context() {
        let doc = crate::parse_html(
            "<section class=owner id=owner>Text<input id=edit><span class=target id=target>Text</span><p>Other</p></section>",
        );
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        let none = HashSet::new();
        let no_nodes = HashSet::new();
        for css in [
            ".owner > input:hover{color:red}.owner .target:hover{color:blue}",
            ".owner:hover > .target{color:red}.owner:focus input{background:blue}",
            "[class=owner] [id=edit]:focus-visible{color:red}section > .target:active{color:blue}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert!(ancestry_only_probe_sheet(&sheet), "{css}");
            let filter = ProbeSubjectFilter {
                local_rules: &none, affected_nodes: &no_nodes,
                ancestor_hover: None, context_free: false,
            };
            let full = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, true);
            let lean = prepare_cascade_probe(
                &doc.root, &sheet, 400.0, 300.0, None, true, Some(&filter),
            );
            assert!(!lean.work_items.is_empty());
            for item in &lean.work_items {
                assert!(item.siblings.is_empty() && item.sibling_nodes.0.is_empty());
                assert!(item.ancestors.iter().all(|ancestor| ancestor.prev_siblings.is_empty()));
                if std::ptr::eq(item.node.0, &doc.root) {
                    assert!(item.ancestor_nodes.is_empty() && item.ancestors.is_empty());
                } else {
                    assert!(!item.ancestor_nodes.is_empty() && !item.ancestors.is_empty());
                }
            }
            for id in [0, edit, target] {
                let chain = build_hover_chain(&doc.root, id);
                let expected = full.matches(id, true, &chain, &chain, &chain, 0, "");
                let actual = lean.matches(id, true, &chain, &chain, &chain, 0, "");
                assert_eq!(expected.len(), actual.len(), "{css}");
                for (node, sets) in &expected {
                    assert!(crate::css::cascade_incremental::match_sets_equal(sets, &actual[node]),
                        "{css} state={id} subject={node}");
                }
            }
        }
    }

    #[test]
    fn ancestry_only_probe_keeps_complex_context_fallbacks() {
        for css in [
            ".prefix + .target:hover{color:red}",
            ".prefix ~ .target:hover{color:red}",
            ".target:nth-child(2):hover{color:red}",
            ".target:is(:nth-of-type(2)):hover{color:red}",
            ".owner:has(input:hover) > .target{color:red}",
            ".target:not(:hover){color:red}",
            "@scope (.prefix + .owner){.target:hover{color:red}}",
            "@scope (.owner) to (.target:hover){input{color:red}}",
            ".target:hover::before{content:'Badge'}",
            "@container (width > 1px){.target:hover{color:red}}",
            ".owner:focus-within .target:hover{color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert!(!sheet.rules.is_empty(), "{css}");
            assert!(!ancestry_only_probe_sheet(&sheet), "{css}");
        }
    }

    #[test]
    fn targeted_contextual_subjects_keep_static_ancestor_and_sibling_match_contexts() {
        let mut html = "<section class=header><span class=prefix>Prefix</span><input id=old><span class=prefix>Prefix</span><input id=new>".to_string();
        for _ in 0..200 { html.push_str("<input><div>Unrelated</div>"); }
        html.push_str("</section>");
        let doc = crate::parse_html(&html);
        let old = doc.get_element_by_id("old").unwrap();
        let new = doc.get_element_by_id("new").unwrap();
        let affected = HashSet::from([old, new]);
        for state in ["focus", "hover"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(
                ".header input:{state}{{color:red}}.prefix + input:{state}{{background:blue}}.prefix ~ input:{state}{{border-color:green}}:is(.header input:{state},.other input:{state}){{outline-color:orange}}"));
            sheet.rebuild_index();
            let local = (0..sheet.rules.len()).collect();
            let filter = ProbeSubjectFilter {
                local_rules: &local, affected_nodes: &affected, context_free: false,
                ancestor_hover: None,
            };
            let full = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, true);
            let targeted = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0, None, true, Some(&filter));
            assert_eq!(targeted.work_items.len(), 2);
            assert!(full.work_items.len() >= 202);
            for item in &targeted.work_items {
                assert!(!item.ancestors.is_empty() && !item.ancestor_nodes.is_empty());
                assert!(!item.siblings.is_empty() && !item.sibling_nodes.0.is_empty());
            }
            let none = HashSet::new();
            for target in [old, new] {
                let chain = build_hover_chain(&doc.root, target);
                let focused = if state == "focus" { target } else { 0 };
                let hover = if state == "hover" { &chain } else { &none };
                let focus = if state == "focus" { &chain } else { &none };
                let expected = full.matches(focused, false, hover, focus, &none, 0, "");
                let actual = targeted.matches(focused, false, hover, focus, &none, 0, "");
                for id in &affected {
                    assert!(crate::css::cascade_incremental::match_sets_equal(&expected[id], &actual[id]),
                        "{state} target={target} subject={id}");
                }
            }
        }
    }

    #[test]
    fn targeted_local_focus_probe_omits_ancestor_sibling_snapshots_with_exact_match_parity() {
        let doc = crate::parse_html("<section><input id=old type=text><div><input id=new type=text></div><p>Unrelated</p></section>");
        let old = doc.get_element_by_id("old").unwrap();
        let new = doc.get_element_by_id("new").unwrap();
        let affected = HashSet::from([old, new]);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(":focus-visible{color:red}:not(:focus){background:blue}:where(:is(input,textarea)):focus{border-color:green}");
        sheet.rebuild_index();
        let local = (0..sheet.rules.len()).collect();
        let filter = ProbeSubjectFilter { local_rules: &local, affected_nodes: &affected, ancestor_hover: None, context_free: true };
        let targeted = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0, None, true, Some(&filter));
        assert_eq!(targeted.work_items.len(), 2);
        for item in &targeted.work_items {
            assert!(item.ancestors.is_empty() && item.ancestor_nodes.is_empty());
            assert!(item.siblings.is_empty() && item.sibling_nodes.0.is_empty());
        }
        let none = HashSet::new();
        for (focused, keyboard) in [(old, false), (new, true), (new, false), (0, false)] {
            let focus = build_hover_chain(&doc.root, focused);
            let expected = match_tree_with_ancestor_nodes_filtered(&doc.root, &sheet,
                400.0, 300.0, focused, keyboard, &none, &focus, &none, 0, "", None, true);
            let actual = targeted.matches(focused, keyboard, &none, &focus, &none, 0, "");
            for id in &affected {
                assert!(crate::css::cascade_incremental::match_sets_equal(&expected[id], &actual[id]));
            }
        }
    }

    #[test]
    fn targeted_probe_prunes_local_subjects_but_keeps_complex_subject_contexts() {
        let mut html = "<section class=owner id=owner><input class=target id=edit><span class=result>Result</span>".to_string();
        for _ in 0..300 { html.push_str("<div><span>Unrelated</span></div>"); }
        html.push_str("</section>");
        let doc = crate::parse_html(&html);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(":hover{color:red}.owner:has(.target:hover) > .result{color:blue}");
        sheet.rebuild_index();
        let edit = doc.get_element_by_id("edit").unwrap();
        let owner = doc.get_element_by_id("owner").unwrap();
        let old = build_hover_chain(&doc.root, owner);
        let new = build_hover_chain(&doc.root, edit);
        let affected = old.symmetric_difference(&new).copied().collect();
        let local = HashSet::from([0]);
        let filter = ProbeSubjectFilter { local_rules: &local, affected_nodes: &affected, ancestor_hover: None, context_free: false };
        let full = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, true);
        let targeted = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0, None, true, Some(&filter));
        assert_eq!(targeted.work_items.len(), 2, "only the toggled subject and complex-rule result need matching");
        assert!(full.work_items.len() > 600);
        let none = HashSet::new();
        let full_before = full.matches(0, false, &old, &none, &none, 0, "");
        let full_after = full.matches(0, false, &new, &none, &none, 0, "");
        let before = targeted.matches(0, false, &old, &none, &none, 0, "");
        let after = targeted.matches(0, false, &new, &none, &none, 0, "");
        let changed = |before: &MatchMap, after: &MatchMap| -> HashSet<u32> {
            before.keys().chain(after.keys()).filter(|id| {
                !crate::css::cascade_incremental::match_sets_equal(
                    before.get(*id).unwrap(), after.get(*id).unwrap())
            }).copied().collect()
        };
        assert_eq!(changed(&before, &after), changed(&full_before, &full_after));
        for id in before.keys() {
            // Delta probes omit unchanged local rule pairs on retained subjects.
            assert_eq!(
                crate::css::cascade_incremental::match_sets_equal(&before[id], &after[id]),
                crate::css::cascade_incremental::match_sets_equal(&full_before[id], &full_after[id]),
                "filtered probing must preserve the state delta for subject {id}",
            );
        }
    }

    fn probe_matches(root: &WebCore, sheet: &Stylesheet, focused: u32,
        hover: &HashSet<u32>, pruned: bool) -> MatchMap {
        let focus = build_hover_chain(root, focused);
        match_tree_with_ancestor_nodes_filtered(root, sheet, 400.0, 300.0,
            focused, true, hover, &focus, &HashSet::new(), focused,
            "https://example.test/#edit", None, pruned)
    }

    fn assert_probe_parity(expected: &MatchMap, actual: &MatchMap) {
        let empty = MatchSets::default();
        for id in expected.keys().chain(actual.keys()) {
            assert!(crate::css::cascade_incremental::match_sets_equal(
                expected.get(id).unwrap_or(&empty), actual.get(id).unwrap_or(&empty)),
                "all match buckets must remain identical for node {id}");
        }
    }

    fn probe_changed_ids(before: &MatchMap, after: &MatchMap) -> HashSet<u32> {
        let empty = MatchSets::default();
        before.keys().chain(after.keys()).filter(|id| {
            !crate::css::cascade_incremental::match_sets_equal(
                before.get(*id).unwrap_or(&empty), after.get(*id).unwrap_or(&empty))
        }).copied().collect()
    }

    #[test]
    fn probe_rule_filter_preserves_dirty_delta_with_fallback_pseudos_counters_and_relations() {
        let doc = crate::parse_html("<section id=zone class=zone><a id=old class=target>Old</a><a id=new class=target>New</a><a id=stable class=target>Stable</a></section><aside><a id=outside class=target>Outside</a><a id=retained class=target>Retained</a></aside>");
        let mut sheet = Stylesheet::default();
        for rule in [
            ".target:hover{color:red}",
            ".target:hover::before{content:'hover'}",
            ".target:not(:hover){counter-increment:item}",
            ".zone:hover .target{background:blue}",
            ".target:has(+ .target:hover)::after{content:counter(item)}",
            ".target:hover + .target{color:green}",
            ".zone:has(.target:hover) .target::before{content:counter(item)}",
        ] { sheet.parse_and_add_author(rule); }
        sheet.rebuild_index();
        let id = |name| doc.get_element_by_id(name).unwrap();
        let local_rules = HashSet::from([0, 1, 2]);
        let ancestor_rules = HashSet::from([3]);
        let descendants = HashSet::from([id("old"), id("new"), id("stable")]);
        let none = HashSet::new();
        let full = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, true);
        for (old, new) in [(id("old"), id("new")), (id("new"), id("outside"))] {
            let old = build_hover_chain(&doc.root, old);
            let new = build_hover_chain(&doc.root, new);
            let affected = old.symmetric_difference(&new).copied().collect();
            let filter = ProbeSubjectFilter {
                local_rules: &local_rules, affected_nodes: &affected,
                ancestor_hover: Some((&ancestor_rules, &descendants)), context_free: false,
            };
            let probe = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0, None, true, Some(&filter));
            assert!(probe.work_items.iter().any(|item| item.node.0.node_id == id("retained")),
                "fallback rules must retain the unchanged subject and its full context");
            for cache in [false, true] {
                let before = probe.matches_with_cache(0, false, &old, &none, &none, 0, "", cache);
                let after = probe.matches_with_cache(0, false, &new, &none, &none, 0, "", cache);
                let full_before = full.matches_with_cache(0, false, &old, &none, &none, 0, "", cache);
                let full_after = full.matches_with_cache(0, false, &new, &none, &none, 0, "", cache);
                assert_eq!(probe_changed_ids(&before, &after), probe_changed_ids(&full_before, &full_after));
                assert!(!crate::css::cascade_incremental::match_sets_equal(
                    &before[&id("retained")], &full_before[&id("retained")]),
                    "unchanged counter declarations are omitted, so probe maps are delta-only");
                for (chain, expected) in [(&old, &before), (&new, &after)] {
                    let (diagnosed, _) = probe.matches_with_rule_diagnostics(
                        0, false, chain, &none, &none, 0, "", cache);
                    assert_probe_parity(expected, &diagnosed);
                }
            }
        }
    }

    #[test]
    fn probe_rule_filter_diagnostics_count_only_allowed_retained_pairs() {
        let doc = crate::parse_html("<div><a id=changed class=target>Changed</a><a id=stable class=target>Stable</a></div>");
        let changed = doc.get_element_by_id("changed").unwrap();
        let stable = doc.get_element_by_id("stable").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".target:not(:hover){color:red}.target:has(+ .target:hover){color:blue}");
        sheet.rebuild_index();
        let local = HashSet::from([0]);
        let affected = HashSet::from([changed]);
        let filter = ProbeSubjectFilter { local_rules: &local, affected_nodes: &affected,
            ancestor_hover: None, context_free: false };
        let probe = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0, None, true, Some(&filter));
        assert!(probe.work_items.iter().any(|item| item.node.0.node_id == stable));
        let none = HashSet::new();
        for chain in [&none, &HashSet::from([changed])] {
            let plain = probe.matches_with_cache(0, false, chain, &none, &none, 0, "", false);
            let (diagnosed, costs) = probe.matches_with_rule_diagnostics(
                0, false, chain, &none, &none, 0, "", false);
            assert_probe_parity(&plain, &diagnosed);
            assert_eq!(costs.counts(), vec![1, 2]);
        }
        let full = prepare_cascade_match(&doc.root, &sheet, 400.0, 300.0, None, true);
        let (_, costs) = full.matches_with_rule_diagnostics(0, false, &none, &none, &none, 0, "", false);
        assert_eq!(costs.counts(), vec![2, 2], "normal preparation must not filter rules");
    }

    #[test]
    fn prepared_probe_contexts_reuse_flattening_without_caching_state_matches() {
        let doc = crate::parse_html("<div id=owner class=owner><input id=edit placeholder=Search><span id=target class=target>Target</span><span class=target>Next</span></div><aside id=extension></aside>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:focus-within > input:placeholder-shown + .target{color:red}.owner:has(.target:hover) > input{color:blue}.owner > input:focus ~ .target::before{content:'focused'}.owner > .target:hover{background:green}.target:active{color:orange}@scope (#owner){.target:focus-within{outline:1px solid red}}@media (min-width:300px){.target:hover{border-color:red}}");
        sheet.rebuild_index();
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        let selected = HashSet::from([edit, target]);
        for match_nodes in [None, Some(&selected)] {
            for candidates_only in [false, true] {
                let prepared = prepare_cascade_match(
                    &doc.root, &sheet, 400.0, 300.0, match_nodes, candidates_only);
                let items_ptr = prepared.work_items.as_ptr();
                let items_len = prepared.work_items.len();
                for (focused, hovered, active) in [(0, 0, 0), (edit, target, target),
                    (target, edit, 0), (0, 0, 0)] {
                    let hover = build_hover_chain(&doc.root, hovered);
                    let focus = build_hover_chain(&doc.root, focused);
                    let active = build_hover_chain(&doc.root, active);
                    let expected = match_tree_with_ancestor_nodes_filtered(
                        &doc.root, &sheet, 400.0, 300.0, focused, true,
                        &hover, &focus, &active, target, "https://example.test/#target",
                        match_nodes, candidates_only);
                    let actual = prepared.matches(focused, true, &hover, &focus,
                        &active, target, "https://example.test/#target");
                    assert_probe_parity(&expected, &actual);
                    assert_eq!(prepared.work_items.as_ptr(), items_ptr);
                    assert_eq!(prepared.work_items.len(), items_len);
                }
            }
        }
    }

    #[test]
    fn probe_candidate_pruning_preserves_relational_scoped_and_pseudo_context() {
        let mut doc = crate::parse_html("<div id=owner class=owner><input id=edit type=checkbox placeholder=Search><span id=target class=target>Target</span><span id=next class=target>Next</span></div><section><p>Unrelated</p></section>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:focus-within > input:placeholder-shown + .target{color:red}.owner:has(input:checked) > .target:nth-child(2 of input,.target){color:blue}.owner > input:focus ~ .target::before{content:'focused'}.owner > .target:hover{background:green}@scope (#owner){.target:focus-within{outline:1px solid red}}");
        sheet.rebuild_index();
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        for checked in [false, true] {
            doc.find_webcore_mut(edit).unwrap().checkedness = checked;
            for focused in [0, edit, target] {
                let hover = build_hover_chain(&doc.root, target);
                let expected = probe_matches(&doc.root, &sheet, focused, &hover, false);
                let actual = probe_matches(&doc.root, &sheet, focused, &hover, true);
                assert_probe_parity(&expected, &actual);
                assert!(actual.len() < expected.len(), "noncandidate subjects should be omitted, not their ancestry");
            }
        }
    }

    #[test]
    fn probe_candidate_pruning_keeps_universal_and_nested_selector_candidates() {
        let doc = crate::parse_html("<div class=owner><input id=edit><span class=target>Target</span></div><p>Other</p>");
        let focused = doc.get_element_by_id("edit").unwrap();
        for css in [":focus-visible{outline:2px solid blue}",
            "*:not(:focus){color:red}",
            ":is(.target,input):focus-within{color:blue}",
            "@scope (.owner){*:focus-within{color:green}}"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            let expected = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), false);
            let actual = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), true);
            assert_probe_parity(&expected, &actual);
            if css.starts_with(":focus-visible") {
                assert_eq!(actual.len(), expected.len(), "universal UA focus rules must not be guessed away");
            }
        }
    }

    #[test]
    fn positive_function_key_pruning_matches_all_buckets_and_keeps_branch_context() {
        let doc = crate::parse_html("<section class=owner><input id=edit><span class=one id=first>One</span><span id=two>Two</span><span class=unrelated>Other</span></section><p>Outside</p>");
        let first = doc.get_element_by_id("first").unwrap();
        let two = doc.get_element_by_id("two").unwrap();
        for css in [
            ":where(.one,#two):hover{color:red}",
            ":is(:where(.one,#two)):hover::before{content:'hover'}",
            ":is(.owner > .one,#two):hover{color:red}",
            ":where(.one:not(.excluded):hover){color:red}",
            ":is(.one,#two):has(+ .unrelated):hover{color:red}",
            "@scope (.owner){:where(.one,#two):hover{color:red}}",
            ".one:hover,:where(#two):hover{color:red}",
            ":where(.one,*):hover{color:red}",
            ":is(.owner > *,#two):hover{color:red}",
            ":not(.one):hover{color:red}",
            ":has(.one:hover){color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert!(!sheet.rules.is_empty(), "{css}");
            for hovered in [0, first, two] {
                let hover = build_hover_chain(&doc.root, hovered);
                let expected = probe_matches(&doc.root, &sheet, 0, &hover, false);
                let actual = probe_matches(&doc.root, &sheet, 0, &hover, true);
                assert_probe_parity(&expected, &actual);
                if css.starts_with(":where(.one,#two)") {
                    assert!(actual.len() < expected.len(), "positive branches must prune unrelated subjects");
                }
            }
        }
    }

    #[test]
    fn probe_candidate_pruning_omits_many_unrelated_subjects_but_keeps_siblings() {
        let mut html = "<div class=owner><input id=edit><span class=target id=target>Target</span></div>".to_string();
        for _ in 0..512 { html.push_str("<div><p>Unrelated</p></div>"); }
        let doc = crate::parse_html(&html);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:focus-within > input:focus + .target{color:red}");
        sheet.rebuild_index();
        let focused = doc.get_element_by_id("edit").unwrap();
        let expected = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), false);
        let actual = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), true);
        assert_probe_parity(&expected, &actual);
        assert_eq!(actual.len(), 1);
        assert!(expected.len() > 1024);
        assert!(!actual.get(&doc.get_element_by_id("target").unwrap()).unwrap().matched.is_empty());
    }

    #[test]
    fn probe_traversal_plan_omits_unrelated_contexts_but_keeps_match_parity() {
        let mut html = "<section id=owner><input id=edit><span id=target class=target>Target</span><span id=next>Next</span></section><aside id=unrelated>".to_string();
        for _ in 0..256 { html.push_str("<div><p>Unrelated</p></div>"); }
        html.push_str("</aside>");
        let doc = crate::parse_html(&html);
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        let next = doc.get_element_by_id("next").unwrap();
        let unrelated = doc.get_element_by_id("unrelated").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("#owner:has(input:focus) > input + .target:nth-child(2){color:red}.target:hover:has(+ span){background:blue}@scope (#owner){input:focus ~ .target::before{content:'focused'}}");
        sheet.rebuild_index();
        let mut filter = ProbeCandidateFilter {
            sheet: &sheet, subjects_filter: None, candidates: Vec::new(),
            subjects: 0, pruned: 0, ancestry_only: false, traversal: None,
        };
        let mut plan = ProbeTraversal { subjects: HashSet::new(), paths: HashSet::new() };
        plan_probe_traversal(&doc.root, 0, None, &mut filter, &mut plan, crate::css::matching::SelectorTreeView::Raw);
        assert_eq!(plan.subjects, HashSet::from([target]));
        assert!(!plan.paths.contains(&unrelated));
        assert!(!plan.paths.contains(&edit) && !plan.paths.contains(&next),
            "unselected sibling branches need no private contexts");
        assert!(filter.subjects > 512 && filter.pruned == filter.subjects - 1);

        let prepared = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0, None, true, None);
        assert_eq!(prepared.work_items.len(), 1);
        let item = &prepared.work_items[0];
        assert_eq!(item.sibling_nodes.0[0].node_id, edit);
        assert_eq!(item.sibling_nodes.0[2].node_id, next);
        assert_eq!(item.child_index, 1);
        assert_eq!(item.sibling_count, 3);
        for focused in [0, edit] {
            for hovered in [0, target] {
                let hover = build_hover_chain(&doc.root, hovered);
                let focus = build_hover_chain(&doc.root, focused);
                let expected = probe_matches(&doc.root, &sheet, focused, &hover, false);
                let actual = prepared.matches(focused, true, &hover, &focus,
                    &HashSet::new(), focused, "https://example.test/#edit");
                assert_probe_parity(&expected, &actual);
            }
        }
    }

    #[test]
    fn probe_traversal_plan_preserves_selected_domain_and_depth_limit() {
        let mut doc = crate::parse_html("<div id=owner><span class=target id=one></span><span class=target id=two></span></div>");
        let one = doc.get_element_by_id("one").unwrap();
        let two = doc.get_element_by_id("two").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".target:hover{color:red}");
        sheet.rebuild_index();
        let selected = HashSet::from([two]);
        let prepared = prepare_cascade_probe(&doc.root, &sheet, 400.0, 300.0,
            Some(&selected), true, None);
        assert_eq!(prepared.work_items.len(), 1);
        assert_eq!(prepared.work_items[0].node.0.node_id, two);
        assert_eq!(prepared.work_items[0].sibling_nodes.0[0].node_id, one);
        for hovered in [one, two] {
            let hover = build_hover_chain(&doc.root, hovered);
            let expected = match_tree_with_ancestor_nodes_filtered(&doc.root, &sheet,
                400.0, 300.0, 0, false, &hover, &HashSet::new(), &HashSet::new(),
                0, "", Some(&selected), false);
            let actual = prepared.matches(0, false, &hover, &HashSet::new(),
                &HashSet::new(), 0, "");
            assert_probe_parity(&expected, &actual);
        }
        drop(prepared);
        let mut nested = std::mem::replace(&mut doc.root, WebCore::new("div"));
        for _ in 0..MAX_CASCADE_DEPTH {
            let mut wrapper = WebCore::new("div");
            wrapper.children.push(nested);
            nested = wrapper;
        }
        let prepared = prepare_cascade_probe(&nested, &sheet, 400.0, 300.0,
            None, true, None);
        assert!(prepared.work_items.is_empty(), "planning must not revive depth-limited subjects");
    }

    #[test]
    #[ignore = "isolated alternating probe benchmark; run alone in release mode"]
    fn probe_candidate_pruning_alternating_benchmark() {
        let mut html = "<div class=owner><input id=edit><span class=target>Target</span></div>".to_string();
        for _ in 0..2048 { html.push_str("<section><p>Unrelated</p></section>"); }
        let doc = crate::parse_html(&html);
        let focused = doc.get_element_by_id("edit").unwrap();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:focus-within > input:focus + .target{color:red}");
        sheet.rebuild_index();
        let expected = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), false);
        let mut times = [Vec::new(), Vec::new()];
        for run in 0..10 {
            for mode in if run % 2 == 0 { [0, 1] } else { [1, 0] } {
                let start = std::time::Instant::now();
                let actual = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), mode == 1);
                let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                assert_probe_parity(&expected, &actual);
                if run > 1 { times[mode].push(elapsed); }
            }
        }
        for samples in &mut times { samples.sort_by(f64::total_cmp); }
        let baseline = times[0][times[0].len() / 2];
        let pruned = times[1][times[1].len() / 2];
        let actual = probe_matches(&doc.root, &sheet, focused, &HashSet::new(), true);
        eprintln!("probe subjects {} -> {}, baseline median {baseline:.3}ms, pruned median {pruned:.3}ms, ratio {:.3}",
            expected.len(), actual.len(), pruned / baseline);
    }

    #[test]
    fn filtered_flatten_preserves_unselected_ancestor_and_sibling_context() {
        let doc = crate::parse_html("<div id='ancestor'><span id='first'></span><span id='target'></span><span id='third'></span></div>");
        let target = doc.get_element_by_id("target").unwrap();
        let selected = HashSet::from([target]);
        let mut items = Vec::new();
        flatten_tree_for_cascade::<false>(&doc.root, &mut Vec::new(), &mut Vec::new(), 0, 1, 0, 1, &std::sync::Arc::new(Vec::new()), 0, &std::sync::Arc::new(MatchSiblingNodes(Vec::new())), 0, &mut items, Some(&selected), None, &CascadeCancellation::new(None), crate::css::matching::SelectorTreeView::Raw, None).unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.node.0.node_id, target);
        assert_eq!(item.child_index, 1);
        assert_eq!(item.sibling_count, 3);
        assert_eq!(item.type_child_index, 1);
        assert_eq!(item.sibling_nodes.0.len(), 3);
        assert_eq!(item.ancestor_nodes.last().unwrap().0.attributes.get("id").map(String::as_str), Some("ancestor"));
        assert_eq!(item.sibling_nodes.0[0].attributes.get("id").map(String::as_str), Some("first"));
        assert_eq!(item.sibling_nodes.0[2].attributes.get("id").map(String::as_str), Some("third"));
    }

    #[test]
    fn flattened_siblings_share_one_read_only_node_list() {
        let doc = crate::parse_html(
            "<div><span id='first'></span><span id='second'></span><span id='third'></span></div>",
        );
        let mut work_items = Vec::new();
        flatten_tree_for_cascade::<false>(&doc.root, &mut Vec::new(), &mut Vec::new(), 0, 1, 0, 1, &std::sync::Arc::new(Vec::new()), 0, &std::sync::Arc::new(MatchSiblingNodes(Vec::new())), 0, &mut work_items, None, None, &CascadeCancellation::new(None), crate::css::matching::SelectorTreeView::Raw, None).unwrap();
        let find = |id| {
            work_items
                .iter()
                .find(|item| {
                    item.node
                        .0
                        .attributes
                        .get("id")
                        .is_some_and(|value| value == id)
                })
                .unwrap()
        };
        let first = find("first");
        let second = find("second");
        let third = find("third");
        assert!(std::sync::Arc::ptr_eq(
            &first.sibling_nodes,
            &second.sibling_nodes
        ));
        assert!(std::sync::Arc::ptr_eq(
            &second.sibling_nodes,
            &third.sibling_nodes
        ));
        assert_eq!(
            first.sibling_nodes.0[first.raw_child_index + 1]
                .attributes
                .get("id")
                .map(String::as_str),
            Some("second"),
        );
    }

    #[test]
    fn parallel_media_matching_follows_each_viewport() {
        let mut doc = crate::parse_html("<p class='target'>Text</p>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            "@media (min-width: 600px) { .target { color: red } } \
             @media (max-width: 599px) { .target { color: blue } }",
        );
        sheet.rebuild_index();
        let empty = HashSet::new();
        let mut apply = |width| {
            apply_cascade_parallel(
                &mut doc.root,
                &sheet,
                None,
                16.0,
                width,
                600.0,
                0,
                false,
                &empty,
                &empty,
                0,
                "",
            );
            crate::dom::query_selector(&doc.root, ".target")
                .unwrap()
                .style
                .color
        };
        assert_eq!(apply(800.0), Color::rgb(255, 0, 0));
        assert_eq!(apply(400.0), Color::rgb(0, 0, 255));
    }
}

#[cfg(test)]
mod cursor_owned_row_tests {
    use super::*;

    #[test]
    fn cursor_owned_rows_normal_subset_and_borrowed_probes_do_not_collect() {
        let doc = crate::parse_html("<main><i class=target></i><!--gap--><b></b></main>");
        let main = crate::dom::query_selector(&doc.root, "main").unwrap();
        let selected = HashSet::from([main.node_id]);
        let normal = prepare_cascade_match(&doc.root, &doc.stylesheet, 320.0, 240.0, None, false);
        assert!(normal.cursor_rows.is_none());
        let subset = prepare_cascade_probe(&doc.root, &doc.stylesheet, 320.0, 240.0,
            Some(&selected), true, None);
        assert!(subset.cursor_rows.is_none());
        let borrowed = prepare_cascade_probe_in_view(&doc.root, &doc.stylesheet, 320.0, 240.0,
            Some(&selected), true, None, crate::css::matching::SelectorTreeView::NormalizedFormatting);
        assert!(borrowed.cursor_rows.is_none());
        let cancelled = AtomicBool::new(false);
        let cancellable = prepare_cascade_match_cancellable(&doc.root, &doc.stylesheet, 320.0, 240.0,
            &CascadeCancellation::new(Some(&cancelled))).unwrap();
        assert!(cancellable.cursor_rows.is_none());
    }

    #[test]
    fn cursor_owned_rows_require_exact_ordered_nonzero_authored_children() {
        let doc = crate::parse_html("<main><input type=checkbox checked>Text<!--gap--><span></span><b></b></main>");
        let main = crate::dom::query_selector(&doc.root, "main").unwrap();
        let mut rows = prepare_cascade_match_for_cursor::<false>(&doc.root, &doc.stylesheet,
            320.0, 240.0, &CascadeCancellation::new(None)).unwrap().into_cursor_rows();
        let row = rows.remove(&main.node_id).expect("real authored row must transfer");
        assert!(row.matches_children(&main.children));
        let mut children = main.children.clone();
        children.swap(0, 1);
        assert!(!row.matches_children(&children));
        children = main.children.clone();
        children[0].node_id = 0;
        assert!(!row.matches_children(&children));
        children = main.children.clone();
        children.pop();
        assert!(!row.matches_children(&children));
        assert_eq!(row.count, main.children.len());
        assert_eq!(row.siblings.len(), main.children.iter().filter(|child| child.is_element()).count());
        assert!(row.siblings[0].checkedness);
    }

    #[test]
    fn cursor_owned_rows_cancelled_capture_never_returns_partial_owned_metadata() {
        let doc = crate::parse_html(&format!("<main>{}</main>",
            "<div><input type=checkbox checked><span></span></div>".repeat(32)));
        let cancelled = AtomicBool::new(false);
        let probe = CancellationProbe { cancel_flatten_at: Some(12), ..Default::default() };
        let cancellation = CascadeCancellation { flag: Some(&cancelled), probe: Some(&probe) };
        assert!(matches!(prepare_cascade_match_for_cursor::<true>(&doc.root, &doc.stylesheet,
            320.0, 240.0, &cancellation), Err(CascadeCancelled)));
        assert!(cancelled.load(Ordering::Acquire));
        assert_eq!(probe.flatten_visits.load(Ordering::Relaxed), 12);
        let complete = prepare_cascade_match_for_cursor::<false>(&doc.root, &doc.stylesheet,
            320.0, 240.0, &cancellation).unwrap().into_cursor_rows();
        assert!(!complete.is_empty(), "plain specialization must keep its existing cancellation policy");
    }
}
