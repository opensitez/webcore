//! CSS Layout API 1 — the document's layout worklet model.
//!
//! The state lives in `Document::worklets` (`dom/worklets.rs`): the
//! document layout definitions (§5.2 `registerLayout()`) and the script
//! host that runs their callbacks. Nothing grows on a node or a style
//! except `RareStyle::layout_name` (`css::layout_function`).
//!
//! Unlike paint, layout cannot run in a later phase: a layout callback's
//! child fragments and auto block size feed the box's own size. So the
//! layout engine calls the host synchronously, from inside the layout of a
//! `layout()` box (`layout::custom`), and the host calls back into the
//! engine for each `layoutNextFragment()` through [`LayoutCall`]. The host
//! must outlive any one script run: a page is laid out again after its
//! scripts finished (the test harness renders the final frame then).
//!
//! webcore has no script engine: the only host today is the test replay
//! (`tests/script_replay.rs`); native tests use Rust hosts.

use crate::css::{PropertyRegistration, ReifiedValue};
use crate::types::Document;
use std::collections::HashMap;
use std::rc::Rc;

/// `layoutOptions.childDisplay` (§5.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChildDisplay {
    /// Children are blockified (the default).
    #[default]
    Block,
    /// Children keep their display; inline children fragment per line.
    Normal,
}

/// `layoutOptions.sizing` (§5.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayoutSizing {
    /// The box is sized as a block container, given the callback's
    /// `autoBlockSize` as its intrinsic block size (the default).
    #[default]
    BlockLike,
    /// The callback's fragment block size is the box's.
    Manual,
}

/// A document layout definition (css-layout-api-1 §5.2).
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutDefinition {
    pub name: String,
    pub input_properties: Vec<String>,
    pub child_input_properties: Vec<String>,
    pub child_display: ChildDisplay,
    pub sizing: LayoutSizing,
}

/// `LayoutConstraints` (§6.3), in the `layout()` box's writing mode, in
/// CSS px. Sizes are border-box sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutConstraints {
    pub available_inline_size: f32,
    pub available_block_size: f32,
    pub fixed_inline_size: Option<f32>,
    pub fixed_block_size: Option<f32>,
    pub percentage_inline_size: f32,
    pub percentage_block_size: f32,
}

/// `LayoutEdges` (§6.4): border + scrollbar + padding per logical side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutEdges {
    pub inline_start: f32,
    pub inline_end: f32,
    pub block_start: f32,
    pub block_end: f32,
}

/// `LayoutConstraintsOptions` (§6.2.1) as the callback passed them: `None`
/// for a member it left out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChildConstraints {
    pub available_inline_size: Option<f32>,
    pub available_block_size: Option<f32>,
    pub fixed_inline_size: Option<f32>,
    pub fixed_block_size: Option<f32>,
    pub percentage_inline_size: Option<f32>,
    pub percentage_block_size: Option<f32>,
}

/// A `LayoutFragment` the engine produced for `layoutNextFragment()`: its
/// id within the layout call and its border-box size in the `layout()`
/// box's writing mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FragmentInfo {
    pub id: u32,
    pub inline_size: f32,
    pub block_size: f32,
    /// `LayoutFragment.baseline` (§6.2.1): the child's first baseline from
    /// its border-box block-start, when it has one in the box's
    /// writing mode (an orthogonal child has none).
    pub baseline: Option<f32>,
}

/// One entry of `FragmentResultOptions.childFragments`: a fragment of this
/// call and where the callback put it, relative to the box's border box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedFragment {
    pub id: u32,
    pub inline_offset: f32,
    pub block_offset: f32,
}

/// `FragmentResultOptions` (§6.2.2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FragmentResult {
    /// The border-box block size the box would have if it were `auto`.
    pub auto_block_size: f32,
    /// `blockSize` (only read with `sizing: "manual"`).
    pub block_size: Option<f32>,
    /// `baseline`: the box's first baseline from its border-box
    /// block-start; `None` leaves it without one.
    pub baseline: Option<f32>,
    pub child_fragments: Vec<PlacedFragment>,
}

/// `IntrinsicSizesResultOptions` (§6.1.2): border-box inline sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IntrinsicSizesResult {
    pub min_content_size: f32,
    pub max_content_size: f32,
}

/// The engine side of one callback invocation, handed to the host.
pub trait LayoutCall {
    /// The box's constraints (the `layout()` callback's third argument).
    fn constraints(&self) -> LayoutConstraints;
    /// The box's edges.
    fn edges(&self) -> LayoutEdges;
    /// The number of `LayoutChild`ren, in tree order.
    fn child_count(&self) -> usize;
    /// The `layout()` box's node id, and a child's (0 for an anonymous
    /// box). A host keys what it hands between a callback and a nested
    /// box's callback on them: `LayoutConstraintsOptions.data` and
    /// `FragmentResultOptions.data` (§6.2.1, §6.2.2), which the engine
    /// never reads.
    fn node_id(&self) -> u32;
    fn child_node_id(&self, child: usize) -> u32;
    /// The `StylePropertyMapReadOnly` of the box (`None`: its
    /// `inputProperties`) or of a child (its `childInputProperties`).
    fn style_map(&self, child: Option<usize>) -> Vec<(String, Vec<ReifiedValue>)>;
    /// `layoutNextFragment(options)` on child `child`: lays it out now.
    /// `Err` when the child does not exist (or, in `intrinsicSizes`, when
    /// layout is not allowed).
    fn layout_child(&mut self, child: usize, options: &ChildConstraints) -> Result<FragmentInfo, ()>;
    /// `intrinsicSizes()` on child `child`: border-box min/max-content
    /// inline contributions in the box's writing mode.
    fn child_intrinsic_sizes(&mut self, child: usize) -> Result<IntrinsicSizesResult, ()>;
}

/// The script host that runs layout definitions' callbacks. `Err` from a
/// callback makes the box fall back to flow layout (§6.1.2, §6.2.2: the
/// callback threw, its promise did not settle, or its result did not
/// convert). A host is re-entered when a child of a `layout()` box is a
/// `layout()` box itself; one that cannot run script re-entrantly returns
/// `Err` there.
pub trait LayoutWorkletHost {
    fn layout(&self, definition: &LayoutDefinition, call: &mut dyn LayoutCall) -> Result<FragmentResult, ()>;
    fn intrinsic_sizes(&self, definition: &LayoutDefinition, call: &mut dyn LayoutCall)
        -> Result<IntrinsicSizesResult, ()>;
}

/// The registered definitions with their host, shared with a layout pass
/// (`layout::custom::enter`).
#[derive(Clone, Default)]
pub struct LayoutRegistry {
    pub definitions: Vec<LayoutDefinition>,
    pub host: Option<Rc<dyn LayoutWorkletHost>>,
}

impl LayoutRegistry {
    pub fn definition(&self, name: &str) -> Option<&LayoutDefinition> {
        self.definitions.iter().find(|definition| definition.name == name)
    }
}

/// The document's layout worklet state.
#[derive(Default)]
pub struct LayoutWorkletState {
    pub(crate) registry: Option<Rc<LayoutRegistry>>,
    /// Boxes (node ids) whose intrinsic-sizes callback failed: they fall
    /// back to flow layout entirely (§6.1.2; WPT
    /// `fallback-intrinsic-sizes/error`). Kept across passes, since a later
    /// pass may reuse the box's intrinsic sizes without calling back; an
    /// entry holds while the box's intrinsic sizes are clean
    /// (`layout::custom::intrinsic_failed`).
    pub(crate) failed_intrinsic: Rc<std::cell::RefCell<std::collections::HashSet<u32>>>,
    /// The baseline (`FragmentResult::baseline`) each box laid out by its
    /// callback gave, by node id; a box missing here was not (it falls back
    /// to flow layout's baseline). Kept across passes like the box's
    /// geometry, for alignment that reads a clean box.
    pub(crate) baselines: Rc<std::cell::RefCell<HashMap<u32, Option<f32>>>>,
}

/// Why `registerLayout()` threw (§5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterLayoutError {
    /// An empty name.
    TypeError,
}

/// What a layout pass reads from the document: the registry and the
/// registrations of the properties its style maps read.
pub(crate) struct ActiveLayoutWorklets {
    pub(crate) registry: Rc<LayoutRegistry>,
    pub(crate) registrations: HashMap<String, PropertyRegistration>,
    /// The document's `LayoutWorkletState::baselines`.
    pub(crate) baselines: Rc<std::cell::RefCell<HashMap<u32, Option<f32>>>>,
    /// The document's `LayoutWorkletState::failed_intrinsic`.
    pub(crate) failed_intrinsic: Rc<std::cell::RefCell<std::collections::HashSet<u32>>>,
    /// Boxes whose intrinsic-sizes callback ran in this pass.
    pub(crate) intrinsic_checked: std::cell::RefCell<std::collections::HashSet<u32>>,
}

impl Document {
    /// css-layout-api-1 §5.2 `registerLayout(name, layoutCtor)`, after the
    /// host read the class's static `inputProperties`,
    /// `childInputProperties` and `layoutOptions`. A second registration of
    /// a name replaces the first (§5.2 compares the two definitions across
    /// worklet global scopes; a single host has one scope).
    pub fn register_layout(&mut self, definition: LayoutDefinition) -> Result<(), RegisterLayoutError> {
        if definition.name.is_empty() { return Err(RegisterLayoutError::TypeError); }
        let state = &mut self.worklets.get_or_insert_with(Default::default).layout;
        let mut registry = state.registry.as_deref().cloned().unwrap_or_default();
        registry.definitions.retain(|existing| existing.name != definition.name);
        registry.definitions.push(definition);
        state.registry = Some(Rc::new(registry));
        state.failed_intrinsic.borrow_mut().clear();
        self.relayout_layout_api_boxes();
        Ok(())
    }

    /// Install the script host that runs the layout callbacks.
    pub fn set_layout_worklet_host(&mut self, host: Option<Rc<dyn LayoutWorkletHost>>) {
        let state = &mut self.worklets.get_or_insert_with(Default::default).layout;
        let mut registry = state.registry.as_deref().cloned().unwrap_or_default();
        registry.host = host;
        state.registry = Some(Rc::new(registry));
        state.failed_intrinsic.borrow_mut().clear();
        self.relayout_layout_api_boxes();
    }

    pub fn layout_definition(&self, name: &str) -> Option<&LayoutDefinition> {
        self.worklets.as_ref()?.layout.registry.as_deref()?.definition(name)
    }

    /// A registration changes how `layout()` boxes lay out: lay the
    /// document out again.
    fn relayout_layout_api_boxes(&mut self) {
        fn mark(node: &mut crate::types::WebCore) {
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            for child in node.children.iter_mut() { mark(child); }
            if let Some(shadow) = node.shadow_root.as_mut() {
                for child in shadow.children.iter_mut() { mark(child); }
            }
        }
        mark(&mut self.root);
        self.style_dirty = true;
    }

    /// The layout worklet state a layout pass reads, if any definition or
    /// host is registered.
    pub(crate) fn active_layout_worklets(&self) -> Option<ActiveLayoutWorklets> {
        let registry = self.worklets.as_ref()?.layout.registry.clone()?;
        let registrations = registry.definitions.iter()
            .flat_map(|definition| definition.input_properties.iter().chain(&definition.child_input_properties))
            .filter_map(|property| self.stylesheet.registered_properties.get(property.as_str())
                .map(|registration| (property.clone(), registration.clone())))
            .collect();
        let failed_intrinsic = self.worklets.as_ref()?.layout.failed_intrinsic.clone();
        let baselines = self.worklets.as_ref()?.layout.baselines.clone();
        Some(ActiveLayoutWorklets { registry, registrations, failed_intrinsic, baselines,
            intrinsic_checked: Default::default() })
    }
}
