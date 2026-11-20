//! Initial and authenticated settled cascade preparation using the canonical owned cursor.
//! Frame scheduling must opt in; this module never replaces a live document.

use super::{CascadeCursor, ColorSchemePreference, CssRule, Stylesheet};
use super::view_transition::ViewTransitionSelectorState;
use crate::types::{ComputedStyle, Document, DocumentKind, KeyframeStop, WebCore};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// The shared tree-depth limit (`layout::stack_guard::MAX_TREE_DEPTH`).
const MAX_DEPTH: usize = crate::css::MAX_CASCADE_DEPTH;

mod snapshot_timing {
    use std::time::Instant;

    pub(super) enum Stage { Inputs, SheetSource, RootDocument }

    pub(super) struct Probe {
        epoch: u64,
        input_ns: u128,
        sheet_ns: u128,
        root_document_ns: u128,
    }

    fn begin_if(profile: bool, flag: impl FnOnce() -> bool, epoch: impl FnOnce() -> u64)
        -> Option<Probe>
    {
        if !profile || !flag() { return None; }
        Some(Probe { epoch: epoch(), input_ns: 0, sheet_ns: 0, root_document_ns: 0 })
    }

    fn clock_if<T>(probe: &Option<Probe>, clock: impl FnOnce() -> T) -> Option<T> {
        probe.as_ref().map(|_| clock())
    }

    impl Probe {
        pub(super) fn begin() -> Option<Self> {
            begin_if(crate::profile::is_enabled(),
                || std::env::var_os("WEBCORE_TRACE_CASCADE_SNAPSHOT")
                    .is_some_and(|value| value == "1"),
                crate::profile::epoch)
        }

        pub(super) fn clock(probe: &Option<Self>) -> Option<Instant> {
            clock_if(probe, Instant::now)
        }

        pub(super) fn finish(probe: &mut Option<Self>, stage: Stage, start: Option<Instant>) {
            if let (Some(probe), Some(start)) = (probe, start) {
                let ns = start.elapsed().as_nanos();
                match stage {
                    Stage::Inputs => probe.input_ns += ns,
                    Stage::SheetSource => probe.sheet_ns = ns,
                    Stage::RootDocument => probe.root_document_ns = ns,
                }
            }
        }

        fn report_if_current(self, profile: bool, epoch: u64, report: impl FnOnce(Self)) {
            if profile && self.epoch == epoch { report(self); }
        }

        pub(super) fn emit(probe: Option<Self>, doc: &super::Document,
            request_epoch: u64, source_nodes: usize)
        {
            let Some(probe) = probe else { return; };
            probe.report_if_current(crate::profile::is_enabled(), crate::profile::epoch(), |probe| {
                // Separate opt-in output: ordinary resource samples have a longest-128 cap.
                let report = serde_json::json!({
                    "kind": "cascade_snapshot_timing", "profile_epoch": probe.epoch,
                    "request_epoch": request_epoch, "layout_generation": doc.layout_generation,
                    "url": doc.base_url, "source_nodes": source_nodes,
                    "input_capture_ns": probe.input_ns,
                    "stylesheet_source_clone_ns": probe.sheet_ns,
                    "root_document_clone_ns": probe.root_document_ns,
                });
                eprintln!("WEBCORE_CASCADE_SNAPSHOT {report}");
            });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn snapshot_timing_disabled_skips_environment_epoch_clock_and_report() {
            let disabled = begin_if(false, || panic!("environment"), || panic!("epoch"));
            assert!(disabled.is_none());
            assert!(clock_if(&disabled, || panic!("clock")).is_none());
            let disabled = begin_if(true, || false, || panic!("epoch"));
            assert!(clock_if(&disabled, || panic!("clock")).is_none());
            let probe = begin_if(true, || true, || 7).unwrap();
            probe.report_if_current(false, 7, |_| panic!("report"));
            let probe = begin_if(true, || true, || 7).unwrap();
            probe.report_if_current(true, 8, |_| panic!("stale report"));
        }

        #[test]
        fn snapshot_timing_current_reports_once_and_keeps_stage_values_separate() {
            let mut probe = begin_if(true, || true, || 7).unwrap();
            probe.input_ns = 11;
            probe.sheet_ns = 13;
            probe.root_document_ns = 17;
            let calls = std::cell::Cell::new(0);
            probe.report_if_current(true, 7, |probe| {
                calls.set(calls.get() + 1);
                assert_eq!((probe.epoch, probe.input_ns, probe.sheet_ns, probe.root_document_ns),
                    (7, 11, 13, 17));
            });
            assert_eq!(calls.get(), 1);
        }
    }
}

#[cfg(test)]
thread_local! {
    static FORCE_GLOBAL_CASCADE_DIRTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CASCADE_PUBLICATION_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    static ORIGINAL_PREPARED_INVALIDATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Private ownership proof: initial admission rejected formatting nodes, or
/// settled admission canonically removed them and authenticated generated input.
/// No mutable document is exposed between this boundary and source installation.
struct NormalizedCascadeSnapshot {
    document: Document,
    view_transition_state: ViewTransitionSelectorState,
}

/// Constructed only after normalized-tree ownership and canonical source
/// installation resolve the worker's environment and authenticate its index.
/// No mutable snapshot is exposed before cursor construction.
pub(super) struct PreparedCascadeSnapshot {
    document: Document,
    view_transition_state: ViewTransitionSelectorState,
}

impl PreparedCascadeSnapshot {
    pub(super) fn into_parts(self) -> (Document, ViewTransitionSelectorState) { (self.document, self.view_transition_state) }
}

pub(crate) enum CascadePreparationPoll {
    Pending,
    Ready(PreparedCascade),
    Stale,
    Unsupported,
    Retired,
}

pub(crate) enum CascadeCommitPoll {
    Pending,
    Applied,
    Stale,
    Unsupported,
    Retired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CascadeCommitError {
    Stale,
    Unsupported,
}

/// Why a prepared settled cascade cannot continue into private geometry.
pub(crate) enum BeginGeometryError {
    Refused(CascadeCommitError),
    /// The cascade is exact for the live document, but its publication starts
    /// a runtime effect (or needs settlement) that only owner layout performs.
    /// The caller may still commit it and run the full-cascade owner layout.
    Ineligible(Box<PreparedCascade>),
}

impl std::fmt::Debug for BeginGeometryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(error) => write!(f, "Refused({error:?})"),
            Self::Ineligible(_) => f.write_str("Ineligible"),
        }
    }
}

pub(crate) struct CascadePreparation {
    inputs: Option<CascadeInputs>,
    receiver: mpsc::Receiver<Option<Document>>,
    running: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    finished: bool,
}

/// A completed private snapshot, not a replacement for the live document.
pub(crate) struct PreparedCascade {
    inputs: CascadeInputs,
    snapshot: Document,
    worker: Option<Arc<AtomicBool>>,
}

pub(crate) struct JointCascadeGeometryPreparation {
    inputs: CascadeInputs,
    geometry: crate::layout::preparation::JointGeometryPreparation,
}

pub(crate) enum JointPreparationPoll {
    Pending,
    Ready,
    Stale,
    Unsupported,
}

impl JointCascadeGeometryPreparation {
    pub(crate) fn running(&self) -> bool { self.geometry.running() }

    pub(crate) fn retire(&mut self) { self.geometry.retire(); }

    pub(crate) fn identity(&self) -> crate::layout::preparation::GeometryJobIdentity {
        self.geometry.identity()
    }

    pub(crate) fn matches_identity(&self, identity: &crate::layout::preparation::GeometryJobIdentity) -> bool {
        self.geometry.matches_identity(identity)
    }

    pub(crate) fn produces_visible_checkpoints(&self) -> bool { self.geometry.produces_visible_checkpoints() }

    fn visible_identities(&self, live: &Document, engine: &crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
    ) -> Result<HashMap<u32, u32>, crate::layout::preparation::VisiblePrefixRejection> {
        use crate::layout::preparation::VisiblePrefixRejection as Reject;
        if self.geometry.checkpoint_finished() { return Err(Reject::Finished); }
        if !self.inputs.matches(live, width, height, request_epoch)
            || !self.geometry.live_matches(live, engine) { return Err(Reject::Stale); }
        if !self.inputs.accepts_output_mode::<LogicalChildren>(self.geometry.snapshot()) {
            return Err(Reject::Dependencies);
        }
        joint_publication_identities(&live.root, &self.geometry.snapshot().root).ok_or(Reject::Mapping)
    }

    pub(crate) fn poll_visible(&mut self, live: &Document, engine: &crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
    ) -> Result<Option<crate::layout::preparation::VisibleGeometrySnapshot>,
        crate::layout::preparation::VisiblePrefixRejection> {
        // Empty/disabled/already-admitted channels must not walk the document.
        let Some(snapshot) = self.geometry.take_visible_snapshot()? else { return Ok(None); };
        let identities = self.visible_identities(live, engine, width, height, request_epoch)?;
        self.geometry.admit_visible_snapshot(live, engine, snapshot, width, height, &identities).map(Some)
    }

    pub(crate) fn validate_visible_checkpoint(&self, live: &Document, engine: &crate::layout::LayoutEngine,
        snapshot: &crate::layout::preparation::VisibleGeometrySnapshot,
        width: f32, height: f32, request_epoch: u64,
    ) -> Result<(), crate::layout::preparation::VisiblePrefixRejection> {
        let identities = self.visible_identities(live, engine, width, height, request_epoch)?;
        self.geometry.validate_visible_checkpoint(live, engine, snapshot, width, height, &identities)
    }

    pub(crate) fn poll(&mut self, live: &Document, engine: &mut crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
    ) -> JointPreparationPoll {
        if !self.inputs.matches(live, width, height, request_epoch) {
            self.retire();
            return JointPreparationPoll::Stale;
        }
        use crate::layout::preparation::PreparationPoll;
        match self.geometry.poll(live, engine, width, height) {
            PreparationPoll::Pending => JointPreparationPoll::Pending,
            PreparationPoll::Applied => JointPreparationPoll::Ready,
            PreparationPoll::Stale => JointPreparationPoll::Stale,
            _ => JointPreparationPoll::Unsupported,
        }
    }

    pub(crate) fn commit(self, live: &mut Document, engine: &mut crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
    ) -> Result<(), CascadeCommitError> {
        if !self.inputs.matches(live, width, height, request_epoch)
            || !self.geometry.live_matches(live, engine) { return Err(CascadeCommitError::Stale); }
        if !self.inputs.accepts_output_mode::<LogicalChildren>(self.geometry.snapshot()) {
            return Err(CascadeCommitError::Unsupported);
        }
        let identities = joint_publication_identities(&live.root, &self.geometry.snapshot().root)
            .ok_or(CascadeCommitError::Unsupported)?;
        if !self.geometry.validate_publication(live, engine, &identities) {
            return Err(CascadeCommitError::Unsupported);
        }
        let anchors = crate::layout::preparation::JointGeometryPreparation::capture_scroll(live, width, height);
        self.geometry.publish(live, engine, width, height, anchors, publish_joint_fields);
        Ok(())
    }
}

struct Completion {
    running: Arc<AtomicBool>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

#[derive(Clone)]
struct NodeInput {
    id: u32,
    tag: String,
    text: String,
    attrs: crate::dom::attrs::AttrMap,
    namespaces: Arc<crate::types::NamespaceMetadata>,
    style: Arc<ComputedStyle>,
    children: usize,
    value: Option<String>,
    data: HashMap<String, String>,
    top_layer: Option<crate::types::TopLayerKind>,
    counter_symbol_image: bool,
    generated_content_image: bool,
    flags: [bool; 12],
    layout_input: CascadeLayoutInput,
}

#[derive(Clone, Copy)]
struct CascadeLayoutInput {
    flags: [bool; 4],
    intrinsic_width: u32,
}

impl CascadeLayoutInput {
    fn capture(node: &WebCore) -> Self {
        Self { flags: [node.layout.layout_dirty, node.layout.intrinsic_dirty,
            node.layout.paint_dirty, node.has_dirty_layout_descendant],
            intrinsic_width: node.layout.cached_intrinsic_w.get().to_bits() }
    }
}

type CascadeLayoutInputs = HashMap<u32, CascadeLayoutInput>;

impl NodeInput {
    fn capture(node: &WebCore) -> Self {
        Self {
            id: node.node_id,
            tag: node.tag.clone(),
            text: node.text.clone(),
            attrs: node.attributes.clone(),
            namespaces: node.namespaces.clone(),
            style: node.style.clone(),
            children: node.children.len(),
            value: node.value_state.clone(),
            data: node.data.clone(),
            top_layer: node.top_layer_kind,
            counter_symbol_image: node.counter_symbol_image,
            generated_content_image: node.generated_content_image,
            flags: Self::flags(node),
            layout_input: CascadeLayoutInput::capture(node),
        }
    }

    fn flags(node: &WebCore) -> [bool; 12] {
        [
            node.checkedness,
            node.selectedness,
            node.dirty_checked,
            node.dirty_selectedness,
            node.dirty_value,
            node.autofilled,
            node.parser_suppressed,
            node.media_paused,
            node.media_ended,
            node.media_seeking,
            node.media_muted,
            node.custom_element_upgraded,
        ]
    }

    fn same_topology(&self, node: &WebCore) -> bool {
        self.id == node.node_id
            && self.tag == node.tag
            && self.text == node.text
            && self.children == node.children.len()
            && self.attrs == node.attributes
            && self.namespaces == node.namespaces
            && node.shadow_root.is_none()
            && !crate::types::is_projected_slot_subtree(node)
    }

    fn matches(&self, node: &WebCore) -> bool {
        self.same_topology(node)
            && !crate::svg::animation::has_svg_class_timeline(node)
            && (Arc::ptr_eq(&self.style, &node.style) || self.style.as_ref() == node.style.as_ref())
            && self.value == node.value_state
            && self.data == node.data
            && self.top_layer == node.top_layer_kind
            && self.counter_symbol_image == node.counter_symbol_image
            && self.generated_content_image == node.generated_content_image
            && self.flags == Self::flags(node)
    }
}

struct CascadeOutputFailure {
    reason: &'static str,
    tag: String,
    node_id: u32,
}

fn reject_cascade_output<const DIAGNOSTIC: bool>(
    failure: &mut Option<CascadeOutputFailure>, node: &WebCore, reason: &'static str,
) -> bool {
    if DIAGNOSTIC && failure.is_none() {
        *failure = Some(CascadeOutputFailure { reason, tag: node.tag.clone(), node_id: node.node_id });
    }
    false
}

struct CascadeInputs {
    request_epoch: u64,
    nodes: Vec<NodeInput>,
    sheet: Arc<Stylesheet>,
    sheet_prepared: bool,
    requested_viewport: [u32; 2],
    document_viewport: [u32; 3],
    environment: CascadeDocumentEnvironment,
    layout_generation: u64,
    // Physical input index and logical authored child count. Reuse captured
    // strings/styles rather than cloning raw HTML/script payloads twice.
    settled_authored: Option<Vec<(usize, usize)>>,
}

#[derive(Clone)]
pub(crate) struct CascadeDocumentEnvironment {
    base_url: String,
    navigation_url: Option<String>,
    kind: DocumentKind,
    doctype: u32,
    quirks: crate::html::doctype::QuirksMode,
    character_set: String,
    interactions: [u32; 4],
    view_transition_state: ViewTransitionSelectorState,
    keyboard_focus: bool,
    visited_urls: HashSet<String>,
    custom_validity: HashMap<u32, String>,
    color_scheme: ColorSchemePreference,
}

impl CascadeDocumentEnvironment {
    pub(crate) fn capture(doc: &Document) -> Self {
        Self {
            base_url: doc.base_url.clone(), navigation_url: doc.navigation_url.clone(),
            kind: doc.kind, doctype: doc.doctype, quirks: doc.quirks,
            character_set: doc.character_set.clone(),
            interactions: [doc.hovered_box, doc.focused_box, doc.active_box, doc.fragment_target_id()],
            view_transition_state: doc.active_view_transition_selector_state(),
            keyboard_focus: doc.keyboard_focus, visited_urls: doc.visited_urls.clone(),
            custom_validity: doc.custom_validity.clone(), color_scheme: super::color_scheme_preference(),
        }
    }

    pub(crate) fn matches(&self, doc: &Document) -> bool {
        self.base_url == doc.base_url && self.navigation_url == doc.navigation_url
            && self.kind == doc.kind && self.doctype == doc.doctype && self.quirks == doc.quirks
            && self.character_set == doc.character_set && self.keyboard_focus == doc.keyboard_focus
            && self.interactions == [doc.hovered_box, doc.focused_box, doc.active_box, doc.fragment_target_id()]
            && self.view_transition_state.matches_document(doc)
            && self.visited_urls == doc.visited_urls && self.custom_validity == doc.custom_validity
            && self.color_scheme == super::color_scheme_preference()
    }
}

// Ordered traversal records child counts as well as identities, so equal node
// counts and same-count reparents cannot authenticate a different tree.
fn walk(root: &WebCore, mut visit: impl FnMut(&WebCore)) {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        visit(node);
        pending.extend(node.children.iter().rev());
    }
}

#[cfg(test)]
thread_local! {
    static ADMISSION_TOPOLOGY_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ADMISSION_TOPOLOGY_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LIVE_VALIDATION_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LIVE_VALIDATION_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static OUTPUT_VALIDATION_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static JOINT_TREE_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static JOINT_PUBLICATION_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn supported_environment(doc: &Document, width: f32, height: f32) -> bool {
    width.is_finite() && width > 0.0
        && height.is_finite() && height > 0.0
        && doc.device_pixel_ratio.is_finite() && doc.device_pixel_ratio > 0.0
        && doc.animation_overrides.is_empty()
        && doc.active_animations.is_empty()
        && doc.transition_states.is_empty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CascadeAdmission { Plain, Settled, Unsupported }

fn classify_admission(doc: &Document, width: f32, height: f32,
    allow_settled: bool,
) -> CascadeAdmission {
    if !supported_environment(doc, width, height) { return CascadeAdmission::Unsupported; }
    #[cfg(test)]
    ADMISSION_TOPOLOGY_WALKS.with(|count| count.set(count.get() + 1));
    let mut ids = HashSet::new();
    let mut pending = vec![(&doc.root, 0)];
    let mut admission = CascadeAdmission::Plain;
    while let Some((node, depth)) = pending.pop() {
        #[cfg(test)]
        ADMISSION_TOPOLOGY_NODES.with(|count| count.set(count.get() + 1));
        if depth >= MAX_DEPTH
            || node.shadow_root.is_some()
            || crate::svg::animation::has_svg_class_timeline(node)
            || crate::types::is_projected_slot_subtree(node)
            || (node.node_id != 0 && !ids.insert(node.node_id))
        {
            return CascadeAdmission::Unsupported;
        }
        if node.tag.starts_with("::") {
            if !allow_settled || !is_generated_root(node) { return CascadeAdmission::Unsupported; }
            admission = CascadeAdmission::Settled;
        }
        if node.tag.starts_with("anonymous-") {
            if !allow_settled || !crate::layout::preparation::anonymous(node)
                || !node.text.is_empty() || !node.attributes.is_empty()
            { return CascadeAdmission::Unsupported; }
            admission = CascadeAdmission::Settled;
        }
        pending.extend(node.children.iter().map(|child| (child, depth + 1)));
    }
    admission
}

fn supported(doc: &Document, width: f32, height: f32) -> bool {
    classify_admission(doc, width, height, false) == CascadeAdmission::Plain
}

fn supported_settled(doc: &Document, width: f32, height: f32) -> bool {
    classify_admission(doc, width, height, true) != CascadeAdmission::Unsupported
}

fn settled_authored_inputs(root: &WebCore) -> Option<Vec<(usize, usize)>> {
    use crate::layout::preparation::AuthoredCursor;
    let mut physical = HashMap::new();
    walk(root, |node| { let index = physical.len(); physical.insert(node as *const WebCore as usize, index); });
    let mut nodes = vec![(0, 0)];
    let mut parents = vec![0usize; MAX_DEPTH];
    let mut cursor = AuthoredCursor::<true>::new(root);
    while let Some((node, depth)) = cursor.next().ok()? {
        let depth = depth + 1;
        if depth >= MAX_DEPTH { return None; }
        nodes[parents[depth - 1]].1 += 1;
        parents[depth] = nodes.len();
        nodes.push((*physical.get(&(node as *const WebCore as usize))?, 0));
    }
    Some(nodes)
}

impl CascadeInputs {
    fn layout_inputs(&self) -> CascadeLayoutInputs {
        let mut inputs = HashMap::new();
        let mut ambiguous = HashSet::new();
        for node in &self.nodes {
            if node.id == 0 || ambiguous.contains(&node.id) { continue; }
            if inputs.insert(node.id, node.layout_input).is_some() {
                inputs.remove(&node.id);
                ambiguous.insert(node.id);
            }
        }
        inputs
    }
    #[cfg(test)]
    fn capture(doc: &Document, width: f32, height: f32, request_epoch: u64) -> Self {
        Self::capture_timed(doc, width, height, request_epoch, &mut None)
    }

    fn capture_timed(doc: &Document, width: f32, height: f32, request_epoch: u64,
        timing: &mut Option<snapshot_timing::Probe>) -> Self
    {
        use snapshot_timing::{Probe, Stage};
        let started = Probe::clock(timing);
        let mut nodes = Vec::new();
        walk(&doc.root, |node| nodes.push(NodeInput::capture(node)));
        Probe::finish(timing, Stage::Inputs, started);
        let started = Probe::clock(timing);
        let (sheet, sheet_prepared) = doc.stylesheet.clone_for_cascade_worker_with_preparation();
        Probe::finish(timing, Stage::SheetSource, started);
        Self {
            request_epoch,
            nodes,
            sheet: Arc::new(sheet),
            sheet_prepared,
            requested_viewport: [width, height].map(f32::to_bits),
            document_viewport: [doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio]
                .map(f32::to_bits),
            environment: {
                let started = Probe::clock(timing);
                let environment = CascadeDocumentEnvironment::capture(doc);
                Probe::finish(timing, Stage::Inputs, started);
                environment
            },
            layout_generation: doc.layout_generation,
            settled_authored: None,
        }
    }

    fn matches(&self, doc: &Document, width: f32, height: f32, request_epoch: u64) -> bool {
        self.mismatch(doc, width, height, request_epoch).is_none()
    }

    /// The first input that no longer matches the live document, if any.
    fn mismatch(&self, doc: &Document, width: f32, height: f32, request_epoch: u64) -> Option<&'static str> {
        let reason = if !supported_environment(doc, width, height) { "environment-unsupported" }
            else if self.request_epoch != request_epoch { "request-epoch" }
            else if self.requested_viewport != [width, height].map(f32::to_bits) { "requested-viewport" }
            else if self.document_viewport
                != [doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio].map(f32::to_bits) { "document-viewport" }
            else if !self.environment.matches(doc) { "environment" }
            else if self.layout_generation != doc.layout_generation { "layout-generation" }
            else if !same_sheet_source(&self.sheet, &doc.stylesheet) { "stylesheet" }
            else { "" };
        if !reason.is_empty() { return Some(reason); }
        // Admission authenticated depth/IDs once. Exact ordered identities and
        // child counts below also authenticate live topology, including reparents.
        #[cfg(test)]
        LIVE_VALIDATION_WALKS.with(|count| count.set(count.get() + 1));
        let mut index = 0;
        let mut matches = true;
        walk(&doc.root, |node| {
            #[cfg(test)]
            LIVE_VALIDATION_NODES.with(|count| count.set(count.get() + 1));
            matches &= self
                .nodes
                .get(index)
                .is_some_and(|input| input.matches(node));
            index += 1;
        });
        (!matches || index != self.nodes.len()).then_some("topology")
    }

    fn accepts_output(&self, doc: &Document) -> bool {
        self.accepts_output_mode::<PhysicalChildren>(doc)
    }

    fn accepts_output_mode<C: OutputChildren>(&self, doc: &Document) -> bool {
        if crate::profile::is_enabled() {
            let epoch = crate::profile::epoch();
            let started = std::time::Instant::now();
            let mut failure = None;
            let accepted = self.accepts_output_checked::<C, true>(doc, &mut failure);
            if let Some(failure) = failure {
                let elapsed = started.elapsed();
                if std::env::var_os("WEBCORE_TRACE_CASCADE_OUTPUT").is_some() {
                    eprintln!("[cascade-output] epoch={epoch} {}#{} reason={} validation_us={}",
                        failure.tag, failure.node_id, failure.reason, elapsed.as_micros());
                }
                crate::profile::record_resource_for(epoch, "cascade-output",
                    &format!("{}#{}", failure.tag, failure.node_id), failure.reason, 0, elapsed);
                crate::profile::record_rejection("cascade-output",
                    format!("{} {}#{}", failure.reason, failure.tag, failure.node_id));
            }
            accepted
        } else {
            self.accepts_output_checked::<C, false>(doc, &mut None)
        }
    }

    fn accepts_output_checked<C: OutputChildren, const DIAGNOSTIC: bool>(
        &self, doc: &Document, failure: &mut Option<CascadeOutputFailure>,
    ) -> bool {
        #[cfg(test)]
        OUTPUT_VALIDATION_WALKS.with(|count| count.set(count.get() + 1));
        fn generated_identity(
            node: &WebCore, authored: &HashSet<u32>, seen: &mut HashSet<u32>,
        ) -> bool {
            node.node_id != 0 && node.node_id < crate::dom::events::DOCUMENT_TARGET
                && !authored.contains(&node.node_id)
                && seen.insert(node.node_id)
                && node.shadow_root.is_none()
                && !crate::types::is_projected_slot_subtree(node)
        }

        fn parts_marker<C: OutputChildren, const DIAGNOSTIC: bool>(
            node: &WebCore, owner: &WebCore, authored_ids: &HashSet<u32>, seen: &mut HashSet<u32>,
            failure: &mut Option<CascadeOutputFailure>,
        ) -> Option<bool> {
            use crate::types::{Display, GeneratedContentPart as Part, ListStylePosition, Position, WhiteSpace};
            if !owner.style.is_list_item() { return None; }
            let marker_style = owner.style.marker_style.as_deref().unwrap_or(&owner.style);
            let source = owner.style.marker_style.as_deref()
                .map_or("", |style| style.rare().content.trim());
            if source == "none" {
                return Some(reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-content-none"));
            }
            let authored = owner.style.marker_style.is_some()
                && !matches!(source, "" | "normal" | "initial" | "unset");
            let list_image = !owner.style.text.list_style_image.is_empty() && !authored;
            let counter_parts = if authored { &marker_style.rare().resolved_counter_parts }
                else { &owner.style.rare().resolved_counter_parts };
            if !list_image && (counter_parts.is_empty()
                || (!authored && !owner.style.text.list_style_image.is_empty())) { return None; }

            // Authenticate exactly the two parts-producing canonical marker
            // branches, without replaying generation or cloning an owner tree.
            let mut children = C::children(node);
            let first = match children.next() {
                Ok(first) => first,
                Err(()) => return Some(reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-parts-cursor")),
            };
            let (list_image_source, _) = super::value_parse::list_style_image_source(
                &owner.style.text.list_style_image);
            let failed = list_image && first.is_some_and(|image| image.tag == "img"
                && image.attributes.get("src").is_some_and(|src| src == list_image_source.as_ref())
                && image.image_load_failed);
            let mut expected = ComputedStyle::default();
            expected.inherit_from(marker_style);
            expected.box_.display = Display::Inline;
            expected.box_.unicode_bidi = marker_style.box_.unicode_bidi;
            if list_image { expected.text.white_space = WhiteSpace::Pre; }
            if owner.style.used_list_style_position() == ListStylePosition::Outside {
                expected.box_.display = Display::Block;
                expected.box_.position = Position::Absolute;
            }
            let parts = if list_image {
                super::cascade::list_image_marker_parts(owner,
                    list_image_source.as_ref(), failed, &mut expected)
            } else { counter_parts.clone() };
            if !parts.iter().all(|part| matches!(part, Part::Text(_) | Part::Image(_) | Part::CounterImage(_))
                || list_image && matches!(part, Part::Gradient(_))) {
                return Some(reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-parts-source"));
            }
            expected.rare_mut().resolved_counter_parts = parts.clone();
            if !node.text.is_empty() || *node.style != expected {
                return Some(reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-parts-style"));
            }
            let mut merged = Vec::new();
            super::apply::append_generated_parts(&mut merged, parts);
            let mut next = first;
            for (index, part) in merged.iter().enumerate() {
                let Some(child) = next else {
                    return Some(reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-parts-child-missing"));
                };
                if !generated_identity(child, authored_ids, seen) || !output_leaf::<C>(child) {
                    return Some(reject_cascade_output::<DIAGNOSTIC>(failure, child, "marker-parts-child-identity"));
                }
                let body = match part {
                    Part::Text(text) => child.tag == "#text" && child.text == *text
                        && child.attributes.is_empty() && !child.counter_symbol_image
                        && !child.generated_content_image,
                    Part::Image(url) | Part::CounterImage(url) => child.tag == "img" && child.text.is_empty()
                        && child.attributes.len() == 1 && child.attributes.get("src") == Some(url)
                        && child.generated_content_image
                        && child.counter_symbol_image == matches!(part, Part::CounterImage(_)),
                    Part::Gradient(_) => child.tag == super::cascade::GENERATED_GRADIENT_TAG
                        && child.text.is_empty() && child.attributes.is_empty()
                        && !child.counter_symbol_image && !child.generated_content_image,
                    _ => false,
                };
                let mut inherited = ComputedStyle::default();
                inherited.inherit_from(&expected);
                if failed && index == 0 { inherited.box_.display = Display::None; }
                if let Part::Gradient(source) = part {
                    inherited.rare_mut().content = source.clone();
                    super::cascade::size_gradient_marker_child(&mut inherited);
                }
                if !body || *child.style != inherited {
                    return Some(reject_cascade_output::<DIAGNOSTIC>(failure, child, "marker-parts-child-body"));
                }
                next = match children.next() {
                    Ok(next) => next,
                    Err(()) => return Some(reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-parts-cursor")),
                };
            }
            Some(next.is_none()
                || reject_cascade_output::<DIAGNOSTIC>(failure, node, "marker-parts-child-extra"))
        }

        fn generated<C: OutputChildren, const DIAGNOSTIC: bool>(
            node: &WebCore, owner: &WebCore, authored: &HashSet<u32>, seen: &mut HashSet<u32>,
            settled: bool,
            failure: &mut Option<CascadeOutputFailure>,
        ) -> bool {
            use crate::types::{Display, GeneratedContentPart, ListStylePosition};
            if !crate::dom::arena::is_shadow_node_id(node.node_id)
                || !generated_identity(node, authored, seen) || !node.attributes.is_empty()
            {
                return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-identity");
            }
            let image = if node.tag == "::marker" {
                if let Some(accepted) = parts_marker::<C, DIAGNOSTIC>(node, owner, authored, seen, failure) {
                    return accepted;
                }
                if !owner.style.is_list_item()
                    || (owner.style.used_list_style_position() != ListStylePosition::Inside
                        && !super::cascade::outside_text_marker(owner))
                {
                    return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-marker-owner");
                }
                let marker = owner.style.marker_style.as_deref().unwrap_or(&owner.style);
                match marker.rare().content_template.as_slice() {
                    [GeneratedContentPart::Image(url)] => Some(url.as_str()),
                    _ => None,
                }
            } else {
                let source = match node.tag.as_str() {
                    "::before" => owner.style.before_style.as_deref(),
                    "::after" => owner.style.after_style.as_deref(),
                    _ => return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-tag"),
                };
                let Some(source) = source else {
                    return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-style-missing");
                };
                // Canonical materialization retains the hypothetical display
                // while blockifying display and item participation.
                // Check the remaining style without reproducing blockification.
                let mut style = node.style.as_ref().clone();
                style.box_.display = source.box_.display;
                style.box_.block_ruby = source.box_.block_ruby;
                style.box_.normal_flow_display = source.box_.normal_flow_display;
                style.is_flex_or_grid_item = source.is_flex_or_grid_item;
                if style != *source {
                    return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-style-mismatch");
                }
                match node.style.rare().content_template.as_slice() {
                    [GeneratedContentPart::Image(url)] => Some(url.as_str()),
                    _ => None,
                }
            };
            let wrapped_text = node.tag != "::marker" && matches!(node.style.box_.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid);
            // Canonical mixed literal/image content uses the shared part merger.
            // Keep initial admission unchanged; do not infer unresolved counters.
            let parts = if node.tag == "::marker" {
                owner.style.marker_style.as_deref().unwrap_or(&owner.style)
                    .rare().content_template.as_slice()
            } else { node.style.rare().content_template.as_slice() };
            if settled && image.is_none()
                && (parts.iter().any(|part| matches!(part, GeneratedContentPart::Image(_)))
                    // A lone gradient replaces the pseudo; among other parts
                    // it is a replaced child (`cascade::generated_content_gradient`).
                    || parts.len() > 1 && parts.iter().any(|part| matches!(part, GeneratedContentPart::Gradient(_))))
            {
                if !parts.iter().all(|part| matches!(part, GeneratedContentPart::Text(_)
                    | GeneratedContentPart::Image(_) | GeneratedContentPart::Gradient(_)))
                { return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-mixed-parts"); }
                let mut merged = Vec::new();
                super::apply::append_generated_parts(&mut merged, parts.to_vec());
                // Canonical document replay rebuilds the children from the
                // resolved parts (`cascade::replay_document_generated_content`):
                // each text child holds its own part and the pseudo no text.
                if !node.text.is_empty() {
                    return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-mixed-text");
                }
                let mut children = C::children(node);
                for part in merged {
                    let Ok(Some(child)) = children.next() else {
                        return reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-mixed-child-missing");
                    };
                    if !generated_identity(child, authored, seen) || !output_leaf::<C>(child) {
                        return reject_cascade_output::<DIAGNOSTIC>(failure, child, "generated-mixed-child-identity");
                    }
                    if !match part {
                            GeneratedContentPart::Text(text) => child.tag == "#text"
                                && child.text == text && child.attributes.is_empty(),
                            GeneratedContentPart::Image(url) => child.tag == "img" && child.text.is_empty()
                                && child.attributes.len() == 1 && child.attributes.get("src") == Some(&url)
                                && !child.counter_symbol_image,
                            GeneratedContentPart::Gradient(source) =>
                                child.tag == super::cascade::GENERATED_GRADIENT_TAG && child.text.is_empty()
                                && child.attributes.is_empty() && !child.generated_content_image
                                && !child.counter_symbol_image && child.style.rare().content == source,
                        _ => false,
                    } { return reject_cascade_output::<DIAGNOSTIC>(failure, child, "generated-mixed-child-body"); }
                }
                return matches!(children.next(), Ok(None))
                    || reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-mixed-child-extra");
            }
            let mut children = C::children(node);
            let accepted = match (children.next(), children.next()) {
                (Ok(None), Ok(None)) => image.is_none() && (!wrapped_text
                    || (node.text.is_empty() && node.style.rare().content_template.is_empty())),
                (Ok(Some(child)), Ok(None)) => {
                    if !generated_identity(child, authored, seen) || !output_leaf::<C>(child)
                        || !node.text.is_empty()
                    {
                        return reject_cascade_output::<DIAGNOSTIC>(failure, child, "generated-child-identity-or-owner-text");
                    }
                    match (child.tag.as_str(), image) {
                        ("#text", None) => wrapped_text && child.attributes.is_empty()
                            && crate::dom::arena::is_shadow_node_id(child.node_id),
                        // generated_content_image uses WebCore::new("img"),
                        // whose ordinary process-global ID is already nonzero.
                        ("img", Some(url)) => child.text.is_empty() && child.attributes.len() == 1
                            && child.attributes.get("src").is_some_and(|src| src == url)
                            && !child.counter_symbol_image,
                        _ => false,
                    }
                }
                _ => false,
            };
            accepted || reject_cascade_output::<DIAGNOSTIC>(failure, node, "generated-body")
        }

        fn authored_node<C: OutputChildren, const DIAGNOSTIC: bool>(
            node: &WebCore, inputs: &[NodeInput], index: &mut usize,
            authored: &HashSet<u32>, seen: &mut HashSet<u32>, depth: usize,
            ledger: Option<&[(usize, usize)]>,
            failure: &mut Option<CascadeOutputFailure>,
        ) -> bool {
            let (physical, expected_children) = if let Some(ledger) = ledger {
                let Some(entry) = ledger.get(*index) else {
                    return reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-ledger-missing");
                };
                *entry
            } else {
                let Some(input) = inputs.get(*index) else {
                    return reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-input-missing");
                };
                (*index, input.children)
            };
            let Some(input) = inputs.get(physical) else {
                return reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-physical-input-missing");
            };
            if depth >= MAX_DEPTH || node.node_id != input.id || node.tag != input.tag
                || node.text != input.text || node.attributes != input.attrs
                || node.counter_symbol_image != input.counter_symbol_image
                || node.generated_content_image != input.generated_content_image
                || node.shadow_root.is_some() || crate::types::is_projected_slot_subtree(node)
                || node.tag.starts_with("::") || node.tag.starts_with("anonymous-")
                || (node.node_id != 0 && !seen.insert(node.node_id))
            {
                return reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-identity");
            }
            *index += 1;
            let mut children = 0;
            let mut roles = 0u8;
            let mut cursor = C::children(node);
            let mut next = match cursor.next() { Ok(next) => next,
                Err(()) => return reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-child-cursor") };
            let mut position = 0;
            while let Some(child) = next {
                next = match cursor.next() { Ok(next) => next,
                    Err(()) => return reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-child-cursor") };
                let role = match child.tag.as_str() {
                    "::marker" if position == 0 => 1,
                    "::before" if position == 0 || (position == 1 && roles == 1) => 2,
                    "::after" if next.is_none() => 4,
                    _ => 0,
                };
                if is_generated_root(child) {
                    if role == 0 || roles & role != 0 {
                        return reject_cascade_output::<DIAGNOSTIC>(failure, child, "generated-role");
                    }
                    if !generated::<C, DIAGNOSTIC>(child, node, authored, seen, ledger.is_some(), failure) {
                        return false;
                    }
                    roles |= role;
                } else {
                    children += 1;
                    if children > expected_children {
                        return reject_cascade_output::<DIAGNOSTIC>(failure, child, "authored-child-extra");
                    }
                    if !C::WRAPPED
                        && !authored_node::<C, DIAGNOSTIC>(child, inputs, index, authored, seen, depth + 1, ledger, failure)
                    { return false; }
                }
                position += 1;
            }
            children == expected_children
                || reject_cascade_output::<DIAGNOSTIC>(failure, node, "authored-child-missing")
        }

        if C::WRAPPED {
            let mut valid = true;
            walk(&doc.root, |node| {
                if crate::layout::preparation::anonymous(node) {
                    let current = node.text.is_empty() && node.attributes.is_empty()
                        && node.shadow_root.is_none() && !crate::types::is_projected_slot_subtree(node);
                    if !current { reject_cascade_output::<DIAGNOSTIC>(failure, node, "anonymous-body"); }
                    valid &= current;
                }
            });
            if !valid { return false; }
        }
        let authored: HashSet<_> = if let Some(ledger) = &self.settled_authored {
            ledger.iter().map(|(physical, _)| self.nodes[*physical].id).collect()
        } else { self.nodes.iter().map(|node| node.id).collect() };
        let mut index = 0;
        let mut seen = HashSet::new();
        if !authored_node::<C, DIAGNOSTIC>(&doc.root, &self.nodes, &mut index, &authored, &mut seen, 0,
            self.settled_authored.as_deref(), failure) { return false; }
        if C::WRAPPED {
            // One global authored cursor authenticates preorder; each owner's
            // direct child count authenticates parent boundaries without a
            // fixed cursor stack per recursively nested authored node.
            let mut cursor = crate::layout::preparation::AuthoredCursor::<true>::new(&doc.root);
            loop {
                match cursor.next() {
                    Ok(Some((node, depth))) => {
                        if !authored_node::<C, DIAGNOSTIC>(node, &self.nodes, &mut index, &authored, &mut seen,
                            depth + 1, self.settled_authored.as_deref(), failure) { return false; }
                    }
                    Ok(None) => break,
                    Err(()) => return reject_cascade_output::<DIAGNOSTIC>(failure, &doc.root, "authored-cursor"),
                }
            }
        }
        index == self.settled_authored.as_ref().map_or(self.nodes.len(), Vec::len)
            || reject_cascade_output::<DIAGNOSTIC>(failure, &doc.root, "authored-count")
    }
}

trait ChildIterator<'a> {
    fn next(&mut self) -> Result<Option<&'a WebCore>, ()>;
}

trait OutputChildren {
    const WRAPPED: bool;
    type Iter<'a>: ChildIterator<'a>;
    fn children(node: &WebCore) -> Self::Iter<'_>;
}

struct PhysicalChildren;
struct LogicalChildren;

impl OutputChildren for PhysicalChildren {
    const WRAPPED: bool = false;
    type Iter<'a> = std::slice::Iter<'a, WebCore>;
    fn children(node: &WebCore) -> Self::Iter<'_> { node.children.iter() }
}

impl<'a> ChildIterator<'a> for std::slice::Iter<'a, WebCore> {
    fn next(&mut self) -> Result<Option<&'a WebCore>, ()> { Ok(Iterator::next(self)) }
}

impl OutputChildren for LogicalChildren {
    const WRAPPED: bool = true;
    type Iter<'a> = crate::layout::preparation::AuthoredCursor<'a>;
    fn children(node: &WebCore) -> Self::Iter<'_> {
        crate::layout::preparation::AuthoredCursor::new(node)
    }
}

impl<'a> ChildIterator<'a> for crate::layout::preparation::AuthoredCursor<'a> {
    fn next(&mut self) -> Result<Option<&'a WebCore>, ()> {
        self.next_child()
    }
}

fn output_leaf<C: OutputChildren>(node: &WebCore) -> bool {
    matches!(C::children(node).next(), Ok(None))
}

fn is_generated_root(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "::before" | "::after" | "::marker")
}

fn apply_cascade_fields(live: &mut WebCore, prepared: &mut WebCore) -> Arc<ComputedStyle> {
    let previous = std::mem::replace(&mut live.style, prepared.style.clone());
    live.matched_rules = std::mem::take(&mut prepared.matched_rules);
    previous
}

// None retains the original postorder recursive invalidator for the oracle.
// Some carries a call-local obligation, never inferred from existing dirty flags.
fn publication_invalidation() -> Option<bool> {
    #[cfg(test)]
    if ORIGINAL_PREPARED_INVALIDATION.get() { return None; }
    Some(false)
}

fn inherited_publication_invalidation(previous: &ComputedStyle, prepared: &ComputedStyle,
    inherited: Option<bool>,
) -> Option<bool> {
    inherited.map(|dirty| dirty || super::cascade::cascade_style_invalidates_subtree(previous, prepared))
}

#[cfg(test)]
fn finish_prepared_cascade_node(live: &mut WebCore, prepared: &WebCore,
    previous: Arc<ComputedStyle>, inputs: &CascadeLayoutInputs, structural: bool,
) {
    finish_prepared_cascade_node_mode(live, prepared, previous, inputs, structural, None);
}

fn finish_prepared_cascade_node_mode(live: &mut WebCore, prepared: &WebCore,
    previous: Arc<ComputedStyle>, inputs: &CascadeLayoutInputs, structural: bool,
    invalidation: Option<bool>,
) {
    // The validated worker began with these flags. Publish only its new dirty
    // decisions; owner-side resource/paint changes remain authoritative.
    let input = inputs.get(&live.node_id);
    let structural = structural || input.is_none();
    if let Some(input) = input {
        let flags = CascadeLayoutInput::capture(prepared).flags;
        live.layout.layout_dirty |= flags[0] && !input.flags[0];
        live.layout.intrinsic_dirty |= flags[1] && !input.flags[1];
        live.layout.paint_dirty |= flags[2] && !input.flags[2];
        live.has_dirty_layout_descendant |= flags[3] && !input.flags[3];
        if prepared.layout.intrinsic_dirty && prepared.layout.cached_intrinsic_w.get().is_nan()
            && !f32::from_bits(input.intrinsic_width).is_nan()
        { live.layout.cached_intrinsic_w.set(f32::NAN); }
    }
    let changed = if let Some(invalidate) = invalidation {
        let changed = super::cascade::finish_cascade_style_local(live, previous);
        if invalidate {
            // Publication has finished reconciling children and restoring any
            // retained pseudo layout. Clear the final caches, not replaced ones.
            super::cascade::mark_layout_node_dirty(live);
            // Admission excludes shadows; retain exact helper semantics if a
            // standalone publication caller ever supplies one.
            if let Some(shadow) = &mut live.shadow_root {
                for child in &mut shadow.children { super::cascade::mark_layout_subtree_dirty(child); }
            }
        }
        changed
    } else { super::cascade::finish_cascade_style(live, previous) };
    #[cfg(test)]
    let structural = structural || FORCE_GLOBAL_CASCADE_DIRTY.with(|flag| flag.get());
    if structural || changed { super::cascade::mark_cascade_structure_dirty(live); }
    #[cfg(test)]
    CASCADE_PUBLICATION_WORK.with(|work| {
        let mut counts = work.get();
        counts[usize::from(structural || changed)] += 1;
        work.set(counts);
    });
    live.has_dirty_layout_descendant |= live.children.iter().any(|child|
        child.layout.layout_dirty || child.layout.intrinsic_dirty || child.has_dirty_layout_descendant);
}

// Reconcile only within one authenticated authored owner's pseudo role. Never
// transfer a decoded payload across roles or changed content-image sources.
fn reconcile_generated(live: &mut WebCore, prepared: WebCore, inputs: &CascadeLayoutInputs,
    invalidation: Option<bool>,
) {
    reconcile_generated_mode::<false>(live, prepared, inputs, invalidation);
}

fn generated_child_reusable(old: &WebCore, new: &WebCore) -> bool {
    old.tag == new.tag && (new.tag == "#text"
        || (new.tag == "img" && old.attributes.get("src") == new.attributes.get("src")
            && old.counter_symbol_image == new.counter_symbol_image
            && old.generated_content_image == new.generated_content_image))
}

fn reconcile_generated_mode<const GEOMETRY: bool>(live: &mut WebCore, mut prepared: WebCore,
    inputs: &CascadeLayoutInputs, inherited_invalidation: Option<bool>,
) {
    if GEOMETRY { joint_publication_visit(); }
    let invalidation = if GEOMETRY { None } else {
        inherited_publication_invalidation(&live.style, &prepared.style, inherited_invalidation)
    };
    if !GEOMETRY && is_generated_root(live) {
        let worker_layout = std::mem::take(&mut prepared.layout);
        if super::cascade::preserve_cascade_pseudo_layout(&mut prepared, live) {
            live.layout = std::mem::take(&mut prepared.layout);
        }
        prepared.layout = worker_layout;
    }
    let background_matches = live.style.background.background_image_url == prepared.style.background.background_image_url;
    if !background_matches {
        live.bg_image_data = prepared.bg_image_data.take();
        live.bg_image_width = prepared.bg_image_width;
        live.bg_image_height = prepared.bg_image_height;
        live.bg_image_ratio_only = prepared.bg_image_ratio_only;
        live.bg_image_resolution = prepared.bg_image_resolution;
    }
    let layers_match = live.style.rare().additional_background_layers.len()
        == prepared.style.rare().additional_background_layers.len()
        && live.style.rare().additional_background_layers.iter()
            .zip(&prepared.style.rare().additional_background_layers)
            .all(|(old, new)| old.image_url == new.image_url);
    if !layers_match {
        live.additional_bg_images = std::mem::take(&mut prepared.additional_bg_images);
    }
    live.svg_background_sources.retain(|source| source.matches_source(&prepared.style));
    for source in std::mem::take(&mut prepared.svg_background_sources) {
        if source.matches_source(&prepared.style)
            && !live.svg_background_sources.iter().any(|old| old.layer_index == source.layer_index)
        {
            live.svg_background_sources.push(source);
        }
    }
    if live.style.rare().mask_image_url != prepared.style.rare().mask_image_url
        || live.style.rare().additional_mask_images != prepared.style.rare().additional_mask_images
    {
        live.mask_images = std::mem::take(&mut prepared.mask_images);
    }
    let structural = live.text != prepared.text || live.children.len() != prepared.children.len()
        || live.children.iter().zip(&prepared.children).any(|(old, new)|
            !generated_child_reusable(old, new) || old.text != new.text);
    let mut previous = if GEOMETRY {
        let mut logical = std::collections::VecDeque::new();
        for child in std::mem::take(&mut live.children) {
            crate::layout::preparation::flatten_authored_owned(child, &mut logical);
        }
        logical
    } else { std::collections::VecDeque::from(std::mem::take(&mut live.children)) };
    fn rebuild<const GEOMETRY: bool>(mut child: WebCore,
        previous: &mut std::collections::VecDeque<WebCore>,
        inputs: &CascadeLayoutInputs,
        invalidation: Option<bool>,
    ) -> WebCore {
        if GEOMETRY {
            joint_publication_visit();
            if crate::layout::preparation::anonymous(&child) {
                child.children = std::mem::take(&mut child.children).into_iter()
                    .map(|child| rebuild::<GEOMETRY>(child, previous, inputs, invalidation)).collect();
                return child;
            }
        }
        let old = previous.pop_front().filter(|old| generated_child_reusable(old, &child));
        if let Some(mut old) = old {
            let invalidation = if GEOMETRY { None } else {
                inherited_publication_invalidation(&old.style, &child.style, invalidation)
            };
            let changed_text = old.text != child.text;
            let previous_style = apply_cascade_fields(&mut old, &mut child);
            old.text = std::mem::take(&mut child.text);
            if !GEOMETRY {
                // Authenticated generated children are leaves. Preserve the
                // recursive effect on any unvisited retained children too.
                if invalidation == Some(true) {
                    for child in &mut old.children { super::cascade::mark_layout_subtree_dirty(child); }
                }
                finish_prepared_cascade_node_mode(&mut old, &child, previous_style, inputs, changed_text, invalidation);
            }
            if GEOMETRY {
                super::cascade::mark_cascade_structure_dirty(&mut old);
                crate::layout::preparation::commit_node(&mut old, &mut child);
            }
            old
        } else {
            if invalidation == Some(true) { super::cascade::mark_layout_subtree_dirty(&mut child); }
            child
        }
    }
    let mut children = Vec::with_capacity(prepared.children.len());
    for child in std::mem::take(&mut prepared.children) {
        children.push(rebuild::<GEOMETRY>(child, &mut previous, inputs, invalidation));
    }
    let previous_style = apply_cascade_fields(live, &mut prepared);
    live.text = std::mem::take(&mut prepared.text);
    live.children = children;
    if !GEOMETRY { finish_prepared_cascade_node_mode(live, &prepared, previous_style, inputs, structural, invalidation); }
    if GEOMETRY {
        super::cascade::mark_cascade_structure_dirty(live);
        crate::layout::preparation::commit_node(live, &mut prepared);
    }
}

fn joint_publication_visit() {
    #[cfg(test)]
    JOINT_PUBLICATION_NODES.with(|count| count.set(count.get() + 1));
}

fn joint_snapshot(doc: &Document) -> Document {
    #[cfg(test)]
    JOINT_TREE_COPIES.with(|count| count.set(count.get() + 1));
    let mut snapshot = doc.clone_for_geometry();
    // Joint admission still compares unpublished targets against the original
    // private history before its final live-history publication proof.
    snapshot.prev_styles = doc.prev_styles.clone();
    snapshot.transition_style_refs = doc.transition_style_refs.clone();
    snapshot
}

fn joint_publication_identities(live: &WebCore, prepared: &WebCore) -> Option<HashMap<u32, u32>> {
    fn insert(ids: &mut HashMap<u32, u32>, destinations: &mut HashSet<u32>,
        source: u32, destination: u32,
    ) -> Option<()> {
        joint_publication_visit();
        if ids.insert(source, destination).is_some() || !destinations.insert(destination) { return None; }
        Some(())
    }
    fn generated(old: Option<&WebCore>, new: &WebCore, ids: &mut HashMap<u32, u32>,
        destinations: &mut HashSet<u32>,
    ) -> Option<()> {
        insert(ids, destinations, new.node_id, old.map_or(new.node_id, |old| old.node_id))?;
        let mut old_children = old.map(LogicalChildren::children);
        let mut new_children = LogicalChildren::children(new);
        while let Some(child) = new_children.next_child().ok()? {
            let old = match &mut old_children {
                Some(cursor) => cursor.next_child().ok()?,
                None => None,
            }.filter(|old| generated_child_reusable(old, child));
            insert(ids, destinations, child.node_id, old.map_or(child.node_id, |old| old.node_id))?;
        }
        Some(())
    }
    fn owner(old: &WebCore, new: &WebCore, ids: &mut HashMap<u32, u32>,
        destinations: &mut HashSet<u32>,
    ) -> Option<()> {
        if old.node_id != new.node_id || old.tag != new.tag || old.text != new.text
            || old.attributes != new.attributes { return None; }
        insert(ids, destinations, new.node_id, old.node_id)?;
        let mut roles = [None; 3];
        let mut scan = LogicalChildren::children(old);
        while let Some(child) = scan.next_child().ok()? {
            let index = match child.tag.as_str() {
                "::marker" => 0, "::before" => 1, "::after" => 2, _ => continue,
            };
            if roles[index].replace(child).is_some() { return None; }
        }
        let mut new_children = LogicalChildren::children(new);
        while let Some(child) = new_children.next_child().ok()? {
            let index = match child.tag.as_str() {
                "::marker" => Some(0), "::before" => Some(1), "::after" => Some(2), _ => None,
            };
            if let Some(index) = index { generated(roles[index], child, ids, destinations)?; }
        }
        Some(())
    }
    let mut ids = HashMap::new();
    let mut destinations = HashSet::new();
    owner(live, prepared, &mut ids, &mut destinations)?;
    let mut old = crate::layout::preparation::AuthoredCursor::<true>::new(live);
    let mut new = crate::layout::preparation::AuthoredCursor::<true>::new(prepared);
    loop {
        match (old.next().ok()?, new.next().ok()?) {
            (Some((a, da)), Some((b, db))) if da == db => owner(a, b, &mut ids, &mut destinations)?,
            (None, None) => break,
            _ => return None,
        }
    }
    Some(ids)
}

fn publish_joint_fields(live: &mut WebCore, mut prepared: WebCore) {
    joint_publication_visit();
    apply_cascade_fields(live, &mut prepared);
    super::cascade::mark_cascade_structure_dirty(live);
    crate::layout::preparation::commit_node(live, &mut prepared);
    let same_roles = live.children.len() == prepared.children.len()
        && live.children.iter().zip(&prepared.children).all(|(old, new)|
            !crate::layout::preparation::anonymous(old) && !crate::layout::preparation::anonymous(new)
                && old.tag == new.tag && (is_generated_root(new) || old.node_id == new.node_id));
    if same_roles {
        for (old, new) in live.children.iter_mut().zip(prepared.children) {
            if is_generated_root(&new) { reconcile_generated_mode::<true>(old, new, &HashMap::new(), None); }
            else { publish_joint_fields(old, new); }
        }
        return;
    }
    let mut logical = std::collections::VecDeque::new();
    for child in std::mem::take(&mut live.children) {
        crate::layout::preparation::flatten_authored_owned(child, &mut logical);
    }
    let mut generated = Vec::new();
    let mut authored = std::collections::VecDeque::new();
    for child in logical {
        if is_generated_root(&child) { generated.push(child); }
        else { authored.push_back(child); }
    }
    fn rebuild(mut new: WebCore, authored: &mut std::collections::VecDeque<WebCore>,
        generated: &mut Vec<WebCore>,
    ) -> WebCore {
        if crate::layout::preparation::anonymous(&new) {
            joint_publication_visit();
            new.children = std::mem::take(&mut new.children).into_iter()
                .map(|child| rebuild(child, authored, generated)).collect();
            new
        } else if is_generated_root(&new) {
            if let Some(index) = generated.iter().position(|old| old.tag == new.tag) {
                let mut old = generated.remove(index);
                reconcile_generated_mode::<true>(&mut old, new, &HashMap::new(), None);
                old
            } else { new }
        } else {
            let mut old = authored.pop_front().expect("authenticated joint authored mapping");
            publish_joint_fields(&mut old, new);
            old
        }
    }
    live.children = prepared.children.into_iter().map(|new|
        rebuild(new, &mut authored, &mut generated)).collect();
    debug_assert!(authored.is_empty());
}

fn apply_settled_cascade(live: &mut WebCore, prepared: WebCore, inputs: &CascadeLayoutInputs) {
    apply_settled_cascade_mode(live, prepared, inputs, publication_invalidation());
}

fn apply_settled_cascade_mode(live: &mut WebCore, mut prepared: WebCore,
    inputs: &CascadeLayoutInputs, inherited_invalidation: Option<bool>,
) {
    let invalidation = inherited_publication_invalidation(&live.style, &prepared.style, inherited_invalidation);
    let previous_style = apply_cascade_fields(live, &mut prepared);
    let same_roles = live.children.len() == prepared.children.len()
        && live.children.iter().zip(&prepared.children).all(|(old, new)|
            old.tag == new.tag && (is_generated_root(new) || old.node_id == new.node_id));
    if same_roles {
        let generated = prepared.children.iter().any(is_generated_root);
        for (old, new) in live.children.iter_mut().zip(std::mem::take(&mut prepared.children)) {
            if is_generated_root(&new) { reconcile_generated(old, new, inputs, invalidation); }
            else { apply_settled_cascade_mode(old, new, inputs, invalidation); }
        }
        finish_prepared_cascade_node_mode(live, &prepared, previous_style, inputs, generated, invalidation);
        return;
    }
    let mut generated = Vec::new();
    let mut authored = Vec::new();
    for child in std::mem::take(&mut live.children) {
        if is_generated_root(&child) { generated.push(child); }
        else { authored.push(child); }
    }
    let mut authored = authored.into_iter();
    let mut children = Vec::with_capacity(prepared.children.len());
    for new in std::mem::take(&mut prepared.children) {
        if is_generated_root(&new) {
            if let Some(index) = generated.iter().position(|old| old.tag == new.tag) {
                let mut old = generated.remove(index);
                reconcile_generated(&mut old, new, inputs, invalidation);
                children.push(old);
            } else {
                let mut new = new;
                if invalidation == Some(true) { super::cascade::mark_layout_subtree_dirty(&mut new); }
                children.push(new);
            }
        } else {
            let mut old = authored.next().expect("validated settled authored child");
            apply_settled_cascade_mode(&mut old, new, inputs, invalidation);
            children.push(old);
        }
    }
    debug_assert!(authored.next().is_none());
    live.children = children;
    finish_prepared_cascade_node_mode(live, &prepared, previous_style, inputs, true, invalidation);
}

fn same_rule_source(a: &CssRule, b: &CssRule) -> bool {
    // Derived compilation/index metadata is not declaration source identity.
    macro_rules! fields {
        ($($field:ident),+ $(,)?) => { true $(&& a.$field == b.$field)+ };
    }
    fields!(
        selectors,
        declarations,
        important_declarations,
        specificity,
        layer,
        media_condition,
        container_condition,
        nested_container_conditions,
        container_name,
        scope_selector,
        scope_limit_selector,
        scopes,
        original_selector,
        is_hover,
        pseudo_element,
        is_slotted,
        slotted_slot_selector,
        starting_style
    )
}

fn same_stops(a: &[KeyframeStop], b: &[KeyframeStop]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.offset.to_bits() == b.offset.to_bits()
                && a.properties == b.properties
                && a.timing_fn == b.timing_fn
        })
}

pub(crate) fn same_sheet_source(a: &Stylesheet, b: &Stylesheet) -> bool {
    a.rules.len() == b.rules.len()
        && a.rules
            .iter()
            .zip(&b.rules)
            .all(|(a, b)| same_rule_source(a, b))
        && a.variables == b.variables
        && a.font_faces == b.font_faces
        && a.font_feature_values == b.font_feature_values
        && a.font_palette_values == b.font_palette_values
        && a.position_try == b.position_try
        && a.view_transition_rules == b.view_transition_rules
        && a.page_rules == b.page_rules
        && a.counter_styles == b.counter_styles
        && a.property_registrations == b.property_registrations
        && a.registered_properties == b.registered_properties
        && a.layer_order == b.layer_order
        && a.layer_declarations == b.layer_declarations
        && a.inspect_mode == b.inspect_mode
        && a.device_pixel_ratio().to_bits() == b.device_pixel_ratio().to_bits()
        && [a.counter_style_viewport.0, a.counter_style_viewport.1].map(f32::to_bits)
            == [b.counter_style_viewport.0, b.counter_style_viewport.1].map(f32::to_bits)
        && a.keyframes.len() == b.keyframes.len()
        && a.keyframes.iter().all(|(name, stops)| {
            b.keyframes
                .get(name)
                .is_some_and(|other| Arc::ptr_eq(stops, other) || same_stops(stops, other))
        })
        && a.keyframe_rules.len() == b.keyframe_rules.len()
        && a.keyframe_rules
            .iter()
            .zip(&b.keyframe_rules)
            .all(|(a, b)| {
                a.name == b.name
                    && a.media_condition == b.media_condition
                    && a.layer == b.layer
                    && a.author_origin == b.author_origin
                    && (Arc::ptr_eq(&a.stops, &b.stops) || same_stops(&a.stops, &b.stops))
            })
}

fn prepare_snapshot(doc: &Document, width: f32, height: f32) -> Document {
    let mut snapshot = doc.clone_for_geometry();
    snapshot.viewport_w = width;
    snapshot.viewport_h = height;
    snapshot
}

#[cfg(test)]
fn rebuild_snapshot_sources(snapshot: &mut Document, source: &Stylesheet) {
    install_snapshot_sources(snapshot, source, source.cascade_preparation_is_current());
}

fn install_snapshot_sources(snapshot: &mut Document, source: &Stylesheet, prepared: bool) {
    // Capture validated this exact immutable source before cloning it. Live
    // input validation remains separate; the worker still resolves its environment.
    if prepared {
        snapshot.stylesheet = source.clone();
        snapshot.stylesheet.set_media_environment(
            snapshot.viewport_w, snapshot.viewport_h, snapshot.device_pixel_ratio);
        snapshot.stylesheet.resolve_variables_for_viewport(snapshot.viewport_w, snapshot.viewport_h);
        return;
    }
    // Reassemble the aggregate to discard stale same-count selector indices.
    // Run on the worker, using the exact source retained for commit validation.
    snapshot
        .stylesheet
        .set_media_environment(snapshot.viewport_w, snapshot.viewport_h, snapshot.device_pixel_ratio);
    snapshot.stylesheet.inspect_mode = source.inspect_mode;
    snapshot.stylesheet.eager_backdrops = source.eager_backdrops;
    snapshot.stylesheet.unshared_selections = source.unshared_selections;
    snapshot.stylesheet.append_fragment(source.clone());
    snapshot.stylesheet.resolve_variables_for_viewport(snapshot.viewport_w, snapshot.viewport_h);
}

#[cfg(test)]
fn install_owned_snapshot_sources(mut snapshot: Document, source: &Stylesheet,
    prepared: bool) -> PreparedCascadeSnapshot {
    // Raw test inputs do not carry admission provenance. Keep canonical cleanup.
    crate::layout::block::unwrap_all_anonymous_blocks(&mut snapshot.root);
    install_normalized_snapshot_sources(NormalizedCascadeSnapshot { document: snapshot, view_transition_state: ViewTransitionSelectorState::default() }, source, prepared)
}

fn install_normalized_snapshot_sources(snapshot: NormalizedCascadeSnapshot, source: &Stylesheet,
    prepared: bool) -> PreparedCascadeSnapshot {
    let NormalizedCascadeSnapshot { document: mut snapshot, view_transition_state } = snapshot;
    // Both installation branches perform the canonical authenticated rebuild;
    // the captured boolean chooses source assembly, never authorizes a bypass.
    install_snapshot_sources(&mut snapshot, source, prepared);
    PreparedCascadeSnapshot { document: snapshot, view_transition_state }
}

/// Restyles a snapshot whose styles are current at `previous` for its own
/// viewport, as the owner's resize path does: flipped media rules and
/// viewport-dependent values mark their subjects, and the incremental cascade
/// restyles those and the descendants they pass different values to. The
/// markers' layout flags serve an owner that lays out the same tree; here
/// they are undone before the cascade, which then sets exactly the layout
/// invalidation it would set for the full cursor's restyle. Err returns the
/// snapshot untouched for the full cursor.
fn viewport_incremental_cascade(snapshot: PreparedCascadeSnapshot, previous: (f32, f32))
    -> Result<Document, PreparedCascadeSnapshot>
{
    // The clone has no transition runtime. A full cursor consumes the
    // captured selector state directly when a transition is active.
    if snapshot.view_transition_state.active() { return Err(snapshot); }
    let (mut doc, view_transition_state) = snapshot.into_parts();
    let current = (doc.viewport_w, doc.viewport_h);
    let root_font_px = match doc.root.style.font.font_size {
        crate::types::CssLength::Px(value) if value >= 0.0 => value,
        _ => return Err(PreparedCascadeSnapshot { document: doc, view_transition_state }),
    };
    if !previous.0.is_finite() || !previous.1.is_finite() {
        return Err(PreparedCascadeSnapshot { document: doc, view_transition_state });
    }
    doc.stylesheet.set_media_environment(doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio);
    if !doc.stylesheet.prepared_index_environment_is_current() { doc.stylesheet.rebuild_index(); }
    fn capture(node: &WebCore, flags: &mut CascadeLayoutInputs) {
        if is_generated_root(node) { return; }
        flags.insert(node.node_id, CascadeLayoutInput::capture(node));
        for child in &node.children { capture(child, flags); }
    }
    fn restore(node: &mut WebCore, flags: &CascadeLayoutInputs) {
        if is_generated_root(node) { return; }
        if let Some(input) = flags.get(&node.node_id) {
            [node.layout.layout_dirty, node.layout.intrinsic_dirty,
                node.layout.paint_dirty, node.has_dirty_layout_descendant] = input.flags;
            node.layout.cached_intrinsic_w.set(f32::from_bits(input.intrinsic_width));
        }
        for child in &mut node.children { restore(child, flags); }
    }
    let mut flags = CascadeLayoutInputs::new();
    capture(&doc.root, &mut flags);
    let media_flip = if doc.stylesheet.media_outcomes_changed(previous, current) {
        // A refusal marks nothing.
        match super::cascade_incremental::mark_media_flip_subjects(&mut doc, previous, current) {
            Some(marking) => Some(marking),
            None => return Err(PreparedCascadeSnapshot { document: doc, view_transition_state }),
        }
    } else { None };
    let marked = super::cascade_incremental::mark_viewport_style_subjects(&mut doc.root, previous, current)
        | media_flip.is_some();
    if marked {
        restore(&mut doc.root, &flags);
        let apply = if media_flip == Some(super::cascade_incremental::MediaFlipMarking::SubjectsWithVariables) {
            super::cascade_incremental::apply_cascade_incremental_with_variable_refresh
        } else {
            super::cascade_incremental::apply_cascade_incremental_with_viewport_refresh
        };
        let hover = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
        let target = doc.fragment_target_id();
        apply(&mut doc.root, &doc.stylesheet, None, root_font_px, doc.viewport_w, doc.viewport_h,
            doc.focused_box, doc.keyboard_focus, &hover, doc.active_box, target, &doc.base_url,
            &view_transition_state);
        crate::css::clear_cascade_dirty(&mut doc.root);
    }
    Ok(doc)
}

#[cfg(test)]
thread_local! {
    pub(super) static CURSOR_SOURCE_NORMALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ATTRIBUTION: std::cell::RefCell<Vec<crate::profile::Phase>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn count_attribution(phase: crate::profile::Phase) {
    #[cfg(test)]
    ATTRIBUTION.with(|events| events.borrow_mut().push(phase));
    if crate::profile::is_enabled() {
        crate::profile::record_count(phase, 1);
    }
}

impl CascadePreparation {
    /// The owner must advance request_epoch on navigation and every cascade
    /// invalidation, including global theme changes that later revert. Exact
    /// source comparisons additionally catch unannounced public-field edits.
    pub(crate) fn start(
        doc: &Document,
        width: f32,
        height: f32,
        request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_mode(doc, width, height, request_epoch, wake, false, None)
    }

    /// Settled formatting/generated input, with the same runtime exclusions.
    /// The caller must complete canonical geometry before publishing new pixels.
    pub(crate) fn start_settled(
        doc: &Document, width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        Self::start_mode(doc, width, height, request_epoch, wake, true, None)
    }

    /// A settled transaction for a resize from `previous`, the viewport the
    /// live styles were computed at. When styles are otherwise clean the
    /// worker restyles only what the viewport change reaches.
    pub(crate) fn start_settled_resize(
        doc: &Document, width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, previous: (f32, f32),
    ) -> Option<Self> {
        Self::start_mode(doc, width, height, request_epoch, wake, true, Some(previous))
    }

    /// Prefer plain input, admitting authenticated settled topology when needed,
    /// without retrying the initial topology scan. The caller retains the same
    /// canonical-geometry-before-publication obligation as start_settled().
    pub(crate) fn start_initial_or_settled(
        doc: &Document, width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<Self> {
        let admission = classify_admission(doc, width, height, true);
        Self::start_admitted(doc, width, height, request_epoch, wake.clone(), admission, None)
            .or_else(|| {
                // Preserve the old launch-failure retry without rescanning the
                // already authenticated plain (and therefore settled) topology.
                if admission == CascadeAdmission::Plain {
                    Self::start_admitted(doc, width, height, request_epoch, wake, CascadeAdmission::Settled, None)
                } else { None }
            })
    }

    fn start_mode(
        doc: &Document, width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, settled: bool, previous: Option<(f32, f32)>,
    ) -> Option<Self> {
        if !(if settled { supported_settled(doc, width, height) }
            else { supported(doc, width, height) }) { return None; }
        Self::start_admitted(doc, width, height, request_epoch, wake,
            if settled { CascadeAdmission::Settled } else { CascadeAdmission::Plain }, previous)
    }

    fn start_admitted(
        doc: &Document, width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, admission: CascadeAdmission,
        previous: Option<(f32, f32)>,
    ) -> Option<Self> {
        let settled = match admission {
            CascadeAdmission::Plain => false,
            CascadeAdmission::Settled => true,
            CascadeAdmission::Unsupported => return None,
        };
        // Pending style changes need the whole-subtree restyle of the full cursor.
        let incremental = previous.filter(|_| settled && !doc.style_dirty);
        let _capture = crate::profile::span(crate::profile::Phase::CascadePrepareSnapshot);
        let mut timing = snapshot_timing::Probe::begin();
        let mut inputs = CascadeInputs::capture_timed(doc, width, height, request_epoch, &mut timing);
        let started = snapshot_timing::Probe::clock(&timing);
        let mut snapshot = prepare_snapshot(doc, width, height);
        snapshot_timing::Probe::finish(&mut timing, snapshot_timing::Stage::RootDocument, started);
        snapshot_timing::Probe::emit(timing, doc, request_epoch, inputs.nodes.len());
        if settled {
            inputs.settled_authored = Some(settled_authored_inputs(&doc.root)?);
            crate::layout::block::unwrap_all_anonymous_blocks(&mut snapshot.root);
            // Authenticate existing generated ownership before the canonical
            // cursor is allowed to preserve any of its resource identities.
            if !inputs.accepts_output(&snapshot) { return None; }
        }
        // Initial supported() excludes every anonymous node; settled input was
        // normalized above. Stylesheet installation cannot change this topology.
        let snapshot = NormalizedCascadeSnapshot { document: snapshot,
            view_transition_state: inputs.environment.view_transition_state.clone() };
        let source = inputs.sheet.clone();
        let source_prepared = inputs.sheet_prepared;
        let (sender, receiver) = mpsc::channel();
        let running = Arc::new(AtomicBool::new(true));
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let completion = Completion {
            running: running.clone(),
            wake: crate::profile::source_wake(wake, crate::profile::Phase::WakeCascadeCompletion),
        };
        std::thread::Builder::new()
            .name("webcore-cascade".into())
            .spawn(move || {
                crate::scheduling::mark_user_waiting_thread();
                let _completion = completion;
                let _worker = crate::profile::span(crate::profile::Phase::CascadePrepareWorker);
                if worker_cancelled.load(Ordering::Acquire) {
                    count_attribution(crate::profile::Phase::CascadePrepareCancelBeforeInstall);
                    return;
                }
                let snapshot = install_normalized_snapshot_sources(snapshot, &source, source_prepared);
                if worker_cancelled.load(Ordering::Acquire) {
                    count_attribution(crate::profile::Phase::CascadePrepareCancelAfterInstall);
                    return;
                }
                let restyled = match incremental {
                    Some(previous) => viewport_incremental_cascade(snapshot, previous),
                    None => Err(snapshot),
                };
                let snapshot = match restyled {
                    Ok(document) => {
                        if worker_cancelled.load(Ordering::Acquire) {
                            count_attribution(crate::profile::Phase::CascadePrepareCancelBeforeSend);
                            return;
                        }
                        let result = sender.send(Some(document));
                        count_attribution(if result.is_ok() {
                            crate::profile::Phase::CascadePrepareResultSent
                        } else {
                            crate::profile::Phase::CascadePrepareSendFailed
                        });
                        return;
                    }
                    Err(snapshot) => snapshot,
                };
                let Ok(mut cursor) = CascadeCursor::new_prepared_cancellable(snapshot, &worker_cancelled) else {
                    count_attribution(crate::profile::Phase::CascadePrepareCancelCursorPrepare);
                    return;
                };
                if cursor.uses_whole_pass_fallback() {
                    count_attribution(crate::profile::Phase::CascadePrepareWholePassFallback);
                    if sender.send(None).is_err() {
                        count_attribution(crate::profile::Phase::CascadePrepareSendFailed);
                    }
                    return;
                }
                while !cursor.is_complete() {
                    if worker_cancelled.load(Ordering::Acquire) {
                        count_attribution(crate::profile::Phase::CascadePrepareCancelBetweenSteps);
                        return;
                    }
                    cursor.step(128, Duration::from_millis(2));
                }
                if !worker_cancelled.load(Ordering::Acquire) {
                    let result = sender.send(cursor.into_document());
                    count_attribution(if result.is_ok() {
                        crate::profile::Phase::CascadePrepareResultSent
                    } else {
                        crate::profile::Phase::CascadePrepareSendFailed
                    });
                } else {
                    count_attribution(crate::profile::Phase::CascadePrepareCancelBeforeSend);
                }
            })
            .ok()?;
        Some(Self {
            inputs: Some(inputs),
            receiver,
            running,
            cancelled,
            finished: false,
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    /// Nonblocking retirement; callers must keep their one-worker admission gate.
    pub(crate) fn retire(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.finished = true;
        self.inputs = None;
    }

    #[cfg(test)]
    pub(crate) fn cancellation_probe(&self) -> impl Fn() -> bool + use<> {
        let cancelled = self.cancelled.clone();
        move || cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn poll(
        &mut self,
        doc: &Document,
        width: f32,
        height: f32,
        request_epoch: u64,
    ) -> CascadePreparationPoll {
        self.poll_ready::<true>(doc, width, height, request_epoch)
    }

    /// Receive and publish under one owner borrow. Separate poll/commit callers
    /// still revalidate at both boundaries; this path validates only at commit.
    pub(crate) fn poll_and_commit(
        &mut self, doc: &mut Document, width: f32, height: f32, request_epoch: u64,
    ) -> CascadeCommitPoll {
        match self.poll_ready::<false>(doc, width, height, request_epoch) {
            CascadePreparationPoll::Pending => CascadeCommitPoll::Pending,
            CascadePreparationPoll::Retired => CascadeCommitPoll::Retired,
            CascadePreparationPoll::Stale => CascadeCommitPoll::Stale,
            CascadePreparationPoll::Unsupported => CascadeCommitPoll::Unsupported,
            CascadePreparationPoll::Ready(prepared) => {
                match prepared.commit(doc, width, height, request_epoch) {
                    Ok(()) => CascadeCommitPoll::Applied,
                    Err(CascadeCommitError::Stale) => CascadeCommitPoll::Stale,
                    Err(CascadeCommitError::Unsupported) => CascadeCommitPoll::Unsupported,
                }
            }
        }
    }

    fn poll_ready<const VALIDATE: bool>(
        &mut self, doc: &Document, width: f32, height: f32, request_epoch: u64,
    ) -> CascadePreparationPoll {
        if self.finished {
            return CascadePreparationPoll::Retired;
        }
        if self
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.request_epoch != request_epoch)
        {
            count_attribution(crate::profile::Phase::CascadePrepareStaleEpoch);
            self.retire();
            return CascadePreparationPoll::Stale;
        }
        let result = match self.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                crate::profile::record_count(crate::profile::Phase::IdleCascadePendingPoll, 1);
                return CascadePreparationPoll::Pending;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                count_attribution(crate::profile::Phase::CascadePrepareDisconnected);
                self.finished = true;
                self.inputs = None;
                return CascadePreparationPoll::Unsupported;
            }
        };
        self.finished = true;
        let _validation = VALIDATE.then(||
            crate::profile::span(crate::profile::Phase::CascadePrepareValidate));
        let inputs = self.inputs.take().expect("active cascade inputs");
        if VALIDATE && !inputs.matches(doc, width, height, request_epoch) {
            count_attribution(crate::profile::Phase::CascadePrepareStaleInputs);
            return CascadePreparationPoll::Stale;
        }
        let Some(snapshot) = result else {
            count_attribution(crate::profile::Phase::CascadePrepareReceivedNone);
            if !VALIDATE {
                let _validation = crate::profile::span(crate::profile::Phase::CascadePrepareValidate);
                if !inputs.matches(doc, width, height, request_epoch) {
                    count_attribution(crate::profile::Phase::CascadePrepareStaleInputs);
                    return CascadePreparationPoll::Stale;
                }
            }
            return CascadePreparationPoll::Unsupported;
        };
        if VALIDATE && !inputs.accepts_output(&snapshot) {
            count_attribution(crate::profile::Phase::CascadePrepareUnsupportedOutput);
            return CascadePreparationPoll::Unsupported;
        }
        CascadePreparationPoll::Ready(PreparedCascade { inputs, snapshot, worker: Some(self.running.clone()) })
    }
}

impl Drop for CascadePreparation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl PreparedCascade {
    /// A received result can precede worker environment destruction. The caller
    /// must retain it until this fence clears before admitting the next worker.
    pub(crate) fn worker_running(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| worker.load(Ordering::Acquire))
    }

    pub(crate) fn begin_geometry(self, live: &Document, engine: &mut crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<JointCascadeGeometryPreparation, BeginGeometryError> {
        self.begin_geometry_mode(live, engine, width, height, request_epoch, wake, false)
    }

    pub(crate) fn begin_geometry_with_visible(self, live: &Document, engine: &mut crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<JointCascadeGeometryPreparation, BeginGeometryError> {
        self.begin_geometry_mode(live, engine, width, height, request_epoch, wake, true)
    }

    fn begin_geometry_mode(self, live: &Document, engine: &mut crate::layout::LayoutEngine,
        width: f32, height: f32, request_epoch: u64,
        wake: Option<Arc<dyn Fn() + Send + Sync>>, visible: bool,
    ) -> Result<JointCascadeGeometryPreparation, BeginGeometryError> {
        let refuse = |reason: &'static str, error| {
            crate::profile::record_rejection("settled-geometry", reason);
            Err(BeginGeometryError::Refused(error))
        };
        // Inputs first: Unsupported then also certifies that the live document
        // is still the one the transaction captured.
        if let Some(reason) = self.inputs.mismatch(live, width, height, request_epoch) {
            return refuse(reason, CascadeCommitError::Stale);
        }
        if self.worker_running() { return refuse("worker-running", CascadeCommitError::Unsupported); }
        if !self.inputs.accepts_output(&self.snapshot) {
            return refuse("output", CascadeCommitError::Unsupported);
        }
        if let Some(rejection) = crate::layout::preparation::joint_cascade_rejection(
            &self.snapshot, live, engine, width, height)
        {
            crate::profile::record_rejection("joint-geometry", rejection);
            return Err(BeginGeometryError::Ineligible(Box::new(self)));
        }
        let mut private = joint_snapshot(live);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut private.root);
        apply_settled_cascade(&mut private.root, self.snapshot.root, &self.inputs.layout_inputs());
        private.stylesheet = self.snapshot.stylesheet;
        private.viewport_w = width;
        private.viewport_h = height;
        private.rebuild_node_index();
        let geometry = if visible {
            crate::layout::preparation::JointGeometryPreparation::start_with_visible(
                live, private, engine, width, height, wake)
        } else {
            crate::layout::preparation::JointGeometryPreparation::start(
                live, private, engine, width, height, wake)
        };
        let Some(geometry) = geometry else {
            return refuse("joint-geometry-start", CascadeCommitError::Unsupported);
        };
        Ok(JointCascadeGeometryPreparation { inputs: self.inputs, geometry })
    }

    pub(crate) fn snapshot(&self) -> &Document {
        &self.snapshot
    }

    /// Validate once more after handoff, then publish cascade-owned fields only.
    /// The owner must next call LayoutEngine::layout_after_full_cascade.
    pub(crate) fn commit(
        self,
        live: &mut Document,
        width: f32,
        height: f32,
        request_epoch: u64,
    ) -> Result<(), CascadeCommitError> {
        let _commit = crate::profile::span(crate::profile::Phase::CascadePrepareCommit);
        let validation = crate::profile::span(crate::profile::Phase::CascadePrepareValidate);
        if !self.inputs.matches(live, width, height, request_epoch) {
            count_attribution(crate::profile::Phase::CascadePrepareStaleInputs);
            return Err(CascadeCommitError::Stale);
        }
        if !self.inputs.accepts_output(&self.snapshot) {
            count_attribution(crate::profile::Phase::CascadePrepareUnsupportedOutput);
            return Err(CascadeCommitError::Unsupported);
        }
        drop(validation);
        fn apply(live: &mut WebCore, mut prepared: WebCore, inputs: &CascadeLayoutInputs,
            inherited_invalidation: Option<bool>,
        ) {
            let invalidation = inherited_publication_invalidation(&live.style, &prepared.style, inherited_invalidation);
            let previous_style = apply_cascade_fields(live, &mut prepared);
            let generated = prepared.children.iter().any(is_generated_root);
            if generated {
                let mut authored = std::mem::take(&mut live.children).into_iter();
                let mut children = Vec::with_capacity(prepared.children.len());
                for prepared in std::mem::take(&mut prepared.children) {
                    if is_generated_root(&prepared) {
                        let mut prepared = prepared;
                        if invalidation == Some(true) { super::cascade::mark_layout_subtree_dirty(&mut prepared); }
                        children.push(prepared);
                    } else {
                        let mut child = authored.next().expect("validated authored child");
                        apply(&mut child, prepared, inputs, invalidation);
                        children.push(child);
                    }
                }
                debug_assert!(authored.next().is_none());
                live.children = children;
            } else {
                // Preserve allocations/addresses when this parent's child list
                // has no generated additions, even if a descendant does.
                for (live, prepared) in live.children.iter_mut().zip(std::mem::take(&mut prepared.children)) {
                    apply(live, prepared, inputs, invalidation);
                }
            }
            finish_prepared_cascade_node_mode(live, &prepared, previous_style, inputs, generated, invalidation);
        }
        let layout_inputs = self.inputs.layout_inputs();
        if self.inputs.settled_authored.is_some() {
            crate::layout::block::unwrap_all_anonymous_blocks(&mut live.root);
            apply_settled_cascade(&mut live.root, self.snapshot.root, &layout_inputs);
        } else { apply(&mut live.root, self.snapshot.root, &layout_inputs, publication_invalidation()); }
        live.viewport_w = width;
        live.viewport_h = height;
        // Validated sources are identical. Publish the fresh compilation/index
        // as well, including same-count source edits before this request began.
        live.stylesheet = self.snapshot.stylesheet;
        live.rebuild_node_index();
        // Keep the live arena and authored payloads. Only changed render child
        // vectors move; arena identities and document runtime remain live.
        count_attribution(crate::profile::Phase::CascadePrepareApplied);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascade_marker_parts_authored_none_cannot_fall_through_to_legacy_inside_acceptance() {
        for position in ["inside", "outside"] {
            let doc = marker_source(&format!("ul{{list-style-image:url('{MARKER_GIF}')}}li{{list-style-position:{position}}}li::marker{{content:none}}"));
            let prepared = complete_async(&doc);
            let mut output = prepared.snapshot.clone();
            let owner = crate::dom::query_selector_mut(&mut output.root, "#item").unwrap();
            assert_eq!(owner.style.marker_style.as_deref().unwrap().rare().content.trim(), "none");
            assert!(!owner.children.iter().any(|node| node.tag == "::marker"));
            let mut forged = WebCore::new("::marker");
            forged.node_id = crate::dom::arena::next_shadow_node_id();
            owner.children.insert(0, forged);
            assert!(!prepared.inputs.accepts_output(&output),
                "explicit marker none overrides inherited list image and rejects even a childless forged marker");
        }
    }

    #[test]
    fn cascade_marker_parts_empty_none_fallback_matches_canonical_merged_children() {
        let doc = marker_source(&format!("ul{{list-style:none;list-style-image:url('{MARKER_GIF}')}}"));
        let mut prepared = complete_async(&doc);
        output_marker_mut(&mut prepared.snapshot).children[0].image_load_failed = true;
        let owner = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#item").unwrap();
        assert!(super::super::cascade::default_marker_text(owner).is_empty());
        super::super::cascade::sync_inside_text_marker(owner);
        let marker = output_marker(&prepared.snapshot);
        assert_eq!(marker.children.len(), 1, "append_generated_text removes the empty fallback text");
        assert_eq!(marker.children[0].style.box_.display, crate::types::Display::None);
        assert!(prepared.inputs.accepts_output(&prepared.snapshot));
    }

    #[test]
    fn cascade_marker_parts_failed_custom_symbol_does_not_take_list_image_fallback() {
        let doc = marker_source("li{list-style:symbols(cyclic url('symbol.png')) inside}");
        let mut prepared = complete_async(&doc);
        let owner = crate::dom::query_selector(&prepared.snapshot.root, "#item").unwrap();
        assert!(owner.style.text.list_style_image.is_empty());
        assert!(output_marker(&prepared.snapshot).children[0].counter_symbol_image);
        let before_style = output_marker(&prepared.snapshot).children[0].style.clone();
        output_marker_mut(&mut prepared.snapshot).children[0].image_load_failed = true;
        let owner = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#item").unwrap();
        assert!(!super::super::cascade::sync_inside_text_marker(owner));
        assert_eq!(output_marker(&prepared.snapshot).children[0].style.as_ref(), before_style.as_ref());
        assert_ne!(output_marker(&prepared.snapshot).children[0].style.box_.display, crate::types::Display::None);
        assert!(prepared.inputs.accepts_output(&prepared.snapshot));
    }

    const MARKER_GIF: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

    fn marker_source(css: &str) -> Document {
        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(&format!(
            "<!doctype html><style>body{{margin:0;font:16px/24px monospace}}ul{{margin:20px;padding-left:30px}}{css}</style><ul><li id=item>Item <span>text</span></li></ul>"),
            "https://marker-output.test/", |_, _| {});
        doc.viewport_w = 640.0; doc.viewport_h = 480.0;
        doc
    }

    fn output_marker(doc: &Document) -> &WebCore {
        let owner = crate::dom::query_selector(&doc.root, "#item").unwrap();
        assert_eq!(owner.children[0].tag, "::marker");
        &owner.children[0]
    }

    fn output_marker_mut(doc: &mut Document) -> &mut WebCore {
        let owner = crate::dom::query_selector_mut(&mut doc.root, "#item").unwrap();
        assert_eq!(owner.children[0].tag, "::marker");
        &mut owner.children[0]
    }

    #[test]
    fn cascade_marker_parts_accepts_canonical_list_and_counter_image_sources() {
        for position in ["inside", "outside"] {
            for source in [MARKER_GIF, "marker.svg", "https://marker-output.test/image.png"] {
                let css = format!("ul{{list-style:none;list-style-image:url('{source}')}}li{{list-style-position:{position}}}");
                let doc = marker_source(&css);
                let prepared = complete_async(&doc); // prepatch fails generated-marker-owner/body
                assert!(prepared.inputs.accepts_output(&prepared.snapshot));
                let marker = output_marker(&prepared.snapshot);
                assert!(marker.text.is_empty());
                // The image alone, followed by Chrome's fixed 7px gap.
                assert_eq!(marker.children.len(), 1);
                let owner = crate::dom::query_selector(&prepared.snapshot.root, "#item").unwrap();
                assert_eq!(marker.children[0].attributes.get("src"), Some(&owner.style.text.list_style_image));
                assert!(marker.children[0].counter_symbol_image && marker.children[0].generated_content_image);
                assert_eq!(marker.style.spacing.margin_right, crate::types::CssLength::Px(7.0));
                assert_eq!(marker.style.text.white_space, crate::types::WhiteSpace::Pre);
                assert_eq!(marker.style.box_.position == crate::types::Position::Absolute, position == "outside");
            }
            for css in [
                format!("@counter-style badge{{system:cyclic;symbols:url('marker.svg') 'B';suffix:' '}}li{{list-style:badge {position}}}"),
                format!("@counter-style badge{{system:cyclic;symbols:url('marker.svg');suffix:' '}}li{{list-style-position:{position}}}li::marker{{content:'[' counter(list-item,badge) ']'}}"),
            ] {
                let prepared = complete_async(&marker_source(&css));
                let marker = output_marker(&prepared.snapshot);
                assert!(!marker.style.rare().resolved_counter_parts.is_empty());
                assert!(marker.children.iter().any(|child| child.counter_symbol_image));
                assert!(prepared.inputs.accepts_output(&prepared.snapshot));
            }
        }
        // Ordinary inside text remains on its original validation path.
        let prepared = complete_async(&marker_source("li{list-style:decimal inside}"));
        assert!(output_marker(&prepared.snapshot).children.is_empty());
    }

    #[test]
    fn cascade_marker_parts_rejects_malformed_sources_styles_children_and_flags_atomically() {
        let doc = marker_source(&format!("ul{{list-style:none;list-style-image:url('{MARKER_GIF}')}}"));
        let prepared = complete_async(&doc);
        for mutation in ["owner-display", "owner-source", "owner-content-none", "position", "parts", "marker-text",
            "image-source", "counter-flag", "generated-flag", "child-style", "zero-id", "duplicate-id",
            "extra-child", "missing-child", "nested-child", "gap", "role"] {
            let mut output = prepared.snapshot.clone();
            match mutation {
                "owner-display" => {
                    let owner = crate::dom::query_selector_mut(&mut output.root, "#item").unwrap();
                    Arc::make_mut(&mut owner.style).box_.display = crate::types::Display::Block;
                }
                "owner-source" => {
                    let owner = crate::dom::query_selector_mut(&mut output.root, "#item").unwrap();
                    Arc::make_mut(&mut owner.style).text.list_style_image = "other.svg".into();
                }
                "owner-content-none" => {
                    let owner = crate::dom::query_selector_mut(&mut output.root, "#item").unwrap();
                    let mut style = ComputedStyle::default(); style.rare_mut().content = "none".into();
                    Arc::make_mut(&mut owner.style).marker_style = Some(std::sync::Arc::new(style));
                }
                "role" => {
                    let owner = crate::dom::query_selector_mut(&mut output.root, "#item").unwrap();
                    let marker = owner.children.remove(0); owner.children.push(marker);
                }
                mutation => {
                    let marker = output_marker_mut(&mut output);
                    match mutation {
                        "position" => Arc::make_mut(&mut marker.style).box_.position = crate::types::Position::Static,
                        "parts" => Arc::make_mut(&mut marker.style).rare_mut().resolved_counter_parts.clear(),
                        "marker-text" => marker.text = "bad".into(),
                        "image-source" => { marker.children[0].attributes.insert("src", "other.svg"); }
                        "counter-flag" => marker.children[0].counter_symbol_image = false,
                        "generated-flag" => marker.children[0].generated_content_image = false,
                        "child-style" => Arc::make_mut(&mut marker.children[0].style).box_.position = crate::types::Position::Fixed,
                        "zero-id" => marker.children[0].node_id = 0,
                        "duplicate-id" => marker.node_id = marker.children[0].node_id,
                        "extra-child" => marker.children.push(WebCore::new("#text")),
                        "missing-child" => { marker.children.pop(); }
                        "nested-child" => marker.children[0].children.push(WebCore::new("span")),
                        "gap" => Arc::make_mut(&mut marker.style).spacing.margin_right = crate::types::CssLength::Zero,
                        _ => unreachable!(),
                    }
                }
            }
            let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
            assert!(!inputs.accepts_output(&output), "{mutation}");
            let mut live = doc.clone(); let before = live.root.style.clone();
            let result = PreparedCascade { inputs, snapshot: output, worker: None }
                .commit(&mut live, 640.0, 480.0, 0);
            assert_eq!(result, Err(CascadeCommitError::Unsupported), "{mutation}");
            assert!(Arc::ptr_eq(&before, &live.root.style));
            assert_ne!(crate::dom::query_selector(&live.root, "#item").unwrap().children[0].tag, "::marker");
        }
    }

    #[test]
    fn cascade_marker_parts_list_failure_fallback_requires_matching_canonical_rebuild() {
        let css = format!("ul{{list-style-type:decimal;list-style-image:url('{MARKER_GIF}')}}");
        let doc = marker_source(&css);
        let mut prepared = complete_async(&doc);
        output_marker_mut(&mut prepared.snapshot).children[0].image_load_failed = true;
        assert!(!prepared.inputs.accepts_output(&prepared.snapshot), "stale spacing/style after failure must reject");
        let owner = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#item").unwrap();
        assert!(super::super::cascade::sync_inside_text_marker(owner));
        let fallback = super::super::cascade::default_marker_text(owner);
        assert!(!fallback.is_empty());
        assert!(prepared.inputs.accepts_output(&prepared.snapshot));
        let marker = output_marker(&prepared.snapshot);
        assert_eq!(marker.children[0].style.box_.display, crate::types::Display::None);
        assert_eq!(marker.children[1].text, fallback);
        output_marker_mut(&mut prepared.snapshot).children[0].attributes.insert("src", "other.svg");
        assert!(!prepared.inputs.accepts_output(&prepared.snapshot));
    }

    #[test]
    fn cascade_marker_parts_settled_publication_keeps_pixels_but_stales_live_failure_fallback() {
        let css = format!("ul{{list-style-type:decimal;list-style-image:url('{MARKER_GIF}')}}");
        let mut live = marker_source(&css);
        let mut engine = crate::layout::LayoutEngine::new(); engine.viewport_h = 480.0;
        engine.layout(&mut live, 640.0);
        live.rebuild_node_index();
        let prepared = complete_settled_async(&live, 640.0);
        let marker_id = output_marker(&live).node_id;
        let image_id = output_marker(&live).children[0].node_id;
        let pixels = Arc::new([15, 90, 140, 255].repeat(4));
        output_marker_mut(&mut live).children[0].image_data = Some(pixels.clone());
        prepared.commit(&mut live, 640.0, 480.0, 9).unwrap();
        assert_eq!(output_marker(&live).node_id, marker_id);
        assert_eq!(output_marker(&live).children[0].node_id, image_id);
        assert!(Arc::ptr_eq(output_marker(&live).children[0].image_data.as_ref().unwrap(), &pixels),
            "unchanged source/counter/generated flags retain live payload without stale rejection");

        let mut replacement = live.clone();
        replacement.stylesheet.parse_and_add_author("ul{list-style-image:url('replacement.svg')}");
        let prepared_replacement = complete_settled_async(&replacement, 640.0);
        prepared_replacement.commit(&mut replacement, 640.0, 480.0, 9).unwrap();
        let replaced = &output_marker(&replacement).children[0];
        let replacement_owner = crate::dom::query_selector(&replacement.root, "#item").unwrap();
        assert_eq!(replaced.attributes.get("src"), Some(&replacement_owner.style.text.list_style_image));
        assert!(replacement_owner.style.text.list_style_image.ends_with("replacement.svg"));
        assert_ne!(replaced.node_id, image_id);
        assert!(replaced.image_data.is_none(), "changed source must not inherit the old decoded payload");

        // Start a separate pending/no-pixels state: a failure deliberately cannot
        // discard an already displayed successful payload in the resource handler.
        output_marker_mut(&mut live).children[0].image_data = None;
        let prepared = complete_settled_async(&live, 640.0);
        // Use actual failure completion, which refreshes marker ancestors. Do not
        // claim that arbitrary raw pixel/status edits implement this contract.
        let (tx, rx) = std::sync::mpsc::channel(); live.pending_images = Some(rx);
        tx.send(crate::types::PendingImageResult::Failed { node_id: image_id, path: vec![],
            target: crate::types::PendingImageTarget::Element, url: MARKER_GIF.into(),
            error: "test failure".into() }).unwrap();
        let poll = live.poll_pending_images_budgeted(1, Duration::ZERO);
        assert!(poll.needs_relayout);
        assert_eq!(output_marker(&live).children[0].style.box_.display, crate::types::Display::None);
        let fallback = output_marker(&live).children[1].text.clone();
        assert!(!fallback.is_empty());
        assert_eq!(prepared.commit(&mut live, 640.0, 480.0, 9), Err(CascadeCommitError::Stale));
        assert_eq!(output_marker(&live).children[1].text, fallback,
            "old prepared spacing must not overwrite the real failure fallback");
    }

    #[test]
    fn cascade_marker_parts_publication_matches_canonical_geometry_carets_and_pixels() {
        fn install_pixels(doc: &mut Document) {
            let image = &mut output_marker_mut(doc).children[0];
            image.image_data = Some(Arc::new([30, 150, 60, 255].repeat(12 * 8)));
            image.image_width = 12; image.image_height = 8;
            image.image_data_width = 12; image.image_data_height = 8;
        }
        fn geometry(a: &WebCore, b: &WebCore) {
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
                assert_eq!(a.char_x, b.char_x);
            }
            for (a, b) in a.children.iter().zip(&b.children) { geometry(a, b); }
        }
        for dpr in [1.0, 2.0] {
            for position in ["inside", "outside"] {
                let css = format!("ul{{list-style:none;list-style-image:url('{MARKER_GIF}')}}li{{list-style-position:{position}}}");
                let mut actual = marker_source(&css); actual.device_pixel_ratio = dpr;
                let mut oracle = actual.clone();
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let prepared = complete_async(&actual);
                prepared.commit(&mut actual, 640.0, 480.0, 0).unwrap();
                install_pixels(&mut actual);
                {
                    let engine = renderer.layout_engine(); engine.viewport_h = 480.0; engine.scale = dpr;
                    engine.layout_after_full_cascade(&mut actual, 640.0);
                    engine.layout(&mut oracle, 640.0);
                    install_pixels(&mut oracle);
                    super::super::cascade::mark_layout_subtree_dirty(&mut oracle.root);
                    engine.layout_no_cascade(&mut oracle, 640.0);
                }
                compare_styles(&actual.root, &oracle.root); geometry(&actual.root, &oracle.root);
                let mut a = tiny_skia::Pixmap::new((640.0 * dpr) as u32, (480.0 * dpr) as u32).unwrap();
                let mut b = tiny_skia::Pixmap::new(a.width(), a.height()).unwrap();
                renderer.invalidate_display_list(); renderer.render(&mut actual, &mut a, dpr);
                renderer.invalidate_display_list(); renderer.render(&mut oracle, &mut b, dpr);
                assert_eq!(a.data(), b.data(), "position={position} DPR={dpr}");
                assert!(a.pixels().iter().any(|pixel| pixel.green() == 150 && pixel.red() == 30),
                    "marker image pixels must make parity nonvacuous");
            }
        }
    }

    #[test]
    fn cascade_output_reason_preserves_acceptance_and_one_validation_walk() {
        fn check<C: OutputChildren>(inputs: &CascadeInputs, doc: &Document,
            accepted: bool, reason: Option<&str>) {
            OUTPUT_VALIDATION_WALKS.with(|count| count.set(0));
            let mut disabled = None;
            assert_eq!(inputs.accepts_output_checked::<C, false>(doc, &mut disabled), accepted);
            assert!(disabled.is_none(), "disabled diagnostics must not retain/clone failure data");
            assert_eq!(OUTPUT_VALIDATION_WALKS.with(|count| count.get()), 1);
            let mut enabled = None;
            assert_eq!(inputs.accepts_output_checked::<C, true>(doc, &mut enabled), accepted);
            assert_eq!(OUTPUT_VALIDATION_WALKS.with(|count| count.get()), 2,
                "enabled validation performs exactly one walk too, not a diagnostic replay");
            assert_eq!(enabled.as_ref().map(|failure| failure.reason), reason);
            if let Some(failure) = enabled {
                let mut found = false;
                walk(&doc.root, |node| found |= node.node_id == failure.node_id && node.tag == failure.tag);
                assert!(found, "diagnostic refers only to an actual failing output node");
            }
        }
        let doc = fixture();
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 7);
        for mode in [false, true] {
            let check = |candidate: &Document, accepted, reason| {
                if mode { check::<LogicalChildren>(&inputs, candidate, accepted, reason); }
                else { check::<PhysicalChildren>(&inputs, candidate, accepted, reason); }
            };
            check(&doc, true, None);
            let mut changed = doc.clone();
            changed.root.text.push_str("altered");
            check(&changed, false, Some("authored-identity"));
            let mut changed = doc.clone();
            changed.root.children.clear();
            check(&changed, false, Some("authored-child-missing"));
            let mut changed = doc.clone();
            changed.root.children.push(WebCore::new("aside"));
            check(&changed, false, Some("authored-child-extra"));
            let mut changed = doc.clone();
            changed.root.children.push(WebCore::new("::before"));
            check(&changed, false, Some("generated-role"));
            let mut changed = doc.clone();
            let mut pseudo = WebCore::new("::before");
            pseudo.node_id = 0;
            changed.root.children.insert(0, pseudo);
            check(&changed, false, Some("generated-identity"));
            let mut changed = doc.clone();
            let mut pseudo = WebCore::new("::before");
            pseudo.node_id = crate::dom::arena::next_shadow_node_id();
            changed.root.children.insert(0, pseudo);
            check(&changed, false, Some("generated-style-missing"));
            let mut changed = doc.clone();
            let mut pseudo = WebCore::new("::before");
            pseudo.node_id = crate::dom::arena::next_shadow_node_id();
            Arc::make_mut(&mut changed.root.style).before_style = Some(std::sync::Arc::new(pseudo.style.as_ref().clone()));
            Arc::make_mut(&mut pseudo.style).font.font_weight = crate::types::FontWeight::Bold;
            changed.root.children.insert(0, pseudo);
            check(&changed, false, Some("generated-style-mismatch"));
        }
    }

    #[test]
    fn cascade_output_reason_first_failure_is_not_overwritten() {
        let mut failure = None;
        let first = WebCore::new("::before");
        let later = WebCore::new("::after");
        assert!(!reject_cascade_output::<true>(&mut failure, &first, "generated-style-mismatch"));
        assert!(!reject_cascade_output::<true>(&mut failure, &later, "generated-body"));
        let failure = failure.unwrap();
        assert_eq!((failure.reason, failure.node_id, failure.tag.as_str()),
            ("generated-style-mismatch", first.node_id, "::before"));
    }

    fn publication_reference<T>(global: bool, run: impl FnOnce() -> T) -> (T, [usize; 2]) {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                FORCE_GLOBAL_CASCADE_DIRTY.with(|flag| flag.set(self.0));
                CASCADE_PUBLICATION_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(FORCE_GLOBAL_CASCADE_DIRTY.with(|flag| flag.replace(global)),
            CASCADE_PUBLICATION_WORK.with(|work| work.replace([0; 2])));
        let result = run();
        (result, CASCADE_PUBLICATION_WORK.with(|work| work.get()))
    }

    #[test]
    fn prepared_finish_equal_identity_intrinsic_payload_and_late_dirty_flags() {
        let mut doc = crate::parse_html("<style>body{margin:0;font:12px 'Rune Cache Fixture'}main{width:240px}section{width:40px;height:20px;background:blue}</style><main id=owner><section id=item>Held text</section></main>");
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 480.0;
        engine.layout(&mut doc, 640.0);
        let item = doc.get_element_by_id("item").unwrap();
        let node = doc.find_webcore_mut(item).unwrap();
        node.layout.cached_intrinsic_w.set(40.0);
        node.layout.layout_dirty = false;
        node.layout.intrinsic_dirty = false;
        node.layout.paint_dirty = true;
        node.has_dirty_layout_descendant = false;
        let identity = node.style.clone();
        assert!(!node.layout.line_cache.is_empty());
        let measured_lines = node.layout.line_cache.as_ptr();
        let prepared = complete_settled_async(&doc, 640.0);
        let known = prepared.inputs.layout_inputs();
        let ambiguous = prepared.inputs.nodes.iter().filter(|node| !known.contains_key(&node.id)).count();
        // An acknowledged old paint flag must not be replayed from capture.
        doc.find_webcore_mut(item).unwrap().layout.paint_dirty = false;
        let (_, work) = publication_reference(false, || {
            assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 9), Ok(()));
        });
        let node = doc.get_box_by_id(item).unwrap();
        assert!(Arc::ptr_eq(&node.style, &identity));
        assert_eq!(node.layout.line_cache.as_ptr(), measured_lines);
        assert_eq!(node.layout.cached_intrinsic_w.get().to_bits(), 40.0f32.to_bits());
        assert!(!node.layout.layout_dirty && !node.layout.intrinsic_dirty && !node.layout.paint_dirty);
        assert!(work[0] > 0);
        assert_eq!(work[1], ambiguous, "only unauthenticated identities may conservatively invalidate: {work:?}");

        let prepared = complete_settled_async(&doc, 640.0);
        let node = doc.find_webcore_mut(item).unwrap();
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.paint_dirty = true;
        node.has_dirty_layout_descendant = true;
        let line_cache = node.layout.line_cache.as_ptr();
        assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 9), Ok(()));
        let node = doc.get_box_by_id(item).unwrap();
        assert!(node.layout.layout_dirty && node.layout.intrinsic_dirty && node.layout.paint_dirty && node.has_dirty_layout_descendant);
        assert_eq!(node.layout.line_cache.as_ptr(), line_cache);
        assert_eq!(node.layout.cached_intrinsic_w.get().to_bits(), 40.0f32.to_bits());
        assert!(doc.root.has_dirty_layout_descendant);
    }

    #[test]
    fn prepared_finish_changed_style_keeps_blanket_metric_invalidation() {
        for case in ["width", "font", "paint", "variables", "display"] {
            let mut live = WebCore::new("div");
            live.layout.last_containing_width = 640.0;
            live.layout.cached_intrinsic_w.set(123.0);
            live.layout.layout_dirty = false;
            live.layout.intrinsic_dirty = false;
            live.layout.paint_dirty = false;
            live.has_dirty_layout_descendant = false;
            let inputs = HashMap::from([(live.node_id, CascadeLayoutInput::capture(&live))]);
            let mut prepared = live.clone();
            let style = Arc::make_mut(&mut prepared.style);
            match case {
                "width" => style.box_.width = crate::types::CssLength::Px(80.0),
                "font" => style.font.font_size = crate::types::CssLength::Px(24.0),
                "paint" => style.text.color = crate::types::Color::rgb(255, 0, 0),
                "variables" => { Arc::make_mut(&mut style.custom_props).insert("--size".into(), "80px".into()); }
                _ => style.box_.display = crate::types::Display::None,
            }
            let previous = apply_cascade_fields(&mut live, &mut prepared);
            finish_prepared_cascade_node(&mut live, &prepared, previous, &inputs, false);
            assert!(live.layout.layout_dirty && live.layout.intrinsic_dirty && live.layout.paint_dirty && live.has_dirty_layout_descendant, "case={case}");
            assert!(live.layout.cached_intrinsic_w.get().is_nan(), "case={case}");
        }
    }

    fn prepared_invalidation_mode<R>(original: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { ORIGINAL_PREPARED_INVALIDATION.set(self.0); }
        }
        let _restore = Restore(ORIGINAL_PREPARED_INVALIDATION.replace(original));
        super::super::cascade::SUBTREE_INVALIDATION_NODE_VISITS.set(0);
        let result = run();
        (result, super::super::cascade::SUBTREE_INVALIDATION_NODE_VISITS.get())
    }

    fn seed_invalidation_caches(node: &mut WebCore) {
        node.layout.last_containing_width = 640.0;
        node.layout.layout_dirty = false;
        node.layout.intrinsic_dirty = false;
        node.layout.paint_dirty = false;
        node.has_dirty_layout_descendant = false;
        node.layout.cached_intrinsic_w.set(37.0);
        node.layout.line_cache.push(crate::types::LayoutLine {
            width: 37.0, char_x: vec![0.0, 13.0, 37.0], ..Default::default()
        });
        for child in &mut node.children { seed_invalidation_caches(child); }
        if let Some(shadow) = &mut node.shadow_root {
            for child in &mut shadow.children { seed_invalidation_caches(child); }
        }
    }

    fn compare_invalidation_state(a: &WebCore, b: &WebCore) {
        compare_styles(a, b);
        assert_eq!(a.node_id, b.node_id);
        assert_eq!((a.layout.layout_dirty, a.layout.intrinsic_dirty, a.layout.paint_dirty,
            a.has_dirty_layout_descendant, a.cascade_dirty, a.has_dirty_descendant),
            (b.layout.layout_dirty, b.layout.intrinsic_dirty, b.layout.paint_dirty,
            b.has_dirty_layout_descendant, b.cascade_dirty, b.has_dirty_descendant), "{}", a.tag);
        assert_eq!(a.layout.cached_intrinsic_w.get().to_bits(), b.layout.cached_intrinsic_w.get().to_bits());
        assert_eq!(format!("{:?}", a.layout.line_cache), format!("{:?}", b.layout.line_cache));
        assert_eq!(format!("{:?}", a.layout.inline_runs), format!("{:?}", b.layout.inline_runs));
        for (a, b) in a.children.iter().zip(&b.children) { compare_invalidation_state(a, b); }
        if let (Some(a), Some(b)) = (&a.shadow_root, &b.shadow_root) {
            for (a, b) in a.children.iter().zip(&b.children) { compare_invalidation_state(a, b); }
        }
    }

    fn publish_invalidation_fixture(doc: &Document, snapshot: &Document, settled: bool, original: bool)
        -> (Document, usize)
    {
        let mut live = doc.clone();
        let mut inputs = CascadeInputs::capture(doc, 640.0, 480.0, 0);
        if settled { inputs.settled_authored = Some(settled_authored_inputs(&doc.root).unwrap()); }
        let prepared = PreparedCascade { inputs, snapshot: snapshot.clone(), worker: None };
        let (_, visits) = prepared_invalidation_mode(original, || {
            assert_eq!(prepared.commit(&mut live, 640.0, 480.0, 0), Ok(()));
        });
        (live, visits)
    }

    #[test]
    fn prepared_subtree_invalidation_nested_original_oracle_and_exact_work() {
        // Debug publication holds owned WebCore values at each level in both
        // modes; 64 levels fit the default 2 MiB test-thread stack.
        std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(|| {
            for depth in [1, 16, 64] {
                let mut doc = initial_fixture("");
                let mut root = WebCore::new("div");
                Arc::make_mut(&mut root.style).box_.text_decoration.underline = true;
                for _ in 1..depth {
                    let mut parent = WebCore::new("div");
                    Arc::make_mut(&mut parent.style).box_.text_decoration.underline = true;
                    parent.children.push(root); root = parent;
                }
                doc.root = root;
                seed_invalidation_caches(&mut doc.root);
                let mut snapshot = prepare_snapshot(&doc, 640.0, 480.0);
                fn recolor(node: &mut WebCore) {
                    Arc::make_mut(&mut node.style).text.color = crate::types::Color::rgb(255, 0, 0);
                    for child in &mut node.children { recolor(child); }
                }
                recolor(&mut snapshot.root);
                for settled in [false, true] {
                    let (old, old_work) = publish_invalidation_fixture(&doc, &snapshot, settled, true);
                    let (new, work) = publish_invalidation_fixture(&doc, &snapshot, settled, false);
                    compare_invalidation_state(&new.root, &old.root);
                    assert_eq!(old_work, depth * (depth + 1) / 2);
                    assert_eq!(work, depth);
                }
            }
        }).unwrap().join().unwrap();
    }

    #[test]
    fn prepared_subtree_invalidation_unchanged_shallow_and_predirty_caches_match_original() {
        for case in ["unchanged", "parent", "siblings", "predirty"] {
            let mut doc = initial_fixture("");
            doc.root = WebCore::new("main");
            for _ in 0..32 { doc.root.children.push(WebCore::new("div")); }
            Arc::make_mut(&mut doc.root.style).box_.text_decoration.underline = true;
            for child in &mut doc.root.children {
                Arc::make_mut(&mut child.style).box_.text_decoration.underline = true;
            }
            seed_invalidation_caches(&mut doc.root);
            if case == "predirty" {
                fn dirty(node: &mut WebCore) {
                    node.layout.layout_dirty = true; node.layout.intrinsic_dirty = true;
                    node.has_dirty_layout_descendant = true;
                    for child in &mut node.children { dirty(child); }
                }
                dirty(&mut doc.root);
            }
            let retained = doc.root.style.clone();
            let mut snapshot = prepare_snapshot(&doc, 640.0, 480.0);
            if case == "parent" || case == "predirty" {
                Arc::make_mut(&mut snapshot.root.style).text.color = crate::types::Color::rgb(255, 0, 0);
            } else if case == "siblings" {
                for child in snapshot.root.children.iter_mut().take(2) {
                    Arc::make_mut(&mut child.style).text.color = crate::types::Color::rgb(255, 0, 0);
                }
            }
            let (old, old_work) = publish_invalidation_fixture(&doc, &snapshot, false, true);
            let (new, work) = publish_invalidation_fixture(&doc, &snapshot, false, false);
            compare_invalidation_state(&new.root, &old.root);
            let expected = match case { "unchanged" => 0, "siblings" => 2, _ => 33 };
            assert_eq!((old_work, work), (expected, expected), "{case}");
            if case == "unchanged" || case == "siblings" {
                assert!(Arc::ptr_eq(&new.root.style, &retained));
                assert_eq!(new.root.layout.line_cache.len(), 1);
                assert_eq!(new.root.children[31].layout.line_cache.len(), 1);
            } else {
                assert!(new.root.children.iter().all(|child| child.layout.line_cache.is_empty()));
            }
        }
    }

    #[test]
    fn prepared_subtree_invalidation_generated_reconciliation_and_wrappers_match_original() {
        for case in ["retained", "insert", "remove", "mixed"] {
            let css = match case {
                "insert" => "",
                "mixed" => "main::before{content:'Head' url('badge.svg') 'Tail';display:flex}",
                _ => "main::before{content:'Prefix';display:block}main::after{content:'Suffix'}",
            };
            let mut doc = settled_fixture(css);
            seed_invalidation_caches(&mut doc.root);
            let extra = match case {
                "insert" => "main::before{content:'New';display:block}",
                "remove" => "main::before{content:none}main::after{content:none}",
                _ => "",
            };
            doc.stylesheet.parse_and_add_author(&format!(
                "main{{text-decoration:underline;color:red}}{extra}"));
            doc.stylesheet.rebuild_index();
            let prepared = complete_settled_async(&doc, 640.0);
            let (mut old, _) = publish_invalidation_fixture(&doc, &prepared.snapshot, true, true);
            let (mut new, _) = publish_invalidation_fixture(&doc, &prepared.snapshot, true, false);
            compare_invalidation_state(&new.root, &old.root);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut reference = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0; reference.viewport_h = 480.0;
            engine.layout_after_full_cascade(&mut new, 640.0);
            reference.layout_after_full_cascade(&mut old, 640.0);
            compare_geometry(&new.root, &old.root);
        }
    }

    #[test]
    #[ignore = "manual optimized paired complete-publication benchmark"]
    fn prepared_subtree_invalidation_complete_publication_release_benchmark() {
        use std::hint::black_box;
        use std::time::Instant;

        assert!(!cfg!(debug_assertions), "run this ignored benchmark in an optimized test binary");
        struct RestoreCounting(bool);
        impl Drop for RestoreCounting {
            fn drop(&mut self) { super::super::cascade::COUNT_SUBTREE_INVALIDATION_NODES.set(self.0); }
        }
        let _counting = RestoreCounting(super::super::cascade::COUNT_SUBTREE_INVALIDATION_NODES.replace(false));

        fn batch(doc: &Document, snapshot: &Document, original: bool, iterations: usize) -> f64 {
            // Preparation/cloning is identical and outside timing. Each receipt
            // is consumed once; validation, publication, index rebuilding and
            // receipt destruction are all inside the measured commit call.
            let mut jobs = (0..iterations).map(|_| {
                let live = doc.clone();
                let prepared = PreparedCascade { inputs: CascadeInputs::capture(doc, 640.0, 480.0, 0),
                    snapshot: snapshot.clone(), worker: None };
                (live, Some(prepared))
            }).collect::<Vec<_>>();
            let (elapsed, visits) = prepared_invalidation_mode(original, || {
                let start = Instant::now();
                for (live, prepared) in &mut jobs {
                    black_box(prepared.take().unwrap().commit(black_box(live), 640.0, 480.0, 0)).unwrap();
                }
                start.elapsed().as_secs_f64()
            });
            assert_eq!(visits, 0, "invalidation work counting must be disabled while timing");
            black_box(&jobs);
            elapsed * 1e6 / iterations as f64
        }

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            let middle = samples.len() / 2;
            (samples[middle - 1] + samples[middle]) / 2.0
        }

        eprintln!("Prepared publication: full commit, no parse/capture/reset/output-drop timed; invalidation counts OFF, residual test guards/instrumentation remain. Ratio new/original >1 is slower.");
        for case in ["shallow", "unchanged", "wide", "nested"] {
            let mut doc = initial_fixture("");
            doc.root = WebCore::new("div");
            Arc::make_mut(&mut doc.root.style).box_.text_decoration.underline = true;
            if case == "nested" {
                for _ in 1..64 {
                    let mut parent = WebCore::new("div");
                    Arc::make_mut(&mut parent.style).box_.text_decoration.underline = true;
                    parent.children.push(doc.root); doc.root = parent;
                }
            } else {
                let count = if case == "shallow" { 1 } else { 128 };
                for _ in 0..count {
                    let mut child = WebCore::new("div");
                    Arc::make_mut(&mut child.style).box_.text_decoration.underline = true;
                    doc.root.children.push(child);
                }
            }
            seed_invalidation_caches(&mut doc.root);
            let mut snapshot = prepare_snapshot(&doc, 640.0, 480.0);
            fn recolor(node: &mut WebCore) {
                Arc::make_mut(&mut node.style).text.color = crate::types::Color::rgb(255, 0, 0);
                for child in &mut node.children { recolor(child); }
            }
            match case {
                "nested" => recolor(&mut snapshot.root),
                "wide" => { for child in &mut snapshot.root.children { recolor(child); } }
                "shallow" => { Arc::make_mut(&mut snapshot.root.style).text.color = crate::types::Color::rgb(255, 0, 0); }
                _ => {}
            }
            let (old, _) = publish_invalidation_fixture(&doc, &snapshot, false, true);
            let (new, _) = publish_invalidation_fixture(&doc, &snapshot, false, false);
            compare_invalidation_state(&new.root, &old.root);
            let estimate = batch(&doc, &snapshot, true, 1);
            let iterations = (2000.0 / estimate.max(1.0)).ceil().clamp(1.0, 64.0) as usize;
            let (mut old_times, mut new_times, mut ratios) = (Vec::new(), Vec::new(), Vec::new());
            for trial in 0..14 {
                let mut pair = [0.0; 2];
                for original in if trial % 2 == 0 { [true, false] } else { [false, true] } {
                    pair[usize::from(!original)] = batch(&doc, &snapshot, original, iterations);
                }
                if trial >= 2 {
                    old_times.push(pair[0]); new_times.push(pair[1]); ratios.push(pair[1] / pair[0]);
                }
            }
            let old_us = median(&mut old_times);
            let new_us = median(&mut new_times);
            let ratio = median(&mut ratios);
            eprintln!("Prepared publication {case} n={iterations} pairs=12: original={old_us:.3}us new={new_us:.3}us delta={:+.3}us paired ratio={ratio:.4} range={:.4}..{:.4}",
                new_us - old_us, ratios[0], ratios[ratios.len() - 1]);
        }
    }

    #[test]
    fn prepared_subtree_invalidation_general_wrapper_preserves_shadow_and_predicate_oracle() {
        // Frozen pre-extraction style completion; the general synchronous path
        // must retain both its predicate and recursive shadow/cache effects.
        fn original(root: &mut WebCore, previous: Arc<ComputedStyle>) -> bool {
            let display = matches!(previous.box_.display, crate::types::Display::None)
                != matches!(root.style.box_.display, crate::types::Display::None);
            let decorated = |style: &ComputedStyle| style.box_.text_decoration.has_lines();
            let decoration = (decorated(&previous) || decorated(&root.style))
                && (previous.box_.text_decoration != root.style.box_.text_decoration
                    || previous.box_.text_decoration_color != root.style.box_.text_decoration_color
                    || previous.box_.text_decoration_color.unwrap_or(previous.text.color)
                        != root.style.box_.text_decoration_color.unwrap_or(root.style.text.color)
                    || previous.box_.text_decoration_style != root.style.box_.text_decoration_style
                    || previous.box_.text_decoration_thickness != root.style.box_.text_decoration_thickness);
            let changed = !Arc::ptr_eq(&root.style, &previous) && root.style.as_ref() != previous.as_ref();
            if changed || root.layout.last_containing_width <= 0.0 { root.layout.layout_dirty = true; }
            if !changed { root.style = previous; }
            if display || decoration { super::super::cascade::mark_layout_subtree_dirty(root); }
            changed
        }
        for (property, value) in [("color", "red"), ("display", "none"),
            ("text-decoration", "none"), ("text-decoration", "overline"),
            ("text-decoration-color", "blue"), ("text-decoration-style", "wavy"),
            ("text-decoration-thickness", "3px"), ("width", "12px"), ("color", "black")]
        {
            let mut node = WebCore::new("div");
            node.children.push(WebCore::new("span"));
            node.attach_shadow(crate::types::ShadowMode::Open, "<b>Shadow</b>");
            Arc::make_mut(&mut node.style).box_.text_decoration.underline = true;
            seed_invalidation_caches(&mut node);
            let previous = node.style.clone();
            super::super::apply_property(Arc::make_mut(&mut node.style), property, value);
            let mut expected = node.clone();
            let old = original(&mut expected, previous.clone());
            let new = super::super::cascade::finish_cascade_style(&mut node, previous);
            assert_eq!(new, old, "{property}:{value}");
            compare_invalidation_state(&node, &expected);
        }
    }

    #[test]
    fn prepared_finish_generated_text_roles_sources_and_wrappers_stay_dirty() {
        for case in ["text", "remove", "image", "wrapped"] {
            let initial = match case {
                "image" => "main::before{content:url(old.png);display:block}",
                "wrapped" => "main::before{content:'old';display:flex}",
                _ => "main::before{content:attr(data-label);display:block}",
            };
            let mut doc = settled_fixture(initial);
            let owner = doc.get_element_by_id("owner").unwrap();
            let role = settled_generated_id(&doc, owner, "::before");
            if case == "image" {
                let image = {
                    let pseudo = doc.get_box_by_id(role).unwrap();
                    let mut cursor = crate::layout::preparation::AuthoredCursor::<false>::new(pseudo);
                    cursor.next().unwrap().unwrap().0.node_id
                };
                doc.find_webcore_mut(image).unwrap().image_data = Some(Arc::new(vec![255, 0, 0, 255]));
            }
            doc.find_webcore_mut(owner).unwrap().layout.cached_intrinsic_w.set(400.0);
            match case {
                "text" => { doc.set_attribute(owner, "data-label", "new counter-like text"); }
                "remove" => doc.stylesheet.parse_and_add_author("main::before{content:none}"),
                "image" => doc.stylesheet.parse_and_add_author("main::before{content:url(new.png)}"),
                _ => doc.stylesheet.parse_and_add_author("main::before{content:'new wrapped text';display:block}"),
            }
            let prepared = complete_settled_async(&doc, 640.0);
            assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 9), Ok(()));
            let node = doc.get_box_by_id(owner).unwrap();
            assert!(node.layout.layout_dirty && node.layout.intrinsic_dirty && node.layout.paint_dirty, "case={case}");
            assert!(node.layout.cached_intrinsic_w.get().is_nan(), "case={case}");
            if case == "remove" {
                assert!(doc.get_box_by_id(role).is_none());
            } else {
                let generated = doc.get_box_by_id(role).unwrap();
                assert!(generated.layout.layout_dirty && generated.layout.intrinsic_dirty, "case={case}");
                if case == "image" {
                    let mut cursor = crate::layout::preparation::AuthoredCursor::<false>::new(generated);
                    let (image, _) = cursor.next().unwrap().unwrap();
                    assert_eq!(image.attributes.get("src").map(String::as_str), Some("new.png"));
                    assert!(image.image_data.is_none(), "changed source must not inherit decoded pixels");
                }
            }
        }
    }

    #[test]
    fn prepared_finish_zero_and_duplicate_ids_never_reuse_ambiguous_baselines() {
        let mut doc = crate::parse_html("<main></main>");
        for id in [0, 0, 123456, 123456] {
            let mut node = WebCore::new("div");
            node.node_id = id;
            node.layout.last_containing_width = 640.0;
            node.layout.cached_intrinsic_w.set(123.0);
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            node.layout.paint_dirty = false;
            node.has_dirty_layout_descendant = false;
            doc.root.children.push(node);
        }
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0).layout_inputs();
        assert!(!inputs.contains_key(&0) && !inputs.contains_key(&123456));
        for node in doc.root.children.iter_mut().filter(|node| matches!(node.node_id, 0 | 123456)) {
            let mut prepared = node.clone();
            let previous = apply_cascade_fields(node, &mut prepared);
            finish_prepared_cascade_node(node, &prepared, previous, &inputs, false);
            assert!(node.layout.layout_dirty && node.layout.intrinsic_dirty && node.layout.paint_dirty);
            assert!(node.layout.cached_intrinsic_w.get().is_nan());
        }
    }

    #[test]
    fn prepared_finish_same_style_generated_text_change_invalidates_owner() {
        let mut live = WebCore::new("::before");
        live.text = "old counter text".into();
        live.layout.last_containing_width = 640.0;
        live.layout.cached_intrinsic_w.set(123.0);
        live.layout.layout_dirty = false;
        live.layout.intrinsic_dirty = false;
        live.layout.paint_dirty = false;
        live.has_dirty_layout_descendant = false;
        let identity = live.style.clone();
        let inputs = HashMap::from([(live.node_id, CascadeLayoutInput::capture(&live))]);
        let mut prepared = live.clone();
        prepared.text = "new counter text".into();
        reconcile_generated(&mut live, prepared, &inputs, None);
        assert!(Arc::ptr_eq(&live.style, &identity));
        assert_eq!(live.text, "new counter text");
        assert!(live.layout.layout_dirty && live.layout.intrinsic_dirty && live.layout.paint_dirty);
        assert!(live.layout.cached_intrinsic_w.get().is_nan());
    }

    #[test]
    fn prepared_finish_canonical_and_global_dirty_styles_geometry_pixels_dpr_1_2() {
        for case in ["equal", "width", "font", "display", "generated", "wrapper"] {
            for scale in [1.0, 2.0] {
                let html = format!("<style>body{{margin:0;font:12px 'Rune Cache Fixture';background:white}}main{{width:240px}}#target{{background:#def;padding:3px;border:1px solid blue}}{}</style><main id=owner data-label=old><div id=target>Neutral measured text<span> inline tail</span></div><div style='height:24px;background:red'></div></main>",
                    if case == "generated" { "main::before{content:attr(data-label);display:flex;background:yellow}" } else { "" });
                let run = |mode| {
                    let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = false;
                    let mut engine = crate::layout::LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.viewport_h = 480.0;
                    engine.scale = scale;
                    let mut doc = crate::parse_html(&html);
                    engine.layout(&mut doc, 640.0);
                    match case {
                        "width" => doc.stylesheet.parse_and_add_author("main{width:120px}"),
                        "font" => doc.stylesheet.parse_and_add_author("main{font-size:24px}"),
                        "display" => doc.stylesheet.parse_and_add_author("#target{display:none}"),
                        "generated" => { let id = doc.get_element_by_id("owner").unwrap(); doc.set_attribute(id, "data-label", "new generated text"); }
                        "wrapper" => {
                            let id = doc.get_element_by_id("owner").unwrap();
                            let owner = doc.find_webcore_mut(id).unwrap();
                            let mut wrapper = WebCore::new("anonymous-block");
                            wrapper.node_id = 0;
                            Arc::make_mut(&mut wrapper.style).box_.display = crate::types::Display::Block;
                            wrapper.children = std::mem::take(&mut owner.children);
                            owner.children.push(wrapper);
                        }
                        _ => {}
                    }
                    doc.style_dirty = true;
                    let mut ambiguous = 0;
                    let work = if mode == 2 {
                        engine.layout(&mut doc, 640.0);
                        [0; 2]
                    } else {
                        assert!(supported_settled(&doc, 640.0, 480.0),
                            "pixel fixture admission case={case} mode={mode} DPR={scale}");
                        let prepared = complete_settled_async(&doc, 640.0);
                        let known = prepared.inputs.layout_inputs();
                        ambiguous = prepared.inputs.nodes.iter().filter(|node| !known.contains_key(&node.id)).count();
                        let (_, work) = publication_reference(mode == 1, || {
                            assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 9), Ok(()));
                        });
                        engine.layout_after_full_cascade(&mut doc, 640.0);
                        work
                    };
                    let mut nodes = Vec::new();
                    walk(&doc.root, |node| nodes.push((node.tag.clone(), node.text.clone(), node.style.clone(),
                        node.layout.content_rect, node.layout.border_rect, node.layout.margin_rect,
                        node.layout.baseline.to_bits(), node.layout.line_cache.iter().map(|line|
                            (line.text_start, line.text_length, line.width.to_bits(), line.height.to_bits(),
                                line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>())).collect::<Vec<_>>())));
                    let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (480.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    (nodes, pixels, work, ambiguous)
                };
                let actual = run(0);
                for oracle in [run(1), run(2)] {
                    assert_eq!(actual.0.len(), oracle.0.len(), "topology case={case} DPR={scale}");
                    for (node, (actual, expected)) in actual.0.iter().zip(&oracle.0).enumerate() {
                        assert!(actual == expected, "semantic style/geometry case={case} node={node} tag={} DPR={scale}", actual.0);
                    }
                    assert_eq!(actual.1.data().len(), oracle.1.data().len());
                    let first = actual.1.data().iter().zip(oracle.1.data()).position(|(a, b)| a != b);
                    assert!(first.is_none(), "exact pixels case={case} DPR={scale} first_byte={first:?}");
                }
                if case == "equal" {
                    assert_eq!(actual.2[1], actual.3, "authenticated equal nodes must avoid blanket invalidation");
                    assert!(actual.2[0] > 0);
                }
            }
        }
    }

    fn fixture() -> Document {
        let mut doc = crate::parse_html(
            "<style>html{font-size:62.5%}main{--ink:#123456}.leaf{color:var(--ink);font-size:2rem}input:checked{color:red}</style><main><div class=leaf>Alpha</div><input type=checkbox></main>",
        );
        doc.viewport_w = 640.0;
        doc.viewport_h = 480.0;
        doc
    }

    #[test]
    fn prepared_cascade_authenticates_and_matches_the_active_view_transition() {
        let mut doc = initial_fixture("html:active-view-transition-type(Foo) #entry { color: green }");
        let before = CascadeDocumentEnvironment::capture(&doc);
        doc.start_view_transition(vec!["Foo".into()]);
        assert!(!before.matches(&doc));
        let active = CascadeDocumentEnvironment::capture(&doc);
        let snapshot = normalized_handoff_input(&doc, false);
        let mut cursor = CascadeCursor::new_prepared_cancellable(snapshot, &AtomicBool::new(false)).unwrap();
        while !cursor.is_complete() {
            cursor.step(128, Duration::ZERO);
        }
        let result = cursor.into_document().unwrap();
        let leaf = result.query_selector("#entry").unwrap();
        assert_eq!(result.computed_style_property_current(leaf, "color"), "rgb(0, 128, 0)");
        assert!(active.matches(&doc));
        doc.view_transition.as_mut().unwrap().types = vec!["foo".into()];
        assert!(!active.matches(&doc));
        doc.clear_view_transition();
        assert!(!active.matches(&doc));
        assert!(before.matches(&doc));
    }

    fn normalized_handoff_input(doc: &Document, settled: bool) -> PreparedCascadeSnapshot {
        let mut inputs = CascadeInputs::capture(doc, 640.0, 480.0, 7);
        let mut snapshot = prepare_snapshot(doc, 640.0, 480.0);
        if settled {
            assert!(supported_settled(doc, 640.0, 480.0));
            inputs.settled_authored = Some(settled_authored_inputs(&doc.root).unwrap());
            crate::layout::block::unwrap_all_anonymous_blocks(&mut snapshot.root);
            assert!(inputs.accepts_output(&snapshot));
        } else {
            assert!(supported(doc, 640.0, 480.0));
        }
        install_normalized_snapshot_sources(NormalizedCascadeSnapshot { document: snapshot,
            view_transition_state: inputs.environment.view_transition_state.clone() }, &inputs.sheet, inputs.sheet_prepared)
    }

    #[test]
    fn normalized_handoff_initial_settled_exact_matches_styles_geometry_pixels() {
        let css = "main::before{content:'Prefix';display:block}main::after{content:'Suffix';display:inline-block}.leaf:hover{color:red}#link:nth-child(2n+1){border:1px solid blue}main:has(>ol) #link::selection{color:purple}@media(min-width:600px){main{--badge:'Wide'}}@container(min-width:10px){a{color:green}}";
        for settled in [false, true] {
            for scale in [1.0, 2.0] {
                let mut doc = if settled { settled_fixture(css) } else { initial_fixture(css) };
                doc.device_pixel_ratio = scale;
                let mut wrappers = 0;
                walk(&doc.root, |node| wrappers += usize::from(crate::layout::preparation::anonymous(node)));
                assert_eq!(wrappers > 0, settled);
                let prepared = normalized_handoff_input(&doc, settled);
                // Forced old worker route: normalized, authenticated document
                // still sent through public cursor's unconditional cleanup.
                let old_input = prepared.document.clone();
                super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.set(0));
                let mut actual = CascadeCursor::new_prepared_cancellable(prepared, &AtomicBool::new(false)).unwrap();
                assert_eq!(super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.get()), 0);
                assert!(!actual.uses_whole_pass_fallback());
                let mut expected = CascadeCursor::new(old_input);
                assert_eq!(super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.get()), 1);
                assert!(!expected.uses_whole_pass_fallback());
                compare_styles(actual.root(), expected.root());
                while !actual.is_complete() { actual.step(1, Duration::ZERO); }
                while !expected.is_complete() { expected.step(1, Duration::ZERO); }
                let mut actual = actual.into_document().unwrap();
                let mut expected = expected.into_document().unwrap();
                compare_styles(&actual.root, &expected.root);
                let none = HashSet::new();
                let maps = |document: &Document| crate::css::cascade_parallel::match_tree_with_ancestor_nodes(
                    &document.root, &document.stylesheet, 640.0, 480.0, document.focused_box,
                    document.keyboard_focus, &none, &none, &none, 0, &document.base_url);
                let a = maps(&actual); let b = maps(&expected);
                assert_eq!(a.len(), b.len());
                for (id, sets) in &b {
                    assert!(crate::css::cascade_incremental::match_sets_equal(&a[id], sets),
                        "settled={settled} DPR={scale} node={id}");
                }
                let render = |document: &mut Document| {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    let mut engine = crate::layout::LayoutEngine::new();
                    engine.viewport_h = 480.0; engine.scale = scale;
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.layout_no_cascade(document, 640.0);
                    drop(engine);
                    let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (480.0 * scale) as u32).unwrap();
                    renderer.render(document, &mut pixels, scale);
                    pixels.data().to_vec()
                };
                let a = render(&mut actual); let b = render(&mut expected);
                compare_geometry(&actual.root, &expected.root);
                assert_eq!(a, b, "exact pixels settled={settled} DPR={scale}");
            }
        }
    }

    #[test]
    fn normalized_handoff_public_raw_fragments_still_normalize_and_cancel_early() {
        let mut doc = initial_fixture("");
        let children = std::mem::take(&mut doc.root.children);
        let mut inner = WebCore::new("anonymous-table-cell"); inner.children = children;
        let mut outer = WebCore::new("anonymous-block"); outer.children.push(inner);
        doc.root.children.push(outer);
        assert!(!supported(&doc, 640.0, 480.0));
        super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.set(0));
        assert!(CascadeCursor::new_cancellable(doc.clone_for_geometry(), &AtomicBool::new(true)).is_err());
        assert_eq!(super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.get()), 0);
        let mut cursor = CascadeCursor::new(doc.clone());
        assert_eq!(super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.get()), 1);
        let mut wrappers = 0;
        walk(cursor.root(), |node| wrappers += usize::from(crate::layout::preparation::anonymous(node)));
        assert_eq!(wrappers, 0);
        while !cursor.is_complete() { cursor.step(1, Duration::ZERO); }
        let expected = cursor.into_document().unwrap();
        // The legacy raw test helper must also establish normalization rather
        // than silently certifying a raw document as already normalized.
        let source = doc.stylesheet.clone();
        let prepared = install_owned_snapshot_sources(prepare_snapshot(&doc, 640.0, 480.0), &source,
            source.cascade_preparation_is_current());
        let mut actual = CascadeCursor::new_prepared_cancellable(prepared, &AtomicBool::new(false)).unwrap();
        assert_eq!(super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.get()), 1);
        while !actual.is_complete() { actual.step(1, Duration::ZERO); }
        compare_styles(&actual.into_document().unwrap().root, &expected.root);
    }

    #[test]
    fn normalized_handoff_pre_cancel_has_zero_cleanup_and_no_partial_result() {
        for settled in [false, true] {
            let doc = if settled { settled_fixture("main::before{content:'Prefix';display:block}") }
                else { initial_fixture("") };
            let before = doc.root.clone();
            let prepared = normalized_handoff_input(&doc, settled);
            super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.set(0));
            assert!(CascadeCursor::new_prepared_cancellable(prepared, &AtomicBool::new(true)).is_err());
            assert_eq!(super::CURSOR_SOURCE_NORMALIZATIONS.with(|count| count.get()), 0);
            compare_styles(&doc.root, &before);
        }
    }

    fn complete(doc: &Document) -> PreparedCascade {
        let inputs = CascadeInputs::capture(doc, 640.0, 480.0, 0);
        let snapshot = install_owned_snapshot_sources(prepare_snapshot(doc, 640.0, 480.0),
            &inputs.sheet, inputs.sheet_prepared);
        let mut cursor = CascadeCursor::new_prepared_cancellable(snapshot, &AtomicBool::new(false)).unwrap();
        while !cursor.is_complete() {
            cursor.step(3, Duration::ZERO);
        }
        PreparedCascade {
            inputs,
            snapshot: cursor.into_document().unwrap(),
            worker: None,
        }
    }

    fn completed_job(doc: &Document) -> (CascadePreparation, usize) {
        let PreparedCascade { inputs, snapshot, .. } = complete(doc);
        let nodes = inputs.nodes.len();
        let (sender, receiver) = mpsc::channel();
        assert!(sender.send(Some(snapshot)).is_ok());
        (CascadePreparation {
            inputs: Some(inputs), receiver, running: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)), finished: false,
        }, nodes)
    }

    #[test]
    fn cascade_terminal_attribution_is_exact_without_global_profiler() {
        use crate::profile::Phase::*;
        for case in ["applied", "epoch", "inputs", "output", "none", "disconnected"] {
            let mut doc = fixture();
            let PreparedCascade { inputs, mut snapshot, .. } = complete(&doc);
            if case == "inputs" { doc.root.text.push_str("changed"); }
            if case == "output" { snapshot.root.tag = "invalid".into(); }
            let (sender, receiver) = mpsc::channel();
            match case {
                "disconnected" => {}
                "none" => sender.send(None).unwrap(),
                _ => sender.send(Some(snapshot)).unwrap(),
            }
            drop(sender);
            let cancelled = Arc::new(AtomicBool::new(false));
            let mut job = CascadePreparation { inputs: Some(inputs), receiver,
                running: Arc::new(AtomicBool::new(false)), cancelled: cancelled.clone(),
                finished: false };
            ATTRIBUTION.with(|events| events.borrow_mut().clear());
            let result = job.poll_and_commit(&mut doc, 640.0, 480.0, u64::from(case == "epoch"));
            let expected = match case {
                "applied" => { assert!(matches!(result, CascadeCommitPoll::Applied)); CascadePrepareApplied }
                "epoch" => {
                    assert!(matches!(result, CascadeCommitPoll::Stale));
                    assert!(cancelled.load(Ordering::Acquire));
                    CascadePrepareStaleEpoch
                }
                "inputs" => { assert!(matches!(result, CascadeCommitPoll::Stale)); CascadePrepareStaleInputs }
                "output" => { assert!(matches!(result, CascadeCommitPoll::Unsupported)); CascadePrepareUnsupportedOutput }
                "none" => { assert!(matches!(result, CascadeCommitPoll::Unsupported)); CascadePrepareReceivedNone }
                _ => { assert!(matches!(result, CascadeCommitPoll::Unsupported)); CascadePrepareDisconnected }
            };
            ATTRIBUTION.with(|events| assert_eq!(*events.borrow(), vec![expected], "{case}"));
            assert!(matches!(job.poll_and_commit(&mut doc, 640.0, 480.0, 0), CascadeCommitPoll::Retired));
            ATTRIBUTION.with(|events| assert_eq!(*events.borrow(), vec![expected], "repeat {case}"));
        }
        ATTRIBUTION.with(|events| events.borrow_mut().clear());
    }

    fn reset_commit_counts() {
        LIVE_VALIDATION_WALKS.with(|count| count.set(0));
        LIVE_VALIDATION_NODES.with(|count| count.set(0));
        OUTPUT_VALIDATION_WALKS.with(|count| count.set(0));
    }

    fn commit_counts() -> (usize, usize, usize) {
        (LIVE_VALIDATION_WALKS.with(|count| count.get()),
            LIVE_VALIDATION_NODES.with(|count| count.get()),
            OUTPUT_VALIDATION_WALKS.with(|count| count.get()))
    }

    #[test]
    fn cascade_atomic_commit_halves_validation_with_identical_publication() {
        let mut doc = fixture();
        let mut expected = doc.clone();
        let (mut job, nodes) = completed_job(&doc);
        let (mut separate, _) = completed_job(&expected);
        reset_commit_counts();
        assert!(matches!(job.poll_and_commit(&mut doc, 640.0, 480.0, 0), CascadeCommitPoll::Applied));
        assert_eq!(commit_counts(), (1, nodes, 1));
        reset_commit_counts();
        let CascadePreparationPoll::Ready(prepared) = separate.poll(&expected, 640.0, 480.0, 0)
            else { panic!("completed separate job must be ready"); };
        assert_eq!(prepared.commit(&mut expected, 640.0, 480.0, 0), Ok(()));
        assert_eq!(commit_counts(), (2, nodes * 2, 2));
        let rows = |doc: &Document| {
            let mut rows = Vec::new();
            walk(&doc.root, |node| rows.push((node.node_id, node.tag.clone(), node.text.clone(),
                node.attributes.clone(), node.style.clone(), node.matched_rules.iter()
                    .map(|rule| (rule.selector.clone(), rule.declarations.clone(), rule.specificity,
                        rule.source.clone(), rule.layer.clone(), rule.layer_rank)).collect::<Vec<_>>(),
                node.layout.layout_dirty, node.layout.intrinsic_dirty, node.layout.paint_dirty)));
            rows
        };
        assert!(rows(&doc) == rows(&expected), "atomic and separate publication must agree exactly");
        assert!(same_sheet_source(&doc.stylesheet, &expected.stylesheet));
        reset_commit_counts();
        assert!(matches!(job.poll_and_commit(&mut doc, 640.0, 480.0, 0), CascadeCommitPoll::Retired));
        assert_eq!(commit_counts(), (0, 0, 0));
    }

    #[test]
    fn cascade_atomic_commit_rejects_stale_inputs_and_invalid_output_without_publication() {
        for mutation in ["epoch", "style", "text", "viewport", "output"] {
            let mut doc = fixture();
            let PreparedCascade { inputs, mut snapshot, .. } = complete(&doc);
            match mutation {
                "style" => Arc::make_mut(&mut doc.root.style).text.color = crate::types::Color::rgb(1, 2, 3),
                "text" => doc.root.children[0].text.push_str("changed"),
                "output" => snapshot.root.tag = "invalid".into(),
                _ => {}
            }
            let before = doc.root.style.clone();
            let (sender, receiver) = mpsc::channel();
            sender.send(Some(snapshot)).unwrap();
            let mut job = CascadePreparation { inputs: Some(inputs), receiver,
                running: Arc::new(AtomicBool::new(false)), cancelled: Arc::new(AtomicBool::new(false)),
                finished: false };
            reset_commit_counts();
            let result = job.poll_and_commit(&mut doc,
                if mutation == "viewport" { 641.0 } else { 640.0 }, 480.0,
                u64::from(mutation == "epoch"));
            if mutation == "output" {
                assert!(matches!(result, CascadeCommitPoll::Unsupported));
                assert_eq!(OUTPUT_VALIDATION_WALKS.with(|count| count.get()), 1);
            } else {
                assert!(matches!(result, CascadeCommitPoll::Stale), "{mutation}");
                assert_eq!(OUTPUT_VALIDATION_WALKS.with(|count| count.get()), 0);
            }
            assert!(Arc::ptr_eq(&before, &doc.root.style), "{mutation} must not publish");
        }
        reset_commit_counts();
    }

    #[test]
    fn cascade_atomic_commit_preserves_pending_and_unsupported_protocol() {
        for changed in [false, true] {
            let mut doc = fixture();
            let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
            let nodes = inputs.nodes.len();
            let (sender, receiver) = mpsc::channel();
            let mut job = CascadePreparation { inputs: Some(inputs), receiver,
                running: Arc::new(AtomicBool::new(true)), cancelled: Arc::new(AtomicBool::new(false)),
                finished: false };
            reset_commit_counts();
            assert!(matches!(job.poll_and_commit(&mut doc, 640.0, 480.0, 0), CascadeCommitPoll::Pending));
            assert_eq!(commit_counts(), (0, 0, 0));
            if changed { Arc::make_mut(&mut doc.root.style).text.color = crate::types::Color::WHITE; }
            let before = doc.root.style.clone();
            sender.send(None).unwrap();
            let result = job.poll_and_commit(&mut doc, 640.0, 480.0, 0);
            assert!(if changed { matches!(result, CascadeCommitPoll::Stale) }
                else { matches!(result, CascadeCommitPoll::Unsupported) });
            assert_eq!(commit_counts(), (1, nodes, 0));
            assert!(Arc::ptr_eq(&before, &doc.root.style));
            assert!(matches!(job.poll_and_commit(&mut doc, 640.0, 480.0, 0), CascadeCommitPoll::Retired));
        }
        reset_commit_counts();
    }

    #[test]
    fn live_validation_walks_once_each_at_poll_and_commit() {
        fn reset_counts() {
            ADMISSION_TOPOLOGY_WALKS.with(|count| count.set(0));
            LIVE_VALIDATION_WALKS.with(|count| count.set(0));
            LIVE_VALIDATION_NODES.with(|count| count.set(0));
        }
        fn counts() -> (usize, usize, usize) {
            (ADMISSION_TOPOLOGY_WALKS.with(|count| count.get()),
                LIVE_VALIDATION_WALKS.with(|count| count.get()),
                LIVE_VALIDATION_NODES.with(|count| count.get()))
        }
        for changed_after_poll in [false, true] {
            let mut doc = fixture();
            assert!(supported(&doc, 640.0, 480.0));
            let (mut job, nodes) = completed_job(&doc);
            reset_counts();
            let CascadePreparationPoll::Ready(prepared) = job.poll(&doc, 640.0, 480.0, 0)
                else { panic!("valid completed output must be ready"); };
            assert_eq!(counts(), (0, 1, nodes), "poll must validate live nodes once without repeating admission");
            if changed_after_poll {
                Arc::make_mut(&mut doc.root.style).text.color = crate::types::Color::rgb(1, 2, 3);
            }
            let style = doc.root.style.clone();
            reset_counts();
            let result = prepared.commit(&mut doc, 640.0, 480.0, 0);
            assert_eq!(counts(), (0, 1, nodes), "commit must independently revalidate live nodes once");
            if changed_after_poll {
                assert_eq!(result, Err(CascadeCommitError::Stale));
                assert!(Arc::ptr_eq(&doc.root.style, &style));
            } else {
                assert_eq!(result, Ok(()));
            }
        }
        reset_counts();
    }

    #[test]
    fn single_pass_live_validation_retains_environment_and_topology_exclusions() {
        let doc = fixture();
        assert!(supported(&doc, 640.0, 480.0));
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        for mutation in ["duplicate-id", "pseudo", "anonymous", "projected", "reorder",
            "animation-overrides", "transition-states", "invalid-dpr"]
        {
            let mut changed = doc.clone();
            match mutation {
                "duplicate-id" => changed.root.children[0].node_id = changed.root.node_id,
                "pseudo" => changed.root.children[0].tag = "::before".into(),
                "anonymous" => changed.root.children[0].tag = "anonymous-block".into(),
                "projected" => { changed.root.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); }
                "reorder" => crate::dom::query_selector_mut(&mut changed.root, "main").unwrap().children.swap(0, 1),
                "animation-overrides" => { changed.animation_overrides.insert(changed.root.node_id, Vec::new()); }
                "transition-states" => { changed.transition_states.insert(changed.root.node_id, Vec::new()); }
                "invalid-dpr" => changed.device_pixel_ratio = f32::NAN,
                _ => unreachable!(),
            }
            assert!(!inputs.matches(&changed, 640.0, 480.0, 0), "{mutation}");
        }
        for (width, height) in [(f32::NAN, 480.0), (640.0, f32::INFINITY), (0.0, 480.0)] {
            assert!(!supported_environment(&doc, width, height));
            assert!(!inputs.matches(&doc, width, height, 0));
        }
    }

    #[test]
    fn captured_preparation_proof_preserves_index_validation_without_recompilation() {
        let mut doc = fixture();
        let css: String = (0..1024).map(|index|
            format!(".unused-{index}:is(.one,:not(.two)){{color:red;width:12px}}"))
            .collect();
        doc.stylesheet.parse_and_add_author(&css);
        doc.stylesheet.set_media_environment(640.0, 480.0, 1.0);
        doc.stylesheet.resolve_variables_for_viewport(640.0, 480.0);
        let rules = doc.stylesheet.rules.len();
        super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.set(0));
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        assert!(inputs.sheet_prepared);
        assert_eq!(super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.get()), rules);

        super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.set(0));
        super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
        let snapshot = install_owned_snapshot_sources(prepare_snapshot(&doc, 640.0, 480.0),
            &inputs.sheet, inputs.sheet_prepared);
        let mut cursor = CascadeCursor::new_prepared_cancellable(snapshot, &AtomicBool::new(false)).unwrap();
        while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
        let output = cursor.into_document().unwrap();
        // Source installation authenticates once. Its owned handoff cannot
        // expose a mutable document before cursor construction.
        assert_eq!(super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.get()), rules);
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);

        super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.set(0));
        let mut public_snapshot = prepare_snapshot(&doc, 640.0, 480.0);
        install_snapshot_sources(&mut public_snapshot, &inputs.sheet, inputs.sheet_prepared);
        let mut public_cursor = CascadeCursor::new(public_snapshot);
        while !public_cursor.is_complete() { public_cursor.step(128, Duration::ZERO); }
        assert_eq!(super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.get()), 2 * rules);
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);
        compare_styles(&output.root, &public_cursor.into_document().unwrap().root);

        let mut oracle = prepare_snapshot(&doc, 640.0, 480.0);
        install_snapshot_sources(&mut oracle, &doc.stylesheet.clone_for_cascade_source(), false);
        let mut cursor = CascadeCursor::new(oracle);
        while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
        compare_styles(&output.root, &cursor.into_document().unwrap().root);
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        let rule = doc.stylesheet.rules.iter_mut().find(|rule|
            rule.original_selector == ".leaf").unwrap();
        rule.declarations.insert("color".into(), "blue".into());
        assert!(!inputs.matches(&doc, 640.0, 480.0, 0), "live COW edits still invalidate publication");
        assert!(!inputs.sheet.rules.iter().find(|rule| rule.original_selector == ".leaf").unwrap()
            .declarations.get("color").is_some_and(|value| value == "blue"));
    }

    #[test]
    fn owned_prepared_index_handoff_public_authentication_and_cancel_are_strict() {
        let mut doc = fixture();
        doc.stylesheet.set_media_environment(640.0, 480.0, 1.0);
        doc.stylesheet.resolve_variables_for_viewport(640.0, 480.0);
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        assert!(inputs.sheet_prepared);
        let rules = doc.stylesheet.rules.len();
        for cancellable in [false, true] {
            let mut snapshot = prepare_snapshot(&doc, 640.0, 480.0);
            install_snapshot_sources(&mut snapshot, &inputs.sheet, inputs.sheet_prepared);
            super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.set(0));
            super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
            let mut cursor = if cancellable {
                CascadeCursor::new_cancellable(snapshot, &AtomicBool::new(false)).unwrap()
            } else { CascadeCursor::new(snapshot) };
            assert_eq!(super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.get()), rules);
            assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);
            while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
            compare_styles(&cursor.into_document().unwrap().root, &complete(&doc).snapshot.root);
        }
        for mutation in 0..3 {
            let mut changed = doc.clone();
            let index = changed.stylesheet.rules.iter().position(|rule|
                rule.original_selector == ".leaf").unwrap();
            let count = changed.stylesheet.rules.len();
            match mutation {
                0 => changed.stylesheet.rules[index].declarations.insert("color".into(), "blue".into()),
                1 => changed.stylesheet.rules[index].selectors[0].parts[0] =
                    super::super::SelectorPart::Class("unmatched".into()),
                _ => changed.stylesheet.rules[index].compiled_decls[0].1 =
                    crate::types::CssValue::Raw("changed-preparation".into()),
            }
            assert_eq!(changed.stylesheet.rules.len(), count);
            assert!(!changed.stylesheet.cascade_preparation_is_current());
            if mutation < 2 {
                assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
            } else {
                // Existing commit validation compares authored source, not
                // disposable compilation. Constructors must still rebuild it.
                assert!(inputs.matches(&changed, 640.0, 480.0, 0));
            }
            let mut cursor = CascadeCursor::new(changed.clone());
            while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
            let actual = cursor.into_document().unwrap();
            let expected = complete(&changed);
            compare_styles(&actual.root, &expected.snapshot.root);
        }
        let snapshot = install_owned_snapshot_sources(prepare_snapshot(&doc, 640.0, 480.0),
            &inputs.sheet, inputs.sheet_prepared);
        super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.set(0));
        assert!(CascadeCursor::new_prepared_cancellable(snapshot, &AtomicBool::new(true)).is_err());
        assert_eq!(super::super::stylesheet::INDEX_SOURCE_COMPARISONS.with(|count| count.get()), 0);
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
    }

    #[test]
    fn captured_preparation_proof_rejects_stale_source_and_payloads() {
        for mutation in 0..3 {
            let mut doc = fixture();
            doc.stylesheet.set_media_environment(640.0, 480.0, 1.0);
            doc.stylesheet.resolve_variables_for_viewport(640.0, 480.0);
            let index = doc.stylesheet.rules.iter().position(|rule|
                rule.original_selector == "html" && rule.declarations.contains_key("font-size")).unwrap();
            match mutation {
                0 => doc.stylesheet.rules[index].declarations.insert("font-size".into(), "20px".into()),
                1 => doc.stylesheet.rules.swap(index, index + 1),
                _ => doc.stylesheet.rules[index].compiled_decls.clear(),
            }
            let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
            assert!(!inputs.sheet_prepared, "{mutation}");
            let actual = complete(&doc);
            let mut oracle = prepare_snapshot(&doc, 640.0, 480.0);
            install_snapshot_sources(&mut oracle, &doc.stylesheet.clone_for_cascade_source(), false);
            let mut cursor = CascadeCursor::new(oracle);
            while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
            compare_styles(&actual.snapshot.root, &cursor.into_document().unwrap().root);
            assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        }
    }

    #[test]
    fn snapshot_preparation_defers_source_reassembly_without_live_side_effects() {
        let mut doc = fixture();
        doc.stylesheet.inspect_mode = true;
        doc.stylesheet.rebuild_index();
        let rule = doc.stylesheet.rules.iter().position(|rule|
            rule.original_selector == "html" && rule.declarations.contains_key("font-size")).unwrap();
        let compiled = format!("{:?}", doc.stylesheet.rules[rule].compiled_decls);
        // A public same-count source edit deliberately leaves derived metadata stale.
        doc.stylesheet.rules[rule].declarations.insert("font-size".into(), "20px".into());
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        let style = doc.root.style.clone();
        let mut snapshot = prepare_snapshot(&doc, 640.0, 480.0);
        assert!(snapshot.stylesheet.rules.is_empty(), "owner preparation must not rebuild stylesheet sources");
        assert_eq!(format!("{:?}", doc.stylesheet.rules[rule].compiled_decls), compiled);
        assert!(inputs.sheet.rules[rule].compiled_decls.is_empty(), "validation retains source, not discarded compilation");
        assert!(!inputs.sheet_prepared);
        assert!(Arc::ptr_eq(&doc.root.style, &style));
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        install_snapshot_sources(&mut snapshot, &inputs.sheet, inputs.sheet_prepared);
        let mut cursor = CascadeCursor::new(snapshot);
        while !cursor.is_complete() { cursor.step(3, Duration::ZERO); }
        let output = cursor.into_document().unwrap();
        assert_eq!(output.root.style.font.font_size, crate::types::CssLength::Px(20.0));
        assert!(output.stylesheet.inspect_mode);
        assert_eq!(output.stylesheet.device_pixel_ratio(), doc.device_pixel_ratio);
        assert_eq!(format!("{:?}", doc.stylesheet.rules[rule].compiled_decls), compiled);
        assert!(inputs.sheet.rules[rule].compiled_decls.is_empty());
        assert!(Arc::ptr_eq(&doc.root.style, &style));
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
    }

    #[test]
    fn source_only_capture_preserves_worker_styles_and_exact_order_validation() {
        let mut doc = fixture();
        doc.stylesheet.parse_and_add_author(r#"
            @layer base, theme;
            @property --size { syntax:'<length>'; inherits:false; initial-value:3px }
            @layer base { .leaf { width:13px; color:blue } }
            @layer theme { .leaf { width:var(--size); color:red } }
            @media (min-width:600px) { .leaf::before { content:'Badge'; display:block; height:7px } }
            @counter-style label { system:cyclic; symbols:'A'; suffix:']' }
            @keyframes pulse { from { opacity:.5 } to { opacity:1 } }
        "#);
        doc.stylesheet.set_media_environment(640.0, 480.0, doc.device_pixel_ratio);
        doc.stylesheet.rebuild_index();
        let compiled: usize = doc.stylesheet.rules.iter().map(|rule|
            rule.compiled_decls.len() + rule.compiled_important.len()).sum();
        assert!(compiled > 0);
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        assert!(same_sheet_source(&inputs.sheet, &doc.stylesheet));
        assert!(inputs.sheet.cascade_preparation_is_current());
        assert!(inputs.sheet.rules.iter().zip(&doc.stylesheet.rules).all(|(captured, live)|
            captured.compiled_decls.shares_preparation(&live.compiled_decls)
                && captured.compiled_important.shares_preparation(&live.compiled_important)));
        let lean = complete(&doc);

        // Force canonical reconstruction independently of the reusable preparation.
        let mut oracle = prepare_snapshot(&doc, 640.0, 480.0);
        rebuild_snapshot_sources(&mut oracle, &doc.stylesheet.clone_for_cascade_source());
        let mut cursor = CascadeCursor::new(oracle);
        while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
        compare_styles(&lean.snapshot.root, &cursor.into_document().unwrap().root);
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        doc.stylesheet.rules.reverse();
        assert!(!inputs.matches(&doc, 640.0, 480.0, 0), "source order is authoritative");
    }

    #[test]
    fn prepared_worker_reuse_matches_forced_source_across_environments_and_native_state() {
        let mut doc = fixture();
        doc.stylesheet.parse_and_add_author("@layer base,theme;@layer base{.leaf{color:blue}}@layer theme{.leaf{color:var(--ink)}}@media(min-width:600px){main{--ink:red}.leaf::before{content:'wide';display:block}}@media(max-width:599px){main{--ink:green}}@media(min-resolution:2dppx){.leaf{height:23px}}input:checked{width:19px}main:focus-within{border-left:2px solid purple}");
        doc.stylesheet.set_media_environment(640.0, 480.0, 1.0);
        doc.stylesheet.resolve_variables_for_viewport(640.0, 480.0);
        let input = doc.query_selector("input").unwrap();
        for (width, height, dpr, checked) in [(320.0, 480.0, 2.0, true), (960.0, 720.0, 1.0, false)] {
            doc.device_pixel_ratio = dpr;
            doc.focused_box = input;
            doc.find_webcore_mut(input).unwrap().checkedness = checked;
            let inputs = CascadeInputs::capture(&doc, width, height, 7);
            assert!(inputs.sheet.cascade_preparation_is_current());
            let run = |source: &Stylesheet, prepared: bool| {
                let snapshot = prepare_snapshot(&doc, width, height);
                let mut cursor = if prepared {
                    let snapshot = install_owned_snapshot_sources(snapshot, source, prepared);
                    CascadeCursor::new_prepared_cancellable(snapshot, &AtomicBool::new(false)).unwrap()
                } else {
                    let mut snapshot = snapshot;
                    install_snapshot_sources(&mut snapshot, source, prepared);
                    CascadeCursor::new(snapshot)
                };
                while !cursor.is_complete() { cursor.step(128, Duration::ZERO); }
                cursor.into_document().unwrap()
            };
            super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
            let reused = run(&inputs.sheet, inputs.sheet_prepared);
            assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);
            let oracle = run(&doc.stylesheet.clone_for_cascade_source(), false);
            assert!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()) > 0);
            compare_styles(&reused.root, &oracle.root);
            let finish = |mut snapshot: Document| {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = height;
                engine.scale = dpr;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout_no_cascade(&mut snapshot, width);
                drop(engine);
                let mut pixels = tiny_skia::Pixmap::new((width * dpr) as u32, (height * dpr) as u32).unwrap();
                renderer.render(&mut snapshot, &mut pixels, dpr);
                (snapshot, pixels.data().to_vec())
            };
            let (reused, actual_pixels) = finish(reused);
            let (oracle, expected_pixels) = finish(oracle);
            compare_geometry(&reused.root, &oracle.root);
            assert_eq!(actual_pixels, expected_pixels, "owned index handoff pixels {width}x{height}, DPR={dpr}");
            assert!(inputs.matches(&doc, width, height, 7));
            let mut changed = doc.clone();
            changed.focused_box = 0;
            assert!(!inputs.matches(&changed, width, height, 7));
            let mut changed = doc.clone();
            changed.find_webcore_mut(input).unwrap().checkedness = !checked;
            assert!(!inputs.matches(&changed, width, height, 7));
            let mut changed = doc.clone();
            changed.stylesheet.rules.reverse();
            assert!(!inputs.matches(&changed, width, height, 7));
        }
    }

    fn settled_snapshot_at(doc: &Document, width: f32, height: f32) -> PreparedCascadeSnapshot {
        let inputs = CascadeInputs::capture(doc, width, height, 7);
        let mut snapshot = prepare_snapshot(doc, width, height);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut snapshot.root);
        install_normalized_snapshot_sources(NormalizedCascadeSnapshot { document: snapshot,
            view_transition_state: inputs.environment.view_transition_state.clone() }, &inputs.sheet, inputs.sheet_prepared)
    }

    #[test]
    fn viewport_incremental_worker_cascade_matches_full_cursor() {
        let css = "main::before{content:'P';display:block;width:10vw}\
            @media(min-width:700px){main{color:red}a::after{content:'wide'}}\
            @media(min-width:700px){main{--badge:'Wide'}}a::after{content:var(--badge)}\
            aside{border-left:2vw solid}aside span{border-left-width:inherit;border-left-style:solid}\
            ol{font-size:2vw}#entry{height:5vh;margin-top:1vmin}\
            @property --gap{syntax:'<length>';inherits:true;initial-value:1vw}\
            @property --pad{syntax:'<length>';inherits:false;initial-value:2px}\
            @media(min-width:700px){main{--gap:1em;font-size:20px}}\
            main *{padding-left:var(--gap);--pad:1em;margin-left:var(--pad)}aside{outline:var(--pad) solid}";
        let doc = settled_fixture(css);
        for (width, height) in [(800.0, 480.0), (640.0, 300.0), (500.0, 700.0), (640.0, 480.0)] {
            let mut full = CascadeCursor::new_prepared_cancellable(
                settled_snapshot_at(&doc, width, height), &AtomicBool::new(false)).unwrap();
            while !full.is_complete() { full.step(64, Duration::ZERO); }
            let expected = full.into_document().unwrap();
            let actual = viewport_incremental_cascade(settled_snapshot_at(&doc, width, height), (640.0, 480.0))
                .unwrap_or_else(|_| panic!("{width}x{height} refused"));
            compare_styles(&actual.root, &expected.root);
            // Layout invalidation published onto the live tree.
            let publish = |output: Document| {
                let inputs = CascadeInputs::capture(&doc, width, height, 7);
                let mut live = joint_snapshot(&doc);
                crate::layout::block::unwrap_all_anonymous_blocks(&mut live.root);
                apply_settled_cascade(&mut live.root, output.root, &inputs.layout_inputs());
                live
            };
            // The cursor restyles every node and may invalidate more; the
            // incremental lane must never invalidate a node the cursor keeps.
            fn compare_flags(a: &WebCore, b: &WebCore, size: (f32, f32)) {
                if is_generated_root(a) { return; }
                let (a_flags, b_flags) = (CascadeLayoutInput::capture(a).flags, CascadeLayoutInput::capture(b).flags);
                assert!(a_flags.iter().zip(b_flags).all(|(a, b)| !a || b),
                    "{size:?} {} #{}: incremental {a_flags:?} cursor {b_flags:?}", a.tag, a.node_id);
                for (a, b) in a.children.iter().zip(&b.children) { compare_flags(a, b, size); }
            }
            compare_flags(&publish(actual).root, &publish(expected).root, (width, height));
        }
    }

    fn compare_styles(a: &WebCore, b: &WebCore) {
        assert_eq!(a.tag, b.tag);
        assert_eq!(a.text, b.text, "{}", a.tag);
        assert_eq!(a.attributes, b.attributes, "{}", a.tag);
        assert_eq!(a.style.as_ref(), b.style.as_ref(), "{}", a.tag);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) {
            compare_styles(a, b);
        }
    }

    fn initial_fixture(css: &str) -> Document {
        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(&format!(r#"
            <style>body{{margin:0;font:16px/20px monospace}}
            main{{--badge:'Badge';counter-reset:item;width:400px}}{css}</style>
            <main id=owner><a id=link href='/link'>Authored <span>text</span></a>
            <ol><li id=entry>Entry</li></ol><q>Quoted</q><img id=photo width=20 height=10></main>
            <aside id=stable><span>Stable</span></aside>
            "#), "https://example.test/", |_, _| {});
        doc.viewport_w = 640.0;
        doc.viewport_h = 480.0;
        assert!(supported(&doc, 640.0, 480.0));
        doc
    }

    fn complete_async(doc: &Document) -> PreparedCascade {
        let mut job = CascadePreparation::start(doc, 640.0, 480.0, 0, None)
            .expect("authored-only generated-content sources must admit a worker");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match job.poll(doc, 640.0, 480.0, 0) {
                CascadePreparationPoll::Pending => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                CascadePreparationPoll::Ready(prepared) => return prepared,
                _ => panic!("generated-content worker did not produce a supported output"),
            }
        }
    }

    fn settled_fixture(css: &str) -> Document {
        let mut doc = initial_fixture(css);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 480.0;
        engine.layout(&mut doc, 640.0);
        doc
    }

    fn complete_settled_async(doc: &Document, width: f32) -> PreparedCascade {
        assert!(supported_settled(doc, width, 480.0), "settled source admission");
        let mut inputs = CascadeInputs::capture(doc, width, 480.0, 9);
        inputs.settled_authored = Some(settled_authored_inputs(&doc.root).expect("shared authored ledger"));
        let mut normalized = prepare_snapshot(doc, width, 480.0);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut normalized.root);
        assert!(inputs.accepts_output(&normalized), "normalized settled generated source mapping");
        let mut job = CascadePreparation::start_settled(doc, width, 480.0, 9, None)
            .expect("authenticated settled topology must admit the canonical worker");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match job.poll(doc, width, 480.0, 9) {
                CascadePreparationPoll::Pending => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                CascadePreparationPoll::Ready(prepared) => return prepared,
                _ => panic!("settled worker did not produce a supported output"),
            }
        }
    }

    // Frozen pre-classifier admission, including its original traversal order
    // and early exits. Do not implement this oracle through classify_admission.
    fn original_initial_or_settled_admission(doc: &Document, width: f32, height: f32)
        -> (CascadeAdmission, usize, usize)
    {
        fn original(doc: &Document, width: f32, height: f32, settled: bool,
            walks: &mut usize, visits: &mut usize,
        ) -> bool {
            if !(width.is_finite() && width > 0.0 && height.is_finite() && height > 0.0
                && doc.device_pixel_ratio.is_finite() && doc.device_pixel_ratio > 0.0
                && doc.animation_overrides.is_empty() && doc.active_animations.is_empty()
                && doc.transition_states.is_empty()) { return false; }
            *walks += 1;
            let mut ids = HashSet::new();
            let mut pending = vec![(&doc.root, 0)];
            while let Some((node, depth)) = pending.pop() {
                *visits += 1;
                if depth >= MAX_DEPTH || node.shadow_root.is_some()
                    || crate::types::is_projected_slot_subtree(node)
                    || (node.tag.starts_with("::") && (!settled
                        || !matches!(node.tag.as_str(), "::before" | "::after" | "::marker")))
                    || (node.tag.starts_with("anonymous-") && (!settled
                        || !crate::layout::preparation::anonymous(node)
                        || !node.text.is_empty() || !node.attributes.is_empty()))
                    || (node.node_id != 0 && !ids.insert(node.node_id))
                { return false; }
                pending.extend(node.children.iter().map(|child| (child, depth + 1)));
            }
            true
        }
        let (mut walks, mut visits) = (0, 0);
        let admission = if original(doc, width, height, false, &mut walks, &mut visits) {
            CascadeAdmission::Plain
        } else if original(doc, width, height, true, &mut walks, &mut visits) {
            CascadeAdmission::Settled
        } else { CascadeAdmission::Unsupported };
        (admission, walks, visits)
    }

    #[test]
    fn combined_cascade_admission_matches_original_environment_topology_and_depth() {
        let source = initial_fixture("");
        for case in ["plain", "before", "after", "marker", "unknown-pseudo",
            "wrapper", "table-wrapper", "unknown-wrapper", "wrapper-text", "wrapper-attribute",
            "duplicate", "zero-ids", "shadow", "projected", "generated-projected",
            "depth-limit", "depth-overflow", "width", "height", "dpr",
            "animation", "active-animation", "transition"]
        {
            let mut doc = source.clone();
            let (mut width, mut height) = (640.0, 480.0);
            match case {
                "before" | "after" | "marker" | "unknown-pseudo" => {
                    doc.root.children.push(WebCore::new(match case {
                        "before" => "::before", "after" => "::after", "marker" => "::marker",
                        _ => "::unknown",
                    }));
                }
                "wrapper" | "table-wrapper" | "unknown-wrapper" | "wrapper-text" | "wrapper-attribute" => {
                    let mut node = WebCore::new(match case {
                        "table-wrapper" => "anonymous-table-cell",
                        "unknown-wrapper" => "anonymous-unknown", _ => "anonymous-block",
                    });
                    // Canonical formatting wrappers have no authored DOM ID.
                    node.node_id = 0;
                    if case == "wrapper-text" { node.text = "Not empty".into(); }
                    if case == "wrapper-attribute" { node.attributes.insert("class", "named"); }
                    doc.root.children.push(node);
                }
                "duplicate" => {
                    let id = doc.get_element_by_id("owner").unwrap();
                    let mut node = WebCore::new("div"); node.node_id = id;
                    doc.root.children.push(node);
                }
                "zero-ids" => {
                    for tag in ["div", "span"] {
                        let mut node = WebCore::new(tag); node.node_id = 0;
                        doc.root.children.push(node);
                    }
                }
                "shadow" => { doc.root.attach_shadow(crate::types::ShadowMode::Open, "<b></b>"); }
                "projected" => { doc.root.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); }
                "generated-projected" => {
                    let mut node = WebCore::new("::before");
                    let mut child = WebCore::new("b");
                    child.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into());
                    node.children.push(child); doc.root.children.push(node);
                }
                "depth-limit" | "depth-overflow" => {
                    let depth = if case == "depth-limit" { MAX_DEPTH - 1 } else { MAX_DEPTH };
                    let mut root = WebCore::new("div"); root.node_id = 1000;
                    for index in 0..depth {
                        let mut parent = WebCore::new("div"); parent.node_id = 1001 + index as u32;
                        parent.children.push(root); root = parent;
                    }
                    doc.root = root;
                }
                "width" => width = f32::NAN,
                "height" => height = 0.0,
                "dpr" => doc.device_pixel_ratio = f32::INFINITY,
                "animation" => { doc.animation_overrides.insert(0, Vec::new()); }
                "active-animation" => {
                    doc.active_animations.push(crate::types::AnimState {
                        element_id: 0, animation: Default::default(), start_time: std::time::Instant::now(),
                        paused_at: None, start_event_fired: false, last_iteration_event: 0,
                        list_order: 0, end_event_fired: false,
                        phase: crate::types::animation_types::AnimationPhase::Before,
                        script_play_state: None,
                        web_animation: false,
                        persist_view_transition_target: false,
                        script_timing: false, effect_override: Default::default(),
                        playback_rate: 1.0,
                    });
                }
                "transition" => { doc.transition_states.insert(0, Vec::new()); }
                _ => {}
            }
            let (expected, _, _) = original_initial_or_settled_admission(&doc, width, height);
            ADMISSION_TOPOLOGY_WALKS.set(0);
            assert_eq!(classify_admission(&doc, width, height, true), expected, "{case}");
            assert_eq!(ADMISSION_TOPOLOGY_WALKS.get(), usize::from(supported_environment(&doc, width, height)), "{case}");
            assert_eq!(supported(&doc, width, height), expected == CascadeAdmission::Plain, "initial {case}");
            assert_eq!(supported_settled(&doc, width, height), expected != CascadeAdmission::Unsupported, "settled {case}");
            let literal = match case {
                "plain" | "zero-ids" | "depth-limit" => CascadeAdmission::Plain,
                "before" | "after" | "marker" | "wrapper" | "table-wrapper" => CascadeAdmission::Settled,
                _ => CascadeAdmission::Unsupported,
            };
            assert_eq!(expected, literal, "oracle must exercise intended category: {case}");
            if expected == CascadeAdmission::Unsupported {
                ADMISSION_TOPOLOGY_WALKS.set(0);
                assert!(CascadePreparation::start_initial_or_settled(&doc, width, height, 9, None).is_none(), "{case}");
                assert_eq!(ADMISSION_TOPOLOGY_WALKS.get(), usize::from(supported_environment(&doc, width, height)), "startup {case}");
            }
        }
    }

    #[test]
    fn combined_cascade_admission_one_walk_exact_plain_and_settled_node_counts() {
        let mut doc = initial_fixture("");
        doc.root = WebCore::new("html");
        doc.root.node_id = 0;
        // The old initial walk encounters the wrapper last, then starts over.
        let mut wrapper = WebCore::new("anonymous-block"); wrapper.node_id = 0;
        doc.root.children.push(wrapper);
        for index in 1..=1024 {
            let mut node = WebCore::new("span"); node.node_id = index;
            doc.root.children.push(node);
        }
        for settled in [true, false] {
            if !settled { doc.root.children.remove(0); }
            let (expected, old_walks, old_visits) = original_initial_or_settled_admission(&doc, 640.0, 480.0);
            ADMISSION_TOPOLOGY_WALKS.set(0); ADMISSION_TOPOLOGY_NODES.set(0);
            assert_eq!(classify_admission(&doc, 640.0, 480.0, true), expected);
            let nodes = if settled { 1026 } else { 1025 };
            assert_eq!(ADMISSION_TOPOLOGY_WALKS.get(), 1);
            assert_eq!(ADMISSION_TOPOLOGY_NODES.get(), nodes);
            assert_eq!(old_walks, if settled { 2 } else { 1 });
            assert_eq!(old_visits, nodes * old_walks);
        }
    }

    fn combined_admission_fixture(kind: &str) -> Document {
        match kind {
            "plain" => initial_fixture("main::before{content:'New';display:block}"),
            "generated" => settled_fixture("main::before{content:'Existing';display:block}main::after{content:'After'}"),
            "wrappers" => {
                let mut doc = initial_fixture("");
                let owner = doc.get_element_by_id("owner").unwrap();
                let node = doc.get_box_by_id_mut(owner).unwrap();
                let mut wrapper = WebCore::new("anonymous-block");
                wrapper.node_id = 0;
                wrapper.children = std::mem::take(&mut node.children);
                node.children.push(wrapper);
                doc
            }
            _ => unreachable!(),
        }
    }

    fn finish_combined_admission_job(mut job: CascadePreparation, doc: &Document) -> PreparedCascade {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match job.poll(doc, 640.0, 480.0, 9) {
                CascadePreparationPoll::Pending => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                CascadePreparationPoll::Ready(prepared) => return prepared,
                _ => panic!("combined admission worker did not produce supported output"),
            }
        }
    }

    #[test]
    fn combined_cascade_admission_worker_commit_matches_original_plain_generated_and_wrappers() {
        for kind in ["plain", "generated", "wrappers"] {
            let mut actual = combined_admission_fixture(kind);
            let mut expected = actual.clone();
            let (classification, _, _) = original_initial_or_settled_admission(&actual, 640.0, 480.0);
            let mut nodes = 0;
            walk(&actual.root, |_| nodes += 1);
            ADMISSION_TOPOLOGY_WALKS.set(0); ADMISSION_TOPOLOGY_NODES.set(0);
            let job = CascadePreparation::start_initial_or_settled(&actual, 640.0, 480.0, 9, None).unwrap();
            assert_eq!((ADMISSION_TOPOLOGY_WALKS.get(), ADMISSION_TOPOLOGY_NODES.get()), (1, nodes),
                "startup must consume admission without revalidation: {kind}");
            assert_eq!(job.inputs.as_ref().unwrap().settled_authored.is_some(), classification == CascadeAdmission::Settled);
            let prepared = finish_combined_admission_job(job, &actual);
            let old_job = CascadePreparation::start(&expected, 640.0, 480.0, 9, None)
                .or_else(|| CascadePreparation::start_settled(&expected, 640.0, 480.0, 9, None)).unwrap();
            let reference = finish_combined_admission_job(old_job, &expected);
            compare_styles(&prepared.snapshot.root, &reference.snapshot.root);
            prepared.commit(&mut actual, 640.0, 480.0, 9).unwrap();
            reference.commit(&mut expected, 640.0, 480.0, 9).unwrap();
            compare_styles(&actual.root, &expected.root);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut old_engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0; old_engine.viewport_h = 480.0;
            engine.layout_after_full_cascade(&mut actual, 640.0);
            old_engine.layout_after_full_cascade(&mut expected, 640.0);
            compare_geometry(&actual.root, &expected.root);
        }
    }

    #[test]
    fn combined_cascade_admission_keeps_generated_authentication_and_stale_commit_fences() {
        let mut forged = initial_fixture("");
        forged.root.children.push(WebCore::new("::before"));
        assert_eq!(classify_admission(&forged, 640.0, 480.0, true), CascadeAdmission::Settled);
        assert!(CascadePreparation::start_settled(&forged, 640.0, 480.0, 9, None).is_none());
        assert!(CascadePreparation::start_initial_or_settled(&forged, 640.0, 480.0, 9, None).is_none());
        for kind in ["plain", "generated", "wrappers"] {
            let mut actual = combined_admission_fixture(kind);
            let mut expected = actual.clone();
            let job = CascadePreparation::start_initial_or_settled(&actual, 640.0, 480.0, 9, None).unwrap();
            let prepared = finish_combined_admission_job(job, &actual);
            let job = CascadePreparation::start(&expected, 640.0, 480.0, 9, None)
                .or_else(|| CascadePreparation::start_settled(&expected, 640.0, 480.0, 9, None)).unwrap();
            let reference = finish_combined_admission_job(job, &expected);
            for doc in [&mut actual, &mut expected] {
                let owner = doc.get_element_by_id("owner").unwrap();
                doc.get_box_by_id_mut(owner).unwrap().attributes.insert("class", "raw-stale-edit");
            }
            let before = actual.root.style.clone();
            assert_eq!(prepared.commit(&mut actual, 640.0, 480.0, 9), Err(CascadeCommitError::Stale));
            assert_eq!(reference.commit(&mut expected, 640.0, 480.0, 9), Err(CascadeCommitError::Stale));
            assert!(Arc::ptr_eq(&before, &actual.root.style));
            compare_styles(&actual.root, &expected.root);
        }
    }

    fn settled_generated_id(doc: &Document, owner: u32, role: &str) -> u32 {
        let owner = doc.get_box_by_id(owner).unwrap();
        let mut cursor = crate::layout::preparation::AuthoredCursor::<false>::new(owner);
        while let Some((node, depth)) = cursor.next().unwrap() {
            if depth == 0 && node.tag == role { return node.node_id; }
        }
        panic!("missing authenticated generated role {role} on {}", owner.node_id);
    }

    fn joint_start(doc: &Document, engine: &mut crate::layout::LayoutEngine, width: f32)
        -> JointCascadeGeometryPreparation
    {
        let prepared = complete_settled_async(doc, width);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while prepared.worker_running() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        prepared.begin_geometry(doc, engine, width, 480.0, 9, None).unwrap()
    }

    fn joint_ready(job: &mut JointCascadeGeometryPreparation, doc: &Document,
        engine: &mut crate::layout::LayoutEngine, width: f32,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match job.poll(doc, engine, width, 480.0, 9) {
                JointPreparationPoll::Pending => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                JointPreparationPoll::Ready => break,
                _ => panic!("joint transaction did not become ready"),
            }
        }
    }

    struct JointPrefixRelease(Option<std::sync::mpsc::Sender<()>>);

    impl JointPrefixRelease {
        fn release(&mut self) {
            if let Some(sender) = self.0.take() { let _ = sender.send(()); }
        }
    }

    impl Drop for JointPrefixRelease {
        fn drop(&mut self) { self.release(); }
    }

    fn joint_prefix_fixture() -> Document {
        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(
            "<style>body{margin:0;background:white}#prefix{height:520px;background:red}\
             .tail{height:120px;background:blue}@media(max-width:400px){#prefix{background:green}}</style>\
             <div id=prefix><img id=photo src='photo.png' width=20 height=10></div>\
             <div class=tail></div><div class=tail></div><div class=tail></div>",
            "https://example.test/", |_, _| {});
        doc.viewport_w = 640.0;
        doc.viewport_h = 480.0;
        let photo = doc.get_element_by_id("photo").unwrap();
        let image = doc.get_box_by_id_mut(photo).unwrap();
        image.image_width = 20;
        image.image_height = 10;
        image.image_data_width = 20;
        image.image_data_height = 10;
        image.image_data = Some(Arc::new([23, 41, 73, 255].repeat(20 * 10)));
        doc
    }

    fn joint_paused_prefix(doc: &Document, engine: &mut crate::layout::LayoutEngine)
        -> (JointCascadeGeometryPreparation, crate::layout::preparation::VisibleGeometrySnapshot,
            JointPrefixRelease)
    {
        let prepared = complete_settled_async(doc, 320.0);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while prepared.worker_running() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let (announced, announcement) = std::sync::mpsc::channel();
        let (resume, resumed) = std::sync::mpsc::channel();
        let release = JointPrefixRelease(Some(resume));
        let resumed = std::sync::Mutex::new(resumed);
        let once = AtomicBool::new(false);
        // Only geometry receives this callback: cascade completion cannot pause it.
        let wake = Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                let _ = announced.send(());
                let _ = resumed.lock().unwrap().recv();
            }
        });
        let mut job = prepared.begin_geometry_with_visible(doc, engine, 320.0, 480.0, 9,
            Some(wake)).unwrap();
        assert!(job.produces_visible_checkpoints());
        announcement.recv_timeout(Duration::from_secs(10)).unwrap();
        let snapshot = job.poll_visible(doc, engine, 320.0, 480.0, 9)
            .unwrap().expect("geometry must publish a prefix before its full result");
        assert!(job.running(), "tail remains paused until explicit release");
        assert!(matches!(job.poll(doc, engine, 320.0, 480.0, 9), JointPreparationPoll::Pending),
            "prefix handoff must not publish the full result");
        (job, snapshot, release)
    }

    #[test]
    fn joint_visible_prefix_paused_tail_keeps_owner_unchanged_and_commits_cold_dpr_1_2() {
        for dpr in [1.0, 2.0] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut doc = joint_prefix_fixture();
            doc.device_pixel_ratio = dpr;
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            engine.scale = dpr;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            engine.reset_layout_call_count();
            let before = doc.root.clone();
            let generation = doc.layout_generation;
            let source = CascadeInputs::capture(&doc, 320.0, 480.0, 9);
            let mut oracle = doc.clone();
            let (mut job, snapshot, mut release) = joint_paused_prefix(&doc, &mut engine);
            assert_eq!(snapshot.visible_band, crate::types::Rect::new(0.0, 0.0, 320.0, 480.0));
            let prefix = doc.get_element_by_id("prefix").unwrap();
            assert!(snapshot.completed.iter().any(|subtree|
                subtree.node.node_id == prefix && subtree.node.layout.content_rect.w == 320.0));
            assert_eq!(job.validate_visible_checkpoint(&doc, &engine, &snapshot, 320.0, 480.0, 9), Ok(()));
            let body = crate::dom::query_selector(&doc.root, "body").map(|node| node.node_id);
            let canvas = crate::renderer::VisibleCheckpointCanvas {
                root_is_html: doc.root.tag == "html", body_node_id: body,
            };
            let paint = renderer.prepare_visible_checkpoint(&snapshot, canvas, dpr,
                0, 0, &Default::default(), "").expect("joint prefix must be paintable");
            let mut prefix_pixels = tiny_skia::Pixmap::new((320.0 * dpr) as u32, (480.0 * dpr) as u32).unwrap();
            assert!(renderer.render_visible_checkpoint(&paint, &mut prefix_pixels, dpr));
            assert!(job.running());
            assert!(source.matches(&doc, 320.0, 480.0, 9));
            compare_geometry(&doc.root, &before);
            assert!(Arc::ptr_eq(&doc.root.style, &before.style));
            assert_eq!(doc.layout_generation, generation);
            assert_eq!(doc.viewport_w, 640.0);
            assert_eq!(engine.viewport_w, 640.0);
            assert_eq!(engine.layout_call_count(), 0);
            release.release();
            joint_ready(&mut job, &doc, &mut engine, 320.0);
            assert_eq!(job.geometry.geometry_passes(), 1);
            job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
            assert_eq!(doc.layout_generation, generation.wrapping_add(1));
            assert_eq!(engine.layout_call_count(), 0);
            let mut cold = crate::layout::LayoutEngine::new();
            cold.viewport_h = 480.0;
            cold.scale = dpr;
            cold.font_system = Some(&mut renderer.font_system);
            cold.layout(&mut oracle, 320.0);
            compare_geometry(&doc.root, &oracle.root);
            let mut actual = tiny_skia::Pixmap::new(prefix_pixels.width(), prefix_pixels.height()).unwrap();
            let mut expected = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut actual, dpr);
            renderer.invalidate_display_list();
            renderer.render(&mut oracle, &mut expected, dpr);
            assert!(actual.data() == expected.data(), "final cold parity DPR {dpr}");
            assert!(prefix_pixels.data() == expected.data(), "paused prefix cold parity DPR {dpr}");
        }
    }

    #[test]
    fn joint_visible_prefix_revalidates_current_resources_source_epoch_and_scroll() {
        use crate::layout::preparation::VisiblePrefixRejection;
        let mut doc = joint_prefix_fixture();
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 480.0;
        engine.layout(&mut doc, 640.0);
        engine.reset_layout_call_count();
        let (mut job, snapshot, mut release) = joint_paused_prefix(&doc, &mut engine);
        for case in ["resource", "source", "css", "epoch", "scroll", "generation"] {
            let mut changed = doc.clone();
            let photo = changed.get_element_by_id("photo").unwrap();
            match case {
                "resource" => {
                    let image = changed.get_box_by_id_mut(photo).unwrap();
                    let old = image.image_data.as_ref().unwrap();
                    image.image_data = Some(Arc::new(old.as_ref().clone()));
                }
                "source" => changed.get_box_by_id_mut(photo).unwrap().resolved_src = "other.png".into(),
                "css" => changed.stylesheet.parse_and_add_author("#prefix{background:blue}"),
                "scroll" => changed.scroll_y = 1.0,
                "generation" => changed.layout_generation += 1,
                _ => {}
            }
            assert_eq!(job.validate_visible_checkpoint(&changed, &engine, &snapshot, 320.0, 480.0,
                if case == "epoch" { 10 } else { 9 }), Err(VisiblePrefixRejection::Stale), "{case}");
            assert!(job.running(), "validation must not release the tail: {case}");
            assert_eq!(job.validate_visible_checkpoint(&doc, &engine, &snapshot, 320.0, 480.0, 9), Ok(()));
        }
        assert_eq!(engine.layout_call_count(), 0);
        release.release();
        joint_ready(&mut job, &doc, &mut engine, 320.0);
        job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
    }

    #[test]
    fn joint_visible_prefix_is_opt_in_and_container_settlement_stays_full_only() {
        for container in [false, true] {
            let mut doc = joint_prefix_fixture();
            if container {
                doc.stylesheet.parse_and_add_author(
                    "#prefix{container-type:inline-size}@container(min-width:100px){.tail{height:130px}}");
            }
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            engine.layout(&mut doc, 640.0);
            let prepared = complete_settled_async(&doc, 320.0);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while prepared.worker_running() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            let mut job = if container {
                prepared.begin_geometry_with_visible(&doc, &mut engine, 320.0, 480.0, 9, None)
            } else {
                prepared.begin_geometry(&doc, &mut engine, 320.0, 480.0, 9, None)
            }.unwrap();
            assert!(!job.produces_visible_checkpoints());
            assert!(job.poll_visible(&doc, &engine, 320.0, 480.0, 9).unwrap().is_none());
            joint_ready(&mut job, &doc, &mut engine, 320.0);
            job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
        }
    }

    #[test]
    fn joint_snapshot_keeps_runtime_history_and_target_identity() {
        let mut doc = settled_fixture("main{transition:width 1s}");
        doc.sync_transitions(std::time::Instant::now());
        assert!(!doc.prev_styles.is_empty());
        assert!(!doc.transition_style_refs.is_empty());
        let snapshot = joint_snapshot(&doc);
        assert_eq!(snapshot.prev_styles, doc.prev_styles);
        assert_eq!(snapshot.transition_style_refs.len(), doc.transition_style_refs.len());
        for (id, style) in &doc.transition_style_refs {
            assert!(Arc::ptr_eq(style, &snapshot.transition_style_refs[id]));
        }
        assert!(doc.clone_for_geometry().prev_styles.is_empty());
        assert!(doc.clone_for_geometry().transition_style_refs.is_empty());
    }

    #[test]
    fn atomic_joint_equal_transition_receipt_rechecks_pending_and_ready_history_and_source() {
        for phase in ["pending", "ready"] {
            for case in ["unchanged", "history", "source"] {
                let mut doc = settled_fixture(
                    "main{transition:width 1s;transform-origin:0px 0px;perspective-origin:0px 0px}");
                let owner = doc.get_element_by_id("owner").unwrap();
                doc.sync_transitions(std::time::Instant::now());
                assert!(doc.transition_states.is_empty());
                assert!(crate::types::animation_runtime::transition_target_matches_history(
                    doc.get_box_by_id(owner).unwrap(), &doc, &doc, owner));
                let historical_style = doc.transition_style_refs[&owner].clone();
                // New declaration and Arc, but identical canonical target values:
                // admission cannot succeed just through the retained-Arc shortcut.
                doc.stylesheet.parse_and_add_author("main{transition:width 2s}");
                let events = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                for event in ["transitionrun", "transitionstart", "transitionend", "transitioncancel"] {
                    let events = events.clone();
                    doc.add_event_listener(owner, event, Box::new(move |_, _| {
                        events.fetch_add(1, Ordering::Relaxed);
                    }), Default::default());
                }
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_w = 640.0;
                engine.viewport_h = 480.0;
                let mut job = joint_start(&doc, &mut engine, 640.0);
                let candidate = job.geometry.snapshot();
                let target = candidate.get_element_by_id("owner").unwrap();
                let target = candidate.get_box_by_id(target).unwrap();
                assert!(!Arc::ptr_eq(&historical_style, &target.style));
                assert_eq!(target.style.rare().transitions[0].duration_ms, 2000.0);
                assert!(crate::types::animation_runtime::transition_target_matches_history(
                    target, candidate, &doc, owner));
                let release = if phase == "pending" {
                    let release = job.geometry.hold_result();
                    assert!(matches!(job.poll(&doc, &mut engine, 640.0, 480.0, 9),
                        JointPreparationPoll::Pending));
                    Some(release)
                } else {
                    joint_ready(&mut job, &doc, &mut engine, 640.0);
                    None
                };
                let generation = doc.layout_generation;
                let style_dirty = doc.style_dirty;
                match case {
                    "history" => {
                        let old = doc.prev_styles.get_mut(&owner).unwrap()
                            .insert("width".into(), "17px".into());
                        assert!(old.is_some_and(|value| value != "17px"));
                        let candidate = job.geometry.snapshot();
                        let target = candidate.get_element_by_id("owner").unwrap();
                        assert!(!crate::types::animation_runtime::transition_target_matches_history(
                            candidate.get_box_by_id(target).unwrap(), candidate, &doc, owner));
                    }
                    "source" => doc.stylesheet.parse_and_add_author("main{width:177px}"),
                    _ => {}
                }
                assert_eq!(doc.layout_generation, generation, "no generation signal: {phase}/{case}");
                assert_eq!(doc.style_dirty, style_dirty, "no dirty signal: {phase}/{case}");
                if let Some(release) = release { release(&mut job.geometry); }
                if case != "source" {
                    joint_ready(&mut job, &doc, &mut engine, 640.0);
                } else {
                    assert!(matches!(job.poll(&doc, &mut engine, 640.0, 480.0, 9),
                        JointPreparationPoll::Stale));
                }
                let before = doc.root.clone();
                let owner_style = doc.get_box_by_id(owner).unwrap().style.clone();
                let history = doc.prev_styles.clone();
                let refs = doc.transition_style_refs.clone();
                let engine_before = [engine.viewport_w, engine.viewport_h, engine.root_font_px]
                    .map(f32::to_bits);
                let result = job.commit(&mut doc, &mut engine, 640.0, 480.0, 9);
                assert_eq!(result, match case {
                    "history" => Err(CascadeCommitError::Unsupported),
                    "source" => Err(CascadeCommitError::Stale),
                    _ => Ok(()),
                }, "{phase}/{case}");
                assert_eq!(events.load(Ordering::Relaxed), 0, "{phase}/{case}");
                assert!(doc.transition_states.is_empty());
                assert!(doc.animation_overrides.is_empty());
                assert_eq!(engine.layout_call_count(), 0, "no owner geometry");
                if case == "unchanged" {
                    assert_eq!(doc.layout_generation, generation.wrapping_add(1));
                    assert_eq!(doc.prev_styles, history);
                    let style = &doc.get_box_by_id(owner).unwrap().style;
                    assert_eq!(style.rare().transitions[0].duration_ms, 2000.0);
                    assert!(Arc::ptr_eq(&doc.transition_style_refs[&owner], style));
                } else {
                    compare_styles(&doc.root, &before);
                    compare_geometry(&doc.root, &before);
                    assert!(Arc::ptr_eq(&doc.get_box_by_id(owner).unwrap().style,
                        &owner_style));
                    assert_eq!(doc.layout_generation, generation);
                    assert_eq!(doc.prev_styles, history);
                    assert_eq!(doc.transition_style_refs.len(), refs.len());
                    for (id, style) in refs {
                        assert!(Arc::ptr_eq(&doc.transition_style_refs[&id], &style));
                    }
                    assert_eq!([engine.viewport_w, engine.viewport_h, engine.root_font_px]
                        .map(f32::to_bits), engine_before);
                }
            }
        }
    }

    #[test]
    fn atomic_joint_pending_and_ready_leave_live_styles_geometry_and_owner_bookkeeping_unchanged() {
        let mut doc = settled_fixture("@media(max-width:400px){main{width:190px;background:red}}");
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_w = 640.0;
        engine.viewport_h = 480.0;
        let before = doc.root.clone();
        let generation = doc.layout_generation;
        let owner_font = engine.root_font_px;
        let mut job = joint_start(&doc, &mut engine, 320.0);
        let release = job.geometry.hold_result();
        assert!(matches!(job.poll(&doc, &mut engine, 320.0, 480.0, 9), JointPreparationPoll::Pending));
        assert!(Arc::ptr_eq(&doc.root.style, &before.style));
        assert_eq!(doc.root.layout.content_rect, before.layout.content_rect);
        release(&mut job.geometry);
        joint_ready(&mut job, &doc, &mut engine, 320.0);
        compare_styles(&doc.root, &before);
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(doc.viewport_w, 640.0);
        assert_eq!(engine.viewport_w, 640.0);
        assert_eq!(engine.root_font_px, owner_font);
        assert_eq!(engine.layout_call_count(), 0);
        assert_eq!(job.geometry.geometry_passes(), 1);
        job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
        assert_eq!(doc.viewport_w, 320.0);
        assert_eq!(doc.layout_generation, generation.wrapping_add(1));
        assert_eq!(engine.layout_call_count(), 0);
    }

    #[test]
    fn atomic_joint_rejects_epoch_source_reparent_and_malformed_output_before_publication() {
        for case in ["epoch", "source", "reparent", "output", "output-source", "output-generation", "pending"] {
            let mut doc = settled_fixture("main::before{content:'Badge';display:block}");
            let mut engine = crate::layout::LayoutEngine::new();
            let mut job = joint_start(&doc, &mut engine, 320.0);
            if case != "pending" { joint_ready(&mut job, &doc, &mut engine, 320.0); }
            match case {
                "source" => doc.stylesheet.parse_and_add_author("main{height:79px}"),
                "reparent" => {
                    let owner = doc.get_element_by_id("owner").unwrap();
                    let stable = doc.get_element_by_id("stable").unwrap();
                    let a = doc.get_box_by_id_mut(owner).unwrap().children.pop().unwrap();
                    let b = doc.get_box_by_id_mut(stable).unwrap().children.pop().unwrap();
                    doc.get_box_by_id_mut(owner).unwrap().children.push(b);
                    doc.get_box_by_id_mut(stable).unwrap().children.push(a);
                }
                "output" => job.geometry.snapshot_mut().root.tag = "forged".into(),
                "output-source" => job.geometry.snapshot_mut().stylesheet.parse_and_add_author("main{height:99px}"),
                "output-generation" => job.geometry.snapshot_mut().layout_generation += 1,
                _ => {}
            }
            let before = doc.root.clone();
            let generation = doc.layout_generation;
            let viewport = doc.viewport_w;
            let result = job.commit(&mut doc, &mut engine, 320.0, 480.0,
                if case == "epoch" { 10 } else { 9 });
            assert!(result.is_err(), "{case}");
            compare_styles(&doc.root, &before);
            assert_eq!(doc.root.layout.content_rect, before.layout.content_rect, "{case}");
            assert_eq!(doc.layout_generation, generation, "{case}");
            assert_eq!(doc.viewport_w, viewport, "{case}");
        }
    }

    #[test]
    fn atomic_joint_late_raster_and_scroll_preserved_but_intrinsic_and_fonts_rejected() {
        for case in ["raster", "intrinsic", "font"] {
            let mut doc = settled_fixture("");
            let image = doc.get_element_by_id("photo").unwrap();
            let mut engine = crate::layout::LayoutEngine::new();
            let mut job = joint_start(&doc, &mut engine, 320.0);
            joint_ready(&mut job, &doc, &mut engine, 320.0);
            let pixels = Arc::new(vec![13, 17, 23, 255]);
            let node = doc.get_box_by_id_mut(image).unwrap();
            node.image_data = Some(pixels.clone());
            node.image_data_width = 1;
            node.image_data_height = 1;
            node.layout.scroll_left = 7.0;
            if case == "intrinsic" { node.image_width += 1; }
            let mut fonts = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            if case == "font" { engine.font_system = Some(&mut fonts.font_system); }
            let generation = doc.layout_generation;
            let result = job.commit(&mut doc, &mut engine, 320.0, 480.0, 9);
            if case == "raster" { result.unwrap(); }
            else {
                assert_eq!(result, Err(CascadeCommitError::Stale), "{case}");
                assert_eq!(doc.layout_generation, generation);
                assert_eq!(doc.viewport_w, 640.0);
            }
            let node = doc.get_box_by_id(image).unwrap();
            assert!(Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
            assert_eq!(node.image_data_width, 1);
            assert_eq!(node.layout.scroll_left, 7.0);
        }
    }

    #[test]
    fn atomic_joint_canonical_geometry_pixels_and_single_worker_pass_at_dpr_one_and_two() {
        for dpr in [1.0, 2.0] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut doc = initial_fixture("main::before{content:'Badge';display:block;background:green}main::after{content:'Tail';display:inline}@media(max-width:400px){main{width:240px}main::before{content:'Small'}main::after{content:none}}");
            doc.device_pixel_ratio = dpr;
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            engine.scale = dpr;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            let mut oracle = doc.clone();
            engine.reset_layout_call_count();
            let mut job = joint_start(&doc, &mut engine, 320.0);
            joint_ready(&mut job, &doc, &mut engine, 320.0);
            assert_eq!(job.geometry.geometry_passes(), 1);
            job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
            assert_eq!(engine.layout_call_count(), 0, "no owner geometry");
            let mut canonical = crate::layout::LayoutEngine::new();
            canonical.viewport_h = 480.0;
            canonical.scale = dpr;
            canonical.font_system = Some(&mut renderer.font_system);
            canonical.layout(&mut oracle, 320.0);
            compare_styles(&doc.root, &oracle.root);
            fn geometry(a: &WebCore, b: &WebCore) {
                assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
                assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
                assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
                for (a, b) in a.children.iter().zip(&b.children) { geometry(a, b); }
            }
            geometry(&doc.root, &oracle.root);
            let mut actual = tiny_skia::Pixmap::new((320.0 * dpr) as u32, (480.0 * dpr) as u32).unwrap();
            let mut expected = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut actual, dpr);
            renderer.invalidate_display_list();
            renderer.render(&mut oracle, &mut expected, dpr);
            assert_eq!(actual.data(), expected.data(), "DPR {dpr}");
        }
    }

    #[test]
    fn atomic_joint_cascade_worker_cleanup_fence_and_retirement_prevent_admission_or_commit() {
        let mut doc = settled_fixture("");
        let mut engine = crate::layout::LayoutEngine::new();
        let mut prepared = complete_settled_async(&doc, 320.0);
        prepared.worker = Some(Arc::new(AtomicBool::new(true)));
        let before = doc.root.clone();
        let viewport = engine.viewport_w.to_bits();
        assert!(prepared.begin_geometry(&doc, &mut engine, 320.0, 480.0, 9, None).is_err());
        assert_eq!(engine.viewport_w.to_bits(), viewport);
        compare_styles(&doc.root, &before);
        let mut job = joint_start(&doc, &mut engine, 320.0);
        joint_ready(&mut job, &doc, &mut engine, 320.0);
        job.retire();
        assert!(job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).is_err());
        compare_styles(&doc.root, &before);
        assert_eq!(doc.viewport_w, 640.0);
    }

    #[test]
    fn atomic_joint_initial_entry_keeps_authored_payload_and_publishes_only_after_geometry() {
        let mut doc = initial_fixture("main::before{content:'Initial';display:block}");
        let photo = doc.get_element_by_id("photo").unwrap();
        let pixels = Arc::new(vec![17, 19, 23, 255]);
        doc.get_box_by_id_mut(photo).unwrap().image_data = Some(pixels.clone());
        let mut engine = crate::layout::LayoutEngine::new();
        let prepared = complete_async(&doc);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while prepared.worker_running() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let original = doc.root.clone();
        let mut job = prepared.begin_geometry(&doc, &mut engine, 640.0, 480.0, 0, None).unwrap();
        loop {
            match job.poll(&doc, &mut engine, 640.0, 480.0, 0) {
                JointPreparationPoll::Pending => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                JointPreparationPoll::Ready => break,
                _ => panic!("initial joint entry rejected"),
            }
        }
        compare_styles(&doc.root, &original);
        job.commit(&mut doc, &mut engine, 640.0, 480.0, 0).unwrap();
        assert!(Arc::ptr_eq(doc.get_box_by_id(photo).unwrap().image_data.as_ref().unwrap(), &pixels));
        assert_eq!(engine.layout_call_count(), 0);
        assert_eq!(doc.layout_generation, 1);
    }

    #[test]
    fn atomic_joint_resource_handoff_rebases_intrinsic_changes_before_geometry_capture() {
        let mut doc = settled_fixture("main::before{content:url('badge.png');display:block}");
        let prepared = complete_settled_async(&doc, 320.0);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while prepared.worker_running() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let owner = doc.get_element_by_id("owner").unwrap();
        let pseudo = settled_generated_id(&doc, owner, "::before");
        let generated = settled_generated_image_id(&doc, pseudo);
        let photo = doc.get_element_by_id("photo").unwrap();
        for id in [photo, generated] {
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.image_width = 31;
            node.image_height = 17;
            node.image_data = Some(Arc::new(vec![127; 31 * 17 * 4]));
        }
        let mut engine = crate::layout::LayoutEngine::new();
        let mut job = prepared.begin_geometry(&doc, &mut engine, 320.0, 480.0, 9, None).unwrap();
        for id in [photo, generated] {
            assert_eq!(job.geometry.snapshot().get_box_by_id(id).unwrap().image_width, 31);
        }
        joint_ready(&mut job, &doc, &mut engine, 320.0);
        job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
        for id in [photo, generated] {
            let node = doc.get_box_by_id(id).unwrap();
            assert_eq!((node.image_width, node.image_height), (31, 17));
            assert!(node.image_data.is_some());
        }
    }

    #[test]
    fn atomic_joint_publication_has_zero_snapshot_copies_and_linear_cursor_work() {
        for count in [16, 64, 256] {
            let mut source = String::from("<style>body{margin:0}main{width:90%}.row::before{content:'Badge';display:block}.row::after{content:'Tail'}@media(max-width:400px){.row::after{content:none}}</style><main>");
            for _ in 0..count { source.push_str("<div class=row>Plain <span>nested text</span><input value=payload></div>"); }
            source.push_str("</main>");
            let mut doc = crate::html::parse_html_with_hooks_defer_cascade(&source,
                "https://example.test/", |_, _| {});
            doc.viewport_w = 640.0;
            doc.viewport_h = 480.0;
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            engine.layout(&mut doc, 640.0);
            engine.reset_layout_call_count();
            let mut job = joint_start(&doc, &mut engine, 320.0);
            joint_ready(&mut job, &doc, &mut engine, 320.0);
            let mut live_nodes = 0;
            let mut private_nodes = 0;
            walk(&doc.root, |_| live_nodes += 1);
            walk(&job.geometry.snapshot().root, |_| private_nodes += 1);
            JOINT_TREE_COPIES.with(|copies| copies.set(0));
            JOINT_PUBLICATION_NODES.with(|visits| visits.set(0));
            crate::layout::preparation::authored_cursor_node_steps(true);
            job.commit(&mut doc, &mut engine, 320.0, 480.0, 9).unwrap();
            assert_eq!(JOINT_TREE_COPIES.with(|copies| copies.get()), 0, "count {count}");
            let visits = JOINT_PUBLICATION_NODES.with(|visits| visits.get());
            assert!(visits > count && visits <= 2 * private_nodes, "count {count}: owned/mapped visits {visits}");
            let cursor_steps = crate::layout::preparation::authored_cursor_node_steps(false);
            assert!(cursor_steps > count && cursor_steps <= 8 * (live_nodes + private_nodes),
                "count {count}: cursor steps {cursor_steps}, nodes {live_nodes}+{private_nodes}");
            assert_eq!(engine.layout_call_count(), 0);
        }
    }

    #[test]
    fn atomic_joint_borrowed_output_matches_normalized_oracle_and_rejects_wrapper_payload() {
        let doc = settled_fixture("main::before{content:'Head' url('badge.png') 'Tail';display:flex}");
        let mut engine = crate::layout::LayoutEngine::new();
        let mut job = joint_start(&doc, &mut engine, 320.0);
        joint_ready(&mut job, &doc, &mut engine, 320.0);
        let mut normalized = job.geometry.snapshot().clone_for_geometry();
        crate::layout::block::unwrap_all_anonymous_blocks(&mut normalized.root);
        assert_eq!(job.inputs.accepts_output_mode::<LogicalChildren>(job.geometry.snapshot()),
            job.inputs.accepts_output(&normalized));
        assert!(job.inputs.accepts_output(&normalized));
        fn corrupt(node: &mut WebCore) -> bool {
            if crate::layout::preparation::anonymous(node) {
                node.text = "not a transparent formatting wrapper".into();
                true
            } else { node.children.iter_mut().any(corrupt) }
        }
        assert!(corrupt(&mut job.geometry.snapshot_mut().root), "fixture must contain an anonymous wrapper");
        let mut live = doc;
        let before = live.root.clone();
        assert_eq!(job.commit(&mut live, &mut engine, 320.0, 480.0, 9), Err(CascadeCommitError::Unsupported));
        compare_styles(&live.root, &before);
    }

    fn settled_generated_image_id(doc: &Document, pseudo: u32) -> u32 {
        let pseudo = doc.get_box_by_id(pseudo).unwrap();
        let mut cursor = crate::layout::preparation::AuthoredCursor::<false>::new(pseudo);
        let mut images = Vec::new();
        while let Some((node, depth)) = cursor.next().unwrap() {
            if depth == 0 && node.tag == "img" { images.push(node.node_id); }
        }
        assert_eq!(images.len(), 1, "single-image fixture {}", pseudo.node_id);
        images[0]
    }

    #[test]
    fn settled_cascade_shared_authored_cursor_keeps_order_depth_and_default_policy() {
        use crate::layout::preparation::AuthoredCursor;
        let mut root = WebCore::new("main");
        let mut outer = WebCore::new("anonymous-block");
        outer.node_id = 0;
        let mut owner = WebCore::new("div");
        let mut pseudo = WebCore::new("::before");
        let text = WebCore::new("#text");
        let pseudo_text = WebCore::new("#text");
        let ids = [owner.node_id, pseudo.node_id, pseudo_text.node_id, text.node_id];
        pseudo.children.push(pseudo_text);
        owner.children.extend([pseudo, text]);
        outer.children.push(owner);
        root.children.push(outer);
        let mut ordinary = AuthoredCursor::<false>::new(&root);
        let mut actual = Vec::new();
        while let Some((node, depth)) = ordinary.next().unwrap() { actual.push((node.node_id, depth)); }
        assert_eq!(actual, [(ids[0], 0), (ids[1], 1), (ids[2], 2), (ids[3], 1)]);
        let mut settled = AuthoredCursor::<true>::new(&root);
        let mut actual = Vec::new();
        while let Some((node, depth)) = settled.next().unwrap() { actual.push((node.node_id, depth)); }
        assert_eq!(actual, [(ids[0], 0), (ids[3], 1)]);
        let ledger = settled_authored_inputs(&root).unwrap();
        assert_eq!(ledger, [(0, 1), (2, 1), (5, 0)]);
    }

    #[test]
    fn settled_cascade_cursor_matches_full_cascade_without_whole_pass_fallback() {
        for css in [
            "main::before{content:'Before';display:block}main::after{content:'After';display:inline-block}",
            "main::before{content:'Before';display:flex}main::after{content:counter(item);display:grid}",
            "main::before{content:url(badge.svg)}li{list-style-position:inside}li::marker{content:url(marker.svg)}",
            "main::before{content:'Prefix' url(first.svg) 'Suffix' url(second.svg);display:flex}",
            "main::before{content:url(first.svg) 'Suffix' url(second.svg);display:flex}",
        ] {
            let mut actual = settled_fixture(css);
            let mut wrappers = 0;
            walk(&actual.root, |node| { wrappers += usize::from(crate::layout::preparation::anonymous(node)); });
            assert!(wrappers > 0, "settled fixture must exercise existing wrappers: {css}");
            let mut oracle = actual.clone();
            let mut snapshot = prepare_snapshot(&actual, 400.0, 480.0);
            install_snapshot_sources(&mut snapshot, &actual.stylesheet, false);
            let mut cursor = CascadeCursor::new(snapshot);
            assert!(!cursor.uses_whole_pass_fallback(), "{css}");
            while !cursor.is_complete() {
                assert!(!cursor.step(1, Duration::ZERO).used_whole_pass_fallback);
            }
            let cursor_result = cursor.into_document().unwrap();
            let prepared = complete_settled_async(&actual, 400.0);
            compare_styles(&prepared.snapshot.root, &cursor_result.root);
            prepared.commit(&mut actual, 400.0, 480.0, 9).unwrap();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut oracle.root);
            let sheet = oracle.stylesheet.clone();
            crate::css::apply_cascade_vp(&mut oracle.root, &sheet, None, 16.0, 400.0, 480.0, 0, false);
            compare_styles(&actual.root, &oracle.root);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut reference = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            reference.viewport_h = 480.0;
            engine.layout_after_full_cascade(&mut actual, 400.0);
            oracle.viewport_w = 400.0;
            reference.layout_after_full_cascade(&mut oracle, 400.0);
            compare_geometry(&actual.root, &oracle.root);
        }
    }

    #[test]
    fn settled_cascade_preserves_live_authored_and_late_generated_payloads() {
        let mut doc = settled_fixture("main::before{content:url(badge.svg)}main::after{content:'After';display:block}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let photo = doc.get_element_by_id("photo").unwrap();
        let link = doc.get_element_by_id("link").unwrap();
        let control = doc.create_element("input");
        doc.append_child(owner, control);
        let node = doc.get_box_by_id_mut(control).unwrap();
        node.checkedness = true;
        node.value_state = Some("Live value".into());
        let arena_address = doc.arena.get(crate::dom::arena::NodeId(link)) as *const _ as usize;
        let arena_children = doc.child_nodes(owner);
        let prepared = complete_settled_async(&doc, 400.0);
        let pixels = Arc::new(vec![1, 2, 3, 255]);
        let generated_id = settled_generated_id(&doc, owner, "::before");
        let image_id = settled_generated_image_id(&doc, generated_id);
        let image = doc.get_box_by_id_mut(image_id).unwrap();
        image.image_data = Some(pixels.clone());
        image.image_width = 31;
        image.image_height = 17;
        image.resolved_src = "https://example.test/badge.svg".into();
        image.layout.scroll_top = 7.0;
        let photo = doc.get_box_by_id_mut(photo).unwrap();
        photo.image_data = Some(pixels.clone());
        photo.component_width = 79.0;
        doc.on_title_change = Some(Box::new(|_| {}));
        prepared.commit(&mut doc, 400.0, 480.0, 9).unwrap();
        assert_eq!(doc.arena.get(crate::dom::arena::NodeId(link)) as *const _ as usize, arena_address);
        assert_eq!(doc.child_nodes(owner), arena_children);
        assert!(doc.on_title_change.is_some());
        let node = doc.get_box_by_id(control).unwrap();
        assert!(node.checkedness);
        assert_eq!(node.value_state.as_deref(), Some("Live value"));
        let image = doc.get_box_by_id(image_id).unwrap();
        assert!(Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
        assert_eq!((image.image_width, image.image_height), (31, 17));
        assert_eq!(image.resolved_src, "https://example.test/badge.svg");
        assert_eq!(image.layout.scroll_top, 7.0);
        assert_eq!(doc.get_box_by_id(generated_id).unwrap().tag, "::before");
        let photo = doc.get_box_by_id(doc.get_element_by_id("photo").unwrap()).unwrap();
        assert!(Arc::ptr_eq(photo.image_data.as_ref().unwrap(), &pixels));
        assert_eq!(photo.component_width, 79.0);
    }

    #[test]
    fn settled_cascade_pseudo_removal_role_and_source_changes_do_not_transfer_images() {
        for css in [
            "main::before{content:none}main::after{content:url(badge.svg)}",
            "main::before{content:url(other.svg)}",
            "main::before{content:none}",
        ] {
            let mut doc = settled_fixture("main::before{content:url(badge.svg)}");
            let owner = doc.get_element_by_id("owner").unwrap();
            let pseudo = settled_generated_id(&doc, owner, "::before");
            let old_image = settled_generated_image_id(&doc, pseudo);
            doc.get_box_by_id_mut(old_image).unwrap().image_data = Some(Arc::new(vec![1, 2, 3, 255]));
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            let prepared = complete_settled_async(&doc, 400.0);
            prepared.commit(&mut doc, 400.0, 480.0, 9).unwrap();
            assert!(doc.get_box_by_id(old_image).is_none(), "{css}");
            for pseudo in doc.get_box_by_id(owner).unwrap().children.iter().filter(|node| is_generated_root(node)) {
                for child in &pseudo.children {
                    if child.tag == "img" { assert!(child.image_data.is_none(), "{css}"); }
                }
            }
            if css.ends_with("content:none}") {
                assert!(!doc.get_box_by_id(owner).unwrap().children.iter().any(is_generated_root));
            }
        }
    }

    #[test]
    fn settled_cascade_reparent_and_malformed_output_reject_atomically() {
        let original = settled_fixture("main::before{content:url(badge.svg)}");
        let mut doc = original.clone();
        let prepared = complete_settled_async(&doc, 400.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let stable = doc.get_element_by_id("stable").unwrap();
        let moved = doc.get_box_by_id_mut(owner).unwrap().children.pop().unwrap();
        let other = doc.get_box_by_id_mut(stable).unwrap().children.pop().unwrap();
        doc.get_box_by_id_mut(owner).unwrap().children.push(other);
        doc.get_box_by_id_mut(stable).unwrap().children.push(moved);
        let before = doc.root.clone();
        assert_eq!(prepared.commit(&mut doc, 400.0, 480.0, 9), Err(CascadeCommitError::Stale));
        compare_styles(&doc.root, &before);
        for mutation in ["source", "role", "duplicate", "text"] {
            let mut doc = original.clone();
            let mut prepared = complete_settled_async(&doc, 400.0);
            let owner = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#owner").unwrap();
            let index = owner.children.iter().position(is_generated_root).unwrap();
            match mutation {
                "source" => { owner.children[index].children[0].attributes.insert("src", "wrong.svg"); }
                "role" => owner.children[index].tag = "::after".into(),
                "duplicate" => { let duplicate = owner.children[index].clone(); owner.children.insert(index, duplicate); }
                "text" => owner.children[index].children[0].text = "forged image text".into(),
                _ => unreachable!(),
            }
            let before = doc.root.clone();
            assert_eq!(prepared.commit(&mut doc, 400.0, 480.0, 9), Err(CascadeCommitError::Unsupported), "{mutation}");
            compare_styles(&doc.root, &before);
        }
    }

    #[test]
    fn settled_cascade_keeps_initial_runtime_shadow_and_projection_exclusions() {
        let doc = settled_fixture("main::before{content:'Badge';display:block}");
        assert!(CascadePreparation::start(&doc, 400.0, 480.0, 9, None).is_none());
        for mutation in ["shadow", "projected", "animation", "unknown-pseudo", "named-wrapper"] {
            let mut changed = doc.clone();
            let owner = changed.get_element_by_id("owner").unwrap();
            match mutation {
                "shadow" => { changed.get_box_by_id_mut(owner).unwrap().attach_shadow(crate::types::ShadowMode::Open, "<span>Shadow</span>"); }
                "projected" => { changed.get_box_by_id_mut(owner).unwrap().data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); }
                "animation" => { changed.animation_overrides.insert(owner, vec![("opacity".into(), "0.5".into())]); }
                "unknown-pseudo" => changed.get_box_by_id_mut(owner).unwrap().children[0].tag = "::unknown".into(),
                "named-wrapper" => { let node = changed.get_box_by_id_mut(owner).unwrap(); node.tag = "anonymous-block".into(); }
                _ => unreachable!(),
            }
            assert!(CascadePreparation::start_settled(&changed, 400.0, 480.0, 9, None).is_none(), "{mutation}");
        }
    }

    fn compare_geometry(a: &WebCore, b: &WebCore) {
        compare_styles(a, b);
        assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
        assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
        assert_eq!(a.cascade_dirty, b.cascade_dirty, "{}", a.tag);
        assert_eq!(a.has_dirty_descendant, b.has_dirty_descendant, "{}", a.tag);
        for (a, b) in a.children.iter().zip(&b.children) {
            compare_geometry(a, b);
        }
    }

    #[test]
    fn generated_splice_async_matches_full_styles_geometry_and_second_hover() {
        for css in [
            "main{display:flex}main::before{content:var(--badge)}main::after{content:'';display:inline-block}",
            "main::before{content:var(--badge);display:flex;counter-increment:item}main::after{content:counter(item);display:grid}",
            "main::before{content:'';position:absolute;width:12px;height:8px;background:red}main::after{content:'Float';float:left}",
            "main::before{content:url(badge.svg)}li{list-style-position:inside}li::marker{content:'Mark'}",
            "li{list-style-position:inside}li::marker{content:url(marker.svg)}main::after{content:close-quote;display:block}",
        ] {
            let css = format!("{css}#link:hover{{color:red}}#stable:hover{{color:blue}}");
            let mut actual = initial_fixture(&css);
            let mut expected = initial_fixture(&css);
            let prepared = complete_async(&actual);
            assert!(prepared.inputs.accepts_output(&prepared.snapshot));
            prepared.commit(&mut actual, 640.0, 480.0, 0).unwrap();
            let mut engine = crate::layout::LayoutEngine::new();
            let mut oracle = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            oracle.viewport_h = 480.0;
            engine.layout_after_full_cascade(&mut actual, 640.0);
            oracle.layout(&mut expected, 640.0);
            compare_geometry(&actual.root, &expected.root);
            assert_eq!(actual.hover_sensitive_nodes, expected.hover_sensitive_nodes);
            for selector in ["#link", "#stable"] {
                for doc in [&mut actual, &mut expected] {
                    doc.hovered_box = crate::dom::query_selector(&doc.root, selector).unwrap().node_id;
                    doc.hover_changed = true;
                }
                engine.layout(&mut actual, 640.0);
                oracle.layout(&mut expected, 640.0);
                compare_geometry(&actual.root, &expected.root);
                assert_eq!(actual.prev_hovered_box, expected.prev_hovered_box);
            }
        }
    }

    #[test]
    fn generated_splice_preserves_live_arena_resources_callbacks_and_unchanged_vectors() {
        let mut doc = initial_fixture("main::before{content:'Badge';display:block}main::after{content:url(badge.svg)}");
        let owner = doc.get_element_by_id("owner").unwrap();
        let link = doc.get_element_by_id("link").unwrap();
        let photo = doc.get_element_by_id("photo").unwrap();
        let stable = doc.get_element_by_id("stable").unwrap();
        let arena_len = doc.arena.len();
        let next_id = doc.next_node_id;
        let arena_address = doc.arena.get(crate::dom::arena::NodeId(link)) as *const _ as usize;
        let arena_children = doc.child_nodes(owner);
        let root_children = doc.root.children.as_ptr();
        let stable_children = doc.get_box_by_id(stable).unwrap().children.as_ptr();
        let prepared = complete_async(&doc);
        let generated_ids: Vec<_> = {
            let mut ids = Vec::new();
            walk(&prepared.snapshot.root, |node| {
                if crate::dom::arena::is_shadow_node_id(node.node_id) { ids.push(node.node_id); }
            });
            ids
        };
        assert!(!generated_ids.is_empty());
        let pixels = Arc::new(vec![1, 2, 3, 255]);
        let node = doc.get_box_by_id_mut(photo).unwrap();
        node.image_data = Some(pixels.clone());
        node.image_width = 123;
        node.resolved_src = "https://example.test/live.png".into();
        node.layout.scroll_top = 17.0;
        node.component_width = 77.0;
        doc.title = "Live title".into();
        doc.on_title_change = Some(Box::new(|_| {}));
        prepared.commit(&mut doc, 640.0, 480.0, 0).unwrap();
        assert_eq!(doc.arena.len(), arena_len);
        assert_eq!(doc.next_node_id, next_id);
        assert_eq!(doc.arena.get(crate::dom::arena::NodeId(link)) as *const _ as usize, arena_address);
        assert_eq!(doc.child_nodes(owner), arena_children);
        assert_eq!(doc.root.children.as_ptr(), root_children);
        assert_eq!(doc.get_box_by_id(stable).unwrap().children.as_ptr(), stable_children);
        let node = doc.get_box_by_id(photo).unwrap();
        assert!(Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
        assert_eq!(node.image_width, 123);
        assert_eq!(node.resolved_src, "https://example.test/live.png");
        assert_eq!(node.layout.scroll_top, 17.0);
        assert_eq!(node.component_width, 77.0);
        assert_eq!(doc.title, "Live title");
        assert!(doc.on_title_change.is_some());
        for id in generated_ids {
            assert!(doc.node_index.contains_key(&id));
            assert!(doc.get_box_by_id(id).is_some());
            assert!(!doc.arena.is_alive(crate::dom::arena::NodeId(id)));
        }
    }

    #[test]
    fn generated_splice_authenticates_ordinary_image_child_ids() {
        let mut doc = initial_fixture("main::before{content:url(before.svg)}main::after{content:url(after.svg)}");
        let prepared = complete(&doc);
        assert!(prepared.inputs.accepts_output(&prepared.snapshot));
        let owner = crate::dom::query_selector(&prepared.snapshot.root, "#owner").unwrap();
        let mut images = Vec::new();
        for pseudo in owner.children.iter().filter(|node| is_generated_root(node)) {
            assert!(crate::dom::arena::is_shadow_node_id(pseudo.node_id));
            let image = &pseudo.children[0];
            assert_eq!(image.tag, "img");
            assert!(!crate::dom::arena::is_shadow_node_id(image.node_id));
            assert!(!prepared.inputs.nodes.iter().any(|node| node.id == image.node_id));
            images.push(image.node_id);
        }
        assert_eq!(images.len(), 2);
        assert_ne!(images[0], images[1]);
        prepared.commit(&mut doc, 640.0, 480.0, 0).unwrap();
        for id in images {
            assert_eq!(doc.get_box_by_id(id).unwrap().tag, "img");
            assert!(doc.node_index.contains_key(&id));
            assert!(!doc.arena.is_alive(crate::dom::arena::NodeId(id)));
        }
    }

    #[test]
    fn generated_splice_rejects_malformed_duplicate_and_authored_subtrees_atomically() {
        for mutation in ["duplicate-id", "duplicate-child-id", "zero-id", "low-id", "authored-id", "authored-child", "bad-child",
            "image-zero-id", "image-reserved-id", "image-authored-id", "image-duplicate-id",
            "unknown-pseudo", "misplaced-before", "duplicate-before", "authored-order", "reparent"]
        {
            let mut doc = initial_fixture("main::before{content:'Badge';display:flex}main::after{content:url(badge.svg)}");
            let mut prepared = complete(&doc);
            assert!(prepared.inputs.accepts_output(&prepared.snapshot));
            let link_id = doc.get_element_by_id("link").unwrap();
            if mutation == "reparent" {
                let link = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#link").unwrap();
                let position = link.children.iter().position(|child| child.tag == "span").unwrap();
                let source = link.children[position].clone();
                let replacement = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#stable")
                    .unwrap().children[0].clone();
                crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#link")
                    .unwrap().children[position] = replacement;
                crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#stable")
                    .unwrap().children[0] = source;
            } else {
                let owner = crate::dom::query_selector_mut(&mut prepared.snapshot.root, "#owner").unwrap();
                let before = owner.children.iter().position(|child| child.tag == "::before").unwrap();
                let after = owner.children.iter().position(|child| child.tag == "::after").unwrap();
                let authored = owner.children.iter().position(|child| child.node_id == link_id).unwrap();
                match mutation {
                    "duplicate-id" => owner.children[before].node_id = owner.children[after].node_id,
                    "duplicate-child-id" => owner.children[before].children[0].node_id = owner.children[after].node_id,
                    "zero-id" => owner.children[before].node_id = 0,
                    "low-id" => owner.children[before].node_id = 123456,
                    "image-zero-id" => owner.children[after].children[0].node_id = 0,
                    "image-reserved-id" => owner.children[after].children[0].node_id = crate::dom::events::DOCUMENT_TARGET,
                    "image-authored-id" => owner.children[after].children[0].node_id = link_id,
                    "image-duplicate-id" => owner.children[after].children[0].node_id = owner.children[before].node_id,
                    "authored-id" => owner.children[before].node_id = link_id,
                    "authored-child" => owner.children[before].children = vec![owner.children[authored].clone()],
                    "bad-child" => owner.children[before].children[0].tag = "div".into(),
                    "unknown-pseudo" => owner.children[before].tag = "::unknown".into(),
                    "misplaced-before" => owner.children.swap(before, authored),
                    "duplicate-before" => {
                        let mut duplicate = owner.children[before].clone();
                        duplicate.node_id = crate::dom::arena::next_shadow_node_id();
                        owner.children.insert(0, duplicate);
                    }
                    "authored-order" => owner.children.swap(authored, authored + 1),
                    _ => unreachable!(),
                }
            }
            let style = doc.root.style.clone();
            let owner = doc.get_element_by_id("owner").unwrap();
            let children: Vec<_> = doc.get_box_by_id(owner).unwrap().children.iter().map(|child| child.node_id).collect();
            let index = doc.node_index.clone();
            let arena_len = doc.arena.len();
            assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 0),
                Err(CascadeCommitError::Unsupported), "{mutation}");
            assert!(Arc::ptr_eq(&doc.root.style, &style), "{mutation}");
            assert_eq!(doc.get_box_by_id(owner).unwrap().children.iter().map(|child| child.node_id).collect::<Vec<_>>(), children);
            assert_eq!(doc.node_index, index);
            assert_eq!(doc.arena.len(), arena_len);
        }
    }

    #[test]
    fn generated_splice_revalidates_live_style_before_any_publication() {
        let mut doc = initial_fixture("main::before{content:'Badge';display:block}");
        let prepared = complete_async(&doc);
        let owner = doc.get_element_by_id("owner").unwrap();
        let node = doc.get_box_by_id_mut(owner).unwrap();
        Arc::make_mut(&mut node.style).text.color = crate::types::Color::rgb(1, 2, 3);
        let changed = node.style.clone();
        let children = node.children.len();
        let root_style = doc.root.style.clone();
        assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 0), Err(CascadeCommitError::Stale));
        assert!(Arc::ptr_eq(&doc.root.style, &root_style));
        assert!(Arc::ptr_eq(&doc.get_box_by_id(owner).unwrap().style, &changed));
        assert_eq!(doc.get_box_by_id(owner).unwrap().children.len(), children);
    }

    #[test]
    fn handoff_matches_canonical_and_preserves_live_payload_and_addresses() {
        let mut doc = fixture();
        let prepared = complete(&doc);
        let mut oracle = prepare_snapshot(&doc, 640.0, 480.0);
        rebuild_snapshot_sources(&mut oracle, &doc.stylesheet);
        oracle.stylesheet.rebuild_index();
        let hover = super::super::build_hover_chain(&oracle.root, oracle.hovered_box);
        let target = oracle.fragment_target_id();
        super::super::apply_cascade_vp_hover_target_url_with_active(
            &mut oracle.root,
            &oracle.stylesheet,
            None,
            ComputedStyle::INITIAL_FONT_SIZE_PX,
            640.0,
            480.0,
            oracle.focused_box,
            oracle.keyboard_focus,
            &hover,
            target,
            &oracle.base_url,
            oracle.active_box,
        );
        let address = &doc.root.children[0] as *const WebCore as usize;
        doc.root.image_width = 123;
        doc.root.layout.scroll_top = 17.0;
        doc.title = "Live title".into();
        doc.on_title_change = Some(Box::new(|_| {}));
        prepared.commit(&mut doc, 640.0, 480.0, 0).unwrap();
        compare_styles(&doc.root, &oracle.root);
        assert_eq!(&doc.root.children[0] as *const WebCore as usize, address);
        assert_eq!(doc.root.image_width, 123);
        assert_eq!(doc.root.layout.scroll_top, 17.0);
        assert_eq!(doc.title, "Live title");
        assert!(doc.on_title_change.is_some());
        assert_eq!(doc.layout_generation, 0);
    }

    #[test]
    fn source_validation_detects_same_count_edits_while_already_dirty() {
        let doc = fixture();
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.style_dirty = true;
        changed.stylesheet.rules[0]
            .declarations
            .insert("font-size".into(), "75%".into());
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.stylesheet.rules[0]
            .important_declarations
            .insert("color".into(), "blue".into());
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        crate::dom::query_selector_mut(&mut changed.root, "main")
            .unwrap()
            .children
            .swap(0, 1);
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.focused_box = 123;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.device_pixel_ratio = 2.0;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        assert!(!inputs.matches(&doc, 641.0, 480.0, 0));
        assert!(!inputs.matches(&doc, 640.0, 480.0, 1));
    }

    #[test]
    fn compiled_metadata_is_not_source_and_public_same_count_edits_are_reindexed() {
        let mut doc = fixture();
        doc.stylesheet.rebuild_index();
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        doc.stylesheet.rules[0].compiled_decls.clear();
        doc.stylesheet.rules[0].compiled_important.clear();
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        let html_rule = doc
            .stylesheet
            .rules
            .iter_mut()
            .find(|rule| {
                rule.original_selector == "html"
                    && rule
                        .declarations
                        .get("font-size")
                        .is_some_and(|value| value == "62.5%")
            })
            .unwrap();
        html_rule
            .declarations
            .insert("font-size".into(), "20px".into());
        let prepared = complete(&doc);
        assert_eq!(
            prepared.snapshot.root.style.font.font_size,
            crate::types::CssLength::Px(20.0)
        );
    }

    #[test]
    fn validation_observes_control_media_navigation_and_style_inputs() {
        let doc = fixture();
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        let mut changed = doc.clone();
        crate::dom::query_selector_mut(&mut changed.root, "input")
            .unwrap()
            .checkedness = true;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        crate::dom::query_selector_mut(&mut changed.root, "input")
            .unwrap()
            .value_state = Some("new value".into());
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.root.media_paused = !changed.root.media_paused;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.navigation_url = Some("https://example.test/other#target".into());
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        Arc::make_mut(&mut changed.root.style).font.font_weight = crate::types::FontWeight::Bold;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
    }

    #[test]
    fn generated_content_image_provenance_is_cloned_and_validated() {
        let mut doc = fixture();
        let node = crate::dom::query_selector_mut(&mut doc.root, "input").unwrap();
        node.tag = "img".into();
        node.generated_content_image = true;
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        let snapshot = prepare_snapshot(&doc, 640.0, 480.0);
        assert!(crate::dom::query_selector(&snapshot.root, "img").unwrap().generated_content_image);
        assert!(inputs.accepts_output(&snapshot));
        let mut changed = doc.clone_for_geometry();
        crate::dom::query_selector_mut(&mut changed.root, "img").unwrap().generated_content_image = false;
        assert!(!inputs.accepts_output(&changed));
        let mut changed = doc.clone();
        crate::dom::query_selector_mut(&mut changed.root, "img").unwrap().generated_content_image = false;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
    }

    #[test]
    fn counter_symbol_image_semantics_are_cloned_and_validated() {
        let mut doc = fixture();
        let node = crate::dom::query_selector_mut(&mut doc.root, "input").unwrap();
        node.tag = "img".into();
        node.counter_symbol_image = true;
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        let snapshot = prepare_snapshot(&doc, 640.0, 480.0);
        assert!(crate::dom::query_selector(&snapshot.root, "img").unwrap().counter_symbol_image);
        assert!(inputs.matches(&doc, 640.0, 480.0, 0));
        assert!(inputs.accepts_output(&snapshot));

        let mut changed = doc.clone_for_geometry();
        crate::dom::query_selector_mut(&mut changed.root, "img").unwrap().counter_symbol_image = false;
        assert!(!inputs.accepts_output(&changed), "authored output cannot change image sizing semantics");
        // Use a full source-preserving clone for live-input validation.
        let mut changed = doc.clone();
        crate::dom::query_selector_mut(&mut changed.root, "img").unwrap().counter_symbol_image = false;
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0), "same identity/style is not sufficient");
    }

    #[test]
    fn validation_observes_definitions_selectors_and_source_order() {
        let doc = fixture();
        let inputs = CascadeInputs::capture(&doc, 640.0, 480.0, 0);
        for css in [
            "@font-face{font-family:Audit;src:url(audit.woff2)}",
            "@keyframes audit{from{opacity:0}to{opacity:1}}",
            "@counter-style audit{system:cyclic;symbols:'a';suffix:'.'}",
            "@property --audit{syntax:'*';inherits:false;initial-value:solid}",
            "@layer audit;",
        ] {
            let mut changed = doc.clone();
            changed.stylesheet.parse_and_add_author(css);
            assert!(!inputs.matches(&changed, 640.0, 480.0, 0), "{css}");
        }
        let mut changed = doc.clone();
        changed.stylesheet.rules[0]
            .original_selector
            .push_str(".changed");
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.stylesheet.rules.reverse();
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
        let mut changed = doc.clone();
        changed.stylesheet.rules[0].media_condition = super::super::MediaConditions::with_query(
            &super::super::MediaConditions::default(),
            "(max-width:200px)",
        );
        assert!(!inputs.matches(&changed, 640.0, 480.0, 0));
    }

    #[test]
    fn generated_topology_is_rejected_atomically_and_commit_revalidates() {
        let mut doc =
            crate::parse_html("<style>main::before{content:'Badge'}</style><main>Text</main>");
        doc.viewport_w = 640.0;
        doc.viewport_h = 480.0;
        let prepared = complete(&doc);
        assert!(prepared.inputs.accepts_output(prepared.snapshot()));
        assert_eq!(
            crate::dom::query_selector(&prepared.snapshot().root, "main")
                .unwrap()
                .style
                .before_content,
            "Badge"
        );
        assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 0), Ok(()));

        let mut doc = fixture();
        let mut prepared = complete(&doc);
        assert!(prepared.inputs.accepts_output(prepared.snapshot()));
        // parse_html already cascades; inject an output-only topology change
        // rather than capturing a pseudo that already exists in the input.
        let mut pseudo = WebCore::new("::before");
        pseudo.node_id = crate::dom::arena::next_shadow_node_id();
        pseudo.text = "Badge".into();
        crate::dom::query_selector_mut(&mut prepared.snapshot.root, "main")
            .unwrap()
            .children
            .insert(0, pseudo);
        assert!(!prepared.inputs.accepts_output(prepared.snapshot()));
        let original = doc.root.style.clone();
        assert_eq!(
            prepared.commit(&mut doc, 640.0, 480.0, 0),
            Err(CascadeCommitError::Unsupported)
        );
        assert!(Arc::ptr_eq(&original, &doc.root.style));
        let mut doc = fixture();
        let prepared = complete(&doc);
        let original = doc.root.style.clone();
        doc.root.attributes.insert("class", "changed");
        assert_eq!(
            prepared.commit(&mut doc, 640.0, 480.0, 0),
            Err(CascadeCommitError::Stale)
        );
        assert!(Arc::ptr_eq(&original, &doc.root.style));
    }

    #[test]
    fn worker_poll_is_nonblocking_and_completion_wakes() {
        let doc = fixture();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = wakes.clone();
        let mut job = CascadePreparation::start(
            &doc,
            640.0,
            480.0,
            0,
            Some(Arc::new(move || {
                count.fetch_add(1, Ordering::Release);
            })),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match job.poll(&doc, 640.0, 480.0, 0) {
                CascadePreparationPoll::Pending => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                CascadePreparationPoll::Ready(prepared) => {
                    assert!(prepared.inputs.accepts_output(prepared.snapshot()));
                    break;
                }
                _ => panic!("unexpected cascade preparation result"),
            }
        }
        while job.running() || wakes.load(Ordering::Acquire) == 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(wakes.load(Ordering::Acquire), 1);
        assert!(matches!(
            job.poll(&doc, 640.0, 480.0, 0),
            CascadePreparationPoll::Retired
        ));
    }

    #[test]
    fn prior_geometry_generation_is_captured_not_reset() {
        let mut doc = fixture();
        doc.layout_generation = 17;
        assert!(supported(&doc, 640.0, 480.0));
        let prepared = complete(&doc);
        assert_eq!(prepared.inputs.layout_generation, 17);
        assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 0), Ok(()));
        assert_eq!(doc.layout_generation, 17);
        let prepared = complete(&doc);
        doc.layout_generation += 1;
        assert_eq!(prepared.commit(&mut doc, 640.0, 480.0, 0), Err(CascadeCommitError::Stale));
    }

    #[test]
    fn generated_pseudo_sources_admit_workers_without_existing_generated_input() {
        for css in [
            "main::before{content:'Badge';display:block}",
            "main::before{content:'Badge';display:inline-block}",
            "main::after{content:'Badge';display:flex}",
            "main::after{content:'Badge';display:grid}",
            "main::before{content:'Badge';display:var(--display)}",
            "main::before{content:'Badge';display:inherit}",
            "main::before{content:'Badge';position:absolute}",
            "main::before{content:'Badge';float:left}",
            "main::before{content:url(badge.png)}",
            "main{list-style:decimal inside}",
        ] {
            let mut doc = fixture();
            doc.stylesheet.parse_and_add_author(css);
            let mut job = CascadePreparation::start(&doc, 640.0, 480.0, 0, None)
                .unwrap_or_else(|| panic!("new generated sources must be admitted: {css}"));
            job.retire();
        }
    }

    #[test]
    fn existing_generated_and_anonymous_input_still_reject_worker_admission() {
        let mut doc = crate::parse_html("<style>main::before{content:'Badge';display:block}</style><main>Text</main>");
        doc.viewport_w = 640.0;
        doc.viewport_h = 480.0;
        assert!(CascadePreparation::start(&doc, 640.0, 480.0, 0, None).is_none());
        let mut doc = fixture();
        doc.root.children.push(WebCore::new("anonymous-block"));
        assert!(CascadePreparation::start(&doc, 640.0, 480.0, 0, None).is_none());
    }

    #[test]
    fn ua_markers_and_inline_quotes_allow_worker_admission() {
        for css in ["", "main::before{content:'Badge'}", "main::after{content:close-quote}"] {
            let mut doc = fixture();
            doc.stylesheet.parse_and_add_author(css);
            let mut job = CascadePreparation::start(&doc, 640.0, 480.0, 0, None)
                .expect("UA marker/quote rules must not reject ordinary documents");
            job.retire();
        }
    }

    #[test]
    fn retirement_rejects_ready_results_and_unsupported_input_does_not_start() {
        let mut doc = fixture();
        let before = doc.root.clone();
        let generation = doc.layout_generation;
        let mut job = CascadePreparation::start(&doc, 640.0, 480.0, 0, None).unwrap();
        job.retire();
        assert!(matches!(
            job.poll(&doc, 640.0, 480.0, 0),
            CascadePreparationPoll::Retired
        ));
        compare_styles(&doc.root, &before);
        assert_eq!(doc.layout_generation, generation, "cancelled preparation must not publish geometry or styles");
        doc.root.attach_shadow(crate::types::ShadowMode::Open, "");
        assert!(CascadePreparation::start(&doc, 640.0, 480.0, 0, None).is_none());
    }
}
