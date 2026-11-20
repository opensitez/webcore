//! Owned, document-order application of the canonical cascade checkpoints.
//! Matching and final document generated-content replay remain atomic phases.

use super::*;
use crate::types::Document;
use std::sync::Arc;
use std::time::{Duration, Instant};
use crate::css::cascade_parallel::{CascadeCancellation, CascadeCancelled, PreparedChildRow,
    prepare_cascade_match_for_cursor};
#[cfg(test)]
use crate::css::cascade_parallel::sibling_type_tag;
use super::cascade_preparation::PreparedCascadeSnapshot;

enum CursorSnapshot {
    Source(Document),
    Prepared(PreparedCascadeSnapshot),
}

enum IndexAuthentication {
    Required,
    OwnedPrepared,
}


/// Work completed by one cursor step. Budgets count node entry/exit checkpoints.
#[derive(Clone, Copy, Debug, Default)]
pub struct CascadeCursorProgress {
    pub checkpoints: usize,
    pub completed_nodes: usize,
    pub changed: bool,
    pub completed: bool,
    pub used_whole_pass_fallback: bool,
}

struct Visit {
    path: Vec<usize>,
    parent_style: Option<Arc<ComputedStyle>>,
    vars: Arc<crate::types::var_map::VarMap>,
    root_font_px: f32,
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    siblings: Arc<Vec<SiblingInfo>>,
    sibling_pos: usize,
    share_key: Option<(usize, String, String)>,
}

struct ChildRow {
    next: usize,
    count: usize,
    element_count: usize,
    element_indices: Vec<usize>,
    type_indices: Vec<usize>,
    type_totals: Vec<usize>,
    siblings: Arc<Vec<SiblingInfo>>,
    sharing_candidate_admission: Vec<Option<bool>>,
}

impl ChildRow {
    fn from_prepared(row: PreparedChildRow) -> Self {
        Self { next: 0, count: row.count, element_count: row.element_count,
            element_indices: row.element_indices, type_indices: row.type_indices,
            type_totals: row.type_totals, siblings: row.siblings,
            sharing_candidate_admission: row.sharing_candidate_admission }
    }

    fn new(children: &[WebCore]) -> Self {
        let tags: Vec<_> = children.iter()
            .map(|child| super::super::matching::expanded_name_key(&child.namespaces, &child.tag)).collect();
        let mut running = HashMap::new();
        let type_indices = tags.iter().map(|tag| {
            let next = running.entry(tag).or_insert(0usize);
            let index = *next;
            *next += 1;
            index
        }).collect();
        let type_totals = tags.iter().map(|tag| running[tag]).collect();
        let mut element_count = 0;
        let element_indices = children.iter().map(|child| {
            if child.is_element() {
                let index = element_count;
                element_count += 1;
                index
            } else { 0 }
        }).collect();
        Self {
            next: 0, count: children.len(), element_count, element_indices,
            type_indices, type_totals,
            siblings: Arc::new(children.iter().filter(|child| child.is_element())
                .map(SiblingInfo::from_node).collect()),
            sharing_candidate_admission: Vec::new(),
        }
    }
}

struct OpenNode {
    visit: Visit,
    state: CascadedNodeState,
    child_style: Arc<ComputedStyle>,
    child_vars: Arc<crate::types::var_map::VarMap>,
    /// A `details`' content slot: its slotted children inherit from it.
    details_slot: Option<crate::css::details_slot::FlatTreeParents>,
    row: ChildRow,
    pushed_ancestor: bool,
}

enum Checkpoint {
    Enter(Visit),
    Children(OpenNode),
    Replay,
}

/// A private working snapshot, never an automatic replacement for a live document.
///
/// Construction runs the existing immutable full-context matcher once. Steps
/// preserve document order and all entry/exit state; they do not reprioritize
/// counters. Shadow/projected or duplicate-ID snapshots use the existing full
/// cascade instead. Node application, fallback and final generated-content
/// replay are non-preemptible, so the time budget is checked between checkpoints.
pub struct CascadeCursor {
    snapshot: Document,
    matches: MatchMap,
    prepared_rows: HashMap<u32, PreparedChildRow>,
    checkpoints: Vec<Checkpoint>,
    ancestors: Vec<AncestorInfo>,
    candidates: Vec<usize>,
    counters: CounterState,
    sharing: ShareCache,
    hover: HashSet<u32>,
    focus: HashSet<u32>,
    active: HashSet<u32>,
    target: u32,
    fallback: bool,
    completed: bool,
    completed_nodes: usize,
}

impl CascadeCursor {
    /// Consume an owned snapshot. No callbacks, resources or live state are committed.
    pub fn new(snapshot: Document) -> Self {
        Self::prepare::<false>(CursorSnapshot::Source(snapshot), &CascadeCancellation::new(None)).expect("uncancelled cascade cursor")
    }

    pub(crate) fn new_cancellable(snapshot: Document, cancelled: &std::sync::atomic::AtomicBool)
        -> Result<Self, CascadeCancelled>
    {
        Self::prepare::<true>(CursorSnapshot::Source(snapshot), &CascadeCancellation::new(Some(cancelled)))
    }

    pub(in crate::css) fn new_prepared_cancellable(snapshot: PreparedCascadeSnapshot,
        cancelled: &std::sync::atomic::AtomicBool) -> Result<Self, CascadeCancelled> {
        Self::prepare::<true>(CursorSnapshot::Prepared(snapshot), &CascadeCancellation::new(Some(cancelled)))
    }

    fn prepare<const CANCELLABLE: bool>(snapshot: CursorSnapshot, cancellation: &CascadeCancellation<'_>) -> Result<Self, CascadeCancelled> {
        cancellation.check::<CANCELLABLE>()?;
        let (mut snapshot, authentication, view_transition_state) = match snapshot {
            CursorSnapshot::Source(mut document) => {
                #[cfg(test)]
                crate::css::cascade_preparation::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.set(count.get() + 1));
                crate::layout::block::unwrap_all_anonymous_blocks(&mut document.root);
                let view_transition_state = document.active_view_transition_selector_state();
                (document, IndexAuthentication::Required, view_transition_state)
            }
            CursorSnapshot::Prepared(prepared) => {
                let (document, view_transition_state) = prepared.into_parts();
                (document, IndexAuthentication::OwnedPrepared, view_transition_state)
            }
        };
        cancellation.check::<CANCELLABLE>()?;
        snapshot.stylesheet.set_media_environment(
            snapshot.viewport_w, snapshot.viewport_h, snapshot.device_pixel_ratio);
        match authentication {
            IndexAuthentication::OwnedPrepared if snapshot.stylesheet.prepared_index_environment_is_current() => {}
            _ => snapshot.stylesheet.rebuild_index(),
        }
        cancellation.check::<CANCELLABLE>()?;
        let hover = crate::css::build_hover_chain(&snapshot.root, snapshot.hovered_box);
        let focus = crate::css::build_hover_chain(&snapshot.root, snapshot.focused_box);
        let active = crate::css::build_hover_chain(&snapshot.root, snapshot.active_box);
        let target = snapshot.fragment_target_id();
        cancellation.check::<CANCELLABLE>()?;
        let fallback = cursor_whole_pass_fallback(&snapshot.root,
            || cancellation.check::<CANCELLABLE>())?;
        cancellation.check::<CANCELLABLE>()?;
        let (matches, prepared_rows) = if fallback { (MatchMap::new(), HashMap::new()) } else {
            let prepared = prepare_cascade_match_for_cursor::<CANCELLABLE>(
                &snapshot.root, &snapshot.stylesheet, snapshot.viewport_w, snapshot.viewport_h,
                cancellation,
            )?.with_view_transition_state(&view_transition_state);
            cancellation.check::<CANCELLABLE>()?;
            let matches = if CANCELLABLE {
                prepared.matches_cancellable(snapshot.focused_box, snapshot.keyboard_focus,
                    &hover, &focus, &active, target, &snapshot.base_url, cancellation)?
            } else {
                prepared.matches(snapshot.focused_box, snapshot.keyboard_focus,
                    &hover, &focus, &active, target, &snapshot.base_url)
            };
            (matches, prepared.into_cursor_rows())
        };
        cancellation.check::<CANCELLABLE>()?;
        let visit = Visit {
            path: Vec::new(), parent_style: None,
            vars: Arc::new(snapshot.stylesheet.variables.clone()),
            root_font_px: ComputedStyle::INITIAL_FONT_SIZE_PX,
            child_index: 0, sibling_count: 1, type_child_index: 0, type_sibling_count: 1,
            siblings: Arc::new(Vec::new()), sibling_pos: 0, share_key: None,
        };
        let mut sharing = ShareCache::new();
        sharing.view_transition_state = view_transition_state;
        Ok(Self {
            snapshot, matches, prepared_rows, checkpoints: vec![Checkpoint::Replay, Checkpoint::Enter(visit)],
            ancestors: Vec::new(), candidates: Vec::new(), counters: CounterState::default(),
            sharing, hover, focus, active, target, fallback,
            completed: false, completed_nodes: 0,
        })
    }

    /// Partial styles are provisional until completion, especially counter/quote content.
    pub fn root(&self) -> &WebCore { &self.snapshot.root }

    pub fn is_complete(&self) -> bool { self.completed }

    pub fn uses_whole_pass_fallback(&self) -> bool { self.fallback }

    /// Return only a completed working tree; callers must separately validate live inputs.
    pub fn into_root(self) -> Option<WebCore> {
        self.completed.then_some(self.snapshot.root)
    }

    /// Hand the same completed snapshot to geometry preparation without another clone.
    /// Geometry and live-input validation are still required before publication.
    pub fn into_document(self) -> Option<Document> {
        self.completed.then_some(self.snapshot)
    }

    /// Zero checkpoints does no work. A zero duration disables the time limit.
    /// A nonempty step always advances at least one checkpoint to avoid starvation.
    pub fn step(&mut self, max_nodes: usize, max_time: Duration) -> CascadeCursorProgress {
        let mut progress = CascadeCursorProgress {
            completed: self.completed,
            completed_nodes: self.completed_nodes,
            used_whole_pass_fallback: self.fallback,
            ..Default::default()
        };
        if self.completed || max_nodes == 0 { return progress; }
        let started = Instant::now();
        if self.fallback {
            let doc = &mut self.snapshot;
            super::cascade::apply_cascade_with_document_state(
                &mut doc.root, &doc.stylesheet, None, ComputedStyle::INITIAL_FONT_SIZE_PX,
                doc.viewport_w, doc.viewport_h, doc.focused_box, doc.keyboard_focus,
                &self.hover, self.target, &doc.base_url, doc.active_box,
                &self.sharing.view_transition_state,
            );
            self.checkpoints.clear();
            self.completed = true;
            progress.checkpoints = 1;
            progress.changed = true;
            progress.completed = true;
            return progress;
        }
        while progress.checkpoints < max_nodes
            && (progress.checkpoints == 0 || max_time.is_zero() || started.elapsed() < max_time)
        {
            let Some(checkpoint) = self.checkpoints.pop() else {
                self.completed = true;
                break;
            };
            progress.checkpoints += 1;
            match checkpoint {
                Checkpoint::Enter(visit) => progress.changed |= self.enter(visit),
                Checkpoint::Children(open) => progress.changed |= self.children(open),
                Checkpoint::Replay => {
                    self.prepared_rows.clear();
                    resolve_document_generated_content(&mut self.snapshot.root, &self.snapshot.stylesheet);
                    self.completed = true;
                    progress.changed = true;
                }
            }
            if self.completed { break; }
        }
        progress.completed_nodes = self.completed_nodes;
        progress.completed = self.completed;
        progress
    }

    fn enter(&mut self, visit: Visit) -> bool {
        let (node, following) = node_and_following_at_mut(&mut self.snapshot.root, &visit.path);
        let before = node.style.clone();
        if matches!(node.tag.as_str(), "::before" | "::after") {
            if let Some(parent) = visit.parent_style.as_ref() {
                blockify_for_parent(parent, &mut node.style);
            }
            node.layout.layout_dirty = true;
            self.completed_nodes += 1;
            return before.as_ref() != node.style.as_ref();
        }
        if visit.share_key.as_ref().is_some_and(|key|
            reuse_cascade_child_style(node, key, &self.sharing))
        {
            self.completed_nodes += 1;
            return before.as_ref() != node.style.as_ref();
        }
        let (previous, next) = if node.is_element() && !visit.path.is_empty() {
            (&visit.siblings[..visit.sibling_pos],
                &visit.siblings[visit.sibling_pos.saturating_add(1)..])
        } else { (&[][..], &[][..]) };
        let has_precomputed = node.node_id != 0 && self.matches.contains_key(&node.node_id);
        let next_nodes: Vec<_> = if has_precomputed { Vec::new() } else {
            following.iter().collect()
        };
        if node.is_element() && !node.parser_suppressed
            && !matches!(node.tag.as_str(), "::before" | "::after")
            && let Some(parent) = &visit.parent_style
        {
            self.sharing.inherited_styles.register_parent(parent);
        }
        let state = apply_cascade_node(
            node, &self.snapshot.stylesheet, visit.parent_style.as_deref(), visit.root_font_px,
            &mut self.ancestors, visit.child_index, visit.sibling_count, visit.type_child_index,
            visit.type_sibling_count, self.snapshot.viewport_w, self.snapshot.viewport_h,
            self.snapshot.focused_box, self.snapshot.keyboard_focus, self.target,
            &self.snapshot.base_url, &visit.vars, &mut self.candidates, &mut self.counters,
            &self.hover, &self.focus, &self.active, previous, &visit.siblings, next, &next_nodes,
            &mut self.sharing, Some(&mut self.matches), None,
            CascadeEvaluation::DocumentOrder,
        );
        let Some(state) = state else {
            self.complete_child(&visit);
            self.completed_nodes += 1;
            return before.as_ref() != node_at(&self.snapshot.root, &visit.path).style.as_ref();
        };
        let pushed_ancestor = !node.children.is_empty();
        if pushed_ancestor {
            self.ancestors.push(AncestorInfo { shadow_host: false,
                focus_host: crate::css::matching::is_focus_host(node, self.snapshot.focused_box, &self.focus),
                tag: node.tag.clone(), namespaces: node.namespaces.clone(), attributes: Arc::new(node.attributes.clone()),
                auto_direction: super::super::matching::auto_direction(node),
                child_index: visit.child_index, sibling_count: visit.sibling_count,
                type_child_index: visit.type_child_index, type_sibling_count: visit.type_sibling_count,
                node_id: node.node_id, siblings: visit.siblings.clone(),
                prev_siblings: super::super::matching::ancestor_sibling_fallback(
                    &visit.siblings, visit.child_index, previous),
            });
        }
        let child_style = node.style.clone();
        let child_vars = state.local_vars.clone().unwrap_or_else(|| visit.vars.clone());
        let details_slot = crate::css::details_slot::FlatTreeParents::of(node);
        let row = if let Some(row) = self.prepared_rows.remove(&node.node_id)
            .filter(|row| row.matches_children(&node.children))
        {
            ChildRow::from_prepared(row)
        } else {
            #[cfg(test)]
            crate::css::cascade_parallel::record_cursor_row_work(node.node_id,
                node.children.iter().filter(|child| child.is_element()).count());
            ChildRow::new(&node.children)
        };
        self.checkpoints.push(Checkpoint::Children(OpenNode {
            visit, state, child_style, child_vars, details_slot, row, pushed_ancestor,
        }));
        false
    }

    fn children(&mut self, mut open: OpenNode) -> bool {
        if open.row.next < open.row.count {
            let i = open.row.next;
            open.row.next += 1;
            let parent = node_at(&self.snapshot.root, &open.visit.path);
            let child = &parent.children[i];
            let mut path = open.visit.path.clone();
            path.push(i);
            // A slotted child inherits from its slot (css-scoping-1 §3.1;
            // HTML §15.3.8 `::details-content`).
            let slotted = open.details_slot.as_ref().and_then(|parents| parents.slot_style(i, child));
            let (parent_style, vars) = match slotted {
                Some(slot) => (slot.clone(), slot.custom_props.clone()),
                None => (open.child_style.clone(), open.child_vars.clone()),
            };
            let visit = Visit {
                path, parent_style: Some(parent_style.clone()), vars,
                root_font_px: open.state.root_font_px,
                child_index: if child.is_element() { open.row.element_indices[i] } else { i },
                sibling_count: if child.is_element() { open.row.element_count } else { open.row.count },
                type_child_index: open.row.type_indices[i], type_sibling_count: open.row.type_totals[i],
                siblings: open.row.siblings.clone(), sibling_pos: open.row.element_indices[i],
                share_key: cascade_child_share_key_with_candidate_admission(child, &self.snapshot.stylesheet, parent.node_id, &parent_style,
                    self.snapshot.focused_box, &self.hover, &self.active, &mut self.candidates, &mut self.sharing,
                    open.row.sharing_candidate_admission.get(i).copied().flatten()),
            };
            self.checkpoints.push(Checkpoint::Children(open));
            self.checkpoints.push(Checkpoint::Enter(visit));
            return false;
        }
        if open.pushed_ancestor { self.ancestors.pop(); }
        let previous = open.state.previous_style.clone();
        finish_cascade_node(node_at_mut(&mut self.snapshot.root, &open.visit.path),
            &self.snapshot.stylesheet, &mut self.counters, open.state);
        self.complete_child(&open.visit);
        self.completed_nodes += 1;
        previous.as_ref() != node_at(&self.snapshot.root, &open.visit.path).style.as_ref()
    }

    fn complete_child(&mut self, visit: &Visit) {
        if let Some(parent) = &visit.parent_style {
            let child = node_at_mut(&mut self.snapshot.root, &visit.path);
            blockify_for_parent(parent, &mut child.style);
            cache_cascaded_child_style(child, visit.share_key.clone(), &mut self.sharing);
        }
    }
}

fn cursor_whole_pass_fallback(root: &WebCore,
    mut check: impl FnMut() -> Result<(), CascadeCancelled>,
) -> Result<bool, CascadeCancelled> {
    let mut seen = HashSet::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        check()?;
        if node.shadow_root.is_some() || crate::types::is_projected_slot_subtree(node)
            || (node.node_id != 0 && !seen.insert(node.node_id))
        { return Ok(true); }
        pending.extend(node.children.iter().rev());
    }
    Ok(false)
}

fn node_at<'a>(mut node: &'a WebCore, path: &[usize]) -> &'a WebCore {
    for index in path { node = &node.children[*index]; }
    node
}

fn node_at_mut<'a>(mut node: &'a mut WebCore, path: &[usize]) -> &'a mut WebCore {
    for index in path { node = &mut node.children[*index]; }
    node
}

fn node_and_following_at_mut<'a>(
    root: &'a mut WebCore,
    path: &[usize],
) -> (&'a mut WebCore, &'a [WebCore]) {
    let Some((index, parent_path)) = path.split_last() else { return (root, &[]); };
    let parent = node_at_mut(root, parent_path);
    let (_, rest) = parent.children.split_at_mut(*index);
    let (node, following) = rest.split_first_mut().unwrap();
    (node, following)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sibling_type_tag_borrows_normalized_names_and_keeps_ascii_folding() {
        for tag in ["div", "#text", "svg", "é", ""] {
            assert!(matches!(sibling_type_tag(tag), std::borrow::Cow::Borrowed(_)));
            assert_eq!(sibling_type_tag(tag), tag.to_ascii_lowercase());
        }
        for tag in ["DIV", "linearGradient", "ÉA"] {
            assert!(matches!(sibling_type_tag(tag), std::borrow::Cow::Owned(_)));
            assert_eq!(sibling_type_tag(tag), tag.to_ascii_lowercase());
        }
    }

    #[test]
    fn sibling_type_tag_preserves_child_row_indices() {
        let doc = snapshot("<main><div></div>Text<span></span><div></div><svg></svg></main>");
        let mut children = crate::dom::query_selector(&doc.root, "main").unwrap().children.clone();
        children[0].tag = "DIV".into();
        let row = ChildRow::new(&children);
        let tags: Vec<_> = children.iter().map(|child| child.tag.to_ascii_lowercase()).collect();
        for (index, tag) in tags.iter().enumerate() {
            assert_eq!(row.type_indices[index], tags[..index].iter().filter(|other| *other == tag).count());
            assert_eq!(row.type_totals[index], tags.iter().filter(|other| *other == tag).count());
        }
        assert_eq!(row.element_count, children.iter().filter(|child| child.is_element()).count());
        assert_eq!(row.siblings.len(), row.element_count);
    }
    use super::*;

    #[test]
    fn cursor_topology_scan_matches_fallback_and_visits_each_node_once() {
        let source = format!("<main>{}</main>", "<div><span>text</span></div>".repeat(512));
        let doc = snapshot(&source);
        let mut expected_visits = 0;
        Document::walk_all(&doc.root, &mut |_| expected_visits += 1);
        let mut visits = 0;
        assert!(!cursor_whole_pass_fallback(&doc.root, || { visits += 1; Ok(()) }).unwrap());
        assert_eq!(visits, expected_visits);
        for kind in 0..3 {
            let mut changed = doc.root.clone();
            match kind {
                0 => changed.children[0].node_id = changed.node_id,
                1 => Document::walk_all_mut(&mut changed, &mut |node| node.node_id = 0),
                _ => { changed.attach_shadow(crate::types::ShadowMode::Open, "<span>shadow</span>"); }
            }
            let mut expected = tree_has_duplicate_node_ids(&changed);
            Document::walk_all(&changed, &mut |node|
                expected |= node.shadow_root.is_some() || crate::types::is_projected_slot_subtree(node));
            assert_eq!(cursor_whole_pass_fallback(&changed, || Ok(())).unwrap(), expected, "kind={kind}");
        }
    }

    #[test]
    fn cursor_topology_scan_observes_cancellation_before_finishing_tree() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let doc = snapshot(&format!("<main>{}</main>", "<div><span>text</span></div>".repeat(512)));
        let cancelled = AtomicBool::new(false);
        let cancellation = CascadeCancellation::new(Some(&cancelled));
        let mut visits = 0;
        let result = cursor_whole_pass_fallback(&doc.root, || {
            visits += 1;
            if visits == 32 { cancelled.store(true, Ordering::Release); }
            cancellation.check::<true>()
        });
        assert_eq!(result, Err(CascadeCancelled));
        assert_eq!(visits, 32);
    }

    #[test]
    fn cascade_cancellation_pre_cancelled_cursor_has_no_publishable_snapshot() {
        let doc = snapshot("<style>.leaf{color:red}</style><main><span class=leaf>Text</span></main>");
        let before = doc.root.clone();
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        assert_eq!(CascadeCursor::new_cancellable(doc.clone(), &cancelled).err(), Some(CascadeCancelled));
        assert_tree(&doc.root, &before);
    }

    #[test]
    fn cascade_cancellation_uninterrupted_cursor_preserves_checkpoint_styles() {
        let doc = snapshot("<style>main{--ink:green;font-size:20px}.leaf{color:var(--ink);font-size:1.5em}.leaf:has(b){background:red}.leaf + .leaf::before{content:'badge'}</style><main><span class=leaf><b>A</b></span><span class=leaf>B</span></main>");
        let expected = oracle(&doc);
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let mut cursor = CascadeCursor::new_cancellable(doc, &cancelled).unwrap();
        while !cursor.is_complete() { cursor.step(3, Duration::ZERO); }
        assert_tree(cursor.root(), &expected);
        assert!(cursor.into_document().is_some());
    }

    fn snapshot(html: &str) -> Document {
        let mut doc = crate::parse_html(html);
        doc.viewport_w = 640.0;
        doc.viewport_h = 480.0;
        doc
    }

    fn oracle(doc: &Document) -> WebCore {
        let mut root = doc.root.clone();
        let mut sheet = doc.stylesheet.clone();
        crate::layout::block::unwrap_all_anonymous_blocks(&mut root);
        sheet.set_media_environment(doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio);
        sheet.rebuild_index();
        let hover = crate::css::build_hover_chain(&root, doc.hovered_box);
        apply_cascade_vp_hover_target_url_with_active(&mut root, &sheet, None,
            ComputedStyle::INITIAL_FONT_SIZE_PX, doc.viewport_w, doc.viewport_h,
            doc.focused_box, doc.keyboard_focus, &hover, doc.fragment_target_id(),
            &doc.base_url, doc.active_box);
        root
    }

    fn assert_tree(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.text, expected.text);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{} {:?}", actual.tag, actual.attributes);
        assert_eq!(actual.layout.layout_dirty, expected.layout.layout_dirty);
        assert_eq!(actual.children.len(), expected.children.len(), "{}", actual.tag);
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_tree(actual, expected);
        }
    }

    fn assert_owned_row_tree(actual: &WebCore, expected: &WebCore) {
        assert_tree(actual, expected);
        assert_eq!(actual.attributes, expected.attributes);
        assert_eq!((actual.cascade_dirty, actual.has_dirty_descendant,
            actual.has_dirty_layout_descendant, actual.layout.intrinsic_dirty, actual.layout.paint_dirty),
            (expected.cascade_dirty, expected.has_dirty_descendant,
            expected.has_dirty_layout_descendant, expected.layout.intrinsic_dirty, expected.layout.paint_dirty));
        assert_eq!((actual.checkedness, actual.selectedness), (expected.checkedness, expected.selectedness));
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_owned_row_tree(actual, expected);
        }
    }

    fn owned_row_cursor(doc: Document, legacy: bool) -> Document {
        let mut cursor = CascadeCursor::new(doc);
        if legacy { cursor.prepared_rows.clear(); }
        while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
        assert!(cursor.prepared_rows.is_empty());
        cursor.into_document().unwrap()
    }

    fn candidate_reference_cursor(doc: Document, legacy: bool) -> Document {
        let mut cursor = CascadeCursor::new(doc);
        if legacy {
            for row in cursor.prepared_rows.values_mut() { row.sharing_candidate_admission.fill(None); }
        }
        while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
        cursor.into_document().unwrap()
    }

    #[test]
    fn cursor_sharing_candidates_halve_complete_collections_even_for_rejected_sharing() {
        struct Reset(u32, usize);
        impl Drop for Reset {
            fn drop(&mut self) {
                CHILD_SHARE_TRACKED_PARENT.set(self.0);
                CHILD_SHARE_CANDIDATE_COLLECTIONS.set(self.1);
            }
        }
        for (rules, admitted) in [
            (".leaf{color:red}", true),
            (".leaf+.leaf{color:red}", false),
            ("main .leaf{color:red}", false),
            ("@media(min-width:2000px){main .leaf{color:red}}", false),
            ("@container(min-width:1px){.leaf{color:red}}", false),
            (".leaf:nth-child(2n){color:red}", false),
        ] {
            let doc = snapshot(&format!("<style>{rules}</style><main id=rows>{}</main>",
                "<i class=leaf data-tone=one></i>".repeat(64)));
            let parent = crate::dom::query_selector(&doc.root, "#rows").unwrap().node_id;
            let _reset = Reset(CHILD_SHARE_TRACKED_PARENT.replace(parent), CHILD_SHARE_CANDIDATE_COLLECTIONS.get());
            let mut outputs = Vec::new();
            let mut work = Vec::new();
            for legacy in [true, false] {
                CHILD_SHARE_CANDIDATE_COLLECTIONS.set(0);
                let mut cursor = CascadeCursor::new(doc.clone());
                let row = &cursor.prepared_rows[&parent];
                assert_eq!(row.candidate_collections, vec![1; 64], "complete matcher collections: {rules}");
                assert_eq!(row.sharing_candidate_admission, vec![Some(admitted); 64], "{rules}");
                let matched_collections: usize = row.candidate_collections.iter().sum();
                if legacy {
                    for row in cursor.prepared_rows.values_mut() { row.sharing_candidate_admission.fill(None); }
                }
                while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
                let sharing_collections = CHILD_SHARE_CANDIDATE_COLLECTIONS.get();
                work.push([matched_collections + sharing_collections, sharing_collections]);
                outputs.push(cursor.into_document().unwrap());
            }
            assert_eq!(work, vec![[128, 64], [64, 0]], "{rules}");
            assert_owned_row_tree(&outputs[1].root, &outputs[0].root);
        }
    }

    #[test]
    fn cursor_sharing_candidates_missing_or_rejected_row_identity_recollects_canonically() {
        let doc = snapshot("<style>.leaf{color:red}</style><main id=rows><i class=leaf></i><i class=leaf></i></main>");
        let parent = crate::dom::query_selector(&doc.root, "#rows").unwrap().node_id;
        let expected = candidate_reference_cursor(doc.clone(), true);
        for uncertainty in 0..3 {
            let mut cursor = CascadeCursor::new(doc.clone());
            match uncertainty {
                0 => cursor.prepared_rows.get_mut(&parent).unwrap().sharing_candidate_admission.fill(None),
                1 => cursor.prepared_rows.get_mut(&parent).unwrap().count += 1,
                _ => { cursor.prepared_rows.remove(&parent); }
            }
            let previous_parent = CHILD_SHARE_TRACKED_PARENT.replace(parent);
            let previous_count = CHILD_SHARE_CANDIDATE_COLLECTIONS.replace(0);
            while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
            let collections = CHILD_SHARE_CANDIDATE_COLLECTIONS.replace(previous_count);
            CHILD_SHARE_TRACKED_PARENT.set(previous_parent);
            assert_eq!(collections, 2, "uncertainty={uncertainty}");
            assert_owned_row_tree(cursor.root(), &expected.root);
        }
    }

    #[test]
    fn cursor_sharing_candidates_preserve_state_attrs_generated_and_zero_id_guards() {
        let html = "<style>.leaf{color:blue}[data-tone=one]{color:red}\
            input:checked{background:green}input:focus{border-color:red}\
            .leaf:active{color:green}.leaf:hover{color:red}\
            .generated::before{content:'prefix';display:block}.generated::after{content:'suffix'}\
            .leaf + .generated{padding-left:4px}</style><main>\
            <i class=leaf data-tone=one></i><i class=leaf data-tone=two></i>\
            <input class=leaf type=checkbox checked><input class=leaf type=checkbox>\
            <b class=leaf id=identity></b><b class=leaf style='color:green'></b>\
            <i class='leaf generated'></i><textarea dir=auto>\u{5d0} text</textarea></main>";
        for state in 0..4 {
            let mut doc = snapshot(html);
            let leaf = crate::dom::query_selector(&doc.root, ".leaf").unwrap().node_id;
            match state {
                0 => { doc.hovered_box = leaf; doc.active_box = leaf; }
                1 => { doc.focused_box = crate::dom::query_selector(&doc.root, "input").unwrap().node_id; doc.keyboard_focus = true; }
                2 => { crate::dom::query_selector_mut(&mut doc.root, ".leaf").unwrap().node_id = 0; }
                _ => {
                    let main = crate::dom::query_selector_mut(&mut doc.root, "main").unwrap();
                    let mut wrapper = WebCore::new("anonymous-block");
                    wrapper.node_id = 0;
                    wrapper.children = std::mem::take(&mut main.children);
                    main.children.push(wrapper);
                }
            }
            let actual = candidate_reference_cursor(doc.clone(), false);
            let expected = candidate_reference_cursor(doc, true);
            assert_owned_row_tree(&actual.root, &expected.root);
        }
    }

    #[test]
    fn cursor_owned_rows_halve_row_and_sibling_constructions_with_exact_application() {
        use crate::css::cascade_parallel::{TRACKED_CURSOR_ROW, CURSOR_ROW_WORK};
        struct Reset(u32, [usize; 2]);
        impl Drop for Reset {
            fn drop(&mut self) { TRACKED_CURSOR_ROW.set(self.0); CURSOR_ROW_WORK.set(self.1); }
        }
        let doc = snapshot(&format!("<style>main{{counter-reset:n}}main > i{{counter-increment:n}}\
            i:nth-of-type(2n){{color:red}}i + i::before{{content:counter(n)}}\
            input:checked + i{{background:green}}</style><main id=rows>{}</main>",
            "<input type=checkbox checked><i data-row=one></i><i data-row=two></i>".repeat(80)));
        let main = crate::dom::query_selector(&doc.root, "#rows").unwrap();
        let elements = main.children.iter().filter(|child| child.is_element()).count();
        let _reset = Reset(TRACKED_CURSOR_ROW.replace(main.node_id), CURSOR_ROW_WORK.get());
        CURSOR_ROW_WORK.set([0; 2]);
        let expected = owned_row_cursor(doc.clone(), true);
        let old_work = CURSOR_ROW_WORK.get();
        CURSOR_ROW_WORK.set([0; 2]);
        let actual = owned_row_cursor(doc, false);
        let new_work = CURSOR_ROW_WORK.get();
        assert_eq!(old_work, [2, elements * 2]);
        assert_eq!(new_work, [1, elements]);
        assert_owned_row_tree(&actual.root, &expected.root);
    }

    #[test]
    fn cursor_owned_rows_keep_native_context_and_uncertain_rows_on_legacy_path() {
        let html = "<style>input:checked + span{color:red}option:checked{color:green}\
            main > :nth-child(3){padding-left:7px}span:has(+ b){background:blue}\
            textarea:dir(rtl){border-width:3px}span::before{content:'start'}\
            span::after{content:'end'}</style><main id=rows><input type=checkbox checked>\
            text<!--comment--><span>Label</span><b>Next</b><select><option selected>Chosen</option></select>\
            <textarea dir=auto>\u{5d0}\u{5d1} text</textarea></main>";
        for zero_id in [false, true] {
            let mut doc = snapshot(html);
            if zero_id { crate::dom::query_selector_mut(&mut doc.root, "span").unwrap().node_id = 0; }
            let expected = owned_row_cursor(doc.clone(), true);
            let actual = owned_row_cursor(doc, false);
            assert_owned_row_tree(&actual.root, &expected.root);
        }
        for html in [
            "<main><template shadowrootmode=open><p>Shadow</p></template><b>Light</b></main>",
            "<main><template shadowrootmode=open><slot></slot></template><b>Slotted</b></main>",
        ] {
            let mut cursor = CascadeCursor::new(snapshot(html));
            assert!(cursor.uses_whole_pass_fallback());
            assert!(cursor.prepared_rows.is_empty());
            assert!(cursor.step(1, Duration::ZERO).completed);
        }
        let mut doc = snapshot("<main><i></i><b></b></main>");
        let duplicate = crate::dom::query_selector(&doc.root, "i").unwrap().node_id;
        crate::dom::query_selector_mut(&mut doc.root, "b").unwrap().node_id = duplicate;
        let cursor = CascadeCursor::new(doc);
        assert!(cursor.uses_whole_pass_fallback() && cursor.prepared_rows.is_empty());
    }

    #[test]
    fn cursor_owned_rows_exact_real_font_geometry_pixels_after_resize() {
        owned_row_geometry_pixels(false);
    }

    #[test]
    fn cursor_sharing_candidates_exact_real_font_geometry_pixels_after_resize() {
        owned_row_geometry_pixels(true);
    }

    fn owned_row_geometry_pixels(candidate_reference: bool) {
        fn geometry(a: &WebCore, b: &WebCore) {
            assert_eq!((a.layout.content_rect, a.layout.padding_rect, a.layout.border_rect,
                a.layout.margin_rect, a.layout.baseline, a.layout.scroll_width, a.layout.scroll_height),
                (b.layout.content_rect, b.layout.padding_rect, b.layout.border_rect,
                b.layout.margin_rect, b.layout.baseline, b.layout.scroll_width, b.layout.scroll_height), "{}", a.tag);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length, a.x, a.y, a.width, a.height, a.ascent, a.descent),
                    (b.text_start, b.text_length, b.x, b.y, b.width, b.height, b.ascent, b.descent));
                assert_eq!(a.char_x, b.char_x);
                assert_eq!(a.visual_segments.iter().map(|segment|
                    (segment.logical_start, segment.length, segment.level, segment.x, segment.width)).collect::<Vec<_>>(),
                    b.visual_segments.iter().map(|segment|
                    (segment.logical_start, segment.length, segment.level, segment.x, segment.width)).collect::<Vec<_>>());
            }
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { geometry(a, b); }
        }
        let source = snapshot("<style>body{margin:0;font-family:'DejaVu Sans';font-size:14px}\
            main{counter-reset:n}p{counter-increment:n}p::before{content:counter(n) ': '}\
            p + p{color:#245688}p:has(b){padding-left:4px}\
            input{width:90px;height:24px}input:checked + span{color:red}\
            @media(max-width:300px){main{padding:3px}}</style><main>\
            <p>First <b>bold</b> row</p><!--gap--><p dir=rtl>\u{5d0}\u{5d1} second</p>\
            <input type=checkbox checked><span>Checked</span><textarea dir=auto>\u{5d0} text</textarea></main>");
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiled;
                for width in [420.0, 240.0, 460.0] {
                    let mut input = source.clone();
                    input.viewport_w = width;
                    input.viewport_h = 220.0;
                    input.device_pixel_ratio = scale;
                    let (mut actual, mut expected) = if candidate_reference {
                        (candidate_reference_cursor(input.clone(), false), candidate_reference_cursor(input, true))
                    } else {
                        (owned_row_cursor(input.clone(), false), owned_row_cursor(input, true))
                    };
                    assert_owned_row_tree(&actual.root, &expected.root);
                    for doc in [&mut actual, &mut expected] {
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 220.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout_no_cascade(doc, width);
                    }
                    geometry(&actual.root, &expected.root);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (220.0 * scale) as u32).unwrap();
                    let mut reference = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut actual, &mut pixels, scale);
                    renderer.invalidate_display_list();
                    renderer.render(&mut expected, &mut reference, scale);
                    assert_eq!(pixels.data(), reference.data(), "width={width} DPR={scale} tiled={tiled}");
                }
            }
        }
    }

    #[test]
    fn bounded_resume_matches_full_cascade_counters_variables_rem_and_pseudos() {
        let html = r#"<style>html{font-size:62.5%}main{--ink:#123456;counter-reset:n}
            .item{color:var(--ink);font-size:2rem;counter-increment:n}
            .item::before{content:counter(n) open-quote}.item::after{content:close-quote}
            main::after{content:counter(n)}.item:has(b){background:red}
            .item + .item{padding-left:3px}#flex{display:flex}</style>
            <main><div class=item><b>A</b></div><div class=item>B</div>
            <div id=flex><span>C</span></div><ol reversed><li>D</li><li>E</li></ol></main>"#;
        for budget in [1, 2, 7, 128] {
            let doc = snapshot(html);
            let expected = oracle(&doc);
            let mut cursor = CascadeCursor::new(doc);
            assert!(!cursor.uses_whole_pass_fallback());
            assert_eq!(cursor.step(0, Duration::ZERO).checkpoints, 0);
            let mut turns = 0;
            while !cursor.is_complete() {
                let progress = cursor.step(budget, Duration::ZERO);
                assert!(progress.checkpoints <= budget);
                turns += 1;
                assert!(turns < 1000);
            }
            assert_tree(cursor.root(), &expected);
            assert_eq!(cursor.step(1, Duration::ZERO).checkpoints, 0);
        }
    }

    #[test]
    fn completed_leaf_style_arc_survives_yields_and_sharing() {
        let doc = snapshot("<style>.leaf{color:red}</style><main><i class=leaf></i><i class=leaf></i><b>Tail</b></main>");
        let mut cursor = CascadeCursor::new(doc);
        let find = |root: &WebCore| crate::dom::query_selector(root, "i").unwrap().style.clone();
        let mut retained = None;
        while !cursor.is_complete() {
            cursor.step(1, Duration::ZERO);
            let current = find(cursor.root());
            if current.text.color == crate::Color::rgb(255, 0, 0) {
                if let Some(previous) = &retained { assert!(Arc::ptr_eq(previous, &current)); }
                else { retained = Some(current); }
            }
        }
        let leaves = crate::dom::query_selector_all(cursor.root(), "i");
        assert!(Arc::ptr_eq(&leaves[0].style, &leaves[1].style));
    }

    #[test]
    #[ignore = "manual cascade sharing benchmark"]
    fn benchmark_context_free_leaf_style_sharing() {
        let leaves = "<i class=leaf data-mode=one></i>".repeat(2000);
        let mut samples = [Vec::new(), Vec::new()];
        let mut roots = [None, None];
        for trial in 0..10 {
            for mode in if trial % 2 == 0 { [0, 1] } else { [1, 0] } {
                // A redundant ancestor-sensitive rule forces the conservative
                // path without changing the final declarations or geometry.
                let mut doc = snapshot(&format!(
                    "<style>.leaf[data-mode=one]{{color:red}}</style><main>{leaves}</main>"));
                if mode == 0 { doc.stylesheet.parse_and_add_author("main i {color:red}"); }
                doc.stylesheet.rebuild_index();
                let mut candidates = Vec::new();
                doc.stylesheet.candidate_rules("i", None, ["leaf"], &mut candidates);
                assert_eq!(doc.stylesheet.candidate_rules_need_selector_context(&candidates), mode == 0);
                // parse_html already cascades: discard its completed leaf
                // styles so this measures cold application, not unchanged reuse.
                Document::walk_all_mut(&mut doc.root, &mut |node| {
                    if node.tag == "i" { node.style = Arc::new(ComputedStyle::default()); }
                });
                let started = Instant::now();
                let mut cursor = CascadeCursor::new(doc);
                while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
                if trial >= 2 { samples[mode].push(started.elapsed().as_secs_f64() * 1000.0); }
                roots[mode] = cursor.into_root();
            }
        }
        assert_tree(roots[0].as_ref().unwrap(), roots[1].as_ref().unwrap());
        let conservative = crate::dom::query_selector_all(roots[0].as_ref().unwrap(), "i");
        let distinct: HashSet<_> = conservative.iter().map(|leaf| Arc::as_ptr(&leaf.style)).collect();
        assert_eq!(distinct.len(), 2000);
        let shared = crate::dom::query_selector_all(roots[1].as_ref().unwrap(), "i");
        assert_eq!(shared.len(), 2000);
        assert!(shared.iter().all(|leaf| Arc::ptr_eq(&shared[0].style, &leaf.style)));
        for row in &mut samples { row.sort_by(f64::total_cmp); }
        let median = |row: &[f64]| (row[3] + row[4]) / 2.0;
        let contextual = median(&samples[0]);
        let shared = median(&samples[1]);
        eprintln!("leaf cascade conservative_ms={contextual:.3} shared_ms={shared:.3} ratio={:.3}",
            contextual / shared);
    }

    #[test]
    fn zero_id_and_missing_matches_keep_live_following_sibling_context() {
        for (zero_id, zero_sibling_id) in [(false, false), (true, false), (true, true)] {
            let mut doc = snapshot(r#"<style>
                #anchor:has(+ .next b){color:red}
                #anchor + .next{background:blue}
                </style><main><div id=anchor></div><div class=next><b>Live</b></div></main>"#);
            let id = doc.get_element_by_id("anchor").unwrap();
            let sibling_id = doc.get_elements_by_tag_name("div")[1];
            if zero_sibling_id { doc.find_webcore_mut(sibling_id).unwrap().node_id = 0; }
            if zero_id { doc.find_webcore_mut(id).unwrap().node_id = 0; }
            let expected = oracle(&doc);
            let mut cursor = CascadeCursor::new(doc);
            if !zero_id { cursor.matches.remove(&id); }
            while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
            let anchor = crate::tests::harness::find_box(cursor.root(), &|node|
                node.attributes.get("id").is_some_and(|id| id == "anchor")).unwrap();
            assert_eq!(anchor.style.text.color, crate::Color::rgb(255, 0, 0),
                "zero_id={zero_id}, zero_sibling_id={zero_sibling_id}");
            assert_tree(cursor.root(), &expected);
        }
    }

    #[test]
    fn shadow_snapshot_uses_existing_whole_pass_fallback() {
        let doc = snapshot("<style>section{--ink:blue}</style><section><template shadowrootmode=open><style>:host{color:red}p{color:var(--ink)}</style><p>Shadow</p></template><b>Light</b></section>");
        let expected = oracle(&doc);
        let mut cursor = CascadeCursor::new(doc);
        assert!(cursor.uses_whole_pass_fallback());
        let progress = cursor.step(1, Duration::ZERO);
        assert!(progress.completed && progress.used_whole_pass_fallback);
        assert_tree(cursor.root(), &expected);
        let actual = crate::dom::query_selector(cursor.root(), "section").unwrap();
        let expected = crate::dom::query_selector(&expected, "section").unwrap();
        for (actual, expected) in actual.shadow_root.as_ref().unwrap().children.iter()
            .zip(&expected.shadow_root.as_ref().unwrap().children)
        {
            assert_tree(actual, expected);
        }
    }
}
