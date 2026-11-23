//! Layout Constraints — the core data types for the FormattingContext architecture.
//!
//! `Constraints` bundles the parameters that flow DOWN from parent to child during layout.
//! `IntrinsicSizes` bundles the size information that flows UP from child to parent.
//! `FormattingContext` is the trait every layout mode implements.

use super::{LayoutEngine, ResolvedBox};
use crate::types::OrthogonalScrollportLimits;

/// Size constraints flowing DOWN the tree (parent → child).
///
/// Replaces the previous 5+ parameter signatures on layout functions.
/// In the current engine this carries position (x, y) alongside true constraints;
/// a future refactor will separate positioning from constraint propagation.
#[derive(Clone, Copy, Debug)]
pub struct Constraints {
    /// Available width from containing block
    pub available_width: f32,
    /// Available height from containing block (None = auto).
    /// Used for percentage height resolution (CSS 2.1 §10.5).
    pub available_height: Option<f32>,
    /// Position X in parent's coordinate space
    pub x: f32,
    /// Position Y in parent's coordinate space
    pub y: f32,
    /// Parent's computed font-size in px (for em/ex units)
    pub parent_font_px: f32,
    /// Root element's computed font-size in px (for rem units)
    pub root_font_px: f32,
    /// Forced content width (overrides style.width in resolve_box_vp).
    /// Used by flex layout to set the resolved main/cross size WITHOUT
    /// mutating the DOM style. None = use style.width as normal.
    pub forced_width: Option<f32>,
    /// Forced content height (overrides style.height in resolve_box_vp).
    pub forced_height: Option<f32>,
    /// `forced_height` fixes this box's height without making it definite:
    /// a flex item's post-flexing main size in a column whose own height is
    /// indefinite (css-flexbox-1 §9.8). Children's percentage heights then
    /// behave as `auto` (WPT `percentage-heights-008/016`).
    pub forced_height_indefinite: bool,
    /// The caller requires the child to establish an independent formatting
    /// context. Flex items do this, which means their internal floats contribute
    /// to the item's auto cross-size instead of escaping and collapsing it.
    pub force_independent_formatting_context: bool,
    /// First table row-sizing pass: measure this cell's natural content height.
    /// This applies only to this invocation, not to its descendants.
    pub table_cell_measurement: bool,
    /// The box is laid out as an in-flow child of a block container's block
    /// pass, where css-rhythm-1 `block-step-size` rounds a block-level box's
    /// outer block size (`LayoutEngine::apply_block_step`). Only this
    /// invocation; never handed down to descendants.
    pub block_flow_child: bool,
    /// css-writing-modes-4 §7.3: the available inline size of an orthogonal
    /// (vertical) child when `available_height` is indefinite — the
    /// containing block's max-height when definite and smaller than the
    /// initial containing block, otherwise the ICB height. Unlike
    /// `available_height`, it is not a percentage basis.
    pub orthogonal_inline_limit: Option<f32>,
    /// The nearest scrollport's physical inner caps, passed through boxes
    /// that do not establish a new scrollport (css-writing-modes-3 §7.3.1).
    pub orthogonal_scrollport_limits: OrthogonalScrollportLimits,
    /// CSS 2.1 §8.3.1: the margins above this box that its parent has not
    /// placed yet (`None`: the box is laid out where it ends up). The parent
    /// lays the box out at a provisional `y` and moves it once its collapsed
    /// margin-top is known; clearance inside the box (§9.5.2) compares
    /// positions in that final frame with the floats placed before it.
    pub pending_margin: Option<PendingMargin>,
}

/// Where a block's border-top edge ends up once its parent has collapsed the
/// margins above it: `origin_y` is the document y where that collapsed margin
/// begins and `positive`/`negative` the margins in it so far, so the edge is
/// `origin_y` plus the value of the group once the box's own margin-top (and
/// the margins collapsing through its top) have joined it. With `fixed`, the
/// edge is `origin_y` itself: clearance pinned it there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingMargin {
    pub origin_y: f32,
    pub positive: f32,
    pub negative: f32,
    pub fixed: bool,
    /// The first float record (index into the shared float context) placed
    /// while this margin group was still unresolved: those floats belong to
    /// boxes whose tops collapse with it, so they move with the hypothetical
    /// position as the box does (CSS 2.1 §9.5.2).
    pub float_from: usize,
}

impl Constraints {
    pub(crate) fn with_independent_formatting_context(mut self) -> Self {
        self.force_independent_formatting_context = true;
        self
    }

    #[inline]
    pub fn new(
        available_width: f32,
        x: f32,
        y: f32,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> Self {
        Self {
            available_width,
            available_height: None,
            x,
            y,
            parent_font_px,
            root_font_px,
            forced_width: None,
            forced_height: None,
            forced_height_indefinite: false,
            force_independent_formatting_context: false,
            table_cell_measurement: false,
            block_flow_child: false,
            orthogonal_inline_limit: None,
            orthogonal_scrollport_limits: OrthogonalScrollportLimits::default(),
            pending_margin: None,
        }
    }

    /// Create constraints with an explicit available height.
    #[inline]
    pub fn with_height(
        available_width: f32,
        available_height: f32,
        x: f32,
        y: f32,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> Self {
        Self {
            available_width,
            available_height: Some(available_height),
            x,
            y,
            parent_font_px,
            root_font_px,
            forced_width: None,
            forced_height: None,
            forced_height_indefinite: false,
            force_independent_formatting_context: false,
            table_cell_measurement: false,
            block_flow_child: false,
            orthogonal_inline_limit: None,
            orthogonal_scrollport_limits: OrthogonalScrollportLimits::default(),
            pending_margin: None,
        }
    }

    /// Create constraints with forced content dimensions (for flex items).
    #[inline]
    pub fn with_forced(
        available_width: f32,
        x: f32,
        y: f32,
        parent_font_px: f32,
        root_font_px: f32,
        forced_width: Option<f32>,
        forced_height: Option<f32>,
    ) -> Self {
        Self {
            available_width,
            available_height: None,
            x,
            y,
            parent_font_px,
            root_font_px,
            forced_width,
            forced_height,
            forced_height_indefinite: false,
            force_independent_formatting_context: false,
            table_cell_measurement: false,
            block_flow_child: false,
            orthogonal_inline_limit: None,
            orthogonal_scrollport_limits: OrthogonalScrollportLimits::default(),
            pending_margin: None,
        }
    }
}

/// Intrinsic size information flowing UP the tree (child → parent).
///
/// Used by flex, grid, table, and float sizing to query children's natural sizes
/// without performing full layout.
#[derive(Clone, Copy, Debug, Default)]
pub struct IntrinsicSizes {
    /// Minimum content width — the narrowest the element can be without overflow.
    pub min_content: f32,
    /// Maximum content width — the preferred width with no wrapping.
    pub max_content: f32,
}

/// The layout algorithm trait. Every formatting context (BFC, IFC, FFC, GFC, TFC)
/// implements this. Custom components also implement this for app engine mode.
///
/// In Step 1, this trait is defined but not yet used for dispatch — existing
/// free functions (layout_flex, layout_grid, etc.) are the implementations.
/// Step 2+ will migrate to trait-based dispatch.
pub trait FormattingContext {
    /// Compute intrinsic sizes (for parent's sizing algorithm).
    /// MUST be cheap — cached after first call, invalidated on content change.
    fn intrinsic_sizes(&self, engine: &LayoutEngine) -> IntrinsicSizes;

    /// Perform full layout given constraints from parent.
    /// Returns the element's margin-box height.
    fn layout(
        &mut self,
        engine: &LayoutEngine,
        constraints: &Constraints,
        rbox: &ResolvedBox,
    ) -> f32;
}
