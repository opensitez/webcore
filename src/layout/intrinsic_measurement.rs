//! Numeric reuse only while an intrinsic query holds its root immutably.
//! Never keep a scope alive across layout or other mutable tree operations.

use super::{IntrinsicHeightBasis, IntrinsicSizes, LayoutEngine, ResolvedBox};
use crate::types::WebCore;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

const MAX_ENTRIES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum IntrinsicKind {
    Minimum,
    Maximum,
    #[cfg(test)]
    ContentHeight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum PairedKind {
    Grid,
    /// An inline formatting context's (or flow's) content measured for
    /// one kind: atomic, float and block contributions are of that kind.
    InlineMinimum,
    InlineMaximum,
}

/// Paired queries use the same input key without a scalar contribution kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct IntrinsicKey {
    engine: usize,
    node: usize,
    honor_width: bool,
    fonts: [u32; 2],
    width: Option<u32>,
    heights: [Option<u32>; 2],
    viewport_scale: [u32; 3],
    query: [Option<u32>; 4],
    query_vertical: bool,
    used_borders: Option<(usize, [u32; 4])>,
}

impl IntrinsicKey {
    pub(super) fn new(
        engine: &LayoutEngine,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        honor_width: bool,
        width_basis: Option<f32>,
        height_basis: IntrinsicHeightBasis,
    ) -> Self {
        let query = engine.query_container_sizes.get();
        Self {
            engine: engine as *const LayoutEngine as usize,
            node: node as *const WebCore as usize,
            honor_width,
            fonts: [parent_font_px.to_bits(), root_font_px.to_bits()],
            width: width_basis.map(f32::to_bits),
            heights: [height_basis.containing, height_basis.forced_content]
                .map(|value| value.map(f32::to_bits)),
            viewport_scale: [engine.viewport_w, engine.viewport_h, engine.scale].map(f32::to_bits),
            query: [query.width, query.height, query.inline, query.block]
                .map(|value| value.map(f32::to_bits)),
            query_vertical: query.fallback_vertical,
            used_borders: engine
                .used_border_widths
                .get()
                .map(|(node, widths)| (node, widths.map(f32::to_bits))),
        }
    }
}

struct State {
    generation: u64,
    engine: usize,
    depth: usize,
    eligible: HashSet<usize>,
    scalar: HashMap<(IntrinsicKey, IntrinsicKind), f32>,
    paired: HashMap<(IntrinsicKey, PairedKind), Option<IntrinsicSizes>>,
    boxes: HashMap<IntrinsicKey, ResolvedBox>,
}

impl State {
    fn admits(&self, key: IntrinsicKey) -> bool {
        self.engine == key.engine && self.eligible.contains(&key.node)
    }

    fn has_capacity(&self) -> bool {
        self.scalar.len() + self.paired.len() + self.boxes.len() < MAX_ENTRIES
    }
}

#[derive(Default)]
pub(super) struct IntrinsicMeasurementMemo {
    state: RefCell<Option<State>>,
    generation: Cell<u64>,
    #[cfg(test)]
    disabled: Cell<bool>,
    #[cfg(test)]
    reference_admission: Cell<bool>,
    #[cfg(test)]
    admission_nodes: Cell<usize>,
    #[cfg(test)]
    admission_child_probes: Cell<usize>,
}

/// The references intentionally outlive every cache hit in this scope.
pub(super) struct IntrinsicMeasurementScope<'a> {
    memo: &'a IntrinsicMeasurementMemo,
    _root: &'a WebCore,
    _engine: &'a LayoutEngine,
    generation: u64,
    outer: bool,
}

impl Drop for IntrinsicMeasurementScope<'_> {
    fn drop(&mut self) {
        let mut state = self.memo.state.borrow_mut();
        let Some(active) = state.as_mut() else {
            return;
        };
        if active.generation != self.generation {
            return;
        }
        if self.outer {
            // Even an out-of-order outer drop ends all reuse immediately.
            *state = None;
        } else {
            active.depth = active.depth.saturating_sub(1);
        }
    }
}

impl IntrinsicMeasurementMemo {
    #[cfg(test)]
    pub(super) fn admission_node_visits(&self) -> usize {
        self.admission_nodes.get()
    }

    #[cfg(test)]
    pub(super) fn reset_admission_node_visits(&self) {
        self.admission_nodes.set(0);
    }

    pub(super) fn begin<'a>(
        &'a self,
        engine: &'a LayoutEngine,
        root: &'a WebCore,
    ) -> IntrinsicMeasurementScope<'a> {
        let mut state = self.state.borrow_mut();
        if let Some(active) = state.as_mut() {
            active.depth += 1;
            return IntrinsicMeasurementScope {
                memo: self,
                _root: root,
                _engine: engine,
                generation: active.generation,
                outer: false,
            };
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let eligible = self.collect_eligible(engine, root);
        *state = Some(State {
            generation,
            engine: engine as *const LayoutEngine as usize,
            depth: 1,
            eligible,
            scalar: HashMap::new(),
            paired: HashMap::new(),
            boxes: HashMap::new(),
        });
        IntrinsicMeasurementScope {
            memo: self,
            _root: root,
            _engine: engine,
            generation,
            outer: true,
        }
    }

    fn collect_eligible(&self, engine: &LayoutEngine, root: &WebCore) -> HashSet<usize> {
        #[cfg(test)]
        if self.reference_admission.get() {
            return self.collect_eligible_reference(engine, root);
        }
        let excluded = |node: &WebCore| {
            node.style.layout.subgrid_columns || node.style.layout.subgrid_rows
                || engine.component_registry.get_component(&node.tag).is_some()
                || engine.component_registry.map.contains_key(&node.tag)
        };
        let mut eligible = HashSet::new();
        // Propagate completed subtree results instead of rereading every child
        // from the eligibility set. Light and shadow children both participate.
        let mut pending = vec![(root, 0usize, excluded(root))];
        while let Some((node, next, _)) = pending.last_mut() {
            let node = *node;
            let child = if *next < node.children.len() {
                node.children.get(*next)
            } else {
                node.shadow_root.as_ref().and_then(|shadow| {
                    shadow.children.get(*next - node.children.len())
                })
            };
            if let Some(child) = child {
                *next += 1;
                pending.push((child, 0, excluded(child)));
                continue;
            }
            let (node, _, excluded) = pending.pop().unwrap();
            #[cfg(test)]
            self.admission_nodes.set(self.admission_nodes.get() + 1);
            if !excluded {
                eligible.insert(node as *const WebCore as usize);
            }
            if let Some((_, _, parent_excluded)) = pending.last_mut() {
                *parent_excluded |= excluded;
            }
        }
        eligible
    }

    #[cfg(test)]
    fn collect_eligible_reference(&self, engine: &LayoutEngine, root: &WebCore) -> HashSet<usize> {
        let mut eligible = HashSet::new();
        let mut pending = vec![(root, false)];
        while let Some((node, visited)) = pending.pop() {
            let children = node.children.iter().chain(
                node.shadow_root.iter().flat_map(|shadow| shadow.children.iter()),
            );
            if !visited {
                pending.push((node, true));
                pending.extend(children.map(|child| (child, false)));
                continue;
            }
            self.admission_nodes.set(self.admission_nodes.get() + 1);
            if !node.style.layout.subgrid_columns && !node.style.layout.subgrid_rows
                && engine.component_registry.get_component(&node.tag).is_none()
                && !engine.component_registry.map.contains_key(&node.tag)
                && children.into_iter().all(|child| {
                    self.admission_child_probes.set(self.admission_child_probes.get() + 1);
                    eligible.contains(&(child as *const WebCore as usize))
                })
            {
                eligible.insert(node as *const WebCore as usize);
            }
        }
        eligible
    }

    fn enabled(&self) -> bool {
        #[cfg(test)]
        if self.disabled.get() {
            return false;
        }
        true
    }

    #[inline]
    pub(super) fn is_active(&self) -> bool {
        self.enabled() && self.state.borrow().is_some()
    }

    pub(super) fn get_scalar(&self, key: IntrinsicKey, kind: IntrinsicKind) -> Option<f32> {
        if !self.enabled() {
            return None;
        }
        let state = self.state.borrow();
        let state = state.as_ref()?;
        if !state.admits(key) {
            return None;
        }
        state.scalar.get(&(key, kind)).copied()
    }

    pub(super) fn get_box(&self, key: IntrinsicKey) -> Option<ResolvedBox> {
        if !self.enabled() { return None; }
        let state = self.state.borrow();
        let state = state.as_ref()?;
        if !state.admits(key) { return None; }
        state.boxes.get(&key).copied()
    }

    pub(super) fn insert_box(&self, key: IntrinsicKey, value: ResolvedBox) {
        if !self.enabled() || ![
            value.margin_top, value.margin_right, value.margin_bottom, value.margin_left,
            value.padding_top, value.padding_right, value.padding_bottom, value.padding_left,
            value.border_top, value.border_right, value.border_bottom, value.border_left,
            value.minimum_content_height,
        ].into_iter().chain(value.content_width).chain(value.content_height).all(f32::is_finite)
        { return; }
        let mut state = self.state.borrow_mut();
        let Some(state) = state.as_mut() else { return; };
        if state.admits(key) && (state.has_capacity() || state.boxes.contains_key(&key)) {
            state.boxes.insert(key, value);
        }
    }

    pub(super) fn insert_scalar(&self, key: IntrinsicKey, kind: IntrinsicKind, value: f32) {
        if !self.enabled() || !value.is_finite() {
            return;
        }
        let mut state = self.state.borrow_mut();
        let Some(state) = state.as_mut() else {
            return;
        };
        if state.admits(key) && (state.has_capacity() || state.scalar.contains_key(&(key, kind))) {
            state.scalar.insert((key, kind), value);
        }
    }

    /// Outer `None` is a miss; `Some(None)` caches a rejected paired query.
    pub(super) fn get_pair(
        &self,
        key: IntrinsicKey,
        kind: PairedKind,
    ) -> Option<Option<IntrinsicSizes>> {
        if !self.enabled() {
            return None;
        }
        let state = self.state.borrow();
        let state = state.as_ref()?;
        if !state.admits(key) {
            return None;
        }
        state.paired.get(&(key, kind)).copied()
    }

    pub(super) fn insert_pair(
        &self,
        key: IntrinsicKey,
        kind: PairedKind,
        value: Option<IntrinsicSizes>,
    ) {
        if !self.enabled()
            || value.is_some_and(|sizes| {
                !sizes.min_content.is_finite() || !sizes.max_content.is_finite()
            })
        {
            return;
        }
        let mut state = self.state.borrow_mut();
        let Some(state) = state.as_mut() else {
            return;
        };
        if state.admits(key) && (state.has_capacity() || state.paired.contains_key(&(key, kind))) {
            state.paired.insert((key, kind), value);
        }
    }

    #[cfg(test)]
    pub(super) fn set_disabled(&self, disabled: bool) {
        self.disabled.set(disabled);
        // Re-enabling in the same scope must not resurrect earlier results.
        if disabled && let Some(state) = self.state.borrow_mut().as_mut() {
            state.scalar.clear();
            state.paired.clear();
            state.boxes.clear();
        }
    }
}

/// Min-/max-content widths reused for one document layout pass.
///
/// `IntrinsicMeasurementMemo` above lives only while one query holds its root
/// immutably (the borrow proves the subtree cannot change), and the query
/// ends before the box's mutable layout. So every float, inline-block, table
/// cell or grid item that measures its subtree during its own layout started
/// from nothing: level k recomputed every level below it, O(depth^2)
/// computations (59k at 140 nested floats).
///
/// This layer keeps the scalars for the whole `layout_geometry` pass, keyed by
/// `node_id` (addresses are not stable across the pass: probes clone and drop
/// subtrees) plus every input `IntrinsicKey` carries: both fonts, the
/// percentage width basis, the containing and forced (stretched) content
/// heights, the viewport and scale, the query-container sizes and
/// `honor_width`, per min/max kind. The rest of a width's inputs is the
/// subtree's style and content, which a pass changes only as follows.
/// - Temporary style overrides (flex items' display and margins, grid items'
///   forced sizes, a grid's expanded tracks, `automatic_block_size`'s
///   heights, position-try candidates, measuring copies with forced widths):
///   the box doing the override measures itself or the overridden children,
///   never an ancestor. So an entry records the style `Arc`s of the node and
///   its children and answers only while they are the same allocations. The
///   entry's own references make any `Arc::make_mut` on those styles copy, so
///   an override (or a field-by-field restore) always shows as a new
///   pointer, and a pointer restore returns the original one. Anonymous
///   wrappers rebuilt mid-pass change the children and miss as well.
/// - Permanent changes after an ancestor measured the box: `empty-cells:
///   hide` drops an empty cell's borders after the table measured it (that
///   cell and its ancestors are not admitted), and container-query
///   resolution restyles a whole subtree (`invalidate` drops everything).
/// - Vertical writing modes transpose styles deeper than one level and
///   measure copies. The layer excludes vertical subtrees and their ancestors,
///   and does not answer during a vertical logical-axis pass.
/// - Hidden inputs that are not in the key (spanner skipping, a grid's
///   percentage repeat basis, a used-border override): the engine does not
///   consult the layer while one is set (`LayoutEngine::intrinsic_pass_key`).
/// - A computation cut short by the depth limit is never stored.
/// The layer is dropped at the end of the pass and nothing survives into the
/// next one, so it needs no dirty-bit bookkeeping (node ids are reused after
/// removal). LayoutBox and WebCore are unchanged.
#[derive(Default)]
pub(super) struct IntrinsicPassMemo {
    state: RefCell<Option<PassState>>,
}

struct PassEntry {
    value: f32,
    /// The node's style, then its light and shadow children's.
    styles: Box<[std::sync::Arc<crate::types::ComputedStyle>]>,
}

struct PassState {
    eligible: HashSet<u32, super::fast_hash::FastBuildHasher>,
    scalar: HashMap<(IntrinsicKey, IntrinsicKind), PassEntry, super::fast_hash::FastBuildHasher>,
}

/// Ends the pass layer when dropped.
pub(super) struct IntrinsicPassScope<'a>(&'a IntrinsicPassMemo);

impl Drop for IntrinsicPassScope<'_> {
    fn drop(&mut self) {
        *self.0.state.borrow_mut() = None;
        #[cfg(test)]
        PASS_STATS.with(|stats| { let mut v = stats.get(); v.entries = 0; v.arcs = 0; stats.set(v) });
    }
}

fn style_sources(node: &WebCore) -> impl Iterator<Item = &std::sync::Arc<crate::types::ComputedStyle>> {
    std::iter::once(&node.style).chain(node.children.iter()
        .chain(node.shadow_root.iter().flat_map(|shadow| shadow.children.iter()))
        .map(|child| &child.style))
}

impl IntrinsicPassMemo {
    pub(super) fn begin_document_pass<'a>(&'a self, engine: &LayoutEngine, root: &WebCore)
        -> IntrinsicPassScope<'a>
    {
        *self.state.borrow_mut() = if pass_disabled() { None } else { Some(Self::admit(engine, root)) };
        IntrinsicPassScope(self)
    }

    fn admit(engine: &LayoutEngine, root: &WebCore) -> PassState {
        use crate::types::{Display, WritingMode};
        // Excludes the node and every ancestor (their widths read it).
        let excluded = |node: &WebCore| {
            node.style.layout.subgrid_columns || node.style.layout.subgrid_rows
                || engine.component_registry.get_component(&node.tag).is_some()
                || engine.component_registry.map.contains_key(&node.tag)
                || (node.style.text.empty_cells_hide
                    && matches!(node.used_display(), Display::TableCell | Display::TableHeaderCell))
        };
        let mut eligible = HashSet::default();
        let mut vertical_ids = HashSet::<_, super::fast_hash::FastBuildHasher>::default();
        let in_vertical = |node: &WebCore| node.style.text.writing_mode != WritingMode::HorizontalTB;
        let mut pending = vec![(root, 0usize, excluded(root), in_vertical(root))];
        while let Some((node, next, _, vertical)) = pending.last_mut() {
            let node = *node;
            let child = if *next < node.children.len() {
                node.children.get(*next)
            } else {
                node.shadow_root.as_ref().and_then(|shadow| shadow.children.get(*next - node.children.len()))
            };
            if let Some(child) = child {
                let vertical = *vertical || in_vertical(child);
                *next += 1;
                pending.push((child, 0, excluded(child), vertical));
                continue;
            }
            let (node, _, excluded, vertical) = pending.pop().unwrap();
            if node.node_id != 0 {
                if vertical {
                    vertical_ids.insert(node.node_id);
                } else if !excluded {
                    eligible.insert(node.node_id);
                }
            }
            if let Some((_, _, parent_excluded, _)) = pending.last_mut() {
                *parent_excluded |= excluded || vertical;
            }
        }
        // Projected nodes can retain their DOM id in another branch.
        for id in vertical_ids { eligible.remove(&id); }
        PassState { eligible, scalar: HashMap::default() }
    }

    /// Styles under a container changed mid-pass: nothing measured so far holds.
    pub(crate) fn invalidate(&self) {
        if let Some(state) = self.state.borrow_mut().as_mut() { state.scalar.clear(); }
    }

    /// Whether `node_id` may be looked up or stored now.
    #[inline]
    pub(super) fn admits(&self, node_id: u32) -> bool {
        node_id != 0 && !pass_disabled()
            && self.state.borrow().as_ref().is_some_and(|state| state.eligible.contains(&node_id))
    }

    pub(super) fn get(&self, key: IntrinsicKey, kind: IntrinsicKind, node: &WebCore) -> Option<f32> {
        let state = self.state.borrow();
        let entry = state.as_ref()?.scalar.get(&(key, kind))?;
        let mut current = style_sources(node);
        let same = entry.styles.iter().all(|held| current.next()
            .is_some_and(|style| std::sync::Arc::ptr_eq(held, style)))
            && current.next().is_none();
        #[cfg(test)]
        PASS_STATS.with(|stats| { let mut v = stats.get(); if same { v.hits += 1 } else { v.stale += 1 }; stats.set(v) });
        same.then_some(entry.value)
    }

    pub(super) fn insert(&self, key: IntrinsicKey, kind: IntrinsicKind, node: &WebCore, value: f32) {
        if !value.is_finite() { return; }
        if let Some(state) = self.state.borrow_mut().as_mut() {
            #[cfg(test)]
            let fresh: usize = style_sources(node).filter(|style| std::sync::Arc::strong_count(style) == 1).count();
            let styles: Box<[_]> = style_sources(node).cloned().collect();
            #[cfg(test)]
            let held = styles.len();
            let replaced = state.scalar.insert((key, kind), PassEntry { value, styles });
            #[cfg(test)]
            PASS_STATS.with(|stats| {
                let mut v = stats.get();
                v.entries = state.scalar.len();
                v.arcs = v.arcs + held - replaced.map_or(0, |old| old.styles.len());
                v.peak_entries = v.peak_entries.max(v.entries);
                v.peak_arcs = v.peak_arcs.max(v.arcs);
                v.newly_shared += fresh;
                stats.set(v);
            });
        }
    }
}

impl IntrinsicKey {
    /// The pass layer's key: the node by id, not by address.
    pub(super) fn for_pass(mut self, node: &WebCore) -> Self {
        self.engine = 0;
        self.node = node.node_id as usize;
        self
    }
}

#[cfg(test)]
thread_local! {
    static PASS_DISABLED: Cell<bool> = const { Cell::new(false) };
    static PASS_STATS: Cell<PassStats> = const { Cell::new(PassStats {
        hits: 0, stale: 0, entries: 0, arcs: 0, peak_entries: 0, peak_arcs: 0, newly_shared: 0 }) };
}

/// Pass-layer counters on this thread (tests): `stale` lookups found an entry
/// whose styles had changed; `newly_shared` styles had no other owner when an
/// entry took a reference (an upper bound on the extra copies a later
/// `Arc::make_mut` of them makes); peaks of live entries and held `Arc`s.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PassStats {
    pub hits: usize, pub stale: usize, pub entries: usize, pub arcs: usize,
    pub peak_entries: usize, pub peak_arcs: usize, pub newly_shared: usize,
}

#[cfg(test)]
impl PassStats {
    /// Approximate peak bytes: map slots plus the held `Arc` pointers.
    pub(crate) fn peak_bytes(&self) -> usize {
        self.peak_entries * (std::mem::size_of::<((IntrinsicKey, IntrinsicKind), PassEntry)>() + 8)
            + self.peak_arcs * std::mem::size_of::<usize>()
    }
}

#[cfg(test)]
pub(crate) fn pass_stats() -> PassStats { PASS_STATS.with(Cell::get) }
#[cfg(test)]
pub(crate) fn reset_pass_stats() { PASS_STATS.with(|stats| stats.set(PassStats::default())); }

/// Off under `DisableIntrinsicPassMemo`, or for a whole test process with
/// `WC_INTRINSIC_PASS_MEMO_OFF=1` (before/after probes on one binary).
#[inline]
fn pass_disabled() -> bool {
    #[cfg(test)]
    {
        static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        PASS_DISABLED.with(Cell::get)
            || *OFF.get_or_init(|| std::env::var_os("WC_INTRINSIC_PASS_MEMO_OFF").is_some_and(|v| v == "1"))
    }
    #[cfg(not(test))]
    { false }
}

/// Test switch: measure every intrinsic size without the pass layer.
#[cfg(test)]
pub(crate) struct DisableIntrinsicPassMemo(bool);
#[cfg(test)]
impl DisableIntrinsicPassMemo {
    pub(crate) fn new(disabled: bool) -> Self { Self(PASS_DISABLED.with(|flag| flag.replace(disabled))) }
}
#[cfg(test)]
impl Drop for DisableIntrinsicPassMemo {
    fn drop(&mut self) { PASS_DISABLED.with(|flag| flag.set(self.0)); }
}

/// Pass-layer hits on this thread so far.
#[cfg(test)]
pub(crate) fn pass_hits() -> usize { PASS_STATS.with(Cell::get).hits }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CssLength;

    #[test]
    fn intrinsic_child_box_reuse_obeys_full_keys_scope_disable_finiteness_and_shared_cap() {
        let engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let memo = IntrinsicMeasurementMemo::default();
        let base = key(&engine, &root);
        let value = ResolvedBox { padding_left: 3.0, content_width: Some(17.0), ..Default::default() };
        memo.insert_box(base, value);
        assert!(memo.get_box(base).is_none());
        {
            let _scope = memo.begin(&engine, &root);
            memo.insert_box(base, value);
            assert_eq!(format!("{:?}", memo.get_box(base).unwrap()), format!("{value:?}"));
            for change in 0..8 {
                let mut other = base;
                match change {
                    0 => other.fonts[0] = 20.0f32.to_bits(),
                    1 => other.fonts[1] = 24.0f32.to_bits(),
                    2 => other.width = Some(200.0f32.to_bits()),
                    3 => other.viewport_scale[0] = (f32::from_bits(base.viewport_scale[0]) + 1.0).to_bits(),
                    4 => other.viewport_scale[2] = 2.0f32.to_bits(),
                    5 => other.query[0] = Some(80.0f32.to_bits()),
                    6 => other.query_vertical = !other.query_vertical,
                    _ => other.used_borders = Some((99, [1.0f32.to_bits(); 4])),
                }
                assert_ne!(other, base, "fixture must change input {change}");
                assert!(memo.get_box(other).is_none(), "input change {change}");
            }
            let mut nonfinite = base;
            nonfinite.width = Some(77.0f32.to_bits());
            memo.insert_box(nonfinite, ResolvedBox { margin_left: f32::NAN, ..value });
            assert!(memo.get_box(nonfinite).is_none());
            memo.set_disabled(true);
            assert!(memo.get_box(base).is_none());
            memo.set_disabled(false);
            assert!(memo.get_box(base).is_none(), "reenabling must not resurrect boxes");
            for index in 0..MAX_ENTRIES {
                let mut scalar = base;
                scalar.width = Some((index as f32).to_bits());
                memo.insert_scalar(scalar, IntrinsicKind::Minimum, 1.0);
            }
            memo.insert_box(base, value);
            assert!(memo.get_box(base).is_none(), "boxes share the existing capacity bound");
        }
        assert!(memo.get_box(base).is_none());
        let _next = memo.begin(&engine, &root);
        assert!(memo.get_box(base).is_none(), "no result survives an immutable scope");
    }

    #[test]
    fn intrinsic_child_box_reuse_rejects_subgrid_admission() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        std::sync::Arc::make_mut(&mut root.style).layout.subgrid_columns = true;
        let memo = IntrinsicMeasurementMemo::default();
        let _scope = memo.begin(&engine, &root);
        let base = key(&engine, &root);
        memo.insert_box(base, ResolvedBox::default());
        assert!(memo.get_box(base).is_none());
    }

    fn key(engine: &LayoutEngine, node: &WebCore) -> IntrinsicKey {
        IntrinsicKey::new(
            engine,
            node,
            16.0,
            16.0,
            true,
            None,
            IntrinsicHeightBasis::default(),
        )
    }

    #[test]
    fn propagated_admission_removes_child_hash_probes_with_exact_exclusions() {
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("widget",
            std::sync::Arc::new(|_, _| (1.0, 1.0)),
            std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        let mut root = WebCore::new("div");
        for _ in 0..8 {
            let mut branch = WebCore::new("div");
            branch.children.extend((0..8).map(|_| WebCore::new("span")));
            root.children.push(branch);
        }
        root.shadow_root = Some(Box::new(crate::types::ShadowRoot {
            children: (0..8).map(|_| WebCore::new("span")).collect(),
            stylesheet: crate::css::Stylesheet::default(),
            document_stylesheets: Vec::new(), style_scope_roots: Vec::new(), mode: crate::types::ShadowMode::Open,
            node_id: 0, delegates_focus: false,
            slot_assignment: crate::types::SlotAssignment::Named,
            clonable: false, serializable: false, adopted_stylesheets: Vec::new(),
            slot_own_children: Vec::new(),
            manual_slots: Vec::new(),
        }));
        let actual = IntrinsicMeasurementMemo::default();
        let reference = IntrinsicMeasurementMemo::default();
        reference.reference_admission.set(true);
        let a = actual.collect_eligible(&engine, &root);
        let b = reference.collect_eligible(&engine, &root);
        assert_eq!(a, b);
        assert_eq!(a.len(), 81);
        assert_eq!(actual.admission_nodes.get(), 81);
        assert_eq!(reference.admission_nodes.get(), 81);
        assert_eq!(actual.admission_child_probes.get(), 0);
        assert_eq!(reference.admission_child_probes.get(), 80);
        {
            let _scope = actual.begin(&engine, &root);
            actual.insert_scalar(key(&engine, &root), IntrinsicKind::Minimum, 42.0);
            assert_eq!(actual.get_scalar(key(&engine, &root), IntrinsicKind::Minimum), Some(42.0));
        }
        assert!(actual.state.borrow().is_none());

        // Each fresh scope must observe exclusions acquired after the old one.
        // An excluded host must still admit its independent light/shadow siblings.
        root.children[0].children[0].tag = "widget".into();
        std::sync::Arc::make_mut(&mut root.children[1].style).layout.subgrid_rows = true;
        std::sync::Arc::make_mut(
            &mut root.shadow_root.as_mut().unwrap().children[0].style).layout.subgrid_columns = true;
        for excluded in [true, false] {
            if !excluded {
                root.children[0].children[0].tag = "span".into();
                std::sync::Arc::make_mut(&mut root.children[1].style).layout.subgrid_rows = false;
                std::sync::Arc::make_mut(
                    &mut root.shadow_root.as_mut().unwrap().children[0].style).layout.subgrid_columns = false;
            }
            let _a = actual.begin(&engine, &root);
            let _b = reference.begin(&engine, &root);
            assert_eq!(actual.get_scalar(key(&engine, &root), IntrinsicKind::Minimum), None);
            let a = actual.state.borrow();
            let b = reference.state.borrow();
            assert_eq!(a.as_ref().unwrap().eligible, b.as_ref().unwrap().eligible);
            assert_eq!(a.as_ref().unwrap().eligible.contains(&(&root as *const WebCore as usize)),
                !excluded);
            assert!(a.as_ref().unwrap().eligible.contains(
                &(&root.children[2] as *const WebCore as usize)));
            assert!(a.as_ref().unwrap().eligible.contains(
                &(&root.shadow_root.as_ref().unwrap().children[1] as *const WebCore as usize)));
        }
    }

    #[test]
    fn propagated_admission_deep_chain_uses_one_completion_per_node() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        for _ in 0..256 {
            let mut parent = WebCore::new("div");
            parent.children.push(root);
            root = parent;
        }
        let actual = IntrinsicMeasurementMemo::default();
        let reference = IntrinsicMeasurementMemo::default();
        reference.reference_admission.set(true);
        assert_eq!(actual.collect_eligible(&engine, &root),
            reference.collect_eligible(&engine, &root));
        assert_eq!(actual.admission_nodes.get(), 257);
        assert_eq!(reference.admission_nodes.get(), 257);
        assert_eq!(actual.admission_child_probes.get(), 0);
        assert_eq!(reference.admission_child_probes.get(), 256);
    }

    fn assert_admission_geometry(actual: &WebCore, reference: &WebCore) {
        assert_eq!(actual.tag, reference.tag);
        assert_eq!(actual.style.as_ref(), reference.style.as_ref());
        let a = &actual.layout;
        let b = &reference.layout;
        assert_eq!([a.content_rect, a.padding_rect, a.border_rect, a.margin_rect],
            [b.content_rect, b.padding_rect, b.border_rect, b.margin_rect], "{}", actual.tag);
        assert_eq!([a.baseline, a.scroll_width, a.scroll_height, a.scroll_left, a.scroll_top],
            [b.baseline, b.scroll_width, b.scroll_height, b.scroll_left, b.scroll_top]);
        assert_eq!(a.box_fragments, b.box_fragments);
        assert_eq!((a.abs_static_x, a.abs_static_y), (b.abs_static_x, b.abs_static_y));
        assert_eq!((a.last_containing_width, a.last_containing_height,
            a.last_forced_width, a.last_forced_height, a.last_independent_formatting_context),
            (b.last_containing_width, b.last_containing_height,
            b.last_forced_width, b.last_forced_height, b.last_independent_formatting_context));
        assert_eq!(a.line_cache.len(), b.line_cache.len());
        for (a, b) in a.line_cache.iter().zip(&b.line_cache) {
            assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                a.extra_space_per_word, a.text_x_offset],
                [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                b.extra_space_per_word, b.text_x_offset]);
            assert_eq!(a.char_x, b.char_x);
        }
        assert_eq!(actual.children.len(), reference.children.len());
        for (a, b) in actual.children.iter().zip(&reference.children) {
            assert_admission_geometry(a, b);
        }
        match (&actual.shadow_root, &reference.shadow_root) {
            (Some(a), Some(b)) => {
                assert_eq!(a.children.len(), b.children.len());
                for (a, b) in a.children.iter().zip(&b.children) {
                    assert_admission_geometry(a, b);
                }
            }
            (None, None) => {}
            _ => panic!("shadow topology mismatch"),
        }
    }

    #[test]
    fn propagated_admission_preserves_flex_grid_table_resize_mutation_geometry() {
        let source = "<style>body{margin:0}.row{display:flex;align-items:baseline;gap:7px}\
            .grid{display:grid;grid-template-columns:minmax(min-content,1fr) auto;gap:5px}\
            table{border-collapse:collapse}td{border:1px solid;padding:3px}\
            .column{display:flex;flex-direction:column}</style>\
            <div class=row><div class=grid><div id=leaf>short words</div>\
            <div>second item</div><div>third item</div></div>\
            <table><caption>table caption</caption><tr><td>first cell words</td>\
            <td><div class=column><div>nested flex words</div></div></td></tr>\
            <tr><td colspan=2>spanning cell content</td></tr></table></div>";
        let mut actual = crate::parse_html(source);
        let mut reference = crate::parse_html(source);
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        reference_engine.intrinsic_measurement_memo.reference_admission.set(true);
        for (width, text, padding) in [(480.0, "short words", 0),
            (240.0, "a much longer replacement with wrapping words", 5),
            (640.0, "a much longer replacement with wrapping words", 5),
            (480.0, "short words", 0)] {
            for doc in [&mut actual, &mut reference] {
                let id = doc.get_element_by_id("leaf").unwrap();
                doc.set_text_content(id, text);
                doc.set_attribute(id, "style", &format!("padding:{padding}px"));
            }
            engine.layout(&mut actual, width);
            reference_engine.layout(&mut reference, width);
            assert_admission_geometry(&actual.root, &reference.root);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            assert!(!reference_engine.intrinsic_measurement_memo.is_active());
            let id = actual.get_element_by_id("leaf").unwrap();
            let leaf = actual.get_node(id).unwrap();
            assert_eq!(leaf.layout.resolved_pad_top, padding as f32);
            assert_eq!(actual.root.layout.last_containing_width, width);
        }
        assert!(engine.intrinsic_measurement_memo.admission_nodes.get() > 0);
        assert_eq!(engine.intrinsic_measurement_memo.admission_nodes.get(),
            reference_engine.intrinsic_measurement_memo.admission_nodes.get());
        assert_eq!(engine.intrinsic_measurement_memo.admission_child_probes.get(), 0);
        assert!(reference_engine.intrinsic_measurement_memo.admission_child_probes.get() > 0);
    }

    #[test]
    fn active_check_tracks_scopes_and_disable_without_retaining_a_borrow() {
        let engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let memo = IntrinsicMeasurementMemo::default();
        assert!(!memo.is_active());
        {
            let _outer = memo.begin(&engine, &root);
            assert!(memo.is_active());
            {
                let _nested = memo.begin(&engine, &root);
                assert!(memo.is_active());
                memo.insert_scalar(key(&engine, &root), IntrinsicKind::Minimum, 1.0);
                memo.set_disabled(true);
                assert!(!memo.is_active());
                memo.set_disabled(false);
                assert!(memo.is_active());
            }
            assert!(memo.is_active());
        }
        assert!(!memo.is_active());
    }

    #[test]
    fn nested_scopes_share_and_outer_exit_clears() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        root.children.push(WebCore::new("span"));
        let memo = IntrinsicMeasurementMemo::default();
        let root_key = key(&engine, &root);
        memo.insert_scalar(root_key, IntrinsicKind::Minimum, 12.0);
        assert_eq!(memo.get_scalar(root_key, IntrinsicKind::Minimum), None);
        {
            let _outer = memo.begin(&engine, &root);
            memo.insert_scalar(root_key, IntrinsicKind::Minimum, 12.0);
            {
                let _nested = memo.begin(&engine, &root.children[0]);
                assert_eq!(
                    memo.get_scalar(root_key, IntrinsicKind::Minimum),
                    Some(12.0)
                );
                memo.insert_scalar(
                    key(&engine, &root.children[0]),
                    IntrinsicKind::Maximum,
                    24.0,
                );
            }
            assert_eq!(memo.state.borrow().as_ref().unwrap().depth, 1);
            assert_eq!(
                memo.get_scalar(key(&engine, &root.children[0]), IntrinsicKind::Maximum),
                Some(24.0)
            );
        }
        assert!(memo.state.borrow().is_none());
        std::sync::Arc::make_mut(&mut root.style).box_.width = CssLength::Px(50.0);
        let _next = memo.begin(&engine, &root);
        assert_eq!(
            memo.get_scalar(key(&engine, &root), IntrinsicKind::Minimum),
            None
        );
    }

    #[test]
    fn keys_preserve_every_context_and_float_bit() {
        let mut engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let base = key(&engine, &root);
        let mut variants = Vec::new();
        let mut changed = base;
        changed.honor_width = false;
        variants.push(changed);
        for index in 0..2 {
            let mut changed = base;
            changed.fonts[index] ^= 1;
            variants.push(changed);
            let mut changed = base;
            changed.heights[index] = Some(0);
            variants.push(changed);
        }
        for value in [
            0.0_f32,
            -0.0,
            f32::from_bits(0x7fc00001),
            f32::from_bits(0x7fc00002),
        ] {
            let mut changed = base;
            changed.width = Some(value.to_bits());
            variants.push(changed);
        }
        for index in 0..3 {
            let mut changed = base;
            changed.viewport_scale[index] ^= 1;
            variants.push(changed);
        }
        for index in 0..4 {
            let mut changed = base;
            changed.query[index] = Some(0);
            variants.push(changed);
        }
        let mut changed = base;
        changed.query_vertical = true;
        variants.push(changed);
        let mut changed = base;
        changed.used_borders = Some((base.node, [0; 4]));
        variants.push(changed);
        assert_eq!(
            variants.iter().copied().collect::<HashSet<_>>().len(),
            variants.len()
        );
        assert!(variants.iter().all(|variant| *variant != base));
        engine
            .query_container_sizes
            .set(crate::types::QueryContainerSizes {
                inline: Some(20.0),
                fallback_vertical: true,
                ..Default::default()
            });
        assert_ne!(key(&engine, &root), base);
        engine.viewport_w += 1.0;
        assert_ne!(key(&engine, &root).viewport_scale, base.viewport_scale);
        let memo = IntrinsicMeasurementMemo::default();
        let _scope = memo.begin(&engine, &root);
        memo.insert_scalar(base, IntrinsicKind::Minimum, 10.0);
        assert_eq!(memo.get_scalar(base, IntrinsicKind::Maximum), None);
    }

    #[test]
    fn excluded_descendants_exclude_ancestors_not_siblings_or_foreign_roots() {
        let mut engine = LayoutEngine::new();
        engine.component_registry.register(
            "widget",
            std::sync::Arc::new(|_, _| (1.0, 1.0)),
            std::sync::Arc::new(|_, _, _, _, _, _, _| {}),
        );
        let mut root = WebCore::new("div");
        let mut branch = WebCore::new("div");
        branch.children.push(WebCore::new("widget"));
        root.children.push(branch);
        root.children.push(WebCore::new("span"));
        let mut subgrid = WebCore::new("div");
        std::sync::Arc::make_mut(&mut subgrid.style).layout.subgrid_rows = true;
        root.children.push(subgrid);
        let foreign = WebCore::new("div");
        let memo = IntrinsicMeasurementMemo::default();
        let _scope = memo.begin(&engine, &root);
        for node in [
            &root,
            &root.children[0],
            &root.children[0].children[0],
            &root.children[2],
            &foreign,
        ] {
            memo.insert_scalar(key(&engine, node), IntrinsicKind::Minimum, 1.0);
            assert_eq!(
                memo.get_scalar(key(&engine, node), IntrinsicKind::Minimum),
                None
            );
        }
        let _nested = memo.begin(&engine, &foreign);
        memo.insert_scalar(key(&engine, &foreign), IntrinsicKind::Minimum, 1.0);
        assert_eq!(
            memo.get_scalar(key(&engine, &foreign), IntrinsicKind::Minimum),
            None
        );
        memo.insert_scalar(key(&engine, &root.children[1]), IntrinsicKind::Minimum, 2.0);
        assert_eq!(
            memo.get_scalar(key(&engine, &root.children[1]), IntrinsicKind::Minimum),
            Some(2.0)
        );
    }

    #[test]
    fn paired_none_disable_and_combined_capacity() {
        let engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let memo = IntrinsicMeasurementMemo::default();
        let base = key(&engine, &root);
        assert!(memo.get_pair(base, PairedKind::Grid).is_none());
        let _scope = memo.begin(&engine, &root);
        memo.insert_pair(base, PairedKind::Grid, None);
        assert!(matches!(memo.get_pair(base, PairedKind::Grid), Some(None)));
        assert!(memo.get_pair(base, PairedKind::InlineMaximum).is_none());
        memo.insert_pair(
            base,
            PairedKind::InlineMaximum,
            Some(IntrinsicSizes {
                min_content: 1.0,
                max_content: 4.0,
            }),
        );
        assert_eq!(
            memo.get_pair(base, PairedKind::InlineMaximum)
                .unwrap()
                .unwrap()
                .max_content,
            4.0
        );
        memo.set_disabled(true);
        memo.insert_scalar(base, IntrinsicKind::Minimum, 1.0);
        assert!(memo.get_pair(base, PairedKind::Grid).is_none());
        memo.set_disabled(false);
        assert!(memo.get_pair(base, PairedKind::Grid).is_none());
        assert!(memo.get_pair(base, PairedKind::InlineMaximum).is_none());
        memo.insert_pair(
            base,
            PairedKind::Grid,
            Some(IntrinsicSizes {
                min_content: 2.0,
                max_content: 3.0,
            }),
        );
        assert_eq!(
            memo.get_pair(base, PairedKind::Grid)
                .unwrap()
                .unwrap()
                .max_content,
            3.0
        );
        for index in 0..MAX_ENTRIES - 1 {
            let mut different = base;
            different.width = Some(index as u32);
            memo.insert_scalar(different, IntrinsicKind::Minimum, index as f32);
        }
        let mut overflow = base;
        overflow.width = Some(u32::MAX);
        memo.insert_scalar(overflow, IntrinsicKind::Minimum, 9.0);
        memo.insert_pair(overflow, PairedKind::Grid, None);
        assert_eq!(memo.get_scalar(overflow, IntrinsicKind::Minimum), None);
        assert!(memo.get_pair(overflow, PairedKind::Grid).is_none());
        memo.insert_pair(base, PairedKind::Grid, None);
        assert!(matches!(memo.get_pair(base, PairedKind::Grid), Some(None)));
        assert_eq!(
            memo.state.borrow().as_ref().unwrap().scalar.len(),
            MAX_ENTRIES - 1
        );
    }

    #[test]
    fn outer_drop_before_nested_never_restores_or_clears_a_new_scope() {
        let engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let memo = IntrinsicMeasurementMemo::default();
        let outer = memo.begin(&engine, &root);
        let nested = memo.begin(&engine, &root);
        drop(outer);
        assert!(memo.state.borrow().is_none());
        let _new = memo.begin(&engine, &root);
        memo.insert_scalar(key(&engine, &root), IntrinsicKind::Minimum, 7.0);
        drop(nested);
        assert_eq!(
            memo.get_scalar(key(&engine, &root), IntrinsicKind::Minimum),
            Some(7.0)
        );
    }

    #[test]
    fn shadow_subgrid_excludes_host_but_keeps_ordinary_shadow_sibling() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        root.attach_shadow(crate::types::ShadowMode::Open, "");
        let shadow = root.shadow_root.as_mut().unwrap();
        let mut excluded = WebCore::new("div");
        std::sync::Arc::make_mut(&mut excluded.style).layout.subgrid_columns = true;
        shadow.children.push(excluded);
        shadow.children.push(WebCore::new("span"));
        let memo = IntrinsicMeasurementMemo::default();
        let _scope = memo.begin(&engine, &root);
        let shadow = root.shadow_root.as_ref().unwrap();
        for node in [&root, &shadow.children[0]] {
            memo.insert_pair(key(&engine, node), PairedKind::InlineMaximum, None);
            assert!(
                memo.get_pair(key(&engine, node), PairedKind::InlineMaximum)
                    .is_none()
            );
        }
        let sibling = key(&engine, &shadow.children[1]);
        memo.insert_pair(sibling, PairedKind::InlineMaximum, None);
        assert!(matches!(
            memo.get_pair(sibling, PairedKind::InlineMaximum),
            Some(None)
        ));
    }

    #[test]
    fn miss_allows_nested_evaluation_and_nonfinite_results_are_not_retained() {
        let engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let memo = IntrinsicMeasurementMemo::default();
        let _scope = memo.begin(&engine, &root);
        let query = key(&engine, &root);
        let value = memo
            .get_scalar(query, IntrinsicKind::Minimum)
            .unwrap_or_else(|| {
                let _nested = memo.begin(&engine, &root);
                memo.insert_pair(query, PairedKind::InlineMaximum, None);
                8.0
            });
        memo.insert_scalar(query, IntrinsicKind::Minimum, value);
        assert_eq!(memo.get_scalar(query, IntrinsicKind::Minimum), Some(8.0));
        memo.insert_scalar(query, IntrinsicKind::Maximum, f32::NAN);
        memo.insert_pair(
            query,
            PairedKind::Grid,
            Some(IntrinsicSizes {
                min_content: 0.0,
                max_content: f32::INFINITY,
            }),
        );
        assert!(memo.get_scalar(query, IntrinsicKind::Maximum).is_none());
        assert!(memo.get_pair(query, PairedKind::Grid).is_none());
    }

    #[test]
    fn pass_memo_keeps_independent_horizontal_branches_eligible() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        root.node_id = 1;
        let mut vertical = WebCore::new("section");
        vertical.node_id = 2;
        std::sync::Arc::make_mut(&mut vertical.style).text.writing_mode =
            crate::types::WritingMode::VerticalRL;
        let mut orthogonal = WebCore::new("div");
        orthogonal.node_id = 3;
        vertical.children.push(orthogonal);
        let mut horizontal = WebCore::new("section");
        horizontal.node_id = 4;
        root.children.extend([vertical, horizontal]);

        let memo = IntrinsicPassMemo::default();
        let _pass = memo.begin_document_pass(&engine, &root);
        assert!(!memo.admits(1));
        assert!(!memo.admits(2));
        assert!(!memo.admits(3));
        assert!(memo.admits(4));
    }
}
