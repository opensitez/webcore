use super::Constraints;
use crate::layout::grid::{collect_grid_children, grid_child_mut, grid_child_ref};
use crate::layout::{
    FloatContext, FloatSide, LayoutEngine, ResolvedBox, clear_layout_subtree,
    is_layout_inert_svg_node, layout_positioned, shift_rects,
};
use crate::types::*;
#[cfg(test)]
use std::collections::HashMap;

// Only completed callback-free block geometry admits negative summaries.
// Each outer block scope owns the cache; no authored-tree result crosses passes.
struct BaselineAbsenceCache {
    engine: usize,
    depth: usize,
    enabled: bool,
    nodes: std::collections::HashMap<(usize, u32), std::sync::Arc<ComputedStyle>>,
}

thread_local! {
    static BASELINE_ABSENCE: std::cell::RefCell<Option<BaselineAbsenceCache>> = const { std::cell::RefCell::new(None) };
}

struct BaselineAbsenceScope(std::marker::PhantomData<std::rc::Rc<()>>);

impl BaselineAbsenceScope {
    fn enter(engine: &LayoutEngine) -> Self {
        let owner = engine as *const LayoutEngine as usize;
        let enabled = engine.component_registry.map.is_empty()
            && engine.component_registry.components.is_empty();
        BASELINE_ABSENCE.with(|cell| {
            let mut state = cell.borrow_mut();
            let cache = state.get_or_insert_with(|| BaselineAbsenceCache {
                engine: owner, depth: 0, enabled, nodes: Default::default(),
            });
            cache.depth += 1;
            if !enabled || cache.engine != owner {
                cache.enabled = false;
                cache.nodes.clear();
            }
        });
        Self(std::marker::PhantomData)
    }
}

impl Drop for BaselineAbsenceScope {
    fn drop(&mut self) {
        BASELINE_ABSENCE.with(|cell| {
            let mut state = cell.borrow_mut();
            if let Some(cache) = state.as_mut() {
                cache.depth -= 1;
                if cache.depth == 0 { *state = None; }
            }
        });
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct BlockWork {
    owned_path_buffers: usize,
    direct_index_writes: usize,
    static_captures: usize,
    static_reads: usize,
    static_hash_operations: usize,
    static_slots: usize,
}

#[cfg(test)]
thread_local! {
    static BLOCK_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_DIRECT_INDEX_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_WORK: std::cell::Cell<BlockWork> = std::cell::Cell::new(BlockWork::default());
    static STATIC_POSITION_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_REPEAT_WIDTH_MEASUREMENTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_FULL_STATIC_STORAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_FLOAT_TWO_PASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_FLOAT_QUERY_SCOPE_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_FLOAT_QUERY_SCOPE_STARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BLOCK_MULTICOL_MEASURE_SPANNERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_MULTICOL_SPANNER_MEASUREMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BLOCK_REPEAT_PARENT_FLOW_CLASSIFICATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_PARENT_FLOW_CLASSIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BLOCK_PARENT_FLOW_TOPOLOGY_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BLOCK_REPEAT_BASELINE_SEARCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_REPEAT_MIXED_GUARD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BLOCK_MIXED_GUARD_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BLOCK_MIXED_WHITESPACE_INSPECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // [nodes examined by the original search, known-absent subtree hits].
    static BLOCK_BASELINE_SEARCH_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

pub(super) fn shrink_to_fit_inputs_are_layout_independent(
    node: &WebCore, root: bool, depth: usize, positioned_root: bool,
) -> bool {
    if node.used_display() == Display::None { return true; }
    // Out-of-flow descendants are skipped by intrinsic sizing
    // (`min/max_content_width_of_flow`, css-sizing-3), so nothing they lay out
    // can feed it. Rejecting them made nested absolutely positioned boxes lay
    // every subtree out once per ancestor (quadratic in depth).
    if !root && matches!(node.style.box_.position, Position::Absolute | Position::Fixed) { return true; }
    if depth >= 64 || node.tag == "anonymous-block" || node.shadow_root.is_some() || node.skips_contents()
        || !matches!(node.used_display(), Display::Block | Display::Inline | Display::FlowRoot)
        || node.style.text.writing_mode != WritingMode::HorizontalTB
        // A relative offset only shifts the box after layout and never feeds
        // min/max-content; below the root it is as layout-independent as
        // static (rejecting it laid nested `relative > absolute` boxes out
        // once per absolute ancestor). Sticky stays excluded.
        || (node.style.box_.position != Position::Static
            && !(!root && node.style.box_.position == Position::Relative)
            && !(root && positioned_root && matches!(node.style.box_.position, Position::Absolute | Position::Fixed)))
        || (!root && node.style.box_.float != Float::None)
        || node.style.box_.aspect_ratio.is_some()
        || !node.style.box_.height.is_auto()
        || node.style.box_.width.has_percentage()
        || node.style.box_.width.intrinsic().is_some()
        || node.style.box_.min_width.intrinsic().is_some()
        || node.style.box_.max_width.intrinsic().is_some()
        || node.style.box_.min_height.has_percentage() || node.style.box_.max_height.has_percentage()
        || node.style.box_.overflow_x != Overflow::Visible || node.style.box_.overflow_y != Overflow::Visible
        || node.has_width_containment() || node.has_height_containment() || node.style.box_.contain_layout
        || node.has_scoped_layout_containment()
        || establishes_column_context(&node.style)
        || node.is_atomic_inline_replaced()
        || node.style.before_style.is_some() || node.style.after_style.is_some()
        || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
    { return false; }
    if positioned_root {
        let zero = |length: &CssLength| matches!(length, CssLength::Zero)
            || matches!(length, CssLength::Px(value) if *value == 0.0);
        // Legacy inline leaf baselines retain block-placement translations
        // between layouts. Elision must not omit any such provisional shift.
        if node.layout.last_containing_width != 0.0 || !node.layout.line_cache.is_empty()
            || node.layout.border_rect != Rect::default() || node.layout.baseline != 0.0
            || !zero(&node.style.spacing.margin_top) || !zero(&node.style.spacing.margin_bottom)
            || !zero(&node.style.spacing.padding_top) || !zero(&node.style.spacing.padding_bottom)
            || node.style.border.border_top_style != BorderStyle::None
            || node.style.border.border_bottom_style != BorderStyle::None
            || node.style.layout.align_content != AlignContent::Stretch
            || node.style.box_.vertical_align != VerticalAlign::Baseline
            || node.style.margin_trim != "none"
            || !(node.style.box_.min_height.is_auto() || zero(&node.style.box_.min_height))
            || !(node.style.box_.max_height.is_auto() || node.style.box_.max_height.is_none())
        { return false; }
    }
    let has_blocks = node.effective_children().iter().any(is_in_flow_block);
    if has_blocks && (node.used_display() == Display::Inline
        || node.effective_children().iter().any(|child| is_in_flow_inline(child)
            && !(child.is_text_node() && child.text.chars().all(|ch| ch.is_ascii_whitespace()))))
    { return false; }
    node.effective_children().iter().all(|child|
        shrink_to_fit_inputs_are_layout_independent(child, false, depth + 1, positioned_root))
}

fn prepare_float_constraints(
    engine: &LayoutEngine, node: &WebCore, constraints: &Constraints,
) -> Option<Constraints> {
    #[cfg(test)]
    if BLOCK_FLOAT_TWO_PASS.with(|flag| flag.get()) { return None; }
    if !node.style.box_.width.is_auto()
        || !matches!(node.used_display(), Display::Block | Display::FlowRoot)
        || !engine.component_registry.map.is_empty()
        || !engine.component_registry.components.is_empty()
        || !shrink_to_fit_inputs_are_layout_independent(node, true, 0, false)
    { return None; }
    // This guard excludes inputs derived from provisional geometry. The paired
    // query's immutable scope ends before the sole layout at the chosen width.
    let sizes = engine.intrinsic_sizes(node, constraints.parent_font_px, constraints.root_font_px);
    let mut width = sizes.max_content.min(constraints.available_width.max(sizes.min_content));
    let mut result = *constraints;
    let font_px = node.style.font_size_px(constraints.parent_font_px, constraints.root_font_px);
    let mut rb = engine.res_box_for_node(node, font_px, constraints.available_width, constraints.root_font_px);
    let edges = rb.padding_left + rb.padding_right + rb.border_left
        + rb.border_right + rb.margin_left + rb.margin_right;
    // CSS 2.1 §10.3.5: shrink-to-fit is min(max(min-content, available),
    // max-content), so a min-content wider than the available space wins
    // (Chrome 154: a float of `hello world` in a 0px block is `hello` wide).
    let min_content_overflows = sizes.min_content > constraints.available_width - edges + 0.01;
    if min_content_overflows { width = sizes.min_content; }
    if width < constraints.available_width || min_content_overflows {
        let outer_width = width + edges;
        rb.content_width = Some((outer_width - edges).max(0.0));
        engine.clamp_resolved_content_width(&mut rb, node, constraints.available_width, font_px, constraints.root_font_px);
        result.forced_width = rb.content_width;
    }
    Some(result)
}

/// The width `layout_float_child` forced on this float when it last met
/// `natural` (ignoring position), if the float is still clean and its last
/// layout was that shrink pass.
fn remembered_float_shrink(engine: &LayoutEngine, node: &WebCore, natural: &Constraints) -> Option<f32> {
    if node.node_id == 0 || node.layout.layout_dirty || node.layout.intrinsic_dirty
        || node.has_dirty_descendant || node.has_dirty_layout_descendant
    { return None; }
    let memo = engine.float_shrink_memo.borrow();
    let &(last, width) = memo.get(&node.node_id)?;
    let same = last.available_width == natural.available_width
        && last.available_height == natural.available_height
        && last.parent_font_px == natural.parent_font_px
        && last.root_font_px == natural.root_font_px
        && last.forced_width == natural.forced_width
        && last.forced_height == natural.forced_height
        && last.forced_height_indefinite == natural.forced_height_indefinite
        && last.force_independent_formatting_context == natural.force_independent_formatting_context
        && last.table_cell_measurement == natural.table_cell_measurement
        && last.orthogonal_inline_limit == natural.orthogonal_inline_limit
        && last.orthogonal_scrollport_limits == natural.orthogonal_scrollport_limits;
    let l = &node.layout;
    (same && l.last_forced_width == Some(width) && l.last_containing_width == natural.available_width
        && l.last_containing_height == natural.available_height && l.margin_rect.w > 0.0)
        .then_some(width)
}

fn float_shrink_constraints_after_layout(
    engine: &LayoutEngine, node: &WebCore, natural: &Constraints,
) -> Option<Constraints> {
    // A vertical block container's width is its block size: layout sizes it
    // from the stacked content (`finish_vertical_flow`), where percentage
    // block-axis margins resolve against the final inline size (Chrome 154:
    // a vertical-rl float with 20px blocks, one with `margin-left:10%` of a
    // 150px height, is 55px wide). Shrink-to-fit applies to its height.
    if node.style.text.writing_mode != WritingMode::HorizontalTB && !node.is_atomic_inline_replaced()
        && matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
        && node.effective_children().iter().any(|child| !child.is_text_node() && !child.style.is_inline_level()
            && child.used_display() != Display::None)
    {
        return None;
    }
    let share_queries = engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty()
        && (!node.children.is_empty() || node.shadow_root.is_some())
        && (node.style.box_.min_width.intrinsic().is_some()
            || node.style.box_.max_width.intrinsic().is_some())
        && !engine.intrinsic_measurement_memo.is_active();
    #[cfg(test)]
    let share_queries = share_queries
        && !BLOCK_FLOAT_QUERY_SCOPE_REFERENCE.with(|flag| flag.get());
    // Only immutable sizing lives in this scope. Returning constraints ends
    // reuse before the caller can perform the second, mutable layout.
    let _measurements = share_queries.then(|| {
        #[cfg(test)]
        BLOCK_FLOAT_QUERY_SCOPE_STARTS.with(|count| count.set(count.get() + 1));
        engine.intrinsic_measurement_memo.begin(engine, node)
    });
    // css-grid-2 §7.2.3.2: a percentage `min-width`/`max-width` of a
    // shrink-to-fit grid bounds its auto repetitions against the containing
    // block (WPT `grid-auto-repeat-dynamic-001`; the inline sites do the same).
    let _repeat_basis = crate::layout::grid::enter_repeat_percentage_basis(node, natural.available_width);
    let intrinsic = engine.intrinsic_sizes(node, natural.parent_font_px, natural.root_font_px);
    let mut intrinsic_w = intrinsic.max_content
        .min(natural.available_width.max(intrinsic.min_content));
    let edges = node.layout.resolved_pad_left
        + node.layout.resolved_pad_right
        + node.layout.resolved_border_left
        + node.layout.resolved_border_right
        + node.layout.resolved_margin_left
        + node.layout.resolved_margin_right;
    // CSS 2.1 §10.3.5: a min-content wider than the available space wins.
    let min_content_overflows = intrinsic.min_content > natural.available_width - edges + 0.01;
    if min_content_overflows { intrinsic_w = intrinsic.min_content; }
    if intrinsic_w < natural.available_width || min_content_overflows {
        let shrink_w = intrinsic_w + edges;
        let mut shrink = *natural;
        shrink.forced_width = super::inline_layout::shrink_to_fit_constraints(
            engine, node, shrink.available_width, shrink_w,
            shrink.available_height, shrink.parent_font_px, shrink.root_font_px,
        ).forced_width;
        Some(shrink)
    } else { None }
}

fn static_position_slot(positioned_index: usize, dom_index: usize) -> usize {
    #[cfg(test)]
    if BLOCK_FULL_STATIC_STORAGE.with(|flag| flag.get()) { return dom_index; }
    let _ = dom_index;
    positioned_index
}

enum BlockStaticPositions {
    Dense(Vec<(Option<f32>, Option<f32>)>),
    #[cfg(test)]
    Maps(HashMap<usize, f32>, HashMap<usize, f32>),
}

impl BlockStaticPositions {
    fn new(child_count: usize) -> Self {
        #[cfg(test)]
        if STATIC_POSITION_BASELINE.with(|baseline| baseline.get()) {
            return Self::Maps(HashMap::new(), HashMap::new());
        }
        #[cfg(test)]
        BLOCK_WORK.with(|work| {
            let mut counts = work.get();
            counts.static_slots += child_count;
            work.set(counts);
        });
        Self::Dense(vec![(None, None); child_count])
    }

    fn capture(&mut self, index: usize, x: Option<f32>, y: f32) {
        #[cfg(test)]
        BLOCK_WORK.with(|work| {
            let mut counts = work.get();
            counts.static_captures += 1;
            if matches!(self, Self::Maps(..)) {
                counts.static_hash_operations += 1 + usize::from(x.is_some());
            }
            work.set(counts);
        });
        match self {
            Self::Dense(positions) => positions[index] = (x, Some(y)),
            #[cfg(test)]
            Self::Maps(xs, ys) => {
                if let Some(x) = x {
                    xs.insert(index, x);
                }
                ys.insert(index, y);
            }
        }
    }

    fn get(&self, index: usize) -> (Option<f32>, Option<f32>) {
        #[cfg(test)]
        BLOCK_WORK.with(|work| {
            let mut counts = work.get();
            counts.static_reads += 1;
            if matches!(self, Self::Maps(..)) {
                counts.static_hash_operations += 2;
            }
            work.set(counts);
        });
        match self {
            Self::Dense(positions) => positions[index],
            #[cfg(test)]
            Self::Maps(xs, ys) => (xs.get(&index).copied(), ys.get(&index).copied()),
        }
    }
}

// Direct paths own one index; flattened paths borrow this pass's canonical list.
enum BlockChildPaths {
    Direct(usize),
    #[cfg(test)]
    StoredDirect(Vec<usize>),
    Flattened(Vec<Vec<usize>>),
}

#[derive(Clone, Copy)]
enum BlockChildPath<'a> {
    Direct([usize; 1]),
    Flattened(&'a [usize]),
}

impl std::ops::Deref for BlockChildPath<'_> {
    type Target = [usize];

    fn deref(&self) -> &[usize] {
        match self {
            Self::Direct(index) => index,
            Self::Flattened(path) => path,
        }
    }
}

impl BlockChildPaths {
    #[cfg(test)]
    fn stored_direct_reference(count: usize) -> Self {
        BLOCK_WORK.with(|work| {
            let mut counts = work.get();
            counts.owned_path_buffers += usize::from(count != 0);
            counts.direct_index_writes += count;
            work.set(counts);
        });
        Self::StoredDirect((0..count).collect())
    }

    fn len(&self) -> usize {
        match self {
            Self::Direct(count) => *count,
            #[cfg(test)]
            Self::StoredDirect(indices) => indices.len(),
            Self::Flattened(paths) => paths.len(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = BlockChildPath<'_>> {
        (0..self.len()).map(|index| match self {
            Self::Direct(_) => BlockChildPath::Direct([index]),
            #[cfg(test)]
            Self::StoredDirect(indices) => BlockChildPath::Direct([indices[index]]),
            Self::Flattened(paths) => BlockChildPath::Flattened(&paths[index]),
        })
    }
}

fn collect_block_children(node: &WebCore) -> BlockChildPaths {
    let direct = !node.effective_children().iter()
        .any(|child| child.used_display() == Display::Contents);
    #[cfg(test)]
    let direct = direct && !BLOCK_BASELINE.with(|baseline| baseline.get());
    let paths = if direct {
        let count = node.effective_children().len();
        #[cfg(test)]
        if BLOCK_DIRECT_INDEX_REFERENCE.with(|flag| flag.get()) {
            return BlockChildPaths::stored_direct_reference(count);
        }
        BlockChildPaths::Direct(count)
    } else {
        BlockChildPaths::Flattened(collect_grid_children(node))
    };
    #[cfg(test)]
    BLOCK_WORK.with(|work| {
        let mut counts = work.get();
        counts.owned_path_buffers += match &paths {
            BlockChildPaths::Direct(_) => 0,
            BlockChildPaths::StoredDirect(indices) => usize::from(!indices.is_empty()),
            BlockChildPaths::Flattened(paths) => paths.len(),
        };
        work.set(counts);
    });
    paths
}

fn inline_block_flow_topology_is_stable(node: &WebCore, depth: usize) -> bool {
    #[cfg(test)]
    BLOCK_PARENT_FLOW_TOPOLOGY_VISITS.with(|calls| calls.set(calls.get() + 1));
    // The classification stops at block-level children. Only inline ancestry
    // can be normalized into anonymous blocks, which preserves a true result.
    if node.used_display() != Display::Inline { return true; }
    if depth >= 64 || node.shadow_root.is_some() || node.skips_contents()
        || node.is_atomic_inline_replaced()
        || node.style.before_style.is_some() || node.style.after_style.is_some()
    { return false; }
    node.effective_children().iter().all(|child|
        inline_block_flow_topology_is_stable(child, depth + 1))
}

fn parent_wraps_only_block_flow(
    engine: &LayoutEngine, node: &WebCore, retained: &mut bool,
) -> bool {
    #[cfg(test)]
    let reuse = !BLOCK_REPEAT_PARENT_FLOW_CLASSIFICATION.with(|flag| flag.get());
    #[cfg(not(test))]
    let reuse = true;
    if reuse && *retained { return true; }
    #[cfg(test)]
    BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.set(calls.get() + 1));
    let result = super::inline_layout::wraps_only_block_flow(node);
    if reuse && result && engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty()
        && inline_block_flow_topology_is_stable(node, 0)
    {
        *retained = true;
    }
    result
}

fn classify_block_child_flow(
    engine: &LayoutEngine, node: &WebCore, path: &[usize], retained: &mut bool,
) -> bool {
    #[cfg(test)]
    if super::inline_layout::block_flow_query_probe::reference() {
        return grid_child_ref(node, path).style.is_block_level()
            || super::inline_layout::wraps_nested_block_flow(grid_child_ref(node, path))
            || (node.used_display() != Display::Inline
                || parent_wraps_only_block_flow(engine, node, retained))
                && super::inline_layout::wraps_only_block_flow(grid_child_ref(node, path));
    }
    let child = grid_child_ref(node, path);
    if child.style.is_block_level() { return true; }
    let (only, nested) = super::inline_layout::block_flow_wrapper_facts(child);
    // The parent query must still run when `only` is false: it owns bookkeeping.
    nested || (node.used_display() != Display::Inline
        || parent_wraps_only_block_flow(engine, node, retained)) && only
}

#[cfg(test)]
#[path = "block_flow_query_tests.rs"]
mod block_flow_query_tests;

// ─── Margin collapsing helpers ────────────────────────────────────────────────

/// Collapse two adjoining margins per CSS spec:
/// both positive → max; both negative → min (most negative); mixed → sum.
pub fn collapse_two(a: f32, b: f32) -> f32 {
    if a >= 0.0 && b >= 0.0 {
        a.max(b)
    } else if a <= 0.0 && b <= 0.0 {
        a.min(b)
    } else {
        a + b
    }
}

// ─── BFC detection ───────────────────────────────────────────────────────────

/// Returns true if this node establishes a Block Formatting Context.
/// Scrollable overflow establishes a BFC; overflow:clip does not.
pub fn establishes_bfc(style: &ComputedStyle) -> bool {
    style_establishes_bfc(style, true)
}

/// `establishes_bfc` with the box's used overflow: a body whose overflow
/// propagates to the viewport uses `visible` (CSS 2.1 §11.1.1,
/// css-overflow-3 §3.3), so `body { overflow: hidden }` is no BFC.
pub(crate) fn node_establishes_bfc(node: &WebCore) -> bool {
    node.has_scoped_layout_containment()
        || style_establishes_bfc(&node.style, !node.layout.overflow_to_viewport)
}

fn style_establishes_bfc(style: &ComputedStyle, own_overflow: bool) -> bool {
    (style.text.writing_mode != style.box_parent_writing_mode
        && matches!(style.box_.display, Display::Block | Display::ListItem | Display::TableCaption))
        || matches!(style.box_.float, Float::Left | Float::Right)
        // css-rhythm-1 §2.1: "Values other than none cause the box to
        // establish an independent formatting context."
        || (matches!(style.box_.display, Display::Block | Display::ListItem)
            && style.rare.as_deref().is_some_and(|rare| rare.block_step_size.is_some()))
        || (establishes_column_context(style)
            && matches!(style.box_.display, Display::Block | Display::FlowRoot | Display::ListItem | Display::InlineBlock))
        || establishes_containment_formatting_context(style)
        || (style.is_line_clamp_container()
            && matches!(style.box_.display, Display::Block | Display::ListItem))
        || style.layout.align_content != AlignContent::Stretch
        || (own_overflow && matches!(style.box_.overflow_x, Overflow::Hidden | Overflow::Auto | Overflow::Scroll))
        || (own_overflow && matches!(style.box_.overflow_y, Overflow::Hidden | Overflow::Auto | Overflow::Scroll))
        || matches!(
            style.box_.display,
            Display::InlineBlock
                | Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::Table
                | Display::InlineTable
                | Display::FlowRoot
                // CSS 2.1 §9.4.1: table captions establish a block
                // formatting context, so their floats count toward their
                // height (WPT css-flexbox `table-as-item-stretch-cross-size-5`).
                | Display::TableCaption
        )
        || matches!(style.box_.position, Position::Absolute | Position::Fixed)
}

fn establishes_containment_formatting_context(style: &ComputedStyle) -> bool {
    // Containment cannot create a formatting context on a non-atomic inline,
    // internal ruby/table box (except cells), or an element with no box.
    if matches!(
        style.box_.display,
        Display::None
            | Display::Contents
            | Display::Inline
            | Display::Ruby
            | Display::RubyText
            | Display::TableRow
            | Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
            | Display::TableColumn
            | Display::TableColumnGroup
    ) {
        return false;
    }
    style.box_.contain_layout
        || style.box_.contain_paint
        || style.container_type != ContainerType::Normal
        || (style.box_.content_visibility != ContentVisibility::Visible
            && !matches!(
                style.box_.display,
                Display::Table | Display::InlineTable | Display::TableCell | Display::TableHeaderCell
            ))
}

#[cfg(test)]
#[path = "../tests/test_box_text_decoration.rs"]
mod box_text_decoration_tests;

fn text_decoration_source(engine: &LayoutEngine, style: &std::sync::Arc<ComputedStyle>, font_px: f32)
    -> Option<std::sync::Arc<ComputedStyle>> {
    if style.box_.text_decoration.has_lines()
    {
        // A block/flex/grid propagation source need not yet be a decorating
        // inline box. Keep percentages relative until its receiving IFC.
        Some(match if style.box_.text_decoration_thickness.has_percentage() {
            std::borrow::Cow::Borrowed(style.as_ref())
        } else { super::inline_layout::decoration_paint_style(engine, style, font_px) } {
            std::borrow::Cow::Borrowed(_) => std::sync::Arc::clone(style),
            std::borrow::Cow::Owned(paint) => std::sync::Arc::new(paint),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod deep_block_stack_tests {
    use super::*;

    fn original_baseline(node: &WebCore, visits: &mut usize) -> Option<f32> {
        *visits += 1;
        if node.has_layout_containment()
            || !matches!(node.style.box_.overflow_x, Overflow::Visible)
            || !matches!(node.style.box_.overflow_y, Overflow::Visible) { return None; }
        if let Some(line) = node.layout.line_cache.last() {
            if line.height > 0.0 { return Some(line.y + line.ascent); }
        }
        for child in node.effective_children().iter().rev() {
            if child.style.box_.position == Position::Absolute
                || child.style.box_.position == Position::Fixed
                || matches!(child.used_display(), Display::None)
                || !matches!(child.style.box_.float, Float::None) { continue; }
            if let Some(baseline) = original_baseline(child, visits) { return Some(baseline); }
        }
        None
    }

    #[test]
    fn baseline_bounded_recursion_matches_original_reverse_search_and_float_bits() {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                BLOCK_REPEAT_BASELINE_SEARCH.with(|flag| flag.set(self.0));
                BLOCK_BASELINE_SEARCH_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(
            BLOCK_REPEAT_BASELINE_SEARCH.with(|flag| flag.replace(true)),
            BLOCK_BASELINE_SEARCH_WORK.with(|work| work.replace([0; 2])),
        );
        for variant in 0..10 {
            for height in [0.0, -1.0, 2.0, f32::NAN, f32::INFINITY] {
                let mut node = WebCore::new("div");
                std::sync::Arc::make_mut(&mut node.style).box_.display = Display::Block;
                node.layout.line_cache.push(LayoutLine { y: 16_777_216.0,
                    ascent: 0.75, height, ..Default::default() });
                for depth in 0..20 {
                    let mut parent = WebCore::new("div");
                    std::sync::Arc::make_mut(&mut parent.style).box_.display = Display::Block;
                    let mut fallback = WebCore::new("span");
                    fallback.layout.line_cache.push(LayoutLine { y: depth as f32,
                        ascent: 0.125, height: 2.0, ..Default::default() });
                    if depth == 4 {
                        let style = std::sync::Arc::make_mut(&mut node.style);
                        match variant {
                            1 => style.box_.contain_layout = true,
                            2 => style.box_.overflow_x = Overflow::Hidden,
                            3 => style.box_.overflow_y = Overflow::Clip,
                            4 => style.box_.position = Position::Absolute,
                            5 => style.box_.position = Position::Fixed,
                            6 => style.box_.display = Display::None,
                            7 => style.box_.float = Float::Left,
                            8 | 9 => {
                                node.layout.line_cache.push(LayoutLine { y: 4.0,
                                    ascent: 0.25, height: if variant == 8 { 2.0 } else { 0.0 },
                                    ..Default::default() });
                            }
                            _ => {},
                        }
                    }
                    parent.children = vec![fallback, node];
                    node = parent;
                }
                let mut expected_visits = 0;
                let expected = original_baseline(&node, &mut expected_visits).map(f32::to_bits);
                BLOCK_BASELINE_SEARCH_WORK.with(|work| work.set([0; 2]));
                assert_eq!(find_last_in_flow_baseline(&node).map(f32::to_bits), expected,
                    "variant={variant}, height={height}");
                assert_eq!(BLOCK_BASELINE_SEARCH_WORK.with(|work| work.get()), [expected_visits, 0],
                    "visit/filter order must remain exact");
            }
        }
    }

    fn div_styles(root: &crate::WebCore) -> Vec<(u32, crate::types::Color)> {
        let mut pending = vec![root];
        let mut styles = Vec::new();
        while let Some(node) = pending.pop() {
            if node.tag == "div" { styles.push((node.node_id, node.style.text.color)); }
            pending.extend(node.children.iter().rev());
        }
        styles
    }

    #[test]
    fn thousand_nested_blocks_unwind_layout_depth_and_preserve_following_flow_on_resize() {
        let html = format!("<!doctype html><style>body{{margin:0}}div{{color:red}}\
            #after{{height:9px}}</style>{}x{}<section id=after></section>",
            "<div>".repeat(1000), "</div>".repeat(1000));
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html(&html, 900.0);
        let initial_styles = div_styles(&doc.root);
        assert_eq!(initial_styles.len(), 1000);
        assert_eq!(initial_styles[0].1, crate::types::Color::rgb(255, 0, 0));
        for width in [900.0, 640.0, 900.0] {
            let engine = renderer.layout_engine();
            engine.layout(&mut doc, width);
            assert_eq!(engine.layout_depth.get(), 0, "depth state must unwind after guarded descendants");
            let after = doc.get_box_by_id(doc.get_element_by_id("after").unwrap()).unwrap();
            assert!((after.layout.content_rect.w - width).abs() < 0.01);
            assert!((after.layout.content_rect.h - 9.0).abs() < 0.01,
                "a deeply nested preceding sibling must not leave later layout depth-guarded");
            // Cascade currently stops descending at MAX_CASCADE_DEPTH. This
            // layout regression checks preservation, not full-depth cascade.
            assert_eq!(div_styles(&doc.root), initial_styles,
                "layout must preserve all 1000 nodes and their existing styles");
        }
    }
}

fn apply_parent_text_decoration(run_style: &mut ComputedStyle, parent: &ComputedStyle) {
    let originates = run_style.box_.text_decoration.has_lines();
    crate::types::DecorationOrigin::stack_under(run_style, parent);
    // A run raised or lowered by `vertical-align` keeps the block's lines
    // on the block's baseline (css-text-decor-3 §2.1; WPT
    // `text-decoration-subelements-003`: a `<sup>` in a `<p>` inside an
    // underlined `<div>`).
    if run_style.box_.vertical_align != crate::types::VerticalAlign::Baseline {
        crate::types::DecorationOrigin::mark_outside_shift(run_style, originates);
    }
    run_style.box_.text_decoration.merge_lines_from(&parent.box_.text_decoration);
    run_style.box_.text_decoration_color = Some(parent.used_text_decoration_color());
    crate::types::DecorationOrigin::propagate_stroke(run_style, parent);
    if matches!(run_style.box_.text_decoration_style, TextDecorationStyle::Solid) {
        run_style.box_.text_decoration_style = parent.box_.text_decoration_style;
    }
    super::inline_layout::propagate_decoration_thickness(run_style, parent, originates);
}

fn propagate_text_decoration_to_inline_runs(engine: &LayoutEngine, node: &mut WebCore,
    parent: &ComputedStyle, font_px: f32) {
    // The block's lines reach this box's inline formatting context through
    // its anonymous inline box, whose font is this box's: an `auto`
    // thickness resolves here (css-text-decor-3 §2.1; WPT
    // `text-decoration-subelements-004`: an 80px blockquote's underline
    // under a 20px paragraph is the paragraph's).
    let paint = if node.layout.inline_runs.is_empty() {
        std::borrow::Cow::Borrowed(parent)
    } else { super::inline_layout::decorating_box_paint_style(engine, parent, font_px) };
    for run in &mut node.layout.inline_runs {
        apply_parent_text_decoration(&mut run.style, &paint);
    }
    let blockified_items = matches!(node.used_display(),
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid);
    for child in &mut node.children {
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            || child.is_atomic_inline_replaced()
            || (!blockified_items && (child.style.box_.float != Float::None
                || matches!(child.used_display(), Display::InlineBlock
                    | Display::InlineFlex | Display::InlineGrid | Display::InlineTable))) {
            continue;
        }
        let child_font_px = child.style.font_size_px(font_px, engine.root_font_px);
        // Each block child resolves the lines against its own font.
        propagate_text_decoration_to_inline_runs(engine, child, parent, child_font_px);
    }
}

pub(super) fn propagate_box_text_decoration(engine: &LayoutEngine, node: &mut WebCore, font_px: f32) {
    if let Some(source) = text_decoration_source(engine, &node.style, font_px) {
        propagate_text_decoration_to_inline_runs(engine, node, &source, font_px);
    }
}

/// CSS 2.1 §9.4.1: a table cell establishes a BFC, so its children's
/// block-start and block-end margins stay inside it (WPT css-ui
/// `outline-011`/`-019`). Kept out of `establishes_bfc`, whose other callers
/// (float avoidance, table sizing) treat cells through their own paths.
fn contains_child_margins_as_cell(node: &WebCore) -> bool {
    node.used_display() == Display::TableCell
}

/// Can top margin of this box collapse with its first child's top margin?
/// Mirrors C++ CanCollapseTopWithFirstChild.
pub(super) fn can_collapse_top_with_first_child(node: &WebCore, rbox: &ResolvedBox) -> bool {
    if node_establishes_bfc(node) || contains_child_margins_as_cell(node) {
        return false;
    }
    // The root element (<html>) is the initial containing block / BFC root
    if node.tag == "html" {
        return false;
    }
    if rbox.border_top > 0.0 {
        return false;
    }
    if rbox.padding_top > 0.0 {
        return false;
    }
    if !node.layout.line_cache.is_empty() {
        return false;
    }
    true
}

/// Can bottom margin of this box collapse with its last child's bottom margin?
/// Mirrors C++ CanCollapseBottomWithLastChild.
pub(super) fn can_collapse_bottom_with_last_child(node: &WebCore, rbox: &ResolvedBox) -> bool {
    bottom_collapse_with_last_child(node, rbox, true)
}

/// `check_min_height`: false asks whether only a non-zero `min-height`
/// keeps the last child's block-end margin from collapsing with this box's.
fn bottom_collapse_with_last_child(node: &WebCore, rbox: &ResolvedBox, check_min_height: bool) -> bool {
    if node_establishes_bfc(node) || contains_child_margins_as_cell(node) {
        return false;
    }
    // The root establishes a BFC (CSS 2.1 §8.3.1), so it contains its last
    // child's block-end margin: Chrome's `body{margin:10px}` over a 120px
    // child gives a 140px html, not 130px.
    if node.tag == "html" {
        return false;
    }
    if rbox.border_bottom > 0.0 {
        return false;
    }
    if rbox.padding_bottom > 0.0 {
        return false;
    }
    if rbox.content_height.is_some() {
        return false;
    }
    if check_min_height && !(node.style.box_.min_height.is_auto()
        || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0))) {
        return false;
    }
    if !node.layout.line_cache.is_empty() {
        return false;
    }
    true
}

/// css-box-4 §3.3: whether `margin-trim` trims the (block-start, block-end)
/// edges. The computed value is canonical (`block` for both sides).
pub(super) fn margin_trim_sides(value: &str) -> (bool, bool) {
    match value {
        "block" => (true, true),
        "block-start" => (true, false),
        "block-end" => (false, true),
        _ => (false, false),
    }
}

/// Can a laid-out box's last in-flow child's block-end margin collapse
/// through its block-end edge (the laid-out counterpart of
/// `can_collapse_bottom_with_last_child`)?
fn bottom_adjoins_last_child(node: &WebCore) -> bool {
    !node_establishes_bfc(node) && !contains_child_margins_as_cell(node)
        && node.layout.resolved_border_bottom == 0.0
        && node.layout.resolved_pad_bottom == 0.0
        && node.style.box_.height.is_auto()
        && (node.style.box_.min_height.is_auto()
            || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0)))
        && node.layout.line_cache.is_empty()
}

/// css-box-4 §3.3.1 at a trimmed block-end edge. The trimmed margins are the
/// last in-flow child's block-end margin and every margin collapsed with it:
/// those of the self-collapsing boxes after the last box with content, and
/// those inside that box that reach its block-end edge. Layout gave them
/// their ordinary positions, so the self-collapsing boxes move up to the
/// edge they now sit on: the border-box end of the last box with content
/// (whose descendants are visited the same way), or the content-box start.
/// Box sizes are unaffected; the caller drops the margin from its height.
fn trim_trailing_block_margins(node: &mut WebCore, paths: &[Vec<usize>], content_top: f32, depth: usize) {
    if depth > 64 {
        return;
    }
    let last_content = paths.iter()
        .rposition(|path| !margins_collapse_through_laid_out_block(grid_child_ref(node, path)));
    let mut edge = content_top;
    if let Some(index) = last_content {
        let last = grid_child_mut(node, &paths[index]);
        edge = last.layout.border_rect.bottom();
        if bottom_adjoins_last_child(last) {
            let inner = in_flow_block_child_paths(last);
            let top = last.layout.content_rect.y;
            trim_trailing_block_margins(last, &inner, top, depth + 1);
        }
    }
    let first_trailing = last_content.map_or(0, |index| index + 1);
    for path in &paths[first_trailing..] {
        place_collapsed_through_box(grid_child_mut(node, path), edge, depth);
    }
}

fn in_flow_block_child_paths(node: &WebCore) -> Vec<Vec<usize>> {
    collect_block_children(node).iter()
        .filter(|path| is_in_flow_block(grid_child_ref(node, path)))
        .map(|path| path.to_vec())
        .collect()
}

/// Puts a self-collapsing box, and the self-collapsing boxes inside it, at a
/// trimmed edge.
fn place_collapsed_through_box(node: &mut WebCore, y: f32, depth: usize) {
    let dy = y - node.layout.border_rect.y;
    if dy.abs() > 0.001 {
        shift_rects(node, 0.0, dy);
    }
    if depth > 64 {
        return;
    }
    for path in in_flow_block_child_paths(node) {
        place_collapsed_through_box(grid_child_mut(node, &path), y, depth + 1);
    }
}

/// Is this an "empty" block (no borders, padding, inline content, explicit height, in-flow children)?
/// Mirrors C++ IsEmptyBlock.
fn is_empty_block(node: &WebCore, rbox: &ResolvedBox) -> bool {
    if rbox.border_top != 0.0 || rbox.border_bottom != 0.0 {
        return false;
    }
    if rbox.padding_top != 0.0 || rbox.padding_bottom != 0.0 {
        return false;
    }
    if !node.layout.line_cache.is_empty() {
        return false;
    }
    if rbox.content_height.is_some_and(|height| height != 0.0) {
        return false;
    }
    if !(node.style.box_.min_height.is_auto()
        || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0))) {
        return false;
    }
    // Has in-flow block children?
    //
    // `effective_children`, not `children`: a shadow HOST has an empty light
    // tree and all its content in the shadow root. Asking `children` said
    // "empty block", so the host collapsed to zero height and its shadow
    // content was never laid out at all — shadow DOM rendered nothing.
    // ⛔ A float is not in-flow, so it normally cannot stop a box being
    // self-collapsing — but a box that ESTABLISHES a BFC is stretched to
    // contain its floats (§10.6.3), so its used height is not zero and §8.3.1
    // does not apply. Skipping floats unconditionally made a float-only
    // `overflow: hidden` container collapse its own top and bottom margins
    // together, which pushed its PARENT down by the container's bottom margin.
    let bfc = node_establishes_bfc(node);
    for child in node.effective_children() {
        if matches!(child.used_display(), Display::None) {
            continue;
        }
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        if !matches!(child.style.box_.float, Float::None) {
            if bfc {
                return false;
            } // the float gives this box height
            continue;
        }
        if !margins_collapse_through_laid_out_block(child) {
            return false;
        }
    }
    true
}

/// The box collapses through for its parent: it is self-collapsing and no
/// clearance separates its margins from the parent's (CSS 2.1 §8.3.1).
pub(super) fn margins_collapse_through_laid_out_block(node: &WebCore) -> bool {
    // CSS 2.1 §8.3.1: clearance inhibits collapsing, `clear` alone does
    // not: with no float to clear, `clear: both` empty blocks collapse
    // through (WPT CSS2 `margin-collapse-135`, `margin-collapse-clear-016`).
    !node.layout.has_clearance && margins_adjoin_through_laid_out_block(node)
}

/// The box's own top and bottom margins adjoin (CSS 2.1 §8.3.1): nothing in
/// it separates them. A box with clearance is still self-collapsing, its
/// margins collapse with the following siblings' (`margin-collapse-033`).
fn margins_adjoin_through_laid_out_block(node: &WebCore) -> bool {
    margins_adjoin_through_own_box(node) && in_flow_descendants_collapse_through(node)
}

/// Every in-flow box inside a zero-height box collapses through as well
/// (CSS 2.1 §8.3.1: "no in-flow children" that separate the margins). A
/// `height: 0` list item holding a line keeps its auto-height parent from
/// collapsing through, though the parent's own box is empty (WPT CSS2
/// `height-applies-to-010a`). Walked with an explicit stack: only chains of
/// zero-height boxes are visited.
fn in_flow_descendants_collapse_through(node: &WebCore) -> bool {
    let mut pending: Vec<&WebCore> = vec![node];
    while let Some(parent) = pending.pop() {
        for child in parent.effective_children() {
            if child.is_text_node() || matches!(child.used_display(), Display::None)
                || matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
                || child.style.box_.float != Float::None { continue; }
            if child.layout.has_clearance || !margins_adjoin_through_own_box(child) { return false; }
            pending.push(child);
        }
    }
    true
}

/// The box itself holds nothing between its margins: no height, padding,
/// border or line box (its in-flow children aside).
fn margins_adjoin_through_own_box(node: &WebCore) -> bool {
    !node_establishes_bfc(node)
        // A percentage height is `auto` against an indefinite containing
        // block, or resolved to zero here (`border_rect.h` below): either way
        // the box collapses through (WPT CSS2
        // `margin-collapse-through-percentage-height-block`).
        && (node.style.box_.height.is_auto() || matches!(node.style.box_.height,
            CssLength::Zero | CssLength::Px(0.0) | CssLength::Percent(_)))
        && (node.style.box_.min_height.is_auto() || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0)))
        && node.layout.border_rect.h == 0.0
        && node.layout.resolved_pad_top == 0.0
        && node.layout.resolved_pad_bottom == 0.0
        && node.layout.resolved_border_top == 0.0
        && node.layout.resolved_border_bottom == 0.0
        && node.layout.line_cache.is_empty()
}

pub(super) struct AdjoiningBlockPlacement {
    pub physical_y: f32,
    pub flow_y: f32,
    pub top: CollapsedMarginGroup,
    pub bottom: CollapsedMarginGroup,
    pub pending: CollapsedMarginGroup,
    pub through: bool,
}

pub(super) fn adjoining_block_placement(
    child: &WebCore, cursor: f32, previous: CollapsedMarginGroup, parent_top_adjoins: bool,
) -> AdjoiningBlockPlacement {
    trimmed_adjoining_block_placement(child, cursor, previous, parent_top_adjoins, false)
}

/// `trim_top`: the child's block-start margin adjoins a block-start edge
/// trimmed by `margin-trim`, so it and every margin collapsed with it
/// (descendants', and a self-collapsing child's block-end margin) are zero.
fn trimmed_adjoining_block_placement(
    child: &WebCore, cursor: f32, previous: CollapsedMarginGroup, parent_top_adjoins: bool,
    trim_top: bool,
) -> AdjoiningBlockPlacement {
    // A self-collapsing box with clearance keeps collapsing with the
    // following siblings' margins (CSS 2.1 §8.3.1); the block pass keeps the
    // result out of the parent's bottom margin (`clearance_through`; WPT
    // CSS2 `margin-collapse-033`, `margin-collapse-clear-012`). Only its
    // parent treats it as not collapsing through.
    let through = margins_adjoin_through_laid_out_block(child);
    let own_top = if trim_top { CollapsedMarginGroup::default() } else { child.layout.collapsed_margin_top_group() };
    let top = if through && !trim_top { own_top.adjoining(child.layout.collapsed_margin_bottom_group()) } else { own_top };
    let bottom = if through { CollapsedMarginGroup::default() } else { child.layout.collapsed_margin_bottom_group() };
    let pending = if through { previous.adjoining(top) } else { bottom };
    let flow_y = if parent_top_adjoins {
        if through { pending.value() } else { 0.0 }
    } else { cursor + previous.adjoining(top).value() - previous.value() };
    let physical_y = if parent_top_adjoins { 0.0 }
        else { cursor + previous.adjoining(own_top).value() - previous.value() };
    AdjoiningBlockPlacement { physical_y, flow_y, top, bottom, pending, through }
}

// ─── Shrink-to-fit intrinsic width ────────────────────────────────────────────

/// Compute the intrinsic (max-content) width of a box that was laid out at a
/// larger containing width.  Mirrors C++ ComputeIntrinsicWidth.
pub fn compute_intrinsic_width(node: &WebCore) -> f32 {
    let cached = node.layout.cached_intrinsic_w.get();
    if !cached.is_nan() {
        return cached;
    }
    let result = compute_intrinsic_width_inner(node);
    node.layout.cached_intrinsic_w.set(result);
    result
}

fn compute_intrinsic_width_inner(node: &WebCore) -> f32 {
    // If the box has a fixed width, that IS its intrinsic width (min and max).
    // (In a more complete engine we'd distinguish min-content vs max-content,
    // but for now max-content is what matters for 'Auto' tracks).
    if let crate::types::CssLength::Px(px) = node.style.box_.width {
        if px >= 0.0 {
            return px;
        }
    }

    // For row-direction flex containers, the intrinsic width is the SUM of all
    // flex items' intrinsic widths (+ padding/border/margin), not the max of their
    // laid-out margin_rect positions (which reflect the container width, not content).
    let is_row_flex = matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        && matches!(
            node.style.layout.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
    if is_row_flex {
        let mut total = 0.0f32;
        for ch in node.effective_children() {
            if matches!(ch.used_display(), Display::None) {
                continue;
            }
            if matches!(ch.style.box_.position, Position::Absolute | Position::Fixed) {
                continue;
            }
            if ch.tag == "#text" && ch.text.chars().all(|c| c.is_ascii_whitespace()) {
                continue;
            }
            let child_w = compute_intrinsic_width(ch)
                + ch.layout.resolved_pad_left
                + ch.layout.resolved_pad_right
                + ch.layout.resolved_border_left
                + ch.layout.resolved_border_right
                + ch.layout.resolved_margin_left
                + ch.layout.resolved_margin_right;
            total += child_w;
        }
        return if total > 0.0 { total + 1.0 } else { total };
    }

    let origin = node.layout.content_rect.x;
    let mut w = 0.0f32;
    // Inline line widths — use line.width (raw content width) directly.
    // line.x includes the text-align offset (e.g. centred text shifts line.x right by
    // (avail_w − text_w) / 2), so line.x + line.width − origin would over-report the
    // intrinsic width for centred/right-aligned content.
    for line in &node.layout.line_cache {
        if line.width > w {
            w = line.width;
        }
    }
    // In a flex/grid formatting context, children are positioned by flex/grid layout
    // (not stacked vertically), so use their actual margin_rect extents for all children.
    let is_flex_or_grid = matches!(
        node.used_display(),
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );

    // Children — the EFFECTIVE ones, so a shadow host measures its shadow
    // tree rather than its (empty) light tree.
    for ch in node.effective_children() {
        if matches!(ch.used_display(), Display::None) {
            continue;
        }
        if matches!(ch.style.box_.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        // Inline-display children: measure text nodes and inline elements that were
        // laid out as standalone flex/grid items. Regular inline content is in line_cache.
        if !is_flex_or_grid && matches!(ch.used_display(), Display::Inline) {
            if ch.is_text_node() && !ch.layout.line_cache.is_empty() {
                // Text node flex child: its intrinsic width is its own line widths
                let cw = compute_intrinsic_width(ch);
                let total = cw
                    + ch.layout.resolved_pad_left
                    + ch.layout.resolved_pad_right
                    + ch.layout.resolved_border_left
                    + ch.layout.resolved_border_right
                    + ch.layout.resolved_margin_left
                    + ch.layout.resolved_margin_right;
                if total > w {
                    w = total;
                }
            } else if !ch.is_text_node() && node.layout.line_cache.is_empty() {
                // In a block context with mixed block/inline children, line_cache is
                // empty so inline children aren't captured there.  Recurse to get
                // their intrinsic width (e.g. <a> wrapping an <img width=200>).
                let cw = compute_intrinsic_width(ch);
                let total = cw
                    + ch.layout.resolved_pad_left
                    + ch.layout.resolved_pad_right
                    + ch.layout.resolved_border_left
                    + ch.layout.resolved_border_right
                    + ch.layout.resolved_margin_left
                    + ch.layout.resolved_margin_right;
                if total > w {
                    w = total;
                }
            }
            // When line_cache IS populated, non-text inline elements are already
            // captured there. Their margin_rect.x is stale after shift_rects, so skip.
            continue;
        }
        // Block children with auto width: their marginRect is inflated to containing width.
        // Recurse to get real content width.
        // Floated children are positioned by the float algorithm (not stacked
        // vertically), so use their laid-out right edge for intrinsic width.
        if !matches!(ch.style.box_.float, Float::None) {
            let right = (ch.layout.margin_rect.x - origin) + ch.layout.margin_rect.w;
            if right > w {
                w = right;
            }
            continue;
        }
        // Container children with auto or percentage width: their margin_rect
        // is inflated to the containing width during layout, so recurse to get the
        // real intrinsic content width. Percentage widths resolve to the container
        // width during layout, which doesn't reflect intrinsic content width.
        let is_fluid_width_container = (ch.style.box_.width.is_auto()
            || ch.style.box_.width.has_percentage())
            && matches!(
                ch.used_display(),
                Display::Block
                    | Display::ListItem
                    | Display::Flex
                    | Display::InlineFlex
                    | Display::Grid
                    | Display::InlineGrid
            );
        if is_fluid_width_container {
            let child_content = compute_intrinsic_width(ch);
            let total = child_content
                + ch.layout.resolved_pad_left
                + ch.layout.resolved_pad_right
                + ch.layout.resolved_border_left
                + ch.layout.resolved_border_right
                + ch.layout.resolved_margin_left
                + ch.layout.resolved_margin_right;
            if total > w {
                w = total;
            }
        } else {
            // Skip whitespace-only text nodes in flex/grid containers — they are not
            // laid out as flex items and their margin_rect accumulates stale position
            // offsets across re-renders (via shift_rects), producing spuriously large widths.
            if is_flex_or_grid
                && ch.is_text_node()
                && ch.text.chars().all(|c| c.is_ascii_whitespace())
            {
                continue;
            }
            // InlineBlock/InlineFlex/InlineGrid children inside inline flow are already
            // captured as Atomic items in the parent's line_cache widths.  Their
            // margin_rect.x includes text-align centering offsets which would inflate
            // the intrinsic width.  Skip them when line_cache is non-empty.
            if !node.layout.line_cache.is_empty()
                && matches!(
                    ch.used_display(),
                    Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable
                )
            {
                continue;
            }
            // Fixed-width or non-block child. Avoid counting auto margins (e.g. `margin: 0 auto`
            // on a centered image): those expand to the container width during layout but are
            // not part of the element's intrinsic size.
            let has_auto_h_margin =
                ch.style.spacing.margin_left.is_auto() || ch.style.spacing.margin_right.is_auto();
            let rw = if has_auto_h_margin {
                // Content + padding + border + any non-auto margins.
                ch.layout.content_rect.w
                    + ch.layout.resolved_pad_left
                    + ch.layout.resolved_pad_right
                    + ch.layout.resolved_border_left
                    + ch.layout.resolved_border_right
                    + (if ch.style.spacing.margin_left.is_auto() {
                        0.0
                    } else {
                        ch.layout.resolved_margin_left
                    })
                    + (if ch.style.spacing.margin_right.is_auto() {
                        0.0
                    } else {
                        ch.layout.resolved_margin_right
                    })
            } else {
                (ch.layout.margin_rect.x - origin) + ch.layout.margin_rect.w
            };
            if rw > w {
                w = rw;
            }
        }
    }
    // Add 1px epsilon to prevent floating-point rounding from causing spurious wraps
    // when the layout re-runs at exactly the measured width.
    if w > 0.0 { w + 1.0 } else { w }
}

// ─── Apply relative offset ────────────────────────────────────────────────────

// CSS Align treats flow content as one subject; overflow stays reachable.
pub(super) fn align_flow_content(node: &mut WebCore, natural_h: f32, content_h: f32) {
    if node.style.text.writing_mode != WritingMode::HorizontalTB { return; }
    let spare = (content_h - natural_h).max(0.0);
    let offset = match node.style.layout.align_content {
        AlignContent::Center | AlignContent::SpaceAround | AlignContent::SpaceEvenly => spare / 2.0,
        AlignContent::FlexEnd => spare,
        _ => 0.0,
    };
    if offset != 0.0 {
        for child in node.effective_children_mut() {
            if !matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
                shift_rects(child, 0.0, offset);
            }
        }
        for line in &mut node.layout.line_cache { line.y += offset; }
        if let Some(geometry) = node.layout.multicol.as_deref_mut()
            && let Some(bounds) = geometry.inline_bounds.as_mut() {
            bounds.y += offset;
        }
    }
}

/// Apply position:relative offset to a node's rects after layout.
/// Mirrors C++ ApplyRelativeOffset.
pub fn apply_relative_offset(
    engine: &LayoutEngine,
    node: &mut WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) {
    let (dx, dy) = relative_offset(engine, node, font_px, containing_w, root_font_px);
    if dx != 0.0 || dy != 0.0 {
        shift_rects(node, dx, dy);
    }
}

/// [`apply_relative_offset`] with the containing block's definite height,
/// the basis of percentage `top`/`bottom`. With no definite height a
/// percentage (or a `calc()` that holds one) behaves as `auto`
/// (CSS 2.1 §9.3.2, css-position-3 §3.1).
pub fn apply_relative_offset_in(
    engine: &LayoutEngine,
    node: &mut WebCore,
    font_px: f32,
    containing_w: f32,
    containing_h: Option<f32>,
    cb_rtl: bool,
    root_font_px: f32,
) {
    let (dx, dy) = relative_offset_in(engine, node, font_px, containing_w, containing_h, cb_rtl, root_font_px);
    if dx != 0.0 || dy != 0.0 {
        shift_rects(node, dx, dy);
    }
}

pub(super) fn relative_offset_in(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    containing_w: f32,
    containing_h: Option<f32>,
    cb_rtl: bool,
    root_font_px: f32,
) -> (f32, f32) {
    // The box's own font metrics resolve `ex`/`ch` insets (WPT CSS2
    // `max-height-080`: `bottom: 1ex` in a 20px Ahem box is 16px).
    relative_insets(&node.style, containing_w, containing_h, cb_rtl,
        |len, basis| engine.res_len_for_style(&node.style, len, font_px, basis, root_font_px))
}

/// The used offset of a `position: relative` box (CSS 2.1 §9.4.3,
/// css-position-3 §3.4), with `res` resolving an inset against its basis.
/// Layout and paint (`display_list_builder::inline_relative_visual_offset`,
/// which moves a relative inline's text) share it, so the two agree.
pub(crate) fn relative_insets(
    style: &crate::types::ComputedStyle,
    containing_w: f32,
    containing_h: Option<f32>,
    cb_rtl: bool,
    res: impl Fn(&CssLength, f32) -> f32,
) -> (f32, f32) {
    if !matches!(style.box_.position, Position::Relative) {
        return (0.0, 0.0);
    }
    // CSS 2.1 §9.4.3: with neither `left` nor `right` auto, `right` wins
    // when the containing block is right-to-left (WPT CSS2
    // `relpos-calcs-005/006/007`, `position-relative-010`). In general the
    // inset on the containing block's start side of each axis wins
    // (css-position-3 §3.3): in a vertical-rl block that is `right` (the
    // block-start side), and `bottom` when its inline start is the bottom
    // edge (WPT css-writing-modes `overconstrained-rel-pos-*`). The box's
    // parent is its containing block.
    let cb_mode = style.box_parent_writing_mode;
    let (right_wins, bottom_wins) = match cb_mode {
        WritingMode::HorizontalTB => (cb_rtl, false),
        _ => {
            let direction = if cb_rtl { Direction::RTL } else { Direction::LTR };
            (matches!(cb_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL),
                inline_start_side(cb_mode, direction) == PhysicalSide::Bottom)
        }
    };
    let (left, right) = (&style.box_.left, &style.box_.right);
    let dx = if !left.is_auto() && !(right_wins && !right.is_auto()) {
        res(left, containing_w)
    } else if !right.is_auto() {
        -res(right, containing_w)
    } else {
        0.0
    };
    // A percentage inset against an indefinite height computes to `auto`.
    let usable = |len: &CssLength| !len.is_auto() && (containing_h.is_some() || !len.has_percentage());
    let basis = containing_h.unwrap_or(0.0);
    let dy = if usable(&style.box_.top) && !(bottom_wins && usable(&style.box_.bottom)) {
        res(&style.box_.top, basis)
    } else if usable(&style.box_.bottom) {
        -res(&style.box_.bottom, basis)
    } else {
        0.0
    };
    (dx, dy)
}

pub(super) fn relative_offset(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> (f32, f32) {
    if !matches!(node.style.box_.position, Position::Relative) {
        return (0.0, 0.0);
    }
    // CSS 2.1 §9.4.3: `right` wins over `left` in a right-to-left
    // containing block. Callers without it use the box's own direction;
    // `relative_offset_in` takes the containing block's.
    let res = |len: &CssLength| engine.res_len_for_style(&node.style, len, font_px, containing_w, root_font_px);
    let (left, right) = (&node.style.box_.left, &node.style.box_.right);
    let right_wins = !right.is_auto() && node.style.text.direction == Direction::RTL;
    let dx = if !left.is_auto() && !right_wins {
        res(left)
    } else if !right.is_auto() {
        -res(right)
    } else {
        0.0
    };
    let dy = if !node.style.box_.top.is_auto() {
        res(&node.style.box_.top)
    } else if !node.style.box_.bottom.is_auto() {
        -res(&node.style.box_.bottom)
    } else {
        0.0
    };
    (dx, dy)
}

pub(crate) fn find_last_in_flow_baseline(node: &WebCore) -> Option<f32> {
    if let Some(y) = control_last_baseline(node) { return Some(y); }
    find_in_flow_baseline_shallow(node, 0)
}

/// A horizontal form control's last baseline is its one text line's, which
/// its layout stored (`inline_layout::control_baseline_y`), as for its first
/// (`flex::first_baseline_offset`; Chrome 154: a text input in a `last
/// baseline` grid or flex line sits on its text line).
fn control_last_baseline(node: &WebCore) -> Option<f32> {
    (node.style.text.writing_mode == WritingMode::HorizontalTB
        && crate::layout::inline_layout::has_control_baseline(node)).then_some(node.layout.baseline)
}

/// `find_last_in_flow_baseline` for a scroll container taking part in grid
/// or flex alignment: as if in its initial scroll position, its own
/// overflow does not hide its content's last baseline (css-align-3 §9.1;
/// WPT `grid-align-baseline-overflow-001`). Containment still does.
pub(crate) fn find_last_in_flow_baseline_unscrolled(node: &WebCore) -> Option<f32> {
    if node.has_layout_containment() { return None; }
    if let Some(y) = control_last_baseline(node) { return Some(y); }
    if let Some(y) = crate::layout::grid::grid_container_baseline(node, true) { return y; }
    if let Some(y) = crate::layout::flex::flex_container_baseline(node, true) { return Some(y); }
    if let Some(y) = crate::layout::table::table_container_baseline(node, true) { return Some(y); }
    if let Some(last_line) = last_visible_line(node) && last_line.height > 0.0 {
        return Some(last_line.y + last_line.ascent);
    }
    node.effective_children().iter().enumerate().rev()
        .filter(|(index, child)| in_flow_baseline_child(child) && !is_rendered_legend_child(node, *index))
        .find_map(|(_, child)| find_in_flow_baseline_shallow(child, 1))
}

/// The line a box's last baseline comes from: its last line, or the line
/// that took a `line-clamp` (its own or an ancestor's): the lines after it
/// are content after the clamp point, which has no baseline (css-overflow-4
/// §5.4; WPT css-grid `grid-align-baseline-line-clamp-001`…`-003`: the
/// third line of a wrapped or nested block aligns a `last baseline` item).
/// A box whose clamp point lies in a descendant block has its last visible
/// line there, not among its own earlier lines.
pub(super) fn last_visible_line(node: &WebCore) -> Option<&crate::types::LayoutLine> {
    if node.layout.clamped_descendant_line() { return None; }
    node.layout.line_cache.iter().find(|line| line.has_clamped_continuation)
        .or(node.layout.line_cache.last())
}

/// A horizontal multicol container's first (highest first line over its
/// columns) or last (lowest last line) baseline, in document y: `None` for
/// other boxes, `Some(None)` for a container without baselines (Chrome 154;
/// WPT css-multicol `baseline-002`: the second column's first line sits
/// above the first column's, which follows a block; css-grid
/// `grid-align-baseline-multicol-001`: the tallest column ends lowest).
pub(crate) fn multicol_baseline(node: &WebCore, last: bool) -> Option<Option<f32>> {
    if !establishes_column_context(&node.style) || node.style.text.writing_mode != WritingMode::HorizontalTB
        || node.has_layout_containment()
    {
        return None;
    }
    let pick = |best: Option<f32>, y: f32| Some(best.map_or(y, |b| if last { b.max(y) } else { b.min(y) }));
    // The lines the columns hold are the container's own, or those of the
    // wrapper it sees through (`distribution_path`).
    let target = child_at(node, &distribution_path(node));
    // Lines placed across columns (the container's own, a seen-through
    // wrapper's, or a split paragraph's) are compared all together.
    let lines = |node: &WebCore| node.layout.line_cache.iter().any(|line| line.height > 0.0).then(||
        node.layout.line_cache.iter().filter(|line| line.height > 0.0)
            .map(|line| line.y + line.ascent).fold(None, pick)).flatten();
    if let Some(y) = lines(target) {
        return Some(Some(y));
    }
    Some(target.effective_children().iter().filter(|child| in_flow_baseline_child(child))
        .filter_map(|child| lines(child).or_else(|| if last { find_in_flow_baseline_shallow(child, 1) } else {
            crate::layout::flex::first_baseline_offset(child).map(|offset| offset + child.layout.margin_rect.y)
        }))
        .fold(None, pick))
}

#[inline]
fn local_in_flow_baseline(node: &WebCore) -> std::ops::ControlFlow<Option<f32>> {
    #[cfg(test)]
    {
        crate::frame::inset_animation_work_tests::record("last-baseline-visit", node.node_id);
        BLOCK_BASELINE_SEARCH_WORK.with(|work| {
            let mut value = work.get(); value[0] += 1; work.set(value);
        });
    }
    // Layout containment prevents descendant baselines from escaping the box.
    if node.has_layout_containment()
        || !matches!(node.style.box_.overflow_x, Overflow::Visible)
        || !matches!(node.style.box_.overflow_y, Overflow::Visible)
    {
        return std::ops::ControlFlow::Break(None);
    }
    // A `layout()` box's one baseline is its callback's (css-layout-api-1
    // §6.2.2).
    if crate::layout::custom::layout_name(node) != 0
        && let Some(baseline) = crate::layout::custom::callback_baseline(node)
    {
        return std::ops::ControlFlow::Break(baseline.map(|offset| offset + node.layout.margin_rect.y));
    }
    // A grid container's last baseline follows grid order (css-grid-1 §10.10).
    if let Some(y) = crate::layout::grid::grid_container_baseline(node, true) {
        return std::ops::ControlFlow::Break(y);
    }
    // A flex container's comes from its last flex line (css-flexbox-1 §8.5).
    if let Some(y) = crate::layout::flex::flex_container_baseline(node, true) {
        return std::ops::ControlFlow::Break(Some(y));
    }
    // A table's is its last row's (css-align-3 §9.1).
    if let Some(y) = crate::layout::table::table_container_baseline(node, true) {
        return std::ops::ControlFlow::Break(Some(y));
    }
    // A multicol container's last baseline is the lowest last baseline over
    // its columns and spanners, not its last column's (Chrome 154; WPT
    // css-grid `grid-align-baseline-multicol-001`: a 30px-font middle
    // column ends below the 20px-font last column).
    if let Some(lowest) = multicol_baseline(node, true) {
        return std::ops::ControlFlow::Break(lowest);
    }
    if let Some(last_line) = last_visible_line(node) {
        if last_line.height > 0.0 {
            return std::ops::ControlFlow::Break(Some(last_line.y + last_line.ascent));
        }
    }
    let reuse = true;
    #[cfg(test)]
    let reuse = reuse && !BLOCK_REPEAT_BASELINE_SEARCH.with(|flag| flag.get());
    if reuse && BASELINE_ABSENCE.with(|cell| {
        cell.borrow().as_ref().is_some_and(|cache| cache.enabled
            && cache.nodes.get(&(node as *const WebCore as usize, node.node_id))
                .is_some_and(|style| std::sync::Arc::ptr_eq(style, &node.style)))
    }) {
        #[cfg(test)]
        BLOCK_BASELINE_SEARCH_WORK.with(|work| {
            let mut value = work.get(); value[1] += 1; work.set(value);
        });
        return std::ops::ControlFlow::Break(None);
    }
    std::ops::ControlFlow::Continue(())
}

#[inline]
fn in_flow_baseline_child(child: &WebCore) -> bool {
    child.style.box_.position != Position::Absolute
        && child.style.box_.position != Position::Fixed
        // Content after a clamp point has no baseline (css-overflow-4 §5.4).
        && !child.layout.clamp_hidden
        && !matches!(child.used_display(), Display::None)
        && matches!(child.style.box_.float, Float::None)
        // A table child gives its block container no last baseline: an
        // inline-block holding only a table (or a block with one) has no
        // in-flow line box and takes its bottom margin edge (CSS 2.1
        // §10.8.1; Chrome 154, where a 100px inline-block around a table
        // with a text cell sits with its bottom on the baseline; WPT
        // css-position `position-relative-table-*`). A table that is the
        // searched box itself keeps its last row's baseline
        // (`local_in_flow_baseline`, css-align-3 §9.1).
        && child.used_display() != Display::Table
}

fn find_in_flow_baseline_shallow(node: &WebCore, depth: usize) -> Option<f32> {
    if let std::ops::ControlFlow::Break(result) = local_in_flow_baseline(node) {
        return result;
    }
    // Keep common shallow searches allocation-free, but do not add unbounded
    // recursion on top of the block layout stack. No descendant is truncated.
    if depth >= 8 {
        return find_in_flow_baseline_descendants(node);
    }
    for (index, child) in node.effective_children().iter().enumerate().rev() {
        if !in_flow_baseline_child(child) || is_rendered_legend_child(node, index) { continue; }
        if let Some(b) = find_in_flow_baseline_shallow(child, depth + 1) {
            return Some(b);
        }
    }
    None
}

/// A fieldset's rendered legend sits in its border, above the content
/// whose last line gives the last baseline, wherever it is in the DOM (HTML
/// §15.3.13; WPT `grid-align-baseline-fieldset-001`: a trailing `<legend>`
/// does not make the fieldset's last baseline).
fn is_rendered_legend_child(node: &WebCore, index: usize) -> bool {
    node.tag == "fieldset" && node.effective_children().get(index).is_some_and(|child| child.tag == "legend")
        && is_rendered_legend(node, &[index])
}

fn find_in_flow_baseline_descendants(node: &WebCore) -> Option<f32> {
    let mut children = node.effective_children().iter().rev();
    let mut pending = Vec::new();
    loop {
        if let Some(child) = children.find(|child| in_flow_baseline_child(child)) {
            match local_in_flow_baseline(child) {
                std::ops::ControlFlow::Break(Some(baseline)) => return Some(baseline),
                std::ops::ControlFlow::Break(None) => {},
                std::ops::ControlFlow::Continue(()) => {
                    let descendants = child.effective_children().iter().rev();
                    // Single-child chains need no heap-backed traversal stack.
                    if children.len() > 0 { pending.push(children); }
                    children = descendants;
                }
            }
        } else if let Some(parent) = pending.pop() {
            children = parent;
        } else {
            return None;
        }
    }
}

// ─── Build box rects and cache resolved values ────────────────────────────────

/// Set node rects from rbox and geometry.
/// Mirrors C++ BuildBoxRects.
pub fn build_box_rects(
    node: &mut WebCore,
    rbox: &ResolvedBox,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
    margin_left: f32,
    margin_right: f32,
) {
    // Block fragments belong to the multicol pass that split this box
    // (`layout_columns`); a fresh block layout is whole again.
    if matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem) {
        node.layout.box_fragments.clear();
    }
    node.layout.clear_transform_fragments();
    node.layout.clear_inline_wrapper_column_fragments();
    node.layout.content_rect = Rect::new(content_x, content_y, content_w, content_h);
    node.layout.padding_rect = Rect::new(
        content_x - rbox.padding_left,
        content_y - rbox.padding_top,
        content_w + rbox.padding_left + rbox.padding_right,
        content_h + rbox.padding_top + rbox.padding_bottom,
    );
    node.layout.border_rect = Rect::new(
        node.layout.padding_rect.x - rbox.border_left,
        node.layout.padding_rect.y - rbox.border_top,
        node.layout.padding_rect.w + rbox.border_left + rbox.border_right,
        node.layout.padding_rect.h + rbox.border_top + rbox.border_bottom,
    );
    // Negative margins reduce the outer size; the border box independently
    // retains the painted extent. Keeping its width at the margin origin
    // manufactures overflow on full-bleed and negative-margin float layouts.
    let mr_w = (node.layout.border_rect.w + margin_left + margin_right).max(0.0);
    let mr_h = (node.layout.border_rect.h + rbox.margin_top + rbox.margin_bottom)
        .max(node.layout.border_rect.h);
    node.layout.margin_rect = Rect::new(
        node.layout.border_rect.x - margin_left,
        node.layout.border_rect.y - rbox.margin_top,
        mr_w,
        mr_h,
    );
    let key = (node as *const WebCore as usize, node.node_id);
    // A rebuilt box may have changed its children since an earlier measurement.
    BASELINE_ABSENCE.with(|cell| {
        if let Some(cache) = cell.borrow_mut().as_mut() { cache.nodes.remove(&key); }
    });
    let genuine_baseline = if node.skips_contents() { None }
        else { find_last_in_flow_baseline(node) };
    // Absence is translation invariant. Positive baselines deliberately retain
    // the original current-line calculation: (y + dy) + ascent need not equal
    // (y + ascent) + dy in f32. Synthetic id-zero fragments are not retained.
    if genuine_baseline.is_none() && !node.skips_contents() && node.node_id != 0
        && matches!(node.used_display(), Display::Block | Display::FlowRoot)
    {
        BASELINE_ABSENCE.with(|cell| {
            if let Some(cache) = cell.borrow_mut().as_mut() && cache.enabled {
                if cache.nodes.len() >= 8192 { cache.nodes.clear(); }
                cache.nodes.insert(key, node.style.clone());
            }
        });
    }
    node.layout.baseline = if node.skips_contents() {
        content_y + content_h
    } else {
        genuine_baseline.unwrap_or_else(|| {
            if node.used_display() == Display::InlineBlock {
                node.layout.border_rect.bottom() + rbox.margin_bottom
            } else {
                content_y + content_h
            }
        })
    };

    // Cache resolved values
    node.layout.resolved_margin_top = rbox.margin_top;
    node.layout.resolved_margin_right = margin_right;
    node.layout.resolved_margin_bottom = rbox.margin_bottom;
    node.layout.resolved_margin_left = margin_left;
    node.layout.resolved_border_top = rbox.border_top;
    node.layout.resolved_border_right = rbox.border_right;
    node.layout.resolved_border_bottom = rbox.border_bottom;
    node.layout.resolved_border_left = rbox.border_left;
    node.layout.resolved_pad_top = rbox.padding_top;
    node.layout.resolved_pad_right = rbox.padding_right;
    node.layout.resolved_pad_bottom = rbox.padding_bottom;
    node.layout.resolved_pad_left = rbox.padding_left;
    node.layout.resolved_content_width = content_w;
    // Formatting contexts and early-return formatters retain their own margins.
    // Ordinary block flow refines these with adjoining descendant margins later.
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
}

fn finish_scroll_extents(
    engine: &LayoutEngine,
    node: &mut WebCore,
    origin: (f32, f32),
    scrollport: (f32, f32),
    flow: (f32, f32),
) {
    // `flow.1` is the natural in-flow height; the scrollport floors it.
    super::settle_scroll_extents(engine, node, origin, scrollport, flow.0, flow.1);
}

// ─── Block formatting context layout ─────────────────────────────────────────

#[derive(Clone, Copy)]
pub(super) struct OutsideMarkerPlacement {
    border: Rect,
    line_y: f32,
    line_height: f32,
    /// The first line's baseline below its top, when the item has a line.
    line_ascent: Option<f32>,
    rtl: bool,
    /// A vertical item: the physical x of its first line's baseline (if it
    /// has a line) and whether inline-start is the bottom edge.
    vertical: Option<(Option<f32>, bool)>,
}

pub(super) fn outside_marker_placement(node: &WebCore, font_px: f32, root_font_px: f32) -> Option<OutsideMarkerPlacement> {
    if !node.used_list_item()
        || node.style.used_list_style_position() != ListStylePosition::Outside
    { return None; }
    // Outside markers belong to the principal border box, not the nearest
    // positioned ancestor or an inline static-position slot.
    let first_line = list_item_first_line(node);
    let (line_y, line_h) = first_line
        .map(|line| (line.1, line.2))
        .unwrap_or((node.layout.content_rect.y,
            node.style.font.line_height.resolve(font_px, font_px, root_font_px)));
    let line_ascent = first_line.map(|line| line.3);
    let rtl = node.style.text.direction == Direction::RTL;
    let mode = node.style.text.writing_mode;
    let vertical = (mode != WritingMode::HorizontalTB).then(||
        (super::inline_layout::vertical_first_line_baseline_x(node), (mode == WritingMode::SidewaysLR) != rtl));
    Some(OutsideMarkerPlacement { border: node.layout.border_rect, line_y,
        line_height: line_h, line_ascent, rtl, vertical })
}

/// The list item's first line box as (x, y, height, ascent): its own first
/// line, else the first one in its in-flow descendants (css-lists-3 §3.1:
/// an outside marker aligns with the first line box, wherever it lies; WPT
/// `list-marker-alignment`: a `<p>` first child). Markers, floats and
/// out-of-flow boxes do not hold it.
pub(crate) fn list_item_first_line(node: &WebCore) -> Option<(f32, f32, f32, f32)> {
    fn search(node: &WebCore, depth: usize) -> Option<(f32, f32, f32, f32)> {
        if let Some(line) = node.layout.line_cache.first() {
            return Some((line.x, line.y, line.height, line.ascent));
        }
        if depth > 64 || node.is_atomic_inline_replaced() { return None; }
        node.children.iter().filter(|child| child.tag != "::marker" && !child.is_text_node()
            && child.used_display() != Display::None
            && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && child.style.box_.float == Float::None)
            .find_map(|child| search(child, depth + 1))
    }
    search(node, 0)
}

impl OutsideMarkerPlacement {
    pub(super) fn place(self, marker: &mut WebCore) -> bool {
        if marker.tag != "::marker" { return false; }
        if let Some((line_x, start_is_bottom)) = self.vertical {
            // css-lists-3 §3.1 in a vertical item: on the inline-start side
            // of the border box, baseline on the first line's (Chrome 154).
            let margin = marker.layout.margin_rect;
            let own = super::inline_layout::vertical_first_line_baseline_x(marker)
                .unwrap_or(margin.x + margin.w / 2.0);
            let line_x = line_x.unwrap_or(self.border.x + self.border.w / 2.0);
            let y = if start_is_bottom { self.border.bottom() } else { self.border.y - margin.h };
            shift_rects(marker, line_x - own, y - margin.y);
            return true;
        }
        let x = if self.rtl { self.border.right() }
            else { self.border.x - marker.layout.margin_rect.w };
        // css-lists-3 §3.1: the marker's baseline aligns with the first
        // line's; a marker without lines centres on it.
        let marker_baseline = marker.layout.line_cache.first()
            .map(|line| line.y + line.ascent - marker.layout.margin_rect.y);
        let y = match (self.line_ascent, marker_baseline) {
            (Some(ascent), Some(baseline)) => self.line_y + ascent - baseline,
            _ => self.line_y + (self.line_height - marker.layout.margin_rect.h) / 2.0,
        };
        let dx = x - marker.layout.margin_rect.x;
        let dy = y - marker.layout.margin_rect.y;
        shift_rects(marker, dx, dy);
        true
    }
}

/// Whether a list item paints an outside marker: a counter style or image
/// that `::marker { content: none }` does not suppress.
fn outside_marker_paints(node: &WebCore) -> bool {
    node.used_list_item()
        && node.style.used_list_style_position() == ListStylePosition::Outside
        && (node.style.text.list_style_type != ListStyleType::None || !node.style.text.list_style_image.is_empty())
        && node.style.marker_style.as_deref().is_none_or(|style| style.rare().content.trim() != "none")
}

pub(super) fn place_outside_marker(node: &mut WebCore, path: &[usize], font_px: f32, root_font_px: f32) -> bool {
    outside_marker_placement(node, font_px, root_font_px)
        .is_some_and(|placement| placement.place(grid_child_mut(node, path)))
}

/// Block formatting context layout.
/// Mirrors C++ LayoutBlockFlow.
pub fn layout_block(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    containing_w: f32,
    x: f32,
    y: f32,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    layout_block_with_fc(
        engine,
        node,
        rbox,
        &Constraints::new(containing_w, x, y, font_px, root_font_px),
        None,
    )
}

/// Block formatting context layout with optional parent float context.
/// Non-BFC blocks share parent's float context; BFC blocks get their own.
pub fn layout_block_with_fc(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    parent_fc: Option<&mut FloatContext>,
) -> f32 {
    let _baselines = BaselineAbsenceScope::enter(engine);
    // Floats of the parent's logical flow (`vertical::with_parent_floats`)
    // for this box's own block children (`finish_vertical_flow`); a text
    // flow takes them itself. Taken now, before any descendant could. A box
    // holding only floats (and collapsed white space) is laid out here even
    // when the logical text flow would support it (`has_only_floats` in
    // `layout_box_with_fc`), so it takes them too (WPT css-writing-modes
    // `float-contiguous-vlr-007`: the `<div>`'s floats start past the
    // paragraph's float).
    let inherited_floats = (node.style.text.writing_mode != WritingMode::HorizontalTB
        && (!super::inline_layout::vertical_flow_supported(node)
            || !super::has_in_flow_inline_children(node)))
        .then(super::inline_layout::vertical::take_parent_floats).flatten();
    let _inherited = InheritedVerticalFloats::enter(inherited_floats);
    super::inline_layout::propagate_first_letter(node);
    let overflow = node.used_overflow();
    if overflow.0 == Overflow::Auto || overflow.1 == Overflow::Auto {
        layout_block_with_auto_scrollbars(engine, node, rbox, c, parent_fc)
    } else {
        layout_block_pass(engine, node, rbox, c, parent_fc, false, false)
    }
}

#[inline(never)]
fn layout_block_with_auto_scrollbars(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    mut parent_fc: Option<&mut FloatContext>,
) -> f32 {
    let auto_scrollbar = super::needs_auto_scrollbar_measurement(engine, node);
    // A vertical box's `overflow-x: auto` bar crosses the inline axis: when
    // the first pass stacks its children past its definite width, they are
    // laid out again in the inline size above the bar, as a horizontal-tb
    // box's children sit above its `overflow-x: auto` bar (CSS 2.1
    // §11.1.1; Chrome's macOS overlay bars take no space, so this follows
    // the classic-scrollbar rule the horizontal case already implements).
    let auto_inline_bar = node.style.text.writing_mode != WritingMode::HorizontalTB
        && node.used_overflow().0 == Overflow::Auto && node.style.scrollbar_width_px() > 0.0
        && node.reserves_horizontal_scrollbar() && !engine.uses_viewport_scrollbar(node)
        && !node.style.inline_axis_stable_gutters().1;
    // A horizontal-tb box's `overflow-x: auto` bar comes out of the
    // scrollport its children's percentage heights resolve against, as an
    // always-present one does (CSS 2.1 §11.1.1; Chrome 157 with classic 10px
    // bars: a `height:70px` scroller over a 200px-wide child resolves
    // `height:75%` to 45px, WPT css-flexbox `flexbox-overflow-vert-001-ref`).
    // The first pass starts from the bar its last layout showed, so a box
    // laid out again unchanged (each pass of a scrolling ancestor) needs no
    // second pass; only a bar that turns on or off re-lays the children.
    let horizontal_auto_bar = node.style.text.writing_mode == WritingMode::HorizontalTB
        && node.used_overflow().0 == Overflow::Auto && node.style.scrollbar_width_px() > 0.0
        && node.reserves_horizontal_scrollbar() && !engine.uses_viewport_scrollbar(node);
    let horizontal_bar_shown =
        |node: &WebCore| horizontal_auto_bar && node.layout.scroll_width > node.scrollport_content_width() + 0.5;
    let guessed_bar = horizontal_bar_shown(node);
    let first_height = layout_block_pass(engine, node, rbox, c, parent_fc.as_deref_mut(), false, guessed_bar);
    let vertical_bar = auto_scrollbar && node.layout.scroll_height > node.vertical_overflow_threshold() + 0.5;
    let inline_bar = if node.style.text.writing_mode == WritingMode::HorizontalTB {
        // Judged against the port the first pass laid its children out in:
        // a vertical bar it found narrows `width: 100%` children in the
        // second pass too, so its gutter does not count here (WPT
        // css-overflow `scrollbar-gutter-002`: a 100%-wide child beside an
        // auto vertical bar brings no horizontal bar).
        let (left, right) = super::vertical_scrollbar_gutters(engine, node, false);
        horizontal_auto_bar && node.layout.scroll_width > node.layout.content_rect.w - left - right + 0.5
    } else {
        auto_inline_bar && node.auto_inline_bar_shown()
    };
    // A horizontal bar that turns on now was not laid out by the first pass,
    // so the vertical bar is judged after a pass laid out with it
    // (`settle_auto_bars`; Chrome 157, WPT css-flexbox `flexbox-overflow-
    // vert-001-ref`: a 70px `overflow: auto` block over a 200px-wide child
    // shows no vertical bar and its 25%-high child stays 60px wide).
    let horizontal_tb = node.style.text.writing_mode == WritingMode::HorizontalTB;
    if horizontal_tb && !crate::layout::settle_auto_bars((guessed_bar, false), (inline_bar, vertical_bar), true).1
        && vertical_bar
    {
        let height = layout_block_pass(engine, node, rbox, c, parent_fc.as_deref_mut(), false, inline_bar);
        if !(node.layout.scroll_height > node.vertical_overflow_threshold() + 0.5) {
            return height;
        }
        return layout_block_pass(engine, node, rbox, c, parent_fc, true, inline_bar);
    }
    if vertical_bar || inline_bar != guessed_bar {
        // overflow:auto establishes a BFC, so the first pass did not mutate
        // the parent's float context. Only the child width changes on retry.
        layout_block_pass(engine, node, rbox, c, parent_fc, vertical_bar, inline_bar)
    } else {
        first_height
    }
}

/// The narrowest border box a BFC accepts beside floats: its padding and
/// borders, or a definite `min-width` (Chrome 154 moves the box below a
/// float rather than shrink past either).
pub(crate) fn bfc_minimum_border_width(
    engine: &LayoutEngine, style: &ComputedStyle, rbox: &ResolvedBox, constraints: &Constraints,
) -> f32 {
    // Negative inline margins whose sum is below zero hold the border box at
    // least that wide (CSS 2.1 §10.3.3 with a non-negative `width`): a box
    // that needs more than the band beside the floats moves below them
    // (WPT CSS2 floats `floats-wrap-bfc-with-margin-001`, `-006`, `-007`;
    // Chrome 154).
    let margin_floor = -(rbox.margin_left + rbox.margin_right);
    let edges = rbox.inner_h_space();
    let min_width = &style.box_.min_width;
    if min_width.is_auto() || min_width.is_none() || min_width.intrinsic().is_some() {
        return edges.max(margin_floor);
    }
    let font_px = style.font_size_px(constraints.parent_font_px, constraints.root_font_px);
    let value = engine.res_len_for_style(style, min_width, font_px, constraints.available_width,
        constraints.root_font_px).max(0.0);
    let minimum = if style.box_.box_sizing == BoxSizing::BorderBox { value.max(edges) } else { value + edges };
    minimum.max(margin_floor)
}

pub(crate) fn bfc_float_band(
    context: &FloatContext, rbox: &ResolvedBox, constraints: &Constraints, minimum: f32,
) -> (f32, f32) {
    let x = constraints.x - context.origin_x;
    let mut y = constraints.y + rbox.margin_top - context.origin_y;
    // Chrome 154: a band narrower than `minimum` (see
    // `bfc_minimum_border_width`) cannot hold the box, so it (placed later at
    // the same band) moves below the float and takes that band's width. Text
    // content may still squeeze. space.com's hero caption
    // (`overflow:hidden;padding:0 20px`) under a `float:left;width:100%`
    // image was 40px wide, one letter per line.
    loop {
        let (mut left, mut right) = (0.0, constraints.available_width);
        let next_clear = context.margin_box_width_in_with_next_clear(
            x, y, constraints.parent_font_px * 1.2, constraints.available_width, y + 0.001,
            &mut left, &mut right,
        );
        let width = (right - left).max(0.0);
        // A fully occupied float band is still a valid zero-width interval.
        // Discarding it makes an empty BFC unnecessarily clear the float.
        if width + 0.5 >= constraints.available_width {
            return (constraints.x, constraints.available_width);
        }
        // CSS 2.1 §9.5: only the border box must avoid the floats' margin
        // boxes; the BFC's own margins may overlap them. Chrome 154 matches:
        // `margin-right:384px` beside a 300px right float in 1000px is 616px
        // wide, not 316px. Return the interval that, once the caller removes
        // the margins, leaves exactly that border box.
        let (margin_left, margin_right) = (rbox.margin_left, rbox.margin_right);
        let start = (constraints.x + margin_left).max(constraints.x + left);
        let end = (constraints.x + constraints.available_width - margin_right).min(constraints.x + right);
        let border_w = (end - start).max(0.0);
        let next = context.next_clear_after_band(y + 0.001, next_clear);
        match next {
            Some(next) if minimum > 0.0 && border_w + 0.5 < minimum && next > y + 0.01 => y = next,
            _ => return (start - margin_left, border_w + margin_left + margin_right),
        }
    }
}

#[derive(Clone, Copy)]
struct BlockPassGeometry {
    containing_w: f32,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    child_content_w: f32,
    left_gutter: f32,
    margin_left: f32,
    margin_right: f32,
    preferred_h: Option<f32>,
    child_h: Option<f32>,
    /// `Constraints::orthogonal_inline_limit` for the children.
    orthogonal_inline_limit: Option<f32>,
    /// `Constraints::orthogonal_scrollport_limits` for the children.
    orthogonal_scrollport_limits: crate::types::OrthogonalScrollportLimits,
    /// A vertical box's `overflow-x: auto` bar is present, found by the
    /// first pass (`layout_block_with_fc`): the children's inline size ends
    /// above it (`WebCore::vertical_mode_inline_gutters_with`).
    auto_inline_bar: bool,
}

impl BlockPassGeometry {
    fn child_constraints(&self, available_width: f32, x: f32, y: f32, font_px: f32, root_font_px: f32) -> Constraints {
        let mut constraints = match self.child_h {
            Some(h) => Constraints::with_height(available_width, h, x, y, font_px, root_font_px),
            None => Constraints::new(available_width, x, y, font_px, root_font_px),
        };
        constraints.orthogonal_inline_limit = self.orthogonal_inline_limit;
        constraints.orthogonal_scrollport_limits = self.orthogonal_scrollport_limits;
        // Every child of this block pass (floats and inline-level children
        // too; `LayoutEngine::apply_block_step` keeps only in-flow
        // block-level boxes).
        constraints.block_flow_child = true;
        constraints
    }
}

struct BlockFinishState<'a> {
    /// The trailing margins collapse with a self-collapsing box's that has
    /// clearance: they stay inside this box (CSS 2.1 §8.3.1).
    clearance_through: bool,
    /// Every in-flow block child collapsed through this box's top: their
    /// margins all belong to its top margin, none of them to its height.
    all_through_top: bool,
    child_y: f32,
    inline_line_h: f32,
    prev_bottom_group: CollapsedMarginGroup,
    first_child_collapsed: bool,
    first_margin_group: CollapsedMarginGroup,
    last_in_flow_path: Option<BlockChildPath<'a>>,
    block_in_flow_paths: Vec<BlockChildPath<'a>>,
    /// A vertical box's floats, each with the count of in-flow block
    /// children before it. Horizontal boxes leave this empty.
    vertical_float_paths: Vec<(BlockChildPath<'a>, usize)>,
    /// Per entry of `abs_children` in a vertical box: the count of in-flow
    /// block children before it.
    vertical_abs_before: Vec<usize>,
    abs_children: Vec<(BlockChildPath<'a>, usize)>,
    abs_static: BlockStaticPositions,
}

/// Relayout pass for the block children of a vertical box: same-mode
/// stretch and orthogonal shrink-to-fit. Kept out of `finish_block_pass`,
/// which recurses once per nesting level, so its locals do not enlarge
/// that frame (a 1000-deep block stack overflowed the 2MB test stack).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
/// Whether a child's inline axis is the vertical one of its vertical parent
/// (any two vertical writing modes are parallel, css-writing-modes-4 §7).
fn parallel_vertical(child: WritingMode, parent: WritingMode) -> bool {
    !crate::types::logical::inline_axis_is_horizontal(child) && !crate::types::logical::inline_axis_is_horizontal(parent)
}

fn relayout_vertical_flow_children(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, preferred_h: Option<f32>,
    containing_w: f32, font_px: f32, root_font_px: f32, block_in_flow_paths: &[BlockChildPath<'_>],
    scrollport_limits: crate::types::OrthogonalScrollportLimits,
) {
    // Children were laid out horizontally. A same-mode block child with an
    // auto inline size (physical height) stretches to this box's definite
    // inline size, as a horizontal block fills its width (Chrome: an empty
    // `<p>` in a 120px-tall vertical-rl box is 0×120).
    if let Some(inline_size) = preferred_h {
        let own_font_px = node.style.font_size_px(font_px, root_font_px);
        for path in block_in_flow_paths {
            let child = grid_child_ref(node, path);
            // css-sizing-3 §3.2: only `auto` stretches; `min-content`,
            // `max-content` and `fit-content` keep their content-based size
            // (`is_auto` covers them all).
            // Any vertical child is parallel: `vertical-lr` in `vertical-rl`
            // stretches too (WPT `abs-pos-border-offset-003`).
            let box_style = &child.style.box_;
            // Relative movement follows in-flow sizing, including when an
            // authored inset moves the box (CSS Position 3, relative positioning).
            let normal_inline_size = matches!(box_style.position, Position::Static | Position::Relative);
            if !parallel_vertical(child.style.text.writing_mode, node.style.text.writing_mode)
                || !box_style.height.is_auto()
                || matches!(box_style.height, CssLength::MinContent | CssLength::MaxContent
                    | CssLength::FitContent | CssLength::FitContentArg(_))
                || !normal_inline_size
            {
                continue;
            }
            let edges = child.layout.margin_rect.h - child.layout.content_rect.h;
            let stretched = (inline_size - edges).max(0.0);
            if (child.layout.content_rect.h - stretched).abs() < 0.01 { continue; }
            let mut constraints = Constraints::new(child.layout.last_containing_width,
                child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
            constraints.available_height = Some(inline_size);
            constraints.orthogonal_scrollport_limits = scrollport_limits;
            constraints.forced_height = Some(stretched);
            engine.layout_box(grid_child_mut(node, path), &constraints);
        }
    }
    // An orthogonal horizontal child with an auto width fits its content
    // (css-writing-modes-4 §7.3; Chrome: an empty horizontal `<p>` in a
    // vertical-rl box is 0px wide, not the page width). Its limit is this
    // box's definite physical width, else the initial containing block's
    // width capped by the nearest scrollport and this box's inner maximum
    // floored by its minimum (css-writing-modes-3 §7.3.1).
    {
        let own_font_px = node.style.font_size_px(font_px, root_font_px);
        let available = rbox.content_width.unwrap_or_else(|| {
            crate::types::length::note_layout_viewport_read();
            let fallback = scrollport_limits.width().map_or(engine.viewport_w, |width| width.min(engine.viewport_w));
            let maximum = &node.style.box_.max_width;
            if maximum.is_none() || maximum.is_auto() {
                return fallback;
            }
            let minimum = &node.style.box_.min_width;
            let max_w = engine.res_len(maximum, font_px, containing_w, root_font_px);
            let min_w = if minimum.is_auto() || minimum.is_none() { 0.0 }
                else { engine.res_len(minimum, font_px, containing_w, root_font_px) };
            let box_edges = if node.style.box_.box_sizing == BoxSizing::BorderBox { rbox.inner_h_space() }
                else { 0.0 };
            fallback.min((max_w.max(min_w) - box_edges).max(0.0))
        });
        for path in block_in_flow_paths {
            let child = grid_child_ref(node, path);
            // A percentage width of an orthogonal child resolves against
            // this box's physical width; when that (its block size) is
            // indefinite, against the same fallback, the initial containing
            // block's width (css-writing-modes-4 §7.3; WPT
            // `sizing-orthog-prct-htb-in-vrl-001`: `width: 50%` is 50vw).
            if child.style.text.writing_mode == WritingMode::HorizontalTB && rbox.content_width.is_none()
                && child.style.box_.width.has_percentage() && child.style.box_.position == Position::Static
                && (child.layout.last_containing_width - available).abs() > 0.01
            {
                let mut constraints = Constraints::new(available,
                    child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
                constraints.available_height = preferred_h;
                constraints.orthogonal_scrollport_limits = scrollport_limits;
                engine.layout_box(grid_child_mut(node, path), &constraints);
                continue;
            }
            if child.style.text.writing_mode != WritingMode::HorizontalTB || !child.style.box_.width.is_auto()
                || child.style.box_.position != Position::Static
            {
                continue;
            }
            let edges = child.layout.margin_rect.w - child.layout.content_rect.w;
            let min = engine.min_content_width(child, own_font_px, root_font_px);
            let max = engine.max_content_width(child, own_font_px, root_font_px);
            let fitted = max.min(min.max(available - edges)).max(0.0);
            if (child.layout.content_rect.w - fitted).abs() < 0.01 { continue; }
            let mut constraints = Constraints::new(child.layout.last_containing_width,
                child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
            constraints.forced_width = Some(fitted);
            // This box's definite inline size stays the basis of the child's
            // percentage margins and padding (WPT `percent-padding-vrl-006`:
            // 31.25% of a 160px-tall vertical-rl box is 50px).
            constraints.available_height = preferred_h;
            constraints.orthogonal_scrollport_limits = scrollport_limits;
            engine.layout_box(grid_child_mut(node, path), &constraints);
        }
    }
}

/// The resolved physical top/bottom (the vertical parent's inline axis)
/// margins and padding of `child` that are percentages.
fn percentage_inline_edges(child: &WebCore) -> f32 {
    let spacing = &child.style.spacing;
    let layout = &child.layout;
    [(&spacing.margin_top, layout.resolved_margin_top), (&spacing.margin_bottom, layout.resolved_margin_bottom),
        (&spacing.padding_top, layout.resolved_pad_top), (&spacing.padding_bottom, layout.resolved_pad_bottom)]
        .into_iter().filter(|(length, _)| length.has_percentage()).map(|(_, value)| value).sum()
}

/// A vertical box with an auto inline size (physical height) is the
/// percentage basis of its children's margins, padding and heights once
/// that size is known (Chrome 154: `padding-top:10%` beside a 150px-tall
/// sibling is 15px; a lone 100px child's `padding-bottom:20%` is 20px and
/// overflows the 100px parent). Children with such percentages relayout
/// against it.
fn relayout_against_auto_inline_size(engine: &LayoutEngine, node: &mut WebCore, inline_size: f32,
    font_px: f32, root_font_px: f32, block_in_flow_paths: &[BlockChildPath<'_>], scrollport_limits: crate::types::OrthogonalScrollportLimits)
{
    let own_font_px = node.style.font_size_px(font_px, root_font_px);
    for path in block_in_flow_paths {
        let child = grid_child_ref(node, path);
        let spacing = &child.style.spacing;
        let box_ = &child.style.box_;
        let percentage = [&spacing.margin_top, &spacing.margin_right, &spacing.margin_bottom, &spacing.margin_left,
            &spacing.padding_top, &spacing.padding_right, &spacing.padding_bottom, &spacing.padding_left,
            &box_.height, &box_.min_height, &box_.max_height].iter().any(|length| length.has_percentage());
        if !percentage || child.style.box_.position != Position::Static
            || child.layout.last_containing_height == Some(inline_size)
        {
            continue;
        }
        let mut constraints = Constraints::new(child.layout.last_containing_width,
            child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
        constraints.available_height = Some(inline_size);
        constraints.orthogonal_scrollport_limits = scrollport_limits;
        engine.layout_box(grid_child_mut(node, path), &constraints);
    }
}

/// css-position-3 §4.1 in a vertical box: an absolutely positioned child
/// with auto insets on an axis sits where its hypothetical block box would,
/// its block-start margin edge at `block_offset` along the physical block
/// axis and its inline-start edge on the content box's inline-start side
/// (Chrome: after a 10px block in a 200px-wide vertical-rl box, a 30px-wide
/// box sits at x=160; with `direction: rtl` it is bottom-aligned).
fn place_vertical_static_position(node: &mut WebCore, path: &[usize], content_x: f32, content_y: f32,
    content_w: f32, content_h: f32, block_offset: f32)
{
    let (mode, direction) = (node.style.text.writing_mode, node.style.text.direction);
    let child = grid_child_ref(node, path);
    let box_ = &child.style.box_;
    let margin = child.layout.margin_rect;
    let right_edge = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    let static_x = if right_edge { content_x + content_w - block_offset } else { content_x + block_offset };
    let static_y = if inline_start_side(mode, direction) == PhysicalSide::Bottom {
        content_y + content_h - margin.h
    } else { content_y };
    let dx = if box_.left.is_auto() && box_.right.is_auto() {
        let target = if right_edge { static_x - margin.w } else { static_x };
        target - margin.x
    } else { 0.0 };
    let dy = if box_.top.is_auto() && box_.bottom.is_auto() { static_y - margin.y } else { 0.0 };
    let child = grid_child_mut(node, path);
    // The static position in physical terms, for a containing block further
    // up that lays this box out again once its own size is final
    // (`relayout_positioned_descendants_against_final_cb`); the horizontal
    // capture recorded the line-left/top corner (WPT css-writing-modes
    // `abs-pos-border-offset-*`).
    child.layout.abs_static_x = Some(static_x);
    child.layout.abs_static_x_is_right_edge = right_edge;
    child.layout.abs_static_y = Some(static_y);
    if dx.abs() > 0.01 || dy.abs() > 0.01 {
        shift_rects(child, dx, dy);
    }
}

/// Places a vertical box's in-flow block children and floats along its
/// physical block axis; returns the used content width, the inline extent,
/// and the block offset after each count of in-flow children (from 0).
///
/// Children were laid out horizontally first. Here they are positioned in
/// logical axes, where x runs along the inline axis from line-left and y
/// along the block axis from block-start, so the ordinary float context
/// applies: `float: left`/`right` stack floats from line-left/right (top and
/// bottom, swapped in sideways-lr) at the block offset where they occur, and
/// `clear` moves a later box past them along the block axis (CSS 2.1 §9.5,
/// css-writing-modes-4 §6.3; Chrome: `float:left` in a 200px-wide
/// vertical-rl box sits at x=170, y=0, and a third `clear:left` float at
/// x=140).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
/// The physical margin boxes of the floats in `node`'s flow that escape it
/// into its parent's: its own floats and those of in-flow same-mode block
/// descendants that do not establish formatting contexts.
fn collect_escaped_vertical_floats(node: &WebCore, mode: WritingMode, out: &mut Vec<(Rect, FloatSide)>) {
    for child in node.effective_children() {
        if child.is_text_node() || child.used_display() == Display::None
            || matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        {
            continue;
        }
        if child.style.box_.float != Float::None {
            let side = if child.style.box_.float == Float::Right { FloatSide::Right } else { FloatSide::Left };
            out.push((child.layout.margin_rect, side));
        } else if matches!(child.used_display(), Display::Block | Display::ListItem)
            && child.style.text.writing_mode == mode && !node_establishes_bfc(child)
        {
            collect_escaped_vertical_floats(child, mode, out);
        }
    }
}

/// Whether a laid-out box in a vertical flow of `mode` lets the margins of
/// its in-flow children pass through its block-start (`start`) or block-end
/// edge (CSS 2.1 §8.3.1 along the block axis).
/// The border/padding test is the caller's (laid-out rects or the resolved box).
fn vertical_edge_adjoins_children(node: &WebCore, mode: WritingMode, start: bool) -> bool {
    let trim = margin_trim_sides(&node.style.margin_trim);
    node.style.text.writing_mode == mode && node.tag != "html" && !node_establishes_bfc(node)
        && matches!(node.used_display(), Display::Block | Display::ListItem)
        && node.layout.line_cache.is_empty()
        && !(if start { trim.0 } else { trim.1 })
        && (start || (node.style.box_.width.is_auto()
            && matches!(node.style.box_.min_width, CssLength::Auto | CssLength::Zero | CssLength::Px(0.0))))
}

/// An empty same-mode box with no block size in a vertical flow, whose
/// margins collapse through it.
fn vertical_collapses_through(child: &WebCore, mode: WritingMode) -> bool {
    vertical_empty_same_mode(child, mode) && child.style.box_.clear == Clear::None
}

/// An empty same-mode box with no block size, whose margins collapse
/// through it unless it has clearance (CSS 2.1 §8.3.1: a `clear` box whose
/// hypothetical position is already past the floats collapses through like
/// any other; WPT css-writing-modes `clearance-calculations-vrl-006`).
fn vertical_empty_same_mode(child: &WebCore, mode: WritingMode) -> bool {
    child.layout.border_rect.w.abs() < 0.01 && child.layout.line_cache.is_empty()
        && child.style.text.writing_mode == mode && !node_establishes_bfc(child)
}

/// The (most positive, most negative) margins adjoining a vertical-flow
/// child's block-start (`start`) or block-end edge: its own, and those of the
/// descendants that collapse through that edge with it.
fn vertical_margin_chain(node: &WebCore, mode: WritingMode, start: bool) -> (f32, f32) {
    let rtl = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    let side = |n: &WebCore, start: bool| if start == rtl { n.layout.resolved_margin_right } else { n.layout.resolved_margin_left };
    let own = side(node, start);
    let mut group = (own.max(0.0), own.min(0.0));
    let l = &node.layout;
    let edge = if start == rtl { l.border_rect.right() - l.content_rect.right() } else { l.content_rect.x - l.border_rect.x };
    if edge.abs() > 0.01 || !vertical_edge_adjoins_children(node, mode, start) { return group; }
    let children: Vec<&WebCore> = node.effective_children().into_iter().filter(|child| !child.is_text_node()
        && child.used_display() != Display::None && child.style.box_.float == Float::None
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)).collect();
    let ordered: Box<dyn Iterator<Item = &&WebCore>> = if start { Box::new(children.iter()) } else { Box::new(children.iter().rev()) };
    for child in ordered {
        let (positive, negative) = vertical_margin_chain(child, mode, start);
        group = (group.0.max(positive), group.1.min(negative));
        if !vertical_collapses_through(child, mode) { break; }
        let (positive, negative) = vertical_margin_chain(child, mode, !start);
        group = (group.0.max(positive), group.1.min(negative));
    }
    group
}

thread_local! {
    /// The parent flow's floats a vertical block container was laid out
    /// with (`layout_block_with_fc`), until `finish_vertical_flow` takes them.
    static INHERITED_VERTICAL_FLOATS: std::cell::Cell<Option<FloatContext>> = const { std::cell::Cell::new(None) };
}

/// Scopes `INHERITED_VERTICAL_FLOATS` to one box's layout: descendants laid
/// out meanwhile see their own (none), and the slot is restored afterwards.
struct InheritedVerticalFloats(Option<FloatContext>);

impl InheritedVerticalFloats {
    fn enter(floats: Option<FloatContext>) -> Self {
        Self(INHERITED_VERTICAL_FLOATS.with(|slot| slot.replace(floats)))
    }
}

impl Drop for InheritedVerticalFloats {
    fn drop(&mut self) {
        INHERITED_VERTICAL_FLOATS.with(|slot| slot.set(self.0.take()));
    }
}

fn finish_vertical_flow(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    preferred_h: Option<f32>, containing_w: f32, mut content_w: f32, gutters: f32, content_x: f32, content_y: f32,
    is_bfc: bool, block_in_flow_paths: &[BlockChildPath<'_>], float_paths: &[(BlockChildPath<'_>, usize)],
    scrollport_limits: crate::types::OrthogonalScrollportLimits,
) -> (f32, f32, Vec<f32>, Vec<Option<(f32, f32)>>) {
    // CSS 2.1 §9.5: a same-mode block that establishes no formatting
    // context shares its parent's floats; its own floats and lines avoid
    // them (WPT `float-contiguous-vlr-007`/`vrl-006`: a block's left floats
    // start past the preceding paragraph's float). The parent's context is
    // in its logical space, shifted by this box's block offset
    // (`flow_vertical_child_around_floats` sets `origin_y` to minus that).
    let inherited = if is_bfc { None } else { INHERITED_VERTICAL_FLOATS.with(|slot| slot.take()) };
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let mode = node.style.text.writing_mode;
    let rtl_block_flow = matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    // Line-left is the top edge, except in sideways-lr.
    let line_left_bottom = mode == WritingMode::SidewaysLR;
    let trim = margin_trim_sides(&node.style.margin_trim);
    relayout_vertical_flow_children(engine, node, rbox, preferred_h, containing_w,
        font_px, root_font_px, block_in_flow_paths, scrollport_limits);
    // Float placement needs the inline size up front. An auto one fits the
    // in-flow children or the floats set side by side, whichever is longer.
    // Percentage inline-axis margins and padding contribute nothing to it
    // (css-sizing-3 §5.2.1) and then resolve against the result.
    let inline_size = preferred_h.unwrap_or_else(|| {

        // css-sizing-3 §3.2: `height: min-content` is this box's
        // min-content inline size, so each same-mode child with an auto
        // inline size contributes its own min-content inline size (WPT
        // css-grid `grid-container-sizing-constraints-001`: a vertical
        // grid with `minmax(100px, 200px)` columns in a vertical
        // `height: min-content` block is 100px tall). Measured on a copy.
        // Floats count too, each on its own line under the constraint.
        let min_content = matches!(node.style.box_.height, CssLength::MinContent);
        let own_font_px = node.style.font_size_px(font_px, root_font_px);
        let contribution = |child: &WebCore| {
            if !min_content || child.style.text.writing_mode != mode
                || !matches!(child.style.box_.height, CssLength::Auto)
                || child.style.box_.position != Position::Static
            {
                return (child.layout.margin_rect.h - percentage_inline_edges(child), None);
            }
            let mut probe = child.clone();
            std::sync::Arc::make_mut(&mut probe.style).box_.height = CssLength::MinContent;
            // A clean box with unchanged constraints would keep its layout.
            probe.layout.layout_dirty = true;
            probe.layout.intrinsic_dirty = true;
            let constraints = Constraints::new(child.layout.last_containing_width,
                child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
            engine.layout_box(&mut probe, &constraints);
            (probe.layout.margin_rect.h - percentage_inline_edges(&probe), Some(probe.layout.content_rect.h))
        };
        let contributions = block_in_flow_paths.iter()
            .map(|path| contribution(grid_child_ref(node, path)).0).fold(0.0f32, f32::max);
        let mut floats = 0.0f32;
        for (path, _) in float_paths {
            let child = grid_child_ref(node, path);
            let (outer, min_height) = contribution(child);
            floats = if min_content { floats.max(outer) } else { floats + outer.max(0.0) };
            if let Some(height) = min_height
                && matches!(child.used_display(), Display::Grid | Display::InlineGrid)
                && !child.style.box_.grid_lanes
                && (child.layout.content_rect.h - height).abs() > 0.01
            {
                // Place the floated grid at the inline size it contributed.
                // The intrinsic constraint supplies no percentage basis.
                let mut constraints = Constraints::new(child.layout.last_containing_width,
                    child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
                constraints.forced_width = child.layout.last_forced_width;
                constraints.forced_height = Some(height);
                constraints.forced_height_indefinite = true;
                engine.layout_box(grid_child_mut(node, path), &constraints);
            }
        }
        let (min_h, max_h) = engine.resolved_content_height_limits(
            &node.style, rbox, c.available_height, font_px, root_font_px);
        let inline_size = contributions.max(floats).min(max_h).max(min_h);
        relayout_against_auto_inline_size(engine, node, inline_size, font_px, root_font_px,
            block_in_flow_paths, scrollport_limits);
        relayout_vertical_flow_children(engine, node, rbox, Some(inline_size), containing_w,
            font_px, root_font_px, block_in_flow_paths, scrollport_limits);
        inline_size
    });
    let inline_extent = block_in_flow_paths.iter()
        .map(|path| grid_child_ref(node, path).layout.margin_rect.h).fold(0.0f32, f32::max);
    let mut floats = FloatContext::default();
    if let Some(parent) = inherited {
        for mut item in parent.floats {
            item.rect.y += parent.origin_y;
            item.clear += parent.origin_y;
            floats.floats.push(item);
        }
    }
    let mut block_offsets = Vec::with_capacity(block_in_flow_paths.len());
    let mut ends = Vec::with_capacity(block_in_flow_paths.len() + 1);
    let mut bands = Vec::with_capacity(block_in_flow_paths.len());
    // HTML §15.3.13 in a vertical fieldset: the rendered legend leaves the
    // flow and sits over the block-start border (right in the -rl modes),
    // and the content starts after max(border, legend) (Chrome 157: a 20px
    // legend over a 10px border of a vertical-rl fieldset ends at the
    // fieldset's right edge, and the first line starts 30px in; WPT
    // css-grid `grid-align-baseline-fieldset-002/003`, trailing legends).
    let legend_index = (node.tag == "fieldset")
        .then(|| block_in_flow_paths.iter().position(|path| is_rendered_legend(node, path))).flatten();
    let border_start = if rtl_block_flow { rbox.border_right } else { rbox.border_left };
    let legend_space = legend_index.map(|index|
        border_start.max(grid_child_ref(node, &block_in_flow_paths[index]).layout.margin_rect.w.max(0.0)));
    let legend_offset = legend_space.map_or(0.0, |space| space - border_start);
    let mut float_rects = Vec::with_capacity(float_paths.len());
    let mut cursor = legend_offset;
    let mut next_float = 0;
    let mut escaped_float_end = 0.0f32;
    // Margins adjoining the current block position as (most positive, most
    // negative), and the block-end border edge of the last box they follow.
    let mut adjoining: Option<(f32, f32)> = Some((0.0, 0.0));
    let mut border_end = legend_offset;
    // Parent/first-child and last-child/parent collapsing: with no
    // block-start border or padding the first child's border edge sits on
    // this box's content edge and its margins join this box's own
    // (`vertical_margin_chain`); likewise at the block-end edge of an
    // auto-sized box (Chrome 155 `wm6/pcm.html`).
    let (start_edge, end_edge) = if rtl_block_flow {
        (rbox.border_right + rbox.padding_right, rbox.border_left + rbox.padding_left)
    } else {
        (rbox.border_left + rbox.padding_left, rbox.border_right + rbox.padding_right)
    };
    let collapses_start = !is_bfc && legend_index.is_none()
        && vertical_edge_adjoins_children(node, mode, true) && start_edge.abs() < 0.01;
    let collapses_end = !is_bfc && rbox.content_width.is_none() && vertical_edge_adjoins_children(node, mode, false)
        && end_edge.abs() < 0.01;
    let mut leading = collapses_start;
    for index in 0..=block_in_flow_paths.len() {
        while let Some(&(path, before)) = float_paths.get(next_float) {
            if before > index { break; }
            let child = grid_child_ref(node, &path);
            let side = if child.style.box_.float == Float::Right { FloatSide::Right } else { FloatSide::Left };
            let start = floats.clear_y(cursor, child.style.box_.clear);
            float_rects.push(floats.place_float(engine, child.style.font_size_px(font_px, root_font_px),
                start, child.layout.margin_rect.h.max(0.0), child.layout.margin_rect.w.max(0.0),
                inline_size, side, "", 0.0));
            // Placed by its margin box; its float area, transposed from the
            // physical box, shortens the lines of same-mode blocks beside it
            // (`flow_vertical_child_around_floats`).
            if !child.style.shape_outside.trim().eq_ignore_ascii_case("none")
                && let Some(item) = floats.floats.last_mut()
            {
                let child_font = child.style.font_size_px(font_px, root_font_px);
                item.shape = crate::layout::logical_float_shape(engine, child, mode, child_font, root_font_px);
                item.shape_margin = engine.res_len_for_style(&child.style, &child.style.shape_margin,
                    child_font, inline_size, root_font_px).max(0.0);
            }
            next_float += 1;
        }
        ends.push(cursor);
        let Some(path) = block_in_flow_paths.get(index) else { break };
        if legend_index == Some(index) {
            // Placed over the block-start border below.
            block_offsets.push(0.0);
            bands.push(None);
            continue;
        }
        let child = grid_child_ref(node, path);
        // CSS 2.1 §8.3.1 along the block axis: adjoining sibling margins
        // collapse, through empty boxes too, and clearance puts the border
        // edge past the floats (Chrome 155 `wm5/mc.html`: 16px+16px gaps are
        // 16px, -5px/-10px is -10px, an orthogonal child's 25px wins over
        // 16px, and 16/10/20/16 around an empty box collapse to 20px).
        let (start_margin, end_margin) = if rtl_block_flow {
            (child.layout.resolved_margin_right, child.layout.resolved_margin_left)
        } else {
            (child.layout.resolved_margin_left, child.layout.resolved_margin_right)
        };
        let start_group = vertical_margin_chain(child, mode, true);
        let end_group = vertical_margin_chain(child, mode, false);
        if leading {
            cursor = -start_margin;
        } else if let Some((positive, negative)) = adjoining {
            let collapsed = positive.max(start_group.0) + negative.min(start_group.1);
            cursor = border_end + collapsed - start_margin;
        }
        let mut has_clearance = false;
        if child.style.box_.clear != Clear::None {
            let border_start = cursor + start_margin;
            let cleared = floats.clear_y(border_start, child.style.box_.clear);
            if cleared > border_start + 0.01 { cursor = cleared - start_margin; adjoining = None; has_clearance = true; }
        }
        let band = if floats.floats.is_empty() || !node_establishes_bfc(child) { None }
            else { vertical_bfc_float_band(engine, node, path, &floats, &mut cursor, inline_size, line_left_bottom, font_px, root_font_px) };
        if band.is_none() && !floats.floats.is_empty() {
            flow_vertical_child_around_floats(engine, node, path, &floats, cursor, preferred_h,
                inline_size, font_px, root_font_px);
        }
        bands.push(band);
        let child = grid_child_ref(node, path);
        // css-box-4 §3.3.1: the trimmed margins are the first child's
        // block-start margin and the last child's block-end margin (physical
        // right in the -rl modes).
        let start_trim = if trim.0 && index == 0 { start_margin } else { 0.0 };
        let end_trim = if trim.1 && index + 1 == block_in_flow_paths.len() { end_margin } else { 0.0 };
        block_offsets.push(cursor - start_trim);
        // Floats inside a same-mode block child that does not establish a
        // formatting context belong to this flow too (CSS 2.1 §9.5): later
        // siblings flow around them and clear them (Chrome 155
        // `wm5/fesc.html`: a flow-root after a non-BFC block holding a 50x60
        // `float:left` starts 60px down).
        if child.style.text.writing_mode == mode && !node_establishes_bfc(child) {
            let mut escaped = Vec::new();
            collect_escaped_vertical_floats(child, mode, &mut escaped);
            let base = cursor - start_trim;
            for (rect, side) in escaped {
                let block = if rtl_block_flow { child.layout.margin_rect.right() - rect.right() }
                    else { rect.x - child.layout.margin_rect.x };
                let top = rect.y - child.layout.margin_rect.y;
                let inline = if line_left_bottom { inline_size - top - rect.h } else { top };
                let logical = Rect::new(inline, base + block, rect.h, rect.w);
                escaped_float_end = escaped_float_end.max(logical.y + logical.h);
                floats.floats.push(crate::layout::FloatItem { rect: logical, side, clear: logical.y + logical.h,
                    shape: None, shape_margin: 0.0 });
            }
        }
        cursor += child.layout.margin_rect.w - start_trim - end_trim;
        // An empty same-mode box with no block size lets its margins collapse
        // through it with its neighbours', unless it has clearance.
        let collapses_through = !has_clearance && vertical_empty_same_mode(child, mode);
        let joined = |pair: Option<(f32, f32)>, group: (f32, f32)| {
            let (positive, negative) = pair.unwrap_or((0.0, 0.0));
            Some((positive.max(group.0), negative.min(group.1)))
        };
        let end_group = if end_trim != 0.0 { (0.0, 0.0) } else { end_group };
        if collapses_through {
            adjoining = joined(joined(adjoining, start_group), end_group);
            // Leading empty boxes sit on the content edge.
            if leading { border_end = cursor - (end_margin - end_trim); }
        } else {
            adjoining = joined(None, end_group);
            border_end = cursor - (end_margin - end_trim);
            leading = false;
        }
    }
    // The block-end of the flow: the trailing adjoining margins pass out
    // through a collapsing block-end edge, and are contained otherwise.
    let flow_end = match adjoining {
        Some(_) if collapses_end => border_end,
        Some((positive, negative)) => border_end + positive + negative,
        None => cursor,
    };
    // A vertical box's physical width is its block size: when auto it
    // fits its stacked children (Chrome: a vertical-rl div holding a
    // 100px child is 100px wide), rather than stretching like a
    // horizontal block's inline size. A formatting-context root also
    // contains its floats (CSS 2.1 §10.6.7, along the block axis).
    if rbox.content_width.is_none() {
        let float_block_end = float_rects.iter().map(|rect| rect.y + rect.h).fold(escaped_float_end, f32::max);
        let stacked = if is_bfc { flow_end.max(float_block_end) } else { flow_end };
        // A line clamp over block descendants ends the box after their
        // `limit`-th line (`vertical_clamp_end`).
        let stacked = match node.style.clamp_lines() {
            Some(limit) if limit > 0 && !node.has_height_containment() && !node.has_width_containment() =>
                vertical_clamp_end(node, block_in_flow_paths, &block_offsets, limit as usize, rtl_block_flow)
                    .map_or(stacked, |end| stacked.min(end.max(0.0))),
            _ => stacked,
        };
        let min_w = engine.res_len(&node.style.box_.min_width, font_px, containing_w, root_font_px).max(0.0);
        let max_w = if node.style.box_.max_width.is_none() || node.style.box_.max_width.is_auto() { f32::INFINITY }
            else { engine.res_len(&node.style.box_.max_width, font_px, containing_w, root_font_px) };
        // The vertical scrollbar gutters sit inside the content box
        // (`intrinsic_scrollbar_gutter`), so `min-width`/`max-width` limit
        // the stacked children and the bars together, as `width` does
        // (Chrome 157: a `max-width: 100px` vertical-rl `overflow: scroll`
        // box of 114px stacked children is 104px wide with 10px bars, not
        // 114px).
        content_w = ((stacked + gutters).min(max_w).max(min_w) - gutters).max(0.0);
    }
    let block_position = |offset: f32, extent: f32| if rtl_block_flow {
        content_x + content_w - offset - extent
    } else {
        content_x + offset
    };
    for (index, (path, offset)) in block_in_flow_paths.iter().zip(&block_offsets).enumerate() {
        let child = grid_child_ref(node, path);
        let (dx, dy) = match legend_space {
            // The legend's margin box is centred over the block-start
            // border when thinner than it, flush with the border-box edge
            // otherwise; its inline position is the content's.
            Some(space) if legend_index == Some(index) => {
                let extent = child.layout.margin_rect.w.max(0.0);
                let target = if rtl_block_flow {
                    content_x + content_w + rbox.padding_right + rbox.border_right - (space - extent) / 2.0 - extent
                } else {
                    content_x - rbox.padding_left - rbox.border_left + (space - extent) / 2.0
                };
                (target - child.layout.margin_rect.x, content_y - child.layout.margin_rect.y)
            }
            _ => (block_position(*offset, child.layout.margin_rect.w) - child.layout.margin_rect.x,
                content_y - child.layout.margin_rect.y),
        };
        if dx.abs() > 0.01 || dy.abs() > 0.01 {
            shift_rects(grid_child_mut(node, path), dx, dy);
        }
    }
    if let Some(space) = legend_space { node.layout.set_fieldset_legend_space(space); }
    let mut float_inline_end = 0.0f32;
    for ((path, _), rect) in float_paths.iter().zip(&float_rects) {
        let target_y = if line_left_bottom { content_y + inline_size - rect.x - rect.w }
            else { content_y + rect.x };
        let child = grid_child_ref(node, path);
        let dx = block_position(rect.y, rect.h) - child.layout.margin_rect.x;
        let dy = target_y - child.layout.margin_rect.y;
        if dx.abs() > 0.01 || dy.abs() > 0.01 {
            shift_rects(grid_child_mut(node, path), dx, dy);
        }
        float_inline_end = float_inline_end.max(target_y + rect.w - content_y);
    }
    // An auto inline size is the one percentages resolved against; children
    // that then grow past it (percentage padding) overflow it.
    let extent = if preferred_h.is_none() { inline_size } else { inline_extent };
    (content_w, extent.max(float_inline_end), ends, bands)
}

/// CSS 2.1 §9.5 in a vertical box: a same-mode block child's line boxes
/// shorten beside the floats it shares the block formatting context with.
/// `cursor` is its margin-box block-start offset; the floats are in the
/// parent's logical space, which the child's logical pass shifts by it
/// (Chrome: beside a 50x60 `float:left` in a vertical-rl box, columns of
/// 20px glyphs start at y=60 until they pass the float's block extent).
#[allow(clippy::too_many_arguments)]
fn flow_vertical_child_around_floats(
    engine: &LayoutEngine, node: &mut WebCore, path: &[usize], floats: &FloatContext, cursor: f32,
    preferred_h: Option<f32>, inline_size: f32, font_px: f32, root_font_px: f32,
) {
    let own_font_px = node.style.font_size_px(font_px, root_font_px);
    let mode = node.style.text.writing_mode;
    let child = grid_child_ref(node, path);
    // A same-mode block container's own flow takes the floats too
    // (`finish_vertical_flow`), for its floats and its children's lines: a
    // box holding only floats as well (WPT `float-contiguous-vlr-007`: the
    // `<div>`'s left floats start past the paragraph's float).
    if child.style.text.writing_mode != mode || node_establishes_bfc(child)
        || child.style.box_.position != Position::Static
        || !(crate::layout::inline_layout::vertical_flow_supported(child)
            || crate::layout::inline_layout::has_in_flow_block_children(child)
            || child.effective_children().iter().any(|float| float.style.box_.float != Float::None
                && float.used_display() != Display::None))
        || !floats.floats.iter().any(|float| float.clear > cursor)
    {
        return;
    }
    let mut constraints = Constraints::new(child.layout.last_containing_width,
        child.layout.margin_rect.x, child.layout.margin_rect.y, own_font_px, root_font_px);
    constraints.available_height = Some(inline_size);
    if preferred_h.is_some() && child.style.box_.height.is_auto() {
        constraints.forced_height = Some(child.layout.content_rect.h);
    }
    let mut shared = floats.clone();
    shared.origin_x = 0.0;
    shared.origin_y = -cursor;
    // Its cached float-free layout would otherwise be reused.
    let child = grid_child_mut(node, path);
    child.layout.layout_dirty = true;
    crate::layout::inline_layout::with_parent_floats(shared, || {
        engine.layout_box(child, &constraints);
    });
}

/// CSS 2.1 §9.5 in a vertical box: a formatting-context root's border box
/// may not overlap the floats beside it along the inline axis. Returns its
/// border-box range from line-left, and moves `cursor` past floats along the
/// block axis while a fixed inline size does not fit (Chrome: a `flow-root`
/// with auto height beside a 20px-tall `float:left` in a 150px-tall
/// vertical-rl box is 130px tall at y=20; at `height:140px` it moves past
/// the float to x=160). A same-mode box with an auto inline size fills the
/// range, as a horizontal one fills the width beside a float.
#[allow(clippy::too_many_arguments)]
fn vertical_bfc_float_band(
    engine: &LayoutEngine, node: &mut WebCore, path: &[usize], floats: &FloatContext, cursor: &mut f32,
    inline_size: f32, line_left_bottom: bool, font_px: f32, root_font_px: f32,
) -> Option<(f32, f32)> {
    let mode = node.style.text.writing_mode;
    loop {
        let child = grid_child_ref(node, path);
        let (mut left, mut right) = (0.0, inline_size);
        floats.margin_box_width(*cursor, child.layout.margin_rect.w.max(0.01), inline_size, &mut left, &mut right);
        if left <= 0.0 && right >= inline_size { return None; }
        let layout = &child.layout;
        let (left_margin, right_margin) = if line_left_bottom {
            (layout.resolved_margin_bottom, layout.resolved_margin_top)
        } else { (layout.resolved_margin_top, layout.resolved_margin_bottom) };
        let start = left_margin.max(left);
        let end = (inline_size - right_margin).min(right).max(start);
        let stretch = parallel_vertical(child.style.text.writing_mode, mode) && child.style.box_.height.is_auto();
        if !stretch && layout.border_rect.h > end - start + 0.5
            && let Some(next) = floats.next_clear_y(*cursor)
        {
            *cursor = next;
            continue;
        }
        if stretch {
            let forced = (end - start - (layout.border_rect.h - layout.content_rect.h)).max(0.0);
            if (layout.content_rect.h - forced).abs() > 0.01 {
                let own_font_px = node.style.font_size_px(font_px, root_font_px);
                let mut constraints = Constraints::new(layout.last_containing_width,
                    layout.margin_rect.x, layout.margin_rect.y, own_font_px, root_font_px);
                constraints.available_height = Some(inline_size);
                constraints.forced_height = Some(forced);
                engine.layout_box(grid_child_mut(node, path), &constraints);
            }
        }
        return Some((start, end));
    }
}

/// What the positioned children and the scroll/margin tail of a block pass
/// read from its in-flow finish (`finish_block_pass_in_flow`). That phase's
/// many locals are popped before the positioned children are laid out, so a
/// chain of nested absolute boxes does not carry them on the stack (row 55:
/// 4.7 KB a level in debug builds).
struct BlockFinishTail<'a> {
    abs_children: Vec<(BlockChildPath<'a>, usize)>,
    abs_static: BlockStaticPositions,
    vertical_abs_before: Vec<usize>,
    vertical_flow_ends: Vec<f32>,
    block_in_flow_paths: Vec<BlockChildPath<'a>>,
    last_in_flow_path: Option<BlockChildPath<'a>>,
    trimmed_static_limit: Option<f32>,
    vertical_static: bool,
    vertical_flow: bool,
    first_child_collapsed: bool,
    can_collapse_bottom: bool,
    first_margin_group: CollapsedMarginGroup,
    prev_bottom_group: CollapsedMarginGroup,
    child_y: f32,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
    left_gutter: f32,
    child_content_w: f32,
    containing_w: f32,
    float_bottom: f32,
    inline_bottom: f32,
}

// This phase runs after ordinary child recursion has unwound.
#[inline(never)]
fn finish_block_pass(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: &BlockPassGeometry, fc: &FloatContext, float_count_before: usize,
    is_bfc: bool, can_collapse_bottom: bool, state: BlockFinishState<'_>,
) -> f32 {
    let tail = finish_block_pass_in_flow(engine, node, rbox, c, geometry, fc, is_bfc, can_collapse_bottom, state);
    let BlockFinishTail { ref abs_children, ref abs_static, ref vertical_abs_before, ref vertical_flow_ends,
        trimmed_static_limit, vertical_static, vertical_flow, child_y, content_x, content_y, content_w, content_h,
        left_gutter, child_content_w, .. } = tail;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    // ─── Absolute/fixed children ──────────────────────────────────────────────
    // Use the padding box as the containing block for positioned children
    // (CSS: containing block for absolutely positioned elements is the padding box
    //  of the nearest positioned ancestor).
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        crate::layout::positioned_scrollport_rect(engine, node, left_gutter,
            (content_w - child_content_w - left_gutter).max(0.0))
    } else {
        engine.pos_cb.get()
    };
    for (index, (path, dom_idx)) in abs_children.iter().enumerate() {
        let (sx, sy) = abs_static.get(static_position_slot(index, *dom_idx));
        let sy = sy.map(|y| trimmed_static_limit.map_or(y, |limit: f32| y.min(limit)));
        crate::layout::layout_positioned_static(
            engine,
            grid_child_mut(node, path),
            containing_rect,
            font_px,
            root_font_px,
            sx,
            sy,
        );
        if place_outside_marker(node, path, font_px, root_font_px) { continue; }
        if let Some(&before) = vertical_abs_before.get(index)
            .filter(|_| vertical_static && grid_child_ref(node, path).used_display() != Display::None)
            // A top-layer box's static position is the ICB corner that
            // `layout_positioned_box` already took (css-position-3 §4.1;
            // WPT `static-position/top-layer-box-uses-icb-v*`, `-s*`).
            .filter(|_| grid_child_ref(node, path).top_layer_kind.is_none())
        {
            let block_offset = if vertical_flow { vertical_flow_ends.get(before).copied().unwrap_or(child_y) }
                else { 0.0 };
            place_vertical_static_position(node, path, content_x, content_y, content_w, content_h, block_offset);
            continue;
        }
        // Only force-shift to containing block origin when we have NO static position info.
        // When static position is available, layout_positioned_static already placed it correctly.
        if sx.is_none() && sy.is_none() {
            let child = grid_child_mut(node, path);
            let all_auto = child.style.box_.left.is_auto()
                && child.style.box_.right.is_auto()
                && child.style.box_.top.is_auto()
                && child.style.box_.bottom.is_auto();
            if all_auto && matches!(child.style.box_.position, Position::Absolute) {
                let dx = containing_rect.x - child.layout.border_rect.x;
                let dy = containing_rect.y - child.layout.border_rect.y;
                if dx != 0.0 || dy != 0.0 {
                    crate::layout::shift_rects(child, dx, dy);
                }
            }
        }
    }

    finish_block_pass_extents(engine, node, rbox, fc, float_count_before, is_bfc, &tail,
        geometry.auto_inline_bar)
}

/// The in-flow part of `finish_block_pass`: content height, vertical flow,
/// relative offsets and the box's rects.
#[inline(never)]
fn finish_block_pass_in_flow<'a>(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: &BlockPassGeometry, fc: &FloatContext, is_bfc: bool, can_collapse_bottom: bool,
    state: BlockFinishState<'a>,
) -> BlockFinishTail<'a> {
    let BlockPassGeometry { containing_w, mut content_w, content_x, content_y,
        child_content_w, left_gutter, margin_left, margin_right, preferred_h, .. } = *geometry;
    let BlockFinishState { clearance_through, all_through_top, mut child_y, inline_line_h, mut prev_bottom_group,
        first_child_collapsed, first_margin_group, last_in_flow_path,
        block_in_flow_paths, vertical_float_paths, vertical_abs_before, abs_children, abs_static } = state;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    // A vertical box with no in-flow content has no block size, so an auto
    // physical width is 0 rather than the horizontal stretch.
    if !matches!(node.style.text.writing_mode, WritingMode::HorizontalTB)
        && block_in_flow_paths.is_empty() && node.layout.line_cache.is_empty()
        && rbox.content_width.is_none() && inline_line_h == 0.0
        && node.effective_children().iter().all(|child| child.used_display() == Display::None
            || matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            || (child.is_text_node() && child.text.chars().all(|c| c.is_ascii_whitespace())))
    {
        content_w = engine.res_len(&node.style.box_.min_width, font_px, containing_w, root_font_px).max(0.0)
            .max(content_w - child_content_w);
    }
    let vertical_flow = !matches!(node.style.text.writing_mode, WritingMode::HorizontalTB)
        && (!block_in_flow_paths.is_empty() || !vertical_float_paths.is_empty())
        && node.layout.line_cache.is_empty();
    // A vertical box with no in-flow content still gives its absolutely
    // positioned children a vertical static position, at its block-start
    // edge on its inline-start side (WPT css-writing-modes
    // `abs-pos-border-offset-001`: in a `vertical-lr; direction: rtl` box the
    // box sits at the bottom-left corner).
    let vertical_static = vertical_flow || (!matches!(node.style.text.writing_mode, WritingMode::HorizontalTB)
        && block_in_flow_paths.is_empty() && vertical_float_paths.is_empty()
        && node.layout.line_cache.is_empty());
    let (mut vertical_flow_ends, mut vertical_flow_bands) = (Vec::new(), Vec::new());
    if vertical_flow {
        // In a vertical box the vertical scrollbar crosses the block axis
        // (css-overflow-3 §3, CSS 2.1 §11.1.1): the children stack beside
        // it, and an auto block size (the physical width) grows by it, as
        // a horizontal-tb box's auto height grows by its horizontal bar
        // (WPT css-flexbox `cross-axis-scrollbar` reference: an empty
        // vertical-lr `overflow-y: scroll` box is one bar wide).
        let gutters = (content_w - child_content_w).max(0.0);
        // The horizontal bar crosses the inline axis: the children's inline
        // size is the height between the stable gutters and above an
        // always-present or auto bar (`WebCore::vertical_mode_inline_gutters_with`).
        let (top, bottom) = node.vertical_mode_inline_gutters_with(geometry.auto_inline_bar);
        let inline_h = preferred_h.map(|height| (height - top - bottom).max(0.0));
        let stacked_w;
        (stacked_w, child_y, vertical_flow_ends, vertical_flow_bands) = finish_vertical_flow(engine, node, rbox, c, inline_h,
            containing_w, child_content_w, gutters, content_x, content_y + top, is_bfc,
            &block_in_flow_paths, &vertical_float_paths, geometry.orthogonal_scrollport_limits);
        content_w = stacked_w + gutters;
        // The vertical pass lays children out again (against the final
        // inline size, beside floats), which rebuilds their inline runs
        // without the lines this box propagated after the first pass
        // (css-text-decor-3 §2.1; WPT css-text-decor
        // `text-decoration-inset-orthogonal-block-001`: an underlined
        // vertical inline-block's anonymous blocks lost their underline).
        // Propagation is idempotent, so children kept as laid out are unchanged.
        if let Some(parent) = text_decoration_source(engine, &node.style, font_px) {
            for path in &block_in_flow_paths {
                let child = grid_child_mut(node, path);
                let child_font_px = child.style.font_size_px(font_px, root_font_px);
                propagate_text_decoration_to_inline_runs(engine, child, &parent, child_font_px);
            }
        }
    }
    // css-contain-2 §3.3: a vertical box contained in its block axis (its
    // physical width) sizes that axis as if empty, from
    // `contain-intrinsic-width` (Chrome 155: `contain:size;
    // contain-intrinsic-size:25px 35px` in vertical-rl is 25px wide, 0px
    // without the intrinsic size).
    if !matches!(node.style.text.writing_mode, WritingMode::HorizontalTB)
        && rbox.content_width.is_none() && node.has_width_containment() && !node.skips_contents()
    {
        let min_w = engine.res_len(&node.style.box_.min_width, font_px, containing_w, root_font_px).max(0.0);
        let max_w = if node.style.box_.max_width.is_none() || node.style.box_.max_width.is_auto() { f32::INFINITY }
            else { engine.res_len(&node.style.box_.max_width, font_px, containing_w, root_font_px) };
        content_w = engine.contained_intrinsic_width_for_node(node, font_px, root_font_px).min(max_w).max(min_w);
    }

    // A vertical block may have replaced its provisional physical width
    // with the width of its own columns. Use that width (less the same
    // gutters) for its scroll extents and final positioned descendants.
    // Otherwise even an empty vertical scroller reports horizontal
    // overflow and shortens its vertical scrollbar's track.
    let child_content_w = if node.style.text.writing_mode != WritingMode::HorizontalTB {
        (content_w - (geometry.content_w - child_content_w)).max(0.0)
    } else { child_content_w };

    // css-box-4 §3.3.1: the trailing adjoining margin group ends at the
    // trimmed block-end edge, so it neither adds to the content height nor
    // collapses with this box's own block-end margin.
    let mut trimmed_static_limit = None;
    if margin_trim_sides(&node.style.margin_trim).1 && !vertical_flow && inline_line_h == 0.0
        && !block_in_flow_paths.is_empty()
    {
        child_y -= prev_bottom_group.value();
        // Absolute boxes after the trimmed group sit on the trimmed edge too.
        trimmed_static_limit = Some(content_y + child_y);
        prev_bottom_group = CollapsedMarginGroup::default();
        let paths: Vec<Vec<usize>> = block_in_flow_paths.iter().map(|path| path.to_vec()).collect();
        trim_trailing_block_margins(node, &paths, content_y, 0);
    }

    // Flush trailing inline line
    if inline_line_h > 0.0 {
        child_y += inline_line_h;
    }

    // ─── Parent-last-child bottom margin collapsing ───────────────────────────
    // The last child's block-end margin leaves the auto height as if it
    // collapsed with ours, even beside a `min-height`. It collapses unless
    // `min-height` raises that height; then it is dropped and overflows the
    // box (Chrome; WPT CSS2 `min-height-separates-margin`,
    // `margin-collapse-037`). Likewise when `max-height` lowers it: CSS 2.1
    // §10.7 then applies the height rules again with `max-height` as the
    // computed height, which is no longer `auto` (§8.3.1), and Chrome 157
    // drops the margin (WPT CSS2 `max-height-separates-margin`, css-break
    // `parallel-flow-trailing-margin-001/002`). A `max-height` that does not
    // clamp keeps the collapse. Known exception (user decision 2026-11-26,
    // following Chrome): WPT CSS2 `margin-collapse-038` expects the collapse
    // under a clamping `max-height` and fails.
    let collapse_candidate = !clearance_through && (can_collapse_bottom || (!is_bfc && preferred_h.is_none()
        && bottom_collapse_with_last_child(node, rbox, false)));
    // CSS 2.1 §8.3.1: when every in-flow child collapsed through this box's
    // top, the margins they carried belong to its top margin, even when its
    // bottom border keeps them from its bottom margin (Chrome 154: a
    // bottom-bordered box holding `<div style="margin:16px">` is only its
    // border tall; WPT CSS2 floats-clear `margin-collapse-157`).
    let all_through_top = all_through_top && inline_line_h == 0.0 && node.layout.line_cache.is_empty();
    let _last_child_collapsed_bottom = if last_in_flow_path.is_some() {
        if collapse_candidate || all_through_top {
            let lcb = prev_bottom_group.value();
            child_y -= lcb;
            lcb
        } else {
            0.0
        }
    } else {
        0.0
    };

    // ─── Content height ───────────────────────────────────────────────────────
    // Include float bottom when:
    // - This element is a BFC root (spec-correct), OR
    // - This element has its OWN directly floated children (practical fix —
    //   without this, containers collapse and subsequent siblings overlap).
    //   Only use own-float expansion for auto-height containers to avoid
    //   breaking elements with explicit heights.
    // ⛔ Only a block that ESTABLISHES a BFC is stretched to contain its floats
    // (CSS 2.1 §10.6.3). Everywhere else the float overflows and the parent's
    // auto height is computed as if it were not there — which is the whole
    // reason `overflow: hidden` and `display: flow-root` are used as clearfix.
    // Growing every container made `overflow: visible` behave like `hidden`: a
    // 60px float gave its parent 60px where a browser gives 0, and the overflow
    // that following content should flow around disappeared.
    // A vertical flow placed its own floats in logical axes; the horizontal
    // context's float bottoms do not describe them.
    // css-overflow-4 §5.4.1: a line-clamp container's floats do not extend
    // its automatic height (WPT `line-clamp-with-floats-005`).
    // A table cell establishes a BFC too (CSS 2.1 §9.4.1) and is laid out
    // in its own float context: a cell holding a 100px float and a 50px
    // block is 100px tall (Chrome 154; WPT CSS2 `floats-wrap-bfc-001-*`).
    let cell = matches!(node.used_display(), Display::TableCell | Display::TableHeaderCell);
    let float_bottom = if (is_bfc || cell) && !(vertical_flow && !vertical_float_paths.is_empty())
        && !node.style.is_line_clamp_container()
    {
        // BFC: fc.origin_y == content_y since we created our own FC
        fc.floats.iter().map(|f| f.clear).fold(0.0f32, f32::max)
    } else {
        0.0
    };
    let empty_editing_host = node.effective_children().is_empty()
        && node.layout.line_cache.is_empty()
        && node.attributes.get("contenteditable").is_some_and(|value| {
            value.is_empty()
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("plaintext-only")
        });
    // An outside marker sits on the list item's first line box, so an empty
    // item still has one (css-lists-3 §3; Chrome and Firefox agree).
    let empty_marker_item = node.layout.line_cache.is_empty()
        && outside_marker_paints(node)
        && node.effective_children().iter().all(|child| child.tag == "::marker" || child.is_text_node()
            && child.text.trim_matches([' ', '\t', '\n', '\r', '\u{c}']).is_empty()
            && child.style.text.white_space.collapse == crate::types::WhiteSpaceCollapse::Collapse);
    if empty_editing_host || empty_marker_item {
        let line_h = crate::layout::inline_layout::strut_line_height(
            engine,
            node,
            font_px,
            root_font_px,
            0.0,
        );
        // The marker sits on the strut's baseline, not the line's bottom
        // (Chrome 154: the disc of an empty item is where a block-only
        // item's is; WPT css-multicol `multicol-list-item-006`).
        let (strut_ascent, _) = crate::layout::inline_layout::strut_metrics(engine, node, font_px, root_font_px);
        let line_ascent = if empty_marker_item { strut_ascent.min(line_h).max(0.0) } else { line_h };
        node.layout.line_cache.push(LayoutLine {
            text_start: 0,
            text_length: 0,
            x: content_x
                + if node.style.text.direction == Direction::RTL {
                    content_w
                } else {
                    0.0
                },
            y: content_y,
            width: 0.0,
            height: line_h,
            ascent: line_ascent,
            descent: line_h - line_ascent,
            strut: None,
            extra_space_per_word: 0.0,
            extra_space_per_char: 0.0,
            word_justify_from: 0,
            text_x_offset: 0.0,
            visual_segments: Vec::new(),
            char_x: Vec::new(),
            has_clamped_continuation: false,
            char_x_key: 0,
            auto_hyphen_end: false,
        });
    }
    // Include inline content (line_cache) height
    let inline_bottom = if !node.layout.line_cache.is_empty() {
        let last = node.layout.line_cache.last().unwrap();
        last.y - content_y + last.height
    } else {
        0.0
    };
    let natural_h = if node.has_height_containment() {
        engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
    } else {
        child_y.max(float_bottom).max(inline_bottom)
    };
    // A clamp over block descendants ends the box after their Nth line; the
    // box's own inline lines are clamped during inline layout.
    if node.layout.clamped_descendant_line() {
        node.layout.set_clamped_descendant_line(false);
        clear_descendant_clamp_flags(&mut node.children);
    }
    hide_children_after_own_clamp(node);
    let clamps_descendants = node.layout.line_cache.is_empty() && !node.has_height_containment();
    let natural_h = match node.style.clamp_lines() {
        Some(limit) if limit > 0 && clamps_descendants => {
            let clamp = clamp_descendant_lines(&mut node.children, limit as usize);
            if clamp.is_some() { engine.note_clamped_line(); }
            node.layout.set_clamped_descendant_line(clamp.is_some());
            clamp.map_or(natural_h, |bottom| {
                // The boxes around the flagged line end after it, with their
                // bottom padding and borders (WPT `webkit-line-clamp-050`).
                let mut events = Vec::new();
                clamp_events(&node.children, &mut Vec::new(), &mut events);
                let flagged = events.iter().find_map(|event| match event {
                    ClampEvent::Line(path, line) if node_at(&node.children, path).layout.line_cache[*line]
                        .has_clamped_continuation => Some(path.clone()),
                    _ => None,
                });
                // A vertical flow ends at the clamp along its block axis, the
                // physical width (`vertical_clamp_end`); `bottom` is a
                // logical y in the flagged box's own space, so its atomic
                // inlines and floats after the line are found physically.
                if vertical_flow {
                    if let Some(path) = &flagged {
                        hide_vertical_content_after_clamp(node_at_mut(&mut node.children, path));
                    }
                    return natural_h;
                }
                if let Some(path) = &flagged {
                    hide_inline_content_below(node_at_mut(&mut node.children, path), bottom, false);
                }
                let height = flagged.map_or(bottom - content_y, |path|
                    clamp_chain_height(engine, &mut node.children, &path, bottom, 0.0, content_y, font_px, root_font_px, true));
                natural_h.min(height.max(0.0))
            })
        }
        // A height clamp takes the last clamp point where the box still
        // fits its height limit (css-overflow-4 §5.4.1 auto clamp point).
        None if clamps_descendants && node.style.clamps_by_height() => {
            let (_, max_h) = engine.resolved_content_height_limits(
                &node.style, rbox, c.available_height, font_px, root_font_px);
            let limit = preferred_h.map_or(max_h, |height| height.min(max_h));
            let clamp = (limit.is_finite() && natural_h > limit + 0.01).then(||
                auto_clamp_descendants(engine, node, content_y, limit, font_px, root_font_px)).flatten();
            node.layout.set_clamped_descendant_line(clamp.is_some());
            clamp.map_or(natural_h, |height| natural_h.min(height))
        }
        _ => natural_h,
    };

    // CSS 2.1 §11.1.1: an auto height makes room for a horizontal scrollbar
    // below the content (WPT `css-scrollbars/scrollbar-width-003`).
    let auto_hbar = if preferred_h.is_none() {
        let flow_w = node.layout.line_cache.iter()
            .map(|line| line.x + line.width - content_x)
            .fold(child_content_w, f32::max);
        crate::layout::auto_block_size_scrollbar(engine, node, content_x, content_y, flow_w, child_content_w)
    } else {
        0.0
    };
    let content_h = match preferred_h {
        // css-values-5 §6.2: `min-height: calc-size(auto, …)` passes the
        // automatic minimum through (WPT `calc-size-aspect-ratio-003`).
        Some(h) if rbox.ratio_has_content_height_minimum(node)
            && matches!(node.style.box_.min_height, CssLength::CalcSize(_)) =>
            h.max(super::calc_size_through(engine, &node.style.box_.min_height, &node.style, natural_h,
                rbox.inner_v_space(), c.available_height.unwrap_or(0.0), font_px, root_font_px)),
        Some(h) if rbox.ratio_has_content_height_minimum(node) => h.max(natural_h),
        Some(h) => h,
        None => natural_h + auto_hbar,
    };
    // css-values-5 §6.2: `height: calc-size(<basis>, …)` substitutes the
    // auto height (ratio-transferred or content) for `size`.
    let content_h = if rbox.content_height.is_none() && matches!(node.style.box_.height, CssLength::CalcSize(_)) {
        calc_size_block_height(engine, node, rbox, content_h, c.available_height, font_px, root_font_px)
    } else { content_h };

    // Apply min/max-height
    let (min_h, max_h) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    // The quirks body fill subtracts the body's used top margin, which a
    // first child's collapsing margin can enlarge (Chrome 154: a body whose
    // `<p style="margin-top:1em">` collapses through starts at 16px and is
    // filled to the viewport less 16 + 8, so nothing overflows; WPT
    // css-flexbox `percentage-size-quirks-003`).
    let min_h = if first_child_collapsed && preferred_h.is_none() && rbox.minimum_content_height > 0.0
        && engine.quirks_fill_nodes.get().1 == Some(node.node_id)
    {
        let own = CollapsedMarginGroup::from_margin(rbox.margin_top);
        let escaped = (own.adjoining(first_margin_group).value() - rbox.margin_top).max(0.0);
        let fill = (rbox.minimum_content_height - escaped).max(0.0);
        // Only when the fill is what set the minimum (no larger `min-height`).
        if (min_h - rbox.minimum_content_height).abs() < 0.01 { fill } else { min_h }
    } else { min_h };
    let unclamped_h = content_h;
    let content_h = content_h.clamp(min_h, max_h);
    let can_collapse_bottom = collapse_candidate && (content_h - unclamped_h).abs() <= 0.01;

    if node.style.text.writing_mode != WritingMode::HorizontalTB && node.layout.line_cache.is_empty() {
        // The inline-start edge of vertical RTL flow is the content bottom.
        // Wait for used height (including min/max and aspect ratio) before mapping.
        let start_bottom = inline_start_side(node.style.text.writing_mode, node.style.text.direction)
            == PhysicalSide::Bottom;
        // The children's inline space lies between the inline-axis gutters.
        let (top_gutter, bottom_gutter) = node.vertical_mode_inline_gutters_with(geometry.auto_inline_bar);
        let content_y = content_y + top_gutter;
        let content_h = (content_h - top_gutter - bottom_gutter).max(0.0);
        for (index, path) in block_in_flow_paths.iter().enumerate() {
            let child = grid_child_ref(node, path);
            let target_y = if let Some(&Some((start, end))) = vertical_flow_bands.get(index) {
                // A formatting-context root beside floats: its border box
                // takes the inline-start end of the free range.
                let (top, bottom) = if node.style.text.writing_mode == WritingMode::SidewaysLR {
                    (content_y + content_h - end, content_y + content_h - start)
                } else { (content_y + start, content_y + end) };
                let border_y = if start_bottom { bottom - child.layout.border_rect.h } else { top };
                border_y - (child.layout.border_rect.y - child.layout.margin_rect.y)
            } else {
                // CSS 2.1 §10.3.3 along the inline axis: `auto` margins on
                // the physical top/bottom take the free inline space (one
                // auto margin all of it, two an equal share; none leaves the
                // box at inline-start). Over-constrained, they are zero and
                // the box keeps its inline-start edge, overflowing at the
                // inline-end side (bottom, or top when inline-start is the
                // bottom). WPT css-text `text-group-align-*-vlr` references
                // centre a `height: min-content` block with `margin-inline: auto`.
                let free = content_h - child.layout.margin_rect.h;
                let spacing = &child.style.spacing;
                content_y + if free < 0.0 {
                    if start_bottom { free } else { 0.0 }
                } else {
                    match (spacing.margin_top.is_auto(), spacing.margin_bottom.is_auto()) {
                        // Floored like a horizontal block's pair of auto margins
                        // (CSS 2.1 §10.3.3 below), as `text-group-align: center` is.
                        (true, true) => (free / 2.0).floor(),
                        (true, false) => free,
                        (false, true) => 0.0,
                        (false, false) => if start_bottom { free } else { 0.0 },
                    }
                }
            };
            let dy = target_y - child.layout.margin_rect.y;
            if dy.abs() > 0.01 {
                shift_rects(grid_child_mut(node, path), 0.0, dy);
            }
            let child_font_px = grid_child_ref(node, path)
                .style
                .font_size_px(font_px, root_font_px);
            let cb_rtl = containing_block_rtl(node);
            apply_relative_offset_in(
                engine,
                grid_child_mut(node, path),
                child_font_px,
                child_content_w,
                geometry.child_h,
                cb_rtl,
                root_font_px,
            );
        }
    }

    align_flow_content(node, natural_h, content_h - auto_hbar);

    // ─── Build rects ──────────────────────────────────────────────────────────
    build_box_rects(
        node,
        rbox,
        // The gutter offsets the child scrollport, not the container's box.
        content_x - left_gutter,
        content_y,
        content_w,
        content_h,
        margin_left,
        margin_right,
    );

    BlockFinishTail { abs_children, abs_static, vertical_abs_before, vertical_flow_ends, block_in_flow_paths,
        last_in_flow_path, trimmed_static_limit, vertical_static, vertical_flow, first_child_collapsed,
        can_collapse_bottom, first_margin_group, prev_bottom_group, child_y, content_x, content_y, content_w,
        content_h, left_gutter, child_content_w, containing_w, float_bottom, inline_bottom }
}

/// The tail of `finish_block_pass`, after the positioned children: scroll
/// extents (which include them) and the margins passed to the parent.
#[inline(never)]
fn finish_block_pass_extents(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, fc: &FloatContext,
    float_count_before: usize, is_bfc: bool, tail: &BlockFinishTail<'_>, auto_inline_bar: bool,
) -> f32 {
    let BlockFinishTail { ref block_in_flow_paths, ref last_in_flow_path, first_child_collapsed, can_collapse_bottom,
        first_margin_group, prev_bottom_group, child_y, content_x, content_y, content_h, child_content_w,
        containing_w, float_bottom, inline_bottom, .. } = *tail;
    // Positioned children must be in this pass's coordinates before their
    // bounds contribute to the local scroll extent (including temporary origins).
    // ─── Scroll extent ────────────────────────────────────────────────────────
    let flow_scroll_w = node
        .layout
        .line_cache
        .iter()
        .map(|line| line.x + line.width - content_x)
        .fold(child_content_w, f32::max);
    // css-overflow-3 §2.2: a scroll container's scrollable overflow reaches
    // the end of its in-flow content (Chrome 156: a 200px child shifted up
    // 150px still gives `scrollHeight` 200). A box with visible overflow is
    // only the union of its own box and its children's actual rects, so a
    // relatively positioned or transformed block child counts where it
    // ended up, not at its static position (Chrome 156: the same child in a
    // 100px visible wrapper of a 100px scroller gives 100; WPT css-overflow
    // `overflow-clip-margin-007/-012` references, a 20000px `top: -10000px`
    // block in a 15000px body, document height 15016).
    // The document element keeps the viewport's in-flow floor; a body whose
    // overflow reaches the viewport is still an ordinary visible box here.
    // A vertical flow's `child_y` is its children's inline extent by margin
    // boxes (`finish_vertical_flow`), which a visible box passes up no more
    // than a horizontal one does (Chrome 157: a 100px vertical-lr scroller
    // holding a 50px wrapper around a 150px child with `margin-bottom:
    // 20px` scrolls 150).
    let own_flow_only = !node.layout.is_document_element
        && !crate::layout::inline_layout::in_logical_flow()
        && {
            // An `overflow: clip` box is not a scroll container either
            // (`scroll_extents_from_children`, `actual_rects_only`).
            let overflow = node.used_overflow();
            matches!(overflow.0, Overflow::Visible | Overflow::Clip)
                && matches!(overflow.1, Overflow::Visible | Overflow::Clip)
        };
    let flow_scroll_h = if own_flow_only { float_bottom.max(inline_bottom) }
        else { child_y.max(float_bottom).max(inline_bottom) };
    let scrollport_y = super::bottom_start_block_scrollport_y(engine, node, auto_inline_bar);
    super::settle_scroll_extents_with_y(engine, node, (content_x, content_y),
        (child_content_w, content_h), flow_scroll_w, flow_scroll_h, scrollport_y);

    // ─── Collapsed margins (pass-through to parent) ───────────────────────────
    let mut top_group = CollapsedMarginGroup::from_margin(rbox.margin_top);
    let mut bottom_group = CollapsedMarginGroup::from_margin(rbox.margin_bottom);

    if !is_bfc && is_empty_block(node, rbox) {
        // Empty descendants do not separate the parent's adjoining margins.
        // With either edge trimmed, theirs all adjoin it and are discarded.
        let mut own = top_group;
        let trimmed = margin_trim_sides(&node.style.margin_trim) != (false, false);
        for path in block_in_flow_paths.iter().filter(|_| !trimmed) {
            let child = grid_child_ref(node, path);
            own = own.adjoining(child.layout.collapsed_margin_top_group())
                .adjoining(child.layout.collapsed_margin_bottom_group());
        }
        top_group = own;
    } else {
        // Parent-first-child collapsing
        if first_child_collapsed {
            top_group = top_group.adjoining(first_margin_group);
        }
        // Parent-last-child collapsing
        if can_collapse_bottom {
            if last_in_flow_path.is_some() {
                bottom_group = bottom_group.adjoining(prev_bottom_group);
            }
        }
    }
    node.layout.set_collapsed_margin_groups(top_group, bottom_group);


    // ─── Relative offsets ─────────────────────────────────────────────────────
    // (already applied per-child above; nothing more needed here)

    set_clamp_float_clips(engine, node);
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = containing_w;
    node.layout.escaping_float_count = if is_bfc {
        0
    } else {
        fc.floats.len().saturating_sub(float_count_before).min(u16::MAX as usize) as u16
    };

    node.layout.margin_rect.h
}

// Resolve the pass geometry without keeping sizing temporaries across recursion.
/// The content box's available width and its resolved `min-width` /
/// `max-width` (content-box px; `max ≥ min`).
/// css-values-5 §6.2: `width: calc-size(auto | stretch, …)` from the auto
/// width (intrinsic bases resolve in `intrinsic_width_with_content_height`).
/// Out of line so the recursive block frame stays lean.
#[inline(never)]
pub(super) fn calc_size_block_width(engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, auto_w: f32,
    containing_w: f32, font_px: f32, root_font_px: f32) -> f32 {
    match &node.style.box_.width {
        CssLength::CalcSize(value) if value.intrinsic_basis().is_none()
            && value.basis != crate::types::CalcSizeBasis::Any =>
            super::calc_size_content(engine, value, &node.style, auto_w, rbox.inner_h_space(), containing_w,
                font_px, root_font_px),
        _ => auto_w,
    }
}

/// css-values-5 §6.2: `height: calc-size(<basis>, …)` substitutes the auto
/// height (ratio-transferred or content) for `size`.
#[inline(never)]
pub(super) fn calc_size_block_height(engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, auto_h: f32,
    containing_h: Option<f32>, font_px: f32, root_font_px: f32) -> f32 {
    match &node.style.box_.height {
        CssLength::CalcSize(value) if value.basis != crate::types::CalcSizeBasis::Any =>
            super::calc_size_content(engine, value, &node.style, auto_h, rbox.inner_v_space(),
                containing_h.unwrap_or(0.0), font_px, root_font_px),
        _ => auto_h,
    }
}

fn content_width_limits(engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, containing_w: f32,
    font_px: f32, root_font_px: f32) -> (f32, f32, f32) {
    // Apply min/max-width constraints, converting from border-box to content-box when needed.
    // CSS: with box-sizing:border-box, min/max-width refer to the border box, not the content box.
    let bb_extra = if node.style.box_.box_sizing == crate::types::BoxSizing::BorderBox {
        rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
    } else {
        0.0
    };
    // The available width an intrinsic keyword on min-/max-width measures
    // against. A keyword names a CONTENT size directly, so `box-sizing` has
    // nothing to convert and `bb_extra` does not apply to it.
    let avail_w = (containing_w - rbox.h_space()).max(0.0);
    let min_w = match engine.res_len_sizing(
        &node.style.box_.min_width,
        node,
        avail_w,
        font_px,
        containing_w,
        root_font_px,
    ) {
        Some(v) => v,
        None => {
            let v = engine.res_len(&node.style.box_.min_width, font_px, containing_w, root_font_px);
            (v - bb_extra).max(0.0)
        }
    };
    let max_w = match engine.res_len_sizing(
        &node.style.box_.max_width,
        node,
        avail_w,
        font_px,
        containing_w,
        root_font_px,
    ) {
        Some(v) => v,
        None if node.style.box_.max_width.is_none() || node.style.box_.max_width.is_auto() => f32::MAX,
        None => {
            let v = engine.res_len(&node.style.box_.max_width, font_px, containing_w, root_font_px);
            (v - bb_extra).max(0.0)
        }
    };
    let max_w = max_w.max(min_w);
    (avail_w, min_w, max_w)
}

#[inline(never)]
fn prepare_block_geometry(
    engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, c: &Constraints,
    parent_fc: Option<&FloatContext>, is_bfc: bool, auto_scrollbar_present: bool, auto_inline_bar: bool,
) -> BlockPassGeometry {
    let mut containing_w = c.available_width;
    let mut x = c.x;
    let y = c.y;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    // **This block IS its children's containing block, height included.**
    //
    // CSS 2.1 §10.5: a percentage height resolves against the containing
    // block's height when that height is definite, and is `auto` when it is
    // not. `resolve_box_vp` implements exactly that and reads the height from
    // `Constraints::available_height` — which block layout never set, so every
    // child of every block saw `None` and every percentage height in the
    // engine collapsed to zero.
    //
    // The tell was an app shell: `html, body { height: 100% }` with a
    // `height: 100%` root box rendered a blank page, and Flutter — whose
    // `Scaffold` is `height: 100%` and whose `Expanded` is `flex: 1` — laid
    // every row out at zero height inside a full-width row that was placed
    // perfectly. Horizontal was right and vertical was empty, which is what
    // "widths resolve against a width nobody forgot to pass" looks like.
    // An inline wrapper is not a new height containing block. Block-level
    // content inside it still resolves percentage height against the definite
    // containing block supplied by its parent.
    if is_bfc && matches!(node.style.box_.float, Float::None) && rbox.content_width.is_none() {
        if let Some(fc) = parent_fc.as_ref() {
            (x, containing_w) = bfc_float_band(fc, rbox, c,
                bfc_minimum_border_width(engine, &node.style, rbox, c));
        }
    }

    // Reuse only this immutable sizing interval, never the mutable child pass.
    // Single-keyword and definite sizing avoid the eligibility subtree walk.
    let intrinsic_minimum = node.style.box_.min_width.intrinsic().is_some();
    let intrinsic_maximum = node.style.box_.max_width.intrinsic().is_some();
    let repeated_intrinsic_width = (intrinsic_minimum && intrinsic_maximum)
        || (rbox.content_width.is_none() && node.style.box_.width.intrinsic().is_some()
            && (intrinsic_minimum || intrinsic_maximum));
    #[cfg(test)]
    let repeated_intrinsic_width = repeated_intrinsic_width
        && !BLOCK_REPEAT_WIDTH_MEASUREMENTS.with(|flag| flag.get());
    let width_measurements = repeated_intrinsic_width
        .then(|| engine.intrinsic_measurement_memo.begin(engine, node));
    // These single-bound keywords do not consume the fallback available size.
    // Keep callback-bearing engines on the old evaluation path.
    let keyword_replaces_fallback = matches!(node.style.box_.width.intrinsic(),
        Some(CssLength::MinContent | CssLength::MaxContent))
        && engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let keyword_replaces_fallback = keyword_replaces_fallback
        && !BLOCK_REPEAT_WIDTH_MEASUREMENTS.with(|flag| flag.get());

    // Content width: respect box-sizing (already resolved in rbox via resolve_box).
    let raw_w = match rbox.content_width {
        Some(w) => w,
        None => {
            if matches!(
                node.used_display(),
                Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
            ) {
                if keyword_replaces_fallback
                    || super::inline_layout::has_percentage_width_table_child(node)
                {
                    (containing_w - rbox.h_space()).max(0.0)
                } else {
                    let mc = engine.max_content_width(node, font_px, root_font_px);
                    if !node.style.text.white_space.allows_wrap() {
                        mc
                    } else {
                        (containing_w - rbox.h_space()).max(0.0).min(mc)
                    }
                }
            } else {
                (containing_w - rbox.h_space()).max(0.0)
            }
        }
    };

    // CSS Sizing §5: an intrinsic keyword sizes the box from its own content.
    // These read as `auto` everywhere that cannot measure content, so the
    // fallback above filled the containing block — a `width: min-content` box
    // came out full width. Here the node IS in hand, so they resolve.
    // Only when nothing definite was resolved: a forced size — the main size
    // flex hands its items — outranks the item's own intrinsic keyword.
    let raw_w = match node
        .style
        .box_.width
        .intrinsic()
        .filter(|_| rbox.content_width.is_none())
    {
        Some(kind) => engine.intrinsic_width_with_content_height(&kind, node, raw_w, font_px,
            root_font_px, containing_w,
            rbox.content_height.filter(|_| !node.style.box_.height.is_auto())),
        None => raw_w,
    };
    // css-values-5 §6.2: an `auto` or `stretch` basis is the auto width
    // above (intrinsic bases resolved in the match above).
    let raw_w = if rbox.content_width.is_none() && matches!(node.style.box_.width, CssLength::CalcSize(_)) {
        calc_size_block_width(engine, node, rbox, raw_w, containing_w, font_px, root_font_px)
    } else { raw_w };

    let (_, min_w, max_w) = content_width_limits(engine, node, rbox, containing_w, font_px, root_font_px);
    let content_w = raw_w.max(min_w).min(max_w);
    drop(width_measurements);

    // A definite inline size transfers through the preferred ratio before
    // descendants resolve percentage heights. The ratio uses the sizing box.
    let preferred_h = rbox.preferred_content_height(&node.style, content_w);
    let (min_h, max_h) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    let preferred_h = preferred_h.map(|height| height.clamp(min_h, max_h));
    let child_h = if preferred_h.is_none() && engine.quirks_fill_nodes.get().1 == Some(node.node_id)
        && rbox.minimum_content_height > 0.0 && engine.skips_for_quirks_percentage_height(node)
    {
        // The quirks-filled body hands its filled content height, not the
        // viewport's, to percentage heights it passes through (Chrome 154: a
        // `height:100%` child of a filled body in a 733px viewport is 717px;
        // WPT css-flexbox `percentage-max-height-004`).
        Some(rbox.minimum_content_height)
    } else if node.used_display() == Display::Inline
        || (node.tag == "anonymous-block" && !node.layout.details_content_box)
        || (preferred_h.is_none() && engine.skips_for_quirks_percentage_height(node))
    {
        c.available_height
    } else if c.forced_height_indefinite {
        // A fixed but indefinite height (a flexed column item whose column
        // has no definite height) is no percentage basis (css-flexbox-1 §9.8).
        None
    } else if node.style.text.writing_mode != WritingMode::HorizontalTB
        && node.vertical_mode_inline_gutters_with(auto_inline_bar) != (0.0, 0.0)
    {
        // A vertical box's inline-axis gutters (its horizontal bar and
        // stable gutters) come out of the children's inline size.
        let (top, bottom) = node.vertical_mode_inline_gutters_with(auto_inline_bar);
        preferred_h.map(|height| (height - top - bottom).max(0.0))
    } else if (node.used_overflow().0 == Overflow::Scroll
            || (auto_inline_bar && node.used_overflow().0 == Overflow::Auto))
        && node.reserves_horizontal_scrollbar() && !engine.uses_viewport_scrollbar(node)
    {
        // An always-present horizontal bar comes out of the scrollport the
        // children's percentage heights resolve against (CSS 2.1 §11.1.1;
        // WPT css-flexbox `content-height-with-scrollbars-ref`).
        preferred_h.map(|height| (height - node.style.scrollbar_width_px()).max(0.0))
    } else {
        preferred_h
    };
    // css-writing-modes-4 §7.3: with an indefinite height, an orthogonal
    // child's available inline size is this box's max-height when definite
    // and smaller than the initial containing block, else the ICB height
    // (WPT `available-size-020`: `min-height:30vh; max-height:50vh` gives
    // 50vh; a min-height above the max wins, as the clamp does). Wrappers
    // that pass their own containing height through pass this through too.
    // The ICB height itself is `None`: the vertical box falls back to the
    // viewport and records that read, so a viewport resize does not change
    // every horizontal box's constraints (only boxes that read it relayout).
    let passes_containing_height = node.used_display() == Display::Inline
        || (node.tag == "anonymous-block" && !node.layout.details_content_box)
        || (preferred_h.is_none() && engine.skips_for_quirks_percentage_height(node));
    //
    // The limit is also the nearest ancestor scrollport's inner size when that
    // is fixed, or its max size floored by its min size, and the smallest
    // of these applies (WPT `available-size-003/005/013/014/022/023`: an
    // auto-height parent inside a `height: 8ch; overflow: hidden` scroller
    // wraps its vertical child at 8ch). A scroll container hands its own term
    // down in place of its ancestors'; other boxes pass theirs on.
    let below_icb = |limit: f32| (limit.is_finite() && limit < engine.viewport_h).then_some(limit);
    let scroll_container = !matches!(node.used_overflow().1, Overflow::Visible | Overflow::Clip);
    // Only a scrollport's cap reaches grandchildren. Preserve its physical
    // height through a vertical box for a deeper horizontal formatting root.
    let nearest_scrollport_height = if scroll_container {
        child_h.or_else(|| max_h.is_finite().then_some(max_h.max(min_h)))
    } else {
        c.orthogonal_scrollport_limits.height()
    };
    let orthogonal_inline_limit = if node.style.text.writing_mode != WritingMode::HorizontalTB {
        None
    } else if passes_containing_height {
        c.orthogonal_inline_limit
    } else {
        let own = child_h.is_none().then(|| below_icb(max_h)).flatten();
        [own, nearest_scrollport_height.and_then(below_icb)].into_iter().flatten().reduce(f32::min)
    };

    // ── Scrollbar width reservation ───────────────────────────────────────────
    // A vertical scrollbar overlays the right edge of the content box.
    // Without reserving that space, children are laid out at full content_w and
    // their rightmost strip gets painted over by the scrollbar.
    //
    // • overflow-y: scroll → scrollbar is always present: always reserve.
    // • overflow-y: auto → reserve only after a measured first pass overflows.
    // The viewport scrollbar overlays the canvas; propagated overflow must
    // not also reserve a second scrollbar in the root/body content box.
    let (left_gutter, right_gutter) = super::vertical_scrollbar_gutters(engine, node, auto_scrollbar_present);
    let gutter_width = left_gutter + right_gutter;
    let child_content_w = (content_w - gutter_width).max(0.0);
    // Abspos boxes nested in this box's in-flow descendants take the
    // estimated padding box (`pos_cb`) as their containing block; a scroll
    // container's excludes its scrollbar gutters (CSS 2.1 §11.1.1), as the
    // direct children's final containing block does (WPT
    // `position-sticky-rendering-ref`: a `width:100%` indicator in a static
    // child of an `overflow-y:auto` scroller is 90px, not 100px).
    // So does the horizontal bar, once the height is known: a nested
    // `bottom: 0` box placed on the bar overflowed the port and turned on a
    // spurious `overflow-y: auto` bar (`layout::positioned_scrollport_rect`).
    if crate::layout::establishes_positioned_containing_block(node) {
        let estimate = engine.pos_cb.get();
        if (estimate.w - (content_w + rbox.padding_left + rbox.padding_right)).abs() < 0.01 {
            let rect = crate::layout::positioned_scrollport_within(engine, node, estimate, left_gutter,
                right_gutter, rbox.content_height.is_some());
            if rect != estimate { engine.pos_cb.set(rect); }
        }
    }

    // Auto margin centering (CSS 2.1 §10.3.3 / css-sizing): resolve after
    // min/max-width clamping so `width:auto; max-width:...; margin:0 auto`
    // centers the clamped box instead of sticking to inline-start.
    // CSS 2.1 §10.3.3 applies only to block-level non-replaced elements in normal flow.
    // Floats are out of normal flow; their auto horizontal margins compute to 0
    // (CSS 2.1 §10.3.5). Bootstrap/Visual Composer columns commonly combine
    // `float:left`, percentage widths, and inherited `margin:auto`, and those
    // columns must still sit side-by-side.
    // For inline-level elements (inline-block, inline-flex, etc.), auto margins evaluate to 0 (CSS 2.1 §10.3.10).
    let left_is_auto = node.style.spacing.margin_left.is_auto();
    let right_is_auto = node.style.spacing.margin_right.is_auto();
    let is_block_box = node.style.is_block_level()
        && !matches!(
            node.used_display(),
            Display::InlineBlock | Display::Inline | Display::InlineFlex | Display::InlineGrid
                | Display::InlineTable
        );
    let is_normal_flow_block = is_block_box && matches!(node.style.box_.float, Float::None);
    let orthogonal_scrollport_width = if matches!(node.used_overflow(),
        (Overflow::Visible | Overflow::Clip, Overflow::Visible | Overflow::Clip))
        || engine.uses_viewport_scrollbar(node)
    {
        c.orthogonal_scrollport_limits.width()
    } else {
        let sizes = &node.style.box_;
        // The nearest scroll container replaces an outer cap, even when
        // its width is indefinite. Widths filled by a parallel block use
        // the available space just as fixed resolved widths do.
        let stretches = is_normal_flow_block
            && node.style.text.writing_mode == WritingMode::HorizontalTB
            && node.style.box_parent_writing_mode == WritingMode::HorizontalTB
            && matches!(sizes.position, Position::Static | Position::Relative | Position::Sticky)
            && matches!(sizes.width, CssLength::Auto | CssLength::Stretch);
        let width = if rbox.content_width.is_some() || stretches {
            Some(child_content_w)
        } else if !sizes.max_width.is_auto() && !sizes.max_width.is_none() {
            Some((max_w - gutter_width).max(0.0))
        } else {
            None
        };
        width
    };
    let orthogonal_scrollport_limits = crate::types::OrthogonalScrollportLimits::new(
        orthogonal_scrollport_width, nearest_scrollport_height);
    let (margin_left, margin_right) = if is_normal_flow_block && (left_is_auto || right_is_auto) {
        let non_margin_space = rbox.border_left
            + rbox.padding_left
            + content_w
            + rbox.padding_right
            + rbox.border_right;
        let available = (containing_w - non_margin_space).max(0.0);
        if !node.style.box_.width.is_auto() || available > 0.0 {
            if left_is_auto && right_is_auto {
                let ml = (available / 2.0).floor();
                (ml, available - ml)
            } else if left_is_auto {
                (available - rbox.margin_right, rbox.margin_right)
            } else {
                (rbox.margin_left, available - rbox.margin_left)
            }
        } else {
            (rbox.margin_left, rbox.margin_right)
        }
    } else if !matches!(node.style.box_.float, Float::None) {
        (
            if left_is_auto { 0.0 } else { rbox.margin_left },
            if right_is_auto {
                0.0
            } else {
                rbox.margin_right
            },
        )
    } else {
        (rbox.margin_left, rbox.margin_right)
    };

    let content_x = x
        + margin_left
        + rbox.border_left
        + rbox.padding_left
        + left_gutter;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;
    BlockPassGeometry { containing_w, content_w, content_x, content_y,
        child_content_w, left_gutter, margin_left, margin_right, preferred_h, child_h, orthogonal_inline_limit,
        orthogonal_scrollport_limits, auto_inline_bar }
}
// Float and atomic-inline branches do not retain their temporaries on the
// ordinary recursive block path.
#[inline(never)]
fn layout_float_child(
    engine: &LayoutEngine, node: &mut WebCore, path: &[usize], c: &Constraints,
    geometry: &BlockPassGeometry, fc: &mut FloatContext, child_float: Float,
    float_child_y: f32, mut inline_x: f32, mut inline_line_start_x: f32,
    inline_line_paths: &[BlockChildPath<'_>],
) -> (f32, f32) {
    let BlockPassGeometry { child_content_w, content_x, content_y, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let child_c = |available_width: f32, cx: f32, cy: f32|
        geometry.child_constraints(available_width, cx, cy, font_px, root_font_px);
    let natural_constraints = child_c(child_content_w, content_x, content_y + float_child_y);
    if let Some(prepared) = prepare_float_constraints(engine, grid_child_ref(node, path), &natural_constraints) {
        engine.layout_box(grid_child_mut(node, path), &prepared);
    } else if let Some(width) = remembered_float_shrink(engine, grid_child_ref(node, path), &natural_constraints) {
        // The same clean float under the same constraints: its natural pass
        // would repeat the last one, so only the shrink pass runs (and hits
        // the layout cache). Without this, each level of nested floats laid
        // its subtree out twice (WPT `flexbox-justify-content-vert-001-ref`
        // parsed as HTML, where `<div/>` nests 30 floats, never finished).
        engine.layout_box(grid_child_mut(node, path),
            &Constraints { forced_width: Some(width), ..natural_constraints });
    } else {
        // Layout float to get natural size
        engine.layout_box(grid_child_mut(node, path), &natural_constraints);
        // Tables already shrink using their column widths and border spacing.
        if grid_child_ref(node, path).style.box_.width.is_auto()
            && !grid_child_ref(node, path).skips_contents()
            && grid_child_ref(node, path).style.box_.display != Display::Table
        {
            // A laid-out line omits nested floats and may already be
            // wrapped. It cannot substitute for preferred intrinsic sizes.
            if let Some(shrink_c) = float_shrink_constraints_after_layout(
                engine, grid_child_ref(node, path), &natural_constraints,
            ) {
                engine.layout_box(grid_child_mut(node, path), &shrink_c);
                let child = grid_child_ref(node, path);
                if let Some(width) = shrink_c.forced_width && child.node_id != 0 {
                    engine.float_shrink_memo.borrow_mut().insert(child.node_id, (natural_constraints, width));
                }
            }
        }
    }
    let ch = grid_child_ref(node, path);
    let signed_outer_w = ch.layout.border_rect.w
        + ch.layout.resolved_margin_left
        + ch.layout.resolved_margin_right;
    let float_w =
        if ch.layout.resolved_margin_left < 0.0 || ch.layout.resolved_margin_right < 0.0 {
            signed_outer_w
        } else {
            ch.layout.margin_rect.w.max(0.0)
        };
    let float_h = super::float_margin_box_height(ch);
    let side = if child_float == Float::Left {
        FloatSide::Left
    } else {
        FloatSide::Right
    };
    let local_x = content_x - fc.origin_x;
    // A float a column flow pushed down sits no higher than its floor
    // (`FloatFloorScope`; CSS 2.1 §9.5.1 bounds a float's top from above
    // only, so a lower one is a legal placement).
    let float_top = float_floor(ch.node_id).map_or(content_y + float_child_y, |floor|
        (content_y + float_child_y).max(floor));
    let image_shape = crate::layout::FloatImageShapeScope::enter(ch);
    let placed = fc.place_float_in(
        engine,
        ch.style.font_size_px(font_px, root_font_px),
        local_x,
        float_top - fc.origin_y,
        float_w,
        float_h,
        child_content_w,
        side,
        &ch.style.shape_outside,
        engine.res_len_for_style(
            &ch.style,
            &ch.style.shape_margin,
            ch.style.font_size_px(font_px, root_font_px),
            child_content_w,
            root_font_px,
        ),
        crate::layout::float_shape_reference(&ch.style, &ch.layout, root_font_px),
    );
    drop(image_shape);
    let ch = grid_child_ref(node, path);
    // ⛔ Back into document space through the CONTEXT's origin, which is
    // where `placed` is measured from — not through this block's own
    // content top. The two are the same only while a block owns its
    // context; once it shares a parent's they differ by exactly the
    // offset between them, and every float in a shared context landed
    // that far down the page.
    let dx = content_x + placed.x - ch.layout.margin_rect.x;
    let dy = fc.origin_y + placed.y - ch.layout.margin_rect.y;
    shift_rects(grid_child_mut(node, path), dx, dy);

    // A LEFT float takes the near edge of the line it lands on, so any
    // inline content already placed there slides right by as much as
    // the float occupies. A right float takes the far edge and moves
    // nothing.
    if child_float == Float::Left && !inline_line_paths.is_empty() {
        let new_start = placed.x + float_w;
        let dx = new_start - inline_line_start_x;
        if dx > 0.01 {
            for p in inline_line_paths {
                shift_rects(grid_child_mut(node, p), dx, 0.0);
            }
            inline_x += dx;
            inline_line_start_x = new_start;
        }
    }

    if matches!(
        grid_child_ref(node, path).style.box_.position,
        Position::Relative | Position::Sticky
    ) {
        let rel_font_px = grid_child_ref(node, path)
            .style
            .font_size_px(font_px, root_font_px);
        let cb_rtl = containing_block_rtl(node);
        apply_relative_offset_in(
            engine,
            grid_child_mut(node, path),
            rel_font_px,
            child_content_w,
            geometry.child_h,
            cb_rtl,
            root_font_px,
        );
    }
    (inline_x, inline_line_start_x)
}

#[inline(never)]
fn layout_inline_child<'a>(
    engine: &LayoutEngine, node: &mut WebCore, child_path: BlockChildPath<'a>,
    c: &Constraints, geometry: &BlockPassGeometry, decorating_style: Option<&ComputedStyle>,
    mut child_y: f32, mut inline_x: f32, mut inline_line_start_x: f32,
    mut inline_line_h: f32, inline_line_paths: &mut Vec<BlockChildPath<'a>>,
) -> (f32, f32, f32, f32) {
    let BlockPassGeometry { child_content_w, content_x, content_y, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let child_c = |available_width: f32, cx: f32, cy: f32|
        geometry.child_constraints(available_width, cx, cy, font_px, root_font_px);
    let path: &[usize] = &child_path;
    if is_empty_line_neutral_inline(grid_child_ref(node, path)) {
        return (child_y, inline_x, inline_line_start_x, inline_line_h);
    }
    let is_whitespace_only_text = grid_child_ref(node, path).is_text_node()
        && grid_child_ref(node, path)
            .text
            .chars()
            .all(|c| c.is_ascii_whitespace());
    if node.layout.line_cache.is_empty() && !is_whitespace_only_text {
        engine.layout_box(
            grid_child_mut(node, path),
            &child_c(child_content_w, content_x, content_y + child_y),
        );
        // Shrink-to-fit for inline children (inline, inline-block, inline-flex, inline-grid)
        let ch = grid_child_ref(node, path);
        if ch.style.box_.width.is_auto()
            && !ch.skips_contents()
            && !super::inline_layout::has_percentage_width_table_child(ch)
        {
            let max_line_w = ch
                .layout
                .line_cache
                .iter()
                .map(|l| l.width)
                .fold(0.0_f32, f32::max);
            let intrinsic_w = if max_line_w > 0.0 {
                max_line_w
            } else {
                engine.max_content_width(ch, font_px, root_font_px)
            };
            if intrinsic_w > 0.0 {
                let shrink_w = intrinsic_w
                    + ch.layout.resolved_pad_left
                    + ch.layout.resolved_pad_right
                    + ch.layout.resolved_border_left
                    + ch.layout.resolved_border_right
                    + ch.layout.resolved_margin_left
                    + ch.layout.resolved_margin_right;
                if shrink_w < child_content_w {
                    engine.layout_box(
                        grid_child_mut(node, path),
                        &child_c(shrink_w, content_x, content_y + child_y),
                    );
                }
            }
        }

        if let Some(parent) = decorating_style {
            let child = grid_child_mut(node, path);
            let child_font_px = child.style.font_size_px(font_px, root_font_px);
            propagate_text_decoration_to_inline_runs(engine, child, parent, child_font_px);
        }

        let ch = grid_child_ref(node, path);
        let child_mw = ch.layout.margin_rect.w;
        let child_mh = ch.layout.margin_rect.h;
        // Inline layout has already discarded phantom lines. Do not
        // synthesize an anonymous strut for that empty result.
        let phantom_inline = ch.used_display() == Display::Inline
            && !ch.is_atomic_inline_replaced()
            && ch.tag != "br"
            && child_mh == 0.0
            && ch.layout.line_cache.is_empty()
            && ch.layout.resolved_pad_left == 0.0
            && ch.layout.resolved_pad_right == 0.0
            && ch.layout.resolved_border_left == 0.0
            && ch.layout.resolved_border_right == 0.0
            && ch.layout.resolved_margin_left == 0.0
            && ch.layout.resolved_margin_right == 0.0;

        if inline_x > 0.0 && inline_x + child_mw > child_content_w {
            child_y += inline_line_h;
            inline_x = 0.0;
            inline_line_start_x = 0.0;
            inline_line_paths.clear();
            inline_line_h = 0.0;
        }
        if inline_x < inline_line_start_x {
            inline_x = inline_line_start_x;
        }

        let ch = grid_child_ref(node, path);
        let dx = content_x + inline_x - ch.layout.margin_rect.x;
        let dy = content_y + child_y - ch.layout.margin_rect.y;
        if dx.abs() > 0.01 || dy.abs() > 0.01 {
            shift_rects(grid_child_mut(node, path), dx, dy);
        }

        if !phantom_inline {
            inline_x += child_mw;
            inline_line_paths.push(child_path);
            // Atomic inlines sit on a baseline and still need the
            // anonymous line's strut descent below them, except under the
            // quirks line height calculation quirk, where a textless line
            // has no strut.
            let line_min = if engine.line_height_quirks.get() {
                child_mh
            } else {
                crate::layout::inline_layout::strut_line_height(
                    engine,
                    node,
                    font_px,
                    root_font_px,
                    child_mh,
                )
            };
            if line_min > inline_line_h {
                inline_line_h = line_min;
            }
        }

        if matches!(
            grid_child_ref(node, path).style.box_.position,
            Position::Relative | Position::Sticky
        ) {
            let rel_font_px = grid_child_ref(node, path)
                .style
                .font_size_px(font_px, root_font_px);
            let cb_rtl = containing_block_rtl(node);
            apply_relative_offset_in(
                engine,
                grid_child_mut(node, path),
                rel_font_px,
                child_content_w,
                geometry.child_h,
                cb_rtl,
                root_font_px,
            );
        }
    }
    (child_y, inline_x, inline_line_start_x, inline_line_h)
}
#[inline(never)]
/// Whether the containing block `node` gives its block children is
/// right-to-left. An inline wrapper around blocks is not their containing
/// block: its nearest block container ancestor is, so the wrapper uses that
/// box's direction (CSS 2.1 §10.1, §10.3.3).
fn containing_block_rtl(node: &WebCore) -> bool {
    if node.used_display() == Display::Inline && let Some(rtl) = node.layout.wrapper_cb_rtl() {
        return rtl;
    }
    node.style.text.direction == Direction::RTL
}

#[derive(Clone, Copy)]
struct PageInsetBasis {
    width: f32,
    /// Change in the ancestor content origin still to apply to a descendant.
    inline_shift: f32,
    border_width: f32,
}

#[derive(Clone, Copy)]
struct NestedPageInlineGeometry {
    width: f32,
    content_x: f32,
    border_x: f32,
    border_width: f32,
}

/// The line breaker's width and inline offset relative to the first layout.
pub(crate) struct PageParagraphWidths {
    pub(crate) owner: u32,
    lines: Vec<(f32, f32)>,
}

impl PageParagraphWidths {
    pub(crate) fn at(&self, line: usize) -> (f32, f32) {
        self.lines[line.min(self.lines.len() - 1)]
    }
}

pub(crate) type SharedPageParagraphWidths = std::sync::Arc<Vec<PageParagraphWidths>>;

struct PageParagraphScope<'a> {
    engine: &'a LayoutEngine,
    previous: Option<SharedPageParagraphWidths>,
}

impl<'a> PageParagraphScope<'a> {
    fn enter(engine: &'a LayoutEngine, widths: SharedPageParagraphWidths) -> Self {
        let previous = engine.page_paragraph_widths.replace(Some(widths));
        Self { engine, previous }
    }
}

impl Drop for PageParagraphScope<'_> {
    fn drop(&mut self) {
        *self.engine.page_paragraph_widths.borrow_mut() = self.previous.take();
    }
}

#[inline(never)]
fn nested_page_block_inline_geometry(engine: &LayoutEngine, block: &WebCore,
    available: f32, font: f32, root_font: f32, parent_rtl: bool) -> NestedPageInlineGeometry {
    let resolved = engine.res_box_for_node(block, font, available, root_font);
    let constraints = Constraints::new(available, 0.0, 0.0, font, root_font);
    // This query uses the block sizing rules without publishing a new
    // positioned containing block for the continuous layout.
    let saved_pos_cb = engine.pos_cb.get();
    let geometry = prepare_block_geometry(engine, block, &resolved, &constraints, None, false, false, false);
    engine.pos_cb.set(saved_pos_cb);
    let right_aligned = parent_rtl && !block.style.spacing.margin_left.is_auto()
        && !block.style.spacing.margin_right.is_auto();
    // The containing block's direction decides which margin is kept when
    // the normal-flow block width is over-constrained (CSS 2.1 §10.3.3).
    let dx = if right_aligned { available - geometry.content_w - resolved.h_space() } else { 0.0 };
    NestedPageInlineGeometry { width: geometry.child_content_w,
        content_x: geometry.content_x + dx, border_x: geometry.margin_left + dx,
        border_width: geometry.content_w + resolved.inner_h_space() }
}

fn paged_paragraph_interval(engine: &LayoutEngine, root: &WebCore, path: &[usize],
    mut width: f32, mut font: f32, root_font: f32, mut rtl: bool) -> (f32, f32) {
    let mut block = root;
    let mut indices = path.iter();
    let mut x = 0.0;
    loop {
        font = block.style.font_size_px(font, root_font);
        let geometry = nested_page_block_inline_geometry(engine, block, width, font, root_font, rtl);
        x += geometry.content_x;
        width = geometry.width;
        let Some(&index) = indices.next() else { return (x, width) };
        rtl = containing_block_rtl(block);
        block = &block.effective_children()[index];
    }
}

struct PagedParagraph<'a> {
    path: &'a [usize],
    owner: u32,
    measured_width: f32,
    baseline: (f32, f32),
}

fn paged_paragraph_has_inline_text_flow(node: &WebCore) -> bool {
    let mut pending: Vec<_> = node.effective_children().iter().collect();
    while let Some(child) = pending.pop() {
        if child.is_text_node() || child.used_display() == Display::None { continue; }
        if child.used_display() != Display::Inline || super::inline_layout::is_atomic_inline_child(child, false)
            || child.style.box_.position != Position::Static || child.style.box_.float != Float::None
            || child.style.text.writing_mode != WritingMode::HorizontalTB
        { return false; }
        pending.extend(child.effective_children());
    }
    true
}

/// Measure the same source stream at each tentative page's width. The
/// fragmentainer still chooses the breaks, so a line schedule can be used
/// for publication only if the resulting placement agrees with it.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn measure_paged_paragraph(engine: &LayoutEngine, block: &mut WebCore,
    split: &SplitFlow, placement: &SplitPlacement, constraints: &Constraints, parent_rtl: bool,
    width_at: &dyn Fn(usize) -> f32, place: &dyn Fn(&SplitFlow) -> SplitPlacement,
) -> Option<(SplitFlow, SplitPlacement, SharedPageParagraphWidths)> {
    if !split.parallel.is_empty() || placement.start_column != 0 || placement.end_column == 0
        || !engine.component_registry.map.is_empty() || !engine.component_registry.components.is_empty()
    { return None; }
    let first_page_width = width_at(0);
    if (split.boxes.first()?.cb_w - first_page_width).abs() > 0.01 { return None; }
    let interval_at = |block: &WebCore, path: &[usize], width: f32| {
        paged_paragraph_interval(engine, block, path, width,
            constraints.parent_font_px, constraints.root_font_px, parent_rtl)
    };
    let paragraphs: Vec<_> = split.boxes.iter().filter(|entry| {
        if entry.kind != BoxKind::Lines { return false; }
        let first = placement.segments[placement.piece_segments[entry.first].0].column;
        let last = placement.segments[placement.piece_segments[entry.last].0].column;
        first < last && {
            let width = width_at(first);
            (first + 1..=last).any(|column| (width_at(column) - width).abs() > 0.01)
        }
    }).filter_map(|entry| {
        let path = entry.path.as_slice();
        let owner = child_at(block, path);
        let style = &owner.style;
        if owner.node_id == 0 || owner.used_display() != Display::Block
            || style.box_.position != Position::Static || style.text.writing_mode != WritingMode::HorizontalTB
            || matches!(style.text.text_wrap_style, TextWrapStyle::Balance | TextWrapStyle::Pretty)
            || !style.rare().text_fit.is_none()
            || !paged_paragraph_has_inline_text_flow(owner)
        { return None; }

        // The initial layout may already include a page-width adjustment for
        // a wrapper or paragraph starting on a later sheet (paged::page_width_deltas).
        let mut baseline_width = first_page_width + engine.page_width_delta(owner.node_id).unwrap_or(0.0);
        for depth in 0..path.len() {
            let wrapper = child_at(block, &path[..depth]);
            if wrapper.used_display() != Display::Block || wrapper.style.box_.position != Position::Static
                || wrapper.style.text.writing_mode != WritingMode::HorizontalTB
            { return None; }
            baseline_width += engine.page_width_delta(wrapper.node_id).unwrap_or(0.0);
        }
        Some(PagedParagraph {
            path, owner: owner.node_id, measured_width: owner.layout.content_rect.w,
            baseline: interval_at(block, path, baseline_width.max(0.0)),
        })
    }).collect();
    if paragraphs.is_empty() { return None; }
    let schedule = |block: &WebCore, flow: &SplitFlow, placement: &SplitPlacement|
        -> Option<SharedPageParagraphWidths> {
        let mut entries = flow.boxes.iter();
        let mut widths = Vec::with_capacity(paragraphs.len());
        for paragraph in &paragraphs {
            let entry = entries.find(|entry| entry.kind == BoxKind::Lines && entry.path == paragraph.path)?;
            let mut column = usize::MAX;
            let mut interval = (0.0, paragraph.measured_width);
            let lines = (entry.first..=entry.last).filter(|&index| flow.pieces[index].kind == PieceKind::Line)
                .map(|index| {
                    let next = placement.segments[placement.piece_segments[index].0].column;
                    if next != column {
                        column = next;
                        let (x, width) = interval_at(block, paragraph.path, width_at(column));
                        interval = (x - paragraph.baseline.0,
                            (paragraph.measured_width + width - paragraph.baseline.1).max(0.0));
                    }
                    interval
                }).collect::<Vec<_>>();
            if lines.is_empty() { return None; }
            widths.push(PageParagraphWidths { owner: paragraph.owner, lines });
        }
        Some(std::sync::Arc::new(widths))
    };
    let mut widths = schedule(block, split, placement)?;
    if widths.iter().zip(&paragraphs).all(|(widths, paragraph)| widths.lines.iter()
        .all(|&(dx, width)| dx.abs() <= 0.01 && (width - paragraph.measured_width).abs() <= 0.01))
    {
        return None;
    }
    let relayout = |block: &mut WebCore| {
        for paragraph in &paragraphs { mark_path_dirty(block, paragraph.path); }
        engine.layout_box(block, constraints);
    };
    for _ in 0..4 {
        {
            let _widths = PageParagraphScope::enter(engine, widths.clone());
            relayout(block);
        }
        let Some(flow) = column_split_flow_in(block, constraints.x, constraints.available_width,
            constraints.parent_font_px, constraints.root_font_px, engine) else { break };
        let placed = place(&flow);
        if placed.start_column != 0 || placed.end_column == 0 {
            break;
        }
        let Some(next_widths) = schedule(block, &flow, &placed) else { break };
        if next_widths.iter().zip(widths.iter()).all(|(next, prior)| {
            next.lines.iter().enumerate().all(|(line, width)| *width == prior.at(line))
        }) {
            return Some((flow, placed, next_widths));
        }
        widths = next_widths;
    }
    relayout(block);
    None
}

/// Track each page's containing width and inline origin through ordinary
/// block flow. Publish the resulting border widths and correct relative
/// insets already applied at the continuous layout width
/// (CSS Break 3 §5.1 and §5.5).
fn adjust_nested_page_inline_geometry(engine: &LayoutEngine, item: &mut WebCore,
    areas: &super::paged::PageAreas, column_width: f32, parent_font: f32, root_font: f32, rtl: bool) {
    if item.layout.box_fragments.len() < 2 { return; }
    let first_page = areas.page_at(item.layout.border_rect.y);
    let last_page = item.layout.box_fragments.iter().map(|rect| areas.page_at(rect.y))
        .max().unwrap_or(first_page);
    let first_width = areas.area(0).0;
    if (first_page..=last_page).all(|page| (areas.area(page).0 - areas.area(first_page).0).abs() <= 0.01) {
        return;
    }
    let page_index = |y| areas.page_at(y).saturating_sub(first_page);
    let bases = (first_page..=last_page).map(|page| PageInsetBasis {
        width: (column_width + areas.area(page).0 - first_width).max(0.0),
        inline_shift: 0.0,
        border_width: 0.0,
    }).collect::<Vec<_>>();
    let mut blocks = vec![(item, parent_font, bases, rtl)];
    while let Some((block, parent_font, mut bases, parent_rtl)) = blocks.pop() {
        let style = &block.style;
        let sizes = &style.box_;
        if block.used_display() != Display::Block || sizes.float != Float::None
            || !matches!(sizes.position, Position::Static | Position::Relative)
            || style.text.writing_mode != WritingMode::HorizontalTB
            || sizes.overflow_x != Overflow::Visible || sizes.overflow_y != Overflow::Visible
            || block.layout.multicol.is_some() || block.layout.box_fragments.len() < 2
        {
            continue;
        }
        let font = style.font_size_px(parent_font, root_font);
        let rtl = containing_block_rtl(block);
        let measured_width = block.layout.content_rect.w;
        let measured_border_width = block.layout.border_rect.w;
        let Some(start) = bases.get(page_index(block.layout.border_rect.y)).copied() else { continue };
        let start_geometry = nested_page_block_inline_geometry(engine, block, start.width, font, root_font, parent_rtl);
        for basis in &mut bases {
            let geometry = if (basis.width - start.width).abs() <= 0.01 {
                start_geometry
            } else {
                nested_page_block_inline_geometry(engine, block, basis.width, font, root_font, parent_rtl)
            };
            basis.width = (measured_width + geometry.width - start_geometry.width).max(0.0);
            basis.inline_shift += geometry.content_x - start_geometry.content_x;
            basis.border_width = (measured_border_width + geometry.border_width - start_geometry.border_width).max(0.0);
        }
        for fragment in &mut block.layout.box_fragments {
            if let Some(basis) = bases.get(page_index(fragment.y)) {
                fragment.w = basis.border_width;
            }
        }
        for child in block.effective_children_mut() {
            let style = &child.style;
            let spans_pages = child.layout.box_fragments.len() > 1;
            let mut applied_border_shifts = None;
            if style.box_.position == Position::Relative && style.box_.float == Float::None
                && child.used_display() == Display::Block
                && (style.box_.left.has_percentage() || style.box_.right.has_percentage())
            {
                let style = style.clone();
                let font = style.font_size_px(font, root_font);
                let inset_at_width = |width| relative_insets(&style, width, None, rtl, |length, basis|
                    engine.res_len_for_style(&style, length, font, basis, root_font)).0;
                let previous = inset_at_width(measured_width);
                let border_x = |width| nested_page_block_inline_geometry(engine, child, width, font, root_font, rtl).border_x;
                let original_border_x = border_x(measured_width);
                let shifts: Vec<_> = bases.iter().map(|basis| {
                    let normal = if (basis.width - measured_width).abs() <= 0.01 { 0.0 }
                        else { border_x(basis.width) - original_border_x };
                    (basis.inline_shift + normal + inset_at_width(basis.width) - previous, normal)
                }).collect();
                let dx = |y| shifts.get(page_index(y)).map_or(0.0, |shift| shift.0);
                if spans_pages {
                    if child.layout.box_fragments.iter().any(|rect| dx(rect.y).abs() > 0.01) {
                        super::shift_rects_in_page_flow(child, &dx, 0.0);
                    }
                    applied_border_shifts = Some(shifts);
                } else {
                    let x = dx(child.layout.border_rect.y);
                    if x.abs() > 0.01 { shift_rects(child, x, 0.0); }
                }
            }
            if spans_pages {
                let mut child_bases = bases.clone();
                if let Some(shifts) = applied_border_shifts {
                    for (basis, (_, normal)) in child_bases.iter_mut().zip(shifts) {
                        // The child's border has already moved. Descendants
                        // still need the change from its border to content.
                        basis.inline_shift = -normal;
                    }
                }
                blocks.push((child, font, child_bases, rtl));
            }
        }
    }
}

/// Position a direct block against the fragmentainer's horizontal edges.
fn align_column_block(engine: &LayoutEngine, child: &mut WebCore, x: f32, width: f32, rtl: bool) {
    if child.is_text_node() || !child.style.is_block_level() {
        return;
    }
    let left_auto = child.style.spacing.margin_left.is_auto();
    let right_auto = child.style.spacing.margin_right.is_auto();
    let layout = &child.layout;
    let (mut left, mut right) = (layout.resolved_margin_left, layout.resolved_margin_right);
    let resolve_auto = left_auto || right_auto;
    // Match the width used by `layout_box` when the node starts on a page
    // whose containing block is narrower or wider than its parent's first fragment.
    let width = (width + engine.page_width_delta(child.node_id).unwrap_or_default()).max(0.0);
    if resolve_auto {
        // The orthogonal pass determines the physical width after layout.
        if child.style.text.writing_mode == WritingMode::HorizontalTB
            || child.style.box_.float != Float::None
        {
            return;
        }
        if left_auto { left = 0.0; }
        if right_auto { right = 0.0; }
        let remainder = (width - layout.border_rect.w - left - right).max(0.0);
        if left_auto {
            left = if right_auto { (remainder / 2.0).floor() } else { remainder };
        }
        if right_auto { right = remainder - if left_auto { left } else { 0.0 }; }
    } else if !rtl {
        return;
    }
    // CSS 2 §10.3.3 keeps the right margin of an over-constrained RTL block.
    let target_x = if rtl { x + width - right - layout.border_rect.w } else { x + left };
    let dx = target_x - layout.border_rect.x;
    if dx.abs() > 0.01 && dx.is_finite() {
        shift_rects(child, dx, 0.0);
    }
    if resolve_auto {
        let layout = &mut child.layout;
        layout.resolved_margin_left = left;
        layout.resolved_margin_right = right;
        layout.margin_rect.x = layout.border_rect.x - left;
        layout.margin_rect.w = (layout.border_rect.w + left + right).max(0.0);
    }
}

/// A block child's margin-top as `resolve_box` computes it, before layout:
/// `auto` is zero and a percentage resolves against the containing width.
fn style_margin_top(
    engine: &LayoutEngine, child: &WebCore, containing_width: f32, font_px: f32, root_font_px: f32,
) -> f32 {
    let margin = &child.style.spacing.margin_top;
    if margin.is_auto() { return 0.0; }
    let child_font_px = child.style.font_size_px(font_px, root_font_px);
    engine.res_len_for_style(&child.style, margin, child_font_px, containing_width, root_font_px)
}

/// The bottom of the floats a `clear` child must pass (CSS 2.1 §9.5.2), in
/// document coordinates of the frame its box ends up in: floats recorded
/// before the box (`inner_from`) are in its parent's frame already, those it
/// recorded itself move with it by `delta` when the parent places it.
fn cleared_float_bottom(
    floats: &[crate::layout::FloatItem], origin_y: f32, clear: Clear, inner_from: usize, delta: f32,
) -> f32 {
    let mut bottom = f32::NEG_INFINITY;
    for (index, float) in floats.iter().enumerate() {
        let cleared = match clear {
            Clear::Left => float.side == FloatSide::Left,
            Clear::Right => float.side == FloatSide::Right,
            Clear::Both => true,
            _ => false,
        };
        if cleared {
            bottom = bottom.max(origin_y + float.clear + if index >= inner_from { delta } else { 0.0 });
        }
    }
    bottom
}

/// `floats_before_this_child`: the child shares this float context; the
/// floats it placed were recorded where it was laid out, so they move with it
/// when its collapsed margins or float avoidance shift it (a block whose first
/// child floats, after a sibling's larger bottom margin).
/// HTML §15.3.3 "align descendants": a parent whose `text-align` is a legacy
/// `-webkit-left|right|center` (`<center>`, `align` on div/table parts) moves
/// an in-flow block-level child narrower than the band (`free` > 0) whose
/// inline margins are both non-auto, keeping its margin box; the shift is
/// from the margin-box start the flow equation chose (`flow_start`, measured
/// like `band_start`). Floats and abspos boxes never get here and are skipped
/// anyway; horizontal writing modes only. Chrome does the same through
/// `-webkit-*`; WPT html/rendering `div-align`.
fn legacy_align_shift(node: &WebCore, ch: &WebCore, flow_start: f32, band_start: f32, free: f32) -> f32 {
    if !node.style.text.text_align_legacy || free <= 0.0
        || node.style.text.writing_mode != WritingMode::HorizontalTB
        || ch.style.spacing.margin_left.is_auto() || ch.style.spacing.margin_right.is_auto()
        || ch.style.box_.float != Float::None
        || matches!(ch.style.box_.position, Position::Absolute | Position::Fixed)
    {
        return 0.0;
    }
    let start = match node.style.text.text_align {
        TextAlign::Left => 0.0,
        TextAlign::Center => free / 2.0,
        TextAlign::Right => free,
        _ => return 0.0,
    };
    band_start + start - flow_start
}

fn position_laid_out_block_child(
    engine: &LayoutEngine, node: &mut WebCore, path: &[usize], c: &Constraints,
    geometry: &BlockPassGeometry, fc: &mut FloatContext, floats_before_this_child: usize,
    mut child_y: f32, prev_bottom_group: CollapsedMarginGroup, parent_top_adjoins: bool,
    trim_top: bool,
) -> (f32, AdjoiningBlockPlacement) {
    let BlockPassGeometry { child_content_w, content_x, content_y, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let ch = grid_child_ref(node, path);
    let placement = trimmed_adjoining_block_placement(ch, child_y, prev_bottom_group,
        parent_top_adjoins, trim_top);
    let collapses_through = placement.through;
    let child_bottom_group = placement.bottom;
    let flow_y = placement.flow_y;
    // A collapsed-through box has a physical edge as if it had a bottom
    // border; its own bottom margin affects following flow, not that edge.
    let physical_y = placement.physical_y;
    child_y = physical_y;

    let ch = grid_child_ref(node, path);
    let mut child_h = ch.layout.margin_rect.h;
    let (mut bfc_margin_left, mut bfc_margin_right) = (ch.layout.resolved_margin_left, ch.layout.resolved_margin_right);
    // CSS 2.1 §10.3.3: with a definite width and no `auto` margin, the
    // equation is over-constrained beside the floats and the inline-end
    // margin gives way, so it does not decide whether the box fits there
    // (WPT CSS2 `new-fc-beside-float-with-margin`: a 50px box with a 1px
    // right margin beside a float in a 100px block; Chrome 154).
    if !ch.style.box_.width.is_auto() && !ch.style.spacing.margin_left.is_auto()
        && !ch.style.spacing.margin_right.is_auto()
    {
        if containing_block_rtl(node) { bfc_margin_left = bfc_margin_left.min(0.0); }
        else { bfc_margin_right = bfc_margin_right.min(0.0); }
    }
    let mut child_border_w = ch.layout.border_rect.w;
    let mut left_edge = 0.0f32;
    let mut right_edge = child_content_w;
    // CSS 2.1 §9.5: the border box of a block-level replaced element, like a
    // table's or a new formatting context's, must not overlap a float's
    // margin box (WPT CSS2 floats-clear `floats-039`: a bordered block `img`
    // sits beside the float; Chrome 154).
    let child_is_bfc = node_establishes_bfc(ch) || ch.is_atomic_inline_replaced();
    let (mut left_float_beside, mut right_float_beside) = (false, false);
    if child_is_bfc {
        // A new formatting context with `width: auto` took the width of the
        // float band at its top. When its height then reaches a lower float
        // that narrows the band, it is laid out again at that narrower
        // width while its padding, borders and `min-width` still fit
        // (Chrome 154: the next layout opportunity; WPT CSS2 floats-clear
        // `floats-bfc-003`, floats `new-fc-relayout`), and only moves below
        // the floats when they do not (`new-fc-separates-from-float`).
        // A table with `width: auto` narrows too (CSS 2.1 §9.5: its border
        // box must not overlap the floats, so it shrinks toward its
        // min-content width or moves down). It is laid out again at the
        // band's available width, not at a forced width, and its own
        // minimum decides whether it fits (WPT CSS2 `table-among-floats-001`,
        // `floats-wrap-bfc-002-left/right-table`; Chrome 157).
        let table_shrinks = ch.style.box_.width.is_auto() && ch.used_display() == Display::Table
            && ch.style.box_.float == Float::None;
        let shrinks = ch.style.box_.width.is_auto() && !ch.is_atomic_inline_replaced()
            && !matches!(ch.used_display(), Display::Table | Display::InlineTable)
            && ch.style.box_.float == Float::None;
        // The y at which a table's minimum was found too wide for the band.
        let mut table_too_wide_at = f32::NAN;
        let minimum_border_w = if shrinks {
            let child_c = geometry.child_constraints(child_content_w, content_x, content_y + child_y,
                font_px, root_font_px);
            let edges = ResolvedBox {
                border_left: ch.layout.resolved_border_left, border_right: ch.layout.resolved_border_right,
                padding_left: ch.layout.resolved_pad_left, padding_right: ch.layout.resolved_pad_right,
                margin_left: bfc_margin_left, margin_right: bfc_margin_right,
                ..ResolvedBox::default()
            };
            bfc_minimum_border_width(engine, &ch.style, &edges, &child_c)
        } else { 0.0 };
        let mut retries = 0;
        let local_x = content_x - fc.origin_x;
        let mut placement_y = content_y + child_y;
        loop {
            // An empty box still occupies its top edge: a 0px-tall BFC whose
            // borders don't fit beside a float drops below it (Chrome 154).
            let next_clear = fc.margin_box_width_in_with_next_clear(
                local_x,
                placement_y - fc.origin_y,
                if child_border_w > 0.0 { child_h.max(0.01) } else { child_h },
                child_content_w,
                placement_y - fc.origin_y + 0.001,
                &mut left_edge,
                &mut right_edge,
            );
            let constrained = left_edge > 0.0 || right_edge < child_content_w;
            // Only the border box avoids floats; margins may overlap them.
            let border_start = bfc_margin_left.max(left_edge);
            let border_end = (child_content_w - bfc_margin_right).min(right_edge);
            if !constrained || child_border_w <= border_end - border_start + 0.5 {
                break;
            }
            let band_border_w = border_end - border_start;
            if table_shrinks && retries < 4 && band_border_w > 0.5 && table_too_wide_at != placement_y {
                retries += 1;
                fc.floats.truncate(floats_before_this_child);
                let ch = grid_child_ref(node, path);
                let narrow_c = geometry.child_constraints(band_border_w + bfc_margin_left + bfc_margin_right,
                    content_x, placement_y - ch.layout.resolved_margin_top, font_px, root_font_px);
                engine.layout_box_with_fc(grid_child_mut(node, path), &narrow_c, Some(&mut *fc));
                let ch = grid_child_ref(node, path);
                if ch.layout.border_rect.w > band_border_w + 0.5 {
                    // Its min-content width overflows this band: lay it out
                    // at the full width again and look further down.
                    table_too_wide_at = placement_y;
                    fc.floats.truncate(floats_before_this_child);
                    let full_c = geometry.child_constraints(child_content_w, content_x,
                        placement_y - ch.layout.resolved_margin_top, font_px, root_font_px);
                    engine.layout_box_with_fc(grid_child_mut(node, path), &full_c, Some(&mut *fc));
                }
                let ch = grid_child_ref(node, path);
                child_h = ch.layout.margin_rect.h;
                child_border_w = ch.layout.border_rect.w;
                continue;
            }
            if shrinks && retries < 4 && band_border_w + 0.5 >= minimum_border_w && band_border_w > 0.5 {
                retries += 1;
                fc.floats.truncate(floats_before_this_child);
                let ch = grid_child_ref(node, path);
                let inner_edges = ch.layout.resolved_border_left + ch.layout.resolved_border_right
                    + ch.layout.resolved_pad_left + ch.layout.resolved_pad_right;
                let mut narrow_c = geometry.child_constraints(child_content_w, content_x,
                    placement_y - ch.layout.resolved_margin_top, font_px, root_font_px);
                narrow_c.forced_width = Some((band_border_w - inner_edges).max(0.0));
                engine.layout_box_with_fc(grid_child_mut(node, path), &narrow_c, Some(&mut *fc));
                let ch = grid_child_ref(node, path);
                child_h = ch.layout.margin_rect.h;
                child_border_w = ch.layout.border_rect.w;
                continue;
            }
            let Some(next_clear) = fc.next_clear_after_band(
                placement_y - fc.origin_y + 0.001, next_clear) else {
                break;
            };
            let next_y = fc.origin_y + next_clear;
            if next_y <= placement_y + 0.01 {
                break;
            }
            placement_y = next_y;
        }
        child_y = placement_y - content_y;
        // A float beside the box, even a zero-width one standing at the
        // content edge, makes that edge a float edge: the border box keeps
        // off it although the band's edge is the content edge (WPT CSS2
        // floats `zero-width-floats-positioning.tentative`: a negative
        // `margin-left` BFC beside a 0px left float starts at the content
        // edge; Chrome 157). Without a float there the margin still pulls
        // the box out.
        let (top, bottom) = (placement_y - fc.origin_y, placement_y - fc.origin_y + child_h.max(0.01));
        for float in &fc.floats {
            if !(float.rect.h > 0.0 && float.rect.y < bottom && float.clear > top) { continue; }
            if float.side == crate::layout::FloatSide::Left && float.rect.x + float.rect.w >= local_x - 0.01 {
                left_float_beside = true;
            } else if float.side == crate::layout::FloatSide::Right
                && float.rect.x <= local_x + child_content_w + 0.01 {
                right_float_beside = true;
            }
        }
        // Only where the band is narrowed at all: zero-width floats alone
        // leave the full width, and the margins still pull the box out (WPT
        // CSS2 floats `zero-width-floats`; Chrome 157).
        if left_edge <= 0.0 && right_edge >= child_content_w {
            (left_float_beside, right_float_beside) = (false, false);
        }
    }

    let ch = grid_child_ref(node, path);
    let child_margin_left = ch.layout.resolved_margin_left;
    let child_margin_right = ch.layout.resolved_margin_right;
    let child_border_top = ch.layout.resolved_border_top;
    let child_pad_top = ch.layout.resolved_pad_top;
    let child_content_h = ch.layout.content_rect.h;
    let child_rbox_copy = ResolvedBox {
        margin_top: ch.layout.resolved_margin_top,
        margin_right: child_margin_right,
        margin_bottom: ch.layout.resolved_margin_bottom,
        margin_left: child_margin_left,
        border_top: child_border_top,
        border_right: ch.layout.resolved_border_right,
        border_bottom: ch.layout.resolved_border_bottom,
        border_left: ch.layout.resolved_border_left,
        padding_top: ch.layout.resolved_pad_top,
        padding_right: ch.layout.resolved_pad_right,
        padding_bottom: ch.layout.resolved_pad_bottom,
        padding_left: ch.layout.resolved_pad_left,
        content_width: Some(ch.layout.resolved_content_width),
        content_height: Some(child_content_h),
        minimum_content_height: 0.0,
    };
    // CSS2 §10.3.3: over-constrained block widths discard the
    // parent's inline-end margin, not the child's own direction.
    let flow_left_edge = if containing_block_rtl(node)
        && !ch.style.spacing.margin_left.is_auto()
        && !ch.style.spacing.margin_right.is_auto()
    {
        if child_is_bfc && (right_edge < child_content_w || right_float_beside) {
            (child_content_w - child_margin_right).min(right_edge) - ch.layout.border_rect.w - child_margin_left
        } else {
            // The margin box may be narrower than zero (a negative margin
            // larger than the box): `margin_rect` clamps its width, the
            // equation does not (WPT CSS2 `margin-right-019`).
            right_edge - (child_border_w + child_margin_left + child_margin_right)
        }
    } else if child_is_bfc && (left_edge > 0.0 || left_float_beside) {
        // The border box clears the float; the margin may lie under it.
        child_margin_left.max(left_edge) - child_margin_left
    } else {
        left_edge
    };
    let table_auto_margin_left = if ch.used_display() == Display::Table
        && (ch.style.spacing.margin_left.is_auto() || ch.style.spacing.margin_right.is_auto())
    {
        let free = (right_edge - left_edge - ch.layout.border_rect.w).max(0.0);
        if ch.style.spacing.margin_left.is_auto() && ch.style.spacing.margin_right.is_auto() {
            free / 2.0
        } else if ch.style.spacing.margin_left.is_auto() {
            (free - child_margin_right).max(0.0)
        } else {
            child_margin_left
        }
    } else {
        child_margin_left
    };
    let legacy_shift = legacy_align_shift(node, grid_child_ref(node, path), flow_left_edge, left_edge,
        right_edge - left_edge - (child_margin_left + child_border_w + child_margin_right));
    let cx = content_x
        + flow_left_edge
        + legacy_shift
        + table_auto_margin_left
        + child_rbox_copy.border_left
        + child_rbox_copy.padding_left;
    let cy = content_y + child_y + child_border_top + child_pad_top;
    let ch = grid_child_ref(node, path);
    let dx = cx - ch.layout.content_rect.x;
    let dy = cy - ch.layout.content_rect.y;
    shift_rects(grid_child_mut(node, path), dx, dy);
    // The child's float records move with it (see the doc comment).
    if dx != 0.0 || dy != 0.0 {
        let from = floats_before_this_child.min(fc.floats.len());
        for float in fc.floats[from..].iter_mut() {
            float.rect.x += dx;
            float.rect.y += dy;
            float.clear += dy;
        }
    }

    // Compute child_y from normal flow position BEFORE relative offset,
    // so that relative positioning doesn't shift subsequent siblings.
    let ch = grid_child_ref(node, path);
    // Descendant margins can collapse through this child without
    // appearing in its own margin rect. Carry that effective margin
    // once, so sibling collapse and parent-bottom collapse consume
    // the same quantity rather than subtracting it from box height.
    child_y = if collapses_through { flow_y } else {
        ch.layout.border_rect.bottom() - content_y + child_bottom_group.value()
    };
    // An empty sibling does not terminate the adjoining margin group.
    // The cursor already includes its top margin; retain that group for
    // the next sibling or parent-bottom collapse, without adding it twice.

    if matches!(
        grid_child_ref(node, path).style.box_.position,
        Position::Relative | Position::Sticky
    ) {
        let rel_font_px = grid_child_ref(node, path)
            .style
            .font_size_px(font_px, root_font_px);
        let cb_rtl = containing_block_rtl(node);
        apply_relative_offset_in(
            engine,
            grid_child_mut(node, path),
            rel_font_px,
            child_content_w,
            geometry.child_h,
            cb_rtl,
            root_font_px,
        );
    }
    (child_y, placement)
}
#[inline(never)]
fn layout_block_columns(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: &BlockPassGeometry, abs_children: &[(BlockChildPath<'_>, usize)],
    rule_widths: (f32, f32),
) -> f32 {
    let BlockPassGeometry { containing_w, content_w, content_x, content_y,
        child_content_w, left_gutter, margin_left, margin_right, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let (min_h, max_h) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    // css-multicol-2 §4.1: a non-auto `column-height` sets the column
    // height, whatever the container's own block size.
    let column_height_limit = used_column_height(engine, &node.style, font_px, root_font_px)
        .or_else(|| rbox.content_height.map(|height| height.clamp(min_h, max_h)))
        .or_else(|| max_h.is_finite().then_some(max_h));
    // HTML §15.3.13: a fieldset's rendered legend sits centred over its
    // block-start border, outside the column flow (`column_flow_items`
    // skips it), and the columns start below the space it opens (WPT
    // `multicol-span-all-fieldset-001`).
    let legend_offset = if node.tag == "fieldset" {
        node.effective_children().iter().position(|child| child.tag == "legend")
            .filter(|&index| is_rendered_legend(node, &[index]))
            .map(|index| {
                let mut legend_c = geometry.child_constraints(child_content_w, content_x, content_y,
                    font_px, root_font_px);
                legend_c.force_independent_formatting_context = true;
                let (border, padding) = (rbox.border_top, rbox.padding_top);
                let legend = &mut node.effective_children_mut()[index];
                legend.layout.layout_dirty = true;
                let legend_h = engine.layout_box(legend, &legend_c);
                let space = border.max(legend_h);
                let target_top = content_y - border - padding + (space - legend_h) / 2.0;
                let dy = target_top - legend.layout.margin_rect.y;
                super::shift_rects(legend, 0.0, dy);
                (space, space - border)
            })
    } else { None };
    if let Some((space, _)) = legend_offset { node.layout.set_fieldset_legend_space(space); }
    let legend_offset = legend_offset.map_or(0.0, |(_, offset)| offset);
    let col_h = layout_columns(
        engine,
        node,
        (column_height_limit, rbox.content_height.map(|height| height.clamp(min_h, max_h))),
        content_x,
        content_y + legend_offset,
        child_content_w,
        font_px,
        root_font_px,
        rule_widths,
    );
    let content_h = match rbox.content_height {
        Some(h) => h,
        // Size containment sizes the container as if empty; its columns
        // overflow it (css-contain-1 §3.1.1; WPT `contain-size-multicol-002`).
        None if node.has_height_containment() =>
            engine.contained_intrinsic_height_for_node(node, font_px, root_font_px),
        None => col_h + legend_offset,
    };
    let content_h = content_h.clamp(min_h, max_h);
    if let Some(geometry) = node.layout.multicol.as_deref_mut() {
        for row in &mut geometry.rows {
            row.first_column.x += left_gutter;
            row.first_column.y += legend_offset;
        }
        // The final row reaches the used content edge even if its atomic
        // children occupy less space (definite/minimum container height).
        // Rows an outer column flow cut (`NestedColumnRows`) sit in outer
        // columns: the last one ends where the container's content box
        // does in that fragment, at most a full row (css-multicol-1 §4.1;
        // WPT `broken-column-rule-1`: a 250px container cut at 100px rows
        // has a 50px last row, and its rules end there).
        let nested = engine.nested_column_rows.get()
            .filter(|rows| rows.owner == node.node_id && rows.applied);
        let last = geometry.rows.len().saturating_sub(1);
        if let Some(row) = geometry.rows.last_mut() {
            match nested {
                Some(nested) => {
                    let (top, full) = if last == 0 { (0.0, nested.first_h) }
                        else { (nested.row_start(last), nested.height(last)) };
                    let end = content_h - top;
                    if end > 0.0 { row.first_column.h = end.min(full); }
                }
                None => row.first_column.h = row.first_column.h.max(content_h - row.first_column.y),
            }
        }
    }
    build_box_rects(
        node,
        rbox,
        content_x - left_gutter,
        content_y,
        content_w,
        content_h,
        margin_left,
        margin_right,
    );
    // Absolute/fixed children
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        crate::layout::scrollport_padding_rect(node.layout.padding_rect, left_gutter,
            (content_w - child_content_w - left_gutter).max(0.0))
    } else {
        engine.pos_cb.get()
    };
    for (path, _) in abs_children {
        let child = grid_child_mut(node, path);
        layout_positioned(engine, child, containing_rect, font_px, root_font_px);
    }
    finish_scroll_extents(engine, node, (content_x, content_y),
        (child_content_w, content_h), (child_content_w, col_h));
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = containing_w;
    node.layout.last_containing_height = c.available_height;
    node.layout.escaping_float_count = 0;
    node.layout.margin_rect.h
}
/// The block pass's geometry handed to `custom::layout_custom` (out of
/// line, so the pass's frame does not hold it).
#[inline(never)]
fn layout_custom_box(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: &BlockPassGeometry) -> Option<f32> {
    super::custom::layout_custom(engine, node, rbox, c, super::custom::PassGeometry {
        containing_w: geometry.containing_w, content_x: geometry.content_x, content_y: geometry.content_y,
        content_w: geometry.content_w, child_content_w: geometry.child_content_w, left_gutter: geometry.left_gutter,
        margin_left: geometry.margin_left, margin_right: geometry.margin_right, preferred_h: geometry.preferred_h,
    })
}

#[cfg(test)]
thread_local! {
    /// `layout_block_pass` runs, for the auto-scrollbar re-pass bound test.
    static BLOCK_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn block_passes_for_test() -> usize { BLOCK_PASSES.with(std::cell::Cell::get) }

pub(super) fn layout_block_pass(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    parent_fc: Option<&mut FloatContext>,
    auto_scrollbar_present: bool,
    auto_inline_bar: bool,
) -> f32 {
    #[cfg(test)]
    BLOCK_PASSES.with(|passes| passes.set(passes.get() + 1));
    // The wrapper and its old column fragments are becoming whole boxes.
    if node.layout.inline_wrapper_has_column_fragments() {
        dirty_split_fragments(node, 0);
    }
    // The root element establishes a block formatting context wherever it
    // is laid out (CSS 2.1 §9.4.1; css-display-3 §2.7), including as the
    // single child of the paged-media page flow: its first child's top
    // margin does not collapse through it (WPT css-page
    // `page-background-001`: `<html>` stays at the first page area's top).
    let is_bfc = c.force_independent_formatting_context || node_establishes_bfc(node)
        || node.layout.is_document_element;
    let decorating_style = text_decoration_source(engine, &node.style, c.parent_font_px);
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.set_fieldset_legend_space(0.0);
    let geometry = prepare_block_geometry(engine, node, rbox, c,
        parent_fc.as_deref(), is_bfc, auto_scrollbar_present, auto_inline_bar);
    let BlockPassGeometry { content_w, content_x, content_y, child_content_w, preferred_h, child_h, .. } = geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let child_c = |available_width: f32, cx: f32, cy: f32|
        geometry.child_constraints(available_width, cx, cy, font_px, root_font_px);
    // Rule lengths belong to this owner, before its own query-container scope
    // becomes the basis for descendants (notably nested cqw/cqi rule widths).
    let has_columns = establishes_column_context(&node.style);
    let used_rule_width = if has_columns {
        node.style.snap_layout_line_width(&node.style.layout.column_rule_width,
            engine.res_len_for_style(&node.style, &node.style.layout.column_rule_width,
                font_px, 0.0, root_font_px).max(0.0))
    } else { 0.0 };
    let used_row_rule_width = if has_columns && column_wrap_applies(&node.style) {
        engine.used_row_rule_width(&node.style, font_px, root_font_px)
    } else { 0.0 };
    let _query_container_scope =
        engine.enter_query_container(node, content_w, preferred_h, font_px, root_font_px);
    let visible_scope = super::preparation::enter_visible_block(engine, node, content_x, content_y, content_w);

    // ─── CSS margin collapsing setup ──────────────────────────────────────────
    let can_collapse_top = !is_bfc && can_collapse_top_with_first_child(node, rbox);
    let can_collapse_bottom = !is_bfc && can_collapse_bottom_with_last_child(node, rbox);

    // ─── Wrap mixed inline/block children in anonymous blocks (CSS 2.1 §9.2.1.1)
    wrap_mixed_children_in_anonymous_blocks(node);

    // ─── Flatten display:contents and collect effective children ────────────
    let eff_children = collect_block_children(node);

    // ─── Collect out-of-flow children ─────────────────────────────────────────
    // Its own frame keeps the scan's temporaries off the child recursion (row 55).
    let abs_children: Vec<(BlockChildPath<'_>, usize)> = crate::stack_frames::own_frame(|| {
        let mut abs_children: Vec<(BlockChildPath<'_>, usize)> = Vec::new(); // (path, dom_index)
        for (idx, path) in eff_children.iter().enumerate() {
            let child = grid_child_ref(node, &path);
            if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
                abs_children.push((path, idx));
            }
        }
        abs_children
    });

    // ─── Float context ────────────────────────────────────────────────────────
    // BFC roots always get their own float context so that their floated children
    // are contained within them (CSS §9.4.1).  Non-BFC blocks share the parent's
    // float context so floats can escape and affect ancestor layout.
    let mut fc_owned;
    let fc = match parent_fc {
        Some(inherited) if !is_bfc => inherited,
        _ => {
            fc_owned = FloatContext { floats: Vec::new(), origin_x: content_x, origin_y: content_y };
            &mut fc_owned
        }
    };
    let float_count_before = fc.floats.len();

    // ─── Multi-column layout (early return path) ──────────────────────────────
    if establishes_column_context(&node.style) && !node.effective_children().is_empty() {
        // Vertical columns progress along the physical y axis
        // (`vertical::layout_block_columns`).
        if node.style.text.writing_mode != WritingMode::HorizontalTB {
            return super::inline_layout::vertical::layout_block_columns(engine, node, rbox, c, geometry.preferred_h,
                (auto_scrollbar_present, auto_inline_bar), used_rule_width);
        }
        return layout_block_columns(engine, node, rbox, c, &geometry, &abs_children,
            (used_rule_width, used_row_rule_width));
    }

    // css-layout-api-1 §4: a `layout()` box with a registered definition
    // lays its children out through it; otherwise it is the flow root below.
    if super::custom::layout_name(node) != 0 && let Some(height) = layout_custom_box(engine, node, rbox, c, &geometry) {
        return height;
    }

    // A previous clamp shortened boxes around its clamp point; children
    // reused without layout must be placed at their full heights.
    if node.layout.clamped_descendant_line() {
        restore_clamp_shrink(&mut node.children);
    }

    // ─── Main block children loop ─────────────────────────────────────────────
    let mut child_y = 0.0f32;
    let mut prev_bottom_group = CollapsedMarginGroup::default();
    let mut is_first_in_flow = true;
    let mut first_child_collapsed = false;
    let mut first_margin_group = CollapsedMarginGroup::default();
    // CSS 2.1 §8.3.1: where this box's border-top edge ends up once its
    // parent has collapsed the margins above it (`c.pending_margin`: the
    // document y where that collapsed margin begins, the group so far, and
    // whether clearance pinned the edge). The box is laid out at the
    // provisional `content_y` and moved later (`position_laid_out_block_child`
    // in the parent), so clearance decisions (§9.5.2) below work in the final
    // frame: the floats placed before this box are there already, those
    // placed inside it move with it. Without a parent's group the
    // provisional position is taken as final.
    // Floats placed since the strut began (by ancestors whose tops still
    // collapse with it) move with this box's hypothetical position.
    let strut_float_from = match c.pending_margin {
        Some(pending) if !pending.fixed => pending.float_from.min(float_count_before),
        _ => float_count_before,
    };
    // Only the strut's float index is used so far. `layout_box_with_fc`
    // dropped `pending_margin` until 2026-11-14, so the provisional position
    // below has always been taken as final; applying the parent's strut
    // (`origin_y`, its group, `fixed`) as well lost nine CSS2 floats-clear
    // reftests (`clear-after-top-margin`, `clear-on-child-with-margins`/`-2`,
    // `floats-138`, `negative-clearance-after-bottom-margin`,
    // `second-float-inside-empty-cleared-block`/`-after-margin`,
    // `adjoining-float-nested-forced-clearance-004`, `adjoining-floats-dynamic`;
    // positioning r6), so it stays off until those are reconciled.
    let (strut_origin, strut, strut_fixed) = (content_y - rbox.border_top - rbox.padding_top - rbox.margin_top,
        CollapsedMarginGroup::from_margin(rbox.margin_top), false);
    // The final content top, given the children's margins that collapsed
    // through this box's top so far (`first_margin_group`).
    let final_content_top = |first_margin_group: CollapsedMarginGroup| -> f32 {
        let border_top = if strut_fixed { strut_origin }
            else { strut_origin + strut.adjoining(first_margin_group).value() };
        border_top + rbox.border_top + rbox.padding_top
    };
    // The margins above a block child that this box has not placed yet.
    let child_pending_margin = |adjoins_top: bool, cursor: f32, previous: CollapsedMarginGroup,
        first_margin_group: CollapsedMarginGroup, floats_now: usize| -> super::PendingMargin {
        if adjoins_top {
            if strut_fixed {
                super::PendingMargin { origin_y: strut_origin, positive: 0.0, negative: 0.0, fixed: true,
                    float_from: floats_now }
            } else {
                let group = strut.adjoining(first_margin_group);
                super::PendingMargin { origin_y: strut_origin, positive: group.positive, negative: group.negative,
                    fixed: false, float_from: strut_float_from }
            }
        } else {
            // The child's margin joins the previous sibling's group, which
            // begins `previous.value()` above the cursor.
            super::PendingMargin {
                origin_y: final_content_top(first_margin_group) + cursor - previous.value(),
                positive: previous.positive, negative: previous.negative, fixed: false,
                float_from: floats_now,
            }
        }
    };
    // css-box-4 §3.3.1: block-level children whose block-start margins still
    // adjoin this box's block-start content edge. Vertical flow trims in
    // `finish_vertical_flow`, which places children by their margin boxes.
    let mut trim_leading = margin_trim_sides(&node.style.margin_trim).0
        && node.style.text.writing_mode == WritingMode::HorizontalTB;
    let mut last_in_flow_path: Option<BlockChildPath<'_>> = None;
    let mut block_in_flow_paths: Vec<BlockChildPath<'_>> = Vec::new();
    let mut vertical_float_paths: Vec<(BlockChildPath<'_>, usize)> = Vec::new();
    let mut vertical_abs_before: Vec<usize> = Vec::new();
    // Inline flow state for anonymous inline formatting contexts.
    let mut inline_x = 0.0f32;
    let mut inline_line_h = 0.0f32;
    // Where the current line's inline run starts, and which children are on
    // it: a left float placed mid-line has to move them aside.
    let mut inline_line_start_x = 0.0f32;
    let mut inline_line_paths: Vec<BlockChildPath<'_>> = Vec::new();

    // Keep flow-time captures separate from node fields translated by later shifts.
    let static_slot_count = if abs_children.is_empty() {
        0
    } else {
        abs_children.len()
    };
    #[cfg(test)]
    let static_slot_count = if !abs_children.is_empty()
        && BLOCK_FULL_STATIC_STORAGE.with(|flag| flag.get())
    { eff_children.len() } else { static_slot_count };
    let mut abs_static = BlockStaticPositions::new(static_slot_count);
    let mut next_absolute_index = 0;
    let mut parent_is_block_only_inline = false;
    let mut clearance_through = false;
    // A float that left (`display:none`) or must lay out again may have
    // narrowed later siblings' lines, which the clean-child shortcut below
    // cannot see once the float is gone from the context.
    let mut float_geometry_changed = false;

    // css-overflow-4 §5.4: lines a line-clamp container keeps, passed down
    // to the blocks whose lines it counts, so balancing there balances only
    // the kept lines (WPT `line-clamp-balance-002`, `-006`).
    let _clamp_scope = AncestorClampScope(ANCESTOR_CLAMP.get());
    let clamp_base = crate::stack_frames::own_frame(|| if let Some(lines) = node.style.clamp_lines().filter(|&lines| lines > 0) {
        Some(AncestorClamp { lines: Some(lines as usize), bottom: None, content_after: false,
            legacy: node.style.rare().overflow_continue == crate::types::OverflowContinue::WebkitLegacy })
    } else if node.style.clamps_by_height() {
        let (_, max_h) = engine.resolved_content_height_limits(
            &node.style, rbox, c.available_height, font_px, root_font_px);
        let limit = preferred_h.map_or(max_h, |height| height.min(max_h));
        limit.is_finite().then_some(AncestorClamp { lines: None, bottom: Some(content_y + limit), legacy: false,
            content_after: false })
    } else if is_bfc { None } else { _clamp_scope.0 });
    let mut clamp_lines_before = 0usize;
    let mut clamp_previous: Option<Vec<usize>> = None;

    for (eff_idx, child_path) in eff_children.iter().enumerate() {
        let path: &[usize] = &child_path;
        if let Some(base) = clamp_base {
            if let Some(previous) = clamp_previous.replace(path.to_vec()) {
                clamp_lines_before += clamp_participant_lines(grid_child_ref(node, &previous));
            }
            let child = grid_child_ref(node, path);
            ANCESTOR_CLAMP.set(clamp_participant(child).then(|| AncestorClamp {
                lines: base.lines.map(|lines| lines.saturating_sub(clamp_lines_before)),
                bottom: base.bottom,
                legacy: base.legacy,
                // A later sibling with content puts the clamp point inside
                // the container, so an ellipsis follows this child's last
                // kept line (WPT css-text `text-wrap-balance-line-clamp-007`).
                content_after: base.content_after || eff_children.iter().skip(eff_idx + 1)
                    .any(|later| follows_clamp_point(grid_child_ref(node, &later))),
            }));
        }
        // Advance by the collected DOM order even for hidden/inert children.
        // Captures and final positioned layout must use the same dense rank.
        let static_index = abs_children.get(next_absolute_index)
            .filter(|(_, dom_index)| *dom_index == eff_idx)
            .map(|_| {
                let index = next_absolute_index;
                next_absolute_index += 1;
                index
            });
        // Same dense rank as `abs_children`, hidden entries included.
        if static_index.is_some() && node.style.text.writing_mode != WritingMode::HorizontalTB {
            vertical_abs_before.push(block_in_flow_paths.len());
        }
        let ch = grid_child_ref(node, path);
        let child_display = ch.used_display();
        let child_float = ch.style.box_.float;
        let child_clear = ch.style.box_.clear;
        let child_position = ch.style.box_.position;

        if !matches!(child_float, Float::None)
            && (ch.layout.layout_dirty || ch.has_dirty_layout_descendant
                || (matches!(child_display, Display::None) && ch.layout.margin_rect.h > 0.0))
        {
            float_geometry_changed = true;
        }
        if matches!(child_display, Display::None) {
            let child = grid_child_mut(node, path);
            clear_layout_subtree(child);
            visible_scope.completed_child(node, path);
            continue;
        }
        if is_layout_inert_svg_node(ch) {
            continue;
        }
        if matches!(child_position, Position::Absolute | Position::Fixed) {
            // The static position in a frame of its own (row 55).
            crate::stack_frames::own_frame(|| {
                let ch = grid_child_ref(node, path);
                // Record absolute document-space static position for this abs child.
                // content_x/content_y are already in document space; inline_x/child_y
                // are relative to that content origin.
                // CSS 2.1 §10.6.4: the static position is where a static box
                // would be. While every earlier in-flow sibling collapsed through
                // the parent's top, their margins belong to the parent's own
                // group (which moves the parent), so that box sits at the content
                // top; `child_y` was advanced by the group's value for the next
                // sibling's placement (`flow_y`), which counted it twice (WPT
                // CSS2 `abspos-022`: three nested empty blocks before a fixed box).
                let parent_top_adjoins = is_first_in_flow && can_collapse_top;
                let sy = content_y + if parent_top_adjoins { 0.0 } else { child_y };
                let rtl = node.style.text.direction == Direction::RTL;
                // CSS 2.1 §10.3.7: an originally inline-level box between
                // block-level siblings takes its static position from a
                // hypothetical empty line there: past the floats and placed by
                // `text-align` (WPT `static-position/inline-level-absolute-in-
                // block-level-context-*`, Chrome 154).
                let inline_line = (inline_x == 0.0 && inline_line_start_x == 0.0
                    && matches!(ch.style.box_.normal_flow_display, Some(Display::Inline | Display::InlineBlock
                        | Display::InlineFlex | Display::InlineGrid | Display::InlineTable)))
                    .then(|| {
                        let (mut left, mut right) = (0.0, child_content_w);
                        fc.available_width_in(content_x - fc.origin_x, sy - fc.origin_y, 0.01,
                            child_content_w, &mut left, &mut right);
                        // That line would be the container's first formatted
                        // line before any in-flow box, so it takes `text-indent`
                        // from its start edge (css-text-3 §7.1; WPT css-text
                        // `text-indent/text-indent-with-absolute-pos-child`).
                        if crate::layout::inline_layout::line_takes_indent(
                            node.style.text.text_indent_flags, is_first_in_flow, false)
                        {
                            let own_font = node.style.font_size_px(font_px, root_font_px);
                            let indent = engine.res_len(&node.style.text.text_indent, own_font, child_content_w, root_font_px);
                            if rtl { right -= indent } else { left += indent }
                        }
                        let edge = match node.style.text.text_align {
                            TextAlign::Left => left,
                            TextAlign::Right => right,
                            TextAlign::Center => (left + right) / 2.0,
                            TextAlign::End if !rtl => right,
                            TextAlign::Start | TextAlign::Justify if rtl => right,
                            _ => left,
                        };
                        content_x + edge
                    });
                let sx = if rtl {
                    None
                } else {
                    Some(inline_line.unwrap_or(content_x + inline_x.max(inline_line_start_x)))
                };
                if let Some(index) = static_index {
                    abs_static.capture(static_position_slot(index, eff_idx), sx, sy);
                }
                // Also store on the node itself for deeply nested abs elements whose
                // containing block is an ancestor further up the tree.
                let child = grid_child_mut(node, path);
                // In a right-to-left block the static position is the right
                // content edge (CSS 2.1 §10.3.7; WPT CSS2
                // `absolute-non-replaced-width-021..027`: 8px inside the body's
                // margin, not at the viewport edge).
                child.layout.abs_static_x = sx.or(inline_line)
                    .or_else(|| rtl.then_some(content_x + child_content_w));
                child.layout.abs_static_x_is_right_edge = sx.is_none();
                child.layout.abs_static_y = Some(sy);
            });
            continue;
        }

        if engine.fragment_kind() == FragmentKind::Page
            && let Some(start) = forced_page_flow_start(grid_child_ref(node, path).node_id)
            && start > content_y + child_y
        {
            child_y = start - content_y;
            prev_bottom_group = CollapsedMarginGroup::default();
        }

        // A cleared float moves itself below earlier floats without advancing
        // the normal-flow cursor used by following siblings.
        let mut float_child_y = child_y;
        // The bottom of the floats an in-flow box clears, if any.
        let mut clear_floor = None;
        match child_clear {
            Clear::None => {}
            clear => {
                let cleared_y = fc.clear_y(content_y + child_y - fc.origin_y, clear)
                    - (content_y - fc.origin_y);
                if matches!(child_float, Float::None) {
                    let bottom = fc.clear_y(f32::NEG_INFINITY, clear);
                    if bottom.is_finite() {
                        clear_floor = Some(bottom - (content_y - fc.origin_y));
                    }
                } else {
                    float_child_y = cleared_y;
                }
            }
        }

        // Flush any pending inline line before a BLOCK child.
        //
        // ⛔ A float does not flush it. CSS 2.1 §9.5.1: a float's top may not be
        // higher than the top of the current line box — it sits ON that line,
        // and the inline content moves aside for it. Flushing here dropped the
        // float onto the next line whenever any inline content preceded it.
        // CSS 2.1 9.2.1.1: text-free inline block wrappers split block flow
        // without a line strut. Reuse the first wrapper query in this expression.
        let child_is_block_flow = classify_block_child_flow(
            engine, node, path, &mut parent_is_block_only_inline);
        if child_is_block_flow
            && matches!(child_float, Float::None)
            && inline_line_h > 0.0
        {
            child_y += inline_line_h;
            inline_x = 0.0;
            inline_line_start_x = 0.0;
            inline_line_paths.clear();
            inline_line_h = 0.0;
        }
        // CSS 2.1 §9.5.2: a block's clearance depends on its hypothetical
        // position once laid out (its margins collapsed with its first
        // child's); lay it out there and move it only when it needs clearance.
        let mut clear_from = None;
        if let Some(floor) = clear_floor {
            if child_is_block_flow {
                clear_from = Some((child_y, fc.floats.len()));
            } else if floor > child_y {
                child_y = floor;
                prev_bottom_group = CollapsedMarginGroup::default();
            }
        }

        if !matches!(child_float, Float::None) {
            (inline_x, inline_line_start_x) = layout_float_child(
                engine, node, path, c, &geometry, fc, child_float, float_child_y,
                inline_x, inline_line_start_x, &inline_line_paths,
            );
            if node.style.text.writing_mode != WritingMode::HorizontalTB {
                vertical_float_paths.push((child_path, block_in_flow_paths.len()));
            }
            continue;
        }

        if child_is_block_flow {
            // Floats placed before this child (not inside it).
            let floats_before_this_child = fc.floats.len();
            // An inline wrapper's blocks take this box's direction as their
            // containing block's (`containing_block_rtl`).
            // Only a direction that differs from the wrapper's own is stored.
            let wrapper_direction_changed = grid_child_ref(node, path).used_display() == Display::Inline && {
                let cb_rtl = containing_block_rtl(node);
                let child = grid_child_mut(node, path);
                let own_rtl = child.style.text.direction == Direction::RTL;
                child.layout.set_wrapper_cb_rtl((cb_rtl != own_rtl).then_some(cb_rtl))
            };
            // Both containing dimensions must match: percentage-height children
            // need layout when a flex stretch establishes their height.
            // Width must match exactly: even a subpixel change can rewrap text,
            // and this shortcut otherwise bypasses layout_box's width guards.
            // Just reposition them at the current child_y.
            // Floats in this context can narrow the child's lines; their
            // placement may have changed while the child stayed clean.
            if float_geometry_changed && !grid_child_ref(node, path).layout.layout_dirty {
                grid_child_mut(node, path).layout.layout_dirty = true;
            }
            let child = grid_child_ref(node, path);
            let can_skip = !child.layout.layout_dirty
                && !child.has_dirty_descendant
                && !child.has_dirty_layout_descendant
                && child.layout.escaping_float_count == 0
                && fc.floats.is_empty()
                && !float_geometry_changed
                && !child.layout.laid_out_beside_floats
                && child.layout.last_containing_width > 0.0
                && child.layout.last_containing_width == child_content_w
                && super::same_containing_height(child.layout.last_containing_height, child_h)
                && child.layout.last_orthogonal_inline_limit() == geometry.orthogonal_inline_limit
                && child.layout.last_orthogonal_scrollport_limits() == geometry.orthogonal_scrollport_limits
                && child.layout.margin_rect.h > 0.0
                && !wrapper_direction_changed
                && !child.layout.inline_wrapper_has_column_fragments();
            // Viewport-first: a child that needs layout and starts below the
            // cutoff becomes a zero-height placeholder for a later pass. Its
            // previous geometry moves below the cutoff, out of the viewport.
            let cutoff = engine.progressive_cutoff.get();
            if !can_skip && cutoff > 0.0 && (content_y + child_y) > cutoff
                && engine.progressive_eligible.borrow().contains(&node.node_id)
            {
                engine.defer_progressive_child(grid_child_mut(node, path),
                    content_x, content_y + child_y, child_content_w);
                continue;
            }
            let child_is_bfc_pre = node_establishes_bfc(grid_child_ref(node, path));
            if can_skip {
                #[cfg(test)]
                super::subpixel_width_reuse_tests::hit(0);
                // Reposition only — keep cached geometry
                let child = grid_child_mut(node, path);
                let dx = content_x - child.layout.margin_rect.x;
                let dy = (content_y + child_y) - child.layout.margin_rect.y;
                if dx.abs() > 0.01 || dy.abs() > 0.01 {
                    crate::layout::shift_rects(child, dx, dy);
                }
            } else {
                // A child that does NOT establish a BFC shares this one, and
                // that matters before any float has been seen: the floats
                // INSIDE it belong to our context, so later siblings avoid them
                // too. Gating on `seen_float` meant the first such child built
                // its own context and its floats vanished from the parent's
                // list — a float overflowing an `overflow: visible` block
                // stopped affecting everything after it.
                let adjoins_top = is_first_in_flow && can_collapse_top;
                let pending = child_pending_margin(adjoins_top, child_y, prev_bottom_group,
                    first_margin_group, fc.floats.len());
                // Lay the child out where it will most likely end up (CSS 2.1
                // §8.3.1): its border-top edge after its margin-top collapses
                // with the margins before it, or at this box's content top
                // when they all collapse through it. `position_laid_out_
                // block_child` then moves it only by what the margins
                // collapsing through its own top add, so the lines and floats
                // inside it meet the floats of earlier siblings where they
                // really reach (WPT css-ui `outline-028`: a float's 20px
                // bottom margin reaches into the next sibling, which was laid
                // out 30px lower before its margin collapsed with the 30px
                // before it).
                let provisional_y = if node.style.text.writing_mode == WritingMode::HorizontalTB {
                    let margin_top = if trim_leading && adjoins_top { 0.0 } else {
                        style_margin_top(engine, grid_child_ref(node, path), child_content_w, font_px, root_font_px)
                    };
                    if adjoins_top { -margin_top } else {
                        child_y - prev_bottom_group.value() - margin_top
                            + prev_bottom_group.adjoining(CollapsedMarginGroup::from_margin(margin_top)).value()
                    }
                } else { child_y };
                let mut flow_c = child_c(child_content_w, content_x, content_y + provisional_y);
                flow_c.pending_margin = Some(pending);
                // css-layout-api-1 §3.2: a registered layout API container's
                // children establish independent formatting contexts, also
                // when its callback failed and it falls back to flow layout
                // (WPT css-layout-api `box-tree-registered`). An unregistered
                // one is a plain flow root (`box-tree-unregistered`).
                if super::custom::layout_name(node) != 0 && super::custom::is_registered(node) {
                    flow_c.force_independent_formatting_context = true;
                }
                if node.tag == "fieldset" && is_rendered_legend(node, path) {
                    // The legend's constraints in a frame of their own (row 55).
                    crate::stack_frames::own_frame(|| {
                        // HTML §15.3.13: the rendered legend establishes a new
                        // formatting context, so its children's margins stay inside.
                        let mut legend_c = child_c(child_content_w, content_x, content_y + child_y);
                        legend_c.pending_margin = Some(pending);
                        legend_c.force_independent_formatting_context = true;
                        // The UA sheet shrinks `legend:first-of-type` to fit; a
                        // later legend rendered because the first is hidden
                        // shrinks the same way (HTML §15.3.13; WPT
                        // css-conditional `fieldset-legend-change`).
                        let legend = grid_child_ref(node, path);
                        if legend.style.box_.width.is_auto() {
                            let intrinsic = engine.intrinsic_sizes(legend, legend_c.parent_font_px, legend_c.root_font_px);
                            let edges = legend.layout.resolved_pad_left + legend.layout.resolved_pad_right
                                + legend.layout.resolved_border_left + legend.layout.resolved_border_right
                                + legend.layout.resolved_margin_left + legend.layout.resolved_margin_right;
                            let fit = intrinsic.max_content.min((child_content_w - edges).max(intrinsic.min_content));
                            legend_c.forced_width = super::inline_layout::shrink_to_fit_constraints(
                                engine, legend, child_content_w, fit + edges, legend_c.available_height,
                                legend_c.parent_font_px, legend_c.root_font_px,
                            ).forced_width;
                        }
                        engine.layout_box_with_fc(grid_child_mut(node, path), &legend_c, Some(&mut *fc));
                    });
                } else {
                    engine.layout_box_with_fc(grid_child_mut(node, path), &flow_c, Some(&mut *fc));
                }
            }

            if let Some(parent) = decorating_style.as_ref() {
                let child = grid_child_mut(node, path);
                let child_font_px = child.style.font_size_px(font_px, root_font_px);
                propagate_text_decoration_to_inline_runs(engine, child, parent, child_font_px);
            }

            // Floats do not separate this box's top margin from its first
            // in-flow child's (CSS 2.1 §8.3.1: only line boxes, clearance,
            // padding and borders do), whether an ancestor placed them, this
            // box did (a float sibling before the child; WPT CSS2
            // `clear-float-003`, Chrome 154) or they are inside the child
            // (css-flexbox `flexbox_wrap` references). The float records of
            // this box's children move with the box when its parent places
            // it (`position_laid_out_block_child` below).
            let mut parent_top_adjoins = is_first_in_flow && can_collapse_top;
            // A new formatting context that cannot stand beside the floats
            // at this box's content top goes below them, and the margins
            // above it then stay inside this box instead of collapsing
            // through its top (Chrome 154; WPT CSS2 `new-fc-separates-from-
            // float`, `-4`). One that fits beside them still collapses
            // through (`new-fc-beside-adjoining-float`). CSS 2.1 §9.5 leaves
            // the choice to the implementation.
            // A box with `clear` decides its clearance first, from the
            // margins collapsing through this box's top (WPT CSS2
            // floats-clear `adjoining-float-new-fc`).
            if parent_top_adjoins && child_is_bfc_pre && clear_from.is_none()
                && fc.floats.len() > float_count_before
            {
                let child = grid_child_ref(node, path);
                let (mut left, mut right) = (0.0f32, child_content_w);
                fc.margin_box_width_in_with_next_clear(content_x - fc.origin_x, content_y - fc.origin_y,
                    child.layout.border_rect.h.max(0.01), child_content_w, content_y - fc.origin_y,
                    &mut left, &mut right);
                let border_start = child.layout.resolved_margin_left.max(left);
                let border_end = (child_content_w - child.layout.resolved_margin_right).min(right);
                if (left > 0.0 || right < child_content_w)
                    && child.layout.border_rect.w > border_end - border_start + 0.5
                {
                    parent_top_adjoins = false;
                }
            }
            let mut cleared = false;
            if let Some((cursor, floats_before_child)) = clear_from {
                // Keep clearance scratch off the ordinary recursive flow stack.
                crate::stack_frames::own_frame(|| {
                    let child = grid_child_ref(node, path);
                    let own_top = child.layout.collapsed_margin_top_group();
                    // Document coordinates, in the frame this box ends up in. With
                    // clearance the child's margins no longer collapse through
                    // this box's top, so its content top is set by the margins
                    // that did so before (`no-clearance-due-to-large-margin`,
                    // `clear-on-parent-with-margins`: the hypothetical position
                    // of a first child includes its own collapsed margin, which
                    // moves this box).
                    let separated_content_top = final_content_top(first_margin_group);
                    let hypothetical = if parent_top_adjoins {
                        if strut_fixed { strut_origin }
                        else { strut_origin + strut.adjoining(first_margin_group).adjoining(own_top).value() }
                    } else {
                        separated_content_top + trimmed_adjoining_block_placement(child, cursor,
                            prev_bottom_group, false, trim_leading).physical_y
                    };
                    // Only the floats placed before the child: those inside it
                    // (laid out at its hypothetical position) are not cleared
                    // (WPT CSS2 `second-float-inside-empty-cleared-block`).
                    let earlier = &fc.floats[..floats_before_child.min(fc.floats.len())];
                    let floor = cleared_float_bottom(earlier, fc.origin_y, child_clear, float_count_before,
                        separated_content_top - content_y);
                    // The floats this box placed itself move with it: in the
                    // hypothetical position, where the child's margins collapse
                    // through this box's top, they are that much lower too (WPT
                    // CSS2 floats-clear `margin-collapse-142`: the float and the
                    // cleared box share a parent, so clearance is needed).
                    // So do the floats of the ancestors whose tops collapse with
                    // the same margins (`strut_float_from`; WPT CSS2 floats-clear
                    // `adjoining-float-nested-forced-clearance-002`: the floats
                    // of the grandparent move down with the margins collapsing
                    // through it, so the cleared box needs clearance).
                    let hypothetical_floor = if parent_top_adjoins {
                        let from = if strut_fixed { float_count_before } else { strut_float_from };
                        cleared_float_bottom(earlier, fc.origin_y, child_clear, from,
                            hypothetical - content_y)
                    } else { floor };
                    if hypothetical + 0.01 < hypothetical_floor {
                        // Clearance puts the border edge at the floats' bottom and
                        // keeps the margins above it from collapsing with it. Lay
                        // the box out again there: its lines wrap around the
                        // floats it meets at that height.
                        child_y = floor - separated_content_top - own_top.value();
                        fc.floats.truncate(floats_before_child);
                        // Lay it out with its border edge on the floats' bottom:
                        // the constraints' y is its own margin edge, and the
                        // margins collapsing through its top (`own_top`) are
                        // above that edge, not inside it. Laying it out
                        // `own_top` higher put its first lines beside the floats
                        // it clears (WPT css-text `hanging-punctuation-allow-
                        // end` reference: a cleared block whose first child has
                        // a 1em margin).
                        let border_y = content_y + floor - separated_content_top;
                        let mut cleared_c = child_c(child_content_w, content_x,
                            border_y - child.layout.resolved_margin_top);
                        cleared_c.pending_margin = Some(super::PendingMargin {
                            origin_y: floor, positive: 0.0, negative: 0.0, fixed: true, float_from: floats_before_child });
                        engine.layout_box_with_fc(grid_child_mut(node, path), &cleared_c, Some(&mut *fc));
                        prev_bottom_group = CollapsedMarginGroup::default();
                        parent_top_adjoins = false;
                        trim_leading = false;
                        cleared = true;
                    }
                });
            }
            let placement_start_y = child_y;
            grid_child_mut(node, path).layout.has_clearance = cleared;
            let (next_y, placement) = position_laid_out_block_child(
                engine, node, path, c, &geometry, fc, floats_before_this_child, child_y,
                prev_bottom_group, parent_top_adjoins, trim_leading,
            );
            trim_leading &= placement.through;
            // CSS 2.1 §8.3.1: the margins of a self-collapsing box with
            // clearance, and those collapsing with them, do not collapse with
            // the parent's block-end margin (WPT CSS2 `margin-collapse-033`).
            clearance_through = if placement.through { clearance_through || cleared } else { false };
            if parent_top_adjoins {
                first_child_collapsed = true;
                first_margin_group = first_margin_group.adjoining(placement.top);
            } else {
                is_first_in_flow = false;
            }
            child_y = next_y;
            // HTML §15.3.13: the rendered legend sits centred over the
            // fieldset's block-start border, and the fieldset's content starts
            // below max(border, legend). Measured in Chrome: a 18px legend over
            // a 2px border puts the content 18px + padding below the top.
            if node.tag == "fieldset" && is_rendered_legend(node, path) {
                crate::stack_frames::own_frame(|| {
                    let legend_top = content_y + placement_start_y;
                    let legend_h = next_y - placement_start_y;
                    let (border, padding) = (rbox.border_top, rbox.padding_top);
                    let space = border.max(legend_h);
                    let target_top = content_y - border - padding + (space - legend_h) / 2.0;
                    super::shift_rects(grid_child_mut(node, path), 0.0, target_top - legend_top);
                    // HTML §15.3.13: the rendered legend is the first `<legend>`
                    // child wherever it comes, so the content laid out before
                    // it moves below the legend space it opens (WPT
                    // `grid-align-baseline-fieldset-001`: a trailing legend).
                    for earlier in &block_in_flow_paths {
                        super::shift_rects(grid_child_mut(node, earlier), 0.0, space - border);
                    }
                    child_y = placement_start_y + (space - border);
                    node.layout.set_fieldset_legend_space(space);
                });
            }
            prev_bottom_group = placement.pending;
            last_in_flow_path = Some(child_path);
            block_in_flow_paths.push(child_path);
            is_first_in_flow &= placement.through;
            visible_scope.completed_child(node, path);
        } else if grid_child_ref(node, path).style.is_inline_level() {
            (child_y, inline_x, inline_line_start_x, inline_line_h) = layout_inline_child(
                engine, node, child_path, c, &geometry, decorating_style.as_deref(),
                child_y, inline_x, inline_line_start_x, inline_line_h, &mut inline_line_paths,
            );
            // A line box with content separates later margins from the edge.
            if inline_line_h > 0.0 {
                trim_leading = false;
            }
        }
    }

    finish_block_pass(engine, node, rbox, c, &geometry, fc, float_count_before,
        is_bfc, can_collapse_bottom, BlockFinishState {
            clearance_through,
            all_through_top: is_first_in_flow && first_child_collapsed,
            child_y, inline_line_h, prev_bottom_group, first_child_collapsed,
            first_margin_group, last_in_flow_path, block_in_flow_paths,
            vertical_float_paths, vertical_abs_before, abs_children, abs_static,
        })
}

/// The path of a fieldset's rendered legend among its box children.
///
/// HTML §15.3.13: the rendered legend is the first `legend` child that is
/// not `display: none`, floated or absolutely positioned, so a later legend
/// takes over when a container query hides the first one (WPT
/// css-conditional `fieldset-legend-change`). Children are taken in the
/// flat tree as boxes: a `display: contents` child (a shadow tree's
/// `<slot>`) contributes its own children, so a legend slotted into a
/// fieldset in a shadow tree is its rendered legend (WPT html
/// `legend-in-slot`; Chrome 157 agrees, also for a `display: contents`
/// light wrapper).
pub(crate) fn rendered_legend_path(fieldset: &WebCore) -> Option<Vec<usize>> {
    fn walk(node: &WebCore, path: &mut Vec<usize>, depth: usize) -> bool {
        for (index, child) in node.effective_children().iter().enumerate() {
            path.push(index);
            if child.tag == "legend" {
                if child.used_display() != Display::None
                    && child.style.box_.float == Float::None
                    && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
                { return true; }
            } else if depth < 8 && !child.is_text_node() && child.used_display() == Display::Contents
                && walk(child, path, depth + 1)
            { return true; }
            path.pop();
        }
        false
    }
    if fieldset.tag != "fieldset" { return None; }
    let mut path = Vec::new();
    walk(fieldset, &mut path, 0).then_some(path)
}

/// The fieldset's rendered legend box ([`rendered_legend_path`]).
pub(crate) fn rendered_legend(fieldset: &WebCore) -> Option<&WebCore> {
    let path = rendered_legend_path(fieldset)?;
    let mut node = fieldset;
    for &index in &path { node = node.effective_children().get(index)?; }
    Some(node)
}

/// Whether `path` is the fieldset's rendered legend.
pub(super) fn is_rendered_legend(fieldset: &WebCore, path: &[usize]) -> bool {
    rendered_legend_path(fieldset).is_some_and(|legend| legend == path)
}

fn is_empty_line_neutral_inline(node: &WebCore) -> bool {
    if node.used_display() != Display::Inline
        || node.is_text_node()
        || !node.effective_children().is_empty()
        || node.tag == "br"
        || node.is_atomic_inline_replaced()
        || node.attributes.contains_key("contenteditable")
    {
        return false;
    }
    if !node.text.is_empty()
        || !node.style.before_content.is_empty()
        || !node.style.after_content.is_empty()
        || (matches!(node.tag.as_str(), "::before" | "::after" | "::marker")
            && !node.style.rare().content.is_empty())
    {
        return false;
    }
    // Geometry may belong to the previous style or be unresolved on first
    // layout. Only literal zero edges are safe to skip without resolution.
    let has_box_decoration = [
        &node.style.spacing.padding_left, &node.style.spacing.padding_right,
        &node.style.spacing.padding_top, &node.style.spacing.padding_bottom,
        &node.style.spacing.margin_left, &node.style.spacing.margin_right,
        &node.style.spacing.margin_top, &node.style.spacing.margin_bottom,
    ].iter().any(|length| !matches!(length, CssLength::Px(value) if *value == 0.0))
        || [
            (node.style.border.border_left_style, &node.style.border.border_left_width),
            (node.style.border.border_right_style, &node.style.border.border_right_width),
            (node.style.border.border_top_style, &node.style.border.border_top_width),
            (node.style.border.border_bottom_style, &node.style.border.border_bottom_width),
        ].iter().any(|(style, length)| {
            !matches!(style, BorderStyle::None | BorderStyle::Hidden)
                && !matches!(length, CssLength::Px(value) if *value == 0.0)
        })
        || node.style.background.background_color.a > 0
        || !node.style.background.background_image_url.is_empty()
        || node.has_background_image(None);
    !has_box_decoration
}

// ─── Multi-column layout ──────────────────────────────────────────────────────

/// Returns true if this element establishes a multi-column container.
/// css-multicol-2 §3: `column-width`, `column-count` or `column-height`
/// other than `auto`.
pub fn establishes_column_context(style: &ComputedStyle) -> bool {
    style.layout.column_count.is_some() || !style.layout.column_width.is_auto()
        || !style.layout.column_height.is_auto()
}

/// The used `column-height` (css-multicol-2 §4.1), `None` for `auto`. A
/// column-flow fragmentainer always advances, so it is at least zero.
pub(super) fn used_column_height(engine: &LayoutEngine, style: &ComputedStyle, font_px: f32,
    root_font_px: f32) -> Option<f32> {
    if style.layout.column_height.is_auto() { return None; }
    let font = style.font_size_px(font_px, root_font_px);
    Some(engine.res_len(&style.layout.column_height, font, 0.0, root_font_px).max(0.0))
}

/// A child that takes part in column flow.
fn in_column_flow(c: &WebCore) -> bool {
    !matches!(c.used_display(), Display::None)
        && !matches!(c.style.box_.position, Position::Absolute | Position::Fixed)
        && !(c.tag == "#text" && c.text.chars().all(|ch| ch.is_ascii_whitespace()))
}

fn is_distribution_block(child: &WebCore, kind: FragmentKind) -> bool {
    child.style.is_block_level() || kind == FragmentKind::Page && is_in_flow_block(child)
}

/// Path from a multi-column container down to the box whose children are the
/// ones that actually get distributed.
///
/// ⛔ Multi-column is a FRAGMENTATION container (css-multicol-1 §3): the column
/// boxes carry the container's CONTENT, which is not the same as its direct
/// children. A single wrapper block in between — which is how MediaWiki writes
/// every one of its `colonnes` blocks — used to put the whole list in column 1.
/// Seeing through plain wrappers is not full fragmentation (a single tall child
/// still cannot be split), but it is what the common markup needs.
fn distribution_path(node: &WebCore) -> Vec<usize> {
    distribution_path_in(node, FragmentKind::Column)
}

/// `distribution_path` for a flow fragmenting into `kind` fragmentainers.
fn distribution_path_in(node: &WebCore, kind: FragmentKind) -> Vec<usize> {
    let mut path = Vec::new();
    let mut cur = node;
    while path.len() < 8 {
        let mut inflow = cur
            .effective_children()
            .iter()
            .enumerate()
            .filter(|(_, c)| in_column_flow(c));
        let (i, child) = match inflow.next() {
            Some(first) if inflow.next().is_none() => first,
            _ => return path,
        };
        // Only see through a plain, auto-sized block that has content of its own.
        if child.effective_children().is_empty() {
            return path;
        }
        if !matches!(
            child.used_display(),
            Display::Block | Display::FlowRoot | Display::ListItem
        ) {
            return path;
        }
        if !child.style.box_.width.is_auto() || !child.style.box_.height.is_auto() {
            return path;
        }
        // The general spanner collector retains this wrapper's ownership
        // of its absolute children and publishes its column pieces.
        if kind == FragmentKind::Column && child.style.box_.position == Position::Relative
            && is_spanner_wrapper_in(child, 0, true)
        {
            return path;
        }
        if child.style.break_inside.avoids(kind) {
            return path;
        }
        // A clipping box is a column item that fragments as a box, so each
        // fragment gets its own clip (`fragment_overflow_clip_rects`; WPT
        // css-overflow `overflow-clip-margin-mul-column-border-box`
        // reference: an edge-free `overflow: clip` wrapper).
        if child.style.box_.overflow_x == Overflow::Clip || child.style.box_.overflow_y == Overflow::Clip {
            return path;
        }
        // A contained box is monolithic (css-contain-1 §3.1.1; WPT
        // css-contain `contain-size-monolithic-001`): its lines stay in one
        // column, as `may_fragment_with` keeps it whole.
        if child.has_width_containment() || child.has_height_containment()
            || child.style.box_.contain_layout || child.has_scoped_layout_containment() || child.has_paint_containment()
        {
            return path;
        }
        if is_column_spanner(child) {
            return path;
        }
        // Out-of-flow children are laid out by their parent's block pass,
        // which a seen-through wrapper never runs (they kept an empty box),
        // and a positioned wrapper has a relative offset and contains them:
        // such a wrapper is a column item that fragments as a box
        // (`fragment_column_oofs`; WPT css-multicol
        // `abspos-autopos-contained-by-viewport-001`). One holding a
        // spanner is still seen through, so the spanner spans (WPT
        // `abspos-containing-block-outside-spanner`).
        if !holds_column_span(child, 0) && (child.style.box_.position != Position::Static
            || crate::layout::establishes_positioned_containing_block(child)
            || child.effective_children().iter().any(|grandchild|
                matches!(grandchild.style.box_.position, Position::Absolute | Position::Fixed)
                    && !matches!(grandchild.used_display(), Display::None)))
        {
            return path;
        }
        // Below a formatting-context root `column-span: all` does not span
        // (css-multicol-1 §6.1), so such a root holding one stays a column
        // item that fragments whole instead of exposing it as a spanner
        // (WPT `intrinsic-size-004`).
        fn holds_column_span(node: &WebCore, depth: usize) -> bool {
            depth < 8 && node.effective_children().iter().any(|child| in_column_flow(child)
                && (child.style.layout.column_span_all || holds_column_span(child, depth + 1)))
        }
        // Nor below a box that contains fixed-position descendants: a
        // transform or filter (WPT `multicol-span-all-010`).
        if (node_establishes_bfc(child) || crate::layout::establishes_fixed_positioned_containing_block(child))
            && holds_column_span(child, 0)
        {
            return path;
        }
        // A nested multicol container keeps its own columns.
        if establishes_column_context(&child.style) {
            return path;
        }
        // Seeing through drops a wrapper's own box edges; one with padding
        // or borders fragments as a box instead (`SplitFlow`), unless it is
        // the inline-only target whose edges `layout_see_through_lines`
        // slices.
        // So does a block-start or block-end margin: seen through, it was
        // dropped (a lone `margin-top: 50px` wrapper started at the column
        // top; Chrome 157 keeps it, WPT css-multicol `multicol-fill-balance-009`).
        // And so does an inline-start or inline-end margin, whose used value
        // is non-zero (an auto-width block's `auto` inline margins are 0):
        // seen through, the items laid out at the column's edge (WPT
        // css-page `margin-boxes/background-001-print-ref`: a lone `<div
        // style="margin: 0 4em">` in the page flow).
        let has_margin = {
            let zero = |length: &CssLength| matches!(length, CssLength::Zero)
                || matches!(length, CssLength::Px(value) if *value == 0.0);
            let spacing = &child.style.spacing;
            !zero(&spacing.margin_top) || !zero(&spacing.margin_bottom)
                || [&spacing.margin_left, &spacing.margin_right].into_iter()
                    .any(|margin| !zero(margin) && !margin.is_auto())
        };
        // And so does a block formatting context root (the root element,
        // CSS 2.1 §9.4.1, or `flow-root`, `overflow` other than visible)
        // whose first or last in-flow block would collapse a margin through
        // its edge: such margins stay inside it (§8.3.1). Seen through, its
        // box was rebuilt around the items' border boxes (WPT css-page
        // `page-background-001`: `<html>` started at `<body>`'s border top,
        // 8px into the first page). With no such margin seeing through
        // gives the same geometry.
        let contains_margins = (node_establishes_bfc(child) || child.layout.is_document_element)
            && (edge_margin_adjoins(child, true, 0) || edge_margin_adjoins(child, false, 0));
        if (has_box_edges(child) || has_margin || contains_margins) && child.effective_children().iter()
            .any(|grandchild| in_column_flow(grandchild) && is_distribution_block(grandchild, kind))
        {
            return path;
        }
        path.push(i);
        cur = child;
    }
    path
}

/// Column-flow items below a multicol target, as paths: its children,
/// with each wrapper that holds a spanner (`is_spanner_wrapper`) replaced by
/// its own items. Also returns those wrappers, outermost first.
fn column_flow_items(target: &WebCore, relative_spanners: bool) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    fn walk(node: &WebCore, prefix: &mut Vec<usize>, items: &mut Vec<Vec<usize>>,
        wrappers: &mut Vec<Vec<usize>>, depth: usize, relative_spanners: bool) {
        for (index, child) in node.effective_children().iter().enumerate() {
            // A fieldset's rendered legend sits in its border, outside the
            // column flow (`layout_block_columns` places it).
            if depth == 0 && node.tag == "fieldset" && is_rendered_legend(node, &[index]) { continue; }
            prefix.push(index);
            if depth < 8 && is_spanner_wrapper_in(child, 0, relative_spanners) {
                wrappers.push(prefix.clone());
                let (top, bottom) = spanner_wrapper_padding(child).unwrap_or_default();
                let (margin_top, margin_bottom) = spanner_wrapper_margins(child, 16.0, 16.0).unwrap_or_default();
                if top + margin_top > 0.0 {
                    let mut head = prefix.clone();
                    head.push(WRAPPER_HEAD);
                    items.push(head);
                }
                walk(child, prefix, items, wrappers, depth + 1, relative_spanners);
                if spanner_wrapper_height(child).is_some() || bottom + margin_bottom > 0.0 {
                    let mut filler = prefix.clone();
                    filler.push(WRAPPER_FILLER);
                    items.push(filler);
                }
            } else {
                items.push(prefix.clone());
            }
            prefix.pop();
        }
    }
    let (mut items, mut wrappers) = (Vec::new(), Vec::new());
    walk(target, &mut Vec::new(), &mut items, &mut wrappers, 0, relative_spanners);
    (items, wrappers)
}

/// Wraps the inline content of the blocks (and inline boxes) below `node`
/// that hold a spanner in anonymous blocks, so that `is_spanner_wrapper`
/// sees them through: the spanner spans and the text around it fills the
/// columns (CSS 2.1 §9.2.1.1; WPT `multicol-span-all-block-sibling-003`).
fn normalize_spanner_wrappers(node: &mut WebCore, depth: usize, relative_spanners: bool) {
    if depth >= 8 { return; }
    for child in node.effective_children_mut() {
        if !matches!(child.used_display(), Display::Block | Display::Inline) || child.shadow_root.is_some()
            || child.skips_contents() || is_column_spanner(child)
            || !child.effective_children().iter().any(|grandchild| is_in_flow_block(grandchild)
                || (grandchild.used_display() == Display::Inline
                    && grandchild.effective_children().iter().any(is_in_flow_block)))
        {
            continue;
        }
        normalize_spanner_wrappers(child, depth + 1, relative_spanners);
        let holds = child.effective_children().iter().any(|grandchild| in_column_flow(grandchild)
            && (is_column_spanner(grandchild) || is_spanner_wrapper_in(grandchild, depth + 1, relative_spanners)));
        if holds {
            wrap_mixed_children_in_anonymous_blocks(child);
        }
    }
}

/// Path element marking the filler item that `column_flow_items` appends
/// after the items of a sized spanner wrapper (`spanner_wrapper_height`).
const WRAPPER_FILLER: usize = usize::MAX;
/// Path element marking the item before a spanner wrapper's children that
/// stands for its top padding.
const WRAPPER_HEAD: usize = usize::MAX - 1;

fn is_wrapper_filler(item: &[usize]) -> bool {
    matches!(item.last(), Some(&WRAPPER_FILLER | &WRAPPER_HEAD))
}

/// Block-axis edges (padding plus border) of a spanner wrapper whose box
/// edges are all fixed lengths; `None` with other lengths or cloned
/// decorations. They are empty space in the column flow before and after
/// its children (WPT `multicol-span-all-013`), and the wrapper's fragments
/// slice them (css-break-3 §5.4): the first holds the top ones, the last
/// the bottom ones (Chrome 157; WPT `multicol-span-all-children-height-006`,
/// `-008`).
fn spanner_wrapper_padding(node: &WebCore) -> Option<(f32, f32)> {
    spanner_wrapper_edges(node).map(|edges| (edges[0], edges[2]))
}

/// The inline-axis edges (left, right) of a spanner wrapper: its children
/// are laid out that much inside each column box.
fn spanner_wrapper_inline_edges(node: &WebCore) -> (f32, f32) {
    spanner_wrapper_edges(node).map_or((0.0, 0.0), |edges| (edges[3], edges[1]))
}

/// Padding plus border of a spanner wrapper, top, right, bottom, left.
fn spanner_wrapper_edges(node: &WebCore) -> Option<[f32; 4]> {
    let (borders, padding) = spanner_wrapper_box_edges(node)?;
    let edges = [0, 1, 2, 3].map(|side| borders[side] + padding[side]);
    if edges.iter().any(|&edge| edge > 0.0)
        && node.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone
    {
        return None;
    }
    Some(edges)
}

/// Border widths and padding of a spanner wrapper (top, right, bottom,
/// left), when all are fixed lengths.
fn spanner_wrapper_box_edges(node: &WebCore) -> Option<([f32; 4], [f32; 4])> {
    let (spacing, border) = (&node.style.spacing, &node.style.border);
    let px = |length: &CssLength| match length {
        CssLength::Zero => Some(0.0),
        CssLength::Px(value) if *value >= 0.0 => Some(*value),
        _ => None,
    };
    let border_px = |width: &CssLength, style: crate::types::BorderStyle|
        if matches!(style, crate::types::BorderStyle::None | crate::types::BorderStyle::Hidden) { Some(0.0) }
        else { px(width) };
    Some(([border_px(&border.border_top_width, border.border_top_style)?,
            border_px(&border.border_right_width, border.border_right_style)?,
            border_px(&border.border_bottom_width, border.border_bottom_style)?,
            border_px(&border.border_left_width, border.border_left_style)?],
        [px(&spacing.padding_top)?, px(&spacing.padding_right)?, px(&spacing.padding_bottom)?,
            px(&spacing.padding_left)?]))
}

/// Block-axis margins of a spanner wrapper: fixed, non-negative `px` or
/// `em` lengths (`None` otherwise; `em` against the wrapper's font size from
/// `font_px`). Like its padding they are empty space in the column flow
/// before and after its children, except that a margin adjoining a spanner
/// that is the wrapper's first (last) in-flow child collapses with the
/// spanner's (CSS 2.1 §8.3.1; WPT `multicol-span-all-margin-nested-002`,
/// where Chrome 154 keeps both margins and is 20px taller).
fn spanner_wrapper_margins(node: &WebCore, font_px: f32, root_font_px: f32) -> Option<(f32, f32)> {
    let own_font = node.style.font_size_px(font_px, root_font_px);
    let px = |length: &CssLength| match length {
        CssLength::Zero => Some(0.0),
        CssLength::Px(value) if *value >= 0.0 => Some(*value),
        CssLength::Em(value) if *value >= 0.0 => Some(*value * own_font),
        _ => None,
    };
    Some((px(&node.style.spacing.margin_top)?, px(&node.style.spacing.margin_bottom)?))
}

/// The fixed `height` of a spanner wrapper. Its fragments before each
/// spanner consume their content's extent (at most what is left), and what
/// is left after its last spanner is empty space in the column flow, which
/// breaks anywhere (Chrome 154: an 80px wrapper holding only a spanner
/// leaves two 40px balanced columns after it; WPT
/// `non-adjacent-spanners-000`, `multicol-span-all-children-height-*`).
fn spanner_wrapper_height(node: &WebCore) -> Option<f32> {
    match node.style.box_.height {
        CssLength::Zero => Some(0.0),
        CssLength::Px(value) if value >= 0.0 => Some(value),
        _ => None,
    }
}

/// The flow of a filler of height `h`: empty space that breaks anywhere.
fn filler_split(h: f32, cb_x: f32, cb_w: f32, font_px: f32) -> SplitFlow {
    let pieces = vec![FlowPiece { kind: PieceKind::Continuous, top: 0.0, bottom: h,
        start_top: 0.0, breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false }];
    let boxes = vec![SplitBox { path: Vec::new(), kind: BoxKind::Continuous, top: 0.0, bottom: h,
        content_top: 0.0, bottom_edges: 0.0, first: 0, last: 0, cb_x, cb_w, parent_font: font_px,
        clone_top: 0.0, clone_bottom: 0.0, repeats_table_sections: false, rel_dy: 0.0, growth: Growth::Content }];
    SplitFlow { pieces, boxes, tail: 0.0, largest_run: 0.0, parallel_from: None, kind: FragmentKind::Column,
        rel_dy: 0.0, parallel: Vec::new() }
}

/// A block in the column flow that a spanner below it splits, laid out as
/// its children's sequence: an edge-free, margin-free, auto-height block in
/// the multicol's formatting context with only block-level children, one of
/// them a spanner or such a wrapper. An inline box holding only block-level
/// children is one too: the blocks split it (CSS 2.1 §9.2.1.1) and its
/// spanner spans (Chrome 154; WPT `spanner-in-child-after-parallel-flow-003`,
/// `-004`). Transforms, filters, containment and formatting-context roots
/// keep a `column-span: all` descendant from spanning (css-multicol-1 §6.1;
/// WPT `multicol-span-all-010`), so those are never seen through.
pub(super) fn is_spanner_wrapper(node: &WebCore, depth: usize) -> bool {
    is_spanner_wrapper_in(node, depth, false)
}

fn measured_relative_spanner_wrapper(node: &WebCore) -> bool {
    let style = &node.style.box_;
    style.position == Position::Relative && node.used_display() == Display::Block
        && style.width.is_auto()
        && (spanner_wrapper_height(node).is_some() || style.height.is_auto() && {
            let mut absolute_children = node.effective_children().iter().filter(|child| {
                child.used_display() != Display::None && child.style.box_.position == Position::Absolute
            }).peekable();
            has_static_leaf_after_last_spanner(node)
                || absolute_children.peek().is_some() && absolute_children.all(|child| {
                    let positioned = &child.style.box_;
                    child.effective_children().is_empty()
                        && positioned.top.is_auto() && !positioned.bottom.is_auto()
                })
        })
        && [&style.top, &style.right, &style.bottom, &style.left].into_iter().all(CssLength::is_auto)
        && !has_box_edges(node) && spanner_wrapper_margins(node, 16.0, 16.0) == Some((0.0, 0.0))
}

/// An edge-free relative wrapper can preserve the static position of its
/// trailing absolute leaf in the last row, after a direct spanner.
fn has_static_leaf_after_last_spanner(node: &WebCore) -> bool {
    let mut children = node.effective_children().iter().rev()
        .filter(|child| child.used_display() != Display::None && !multicol_collapsed_whitespace(child));
    let (Some(leaf), Some(spanner)) = (children.next(), children.next()) else { return false };
    let style = &leaf.style.box_;
    leaf.effective_children().is_empty() && style.position == Position::Absolute
        && [&style.top, &style.right, &style.bottom, &style.left].into_iter().all(CssLength::is_auto)
        && is_column_spanner(spanner)
        && children.all(|child| child.style.box_.position != Position::Absolute)
}

/// A normalized relative inline can expose its spanner without losing the
/// line fragments that establish its absolute containing block.
fn relative_inline_spanner_wrapper(node: &WebCore) -> bool {
    let style = &node.style.box_;
    if node.used_display() != Display::Inline || style.position != Position::Relative
        || !matches!(style.vertical_align, VerticalAlign::Baseline)
        || [&style.top, &style.right, &style.bottom, &style.left].into_iter().any(|length| !length.is_auto())
        || has_box_edges(node)
    {
        return false;
    }
    let [before, spanner, after] = node.effective_children() else { return false };
    let text_run = |run: &WebCore| run.tag == "anonymous-block"
        && run.effective_children().iter().any(|child| child.is_text_node());
    is_column_spanner(spanner) && text_run(before) && text_run(after)
        && before.effective_children().iter().all(WebCore::is_text_node)
        && after.effective_children().iter().all(|child| {
            let style = &child.style.box_;
            child.is_text_node() || (style.position == Position::Absolute
                && child.effective_children().is_empty()
                && matches!(style.top, CssLength::Zero | CssLength::Px(_))
                && matches!(style.width, CssLength::Px(_))
                && matches!(style.height, CssLength::Px(_)))
        })
}

fn is_spanner_wrapper_in(node: &WebCore, depth: usize, relative_spanners: bool) -> bool {
    let style = &node.style;
    let measured_relative = relative_spanners && measured_relative_spanner_wrapper(node);
    let relative_inline = relative_spanners && relative_inline_spanner_wrapper(node);
    let zero = |length: &CssLength| matches!(length, CssLength::Zero)
        || matches!(length, CssLength::Px(value) if *value == 0.0);
    if depth >= 8 || !matches!(node.used_display(), Display::Block | Display::Inline)
        || (style.box_.position != Position::Static && !measured_relative && !relative_inline)
        || style.box_.float != Float::None || (has_box_edges(node) && spanner_wrapper_padding(node).is_none())
        || spanner_wrapper_margins(node, 16.0, 16.0).is_none()
        || !(style.box_.height.is_auto() || spanner_wrapper_height(node).is_some())
        || !(style.box_.min_height.is_auto() || zero(&style.box_.min_height))
        || style.has_transform() || !style.rare().filter.is_empty()
        || style.box_.contain_layout || node.has_paint_containment()
        || node.has_width_containment() || node.has_height_containment()
        || node_establishes_bfc(node) || establishes_column_context(style) || is_column_spanner(node)
        || style.text.writing_mode != WritingMode::HorizontalTB
        || node.shadow_root.is_some() || node.skips_contents()
    {
        return false;
    }
    if relative_inline { return true; }
    let mut holds_spanner = false;
    for child in node.effective_children() {
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && child.used_display() != Display::None
        {
            // The Column flow can re-use sizing from the relative wrapper's
            // ordinary block pass for its direct absolute leaf children.
            if measured_relative && child.style.box_.position == Position::Absolute
                && child.effective_children().is_empty() { continue; }
            return false;
        }
        if !in_column_flow(child) { continue; }
        if measured_relative && !spanner_has_independent_layout_inputs(child, 0) { return false; }
        // An inline box that is itself a wrapper (one holding a spanner) is
        // seen through like a block one (WPT `multicol-span-all-019`).
        let nested_wrapper = is_spanner_wrapper_in(child, depth + 1, relative_spanners);
        if child.is_text_node() || (!child.style.is_block_level() && !nested_wrapper) { return false; }
        holds_spanner |= is_column_spanner(child) || nested_wrapper;
    }
    holds_spanner
}

/// Gives a wrapper the column flow saw through (`column_flow_items`) its
/// fragments: per column of each segment between its spanners, the extent
/// of its in-flow children there.
/// The splits of the column-flow segment `start..end`, with their
/// `parallel_from` indices made relative to the segment as the balancing
/// helpers expect (placement keeps them flow-wide). Borrowed unless a
/// segment after a spanner holds a parallel flow.
fn segment_splits(splits: &[Option<SplitFlow>], start: usize, end: usize)
    -> std::borrow::Cow<'_, [Option<SplitFlow>]> {
    let segment = &splits[start..end];
    if start == 0 || !segment.iter().flatten().any(|split| split.parallel_from.is_some()) {
        return std::borrow::Cow::Borrowed(segment);
    }
    std::borrow::Cow::Owned(segment.iter().map(|split| split.clone().map(|mut split| {
        split.parallel_from = split.parallel_from.and_then(|from| from.checked_sub(start));
        split
    })).collect())
}

/// Column boxes on one pitch: the first column's x (the rightmost one in
/// RTL), the column width, the gap, and the direction.
#[derive(Clone, Copy, Debug)]
struct ColumnBox {
    x: f32,
    width: f32,
    gap: f32,
    rtl: bool,
}

/// `columns` is the column geometry when the columns sit on one pitch (no
/// nested-row shifts).
fn place_spanner_wrapper(wrapper: &mut WebCore, filler: &[Rect], columns: Option<ColumnBox>) {
    let mut spanner_tops: Vec<f32> = Vec::new();
    let mut pieces: Vec<Rect> = filler.to_vec();
    for child in wrapper.effective_children() {
        if !in_column_flow(child) { continue; }
        if is_column_spanner(child) {
            spanner_tops.push(child.layout.border_rect.y);
        } else if child.layout.box_fragments.is_empty() {
            pieces.push(child.layout.border_rect);
        } else {
            pieces.extend(child.layout.box_fragments.iter().copied());
        }
    }
    let mut groups: Vec<(usize, Rect)> = Vec::new();
    // Pieces in one column box belong to one fragment, whatever their inline
    // offsets (the wrapper's own inline edges inset its children, while its
    // head and filler span the column).
    let column_of = |x: f32| columns.filter(|c| c.width + c.gap > 0.0).map(|c| {
        let pitch = c.width + c.gap;
        if c.rtl { ((c.x + c.width - x - 0.5) / pitch).floor() } else { ((x - c.x + 0.5) / pitch).floor() }
    });
    let mut keys: Vec<Option<f32>> = Vec::new();
    for piece in pieces {
        let segment = spanner_tops.iter().filter(|&&top| top <= piece.y + 0.01).count();
        let key = column_of(if columns.is_some_and(|c| c.rtl) { piece.right() } else { piece.x });
        let same = |(other, rect): &(usize, Rect), group_key: Option<f32>| *other == segment
            && match (group_key, key) { (Some(a), Some(b)) => a == b, _ => (rect.x - piece.x).abs() < 0.5 };
        match groups.iter().zip(&keys).position(|(group, &group_key)| same(group, group_key)) {
            Some(index) => {
                let rect = &mut groups[index].1;
                let (x0, y0) = (rect.x.min(piece.x), rect.y.min(piece.y));
                let (x1, y1) = (rect.right().max(piece.right()), rect.bottom().max(piece.bottom()));
                *rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
            }
            None => {
                groups.push((segment, piece));
                keys.push(key);
            }
        }
    }
    // Flow order: by segment, then column.
    if keys.iter().all(Option::is_some) {
        let mut order: Vec<usize> = (0..groups.len()).collect();
        order.sort_by(|&a, &b| groups[a].0.cmp(&groups[b].0)
            .then(keys[a].unwrap_or(0.0).total_cmp(&keys[b].unwrap_or(0.0))));
        groups = order.into_iter().map(|index| groups[index]).collect();
    }
    // An auto-width wrapper is as wide as the column box it is in, whatever
    // its children's widths: its background spans the column (WPT
    // `multicol-span-all-children-height-004a`).
    if let Some(column) = columns.filter(|c| c.width + c.gap > 0.0 && wrapper.style.box_.width.is_auto()) {
        let pitch = column.width + column.gap;
        for (_, rect) in &mut groups {
            let k = if column.rtl { -((column.x - rect.x) / pitch).ceil() }
                else { ((rect.x - column.x) / pitch).floor() };
            let x = column.x + k * pitch;
            if rect.x >= x - 0.5 && rect.right() <= x + column.width + 0.5 {
                (rect.x, rect.w) = (x, column.width);
            }
        }
    }
    // A sized wrapper hands its height out in order: each fragment takes
    // at most what is left, and content beyond it overflows (Chrome 154: a
    // 10px wrapper over 140px of content has a 10px first fragment and a
    // 0px second one).
    if let Some(total) = spanner_wrapper_height(wrapper) {
        let (top, bottom) = spanner_wrapper_padding(wrapper).unwrap_or_default();
        let total = total + top + bottom;
        groups.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.x.total_cmp(&b.1.x)));
        let rtl = wrapper.style.text.direction == Direction::RTL;
        if rtl { groups.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.x.total_cmp(&a.1.x))); }
        let mut left = total;
        for (_, rect) in &mut groups {
            rect.h = rect.h.min(left).max(0.0);
            left -= rect.h;
        }
    }
    // Holding only spanners, it is an empty box where the first one starts.
    let empty = || {
        let spanner = wrapper.effective_children().iter()
            .find(|child| in_column_flow(child) && is_column_spanner(child))?;
        let rect = spanner.layout.border_rect;
        Some(Rect::new(rect.x, rect.y - spanner.layout.resolved_margin_top.max(0.0), rect.w, 0.0))
    };
    let Some(first) = groups.first().map(|&(_, rect)| rect).or_else(empty) else { return };
    // Its edges were never resolved by a layout pass of its own: paint
    // reads them for its borders and background areas.
    let (borders, padding) = spanner_wrapper_box_edges(wrapper).unwrap_or_default();
    let layout = &mut wrapper.layout;
    [layout.resolved_border_top, layout.resolved_border_right, layout.resolved_border_bottom,
        layout.resolved_border_left] = borders;
    [layout.resolved_pad_top, layout.resolved_pad_right, layout.resolved_pad_bottom,
        layout.resolved_pad_left] = padding;
    for rect in [&mut layout.content_rect, &mut layout.padding_rect, &mut layout.border_rect,
        &mut layout.margin_rect] { *rect = first; }
    layout.box_fragments = if groups.len() > 1 { groups.into_iter().map(|(_, rect)| rect).collect() }
        else { Vec::new() };
    layout.layout_dirty = false;
}

/// Whether `node` may have non-zero padding or border on any side.
/// Whether a non-zero block-start (`top`) or block-end margin of `node`'s
/// first (last) in-flow block, or of one nested in it with no border,
/// padding or formatting context of its own between, adjoins `node`'s
/// content edge (CSS 2.1 §8.3.1). Specified values: the column flow
/// chooses its items before they are laid out.
fn edge_margin_adjoins(node: &WebCore, top: bool, depth: usize) -> bool {
    if depth >= 8 { return false; }
    let zero = |margin: &CssLength| matches!(margin, CssLength::Zero)
        || matches!(margin, CssLength::Px(value) if *value == 0.0) || margin.is_auto();
    let children = node.effective_children();
    let inflow: Vec<&WebCore> = children.iter()
        .filter(|child| in_column_flow(child) && child.style.is_block_level()).collect();
    let ordered: Box<dyn Iterator<Item = &&WebCore>> = if top { Box::new(inflow.iter()) } else { Box::new(inflow.iter().rev()) };
    for child in ordered {
        let (near, far) = if top { (&child.style.spacing.margin_top, &child.style.spacing.margin_bottom) }
            else { (&child.style.spacing.margin_bottom, &child.style.spacing.margin_top) };
        if !zero(near) { return true; }
        // An empty self-collapsing block lets the margins after it collapse
        // through to the edge too (CSS 2.1 §8.3.1).
        let self_collapsing = child.effective_children().iter().all(|grandchild| !in_column_flow(grandchild))
            && !has_box_edges(child) && !node_establishes_bfc(child)
            && (child.style.box_.height.is_auto() || zero(&child.style.box_.height))
            && zero(&child.style.box_.min_height);
        if self_collapsing {
            if !zero(far) { return true; }
            continue;
        }
        return !has_box_edges(child) && !node_establishes_bfc(child) && edge_margin_adjoins(child, top, depth + 1);
    }
    false
}

fn has_box_edges(node: &WebCore) -> bool {
    let (spacing, border) = (&node.style.spacing, &node.style.border);
    let zero = |length: &CssLength| matches!(length, CssLength::Zero)
        || matches!(length, CssLength::Px(value) if *value == 0.0);
    let no_border = |width: &CssLength, style: crate::types::BorderStyle|
        zero(width) || matches!(style, crate::types::BorderStyle::None | crate::types::BorderStyle::Hidden);
    ![&spacing.padding_top, &spacing.padding_right, &spacing.padding_bottom, &spacing.padding_left]
        .into_iter().all(zero)
        || !no_border(&border.border_top_width, border.border_top_style)
        || !no_border(&border.border_right_width, border.border_right_style)
        || !no_border(&border.border_bottom_width, border.border_bottom_style)
        || !no_border(&border.border_left_width, border.border_left_style)
}

fn child_at<'a>(node: &'a WebCore, path: &[usize]) -> &'a WebCore {
    path.iter().fold(node, |cur, &i| &cur.effective_children()[i])
}

fn child_at_mut<'a>(node: &'a mut WebCore, path: &[usize]) -> &'a mut WebCore {
    let mut cur = node;
    for &i in path {
        let tmp = cur;
        cur = &mut tmp.effective_children_mut()[i];
    }
    cur
}

fn spanner_has_independent_layout_inputs(node: &WebCore, depth: usize) -> bool {
    if node.used_display() == Display::None { return true; }
    if depth >= 64 || node.shadow_root.is_some() || node.skips_contents()
        || !matches!(node.used_display(), Display::Block | Display::Inline | Display::FlowRoot)
        || node.style.box_.position != Position::Static
        || node.style.text.writing_mode != WritingMode::HorizontalTB
        || node.style.container_type != ContainerType::Normal
        || node.style.box_.contain_layout || node.has_scoped_layout_containment()
        || node.has_width_containment() || node.has_height_containment()
        || !matches!(node.style.anchor_name.as_str(), "" | "none")
        || node.style.box_.overflow_x != Overflow::Visible || node.style.box_.overflow_y != Overflow::Visible
        || node.is_atomic_inline_replaced()
        || establishes_column_context(&node.style)
        || node.style.before_style.is_some() || node.style.after_style.is_some()
        || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
    { return false; }
    node.effective_children().iter().all(|child|
        spanner_has_independent_layout_inputs(child, depth + 1))
}

pub(super) struct ColumnMetrics {
    pub count: u32,
    pub width: f32,
    pub gap: f32,
}

pub(super) fn column_metrics(engine: &LayoutEngine, style: &ComputedStyle,
    content_w: f32, font_px: f32, root_font_px: f32) -> ColumnMetrics {
    // 1. Determine column gap
    let gap = if !style.layout.column_gap.is_auto() {
        engine.res_len_for_style(style, &style.layout.column_gap, font_px, content_w, root_font_px)
    } else {
        font_px // Default gap is 1em
    };

    // 2. Determine column count
    let col_count_from_width = if !style.layout.column_width.is_auto() {
        // `ch`/`ex`/`cap` resolve with the element's measured font (WPT
        // css-multicol `multicol-width-ch-001`: 13ch of Ahem is 130px).
        // A zero (or sub-pixel) column width counts as 1px, as Chrome does
        // (WPT `zero-column-width-layout`: `column-width: 0` in a 50px box
        // gives fifty 1px columns); the spec's division would be by zero.
        let cw = engine.res_len_for_style(style, &style.layout.column_width, font_px, content_w, root_font_px)
            .max(1.0);
        ((content_w + gap) / (cw + gap)).floor().clamp(1.0, u32::MAX as f32) as u32
    } else {
        u32::MAX
    };

    let n_cols = match style.layout.column_count {
        Some(c) if c > 0 => {
            let c = c as u32;
            if !style.layout.column_width.is_auto() {
                c.min(col_count_from_width)
            } else {
                c
            }
        }
        _ => {
            if col_count_from_width == u32::MAX {
                1
            } else {
                col_count_from_width
            }
        }
    }
    .max(1);

    // 3. Column width
    let total_gaps = gap * (n_cols - 1) as f32;
    // css-multicol-1 §3.4 step 11: the used column width is `max(0, …)`. A 1px
    // floor made every column one pixel wider than the spec allows once the
    // gaps alone exceeded the available width.
    let col_w = ((content_w - total_gaps) / n_cols as f32).max(0.0);
    ColumnMetrics { count: n_cols, width: col_w, gap }
}

/// Used column inputs a multicol container hands to the see-through box whose
/// inline-only lines it fragments (`LayoutEngine::multicol_line_owner`).
/// The target is laid out in the first column box; `edges` are its
/// block-axis box edges (with the wrappers' collapsed margins).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InheritedColumns {
    pub owner: u32,
    pub count: u32,
    pub width: f32,
    pub gap: f32,
    pub balance: bool,
    pub height_limit: Option<f32>,
    pub rtl: bool,
    pub edges: super::inline_columns::FragmentEdges,
}

/// A multicol container in an outer column flow that does not fit in the
/// outer column it starts in (css-multicol-1 §8, nested multicol;
/// css-break-3 §4): its own columns are cut into rows at the outer
/// fragmentainer ends. Row 0 is `first_h` tall below the content top (what
/// is left of the outer column), later rows `row_h` (a whole outer
/// column), or `grid.tail_h` from `grid.tail_from` on (an outer last row
/// that balancing made shorter). The container is laid out as if
/// unfragmented, its rows stacked below one another, and that stack is what
/// the outer flow slices into its columns; the content of row `r` is laid
/// out in the `r`-th outer column after the first, at that column's top
/// (`OuterGrid::offset`). The container sets `applied` once it has laid
/// out its columns that way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NestedColumnRows {
    pub owner: u32,
    pub first_h: f32,
    pub row_h: f32,
    pub advance: f32,
    pub applied: bool,
    /// Set by the container: the first row holds its first content (an
    /// unbreakable piece, or the first `orphans` lines).
    pub first_row_fits: bool,
    /// Set by the container: the first row holds its first content once
    /// the avoid, orphans and widows rules are relaxed (css-break-3 §4.4):
    /// a monolithic piece, or the first line.
    pub first_row_fits_relaxed: bool,
    /// Every layout of the owner during the cut takes the rows, not only
    /// the first (a table cell, which its table lays out more than once).
    pub repeat: bool,
    /// Fragmentation that provides the outer rows.
    pub outer_kind: FragmentKind,
    /// Where the outer fragmentainers after the first lie.
    pub grid: OuterGrid,
}

/// The outer fragmentainers a nested multicol's rows go to, from the one it
/// starts in: one line of columns `advance` apart, or with an outer
/// `column-wrap` (css-multicol-2 §4.2) rows of `per_row` columns `pitch`
/// apart. Rows from `tail_from` (counted from the first) are `tail_h` tall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OuterGrid {
    /// Columns per outer row; 0 for a single line of columns.
    pub per_row: usize,
    /// The first outer column's index in its row.
    pub start_index: usize,
    /// Inline distance between row groups supplied by a nested outer line.
    pub row_inline_advance: f32,
    pub pitch: f32,
    pub tail_from: usize,
    pub tail_h: f32,
}

impl OuterGrid {
    /// One line of equal columns.
    pub(crate) const LINE: OuterGrid = OuterGrid { per_row: 0, start_index: 0, row_inline_advance: 0.0, pitch: 0.0,
        tail_from: usize::MAX, tail_h: 0.0 };
}

impl NestedColumnRows {
    /// Offset of the `row`-th outer column from the first, across and down
    /// (column tops).
    fn outer_offset(&self, row: usize) -> (f32, f32) {
        let grid = &self.grid;
        if grid.per_row == 0 { return (row as f32 * self.advance, 0.0); }
        let column = grid.start_index + row;
        let group = (column / grid.per_row) as f32;
        (((column % grid.per_row) as f32 - grid.start_index as f32) * self.advance
            + group * grid.row_inline_advance, group * grid.pitch)
    }

    /// Height of row `row` below its start (row 0: below the content top).
    pub(crate) fn height(&self, row: usize) -> f32 {
        if row == 0 { self.first_h } else if row >= self.grid.tail_from { self.grid.tail_h } else { self.row_h }
    }

    /// Offset of row `row`'s columns from where they would be unfragmented
    /// (the first row's place), across and down.
    pub(crate) fn row_offset(&self, row: usize) -> (f32, f32) {
        if row == 0 { return (0.0, 0.0); }
        let (dx, dy) = self.outer_offset(row);
        (dx, self.first_h - self.row_h + dy)
    }

    /// The outer row holding stacked position `y` below the content top.
    pub(crate) fn row_at(&self, y: f32) -> usize {
        if y < self.first_h - 0.01 || self.row_h <= 0.0 { return 0; }
        let full = self.grid.tail_from.saturating_sub(1);
        let rel = y - self.first_h + 0.01;
        let rows = (rel / self.row_h).floor().max(0.0);
        if (rows as usize) < full || self.grid.tail_h <= 0.0 { return 1 + rows as usize; }
        let rest = rel - full as f32 * self.row_h;
        1 + full + (rest / self.grid.tail_h).floor().max(0.0) as usize
    }

    /// Stacked position where row `row` starts. Row 0 starts `row_h -
    /// first_h` above the content top, where its outer column does
    /// (`ColumnSlots::phase`).
    pub(crate) fn row_start(&self, row: usize) -> f32 {
        if row == 0 { return self.first_h - self.row_h; }
        let full = (row - 1).min(self.grid.tail_from.saturating_sub(1));
        self.first_h + full as f32 * self.row_h + (row - 1 - full) as f32 * self.grid.tail_h
    }

    /// Height of the grid row starting at `row_start(row)`: a whole outer
    /// column for row 0.
    pub(crate) fn grid_height(&self, row: usize) -> f32 {
        if row == 0 { self.row_h } else { self.height(row) }
    }

    /// `y` when it is a row start, else the start of the next row: where a
    /// forced break at `y` resumes (css-break-3 §3).
    pub(crate) fn next_row_start(&self, y: f32) -> f32 {
        let row = self.row_at(y);
        if y <= 0.01 && self.first_h >= self.row_h - 0.01 || (y - self.row_start(row)).abs() <= 0.01 { y }
        else { self.row_start(row + 1) }
    }

    /// What moves content at stacked position `y` into its outer column.
    pub(crate) fn stacked_shift(&self, y: f32) -> (f32, f32) {
        let row = self.row_at(y);
        if row == 0 { return (0.0, 0.0); }
        let (dx, dy) = self.row_offset(row);
        (dx, dy - self.row_start(row))
    }

    /// Top of row `row`'s outer column relative to the content top, and its
    /// offset across.
    pub(crate) fn column_origin(&self, row: usize) -> (f32, f32) {
        let (dx, dy) = self.outer_offset(row);
        (dx, self.first_h - self.row_h + dy)
    }

    /// Origins of `total` columns of `per_row` columns `step` apart, relative
    /// to the first one (`PlannedLineColumns::origins`).
    pub(crate) fn origins(&self, total: usize, per_row: usize, step: f32, rtl: bool) -> Box<[(f32, f32)]> {
        let per_row = per_row.max(1);
        (0..total.max(1)).map(|column| {
            let (dx, dy) = self.row_offset(column / per_row);
            let index = (column % per_row) as f32;
            (dx + if rtl { -step * index } else { step * index }, dy)
        }).collect()
    }

    /// One published row per row of columns (`MulticolGeometry::rows`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn multicol_rows(&self, heights: &[f32], ranges: &[std::ops::Range<usize>],
        first_origin: (f32, f32), per_row: usize, width: f32, gap: f32, rtl: bool) -> Box<[MulticolRow]> {
        let per_row = per_row.max(1);
        heights.iter().enumerate().map(|(row, &height)| {
            let (dx, dy) = self.row_offset(row);
            let start = (row * per_row).min(ranges.len());
            let end = ((row + 1) * per_row).min(ranges.len());
            MulticolRow {
                first_column: Rect::new(first_origin.0 + dx, first_origin.1 + dy, width, height),
                column_advance: [if rtl { -(width + gap) } else { width + gap }, 0.0],
                column_axis: 0,
                column_count: per_row,
                row_gap_before: false,
                positioned_rule_height: 0.0,
                occupied_columns: if end > start { vec![0..end - start] } else { Vec::new() }.into_boxed_slice(),
                line_ranges: Some(ranges[start..end].to_vec().into_boxed_slice()),
            }
        }).collect()
    }
}

/// Line placements a multicol flow computed for one of its inline-only
/// children that it splits between columns (`LayoutEngine::multicol_line_plan`).
/// The child is laid out in its first column box; line `i` goes to column
/// `lines[i].0` after that one, `lines[i].1` below that column's top.
#[derive(Debug)]
pub(crate) struct PlannedLineColumns {
    pub owner: u32,
    pub count: u32,
    pub width: f32,
    pub gap: f32,
    pub rtl: bool,
    /// Per column counted from the first: its origin relative to the first
    /// column's, when columns are not one inline advance apart on one row
    /// (`column-wrap: wrap`, css-multicol-2 §4.2).
    pub origins: Option<Box<[(f32, f32)]>>,
    pub column_height: f32,
    /// Distance from the column top to the child's content top in its first
    /// column, and its bottom padding plus border.
    pub leading: f32,
    pub trailing: f32,
    pub lines: Box<[(usize, f32)]>,
    /// Descendants the enclosing column flow already owns, relative to this block.
    pub outer_oof_paths: Box<[Box<[usize]>]>,
}

/// The multicol content is one inline-only block (a lone `<p>`) reached
/// through wrappers: fragment its measured lines across the columns, as the
/// container's own inline-only flow does, instead of placing it atomically
/// in the first column. The target may have margins, borders and padding,
/// which fragment with `box-decoration-break: slice`: its collapsed top
/// margin, top border and padding occupy the first column only, its bottom
/// padding and border must fit in the last, and its horizontal edges repeat
/// in every column (css-break-3 §5.4; Chrome 154). Wrappers may only add
/// non-negative vertical margins, which collapse with the target's.
/// Returns `None` to use atomic placement.
#[allow(clippy::too_many_arguments)]
fn layout_see_through_lines(
    engine: &LayoutEngine, node: &mut WebCore, path: &[usize], height_limit: Option<f32>,
    content_x: f32, content_y: f32, content_w: f32, font_px: f32, root_font_px: f32,
    used_rule_width: f32, columns: &ColumnMetrics,
) -> Option<f32> {
    // `text-box-trim` on the container trims every column's first and last
    // line (css-inline-3 §4; Chrome 157): the split column flow does that
    // per column (`trim_line_boundaries`), this path does not.
    if path.is_empty() || node.style.text.writing_mode != WritingMode::HorizontalTB
        || node.style.rare().text_box_trim != 0
    {
        return None;
    }
    let mut cur: &WebCore = node;
    let mut parent_font = font_px;
    let mut target_parent_font = font_px;
    let (mut margin_top, mut margin_bottom) = (0.0f32, 0.0f32);
    let mut target_box = None;
    let mut bfc_wrapper = false;
    for (depth, &i) in path.iter().enumerate() {
        cur = &cur.effective_children()[i];
        let own_font = cur.style.font_size_px(parent_font, root_font_px);
        // Percentages resolve against the column box, the target's
        // containing block.
        let rb = engine.res_box_for_node(cur, own_font, columns.width, root_font_px);
        let is_target = depth + 1 == path.len();
        let fixed_edges = if is_target { vec![] } else {
            vec![rb.margin_right, rb.margin_left, rb.padding_top, rb.padding_right,
                rb.padding_bottom, rb.padding_left, rb.border_top, rb.border_right,
                rb.border_bottom, rb.border_left]
        };
        if fixed_edges.iter().any(|edge| edge.abs() > 0.01)
            || rb.margin_top < 0.0 || rb.margin_bottom < 0.0
            || cur.style.text.writing_mode != WritingMode::HorizontalTB
            || cur.style.text.direction != node.style.text.direction
            || cur.style.box_.position != Position::Static
            || establishes_column_context(&cur.style)
        {
            return None;
        }
        margin_top = margin_top.max(rb.margin_top);
        margin_bottom = margin_bottom.max(rb.margin_bottom);
        if !is_target {
            bfc_wrapper |= node_establishes_bfc(cur);
            target_parent_font = own_font;
        } else {
            target_box = Some(rb);
        }
        parent_font = own_font;
    }
    let rb = target_box?;
    let has_block_edges = margin_top > 0.01 || margin_bottom > 0.01;
    let has_edges = has_block_edges || [rb.padding_top, rb.padding_right, rb.padding_bottom,
        rb.padding_left, rb.border_top, rb.border_right, rb.border_bottom, rb.border_left]
        .iter().any(|edge| edge.abs() > 0.01);
    // A formatting-context wrapper keeps its margins apart from the target's;
    // cloned decorations repeat per column.
    if (has_block_edges && bfc_wrapper)
        || (has_edges && cur.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone)
    {
        return None;
    }
    if !matches!(cur.used_display(), Display::Block | Display::FlowRoot)
        || cur.effective_children().is_empty()
        || !super::inline_layout::supports_inline_columns(cur,
            super::inline_layout::has_split_inline_flow(cur))
    {
        return None;
    }
    // css-box-4 §3.3: a trimmed container edge discards the collapsed
    // margins that adjoin it (the wrappers' and the target's), so the first
    // fragment starts at the content top and no trailing margin is balanced.
    let (trim_start, trim_end) = margin_trim_sides(&node.style.margin_trim);
    if trim_start { margin_top = 0.0; }
    if trim_end { margin_bottom = 0.0; }
    let rtl = node.style.text.direction == Direction::RTL;
    let inherited = InheritedColumns {
        owner: cur.node_id,
        count: columns.count,
        width: columns.width,
        gap: columns.gap,
        balance: node.style.layout.column_fill != ColumnFill::Auto,
        height_limit,
        rtl,
        edges: super::inline_columns::FragmentEdges {
            leading: margin_top + rb.border_top + rb.padding_top,
            trailing: rb.padding_bottom + rb.border_bottom,
            trailing_margin: margin_bottom,
        },
    };
    let target = child_at_mut(node, path);
    // The cached box was laid out without (or with other) column inputs.
    target.layout.layout_dirty = true;
    let previous = engine.multicol_line_owner.replace(Some(inherited));
    // The target's border box starts below the collapsed top margin, in the
    // first column box.
    let first_column_x = if rtl { content_x + content_w - columns.width } else { content_x };
    engine.layout_box(target, &Constraints::new(columns.width, first_column_x,
        content_y + margin_top - rb.margin_top, target_parent_font, root_font_px));
    engine.multicol_line_owner.set(previous);
    // The inner box keeps its line ranges for text hit-testing; the container
    // owns the copy that paints its column rules, rebased to its own content
    // origin.
    let mut geometry = target.layout.multicol.as_deref()?.clone();
    let (dx, dy) = (target.layout.content_rect.x - content_x, target.layout.content_rect.y - content_y);
    for row in &mut geometry.rows {
        row.first_column.x += dx;
        row.first_column.y += dy;
    }
    if let Some(bounds) = &mut geometry.inline_bounds {
        bounds.x += dx;
        bounds.y += dy;
    }
    // The container's content height is the column height; a balanced or
    // capped column truncates the trailing margin.
    let height = geometry.rows.first().map_or(0.0, |row| row.first_column.h);
    // Publish the target's border-box fragments (slice) for paint, CSSOM
    // and hit-testing: the first runs from its border top to the column end,
    // the last from the column top to its last line plus bottom edges.
    target.layout.box_fragments.clear();
    if let Some(row) = geometry.rows.first()
        && let Some(ranges) = row.line_ranges.as_deref()
        && ranges.len() > 1
    {
        let border = target.layout.border_rect;
        let bottom_edges = rb.padding_bottom + rb.border_bottom;
        let column_bottom = content_y + height;
        let mut fragments = Vec::with_capacity(ranges.len());
        for (column, range) in ranges.iter().enumerate() {
            let x = border.x + column as f32 * row.column_advance[0];
            let top = if column == 0 { border.y } else { content_y };
            let bottom = if column + 1 == ranges.len() {
                target.layout.line_cache.get(range.end.saturating_sub(1))
                    .map_or(column_bottom, |line| line.y + line.height + bottom_edges)
            } else { column_bottom };
            fragments.push(Rect::new(x, top, border.w, (bottom - top).max(0.0)));
        }
        target.layout.box_fragments = fragments;
    }
    geometry.used_rule_width = used_rule_width;
    node.layout.multicol = Some(Box::new(geometry));
    let span = Rect::new(content_x, content_y, content_w, height);
    let mut cur: &mut WebCore = node;
    for &i in &path[..path.len() - 1] {
        let tmp = cur;
        cur = &mut tmp.effective_children_mut()[i];
        cur.layout.box_fragments.clear();
        cur.layout.content_rect = span;
        cur.layout.padding_rect = span;
        cur.layout.border_rect = span;
        cur.layout.margin_rect = span;
    }
    Some(height)
}

/// Lay out node's children in a multi-column arrangement.
/// Returns the total content height.
/// `percent_basis` is the container's definite content height, which the
/// percentage heights of its column-flow children and spanners resolve
/// against (css-multicol-1 §2; Chrome 154; WPT
/// `multicol-span-all-children-height-001…003`).
pub fn layout_columns(
    engine: &LayoutEngine,
    node: &mut WebCore,
    (height_limit, percent_basis): (Option<f32>, Option<f32>),
    content_x: f32,
    content_y: f32,
    content_w: f32,
    font_px: f32,
    root_font_px: f32,
    (used_rule_width, used_row_rule_width): (f32, f32),
) -> f32 {
    // The page flow of paged media (`paged.rs`) fragments into pages; every
    // other column flow into columns. Restored when this flow ends.
    let kind = engine.fragment_kind_of(node);
    let _kind = engine.enter_fragmentation(kind);
    // Float floors belong to the flow that set them (`FloatFloorScope`).
    let _float_floors = FloatFloorScope::enter(Vec::new());
    let child_constraints = |width: f32, x: f32, y: f32| match percent_basis {
        Some(height) => Constraints::with_height(width, height, x, y, font_px, root_font_px),
        None => Constraints::new(width, x, y, font_px, root_font_px),
    };
    let ColumnMetrics { count: n_cols, width: col_w, gap } =
        column_metrics(engine, &node.style, content_w, font_px, root_font_px);
    // css-multicol-2 §4.2: overflow columns may wrap into rows separated by
    // `row-gap`, whose `normal` is 1em in a multicol container.
    // An outer column flow may cut these columns into rows at its
    // fragmentainer ends (`NestedColumnRows`): rows of that height with no
    // gap, stacked here and moved into the outer columns as they are placed.
    let nested_rows = engine.nested_column_rows.get()
        .filter(|rows| rows.owner == node.node_id && (!rows.applied || rows.repeat));
    if let Some(rows) = nested_rows {
        engine.nested_column_rows.set(Some(NestedColumnRows { applied: true, ..rows }));
    }
    let nested_rows = nested_rows.map(|rows| NestedColumnRows { applied: true, ..rows });
    let columns_across_pages = nested_rows.is_some_and(|rows| rows.outer_kind == FragmentKind::Page);
    // A container with rows of its own height (`column-wrap`,
    // css-multicol-2 §4.2), no taller than the outer column, keeps them and
    // their gaps: each row lies in one outer column, a row that does not
    // fit in what is left of it starts the next, and a gap at an outer
    // break is truncated (`ColumnSlots::outer`; WPT css-multicol
    // `column-height-007`, `-027`…`-029`). Taller rows are cut at the outer
    // column ends like a container without rows, each row's part in an
    // outer column holding all its columns; a row that ends inside an outer
    // column leaves the rest of it empty and the next row starts the next
    // outer column (`ColumnSlots::own_h`; Chrome 157; WPT css-multicol
    // `column-height-025`).
    let own_rows = nested_rows.filter(|rows| column_wrap_applies(&node.style)
        && height_limit.is_some_and(|height| height.is_finite() && height > 0.0 && height <= rows.row_h + 0.01));
    let own_tall_rows = height_limit.filter(|&height| nested_rows.is_some() && own_rows.is_none()
        && column_wrap_applies(&node.style) && height.is_finite() && height > 0.0);
    // A cut container's own definite height ends its stacked rows: the row
    // holding that end is only as tall as what is left of it, and content
    // past it goes to that row's overflow columns, not to further rows
    // (css-multicol-1 §8.1; Chrome 157; WPT css-multicol
    // `multicol-rule-nested-balancing-004`).
    let own_end = height_limit.filter(|height| height.is_finite() && own_rows.is_none()
        && own_tall_rows.is_none() && !column_wrap_applies(&node.style));
    let nested_last_row = own_end.zip(nested_rows).map(|(end, rows)| (end, rows.row_at((end - 0.01).max(0.0))))
        .filter(|&(_, last)| last >= 1 && nested_rows.is_some_and(|rows| last < rows.grid.tail_from));
    let nested_rows = match (nested_rows, nested_last_row) {
        (Some(rows), Some((end, last))) => Some(NestedColumnRows { grid: OuterGrid { tail_from: last,
            tail_h: (end - rows.row_start(last)).max(0.0), ..rows.grid }, ..rows }),
        (rows, _) => rows,
    };
    let nested_last_row = nested_last_row.map(|(_, last)| last);
    let height_limit = match nested_rows {
        Some(rows) if own_rows.is_none() => Some(rows.row_h),
        _ => height_limit,
    };
    let nest_shift = |stacked: f32| nested_rows.map_or((0.0, 0.0), |rows| rows.stacked_shift(stacked));
    let wrap = nested_rows.is_some() || column_wrap_applies(&node.style);
    let row_gap = if !wrap || nested_rows.is_some() && own_rows.is_none() { 0.0 } else {
        let own_font = node.style.font_size_px(font_px, root_font_px);
        if node.style.layout.row_gap.is_auto() { own_font } else {
            engine.res_len(&node.style.layout.row_gap, own_font, percent_basis.unwrap_or(0.0),
                root_font_px).max(0.0)
        }
    };

    // 4. First-pass layout to get child heights (with span-all flag)
    // CSS 2.1 §9.2.1.1 in a wrapper: inline content beside its spanner lies
    // in anonymous blocks, each a column-flow item of its own (Chrome 154;
    // WPT `multicol-span-all-block-sibling-003`). Before the path is chosen:
    // a lone wrapper is the distribution target itself.
    let relative_spanners = kind == FragmentKind::Column;
    normalize_spanner_wrappers(node, 0, relative_spanners);
    let path = distribution_path_in(node, kind);
    // Wrapping rows place the target's lines through the general path.
    if let Some(height) = (!wrap).then_some(()).and_then(|()| layout_see_through_lines(engine, node, &path, height_limit,
        content_x, content_y, content_w, font_px, root_font_px, used_rule_width,
        &ColumnMetrics { count: n_cols, width: col_w, gap }))
    {
        return height;
    }
    // A see-through target with inline-only content whose lines the
    // container cannot fragment itself (negative or formatting-context
    // margins, `box-decoration-break: clone`, a list item) is not a list of
    // column-flow children: let the container's own children fragment
    // instead, wrappers included (`SplitFlow`).
    let path = if !path.is_empty() && {
        let target = child_at(node, &path);
        target.effective_children().iter().filter(|child| in_column_flow(child))
            .all(|child| !is_distribution_block(child, kind))
    } { Vec::new() } else { path };
    // A seen-through target's inline content beside its blocks lies in
    // anonymous blocks (CSS 2.1 §9.2.1.1), which its own block pass would
    // have made: without them each inline child was a column item laid out
    // as a block, so `<span>…</span><br>` made two lines (WPT css-multicol
    // `multicol-nested-016`).
    if !path.is_empty() { wrap_mixed_children_in_anonymous_blocks(child_at_mut(node, &path)); }
    let path = wrap_inline_float_run(node, path, kind);
    // The column-flow items below the target: its children, except that an
    // edge-free wrapper holding a spanner is replaced by its own children
    // (css-multicol-1 §6.1: a spanner may sit deeper than the container's
    // children; WPT `spanner-in-child-after-parallel-flow-*`). The wrappers
    // get their fragments from their children once these are placed.
    let (items, spanner_wrappers) = column_flow_items(child_at(node, &path), relative_spanners);
    // Per item: the inline edges (left, right) of the spanner wrappers it
    // lies in, which inset it in every column box (CSS 2.1 §10.3.3: the
    // wrapper's content box is its containing block; Chrome 157; WPT
    // `multicol-span-all-children-height-006`, `-008`).
    let item_insets: Vec<(f32, f32)> = {
        let target = child_at(node, &path);
        items.iter().map(|item| {
            let (mut cur, mut left, mut right) = (target, 0.0f32, 0.0f32);
            for &index in &item[..item.len().saturating_sub(1)] {
                cur = &cur.effective_children()[index];
                let (l, r) = spanner_wrapper_inline_edges(cur);
                left += l;
                right += r;
            }
            (left, right)
        }).collect()
    };
    let inset = |index: usize, x: f32| {
        let (left, right) = item_insets.get(index).copied().unwrap_or_default();
        (x + left, (col_w - left - right).max(0.0))
    };
    // Callback-bearing engines retain the original observable sequence.
    let elide_spanner_measurements = n_cols > 1 && engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let elide_spanner_measurements = elide_spanner_measurements
        && !BLOCK_MULTICOL_MEASURE_SPANNERS.with(|flag| flag.get());
    let mut child_heights: Vec<(f32, bool, bool, bool)> = Vec::new();
    // Flow contributions with sibling margins collapsed (css-break-3 §5.2
    // truncation variants), parallel to `child_heights`.
    let mut flow_edges: Vec<ColumnFlowEdges> = Vec::new();
    // Children that may split between columns, parallel to `child_heights`.
    let mut splits: Vec<Option<SplitFlow>> = Vec::new();
    // Margin-box heights of floats in the column flow, parallel to
    // `child_heights`; a float adds nothing to the flow itself.
    let mut floats: Vec<Option<f32>> = Vec::new();
    // Multicol children whose rows these columns cut (`NestedColumnRows`),
    // parallel to `child_heights`. Only filled columns of a known height
    // are cut: balancing would depend on how the nested rows break.
    let mut nested: Vec<bool> = Vec::new();
    // Per item: its index among the target's children, and whether it is a
    // multicol container that a balanced column height may cut into rows.
    let mut item_child: Vec<usize> = Vec::new();
    let mut nested_candidate: Vec<bool> = Vec::new();
    // Per item: whether the first pass laid it out beside earlier floats
    // (`pass_fc`), which a float-floor re-layout does not repeat.
    let mut pass_beside: Vec<bool> = Vec::new();
    #[cfg(test)]
    let trace_clear_balance = kind == FragmentKind::Column
        && std::env::var_os("WC_MC_TRACE_CLEAR_BALANCE").is_some();
    // A single balanced column of a definite height is that height whenever
    // a nested container overflows it (the overflow goes to overflow
    // columns, css-multicol-1 §8.1), so it cuts rows like a filled one
    // (WPT `multicol-rule-nested-balancing-004`).
    // A container with its own `column-wrap` rows of a definite height
    // (css-multicol-2 §4.2) cuts nested multicols at its fragmentainer ends
    // too: its rows before the last are filled, so only the last row's
    // balancing sees the nested flow, as breakable space (WPT css-multicol
    // `column-height-008`).
    let wrap_cuts = nested_rows.is_none() && column_wrap_applies(&node.style);
    let nested_column_h = height_limit.filter(|height| height.is_finite()
        && (!wrap && (node.style.layout.column_fill == ColumnFill::Auto || n_cols == 1) || wrap_cuts));
    // The outer fragmentainers a nested multicol starting in column `k`
    // (`row_gap` apart rows of `n_cols`) would go to, before balancing.
    let wrap_grid = |k: usize, pitch: f32| if wrap_cuts {
        OuterGrid { per_row: n_cols as usize, start_index: k % n_cols.max(1) as usize, row_inline_advance: 0.0, pitch,
            tail_from: usize::MAX, tail_h: 0.0 }
    } else { OuterGrid::LINE };
    let nested_advance = if node.style.text.direction == Direction::RTL { -(col_w + gap) } else { col_w + gap };
    // Multicols inside split items are cut where they start only in an
    // unbalanced flow (`fragment_wrapped_multicol`).
    let fill_auto = node.style.layout.column_fill == ColumnFill::Auto;
    let trim_flags = node.style.rare().text_box_trim;
    let relative_spanner_oofs = measure_relative_spanner_oofs(engine, child_at_mut(node, &path),
        &spanner_wrappers, col_w, (content_x, content_y), font_px, root_font_px);
    {
        let target = child_at_mut(node, &path);
        let target_rtl = containing_block_rtl(target);
        let mut previous = CollapsedMarginGroup::default();
        // Floats met so far in the current run, placed as if the run stayed
        // in its first column, and the flow position there: a paragraph that
        // starts beside them is measured with its lines narrowed, so that
        // balancing and its split see the lines the final placement lays out
        // against the column's float context (Chrome 154).
        let mut pass_fc = FloatContext { floats: Vec::new(), origin_x: content_x, origin_y: content_y };
        let mut pass_cursor = 0.0f32;
        let mut avoid_next = false;
        for (child_index, item) in items.iter().enumerate() {
            let (item_x, item_w) = inset(child_index, content_x);
            if is_wrapper_filler(item) {
                // Sized after this pass (`spanner_wrapper_height`); like the
                // end of a box with a height, it separates sibling margins.
                child_heights.push((0.0, false, false, false));
                flow_edges.push(ColumnFlowEdges::default());
                floats.push(None);
                splits.push(None);
                nested.push(false);
                item_child.push(child_index);
                pass_beside.push(false);
                nested_candidate.push(false);
                previous = CollapsedMarginGroup::default();
                avoid_next = false;
                continue;
            }
            let child = child_at_mut(&mut *target, item);
            if multicol_collapsed_whitespace(child) {
                clear_layout_subtree(child);
                continue;
            }
            if matches!(child.used_display(), Display::None) {
                clear_layout_subtree(child);
                continue;
            }
            if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
                continue;
            }
            // A box split by an earlier pass (or one of its descendants)
            // keeps its first fragment's geometry and planned lines; measure
            // it whole again.
            dirty_split_fragments(child, 0);
            if child.style.box_.float != Float::None {
                layout_column_float(engine, child,
                    &child_constraints(item_w, item_x, content_y));
                // A floated multicol that starts the column flow stays in
                // its first column (no break precedes it), so one taller than
                // what is left there has its rows cut at the column end like
                // an in-flow one (css-multicol-1 §8; Chrome 157 ends its
                // fragment at the column end; WPT css-multicol
                // `nested-floated-multicol-with-monolithic-child`).
                if let Some(column_h) = nested_column_h.filter(|_| pass_cursor <= 0.01
                    && pass_fc.floats.is_empty() && nested_multicol_target(child).is_some_and(|path| path.is_empty()))
                {
                    let natural = child_constraints(item_w, item_x, content_y);
                    let constraints = prepare_float_constraints(engine, child, &natural).unwrap_or(natural);
                    let border_top = child.layout.border_rect.y;
                    fragment_nested_multicol(engine, child, &constraints, border_top, content_y, column_h,
                        nested_advance, false, OuterGrid::LINE);
                }
                child_heights.push((0.0, false, false, false));
                // Float margins never collapse; one after a break is truncated.
                let margin_top = child.layout.resolved_margin_top;
                flow_edges.push(ColumnFlowEdges { follow_top: margin_top, forced_top: margin_top,
                    ..Default::default() });
                let float_h = super::float_margin_box_height(child);
                floats.push(Some(float_h));
                let split = if n_cols <= 1 && height_limit.is_none() { None }
                    else { column_split_flow_in(child, item_x, item_w, font_px, root_font_px, engine) };
                if n_cols > 1 && float_h.is_finite() {
                    let layout = &child.layout;
                    let float_w = if layout.resolved_margin_left < 0.0 || layout.resolved_margin_right < 0.0 {
                        layout.border_rect.w + layout.resolved_margin_left + layout.resolved_margin_right
                    } else { layout.margin_rect.w.max(0.0) };
                    let side = if child.style.box_.float == Float::Right { FloatSide::Right } else { FloatSide::Left };
                    let font = child.style.font_size_px(font_px, root_font_px);
                    let shape_margin = engine.res_len_for_style(&child.style, &child.style.shape_margin, font,
                        col_w, root_font_px);
                    let reference = crate::layout::float_shape_reference(&child.style, &child.layout, root_font_px);
                    let image_shape = crate::layout::FloatImageShapeScope::enter(child);
                    pass_fc.place_float_in(engine, font, 0.0, pass_cursor, float_w, float_h, col_w, side,
                        &child.style.shape_outside, shape_margin, reference);
                    drop(image_shape);
                }
                splits.push(split);
                nested.push(false);
                item_child.push(child_index);
                pass_beside.push(false);
                nested_candidate.push(false);
                continue;
            }
            floats.push(None);
            if is_column_spanner(child) || column_item_forces(engine, child, kind, true) {
                pass_fc.floats.clear();
                pass_cursor = 0.0;
            }
            // CSS 2 §9.5.2: a box that clears the floats starts below them,
            // not beside them; its flow includes the clearance.
            let pass_clearance = if child.style.box_.clear != Clear::None && !is_column_spanner(child)
                && child.style.is_block_level() {
                (pass_fc.clear_y(pass_cursor, child.style.box_.clear) - pass_cursor).max(0.0)
            } else { 0.0 };
            let beside_pass_floats = !is_column_spanner(child) && !child.is_text_node()
                && child.style.is_block_level()
                && pass_fc.floats.iter().any(|float| float.clear > pass_cursor + pass_clearance);
            // Balancing excludes spanners, and final placement measures their
            // full-width height. No provisional column-width geometry is used.
            let h = if is_column_spanner(child) && elide_spanner_measurements
                && spanner_has_independent_layout_inputs(child, 0)
            {
                0.0
            } else {
                #[cfg(test)]
                if is_column_spanner(child) {
                    BLOCK_MULTICOL_SPANNER_MEASUREMENTS.with(|calls| calls.set(calls.get() + 1));
                }
                if beside_pass_floats {
                    let mut fc = pass_fc.clone();
                    child.layout.layout_dirty = true;
                    engine.layout_box_with_fc(child,
                        &child_constraints(item_w, item_x, content_y + pass_cursor),
                        Some(&mut fc))
                } else {
                    // A spanner establishes an independent formatting context
                    // (css-multicol-1 §6.1): its children's margins stay inside
                    // it (WPT `multicol-span-all-margin-nested-firstchild-001`).
                    let constraints = if is_column_spanner(child) { child_constraints(col_w, content_x, content_y) }
                        else { child_constraints(item_w, item_x, content_y) };
                    let constraints = if is_column_spanner(child) {
                        constraints.with_independent_formatting_context() } else { constraints };
                    engine.layout_box(child, &constraints)
                }
            };
            let spanner = is_column_spanner(child);
            if item.len() == 1 && !spanner && !beside_pass_floats {
                align_column_block(engine, child, item_x, item_w, target_rtl);
            }
            // A multicol child taller than what is left of the column has its
            // rows cut at the column ends (where the column starts is known
            // here only for the first; final placement lays it out again).
            let is_nested = !spanner && !beside_pass_floats && nested_column_h.is_some_and(|column_h| {
                let column_top = content_y - (pass_cursor + pass_clearance).rem_euclid(column_h);
                let border_top = child.layout.border_rect.y;
                // Where the first pass is in the rows is approximate (gaps
                // ignored); placement cuts it again (`renest`).
                let grid = wrap_grid(((pass_cursor + pass_clearance) / column_h).floor().max(0.0) as usize,
                    column_h + row_gap);
                fragment_nested_multicol(engine, child, &child_constraints(item_w, item_x, content_y),
                    border_top, column_top, column_h, nested_advance,
                    avoid_next || child.style.break_before.avoids(kind), grid) != NestedCut::Whole
            });
            let edges = if spanner {
                previous = CollapsedMarginGroup::default();
                ColumnFlowEdges { flow: h, unforced_start: h, forced_start: h, ..Default::default() }
            } else {
                let mut edges = ColumnFlowEdges::measure(child, previous);
                previous = adjoining_block_placement(child, 0.0, previous, false).pending;
                edges.flow += pass_clearance;
                edges.follow_top += pass_clearance;
                edges
            };
            let edges = ColumnFlowEdges { avoid_before: !spanner && (avoid_next
                || child.style.break_before.avoids(kind)), ..edges };
            avoid_next = !spanner && child.style.break_after.avoids(kind);
            #[cfg(test)]
            if trace_clear_balance {
                eprintln!("clear-balance measure item={child_index} id={} clear={:?} lead_br={} cursor={pass_cursor} clearance={pass_clearance} context_floats={} flow={} border={} escaped={}",
                    child.node_id, child.style.box_.clear, starts_with_clearing_break(child), pass_fc.floats.len(),
                    edges.flow, child.layout.border_rect.h, child.layout.escaping_float_count);
            }
            pass_cursor += edges.flow;
            if spanner || column_item_forces(engine, child, kind, false) {
                pass_fc.floats.clear();
                pass_cursor = 0.0;
            }
            child_heights.push((
                edges.flow,
                spanner,
                column_item_forces(engine, child, kind, true),
                column_item_forces(engine, child, kind, false),
            ));
            flow_edges.push(edges);
            splits.push(if is_nested { Some(nested_multicol_split(child, content_x, col_w, font_px)) }
                else if spanner || n_cols <= 1 && height_limit.is_none() { None }
                else { column_split_flow_in(child, item_x, item_w, font_px, root_font_px, engine)
                    .map(|mut split| { trim_line_boundaries(engine, trim_flags, child, &mut split); split }) });
            nested.push(is_nested);
            item_child.push(child_index);
            pass_beside.push(beside_pass_floats);
            nested_candidate.push(!spanner && !is_nested && !beside_pass_floats && n_cols > 1
                && nested_multicol_target(child).is_some() && child.style.box_.float == Float::None);
        }
    }

    // Filler heights: a sized wrapper's height less what its segments
    // before each spanner consumed, less its last segment's content.
    // The wrapper's margins in each head and filler, outside its fragments.
    let mut filler_margins = vec![(0.0f32, 0.0f32); child_heights.len()];
    for k in 0..child_heights.len() {
        let item = &items[item_child[k]];
        if !is_wrapper_filler(item) { continue; }
        let wrapper_path = &item[..item.len() - 1];
        let wrapper = child_at(child_at(node, &path), wrapper_path);
        let (padding_top, padding_bottom) = spanner_wrapper_padding(wrapper).unwrap_or_default();
        let (margin_top, margin_bottom) = {
            let (top, bottom) = spanner_wrapper_margins(wrapper, font_px, root_font_px).unwrap_or_default();
            // CSS 2.1 §8.3.1: with no padding between them, the margin
            // collapses with that of a spanner that is the wrapper's first
            // (last) in-flow child, which keeps its own share.
            let wrapper_font = wrapper.style.font_size_px(font_px, root_font_px);
            let spanner_margin = |child: Option<&WebCore>, top: bool| child.filter(|c| is_column_spanner(c))
                .map_or(0.0, |c| {
                    let font = c.style.font_size_px(wrapper_font, root_font_px);
                    let length = if top { &c.style.spacing.margin_top } else { &c.style.spacing.margin_bottom };
                    length.resolve(font, content_w, root_font_px).max(0.0)
                });
            let in_flow: Vec<&WebCore> = wrapper.effective_children().iter().filter(|c| in_column_flow(c)).collect();
            (if padding_top == 0.0 { (top - spanner_margin(in_flow.first().copied(), true)).max(0.0) } else { top },
             if padding_bottom == 0.0 { (bottom - spanner_margin(in_flow.last().copied(), false)).max(0.0) } else { bottom })
        };
        filler_margins[k] = if item.last() == Some(&WRAPPER_HEAD) { (margin_top, 0.0) } else { (0.0, margin_bottom) };
        let (padding_top, padding_bottom) = (padding_top + margin_top, padding_bottom + margin_bottom);
        let sized = spanner_wrapper_height(wrapper);
        let total = sized.unwrap_or(0.0);
        let (mut consumed, mut segment) = (0.0f32, 0.0f32);
        // The first item of the segment after the last spanner.
        let mut segment_start: Option<usize> = None;
        for j in 0..k {
            let other = &items[item_child[j]];
            if other.len() <= wrapper_path.len() || &other[..wrapper_path.len()] != wrapper_path
                || is_wrapper_filler(other) { continue; }
            if child_heights[j].1 {
                consumed += segment.min((total - consumed).max(0.0));
                segment = 0.0;
                segment_start = None;
            } else {
                segment += flow_edges[j].flow.max(0.0);
                segment_start.get_or_insert(j);
            }
        }
        // Children after the last spanner that overflow the wrapper's
        // remaining height run on past it as a parallel flow: the wrapper's
        // own space takes their place in the flow (Chrome 154 puts a 10px
        // wrapper's sibling 10px after the spanner, not after the 300px of
        // overflow; WPT `parallel-flow-after-spanner-002`).
        let own = (total - consumed).max(0.0);
        let parallel = item.last() == Some(&WRAPPER_FILLER) && sized.is_some()
            && segment > own + 0.5 && segment_start.is_some();
        let h = if item.last() == Some(&WRAPPER_HEAD) { padding_top }
            else if parallel { own + padding_bottom }
            else { sized.map_or(0.0, |_| (total - consumed - segment).max(0.0)) + padding_bottom };
        child_heights[k].0 = h;
        flow_edges[k] = ColumnFlowEdges { flow: h, unforced_start: h, forced_start: h, ..Default::default() };
        splits[k] = (h > 0.0 || parallel).then(|| SplitFlow {
            parallel_from: parallel.then_some(segment_start).flatten(),
            ..filler_split(h, content_x, col_w, font_px) });
    }

    // css-box-4 §3.3: `margin-trim: block` discards the margins adjoining
    // the container's block-start and block-end edges for balancing too, not
    // only at placement (`trimmed_adjoining_block_placement`), so the first
    // item starts with its margin truncated and the last adds no trailing one.
    let (trim_flow_start, trim_flow_end) = margin_trim_sides(&node.style.margin_trim);
    let plain_item = |k: usize| !child_heights[k].1 && floats[k].is_none()
        && !is_wrapper_filler(&items[item_child[k]]);
    let last_item = child_heights.len().checked_sub(1);
    let trim_first = trim_flow_start && last_item.is_some() && plain_item(0);
    let trim_last = trim_flow_end && last_item.is_some_and(|k| plain_item(k));
    if trim_first {
        let edge = &mut flow_edges[0];
        (edge.flow, edge.follow_top) = (edge.unforced_start, edge.unforced_top);
        child_heights[0].0 = edge.flow;
    }
    if trim_last && let Some(k) = last_item {
        let edge = &mut flow_edges[k];
        let trailing = edge.trailing;
        edge.flow -= trailing;
        edge.unforced_start -= trailing;
        edge.forced_start -= trailing;
        edge.trailing = 0.0;
        child_heights[k].0 = edge.flow;
    }

    // A nested container tells the outer flow whether its first row holds
    // its first piece of content.
    if let Some(rows) = nested_rows {
        let need = match (child_heights.first(), splits.first().and_then(Option::as_ref)) {
            (None, _) => 0.0,
            (Some(_), Some(split)) => {
                let first = &split.pieces[0];
                let end = split.pieces.iter().skip(1).position(|piece| piece.breakable)
                    .map_or(split.pieces.len() - 1, |k| k);
                if first.kind == PieceKind::Continuous && !first.avoid_inside { 0.0 }
                else { split.pieces[end].bottom - first.start_top }
            }
            (Some(item), None) => item.0 - flow_edges[0].trailing,
        };
        // The same once avoided breaks may be taken: only a monolithic
        // first piece must fit.
        let relaxed_need = match (child_heights.first(), splits.first().and_then(Option::as_ref)) {
            (None, _) => 0.0,
            (Some(_), Some(split)) => {
                let first = &split.pieces[0];
                let end = split.pieces.iter().skip(1).position(|piece| piece.breakable || piece.avoided)
                    .map_or(split.pieces.len() - 1, |k| k);
                if first.kind == PieceKind::Continuous { 0.0 }
                else { split.pieces[end].bottom - first.start_top }
            }
            (Some(_), None) => need,
        };
        engine.nested_column_rows.set(Some(NestedColumnRows {
            first_row_fits: need <= rows.first_h + 0.01,
            first_row_fits_relaxed: relaxed_need <= rows.first_h + 0.01, ..rows }));
    }

    // 5. Distribute children into columns
    // A spanner ends a separately balanced column row, even with column-fill:
    // auto. Search measured atomic items, not repeated layout passes.
    let node_fill_balances = node.style.layout.column_fill != ColumnFill::Auto;
    let node_column_height_auto = node.style.layout.column_height.is_auto();
    let cap_after_spanner = |offset: f32, budget: f32| {
        height_limit.filter(|limit| !wrap && limit.is_finite() && offset > 0.0 && node_column_height_auto)
            .map_or(budget, |limit| budget.min((limit - offset).max(MIN_SPLIT_COLUMN_HEIGHT)))
    };
    let mut row_budgets = vec![f32::MAX; child_heights.len()];
    // Column height of each segment (a row between spanners), in order, for
    // fragmenting out-of-flow boxes; `f32::MAX` when unbounded.
    let mut segment_budgets: Vec<f32> = Vec::new();
    // Per balanced segment whose height was raised for out-of-flow boxes
    // past its flow: that height, else 0.
    let mut oof_budgets: Vec<f32> = Vec::new();
    // Items the balanced trial moved to the next column in place of an
    // avoided break (`column_flow_trial`); the final placement follows it.
    let mut fallback_breaks: Vec<usize> = Vec::new();
    // Per column-flow item: how far below its border top the out-of-flow
    // boxes it contains (with their containing block) reach. They take
    // column space, so balancing makes room for any that run past the flow
    // (Chrome 154; WPT css-multicol `column-balancing-with-span-and-oof-001`,
    // `-002`; `fragment_column_oofs` places them).
    let oof_reach: Vec<f32> = if nested_rows.is_some() { vec![0.0; child_heights.len()] } else {
        let target = child_at(node, &path);
        (0..child_heights.len()).map(|k| {
            let Some(item) = item_child.get(k).map(|&index| &items[index]) else { return 0.0; };
            if is_wrapper_filler(item) || child_heights[k].1 { return 0.0; }
            let child = child_at(target, item);
            if child.layout.multicol.is_some() || child.is_text_node()
                || matches!(child.style.box_.position, Position::Absolute | Position::Fixed) { return 0.0; }
            let mut oofs = Vec::new();
            collect_column_oofs(child, &mut item.clone(), None, None, &mut oofs, 0, false);
            oofs.iter().filter(|oof| !oof.static_only)
                .map(|oof| child_at(target, &oof.path).layout.border_rect.bottom() - child.layout.border_rect.y)
                .fold(0.0f32, f32::max)
        }).collect()
    };
    // Per column-flow item: how far below its border top the floats inside
    // it reach (floats of the multicol's formatting context that a block
    // inside the item does not contain), and whether one that reaches
    // furthest is monolithic. A float adds nothing to the flow, so balancing
    // makes room for one that runs past it (Chrome 157: a 100px float margin
    // box inside an otherwise empty inline makes 100px columns; WPT
    // css-multicol `multicol-fill-balance-035`).
    let float_reach: Vec<(f32, bool)> = if nested_rows.is_some() { vec![(0.0, false); child_heights.len()] } else {
        let target = child_at(node, &path);
        (0..child_heights.len()).map(|k| {
            let Some(item) = item_child.get(k).map(|&index| &items[index]) else { return (0.0, false); };
            if is_wrapper_filler(item) || child_heights[k].1 { return (0.0, false); }
            let child = child_at(target, item);
            if child.is_text_node() || child.style.box_.float != Float::None || node_establishes_bfc(child)
                || matches!(child.style.box_.position, Position::Absolute | Position::Fixed) { return (0.0, false); }
            inner_float_bottom(child, kind, Clear::Both).map_or((0.0, false),
                |(bottom, monolithic)| (bottom - child.layout.border_rect.y, monolithic))
        }).collect()
    };
    let mut start = 0;
    while start < child_heights.len() {
        let end = (start..child_heights.len())
            .find(|&i| child_heights[i].1)
            .unwrap_or(child_heights.len());
        let balanced = node.style.layout.column_fill != ColumnFill::Auto || end < child_heights.len();
        // Out-of-flow boxes break anywhere past the flow; a monolithic float
        // that reaches furthest does not.
        // Only items that hold such boxes reach: a flow whose negative
        // margins pull its end above its start has no extra of its own
        // (WPT css-multicol `multicol-fill-balance-038`, `-039`).
        let reach_extra = |reach_of: &dyn Fn(usize) -> f32| {
            let (mut offset, mut reach) = (0.0f32, f32::NEG_INFINITY);
            for k in start..end {
                let own = reach_of(k);
                if own > 0.0 { reach = reach.max(offset + own); }
                offset += child_heights[k].0;
            }
            (reach - offset).max(0.0)
        };
        let oof_extra = reach_extra(&|k| oof_reach.get(k).copied().unwrap_or(0.0));
        let mut float_extra = reach_extra(&|k| float_reach.get(k).map_or(0.0, |reach| reach.0));
        let float_monolithic = float_extra > 0.5 && (start..end).any(|k| float_reach[k].1);
        // A terminal block that clears an earlier escaping float needs its
        // own block extent after that float, rather than beside it. Keep the
        // balanced run long enough for the clearance that final placement
        // will resolve against the actual column fragments.
        if balanced && kind == FragmentKind::Column && !wrap && n_cols > 1
            && float_extra > 0.5 && !float_monolithic && end > start
            && child_heights[start..end].iter().all(|&(_, _, before, after)| !before && !after)
            && splits[end - 1].is_none() && floats[end - 1].is_none()
            && !is_wrapper_filler(&items[item_child[end - 1]])
        {
            let target = child_at(node, &path);
            let tail = child_at(target, &items[item_child[end - 1]]);
            let clear = tail.style.box_.clear;
            if matches!(clear, Clear::Left | Clear::Right | Clear::Both)
                && tail.style.box_.position == Position::Static && tail.style.is_block_level()
                && tail.layout.escaping_float_count == 0
            {
                let mut limit = 0.0f32;
                let mut offset = 0.0f32;
                for k in start..end - 1 {
                    if float_reach[k].0 > 0.0 {
                        let item = child_at(target, &items[item_child[k]]);
                        if let Some((bottom, false)) = inner_float_bottom(item, kind, clear) {
                            limit = limit.max(offset + flow_edges[k].follow_top + bottom - item.layout.border_rect.y);
                        }
                    }
                    offset += child_heights[k].0;
                }
                if limit > offset + flow_edges[end - 1].follow_top {
                    let height = in_flow_overflow_bottom(tail) - tail.layout.border_rect.y;
                    let terminal_extent = height.max(child_heights[end - 1].0 - flow_edges[end - 1].follow_top);
                    float_extra = float_extra.max(limit + terminal_extent - offset - child_heights[end - 1].0);
                }
            }
        }
        let mut budget = if balanced && (oof_extra > 0.5 || float_extra > 0.5) {
            let mut heights = child_heights[start..end].to_vec();
            let mut edges = flow_edges[start..end].to_vec();
            let mut extended = segment_splits(&splits, start, end).into_owned();
            let mut float_slots = floats[start..end].to_vec();
            // One run past the flow: the larger extra holds the other.
            let (extra, breaks) = if float_extra > oof_extra { (float_extra, !float_monolithic) }
                else { (oof_extra, true) };
            heights.push((extra, false, false, false));
            edges.push(ColumnFlowEdges { flow: extra, unforced_start: extra, forced_start: extra,
                ..Default::default() });
            extended.push(breaks.then(|| filler_split(extra, content_x, col_w, font_px)));
            float_slots.push(None);
            balanced_flow_height(&heights, &edges, &extended, &float_slots, n_cols as usize)
                .min(height_limit.unwrap_or(f32::MAX))
        } else if balanced {
            balanced_flow_height(&child_heights[start..end], &flow_edges[start..end],
                &segment_splits(&splits, start, end), &floats[start..end], n_cols as usize)
                .min(height_limit.unwrap_or(f32::MAX))
        } else {
            height_limit.unwrap_or(f32::MAX)
        };
        #[cfg(test)]
        if trace_clear_balance {
            eprintln!("clear-balance range={start}..{end} budget={budget} extra={float_extra} row_items={:?} nested_reach={:?}",
                &child_heights[start..end], &float_reach[start..end]);
        }
        // A balanced segment holding a nested multicol: the smallest column
        // height at which its rows, cut at that height, fit the columns
        // (WPT css-multicol `multicol-breaking-005`).
        // Only a nested container taller than an even share of the flow can
        // hold the balanced height up; others stay whole (WPT
        // `multicol-inherit-002`, `multicol-nested-005`).
        let even_share = child_heights[start..end].iter().map(|item| item.0).sum::<f32>() / n_cols as f32;
        if balanced && !wrap && budget.is_finite() && budget > 0.0
            && (start..end).any(|k| nested_candidate[k] && child_heights[k].0 > even_share + 0.5)
        {
            let limit = height_limit.unwrap_or(f32::MAX);
            // Unfragmented, the flow fits one column of its whole height.
            let total: f32 = child_heights[start..end].iter().map(|item| item.0).sum();
            let target = child_at_mut(node, &path);
            let mut fits = |height: f32| -> bool {
                let mut offset = 0.0f32;
                for k in start..end {
                    if nested_candidate[k] {
                        let child = child_at_mut(&mut *target, &items[item_child[k]]);
                        let before = child.layout.border_rect.h;
                        child.layout.layout_dirty = true;
                        let (item_x, item_w) = inset(item_child[k], content_x);
                        engine.layout_box(child, &child_constraints(item_w, item_x, content_y));
                        let border_top = child.layout.border_rect.y;
                        let cut = fragment_nested_multicol(engine, child,
                            &child_constraints(item_w, item_x, content_y), border_top,
                            content_y - offset.rem_euclid(height), height, nested_advance,
                            flow_edges[k].avoid_before, OuterGrid::LINE) != NestedCut::Whole;
                        splits[k] = cut.then(|| nested_multicol_split(child, content_x, col_w, font_px));
                        nested[k] = cut;
                        let delta = child.layout.border_rect.h - before;
                        child_heights[k].0 += delta;
                        let edges = &mut flow_edges[k];
                        edges.flow += delta;
                        edges.unforced_start += delta;
                        edges.forced_start += delta;
                    }
                    offset += child_heights[k].0;
                }
                simulate_column_flow(&child_heights[start..end], &flow_edges[start..end],
                    &segment_splits(&splits, start, end), &floats[start..end], &|_| height, n_cols as usize, true).is_some()
            };
            // Cut rows can make a shorter height fit than the unfragmented
            // flow suggests (WPT `multicol-fill-balance-026`), or need a
            // taller one: search the whole range below a fitting height.
            let mut upper = budget;
            if !fits(upper) { upper = limit.min((total * 2.0).max(budget)); }
            if fits(upper) {
                let mut lower = 0.0f32;
                for _ in 0..24 {
                    if upper - lower <= 0.01 { break; }
                    let middle = (lower + upper) / 2.0;
                    if fits(middle) { upper = middle; } else { lower = middle; }
                }
            }
            budget = upper;
            fits(budget);
        }
        row_budgets[start..end].fill(budget);
        segment_budgets.push(budget);
        oof_budgets.push(if balanced && oof_extra > 0.5 && budget.is_finite() { budget } else { 0.0 });
        // `break-*: avoid` moves a break earlier (css-break-3 §4.4) in
        // unbalanced flows too: at the definite column height, with as many
        // (overflow) columns as the flow takes (WPT css-break
        // `break-between-avoid-000`…`-014`).
        if budget.is_finite() && budget > 0.0 {
            let columns = if balanced { n_cols as usize } else { MAX_FLOW_COLUMNS };
            fallback_breaks.extend(column_flow_trial(&child_heights[start..end], Some(&flow_edges[start..end]),
                &segment_splits(&splits, start, end), &floats[start..end], columns, budget)
                .unwrap_or_default().into_iter().map(|k| start + k));
        }
        start = end + 1;
    }

    let mut col_idx = 0usize;
    // Per generated column of the current row: the block-end border edge of
    // its content. Margins adjoining a column break are truncated, so only the
    // final column also counts its trailing margin (`flow_cursor`).
    let mut col_cursor: Vec<f32> = vec![0.0];
    // Flow position in the current column, including the pending bottom
    // margin group that the next sibling collapses with (css2 §8.3.1).
    // css-inline-3 §4: the container's `text-box-trim` trims its first
    // formatted line: the flow starts that much above the first column top.
    let mut flow_cursor = -super::text_box_trim::first_line_start_trim(engine, node);
    let mut previous_margin = CollapsedMarginGroup::default();
    let mut column_empty = true;
    // The current column holds floats of the column flow and nothing in
    // flow yet: an in-flow box at its top has no break before it (F10).
    let mut floats_only = false;
    // css-box-4 §3.3: a multi-column container trims the margins adjoining
    // its own block-start and block-end edges: the first and last spanner's,
    // or those of the first and last boxes of the column flow.
    let (trim_start, trim_end) = margin_trim_sides(&node.style.margin_trim);
    let mut at_block_start = trim_start;
    let mut trailing_spanner_margin = None;
    let mut last_spanner_item: Option<usize> = None;
    // Fragments of sized spanner wrappers' fillers, by wrapper path.
    let mut filler_rects: Vec<(Vec<usize>, Rect)> = Vec::new();
    let mut in_flow_idx = 0usize;
    let mut pending_column_break = false;
    let mut pending_outer_page_break = false;
    let mut pending_page_left = None;
    let mut consumed_row_height = 0.0f32;
    // Rows an outer flow cuts: content that would overflow a short first
    // row, or take an avoided break there, waits for the next taller row,
    // unless it is the container's first content (kept there by an avoided
    // break before the container, `fragment_nested_multicol`) or an avoided
    // break was already taken (css-break-3 §4.4: once the outer
    // fragmentainer violates an avoid rule, an orphans/widows violation
    // costs nothing more; Chrome 157, WPT css-multicol `multicol-nested-015`
    // against `-016`).
    let mut row_relaxed = false;
    let mut last_budget = f32::MAX;
    // Tracks the y-offset added by column-span:all elements
    let mut span_all_y_offset = 0.0f32;
    let rtl = node.style.text.direction == Direction::RTL;
    let mut rows = Vec::new();
    // Per column row (segment): each column's document x, top relative to
    // the content top, box height and content end, and whether a forced
    // break ended it, for the fragments of the wrappers this sees through.
    let mut row_cursors: Vec<Vec<ColumnRecord>> = Vec::new();
    // Columns of the current segment that a forced break ended.
    let mut forced_ends: Vec<bool> = vec![false];
    let n_per_row = n_cols as usize;
    // css-multicol-2 §4.2 rows on a fixed pitch need a definite row height.
    let fixed_rows = wrap && height_limit.is_some_and(f32::is_finite);
    let definite_columns = height_limit.is_some_and(f32::is_finite);
    let segment_slots = |top: f32, start: usize| -> ColumnSlots {
        let budget = row_budgets.get(start).copied().unwrap_or(f32::MAX);
        let mut slots = ColumnSlots::uniform(top, budget);
        slots.progress = definite_columns;
        if !wrap { return slots; }
        slots.n = n_per_row;
        slots.wrap = true;
        slots.row_gap = row_gap;
        let Some(height) = height_limit.filter(|_| fixed_rows) else { return slots; };
        slots.fixed = true;
        (slots.row_h, slots.last_h) = (height, height);
        match (nested_rows, own_rows) {
            (_, Some(rows)) => slots.outer = Some((rows.first_h, rows.row_h)),
            (Some(rows), None) => {
                slots.phase = rows.first_h - rows.row_h;
                slots.nested = Some(rows);
                slots.own_h = own_tall_rows;
                slots.own_top = top;
                if let Some(last) = nested_last_row { slots.last_row = last.saturating_sub(rows.row_at(top)); }
            }
            // The page flow's pages of their own heights (`paged::PageAreas`).
            (None, None) if kind == FragmentKind::Page => slots.pages = engine.page_areas.borrow().clone(),
            (None, None) => {}
        }
        (slots.top, slots.first_h, slots.next_top) = slots.at(top);
        let end = (start..child_heights.len()).find(|&i| child_heights[i].1).unwrap_or(child_heights.len());
        if start < end && (node_fill_balances || end < child_heights.len()) {
            balance_last_row(&mut slots, &child_heights[start..end], &flow_edges[start..end],
                &segment_splits(&splits, start, end), &floats[start..end]);
        }
        slots
    };
    let mut slots = segment_slots(0.0, 0);
    // Where the last spanner ended, relative to the content top.
    let mut last_span_end: Option<f32> = None;
    let column_records = |slots: &ColumnSlots, cursors: &[f32], forced: &[bool], height: f32|
        -> Vec<ColumnRecord> {
        cursors.iter().enumerate().map(|(k, &end)| {
            let column = slots.index(k);
            let advance = column as f32 * (col_w + gap);
            let x = if rtl { content_x + content_w - col_w - advance } else { content_x + advance };
            let (dx, dy) = nest_shift(slots.top(k));
            ColumnRecord { x: x + dx, top: slots.top(k) + dy, height: if slots.wrap { slots.height(k) } else { height },
                end, forced: forced.get(k).copied().unwrap_or(false) }
        }).collect()
    };
    // Border top of the first box placed in the first column, which
    // starts the first wrapper fragment (its margins collapse through them).
    let mut first_top: Option<f32> = None;
    let mut occupied: Vec<std::ops::Range<usize>> = Vec::new();
    // Per column of the current row: the floats placed in it, which later
    // boxes in that column flow around (css-multicol-1 §3: each column box
    // is a fragment of the container's block formatting context).
    let mut col_fcs: Vec<FloatContext> = Vec::new();
    let publish_row = |rows: &mut Vec<MulticolRow>, occupied: &mut Vec<std::ops::Range<usize>>,
        offset: f32, height: f32, count: usize| {
        rows.push(MulticolRow {
            first_column: Rect::new(if rtl { content_w - col_w } else { 0.0 }, offset, col_w, height),
            column_advance: [if rtl { -(col_w + gap) } else { col_w + gap }, 0.0],
            column_axis: 0,
            column_count: count.max(n_cols as usize),
            row_gap_before: false,
            positioned_rule_height: 0.0,
            occupied_columns: std::mem::take(occupied).into_boxed_slice(),
            line_ranges: None,
        });
    };

    // css-overflow-4 §5.4.1: a multicol container with `continue: discard`
    // (a line-clamp container) discards its overflow columns: the box that
    // would start one, and everything after it, spanners included, is
    // hidden (WPT `discard-multicol-003`).
    let discard = !wrap && nested_rows.is_none() && node.style.is_line_clamp_container();
    let mut discarding = false;
    // Flow states before the items a parallel flow resumes at
    // (`SplitFlow::parallel_from`): column, flow cursor, margin, block
    // start, empty column, pending break.
    let mut parallel_states: Vec<(usize, (usize, f32, CollapsedMarginGroup, bool, bool, bool, Option<bool>))> = Vec::new();
    // Out-of-flow boxes whose containing block lies in the column flow are
    // laid out in its unfragmented coordinates; record where, before the
    // placement below moves their containing blocks (`fragment_column_oofs`).
    let column_oofs = {
        let target = child_at(node, &path);
        let mut oofs = relative_spanner_oofs;
        for item in &items {
            if is_wrapper_filler(item) { continue; }
            let child = child_at(target, item);
            if matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
                || matches!(child.used_display(), Display::None) || is_column_spanner(child)
                || child.layout.multicol.is_some() || child.is_text_node()
            { continue; }
            // A normalized run is a flow item below its inline containing
            // block. Keep that ancestor's exact path in the outer collection
            // so the run does not claim the same absolute box a second time.
            let parent_path = &item[..item.len() - 1];
            let parent = child_at(target, parent_path);
            let inline_cb = (relative_spanners && relative_inline_spanner_wrapper(parent)
                && spanner_wrappers.iter().any(|wrapper| wrapper.as_slice() == parent_path))
                .then(|| (parent_path.to_vec(), parent.layout.border_rect));
            let first = oofs.len();
            collect_column_oofs(child, &mut item.clone(), inline_cb.as_ref(), None, &mut oofs, 0,
                kind == FragmentKind::Column && !node_fill_balances);
            if let Some((owner, _)) = inline_cb {
                for oof in &mut oofs[first..] {
                    oof.spanner_inline_cb = !oof.static_only && oof.cb == owner;
                }
            }
        }
        oofs
    };
    let target = child_at_mut(node, &path);
    let target_rtl = containing_block_rtl(target);
    for i in 0..items.len() {
        // The item being placed.
        macro_rules! item { () => { (*child_at_mut(&mut *target, &items[i])) } }
        let filler = is_wrapper_filler(&items[i]);
        if !filler && multicol_collapsed_whitespace(&item!()) {
            continue;
        }
        if !filler && !matches!(item!().style.box_.position, Position::Absolute | Position::Fixed) {
            item!().layout.clamp_hidden = discarding;
        }
        if discarding {
            // Keep `in_flow_idx` parallel to the first pass's items.
            if filler { in_flow_idx += 1; continue; }
            if matches!(item!().used_display(), Display::None) {
                clear_layout_subtree(&mut item!());
                continue;
            }
            if matches!(item!().style.box_.position, Position::Absolute | Position::Fixed) { continue; }
            in_flow_idx += 1;
            continue;
        }
        if !filler && matches!(item!().used_display(), Display::None) {
            clear_layout_subtree(&mut item!());
            continue;
        }
        if !filler && matches!(
            item!().style.box_.position,
            Position::Absolute | Position::Fixed
        ) {
            // The static position is where the column flow is at this
            // point: the current column, below what it holds (WPT
            // css-multicol `abspos-after-spanner*`).
            let top = if wrap { slots.top(col_idx) } else { span_all_y_offset };
            let column = slots.index(col_idx);
            let advance = column as f32 * (col_w + gap);
            let (nest_dx, nest_dy) = nest_shift(top);
            let x = nest_dx + if rtl { content_x + content_w - advance } else { content_x + advance };
            let layout = &mut item!().layout;
            layout.abs_static_x = Some(x);
            layout.abs_static_x_is_right_edge = rtl;
            layout.abs_static_y = Some(content_y + top + nest_dy + if column_empty { 0.0 } else { flow_cursor });
            continue;
        }

        // css-multicol-1 §7.1/§8.2: column boxes after a spanner only get
        // what is left of a container height (WPT
        // `multicol-span-all-children-height-*`: overflow columns at that
        // height, 1px tall once nothing is left, css-break-3 §4.4).
        let target_col_h = cap_after_spanner(span_all_y_offset, row_budgets[in_flow_idx]);
        let row_budget = std::mem::replace(&mut last_budget, target_col_h);
        in_flow_idx += 1;
        if !wrap {
            slots = ColumnSlots::uniform(span_all_y_offset, target_col_h);
            slots.progress = definite_columns;
        }
        if splits.iter().flatten().any(|split| split.parallel_from == Some(in_flow_idx - 1)) {
            parallel_states.push((in_flow_idx - 1, (col_idx, flow_cursor, previous_margin, at_block_start,
                column_empty, pending_column_break, pending_page_left)));
        }

        // The empty space a sized spanner wrapper has left after its last
        // spanner (`spanner_wrapper_height`): it breaks anywhere, and the
        // wrapper's last fragments cover it (`place_spanner_wrapper`).
        if filler {
            let h = child_heights[in_flow_idx - 1].0;
            let wrapper = items[i][..items[i].len() - 1].to_vec();
            previous_margin = CollapsedMarginGroup::default();
            // The wrapper's own space after its last spanner resumes the
            // flow where its overflowing children started (parallel flow).
            if let Some(state) = splits[in_flow_idx - 1].as_ref().and_then(|split| split.parallel_from)
                .and_then(|from| parallel_states.iter().find(|(at, _)| *at == from)).map(|(_, state)| *state)
            {
                (col_idx, flow_cursor, previous_margin, at_block_start, column_empty,
                    pending_column_break, pending_page_left) = state;
                floats_only = false;
            }
            if h <= 0.0 { continue; }
            let split = splits[in_flow_idx - 1].clone().unwrap_or_else(|| filler_split(h, content_x, col_w, font_px));
            let edge = ColumnFlowEdges { follow_top: flow_cursor,
                first_page_left: (kind == FragmentKind::Page).then(|| engine.page_side_at(col_idx)).flatten(),
                requested_page_left: pending_page_left, ..Default::default() };
            let forced = pending_column_break && !(column_empty && col_idx == 0);
            let placed = place_split_flow_caps(&split, &edge, forced, !column_empty, 0.0,
                &|c| slots.cap(col_idx + c));
            let base = col_idx;
            if !placed.blank_columns.is_empty() {
                engine.record_blank_pages(placed.blank_columns.iter().map(|column| base + column));
            }
            let last = base + placed.end_column;
            while col_cursor.len() <= last { col_cursor.push(0.0); }
            while forced_ends.len() <= last { forced_ends.push(false); }
            if forced && placed.start_column > 0 && !column_empty { forced_ends[base] = true; }
            if last > base { consumed_row_height = consumed_row_height.max(slots.cap(base)); }
            slots.open_rows(last, &col_cursor);
            let pieces = placed.box_fragments_caps(&split, 0, &|c| slots.cap(base + c));
            // The wrapper's margins are flow space outside its fragments.
            let mut trimmed = pieces.clone();
            let (mut lead, mut trail) = filler_margins[in_flow_idx - 1];
            for piece in trimmed.iter_mut() {
                let cut = lead.min(piece.2 - piece.1).max(0.0);
                piece.1 += cut;
                lead -= cut;
            }
            for piece in trimmed.iter_mut().rev() {
                let cut = trail.min(piece.2 - piece.1).max(0.0);
                piece.2 -= cut;
                trail -= cut;
            }
            for ((column, _, bottom), (_, top, end)) in pieces.into_iter().zip(trimmed) {
                let column = base + column;
                col_cursor[column] = col_cursor[column].max(bottom);
                match occupied.last_mut() {
                    Some(range) if range.end == column => range.end += 1,
                    Some(range) if range.contains(&column) => {},
                    _ => occupied.push(column..column + 1),
                }
                let index = slots.index(column);
                let advance = index as f32 * (col_w + gap);
                let (nest_dx, nest_dy) = nest_shift(slots.top(column));
                let x = nest_dx + if rtl { content_x + content_w - col_w - advance } else { content_x + advance };
                filler_rects.push((wrapper.clone(), Rect::new(x, content_y + slots.top(column) + nest_dy + top,
                    col_w, (end - top).max(0.0))));
            }
            col_idx = last;
            flow_cursor = placed.end;
            column_empty = false;
            floats_only = false;
            at_block_start = false;
            pending_column_break = false;
            pending_outer_page_break = false;
            pending_page_left = None;
            continue;
        }

        // column-span: all — lay out across full width, then resume all columns below it
        if is_column_spanner(&item!()) {
            // The row's trailing margin truncates at its balanced height, as
            // at the container's end (Chrome 154: a 3-line paragraph split
            // 1/2 over 20px lines before a spanner leaves a 40px row, not 50).
            let row_budget = if wrap { slots.cap(col_idx) } else { row_budget };
            col_cursor[col_idx] = col_cursor[col_idx]
                .max(flow_cursor.min(row_budget.max(col_cursor[col_idx])));
            let max_col_y = col_cursor.iter().cloned().fold(0.0f32, f32::max)
                .max(consumed_row_height);
            // With wrapping rows the spanner follows the last row's content
            // (a balanced row ends where its tallest column does).
            let segment_used = !column_empty || col_idx > 0;
            let max_col_y = if wrap {
                let first = slots.row(furthest_column(&col_cursor, col_idx)) * slots.n;
                let end = if segment_used {
                    slots.top(first) + col_cursor[first..].iter().copied().fold(0.0f32, f32::max)
                } else { last_span_end.unwrap_or(span_all_y_offset) };
                end - span_all_y_offset
            } else { max_col_y };
            if wrap {
                if segment_used {
                    row_cursors.push(column_records(&slots, &col_cursor, &forced_ends, 0.0));
                    publish_wrap_rows(&mut rows, &mut occupied, &slots, &col_cursor, &nest_shift,
                        if rtl { content_w - col_w } else { 0.0 }, col_w, gap, rtl);
                }
            } else {
                row_cursors.push(column_records(&slots, &col_cursor, &forced_ends, max_col_y));
                publish_row(&mut rows, &mut occupied, span_all_y_offset, max_col_y, col_cursor.len());
            }
            let span_y = content_y + span_all_y_offset + max_col_y;
            // Re-layout at full content_w to get correct height (first pass used col_w)
            let mut actual_span_h = engine.layout_box(
                &mut item!(),
                &child_constraints(content_w, content_x, span_y).with_independent_formatting_context(),
            );
            // A negative margin pulls the spanner over the row before it
            // (or the flow after it up): the flow resumes at its margin-box
            // end (Chrome 154: a spanner with `margin-top: -100px` under a
            // 100px row starts the next row 50px down; WPT
            // `multicol-span-all-children-height-009`, `-010`).
            {
                let layout = &item!().layout;
                let (top, bottom) = (layout.resolved_margin_top, layout.resolved_margin_bottom);
                if top < 0.0 || bottom < 0.0 { actual_span_h = layout.border_rect.h + top + bottom; }
            }
            if at_block_start && max_col_y == 0.0 && span_all_y_offset == 0.0 {
                let trimmed = item!().layout.resolved_margin_top;
                shift_rects(&mut item!(), 0.0, -trimmed);
                actual_span_h -= trimmed;
            } else if let Some(previous) = trailing_spanner_margin.filter(|_| max_col_y == 0.0
                // Only sibling spanners: a wrapper boundary between them
                // keeps both margins (Chrome 154 puts a spanner inside a
                // wrapper 40px below a spanner with 20px margins; WPT
                // `multicol-span-all-margin-nested-001`).
                && last_spanner_item.is_some_and(|j: usize| {
                    let (a, b) = (&items[j], &items[i]);
                    a[..a.len() - 1] == b[..b.len() - 1]
                }))
            {
                // Adjacent spanners' margins collapse (CSS 2 §8.3.1; Chrome
                // 154 and WPT `margin-trim/multicol-spanner-004`: three
                // spanners with 20px margins sit 40px apart, not 60px).
                let top = item!().layout.resolved_margin_top;
                let collapsed = CollapsedMarginGroup::from_margin(previous)
                    .adjoining(CollapsedMarginGroup::from_margin(top)).value();
                let overlap = previous + top - collapsed;
                if overlap != 0.0 {
                    shift_rects(&mut item!(), 0.0, -overlap);
                    actual_span_h -= overlap;
                }
            }
            at_block_start = false;
            trailing_spanner_margin = Some(item!().layout.resolved_margin_bottom);
            last_spanner_item = Some(i);
            if wrap {
                // css-multicol-2 §4.1: a spanner that does not fit in what
                // is left of the row starts the next one, and may overflow
                // it; the flow resumes after it in the row where it ends.
                let mut after = span_all_y_offset + max_col_y;
                // Rows of the container's own height (`own_rows`) place
                // spanners by the row rules below, uncut.
                let nested_fixed = nested_rows.filter(|_| slots.fixed && own_rows.is_none());
                // In rows an outer column flow cuts, a forced break before
                // a spanner is a break of that outer flow: the spanner
                // starts the next outer column (css-break-3 §3; WPT
                // css-multicol `spanner-fragmentation-010`). One that is the
                // container's first content propagated it to the container.
                if let Some(rows) = nested_fixed && after > 0.01 && engine.forced_break_before(&item!(), kind) {
                    let next = rows.next_row_start(after);
                    if next > after + 0.01 {
                        shift_rects(&mut item!(), 0.0, next - after);
                        after = next;
                    }
                }
                // In rows an outer column flow cuts (`NestedColumnRows`), an
                // empty spanner is a block that breaks anywhere: it
                // continues in the next outer column instead of moving
                // there whole (css-break-3 §4.4; WPT css-multicol
                // `spanner-fragmentation-000`…`-003`).
                let empty_spanner = item!().effective_children().iter().all(|child| !in_column_flow(child));
                // One with content fragments over those rows like any block
                // of the flow, its content overflowing it included, which
                // runs on in later outer columns beside what follows
                // (css-break-3 §4.1; WPT `spanner-fragmentation-004`…`-006`,
                // `-008`). A monolithic one moves whole, as below.
                let fragmented = nested_fixed.filter(|_| !empty_spanner).and_then(|rows| {
                    let split = spanner_split_flow(&item!(), content_x, content_w, font_px, root_font_px, engine)?;
                    Some((rows, split))
                });
                let mut split_end: Option<f32> = None;
                if let Some((rows, split)) = fragmented.as_ref() {
                    let border = item!().layout.border_rect;
                    let start = border.y - content_y;
                    let trailing = after + actual_span_h - (start + border.h);
                    let first_row = rows.row_at(start);
                    let edge = ColumnFlowEdges { follow_top: start - rows.row_start(first_row), ..Default::default() };
                    let placed = place_split_flow_caps(split, &edge, false, edge.follow_top > 0.01, 0.0,
                        &|j| rows.grid_height(first_row + j));
                    // Every row's columns lie in an outer column, at its top.
                    apply_split_placement_in(engine, &mut item!(), split, &placed, &ColumnBoxes {
                        x: &|row| content_x + rows.column_origin(row).0,
                        top: &|row| content_y + rows.column_origin(row).1,
                        height: &|row| rows.grid_height(row),
                        enclosing_oofs: None,
                    }, first_row, content_x, (1, content_w, 0.0, rtl), root_font_px, None);
                    split_end = Some(rows.row_start(first_row + placed.flow_column) + placed.flow_end + trailing);
                }
                let top = if slots.fixed && !(nested_fixed.is_some() && empty_spanner) {
                    slots.spanner_top(after, actual_span_h)
                } else { after };
                if fragmented.is_some() {
                    // Placed above, row by row.
                } else if nested_fixed.is_some() && empty_spanner {
                    let border = item!().layout.border_rect;
                    let (start, end) = (border.y - content_y, border.y - content_y + border.h);
                    let (pitch, mut y) = (slots.pitch(), start);
                    let mut pieces: Vec<(f32, f32)> = Vec::new();
                    while y < end - 0.01 && pitch > 0.0 && pieces.len() < 256 {
                        let row_top = slots.grid_row(y);
                        let row_end = row_top + slots.grid_h(row_top);
                        if row_end <= y + 0.01 { y = slots.next_row_top(row_top); continue; }
                        pieces.push((y, end.min(row_end)));
                        y = end.min(row_end);
                    }
                    if pieces.len() > 1 {
                        let fragments: Vec<Rect> = pieces.iter().map(|&(a, b)| {
                            let (dx, dy) = nest_shift(a);
                            Rect::new(border.x + dx, content_y + a + dy, border.w, b - a)
                        }).collect();
                        let first = fragments[0];
                        shift_rects(&mut item!(), first.x - border.x, first.y - border.y);
                        let layout = &mut item!().layout;
                        let cut = border.h - first.h;
                        layout.border_rect.h = first.h;
                        layout.padding_rect.h = (layout.padding_rect.h - cut).max(0.0);
                        layout.content_rect.h = (layout.content_rect.h - cut).max(0.0);
                        layout.margin_rect.h = (layout.margin_rect.h - cut).max(0.0);
                        layout.box_fragments = fragments;
                    } else {
                        item!().layout.box_fragments.clear();
                        let (nest_dx, nest_dy) = nest_shift(start);
                        if nest_dx != 0.0 || nest_dy != 0.0 { shift_rects(&mut item!(), nest_dx, nest_dy); }
                    }
                } else {
                    let (nest_dx, nest_dy) = nest_shift(top);
                    if top != after || nest_dx != 0.0 || nest_dy != 0.0 {
                        shift_rects(&mut item!(), nest_dx, top - after + nest_dy);
                    }
                }
                let end = split_end.unwrap_or(top + actual_span_h);
                // After a forced break the flow resumes at the next outer
                // column (WPT `spanner-fragmentation-012`); one after the
                // container's last content propagated to it.
                let end = match nested_fixed {
                    Some(rows) if item!().style.break_after.forces(kind) => rows.next_row_start(end),
                    _ => end,
                };
                last_span_end = Some(end);
                slots = segment_slots(end, in_flow_idx);
                span_all_y_offset = slots.top;
            } else {
                span_all_y_offset += max_col_y + actual_span_h;
            }
            forced_ends.clear();
            forced_ends.push(false);
            col_fcs.clear();
            col_cursor.clear();
            col_cursor.push(0.0);
            col_idx = 0;
            pending_column_break = false;
            pending_outer_page_break = false;
            pending_page_left = None;
            consumed_row_height = 0.0;
            flow_cursor = 0.0;
            previous_margin = CollapsedMarginGroup::default();
            column_empty = true;
            floats_only = false;
            continue;
        }

        let slots_view = nested_rows.map(|_| slots.clone());
        let column_x = |k: usize| {
            let column = match &slots_view { Some(view) => view.index(k), None if wrap => k % n_per_row, None => k };
            let advance = column as f32 * (col_w + gap);
            let nest_dx = slots_view.as_ref().map_or(0.0, |view| nest_shift(view.top(k)).0);
            nest_dx + if rtl { content_x + content_w - col_w - advance } else { content_x + advance }
        };
        let visual_top = |k: usize| content_y + slots.top(k) + nest_shift(slots.top(k)).1;
        let row_top = visual_top(col_idx);
        if let Some(float_h) = floats[in_flow_idx - 1] {
            let split = splits[in_flow_idx - 1].as_ref();
            let used = place_column_float(engine, &mut item!(), split, float_h, ColumnFloatSlot {
                column: col_idx, cursor: flow_cursor, empty: column_empty, height: slots.cap(col_idx),
                pass_x: content_x, col_w, count: n_cols, gap, rtl, font_px, root_font_px,
            }, &column_x, &visual_top, &mut col_fcs);
            for (column, bottom) in used {
                while col_cursor.len() <= column { col_cursor.push(0.0); }
                while forced_ends.len() <= column { forced_ends.push(false); }
                col_cursor[column] = col_cursor[column].max(bottom);
                if column == col_idx {
                    floats_only |= column_empty;
                    column_empty = false;
                }
                if column > col_idx { consumed_row_height = consumed_row_height.max(slots.cap(col_idx)); }
                match occupied.last_mut() {
                    Some(range) if range.end == column => range.end += 1,
                    Some(range) if range.contains(&column) => {},
                    _ => occupied.push(column..column + 1),
                }
            }
            continue;
        }
        // css-break-3 §3: a forced break moves to the next column whether or
        // not the current one is full. `avoid` is honoured through the
        // trial's `fallback_breaks` (balanced, or at the definite height).
        // A forced break before anything of the segment's first column has
        // nowhere to break from (css-break-3 §3.1: it propagates to the
        // fragmentation context's start; Chrome 154 leaves no empty column).
        let nested_page_break = columns_across_pages && slots.wrap && !column_empty
            && (pending_outer_page_break || has_page_column_break(&item!(), true));
        let forced = (column_item_forces(engine, &item!(), kind, true) || pending_column_break
            || nested_page_break) && !(column_empty && col_idx == 0);
        // A page break inside columns skips the remaining columns of this
        // page's row. A column break still advances a single slot.
        let forced_column_advance = if nested_page_break {
            slots.n.saturating_sub(slots.index(col_idx)).max(1)
        } else { 1 };
        // The first pass left the child laid out at column width, so its
        // collapsed margin groups are known before choosing a column.
        let mut placement = trimmed_adjoining_block_placement(&item!(), flow_cursor,
            previous_margin, false, at_block_start && col_idx == 0 && span_all_y_offset == 0.0);
        let first_cap = slots.cap(0);
        if kind == FragmentKind::Page && col_idx == 0 && column_empty && in_flow_idx == 1
            && first_cap >= MIN_SPLIT_COLUMN_HEIGHT && placement.physical_y > first_cap
        {
            // The root's block-start margin spans the first page. Truncate
            // it at the break and start its border box on the next page.
            col_cursor[0] = first_cap;
            consumed_row_height = consumed_row_height.max(first_cap);
            col_idx = 1;
            if col_cursor.len() == 1 { col_cursor.push(0.0); }
            while forced_ends.len() <= col_idx { forced_ends.push(false); }
            slots.open_rows(col_idx, &col_cursor);
            placement = adjoining_block_placement(&item!(), 0.0, CollapsedMarginGroup::default(), true);
        }
        trailing_spanner_margin = None;
        // CSS 2 §9.5.2 clearance in the column flow: a box that clears the
        // float fragments of its column starts below them. Floats that reach
        // the column end push it to the next column, whose fragments it
        // clears too (WPT css-multicol `nested-after-float-clearance`).
        // Floats pushed to later columns while the flow stayed are earlier
        // floats as well: the box clears them in the last column holding
        // one (WPT css-break `float-002`, `float-003`). A box with no block
        // size may sit at the column end below them.
        let clear = item!().style.box_.clear;
        let mut cleared_top = flow_cursor;
        if clear != Clear::None && !forced {
            loop {
                let later = col_fcs.iter().skip(col_idx + 1).any(|fc| fc.clear_y(0.0, clear) > 0.01);
                let below = col_fcs.get(col_idx).map_or(placement.physical_y,
                    |fc| fc.clear_y(placement.physical_y, clear));
                if !later {
                    if below <= placement.physical_y + 0.01 { break; }
                    let flat = item!().layout.margin_rect.h <= 0.01;
                    if below < slots.cap(col_idx) - 0.01 || flat && below <= slots.cap(col_idx) + 0.01 {
                        placement.flow_y += below - placement.physical_y;
                        placement.physical_y = below;
                        cleared_top = below;
                        break;
                    }
                }
                consumed_row_height = consumed_row_height.max(slots.cap(col_idx));
                col_idx += 1;
                if col_idx == col_cursor.len() { col_cursor.push(0.0); }
                while forced_ends.len() <= col_idx { forced_ends.push(false); }
                slots.open_rows(col_idx, &col_cursor);
                (flow_cursor, cleared_top, column_empty, floats_only) = (0.0, 0.0, true, false);
                previous_margin = CollapsedMarginGroup::default();
                placement = adjoining_block_placement(&item!(), 0.0, CollapsedMarginGroup::default(), true);
            }
        }
        // Rebound after the clearance may have opened rows (`open_rows`).
        let visual_top = |k: usize| content_y + slots.top(k) + nest_shift(slots.top(k)).1;
        // Floats alone before an in-flow box at the column top leave no
        // break before it: no class A break follows a float, and with no gap
        // no class C one (css-break-3 §4.1). Monolithic content there
        // overflows instead of moving on (§4.4; WPT css-page
        // `monolithic-overflow-020-print`).
        let flow_empty = column_empty || floats_only && placement.physical_y <= 0.01;
        // Floats already in this column that reach below the cursor.
        let beside_floats = col_fcs.get(col_idx)
            .is_some_and(|fc| fc.floats.iter().any(|float| float.clear > cleared_top));
        #[cfg(test)]
        let trace_float_block = kind == FragmentKind::Column && std::env::var_os("WC_MC_TRACE_FLOAT_BLOCK").is_some();
        #[cfg(test)]
        if trace_float_block {
            let child = &item!();
            eprintln!("float block item={} id={} display={:?} col={col_idx} flow_cursor={flow_cursor} physical={} beside={beside_floats} split={:?} floats={:?}",
                in_flow_idx, child.node_id, child.used_display(), placement.physical_y,
                splits[in_flow_idx - 1].as_ref().map(|split| split.boxes.iter().map(|b| b.kind).collect::<Vec<_>>()),
                col_fcs.iter().map(|fc| fc.floats.iter().map(|f| (f.rect, f.clear)).collect::<Vec<_>>()).collect::<Vec<_>>());
        }

        // A splittable child that straddles the column end is fragmented
        // (css-break-3 §4.4), the same rule balancing assumed.
        // Planned lines ignore float contexts, so a paragraph that starts
        // beside this column's floats is first laid out against them and its
        // lines re-planned from that layout: the lines beside a float narrow
        // and the rest continue in later columns (Chrome 154). Later columns
        // must hold no floats, and it must start in this column.
        let has_lines = |split: &SplitFlow| split.boxes.iter().any(|b| b.kind == BoxKind::Lines);
        // A forced page start can inherit float fragments already placed by
        // earlier items. Measure the flow against the next sheet's bands.
        let forced_page = kind == FragmentKind::Page && forced;
        let requested_page_left = column_item_page_side(engine, &item!(), kind, true).or(pending_page_left);
        let first_page_left = if kind == FragmentKind::Page { engine.page_side_at(col_idx) } else { None };
        let skip_page = forced_page && super::paged::skips_page_side(first_page_left, 1, requested_page_left);
        let float_column = col_idx + usize::from(forced_page) + usize::from(skip_page);
        let refloat_top = if forced_page {
            adjoining_block_placement(&item!(), 0.0, CollapsedMarginGroup::default(), false).physical_y
        } else {
            placement.physical_y
        };
        let line_clearance = (!forced && col_fcs.iter().skip(col_idx + 1).any(|fc| !fc.floats.is_empty()) && {
            let child = &item!();
            starts_with_clearing_break(child) && child.style.box_.height.is_auto()
                && !node_establishes_bfc(child) && may_fragment_with(child, true, kind)
                && super::inline_layout::supports_inline_columns(child,
                    super::inline_layout::has_split_inline_flow(child))
        })
            .then(|| column_line_clearance_context(&col_fcs, col_idx, column_x(col_idx),
                visual_top(col_idx), &|column| slots.cap(column)));
        let refloat_context = line_clearance.as_ref().or_else(|| col_fcs.get(float_column).filter(|fc| {
            let overlaps = if forced_page { fc.floats.iter().any(|float| float.clear > refloat_top) }
                else { beside_floats && !forced };
            overlaps && splits[in_flow_idx - 1].as_ref().is_some_and(|split| {
                has_lines(split) || forced_page && !split.parallel.is_empty()
            }) && !col_fcs.iter().skip(float_column + 1).any(|fc| !fc.floats.is_empty())
        }));
        let mut beside_fc = None;
        let refloated = refloat_context.and_then(|context| {
            let col_x = column_x(float_column);
            let (item_x, item_w) = inset(i, col_x);
            let border_y = visual_top(float_column) + refloat_top;
            let margin_top = item!().layout.resolved_margin_top;
            let mut fc = context.clone();
            let constraints = child_constraints(item_w, item_x, border_y - margin_top);
            item!().layout.layout_dirty = true;
            engine.layout_box_with_fc(&mut item!(), &constraints, Some(&mut fc));
            let split = column_split_flow_in(&item!(), item_x, item_w, font_px, root_font_px, engine);
            beside_fc = col_fcs.get(float_column).cloned();
            if split.is_none() && line_clearance.is_some() {
                // This item could not publish a split plan. Restore its
                // ordinary one-column measurement.
                item!().layout.layout_dirty = true;
                engine.layout_box_with_fc(&mut item!(), &constraints, beside_fc.as_mut());
            }
            split
        });
        // A nested multicol that starts lower in the column than the first
        // pass assumed gets its rows cut again from where it starts.
        // At the first column's top too: its first-pass rows layout is not
        // kept, and one that fits a single row must not be laid out whole
        // again (its columns would lose the outer column's height; WPT
        // `multicol-nested-026`). At a later column's top the rows layout
        // is still made at the first column's x (`content_x`), so the whole
        // box path lays it out again there (WPT
        // `nested-past-fragmentation-line`).
        // A nested multicol the first pass kept whole (balancing did not
        // depend on it) is cut too when it does not fit what is left of a
        // balanced column: its rows fill the column and run on in the next
        // (css-multicol-1 §8; Chrome 157; WPT css-multicol
        // `multicol-nested-margin-004`, `-005`).
        let mut overflows_column = || !wrap && nested_candidate[in_flow_idx - 1] && !column_empty
            && slots.cap(col_idx) < f32::MAX / 2.0
            && placement.physical_y + item!().layout.border_rect.h > slots.cap(col_idx) + 0.01;
        let renest = (nested[in_flow_idx - 1] || overflows_column()) && !forced && refloated.is_none()
            && (!column_empty || col_idx == 0);
        let renested = renest.then(|| {
            let column_h = slots.cap(col_idx);
            let border_y = content_y + slots.top(col_idx) + placement.physical_y;
            let child = &mut item!();
            child.layout.layout_dirty = true;
            engine.layout_box(child, &child_constraints(inset(i, content_x).1, inset(i, content_x).0, border_y));
            let dy = border_y - child.layout.border_rect.y;
            if dy.abs() > 0.01 { shift_rects(child, 0.0, dy); }
            // With rows of this container's own, later rows lie a pitch down
            // and the balanced last row is shorter.
            let mut grid = wrap_grid(slots.index(col_idx), slots.pitch());
            if wrap_cuts && slots.last_from != usize::MAX {
                grid.tail_from = slots.last_from.saturating_sub(col_idx).max(1);
                grid.tail_h = slots.cap(slots.last_from.max(col_idx + 1));
            }
            match fragment_nested_multicol(engine, child, &child_constraints(inset(i, content_x).1, inset(i, content_x).0, border_y),
                border_y, content_y + slots.top(col_idx), column_h, nested_advance,
                flow_edges[in_flow_idx - 1].avoid_before, grid)
            {
                NestedCut::Whole => None,
                cut => Some((nested_multicol_split(child, content_x, col_w, font_px), cut == NestedCut::Pushed)),
            }
        }).flatten();
        // A pushed one starts at the next column, as after a forced break.
        let pushed = renested.as_ref().is_some_and(|(_, pushed)| *pushed);
        let renested = renested.map(|(split, _)| split);
        // A multicol inside this split item that does not fit what is left
        // of the fragmentainer where it starts has its rows cut there too
        // (css-multicol-1 §8; Chrome 157; WPT css-multicol
        // `multicol-height-002-print`; agent-tools/frag11/design.md). Its
        // start is found by placing the item with the multicol as breakable
        // space; the item is laid out again with the rows cut from there,
        // and the multicol is placed as breakable space (its rows already
        // lie at the outer fragmentainers, one uniform shift away).
        let wrapped = (fill_auto && !renest && refloated.is_none() && !forced && !beside_floats
            && nested_rows.is_none() && !nested_candidate[in_flow_idx - 1])
            .then(|| -> Option<SplitFlow> {
                let first = splits[in_flow_idx - 1].as_ref()?;
                let targets = wrapped_multicol_targets(&item!(), first);
                if targets.is_empty() { return None; }
                let mut located = first.clone();
                for &t in &targets { continuous_target(&item!(), &mut located, t); }
                let edge = ColumnFlowEdges {
                    follow_top: placement.physical_y,
                    unforced_top: adjoining_block_placement(&item!(), 0.0,
                        CollapsedMarginGroup::default(), true).physical_y,
                    forced_top: adjoining_block_placement(&item!(), 0.0,
                        CollapsedMarginGroup::default(), false).physical_y,
                    ..Default::default()
                };
                let placed = place_split_flow_floors(&located, &edge, false, !flow_empty, 0.0,
                    &|c| slots.cap(col_idx + c), &|_| 0.0);
                let (t, column, offset) = targets.iter().find_map(|&t| {
                    let k = located.boxes[t].first;
                    let &(from, to) = placed.piece_segments.get(k)?;
                    (from != to).then(|| {
                        let segment = &placed.segments[from];
                        (t, segment.column, located.pieces[k].top + segment.shift)
                    })
                })?;
                let path = located.boxes[t].path.clone();
                let column_h = slots.cap(col_idx + column);
                if !(column_h < f32::MAX / 2.0) { return None; }
                let border_y = content_y + slots.top(col_idx) + nest_shift(slots.top(col_idx)).1
                    + placement.physical_y;
                let (item_x, item_w) = inset(i, content_x);
                let grid = wrap_grid(slots.index(col_idx + column), slots.pitch());
                let child = &mut item!();
                if !fragment_wrapped_multicol(engine, child, &child_constraints(item_w, item_x, border_y), border_y,
                    &path, column_h - offset, column_h, nested_advance, grid) { return None; }
                let resplit = column_split_flow_in(child, item_x, item_w, font_px, root_font_px, engine)
                    .and_then(|mut split| {
                        let t = split.boxes.iter().position(|b| b.kind == BoxKind::Leaf && b.path == path)?;
                        continuous_target(child, &mut split, t);
                        Some(split)
                    });
                if resplit.is_none() { relayout_whole(engine, child, &child_constraints(item_w, item_x, border_y),
                    border_y, &path); }
                resplit
            }).flatten();
        #[cfg(test)]
        if trace_float_block {
            eprintln!("float block item={} refloated={} renested={} wrapped={}", in_flow_idx,
                refloated.is_some(), renested.is_some(), wrapped.is_some());
        }
        // Its rows are cut from its column position already.
        let keep_rows = renested.is_some() || wrapped.is_some();
        let forced = forced || pushed;
        if let Some(split) = refloated.as_ref().or(renested.as_ref()).or(wrapped.as_ref())
            .or_else(|| splits[in_flow_idx - 1].as_ref()
            .filter(|split| !renest && (!beside_floats || !has_lines(split))))
        {
            let edge = ColumnFlowEdges {
                follow_top: placement.physical_y,
                unforced_top: adjoining_block_placement(&item!(), 0.0,
                    CollapsedMarginGroup::default(), true).physical_y,
                forced_top: adjoining_block_placement(&item!(), 0.0,
                    CollapsedMarginGroup::default(), false).physical_y,
                first_page_left,
                requested_page_left,
                forced_column_advance,
                skip_short: nested_rows.is_some() && own_rows.is_none() && !row_relaxed
                    && !(col_idx == 0 && column_empty && in_flow_idx == 1),
                ..Default::default()
            };
            // A fallback break before this item (`fallback_breaks`): it
            // sees a full column.
            let fallback_used = if !column_empty && fallback_breaks.contains(&(in_flow_idx - 1)) {
                slots.cap(col_idx) } else { 0.0 };
            let floors = column_float_floors(&item!(), &col_fcs, col_idx, content_x, edge.skip_short);
            let split_placement = place_split_flow_floors(split, &edge, forced, !flow_empty, fallback_used,
                &|c| slots.cap(col_idx + c), &|c| floors.get(c).copied().unwrap_or(0.0));
            #[cfg(test)]
            if trace_float_block {
                eprintln!("float block selected item={} start={} end={} flow_end=({}, {}) floors={floors:?}", in_flow_idx,
                    split_placement.start_column, split_placement.end_column,
                    split_placement.flow_column, split_placement.flow_end);
            }
            // Floats this placement pushes below where the first layout put
            // them (`pushed_float_floors`): the child is laid out once more
            // with each such float no higher than where it lands, so the
            // lines and blocks beside its old place flow there, and placed
            // once more. Floats pushed again are left as they are (counted
            // in `FLOAT_FLOOR_STATS`). Only for a child the first pass laid
            // out alone at the column top, where that layout is repeated.
            let floored_split: SplitFlow;
            let pushed = (refloated.is_none() && renested.is_none() && !pass_beside[in_flow_idx - 1]
                && !split.parallel.is_empty()
                && (item!().layout.border_rect.y - item!().layout.resolved_margin_top - content_y).abs() <= 0.01)
                .then(|| (
                    pushed_float_floors(&item!(), split, &split_placement, &|c| slots.cap(col_idx + c)),
                    nested_forced_page_starts(&item!(), split, &split_placement, &|c| slots.top(col_idx + c)),
                ))
                .filter(|(pushed, starts)| !pushed.is_empty() || !starts.is_empty());
            let (split, split_placement) = match pushed {
                Some((pushed, starts)) => {
                    let (item_x, item_w) = inset(i, content_x);
                    let constraints = child_constraints(item_w, item_x, content_y);
                    let mut moved_ids = pushed.clone();
                    moved_ids.extend_from_slice(&starts);
                    let resplit = {
                        let child = &mut item!();
                        dirty_float_paths(child, &moved_ids, 0);
                        child.layout.layout_dirty = true;
                        let _floors = FloatFloorScope::enter_with_starts(pushed, starts);
                        engine.layout_box(child, &constraints);
                        column_split_flow_in(child, item_x, item_w, font_px, root_font_px, engine)
                    };
                    match resplit {
                        Some(resplit) => {
                            floored_split = resplit;
                            let floors = column_float_floors(&item!(), &col_fcs, col_idx, content_x, edge.skip_short);
                            let placed = place_split_flow_floors(&floored_split, &edge, forced, !flow_empty,
                                fallback_used, &|c| slots.cap(col_idx + c),
                                &|c| floors.get(c).copied().unwrap_or(0.0));
                            let again = pushed_float_floors(&item!(), &floored_split, &placed,
                                &|c| slots.cap(col_idx + c)).len();
                            FLOAT_FLOOR_STATS.with(|stats| {
                                let (relayouts, moved) = stats.get();
                                stats.set((relayouts + 1, moved + again));
                            });
                            (&floored_split, placed)
                        }
                        // No longer splittable: back to the first layout.
                        None => {
                            let child = &mut item!();
                            child.layout.layout_dirty = true;
                            dirty_float_paths(child, &moved_ids, 0);
                            engine.layout_box(child, &constraints);
                            (split, split_placement)
                        }
                    }
                }
                None => (split, split_placement),
            };
            let measured_paragraph = slots.pages.as_deref()
                .filter(|_| !keep_rows && !beside_floats && refloated.is_none()
                    && col_fcs.iter().skip(col_idx).all(|context| context.floats.is_empty()))
                .and_then(|pages| {
                    let (x, width) = inset(i, content_x);
                    let first_width = pages.area(0).0;
                    let width_at = |column| {
                        let page = pages.page_at(visual_top(col_idx + column) + 0.01);
                        (width + pages.area(page).0 - first_width).max(0.0)
                    };
                    let place = |flow: &SplitFlow| place_split_flow_floors(flow, &edge, forced, !flow_empty,
                        fallback_used, &|column| slots.cap(col_idx + column),
                        &|column| floors.get(column).copied().unwrap_or(0.0));
                    measure_paged_paragraph(engine, &mut item!(), split, &split_placement,
                        &child_constraints(width, x, content_y), rtl, &width_at, &place)
                });
            let (split, split_placement, paragraph_widths) = match &measured_paragraph {
                Some((flow, placement, widths)) => (flow, placement, Some(widths.clone())),
                None => (split, &split_placement, None),
            };
            row_relaxed |= split_placement.relaxed;
            // Planned lines ignore float contexts. Keep the reflow when a
            // line lands in a column with a pushed float. A full column the
            // floor planner skipped has no lines to reflow.
            let first_checked = if refloated.is_some() { float_column + 1 } else { col_idx };
            // Before a leading clear-both break there is only its empty
            // line, and after it the earlier floats have all ended.
            let clears_projected_floats = line_clearance.is_some() && refloated.is_some();
            let lines_meet_floats = !clears_projected_floats && col_fcs.len() > first_checked && has_lines(split)
                && split.pieces.iter().zip(&split_placement.piece_segments).any(|(piece, &(first, last))| {
                    piece.kind == PieceKind::Line && split_placement.segments[first..=last].iter().any(|segment| {
                        let column = col_idx + segment.column;
                        column >= first_checked && col_fcs.get(column).is_some_and(|fc| !fc.floats.is_empty())
                    })
                });
            // Lanes beside the flow (`SplitFlow::parallel`) and a forced break
            // propagated from the box's first content are placed by the split
            // path even when the box itself takes one column.
            // So is a box moved whole to a later column whose first line is
            // trimmed there (`trim_line_boundaries`; WPT css-inline
            // `text-box-trim-multicol-012`).
            if (split_placement.segments.len() > 1 || !split.parallel.is_empty() || split_placement.skipped
                || split_placement.start_column > 0 && (split.pieces[0].forced
                    || split.pieces[0].start_top > split.pieces[0].top + 0.01)) && !lines_meet_floats
                && !(refloated.is_some() && col_idx + split_placement.start_column != float_column)
            {
                if col_idx == 0 && split_placement.start_column == 0 && row_cursors.is_empty() {
                    first_top.get_or_insert(split_placement.segments[0].shift);
                }
                if split_placement.start_column > 0 {
                    placement = adjoining_block_placement(&item!(), 0.0,
                        CollapsedMarginGroup::default(), !forced);
                }
                let base = col_idx;
                let last = base + split_placement.end_column;
                while col_cursor.len() <= last {
                    col_cursor.push(0.0);
                }
                while forced_ends.len() <= last { forced_ends.push(false); }
                if forced && split_placement.start_column > 0 && !column_empty {
                    forced_ends[base] = true;
                }
                // The child's fragments, and the content of a parallel flow
                // past its own end, fill their columns.
                let fragment_bottoms = split_placement.box_fragments_caps(split, 0,
                    &|c| slots.cap(base + c)).into_iter().map(|(column, _, bottom)| (column, bottom));
                let extents = split_placement.segment_extents(split, &|c| slots.cap(base + c));
                for (column, bottom) in fragment_bottoms.chain(extents) {
                    let column = base + column;
                    col_cursor[column] = col_cursor[column].max(bottom);
                    match occupied.last_mut() {
                        Some(range) if range.end == column => range.end += 1,
                        Some(range) if range.contains(&column) => {},
                        _ => occupied.push(column..column + 1),
                    }
                }
                // An unbounded column (auto height, `column-fill: auto`) is
                // consumed only as far as its content reaches.
                if slots.cap(col_idx) < f32::MAX / 2.0 {
                    consumed_row_height = consumed_row_height.max(slots.cap(col_idx));
                }
                col_idx = base + split_placement.flow_column;
                let child = &mut item!();
                slots.open_rows(last, &col_cursor);
                let placed_top = |k: usize| content_y + slots.top(k) + nest_shift(slots.top(k)).1;
                {
                    let _widths = paragraph_widths.map(|widths| PageParagraphScope::enter(engine, widths));
                    let enclosing_oofs = EnclosingColumnOofs { items: &column_oofs, item_path: &items[i] };
                    apply_split_placement_in(engine, child, split, split_placement, &ColumnBoxes {
                        x: &column_x, top: &placed_top, height: &|k| slots.cap(k),
                        enclosing_oofs: (kind == FragmentKind::Column && !column_oofs.is_empty())
                            .then_some(&enclosing_oofs),
                    }, base, content_x, (n_cols, col_w, gap, rtl), root_font_px, beside_fc.as_mut());
                }
                // Floats beside the flow may reach columns past the child's own.
                let reach = last + 64;
                let column_for = |exclusion: Rect, fragment: Rect| {
                    (base..=reach).find(|&column| {
                        if kind == FragmentKind::Page {
                            // All sheets start at the same x. The float's
                            // border fragment identifies its page even when
                            // a negative margin protrudes above that page.
                            let y = fragment.y + 0.01;
                            placed_top(column) <= y && y < placed_top(column + 1)
                        } else {
                            let x = column_x(column);
                            exclusion.x + 0.5 >= x && exclusion.x + 0.5 < x + col_w.max(1.0)
                                && exclusion.y >= placed_top(column) - 0.5
                        }
                    })
                };
                register_split_floats(child, &mut col_fcs, &column_x, &placed_top, &column_for, 0);
                if nested[in_flow_idx - 1] || renested.is_some() { follow_nested_cell_fragments(child); }
                flow_cursor = split_placement.flow_end + placement.bottom.value();
                previous_margin = placement.pending;
                at_block_start = false;
                column_empty = false;
                floats_only = false;
                pending_column_break = column_item_forces(engine, child, kind, false);
                pending_outer_page_break = columns_across_pages && has_page_column_break(child, false);
                pending_page_left = column_item_page_side(engine, child, kind, false);
                continue;
            }
        }
        // A column that has received nothing yet cannot be "too full" — the
        // check ran before anything was placed, so one item taller than the
        // average skipped its whole column and piled the rest into the last.
        // Only the border box must fit; a trailing margin is truncated.
        let overflows = !flow_empty
            && (placement.physical_y + item!().layout.border_rect.h > slots.cap(col_idx)
                || fallback_breaks.contains(&(in_flow_idx - 1)));
        if overflows {
            consumed_row_height = consumed_row_height.max(slots.cap(col_idx));
        }
        // Rows cut where the box was first tried are stale once it moves
        // to another column (WPT `nested-past-fragmentation-line`).
        let tried_column = col_idx;
        if forced || overflows {
            // The box would start an overflow column: discarded, with
            // everything after it (`discard`).
            if discard && col_idx + forced_column_advance >= n_per_row {
                discarding = true;
                item!().layout.clamp_hidden = true;
                pending_column_break = false;
                pending_outer_page_break = false;
                pending_page_left = None;
                continue;
            }
            if forced && !column_empty { forced_ends[col_idx] = true; }
            col_idx += forced_column_advance;
            if skip_page {
                engine.record_blank_pages([col_idx]);
                col_idx += 1;
            }
            // Continuous media creates overflow columns beyond column-count.
            // Storage grows only when an actual child advances the flow.
            while col_idx >= col_cursor.len() { col_cursor.push(0.0); }
            while forced_ends.len() <= col_idx { forced_ends.push(false); }
            slots.open_rows(col_idx, &col_cursor);
            // css-break-3 §5.2: margins adjoining an unforced break truncate
            // to zero; after a forced break the following margin is kept.
            placement = adjoining_block_placement(&item!(), 0.0,
                CollapsedMarginGroup::default(), !forced);
        }
        // Rows that an outer column flow cuts (`NestedColumnRows`): an
        // unsplittable box too tall for the short first row, which starts
        // part-way down an outer column, skips that row's remaining columns
        // when a full row has room for it, rather than overflowing (Chrome
        // 154; WPT css-multicol `multicol-nested-013`, `-014`).
        if let Some(rows) = nested_rows.filter(|_| own_rows.is_none() && !row_relaxed
            && !(col_idx == 0 && column_empty && in_flow_idx == 1))
        {
            let need = placement.physical_y + item!().layout.border_rect.h;
            while slots.row(col_idx) == 0 && need > slots.cap(col_idx) + 0.01
                && slots.cap(col_idx) < rows.row_h - 0.01 && need <= rows.row_h + 0.01
            {
                consumed_row_height = consumed_row_height.max(slots.cap(col_idx));
                col_idx += 1;
                if col_idx == col_cursor.len() { col_cursor.push(0.0); }
                while forced_ends.len() <= col_idx { forced_ends.push(false); }
                slots.open_rows(col_idx, &col_cursor);
                placement = adjoining_block_placement(&item!(), 0.0,
                    CollapsedMarginGroup::default(), true);
            }
        }

        let keep_rows = keep_rows && col_idx == tried_column;
        let col_x = column_x(col_idx);
        let (item_x, item_w) = inset(i, col_x);
        let border_y = content_y + slots.top(col_idx) + nest_shift(slots.top(col_idx)).1 + placement.physical_y;

        // A nested multicol laid out with its rows cut is laid out whole
        // again (its cut layout must not be reused).
        if (nested[in_flow_idx - 1] || nested_candidate[in_flow_idx - 1]) && !keep_rows {
            item!().layout.layout_dirty = true;
        }
        if let Some(split) = wrapped.as_ref().filter(|_| !keep_rows) {
            // Cut where it no longer starts: laid out whole again.
            let path = split.boxes.iter().find(|b| b.kind == BoxKind::Continuous && !b.path.is_empty()
                && establishes_column_context(&child_at(&item!(), &b.path).style)).map(|b| b.path.clone());
            if let Some(path) = path { mark_path_dirty(&mut item!(), &path); }
        }
        // Re-layout child at its column position, then place its border box
        // where the collapsed (or truncated) margins put it. Beside floats it
        // shares the column's float context, so its margin-box top must
        // already be where the placement puts it.
        if keep_rows {
            // Laid out with its rows cut at this position (`renest`).
        } else if let Some(fc) = col_fcs.get_mut(col_idx).filter(|fc| !fc.floats.is_empty()) {
            let margin_top = item!().layout.resolved_margin_top;
            item!().layout.layout_dirty = true;
            engine.layout_box_with_fc(&mut item!(),
                &child_constraints(item_w, item_x, border_y - margin_top), Some(fc));
        } else {
            let child = &mut item!();
            engine.layout_box(child, &child_constraints(item_w, item_x, border_y));
            if items[i].len() == 1 {
                align_column_block(engine, child, item_x, item_w, target_rtl);
            }
        }
        let dy = border_y - item!().layout.border_rect.y;
        if dy.abs() > 0.01 {
            shift_rects(&mut item!(), 0.0, dy);
        }
        clear_split_fragments(&mut item!());

        // A box whose height its contents cannot change (size containment,
        // or `content-visibility: hidden` skipping them) is monolithic and
        // overflows a shorter column whole (css-break-3 §4.4; WPT css-contain
        // `content-visibility-003`).
        // So does a box its unbreakable lines fill: its fragment holds the
        // lines that overflow the column (Chrome 154: a 100px block holding
        // one 100px line in zero-height columns keeps its 100px border box;
        // WPT `multicol-zero-height-002`).
        let filled_by_lines = {
            let layout = &item!().layout;
            layout.line_cache.last().is_some_and(|line|
                line.y + line.height >= layout.content_rect.bottom() - 0.5)
        };
        // A scroll container is monolithic too (css-break-3 §4.1; WPT
        // `overflow-unsplittable-001`…`-003`: it overflows the column).
        let scroller = {
            let (x, y) = item!().used_overflow();
            [x, y].iter().any(|value| !matches!(value, Overflow::Visible | Overflow::Clip))
        };
        // An empty box made tall by its padding or borders has nothing that
        // breaks: Chrome 154 overflows the column with it whole (WPT
        // css-contain `contain-size-breaks-001` reference: a 200px
        // `padding-top` in 100px columns stays one 200px box).
        let edges_only = {
            let child = &item!();
            child.layout.content_rect.h <= 0.0 && child.layout.line_cache.is_empty()
                && child.effective_children().iter().all(|grandchild| !in_column_flow(grandchild))
        };
        // A replaced element is monolithic (css-break-3 §4.1): it overflows
        // the column whole (Chrome 157: a 120px block `<canvas>` in 40px
        // columns keeps its 120px box).
        let replaced = item!().is_atomic_inline_replaced();
        let monolithic_height = item!().has_height_containment() || filled_by_lines || scroller || edges_only
            || replaced;
        if let Some(max_col_h) = height_limit.filter(|_| !wrap && !monolithic_height && !keep_rows) {
            if item!().layout.border_rect.h > max_col_h {
                let diff = item!().layout.border_rect.h - max_col_h;
                item!().layout.border_rect.h = max_col_h;
                item!().layout.content_rect.h =
                    (item!().layout.content_rect.h - diff).max(0.0);
                item!().layout.padding_rect.h =
                    (item!().layout.padding_rect.h - diff).max(0.0);
                item!().layout.margin_rect.h =
                    (item!().layout.margin_rect.h - diff).max(0.0);
            }
        }

        let mut border_bottom = placement.physical_y + item!().layout.border_rect.h;
        if col_idx == 0 && row_cursors.is_empty() {
            first_top.get_or_insert(placement.physical_y);
        }
        col_cursor[col_idx] = col_cursor[col_idx].max(border_bottom);
        // A single column with no height limit never breaks, so its box holds
        // all of its content: the overflow of its items' in-flow descendants
        // too (Chrome 157: a 50px box holding a 100px block makes a 100px
        // column, as two balanced columns of 50px would hold it; WPT
        // css-multicol `multicol-span-all-children-height-005` reference).
        if !wrap && n_cols <= 1 && height_limit.is_none() && nested_rows.is_none() {
            let row_top = border_y - placement.physical_y;
            col_cursor[col_idx] = col_cursor[col_idx].max(in_flow_overflow_bottom(&item!()) - row_top);
        }
        // The column box holds the floats inside the item that belong to the
        // container's formatting context, as a block formatting context
        // root holds its floats (Chrome 157; WPT css-multicol
        // `multicol-fill-balance-035`).
        if !wrap && nested_rows.is_none()
            && let Some((bottom, _)) = inner_float_bottom(&item!(), kind, Clear::Both)
        {
            let row_top = border_y - placement.physical_y;
            let room = slots.cap(col_idx).max(col_cursor[col_idx]);
            col_cursor[col_idx] = col_cursor[col_idx].max((bottom - row_top).min(room));
        }
        flow_cursor = if placement.through { placement.flow_y }
            else { border_bottom + placement.bottom.value() };
        // Paged media: a monolithic box overflowing its page covers the
        // pages it reaches, and the flow resumes after it on the last
        // (css-break-3 §4.4 slicing of monolithic content in paged media;
        // Chrome; WPT css-page `monolithic-overflow-*`). A column flow only
        // lets the overflow bleed into the next column and continues at its
        // top (css-multicol-1 §8.1, Chrome 154), hence Page only.
        if kind == FragmentKind::Page && wrap {
            while border_bottom > slots.cap(col_idx) + 0.01 && slots.cap(col_idx) >= MIN_SPLIT_COLUMN_HEIGHT
                && col_cursor.len() < 4096
            {
                let page_h = slots.cap(col_idx);
                col_cursor[col_idx] = page_h;
                consumed_row_height = consumed_row_height.max(page_h);
                border_bottom -= page_h;
                flow_cursor -= page_h;
                col_idx += 1;
                if col_idx == col_cursor.len() { col_cursor.push(0.0); }
                while forced_ends.len() <= col_idx { forced_ends.push(false); }
                slots.open_rows(col_idx, &col_cursor);
                col_cursor[col_idx] = border_bottom;
            }
        }
        previous_margin = placement.pending;
        at_block_start &= placement.through;
        column_empty = false;
        floats_only = false;
        match occupied.last_mut() {
            Some(range) if range.end == col_idx => range.end += 1,
            Some(range) if range.contains(&col_idx) => {},
            _ => occupied.push(col_idx..col_idx + 1),
        }

        let forced_after = column_item_forces(engine, &item!(), kind, false);
        pending_column_break = forced_after;
        pending_outer_page_break = columns_across_pages && has_page_column_break(&item!(), false);
        pending_page_left = column_item_page_side(engine, &item!(), kind, false);
    }

    // The column flow's trailing margin adjoins the block-end edge. Like
    // any margin at a fragmentainer end it truncates at the column height
    // (Chrome 154: a lone paragraph's 10px bottom margin in a 65px balanced
    // column leaves the container 65px tall).
    if !trim_end {
        let budget = if wrap { slots.cap(col_idx) } else { last_budget };
        let end = flow_cursor.min(budget.max(col_cursor[col_idx]));
        col_cursor[col_idx] = col_cursor[col_idx].max(end);
    }
    // A balanced last row made taller for out-of-flow boxes is that tall,
    // whatever its flow holds: the container's height is its column height
    // (css-multicol-1 §7; Chrome 157: an empty relpos box holding a 400px
    // abspos makes four 100px columns and a 100px container; WPT css-break
    // `out-of-flow-in-multicolumn-069`).
    let oof_floor = if wrap || nested_rows.is_some() { 0.0 }
        else { oof_budgets.last().copied().unwrap_or(0.0) };
    let max_col_y = col_cursor.iter().cloned().fold(0.0f32, f32::max)
        .max(consumed_row_height).max(oof_floor);
    let mut total_h = span_all_y_offset + max_col_y;
    if let Some(margin) = trailing_spanner_margin.filter(|_| trim_end && max_col_y == 0.0) {
        total_h -= margin;
    }
    if wrap {
        // css-multicol-2 §4.1: rows with a definite height keep it, the
        // last one too; others end with their tallest column.
        let first = slots.row(furthest_column(&col_cursor, col_idx)) * slots.n;
        total_h = if !column_empty || col_idx > 0 {
            row_cursors.push(column_records(&slots, &col_cursor, &forced_ends, 0.0));
            publish_wrap_rows(&mut rows, &mut occupied, &slots, &col_cursor, &nest_shift,
                if rtl { content_w - col_w } else { 0.0 }, col_w, gap, rtl);
            slots.top(first) + if nested_rows.is_some() && own_rows.is_none() {
                // A nested container ends with its last row's content (or
                // balanced height); earlier rows reach their fragmentainer end.
                // Monolithic content overflowing the last row's outer
                // fragmentainer overflows the container too: its fragment
                // ends there (css-break-3 §4.1; Chrome 157; WPT css-multicol
                // `nested-floated-multicol-with-monolithic-child`).
                let tallest = col_cursor[first..].iter().copied().fold(0.0f32, f32::max)
                    .min(slots.full(first));
                if slots.last_from <= first { tallest.max(slots.height(first)) } else { tallest }
            } else if slots.fixed { slots.full(first) }
                else { col_cursor[first..].iter().copied().fold(0.0f32, f32::max) }
        } else {
            last_span_end.unwrap_or(0.0)
        };
    } else {
        publish_row(&mut rows, &mut occupied, span_all_y_offset, max_col_y, col_cursor.len());
        row_cursors.push(column_records(&slots, &col_cursor, &forced_ends, max_col_y));
    }
    if !spanner_wrappers.is_empty() {
        let target = child_at_mut(node, &path);
        // Innermost first: an outer wrapper takes the fragments of inner ones.
        for wrapper in spanner_wrappers.iter().rev() {
            let extra: Vec<Rect> = filler_rects.iter().filter(|(path, _)| path == wrapper)
                .map(|(_, rect)| *rect).collect();
            let columns = nested_rows.is_none().then(|| ColumnBox {
                x: if rtl { content_x + content_w - col_w } else { content_x }, width: col_w, gap, rtl });
            place_spanner_wrapper(child_at_mut(&mut *target, wrapper), &extra, columns);
        }
        // The outer wrappers need the column footprints above. Afterwards
        // the inline's own geometry comes from its committed text lines.
        for wrapper in spanner_wrappers.iter().rev() {
            if !relative_spanners || !relative_inline_spanner_wrapper(child_at(target, wrapper)) { continue; }
            let Some((&index, parent_path)) = wrapper.split_last() else { continue };
            let parent_font = path_parent_font(target, wrapper, font_px, root_font_px);
            super::inline_layout::publish_spanner_inline_fragments(engine, child_at_mut(target, parent_path),
                index, parent_font, root_font_px);
        }
    }
    node.layout.multicol = Some(Box::new(MulticolGeometry {
        nominal_column_count: n_cols,
        used_rule_width,
        used_row_rule_width,
        inline_bounds: None,
        rows: rows.into_boxed_slice(),
    }));

    // The wrappers this saw through are still real boxes. Give each the
    // container's content area so painting and hit-testing do not read the
    // stale single-column geometry from the first pass.
    // They fragment like any split block (Chrome 154): one fragment per used
    // column of every non-empty row, each to the row end except the very
    // last, which ends with the content; spanners fall between the rows.
    let page_areas = if kind == FragmentKind::Page { engine.page_areas.borrow().clone() } else { None };
    let fragments: Vec<Rect> = if !path.is_empty() {
        let used: Vec<&Vec<ColumnRecord>> = row_cursors.iter()
            .filter(|records| records.iter().any(|record| record.height > 0.0)
                && records.iter().any(|record| record.end > 0.0))
            .collect();
        let mut fragments = Vec::new();
        for (row, records) in used.iter().enumerate() {
            let last = records.len() - 1;
            for (column, record) in records.iter().enumerate() {
                let height = record.height;
                let top = if fragments.is_empty() { first_top.unwrap_or(0.0).clamp(0.0, height) } else { 0.0 };
                // After a forced break a fragment ends with the row's
                // tallest content, not at the column end (Chrome 154).
                let tallest = || records.iter().filter(|other| (other.top - record.top).abs() < 0.01)
                    .map(|other| other.end).fold(0.0f32, f32::max).min(height);
                let bottom = if row + 1 == used.len() && column == last { record.end }
                    else if record.forced { tallest() } else { height };
                let y = content_y + record.top + top;
                // A plain wrapper fills the page area where each fragment lands.
                let width = page_areas.as_deref().map_or(col_w, |areas| {
                    (col_w + areas.area(areas.page_at(y)).0 - areas.area(0).0).max(0.0)
                });
                fragments.push(Rect::new(record.x, y, width, (bottom - top).max(0.0)));
            }
        }
        fragments
    } else { Vec::new() };
    let span = fragments.first().copied().unwrap_or(Rect::new(content_x, content_y, content_w, total_h));
    let mut cur: &mut WebCore = node;
    for &i in &path {
        let tmp = cur;
        cur = &mut tmp.effective_children_mut()[i];
        cur.layout.box_fragments.clear();
        if fragments.len() > 1 {
            cur.layout.box_fragments = fragments.clone();
        }
        cur.layout.content_rect = span;
        cur.layout.padding_rect = span;
        cur.layout.border_rect = span;
        cur.layout.margin_rect = span;
    }
    // In rows an outer flow cuts (`NestedColumnRows`), the rows are already
    // in their outer columns: out-of-flow boxes fragment over them like
    // over any rows (WPT css-multicol `multicol-nested-032`).
    // Published (row, column) slots that out-of-flow fragments occupy.
    let mut oof_slots: Vec<(usize, usize)> = Vec::new();
    let mut final_positioned_rule_height = 0.0_f32;
    let mut extended_first_row = None;
    if nested_rows.is_none() || !column_oofs.is_empty() {
        let rows: Vec<MulticolRow> = node.layout.multicol.as_ref().map_or_else(Vec::new, |geometry| geometry.rows.to_vec());
        let filled_columns = node.style.layout.column_fill == ColumnFill::Auto;
        let target = child_at_mut(node, &path);
        // css-position-3 §3.1 with css-break-3 §5: a relatively positioned
        // column-flow box is offset after the flow placed (and fragmented)
        // it; every fragment moves with it.
        for item in items.iter().filter(|_| nested_rows.is_none()) {
            if is_wrapper_filler(item) { continue; }
            let child = child_at_mut(&mut *target, item);
            if let Some(areas) = page_areas.as_deref() {
                adjust_nested_page_inline_geometry(engine, child, areas, col_w, font_px, root_font_px, rtl);
            }
            if child.style.box_.position != Position::Relative || child.layout.clamp_hidden
                || matches!(child.used_display(), Display::None) || is_column_spanner(child)
            { continue; }
            let own_font = child.style.font_size_px(font_px, root_font_px);
            let (dx, dy) = relative_offset_in(engine, child, own_font, col_w, None, rtl, root_font_px);
            let varies = child.style.box_.left.has_percentage() || child.style.box_.right.has_percentage();
            if let Some(areas) = page_areas.as_deref().filter(|_| varies) {
                let style = child.style.clone();
                let first_width = areas.area(0).0;
                let offset_at = |y| {
                    let page_width = areas.area(areas.page_at(y)).0;
                    let containing_w = (col_w + page_width - first_width).max(0.0);
                    relative_insets(&style, containing_w, None, rtl,
                        |len, basis| engine.res_len_for_style(&style, len, own_font, basis, root_font_px)).0
                };
                if child.layout.box_fragments.len() > 1 {
                    super::shift_rects_in_page_flow(child, &offset_at, dy);
                } else {
                    let dx = offset_at(child.layout.border_rect.y);
                    shift_rects(child, dx, dy);
                }
            } else if dx != 0.0 || dy != 0.0 {
                shift_rects(child, dx, dy);
            }
        }
        if !column_oofs.is_empty() {
            // Every column box in flow order, then overflow columns past the
            // last row, in document coordinates.
            let mut columns: Vec<Rect> = Vec::new();
            // The published row and column of each entry of `columns`.
            let mut slots_of: Vec<Option<(usize, usize)>> = Vec::new();
            let limit = height_limit.filter(|limit| limit.is_finite() && !wrap);
            let nested_cut_fill = nested_rows.filter(|_| own_rows.is_none() && own_tall_rows.is_none()
                && filled_columns);
            let use_spanner_caps = nested_cut_fill.is_some()
                && column_oofs.iter().any(|oof| oof.measured_spanner_wrapper);
            let has_spanner_inline_cb = column_oofs.iter().any(|oof| oof.spanner_inline_cb);
            let has_trailing_static_leaf = items.iter().rev()
                .find(|item| !is_wrapper_filler(item) && !multicol_collapsed_whitespace(child_at(target, item)))
                .is_some_and(|last_item| column_oofs.iter().any(|oof| {
                    if !oof.measured_spanner_wrapper || &oof.path != last_item { return false; }
                    let wrapper = child_at(target, &oof.cb);
                    wrapper.style.box_.height.is_auto() && has_static_leaf_after_last_spanner(wrapper)
                }));
            let mut committed_columns = row_cursors.iter().flatten().peekable();
            for (index, row) in rows.iter().enumerate() {
                let last = index + 1 == rows.len();
                // The fragmentainer height is the row's column budget (the
                // balanced or available height), not its content extent; an
                // unbounded row does not fragment.
                // Filled (`column-fill: auto`) rows an outer flow cuts are
                // as tall as that row of outer fragmentainers, whatever
                // their content (Chrome 157: an abspos in an empty nested
                // multicol fragments over 100px inner columns).
                let budget = if let Some(rows) = nested_cut_fill { Some(rows.height(index)) }
                    else if nested_rows.is_some() { Some(row.first_column.h) }
                    else if wrap { None } else { segment_budgets.get(index).copied() };
                let height = match (budget, limit.filter(|_| last)) {
                    (Some(budget), _) if budget >= f32::MAX / 2.0 => f32::INFINITY,
                    (Some(budget), _) => budget,
                    (None, Some(limit)) => row.first_column.h.max(limit - row.first_column.y),
                    (None, None) => row.first_column.h,
                };
                // The spanner and its absolute leaf share the remaining
                // block budget of that row inside a fixed-height multicol.
                let height = if has_spanner_inline_cb || last && has_trailing_static_leaf {
                    cap_after_spanner(row.first_column.y, height)
                } else { height };
                // Rows an outer flow cuts are published stacked; their
                // columns lie in the outer columns (`NestedColumnRows`).
                let (sx, sy) = nest_shift(row.first_column.y);
                for k in 0..row.column_count {
                    let x = content_x + sx + row.first_column.x + k as f32 * row.column_advance[0];
                    let top = sy + row.first_column.y + k as f32 * row.column_advance[1];
                    // A spanner can shorten the balanced columns before it and
                    // consume space at the start of the next outer fragment.
                    let cap = if use_spanner_caps {
                        committed_columns.next_if(|column|
                            (column.x - x).abs() <= 0.01 && (column.top - top).abs() <= 0.01)
                            .map_or(height, |column| column.height.min(height).max(MIN_SPLIT_COLUMN_HEIGHT))
                    } else { height };
                    columns.push(Rect::new(x, content_y + sy + row.first_column.y + k as f32 * row.column_advance[1], col_w, cap));
                    slots_of.push(Some((index, k)));
                }
                if last && let Some(rows) = nested_cut_fill {
                    // Further outer fragmentainers, down to the row holding
                    // the furthest reach of an out-of-flow box (laid out
                    // unfragmented, in stacked coordinates), plus one.
                    let per_row = n_per_row.max(1);
                    let reach = column_oofs.iter().map(|oof| child_at(target, &oof.path).layout.margin_rect.bottom())
                        .fold(content_y, f32::max);
                    let last_row = rows.row_at((reach - content_y).max(0.0)) + 1;
                    // Across: from this row's first column by the outer
                    // offset between the rows; down: the outer column top.
                    let last_x = content_x + sx + row.first_column.x;
                    let last_origin = rows.column_origin(index).0;
                    for r in index + 1..=last_row.min(index + 256) {
                        let (across, top) = rows.column_origin(r);
                        for k in 0..per_row {
                            columns.push(Rect::new(last_x + across - last_origin + k as f32 * row.column_advance[0],
                                content_y + top + k as f32 * row.column_advance[1], col_w, rows.height(r)));
                            slots_of.push(None);
                        }
                    }
                } else if last && fixed_rows {
                    // As many rows as the furthest out-of-flow box reaches
                    // past the flow's end (its laid-out, unfragmented extent),
                    // plus one.
                    let per_row = n_per_row.max(1);
                    let pitch = row.first_column.h + row_gap;
                    let flow_end = content_y + row.first_column.y + row.first_column.h;
                    let reach = column_oofs.iter().filter_map(|oof| {
                        let child = child_at(target, &oof.path);
                        (!defers_page_anchor(engine, oof, child)).then_some(child.layout.margin_rect.bottom())
                    }).fold(flow_end, f32::max);
                    let rows_past = if pitch > 0.0 { ((reach - flow_end) / pitch).ceil() as usize + 1 } else { 1 };
                    for r in 1..=rows_past {
                        let top = row.first_column.y + r as f32 * (row.first_column.h + row_gap);
                        let (sx, sy) = nest_shift(top);
                        for k in 0..per_row {
                            columns.push(Rect::new(content_x + sx + row.first_column.x + k as f32 * row.column_advance[0],
                                content_y + sy + top + k as f32 * row.column_advance[1], col_w, height));
                            slots_of.push(None);
                        }
                    }
                }
            }
            let overflow_advance = rows.last().filter(|_| !fixed_rows).map(|row| row.column_advance);
            #[cfg(test)]
            if std::env::var_os("WC_MC_TRACE_OOF_COLUMNS").is_some() {
                eprintln!("OOF ledgers budgets={segment_budgets:?} slot_rows={slots_of:?} cap_rects={columns:?}");
            }
            // Empty spanners with no block extent do not provide another
            // origin for a positioned continuation of the first row.
            let row_before_empty_spanners = rows.first().filter(|first| {
                kind == FragmentKind::Column && !wrap && nested_rows.is_none() && rows.len() > 1
                    && first.first_column.h <= 0.0 && rows[1..].iter().all(|row| row.occupied_columns.is_empty()
                        && row.first_column.y == first.first_column.y)
            }).map(|row| row.column_count);
            let positioned_nested_columns = nested_cut_fill.filter(|_| rows.len() == 1 && !use_spanner_caps)
                .and_then(|outer| positioned_nested_columns(&columns, outer, n_per_row, rows[0].column_advance[0]));
            if let Some(continuation) = fragment_column_oofs(engine, target, &column_oofs,
                &mut columns, overflow_advance, row_before_empty_spanners, positioned_nested_columns, (n_cols, col_w, gap, rtl),
                font_px, root_font_px)
            {
                extended_first_row = Some((continuation.column_count, continuation.height));
                oof_slots.extend(continuation.occupied.into_iter().map(|slot| (0, slot)));
            }
            // Out-of-flow fragments are content of the columns they lie in,
            // so rules separate those columns too (css-multicol-1 §4: rules
            // go between two columns that both have content; WPT
            // css-multicol `multicol-nested-column-rule-002`, which headless
            // Chrome 157 fails: it draws no rule beside an abspos-only column).
            let tracks_positioned_rule_height =
                nested_cut_fill.is_some_and(|outer| outer.outer_kind == FragmentKind::Column);
            for oof in &column_oofs {
                let child = child_at(target, &oof.path);
                if defers_page_anchor(engine, oof, child) { continue; }
                let layout = &child.layout;
                let pieces: Vec<Rect> = if layout.box_fragments.is_empty() { vec![layout.border_rect] }
                    else { layout.box_fragments.clone() };
                for piece in pieces.iter().filter(|piece| piece.w > 0.0 && piece.h > 0.0) {
                    for (column, slot) in columns.iter().zip(&slots_of) {
                        let Some(slot) = slot else { continue };
                        if !occupies_multicol_slot(piece, column) { continue; }
                        oof_slots.push(*slot);
                        if tracks_positioned_rule_height && slot.0 + 1 == rows.len() {
                            // The final row's own box stops at the in-flow
                            // content edge. Its positioned pieces can still
                            // occupy the remaining fragmentainer space.
                            let height = piece.bottom().min(column.bottom()) - column.y;
                            final_positioned_rule_height = final_positioned_rule_height.max(height);
                        }
                    }
                }
            }
        }
    }
    // Outside markers of list items split over the columns go with the
    // first line box, in whichever fragment it lies (css-lists-3 §3.1;
    // Chrome 157; WPT css-multicol `multicol-list-item-008`).
    {
        let target = child_at_mut(node, &path);
        for item in &items {
            if is_wrapper_filler(item) { continue; }
            replace_fragmented_markers(child_at_mut(&mut *target, item), font_px, root_font_px, 0);
        }
    }
    if (!oof_slots.is_empty() || extended_first_row.is_some())
        && let Some(geometry) = node.layout.multicol.as_mut()
    {
        let mut rows = geometry.rows.to_vec();
        if let Some((count, height)) = extended_first_row {
            rows[0].column_count = count;
            rows[0].first_column.h = height;
        }
        for (index, k) in oof_slots {
            let Some(row) = rows.get_mut(index) else { continue };
            mark_occupied_column(row, k);
        }
        if let Some(last) = rows.last_mut() {
            last.positioned_rule_height = final_positioned_rule_height;
        }
        geometry.rows = rows.into_boxed_slice();
    }
    total_h
}

/// The lowest margin-box bottom of the floats inside `node` that belong to
/// its parent's formatting context (no block between contains them), and
/// whether that float is monolithic. `None` without such floats, or when
/// `node` itself contains its floats.
fn inner_float_bottom(node: &WebCore, kind: FragmentKind, clear: Clear) -> Option<(f32, bool)> {
    if node.is_text_node() || node.style.box_.float != Float::None || node_establishes_bfc(node)
        || matches!(node.style.box_.position, Position::Absolute | Position::Fixed) { return None; }
    let mut reach: Option<(f32, bool)> = None;
    let mut stack: Vec<&WebCore> = node.effective_children().iter().collect();
    while let Some(current) = stack.pop() {
        if current.is_text_node() || matches!(current.used_display(), Display::None)
            || matches!(current.style.box_.position, Position::Absolute | Position::Fixed) { continue; }
        if current.style.box_.float != Float::None {
            if matches!((clear, current.style.box_.float), (Clear::Left, Float::Right) | (Clear::Right, Float::Left)) {
                continue;
            }
            let bottom = current.layout.margin_rect.bottom();
            if reach.is_none_or(|(furthest, _)| bottom > furthest) {
                reach = Some((bottom, !may_fragment_with(current, true, kind)));
            }
            continue;
        }
        if node_establishes_bfc(current) { continue; }
        stack.extend(current.effective_children().iter());
    }
    reach
}

/// The lowest block-end of `node`'s border box and of its in-flow content:
/// descendant border boxes and line boxes, including what overflows it.
/// Out-of-flow boxes, relatively positioned subtrees (their offset is not
/// flow) and the contents of boxes that clip their overflow do not count
/// (Chrome 157).
fn in_flow_overflow_bottom(node: &WebCore) -> f32 {
    let mut bottom = node.layout.border_rect.bottom();
    let mut stack: Vec<&WebCore> = vec![node];
    while let Some(current) = stack.pop() {
        let clips = {
            let (x, y) = current.used_overflow();
            [x, y].iter().any(|value| !matches!(value, Overflow::Visible)) || current.has_paint_containment()
        };
        if clips || current.skips_contents() { continue; }
        for line in current.layout.line_cache.iter() {
            bottom = bottom.max(line.y + line.height);
        }
        for child in current.effective_children() {
            if child.is_text_node() || matches!(child.used_display(), Display::None)
                || child.style.box_.position != Position::Static { continue; }
            bottom = bottom.max(child.layout.border_rect.bottom());
            stack.push(child);
        }
    }
    bottom
}

/// Places the outside marker of each fragmented list item in `node`'s
/// fragmented subtree beside its first line box, against the border edge
/// of the fragment holding that line.
fn replace_fragmented_markers(node: &mut WebCore, font_px: f32, root_font_px: f32, depth: usize) {
    if depth > 64 || node.layout.box_fragments.len() < 2 { return; }
    let own_font = node.style.font_size_px(font_px, root_font_px);
    if let Some(mut placement) = outside_marker_placement(node, font_px, root_font_px)
        && placement.vertical.is_none()
        && let Some((x, y, _, _)) = list_item_first_line(node)
        && let Some(fragment) = node.layout.box_fragments.iter()
            .find(|fragment| x >= fragment.x - 0.5 && x <= fragment.right() + 0.5
                && y >= fragment.y - 0.5 && y < fragment.bottom() + 0.5).copied()
        && let Some(marker) = node.children.iter_mut().find(|child| child.tag == "::marker")
    {
        placement.border = Rect::new(fragment.x, placement.border.y, fragment.w, placement.border.h);
        placement.place(marker);
    }
    for child in node.effective_children_mut() {
        replace_fragmented_markers(child, own_font, root_font_px, depth + 1);
    }
}

fn occupies_multicol_slot(piece: &Rect, column: &Rect) -> bool {
    piece.right().min(column.right()) - piece.x.max(column.x) > 0.5
        && piece.bottom().min(column.bottom()) - piece.y.max(column.y) > 0.01
}

/// Adds column `k` to `row`'s occupied columns (its ranges stay sorted and
/// disjoint, with adjacent ones merged: rules separate neighbours).
fn mark_occupied_column(row: &mut MulticolRow, k: usize) {
    let mut taken: Vec<bool> = Vec::new();
    for range in row.occupied_columns.iter() {
        if taken.len() < range.end { taken.resize(range.end, false); }
        for slot in &mut taken[range.clone()] { *slot = true; }
    }
    if taken.len() <= k { taken.resize(k + 1, false); }
    taken[k] = true;
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for (index, &on) in taken.iter().enumerate() {
        if !on { continue; }
        match ranges.last_mut() {
            Some(range) if range.end == index => range.end += 1,
            _ => ranges.push(index..index + 1),
        }
    }
    row.occupied_columns = ranges.into_boxed_slice();
}

/// An out-of-flow box of a column flow whose containing block lies in that
/// flow too, and its first-layout border-box offset from that block's
/// border box: it is laid out in the containing block's unfragmented
/// coordinates, then fragmented by the columns (css-break-3 §2, css-position-3
/// §4; Chrome 154 places it in the containing block's fragment holding that
/// offset and breaks it at column ends).
struct ColumnOof {
    path: Vec<usize>,
    cb: Vec<usize>,
    dx: f32,
    dy: f32,
    /// The containing block is outside the column flow: `cb` is the box's
    /// parent, and only the axes at their static position follow that
    /// parent's fragments (WPT css-multicol
    /// `abspos-autopos-contained-by-viewport-001`); the box does not fragment.
    static_only: bool,
    /// The direct child's relative spanner wrapper was measured before placement.
    measured_spanner_wrapper: bool,
    /// Its anonymous run laid it out before the inline's fragments existed.
    spanner_inline_cb: bool,
    /// Its fixed containing block is outside an intervening multicol.
    outer_inline_fixed_cb: bool,
}

/// Measure the direct absolute children of relative spanner wrappers against
/// their full block size before their own wrapper is bypassed by column placement.
#[inline(never)]
fn measure_relative_spanner_oofs(engine: &LayoutEngine, target: &mut WebCore, wrappers: &[Vec<usize>],
    width: f32, (x, y): (f32, f32), font_px: f32, root_font_px: f32) -> Vec<ColumnOof> {
    let mut oofs = Vec::new();
    for path in wrappers {
        let wrapper = child_at(target, path);
        if !measured_relative_spanner_wrapper(wrapper) || !wrapper.effective_children().iter()
            .any(|child| child.style.box_.position == Position::Absolute && child.used_display() != Display::None)
        { continue; }
        let parent_font = path_parent_font(target, path, font_px, root_font_px);
        let wrapper = child_at_mut(target, path);
        dirty_split_fragments(wrapper, 0);
        wrapper.layout.layout_dirty = true;
        engine.layout_box(wrapper, &Constraints::new(width, x, y, parent_font, root_font_px));
        let border = wrapper.layout.border_rect;
        for (index, child) in wrapper.effective_children().iter().enumerate() {
            let style = &child.style.box_;
            if style.position != Position::Absolute || child.used_display() == Display::None { continue; }
            let mut child_path = path.clone();
            child_path.push(index);
            oofs.push(ColumnOof { path: child_path, cb: path.clone(),
                dx: child.layout.border_rect.x - border.x, dy: child.layout.border_rect.y - border.y,
                static_only: false, measured_spanner_wrapper: true, spanner_inline_cb: false,
                outer_inline_fixed_cb: false });
        }
    }
    oofs
}

struct FixedColumnOwner<'a> {
    path: &'a [usize],
    rect: Rect,
    crosses_nested_columns: bool,
}

/// Records the out-of-flow descendants of `node` (at `path` from the column
/// flow target) whose containing block is `node`, one of its descendants,
/// or the block given for them. Nested multicol containers fragment their own.
fn collect_column_oofs(node: &WebCore, path: &mut Vec<usize>, abs_cb: Option<&(Vec<usize>, Rect)>,
    fixed_cb: Option<&FixedColumnOwner<'_>>, out: &mut Vec<ColumnOof>, depth: usize,
    collect_nested_fixed: bool) {
    if depth > 64 { return; }
    if depth > 0 && node.layout.multicol.is_some() {
        // Descendants with a local containing block stay in the nested flow.
        if let Some(owner) = fixed_cb.filter(|owner| owner.crosses_nested_columns) {
            collect_fixed_through_nested_columns(node, path, owner, out, depth);
        }
        return;
    }
    let own = (path.clone(), node.layout.border_rect);
    let abs_cb = if crate::layout::establishes_positioned_containing_block(node) { Some(&own) } else { abs_cb };
    let own_fixed = crate::layout::establishes_fixed_positioned_containing_block(node).then(|| FixedColumnOwner {
        path: &own.0, rect: own.1,
        crosses_nested_columns: collect_nested_fixed && node.style.text.writing_mode == WritingMode::HorizontalTB
            && column_block_only_inline(node, FragmentKind::Column),
    });
    let fixed_cb = own_fixed.as_ref().or(fixed_cb);
    for (index, child) in node.effective_children().iter().enumerate() {
        if child.is_text_node() || matches!(child.used_display(), Display::None) { continue; }
        path.push(index);
        let cb = match child.style.box_.position {
            Position::Absolute => Some(abs_cb.map(|(path, rect)| (path.as_slice(), *rect))),
            Position::Fixed => Some(fixed_cb.map(|owner| (owner.path, owner.rect))),
            _ => None,
        };
        match cb {
            Some(Some((cb_path, rect))) => out.push(ColumnOof { path: path.clone(), cb: cb_path.to_vec(),
                dx: child.layout.border_rect.x - rect.x, dy: child.layout.border_rect.y - rect.y,
                static_only: false, measured_spanner_wrapper: false, spanner_inline_cb: false,
                outer_inline_fixed_cb: false }),
            Some(None) => {
                let insets = &child.style.box_;
                if insets.left.is_auto() && insets.right.is_auto()
                    || insets.top.is_auto() && insets.bottom.is_auto()
                {
                    out.push(ColumnOof { path: path.clone(), cb: own.0.clone(), static_only: true,
                        measured_spanner_wrapper: false, spanner_inline_cb: false,
                        outer_inline_fixed_cb: false, dx: child.layout.border_rect.x - own.1.x,
                        dy: child.layout.border_rect.y - own.1.y });
                }
            }
            None => {}
        }
        // Nested out-of-flow boxes follow their own containing block, placed
        // first (records are in tree order).
        collect_column_oofs(child, path, abs_cb, fixed_cb, out, depth + 1, collect_nested_fixed);
        path.pop();
    }
}

/// Cross only for fixed leaves that still resolve against the outer inline.
/// A nearer filter, transform or other fixed containing block ends this walk.
fn collect_fixed_through_nested_columns(node: &WebCore, path: &mut Vec<usize>,
    owner: &FixedColumnOwner<'_>, out: &mut Vec<ColumnOof>, depth: usize) {
    if depth > 64 || crate::layout::establishes_fixed_positioned_containing_block(node) { return; }
    for (index, child) in node.effective_children().iter().enumerate() {
        if child.is_text_node() || child.used_display() == Display::None { continue; }
        path.push(index);
        if child.style.box_.position == Position::Fixed && child.top_layer_kind.is_none()
            && child.effective_children().is_empty()
        {
            out.push(ColumnOof { path: path.clone(), cb: owner.path.to_vec(),
                dx: child.layout.border_rect.x - owner.rect.x, dy: child.layout.border_rect.y - owner.rect.y,
                static_only: false, measured_spanner_wrapper: false, spanner_inline_cb: false,
                outer_inline_fixed_cb: true });
        }
        collect_fixed_through_nested_columns(child, path, owner, out, depth + 1);
        path.pop();
    }
}

fn defers_page_anchor(engine: &LayoutEngine, oof: &ColumnOof, node: &WebCore) -> bool {
    oof.static_only && engine.fragment_kind() == FragmentKind::Page
        && node.node_id != 0 && node.style.box_.position == Position::Absolute
        && super::anchor_position::defers_scroll_extent(node)
}

/// Fragment an absolute box from its resolved anchor position in the page flow.
#[inline(never)]
pub(super) fn fragment_final_page_anchor(engine: &LayoutEngine, node: &mut WebCore, column: usize,
    top: &dyn Fn(usize) -> f32, height: &dyn Fn(usize) -> f32, root_font: f32) {
    if !node.layout.line_cache.is_empty() || height(column) < MIN_SPLIT_COLUMN_HEIGHT { return; }
    let margin = node.layout.margin_rect;
    let border = node.layout.border_rect;
    let named = crate::css::page::named_page_flow(node);
    let _breaks = (!named.breaks.is_empty()).then(|| engine.enter_named_page_breaks(&named));
    let Some(split) = column_split_flow_in(node, margin.x, margin.w, root_font, root_font, engine) else { return };
    let placement = place_split_flow_caps(&split, &ColumnFlowEdges::default(), false, false,
        border.y - top(column), &|relative| height(column + relative));
    if placement.segments.len() <= 1 { return; }
    let rtl = node.style.text.direction == Direction::RTL;
    apply_split_placement_in(engine, node, &split, &placement, &ColumnBoxes {
        x: &|_| border.x, top, height, enclosing_oofs: None,
    }, column, border.x, (1, margin.w, 0.0, rtl), root_font, None);
}

struct PositionedRowContinuation {
    column_count: usize,
    height: f32,
    occupied: Vec<usize>,
}

#[derive(Clone, Copy)]
struct PositionedNestedColumns {
    height: f32,
    advance: f32,
    grid: OuterGrid,
    finite_slots: Option<usize>,
}

/// The committed columns of a nested, filled multicol are grouped by the
/// outer line. Within each group the intermediate multicol keeps its own
/// direction and gap. Use this grid only while it reproduces the actual
/// finite slot ledger.
fn positioned_nested_columns(columns: &[Rect], outer: NestedColumnRows, per_row: usize,
    advance: f32) -> Option<PositionedNestedColumns> {
    let first = columns.first()?;
    if outer.outer_kind != FragmentKind::Column || outer.grid != OuterGrid::LINE
        || per_row == 0 || columns.len() <= per_row || !first.h.is_finite()
        || first.h < MIN_SPLIT_COLUMN_HEIGHT || first.h != outer.row_h
    {
        return None;
    }
    if !columns.iter().enumerate().all(|(index, column)| {
        let x = first.x + (index / per_row) as f32 * outer.advance
            + (index % per_row) as f32 * advance;
        (column.x - x).abs() <= 0.01 && column.y == first.y && column.h == first.h
    }) {
        return None;
    }
    let grid = OuterGrid { per_row, row_inline_advance: outer.advance, ..OuterGrid::LINE };
    Some(PositionedNestedColumns { height: first.h, advance, grid, finite_slots: Some(columns.len()) })
}

/// Places each recorded out-of-flow box in the fragment of its containing
/// block that holds its offset (the fragments stacked in flow order), and
/// splits it at column ends like a column-flow block: the rest continues at
/// the top of the next columns (Chrome 154; WPT css-multicol
/// `multicol-contained-absolute`). `columns` are the column boxes in flow
/// order, overflow columns included.
fn fragment_column_oofs(engine: &LayoutEngine, target: &mut WebCore, oofs: &[ColumnOof], columns: &mut Vec<Rect>,
    overflow_advance: Option<[f32; 2]>, row_before_empty_spanners: Option<usize>,
    positioned_nested_columns: Option<PositionedNestedColumns>, metrics: (u32, f32, f32, bool),
    font_px: f32, root_font_px: f32) -> Option<PositionedRowContinuation> {
    let mut first_row_continuation: Option<PositionedRowContinuation> = None;
    let inline_overflow = overflow_advance.zip(columns.last().map(|column| column.h))
        .filter(|(_, height)| height.is_finite() && *height >= MIN_SPLIT_COLUMN_HEIGHT);
    // This pass's out-of-flow boxes rebuild their containing blocks' extra
    // transform fragments (`transformed_cb_oof_fragments`).
    for oof in oofs {
        if !oof.cb.is_empty() { child_at_mut(target, &oof.cb).layout.clear_transform_fragments(); }
    }
    let mut refreshed_offsets = Vec::new();
    for (index, oof) in oofs.iter().enumerate() {
        let anchored = (engine.fragment_kind() == FragmentKind::Column && crate::css::anchor::any_live())
            .then(|| layout_anchored_oof_in_columns(engine, target, &oofs[index..], columns,
                (font_px, root_font_px), &mut refreshed_offsets, index))
            .flatten();
        let (oof_dx, oof_dy) = refreshed_offsets.iter().find(|&&(next, _)| next == index)
            .map_or((oof.dx, oof.dy), |&(_, offset)| offset);
        let placed = match (!oof.static_only).then(|| inline_cb_in_flow(target, oof, columns)).flatten() {
            // An inline containing block split over the columns: the box is
            // laid out against that inline's rectangle in the stitched flow
            // (css-position-3 §2.1, css-break-3 §2), then fragmented. Its
            // first layout, against the inline's rectangle in column
            // coordinates (`inline_layout::layout_positioned_descendants`),
            // is discarded in that case only.
            Some(flow_cb) => {
                let parent_font = path_parent_font(target, &oof.path, font_px, root_font_px);
                let oof_node = child_at_mut(target, &oof.path);
                if let (Some(x), Some(y)) = (oof_node.layout.abs_static_x, oof_node.layout.abs_static_y)
                    && let Some(flow) = flow_rect(columns, Rect::new(x, y, 0.0, 0.0))
                {
                    oof_node.layout.abs_static_x = Some(flow.x);
                    oof_node.layout.abs_static_y = Some(flow.y);
                }
                crate::layout::layout_positioned(engine, oof_node, flow_cb, parent_font, root_font_px);
                let border = oof_node.layout.border_rect;
                Some((0, border.y - columns[0].y, border.x, 0.0))
            }
            None => None,
        };
        let placed = placed.or_else(|| {
            (anchored.is_none() && oof.outer_inline_fixed_cb)
                .then(|| layout_outer_inline_fixed_in_columns(engine, target, oof, columns, (font_px, root_font_px)))
                .flatten()
        });
        let inline_cb = placed.is_some();
        let auto_spanner = if anchored.is_none() && !inline_cb && oof.measured_spanner_wrapper {
            layout_bottom_inset_after_auto_spanner(engine, target, oof, columns, (font_px, root_font_px))
        } else { None };
        let after_spanner = oof.measured_spanner_wrapper.then(|| {
            let child = child_at(target, &oof.path);
            if !child.style.box_.top.is_auto() || !child.style.box_.bottom.is_auto() { return None; }
            let layout = &child.layout;
            let (x, y) = (layout.abs_static_x?, layout.abs_static_y?);
            let probe_x = if layout.abs_static_x_is_right_edge { x - 0.5 } else { x + 0.5 };
            let covers_inline = |column: &Rect| probe_x >= column.x && probe_x < column.right();
            let slot = columns.iter().position(|column| covers_inline(column)
                && y >= column.y - 0.5 && y < column.bottom())
                .or_else(|| columns.iter().position(|column| covers_inline(column)
                    && y >= column.y - 0.5 && y <= column.bottom() + 0.5))?;
            let column = columns[slot];
            Some((slot, y - column.y + layout.resolved_margin_top, column.x + oof_dx, 0.0))
        }).flatten();
        let (start_column, local, base_x, rel_dy) = match anchored.or(placed).or(auto_spanner).or(after_spanner) {
            Some(placed) => placed,
            None => {
                // The containing block's fragments carry the relative
                // offsets of it and its ancestors in the flow, which apply
                // after fragmentation (css-break-3 §5): the box is placed
                // in the unshifted fragments, then moved by them (Chrome
                // 157; WPT css-break `out-of-flow-in-multicolumn-042`).
                let (rel_dx, rel_dy) = path_relative_offset(engine, target, &oof.cb, font_px, root_font_px);
                let cb = child_at(target, &oof.cb);
                let fragments: Vec<Rect> = if cb.layout.box_fragments.len() >= 2 && fragmentable_display(cb) {
                    cb.layout.box_fragments.clone()
                } else { vec![cb.layout.border_rect] };
                let mut consumed = 0.0;
                let mut k = 0;
                while k + 1 < fragments.len() && oof_dy >= consumed + fragments[k].h {
                    consumed += fragments[k].h;
                    k += 1;
                }
                let fragment = fragments[k];
                let (unshifted_x, unshifted_y) = (fragment.x - rel_dx, fragment.y - rel_dy);
                let probe_x = unshifted_x + 0.5;
                let Some(column) = columns.iter().position(|c| probe_x >= c.x && probe_x < c.right()
                    && unshifted_y >= c.y - 0.5 && unshifted_y <= c.bottom() + 0.5) else { continue; };
                (column, unshifted_y + oof_dy - consumed - columns[column].y, fragment.x + oof_dx, rel_dy)
            }
        };
        let mut source_row = row_before_empty_spanners.filter(|_| overflow_advance.is_some()
            && anchored.is_none() && !inline_cb && !oof.static_only).and_then(|end| {
            let cb = child_at(target, &oof.cb);
            let child = child_at(target, &oof.path);
            let style = &child.style.box_;
            if cb.used_display() != Display::Block || cb.style.box_.position != Position::Relative
                || cb.style.has_transform() || !cb.style.box_.height.is_auto() || cb.layout.border_rect.h != 0.0
                || !cb.layout.box_fragments.is_empty() || style.position != Position::Absolute
                || style.top.is_auto() || !style.bottom.is_auto()
            {
                return None;
            }
            let row = columns.get(..end)?;
            let remaining: f32 = row.get(start_column..)?.iter().map(|column| column.h).sum();
            (remaining.is_finite() && remaining >= MIN_SPLIT_COLUMN_HEIGHT && local >= remaining)
                .then(|| row.to_vec())
        });
        // This box starts beyond its source row. Use the usual inline
        // overflow append and split against that row's capacity alone.
        let inline_overflow = source_row.as_ref().and_then(|row| overflow_advance.zip(row.last().map(|c| c.h)))
            .or(inline_overflow);
        let continued_row_start = row_before_empty_spanners.filter(|_| source_row.is_some());
        let columns = source_row.as_mut().unwrap_or(&mut *columns);
        let mut column = start_column;
        let mut local = local;
        #[cfg(test)]
        let trace = std::env::var_os("WC_MC_TRACE_OOF_COLUMNS").is_some();
        #[cfg(test)]
        if trace {
            eprintln!("OOF start path={:?} owner={:?} slot={column} local={local} base_x={base_x} cap={}",
                oof.path, oof.cb, columns[column].h);
        }
        // Past the end of the containing block's last fragment, the offset
        // runs on through the following columns. An empty box at a column
        // end stays there (WPT css-break `block-end-aligned-abspos-nested`),
        // and so does a static position, which does not fragment (WPT
        // css-multicol `fixed-in-multicol-with-transform-container`).
        let stays = oof.static_only || child_at(target, &oof.path).layout.border_rect.h <= 0.0;
        // Above the column top, the offset runs back through the earlier
        // columns of the flow (Chrome 157: an abspos 400px above a containing
        // block that starts the fifth column starts the first; WPT css-break
        // `out-of-flow-in-multicolumn-024`).
        while !oof.static_only && local < -0.01 && column > 0
            && columns[column - 1].h >= MIN_SPLIT_COLUMN_HEIGHT && columns[column - 1].h.is_finite()
        {
            column -= 1;
            local += columns[column].h;
        }
        while (local > columns[column].h || local >= columns[column].h && !stays)
            && columns[column].h >= MIN_SPLIT_COLUMN_HEIGHT
        {
            if column + 1 == columns.len() {
                let Some((advance, height)) = inline_overflow else { break; };
                let additional = if stays { ((local - height) / height).ceil() } else { (local / height).floor() };
                let needed = columns.len().saturating_add(additional.max(1.0) as usize).min(MAX_FLOW_COLUMNS);
                append_inline_overflow_columns(columns, advance, needed);
                if column + 1 == columns.len() { break; }
            }
            local -= columns[column].h;
            column += 1;
        }
        // Moved on to a later column, it moves by that column's offset.
        let x = base_x + columns[column].x - columns[start_column].x;
        let y = columns[column].y + local + rel_dy;
        #[cfg(test)]
        if trace {
            eprintln!("OOF final slot={column} local={local} xy=({x},{y}) cap={}", columns[column].h);
        }
        let oof_node = child_at_mut(target, &oof.path);
        let before = oof_node.layout.border_rect;
        if oof.static_only {
            if engine.fragment_kind() != FragmentKind::Page {
                let insets = &oof_node.style.box_;
                let dx = if insets.left.is_auto() && insets.right.is_auto() { x - before.x } else { 0.0 };
                let dy = if insets.top.is_auto() && insets.bottom.is_auto() { y - before.y } else { 0.0 };
                shift_rects(oof_node, dx, dy);
                translate_static_position(oof_node, dx, dy);
                continue;
            }
        }
        if defers_page_anchor(engine, oof, oof_node) {
            let (dx, dy) = (x - before.x, y - before.y);
            shift_rects(oof_node, dx, dy);
            translate_static_position(oof_node, dx, dy);
            clear_split_fragments(oof_node);
            engine.page_deferred_anchors.borrow_mut().push(oof_node.node_id);
            continue;
        }
        let has_lines = !oof_node.layout.line_cache.is_empty();
        let split_column_lines = has_lines && engine.fragment_kind() == FragmentKind::Column
            && oof_node.style.box_.position == Position::Absolute;
        let split = if (!has_lines || split_column_lines) && columns[column].h >= MIN_SPLIT_COLUMN_HEIGHT {
            // Absolutely positioned content fragments in its own flow.
            // Its named sibling breaks do not propagate to the main flow.
            let named = (engine.fragment_kind() == FragmentKind::Page
                && oof_node.style.box_.position == Position::Absolute)
                .then(|| crate::css::page::named_page_flow(oof_node));
            let _breaks_scope = named.as_ref().filter(|names| !names.breaks.is_empty())
                .map(|names| engine.enter_named_page_breaks(names));
            let margin = oof_node.layout.margin_rect;
            let split = column_split_flow_in(oof_node, margin.x, margin.w, font_px, root_font_px, engine);
            #[cfg(test)]
            if trace {
                eprintln!("OOF split wrapped candidate={} local={local} inline_overflow={inline_overflow:?}",
                    split.is_some());
            }
            // A nested multicol at the start of this positioned box uses
            // the actual outer slot height, as in normal flow. Its initial
            // unbounded layout may not contain a breakable piece yet.
            if engine.fragment_kind() == FragmentKind::Column && local.abs() <= 0.01
                && let Some(nested) = inline_overflow.map(|(advance, _)| PositionedNestedColumns {
                    height: columns[column].h, advance: advance[0], grid: OuterGrid::LINE, finite_slots: None,
                }).or_else(|| (column == 0).then_some(positioned_nested_columns).flatten())
            {
                split_positioned_wrapped_multicol(engine, oof_node, split, nested, font_px, root_font_px)
            } else {
                split
            }
        } else { None };
        if oof.static_only && engine.fragment_kind() == FragmentKind::Page
            && let Some(split) = split.as_ref()
        {
            let pages = engine.page_areas.borrow().clone();
            let default_height = columns.first().map_or(0.0, |rect| rect.h);
            let cap = |offset: usize| columns.get(column + offset).map_or_else(
                || pages.as_ref().map_or(default_height, |areas| areas.height(column + offset)),
                |rect| rect.h);
            let end = place_split_flow_caps(split, &ColumnFlowEdges::default(), false, false, local, &cap)
                .end_column;
            let needed = column + end + 1;
            if needed > columns.len() {
                let first = columns[0];
                for page in columns.len()..needed {
                    let (top, height) = pages.as_ref().map_or_else(
                        || (first.y + page as f32 * first.h, first.h),
                        |areas| (first.y + areas.top(page), areas.height(page)));
                    columns.push(Rect::new(first.x, top, first.w, height));
                }
            }
        }
        // A continuation can reach further than its starting offset.
        // Plan on the tail column's height, then publish only the slots
        // the placement actually reaches.
        let cap = |c: usize| columns.get(column + c).map_or_else(
            || inline_overflow.filter(|_| column + c < MAX_FLOW_COLUMNS).map_or(f32::INFINITY, |(_, height)| height),
            |rect| rect.h);
        let placement = split.as_ref().map(|split| place_split_flow_caps(split, &ColumnFlowEdges::default(),
            false, false, local, &cap));
        if let (Some((advance, _)), Some(placement)) = (inline_overflow, placement.as_ref()) {
            let needed = (column + placement.end_column + 1).min(MAX_FLOW_COLUMNS + 1);
            append_inline_overflow_columns(columns, advance, needed);
        }
        match (split, placement) {
            (Some(split), Some(placement)) if placement.segments.len() > 1 => {
                let pass_x = columns[column].x - x + oof_node.layout.border_rect.x;
                let column_x = |k: usize| columns.get(k).map_or(f32::NAN, |rect| rect.x);
                let column_top = |k: usize| columns.get(k).map_or(f32::NAN, |rect| rect.y);
                let column_h = |k: usize| columns.get(k).map_or(f32::INFINITY, |rect| rect.h);
                let enclosing_oofs = EnclosingColumnOofs { items: &oofs[index + 1..], item_path: &oof.path };
                apply_split_placement_in(engine, oof_node, &split, &placement, &ColumnBoxes {
                    x: &column_x, top: &column_top, height: &column_h,
                    enclosing_oofs: split_column_lines.then_some(&enclosing_oofs),
                }, column, pass_x, metrics, root_font_px, None);
                if rel_dy != 0.0 { shift_rects(oof_node, 0.0, rel_dy); }
            }
            _ => {
                shift_rects(oof_node, x - before.x, y - before.y);
                clear_split_fragments(oof_node);
            }
        }
        // A later positioned relayout starts from the static position: it
        // moves with the box.
        let after = oof_node.layout.border_rect;
        translate_static_position(oof_node, after.x - before.x, after.y - before.y);
        if let Some(start) = continued_row_start && columns.len() > start {
            // Publish only this box's occupied continuation slots. Sharing the
            // placement list would let a later box select the wrong row.
            let continued = first_row_continuation.get_or_insert_with(|| PositionedRowContinuation {
                column_count: columns.len(), height: columns[start].h, occupied: Vec::new(),
            });
            continued.column_count = continued.column_count.max(columns.len());
            let layout = &oof_node.layout;
            let pieces = if layout.box_fragments.is_empty() { std::slice::from_ref(&layout.border_rect) }
                else { layout.box_fragments.as_slice() };
            continued.occupied.extend(columns.iter().enumerate().skip(start).filter_map(|(slot, column)| {
                pieces.iter().any(|piece| occupies_multicol_slot(piece, column)).then_some(slot)
            }));
        }
        if !inline_cb { transformed_cb_oof_fragments(target, oof, columns); }
    }
    // The boxes between the target and each moved box measured their
    // scrollable overflow with it unfragmented (an abspos 800px down in an
    // empty nested multicol made the page scroll; WPT css-break
    // `out-of-flow-in-multicolumn-021`): measure it again, innermost first.
    let mut ancestors: Vec<&[usize]> = oofs.iter()
        .flat_map(|oof| (1..oof.path.len()).map(move |len| &oof.path[..len])).collect();
    ancestors.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    ancestors.dedup();
    for path in ancestors {
        let node = child_at_mut(target, path);
        // The final overflow fold reads a fragmented inline's current
        // descendants and uses its published physical height as the floor.
        // An ordinary refresh would replace that floor with the backing box.
        if node.layout.inline_wrapper_has_column_fragments() { continue; }
        let content = node.layout.content_rect;
        crate::layout::update_scroll_extents_from_children(engine, node, content.x, content.y, content.w, content.h);
    }
    first_row_continuation
}

/// Once the in-flow pieces are final, refresh the anchored box and the
/// direct absolute offsets measured against its previous height.
#[inline(never)]
fn layout_anchored_oof_in_columns(engine: &LayoutEngine, target: &mut WebCore, oofs: &[ColumnOof],
    columns: &[Rect], fonts: (f32, f32), offsets: &mut Vec<(usize, (f32, f32))>,
    index: usize) -> Option<(usize, f32, f32, f32)> {
    use super::anchor_position;
    let oof = &oofs[0];
    let node = child_at(target, &oof.path);
    let cb = child_at(target, &oof.cb);
    if oof.static_only || node.style.box_.position != Position::Absolute
        || !anchor_position::uses_anchor_positioning(&node.style)
        || node.style.text.writing_mode != WritingMode::HorizontalTB
        || node.style.has_transform() || cb.style.has_transform()
        || cb.layout.box_fragments.len() < 2 || cb.used_display() != Display::Block
        || cb.style.rare().box_decoration_break == BoxDecorationBreak::Clone
        || !columns.iter().all(|column| column.h.is_finite())
        || path_relative_offset(engine, target, &oof.cb, fonts.0, fonts.1) != (0.0, 0.0)
    {
        return None;
    }
    let descendants = oofs[1..].iter().take_while(|descendant| descendant.path.starts_with(&oof.path));
    if !descendants.clone().all(|descendant| descendant.cb == oof.path
        && descendant.path.len() == oof.path.len() + 1
        && child_at(target, &descendant.path).style.box_.position == Position::Absolute)
    {
        return None;
    }
    let (_, containing) = stitched_column_containing_rects(&cb.layout, columns)?;
    let cb_font = path_parent_font(target, &oof.cb, fonts.0, fonts.1);
    let cb_font = cb.style.font_size_px(cb_font, fonts.1);
    let query = anchor_position::column_flow_anchor_table(engine, cb, containing, columns, node.node_id, cb_font)?;
    let node_font = path_parent_font(target, &oof.path, fonts.0, fonts.1);
    let node = child_at_mut(target, &oof.path);
    anchor_position::layout_column_flow_query(engine, node, query, (node_font, fonts.1));
    let border = node.layout.border_rect;
    for (offset, descendant) in descendants.enumerate() {
        let child = child_at(target, &descendant.path).layout.border_rect;
        offsets.push((index + 1 + offset, (child.x - border.x, child.y - border.y)));
    }
    Some((0, border.y - columns[0].y, border.x, 0.0))
}

/// The outer inline keeps its fixed containing block through nested columns.
/// Resolve its origin and the descendant's static point in the same flow.
#[inline(never)]
fn layout_outer_inline_fixed_in_columns(engine: &LayoutEngine, target: &mut WebCore,
    oof: &ColumnOof, columns: &[Rect], fonts: (f32, f32)) -> Option<(usize, f32, f32, f32)>
{
    let cb = child_at(target, &oof.cb);
    let owner = cb.node_id;
    let padding = cb.layout.padding_rect;
    let origin = flow_rect(columns, Rect::new(padding.x, padding.y, 0.0, 0.0))?;
    let cb = Rect::new(origin.x, origin.y, padding.w, padding.h);
    let font = path_parent_font(target, &oof.path, fonts.0, fonts.1);
    let node = child_at_mut(target, &oof.path);
    let style = &node.style.box_;
    if style.left.is_auto() && style.right.is_auto() || style.top.is_auto() && style.bottom.is_auto() {
        let layout = &mut node.layout;
        let bias = if layout.abs_static_x_is_right_edge { 0.01 } else { 0.0 };
        let point = flow_rect(columns, Rect::new(layout.abs_static_x? - bias, layout.abs_static_y?, 0.0, 0.0))?;
        layout.abs_static_x = Some(point.x + bias);
        layout.abs_static_y = Some(point.y);
    }
    let previous_cb = engine.fixed_cb.replace(cb);
    let previous_owner = engine.fixed_cb_owner.replace(Some(owner));
    crate::layout::layout_positioned_static(engine, node, cb, font, fonts.1, None, None);
    engine.fixed_cb.set(previous_cb);
    engine.fixed_cb_owner.set(previous_owner);
    let border = node.layout.border_rect;
    Some((0, border.y - columns[0].y, border.x, 0.0))
}

/// Lay out a bottom-inset child against the stitched padding box of its
/// auto-height relative wrapper after the wrapper's pieces are published.
#[inline(never)]
fn layout_bottom_inset_after_auto_spanner(engine: &LayoutEngine, target: &mut WebCore,
    oof: &ColumnOof, columns: &[Rect], fonts: (f32, f32)) -> Option<(usize, f32, f32, f32)>
{
    let cb = child_at(target, &oof.cb);
    let node = child_at(target, &oof.path);
    let style = &node.style.box_;
    if !cb.style.box_.height.is_auto() || !style.top.is_auto() || style.bottom.is_auto() {
        return None;
    }
    let (border, padding) = stitched_column_containing_rects(&cb.layout, columns)?;
    let font = path_parent_font(target, &oof.path, fonts.0, fonts.1);
    let node = child_at_mut(target, &oof.path);
    let layout = &mut node.layout;
    let static_x = if layout.abs_static_x_is_right_edge {
        layout.abs_static_x = Some(border.x + oof.dx + layout.border_rect.w + layout.resolved_margin_right);
        None
    } else {
        Some(border.x + oof.dx - layout.resolved_margin_left)
    };
    crate::layout::layout_positioned_static(engine, node, padding, font, fonts.1, static_x, None);
    let border = node.layout.border_rect;
    Some((0, border.y - columns[0].y, border.x, 0.0))
}

fn append_inline_overflow_columns(columns: &mut Vec<Rect>, advance: [f32; 2], needed: usize) {
    let Some(&last) = columns.last() else { return; };
    let additional = needed.saturating_sub(columns.len());
    columns.extend((1..=additional).map(|offset| {
        let offset = offset as f32;
        Rect::new(last.x + advance[0] * offset, last.y + advance[1] * offset, last.w, last.h)
    }));
}

/// A 2D-transformed containing block turns each of its fragments around
/// that fragment's own origin (css-break-3 §5). An out-of-flow descendant
/// that reaches columns the block has no fragment in gets a transform
/// fragment there (`LayoutBox::transform_fragments`): it spans the
/// descendant's part in that column, and its reference box is empty at that
/// part's top, so the part turns around it (WPT css-break `transform-009`,
/// `-012`, `-013`: "the block-size of the non-existing fragment is 0"; Chrome
/// 157). The block's own fragments and client rects stay as they are.
#[inline(never)]
fn transformed_cb_oof_fragments(target: &mut WebCore, oof: &ColumnOof, columns: &[Rect]) {
    let cb = child_at(target, &oof.cb);
    if oof.cb.is_empty() || !cb.style.has_transform() || transform_keeps_whole(cb) || !fragmentable_display(cb)
        || cb.used_display() == Display::Table || cb.style.text.writing_mode != WritingMode::HorizontalTB
    {
        return;
    }
    let column_of = |rect: &Rect| {
        let probe_x = rect.x + 0.5f32.min(rect.w / 2.0);
        let covers_inline = |column: &Rect| probe_x >= column.x && probe_x < column.right();
        columns.iter().position(|c| covers_inline(c) && rect.y >= c.y && rect.y < c.bottom())
            .or_else(|| columns.iter().position(|c| covers_inline(c)
                && rect.y >= c.y - 0.5 && rect.y <= c.bottom() + 0.5))
    };
    let mut fragments: Vec<Rect> = if !cb.layout.transform_fragments().is_empty() {
        cb.layout.transform_fragments().to_vec()
    } else if cb.layout.box_fragments.len() >= 2 { cb.layout.box_fragments.clone() }
        else { vec![cb.layout.border_rect] };
    let Some(anchor_column) = column_of(&fragments[0]) else { return };
    let anchor = fragments[0];
    let mut taken: Vec<usize> = fragments.iter().filter_map(|rect| column_of(rect)).collect();
    let node = child_at(target, &oof.path);
    let reach: Vec<Rect> = if node.layout.box_fragments.len() >= 2 { node.layout.box_fragments.clone() }
        else { vec![node.layout.border_rect] };
    let before = fragments.len();
    for rect in reach {
        let Some(column) = column_of(&rect) else { continue };
        if taken.contains(&column) { continue; }
        taken.push(column);
        let x = anchor.x + columns[column].x - columns[anchor_column].x;
        fragments.push(Rect::new(x, rect.y, anchor.w, rect.h.max(0.0)));
    }
    if fragments.len() == before || fragments.len() > u16::MAX as usize { return; }
    child_at_mut(target, &oof.cb).layout.set_transform_fragments(fragments);
}

/// The out-of-flow boxes of an inline-only multicol flow (`inline_layout`
/// fragments its lines over the columns) whose containing block is a
/// positioned inline split over the columns: laid out against that inline's
/// rectangle in the stitched flow, then fragmented (`fragment_column_oofs`;
/// WPT css-position `position-absolute-in-inline-007a`, `-009`, `-011`).
pub(crate) fn fragment_inline_column_oofs(engine: &LayoutEngine, node: &mut WebCore, font_px: f32,
    root_font_px: f32, outer_oof_paths: &[Box<[usize]>]) {
    let Some(geometry) = node.layout.multicol.as_deref() else { return };
    if node.style.text.writing_mode != WritingMode::HorizontalTB || geometry.rows.is_empty() { return; }
    let content = node.layout.content_rect;
    let first = geometry.rows[0].first_column;
    let balance = node.style.layout.column_fill != ColumnFill::Auto;
    let mut columns: Vec<Rect> = Vec::new();
    for row in geometry.rows.iter() {
        let used = row.occupied_columns.iter().map(|range| range.end).max().unwrap_or(0).max(row.column_count);
        let top = content.y + row.first_column.y;
        // A balanced row's fragmentainers are as tall as its tallest column
        // of lines, not the content box the row publishes (WPT css-position
        // `position-absolute-in-inline-011`: three 40px columns in a 60px
        // container).
        let lines_height = balance.then(|| row.line_ranges.as_deref()).flatten().and_then(|ranges|
            ranges.iter().filter_map(|range| node.layout.line_cache.get(range.end.checked_sub(1)?))
                .map(|line| line.y + line.height - top).reduce(f32::max));
        let height = lines_height.map_or(row.first_column.h, |h| h.min(row.first_column.h));
        for k in 0..used {
            columns.push(Rect::new(content.x + row.first_column.x + k as f32 * row.column_advance[0],
                top + k as f32 * row.column_advance[1], row.first_column.w, height));
        }
    }
    if columns.iter().any(|column| !column.h.is_finite() || column.h <= 0.0) { return; }
    let metrics = (geometry.nominal_column_count, first.w,
        (geometry.rows[0].column_advance[0].abs() - first.w).max(0.0),
        node.style.text.direction == Direction::RTL);
    let mut oofs = Vec::new();
    collect_column_oofs(node, &mut Vec::new(), None, None, &mut oofs, 0, false);
    oofs.retain(|oof| !oof.static_only && !oof.cb.is_empty()
        && child_at(node, &oof.cb).used_display() == Display::Inline
        && !outer_oof_paths.iter().any(|path| path.as_ref() == oof.path.as_slice()));
    if !oofs.is_empty() {
        let overflow_advance = geometry.rows.last().map(|row| row.column_advance);
        let _ = fragment_column_oofs(engine, node, &oofs, &mut columns, overflow_advance, None, None,
            metrics, font_px, root_font_px);
    }
}

/// `rect` (in a column of `columns`) moved into the stitched flow: the
/// columns stacked below the first one, each starting where the previous
/// one's height ends.
pub(super) fn flow_rect(columns: &[Rect], rect: Rect) -> Option<Rect> {
    // A line's inline box may reach above or below its column (a content
    // area taller than the line): its middle picks the column.
    let probe_x = rect.x + 0.5f32.min(rect.w / 2.0);
    let probe_y = rect.y + rect.h / 2.0;
    let column = columns.iter().position(|c| probe_x >= c.x && probe_x < c.right()
        && probe_y >= c.y - 0.5 && probe_y < c.bottom() + 0.5)?;
    let before: f32 = columns[..column].iter().map(|c| c.h).sum();
    before.is_finite().then(|| Rect::new(rect.x - columns[column].x + columns[0].x,
        columns[0].y + before + rect.y - columns[column].y, rect.w, rect.h))
}

/// The full border and padding rectangles of a containing block whose
/// pieces form a single uninterrupted box when the columns are stitched.
fn stitched_column_containing_rects(layout: &LayoutBox, columns: &[Rect]) -> Option<(Rect, Rect)> {
    let mut pieces = layout.box_fragments.iter();
    let mut border = flow_rect(columns, *pieces.next()?)?;
    for &piece in pieces {
        let next = flow_rect(columns, piece)?;
        if (next.x - border.x).abs() > 0.01 || (next.w - border.w).abs() > 0.01
            || (next.y - border.bottom()).abs() > 0.01
        {
            return None;
        }
        border.h = next.bottom() - border.y;
    }
    let left = layout.resolved_border_left;
    let right = layout.resolved_border_right;
    let top = layout.resolved_border_top;
    let bottom = layout.resolved_border_bottom;
    let padding = Rect::new(border.x + left, border.y + top,
        (border.w - left - right).max(0.0), (border.h - top - bottom).max(0.0));
    Some((border, padding))
}

/// The containing block `oof` gets from a positioned inline split over more
/// than one column (WPT css-position `position-absolute-in-inline-007a`):
/// the inline's rectangle (`inline_containing_rect`, first fragment's start
/// to last fragment's end) taken from its line fragments moved into the
/// stitched flow (`flow_rect`).
fn inline_cb_in_flow(target: &mut WebCore, oof: &ColumnOof, columns: &[Rect]) -> Option<Rect> {
    let cb = child_at_mut(target, &oof.cb);
    if cb.used_display() != Display::Inline || cb.style.text.writing_mode != WritingMode::HorizontalTB
        || cb.layout.box_fragments.len() < 2 || columns.is_empty()
    {
        return None;
    }
    let flow: Vec<Rect> = cb.layout.box_fragments.iter().map(|rect| flow_rect(columns, *rect))
        .collect::<Option<_>>()?;
    // Ordinary inline layout already used this rectangle when the
    // fragments coincide. A normalized spanner run still needs the inline.
    if !oof.spanner_inline_cb && flow.iter().zip(cb.layout.box_fragments.iter())
        .all(|(moved, rect)| (moved.x - rect.x).abs() < 0.01 && (moved.y - rect.y).abs() < 0.01)
    {
        return None;
    }
    let saved = std::mem::replace(&mut cb.layout.box_fragments, flow);
    let rect = super::inline_layout::inline_containing_rect(cb);
    cb.layout.box_fragments = saved;
    Some(rect)
}

/// The relative offsets (css-position-3 §3.1) that the box at `path` below
/// column-flow target `target` and its ancestors below `target` carry,
/// summed. Block offsets with percentage insets stay in the flow
/// (`flow_relative_dy`) and are left out.
fn path_relative_offset(engine: &LayoutEngine, target: &WebCore, path: &[usize], font_px: f32,
    root_font_px: f32) -> (f32, f32) {
    let (mut dx, mut dy) = (0.0, 0.0);
    let mut node = target;
    let mut font = font_px;
    for &index in path {
        let Some(child) = node.effective_children().get(index) else { break };
        let own_font = child.style.font_size_px(font, root_font_px);
        if child.style.box_.position == Position::Relative {
            let rtl = node.style.text.direction == Direction::RTL;
            let (x, y) = relative_offset_in(engine, child, own_font, node.layout.content_rect.w, None, rtl,
                root_font_px);
            dx += x;
            if !child.style.box_.top.has_percentage() && !child.style.box_.bottom.has_percentage() { dy += y; }
        }
        node = child;
        font = own_font;
    }
    (dx, dy)
}

/// The font size of the parent of the box at `path` below `target`, whose
/// own font size is `font_px`.
fn path_parent_font(target: &WebCore, path: &[usize], font_px: f32, root_font_px: f32) -> f32 {
    let mut node = target;
    let mut font = font_px;
    for &index in &path[..path.len().saturating_sub(1)] {
        let Some(child) = node.effective_children().get(index) else { break };
        node = child;
        font = node.style.font_size_px(font, root_font_px);
    }
    font
}

fn translate_static_position(node: &mut WebCore, dx: f32, dy: f32) {
    if let Some(x) = &mut node.layout.abs_static_x { *x += dx; }
    if let Some(y) = &mut node.layout.abs_static_y { *y += dy; }
}

/// Out-of-flow children whose containing block is `node` or inside it are
/// laid out in its unfragmented coordinates and fragmented after the column flow
/// (`fragment_column_oofs`), so they do not keep `node` whole.
/// Those whose containing block is outside follow it at their static
/// position only, also after the column flow.
fn oof_child_follows(_node: &WebCore, _child: &WebCore) -> bool {
    true
}

/// Minimum fitting height for the current atomic-child fragmentation model.
/// The feasible upper bound is retained throughout the search, avoiding a
/// rounded-down budget that would move an extra item into the final column.
/// `column-span: all` only affects in-flow block-level boxes (css-multicol-1
/// §6.1); a floated or out-of-flow box with it stays in the column flow.
pub(super) fn is_column_spanner(child: &WebCore) -> bool {
    // css-multicol-1 §6.1: `column-span` applies to in-flow block-level
    // elements only; an inline-block stays in its column (WPT
    // `inline-block-and-column-span-all`).
    child.style.layout.column_span_all && child.style.box_.float == Float::None
        && child.style.is_block_level()
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
}

/// One column box of a published segment, for the fragments of the
/// wrappers a multicol container sees through.
#[derive(Clone, Copy, Debug)]
struct ColumnRecord {
    x: f32,
    /// Relative to the container's content top.
    top: f32,
    height: f32,
    /// Content end below `top`.
    end: f32,
    /// A forced break ended the column: its fragment ends with its content.
    forced: bool,
}

/// Whether overflow columns wrap into new rows (css-multicol-2 §4.2):
/// `wrap`, or `auto` with a non-auto `column-height`.
pub(crate) fn column_wrap_applies(style: &ComputedStyle) -> bool {
    match style.layout.column_wrap {
        crate::types::ColumnWrap::Wrap => true,
        crate::types::ColumnWrap::Nowrap => false,
        crate::types::ColumnWrap::Auto => !style.layout.column_height.is_auto(),
    }
}

/// Column boxes of one column-flow segment (the run between spanners).
/// Without wrapping every column shares the segment's top and height and
/// overflow columns continue in the inline direction. With
/// `column-wrap: wrap` (css-multicol-2 §4.2) column `k` is column `k % n`
/// of row `k / n`. With a definite row height the rows lie on a fixed
/// pitch (row height plus `row-gap`) from the container's content top, and
/// a segment that starts after a spanner may begin inside a row, using
/// what is left of it (Chrome 154). Without one, rows wrap only at forced
/// breaks and each is as tall as its content.
#[derive(Clone, Debug)]
struct ColumnSlots {
    n: usize,
    wrap: bool,
    /// Rows on a fixed pitch (a definite row height).
    fixed: bool,
    /// Segment top, relative to the container's content top.
    top: f32,
    /// The height of the segment's first row from `top` (all columns
    /// without wrapping), and of a whole row.
    first_h: f32,
    row_h: f32,
    row_gap: f32,
    /// Top of the segment's second row.
    next_top: f32,
    /// Columns from this one (the segment's last row) are balanced to `last_h`.
    last_from: usize,
    last_h: f32,
    /// Without fixed rows: tops of the rows after the first, as they open.
    open_tops: Vec<f32>,
    /// With fixed rows: where the row grid starts (rows lie at
    /// `phase + k * pitch`); negative when the first row is shorter, as in
    /// a nested container cut by an outer fragmentainer.
    phase: f32,
    /// The column height comes from a definite container height (not from
    /// balancing), so a zero height still takes 1px per column (`cap`).
    progress: bool,
    /// With fixed rows in an outer column flow that keeps them whole
    /// (`own_rows` in `layout_columns`): the outer columns' grid in this
    /// container's stacked coordinates, the first `.0` tall below the
    /// content top and later ones `.1`. Rows then lie on that grid, not on
    /// a fixed pitch (`next_row_top`).
    outer: Option<(f32, f32)>,
    /// With fixed rows that an outer column flow cuts (`NestedColumnRows`
    /// without own rows): the rows are its rows, which need not all be
    /// `row_h` tall (an outer `column-wrap` container's balanced last row).
    nested: Option<NestedColumnRows>,
    /// With `nested`: the container's own `column-height` rows, taller than
    /// an outer column, starting at `own_top`. Each is cut into the outer
    /// columns it crosses, and the next starts at the outer column after
    /// the one where it ends (Chrome 157; WPT `column-height-025`).
    own_h: Option<f32>,
    own_top: f32,
    /// With `nested`: the row holding the container's own definite end.
    /// It is the last: columns past it are its overflow columns
    /// (css-multicol-1 §8.1), not further rows.
    last_row: usize,
    /// The page flow's pages when their areas differ (`paged::PageAreas`):
    /// fixed rows of each page's own height, one after the other
    /// (css-break-3 §4: fragmentainers of varying size).
    pages: Option<std::sync::Arc<crate::layout::paged::PageAreas>>,
}

impl ColumnSlots {
    fn uniform(top: f32, height: f32) -> Self {
        ColumnSlots { n: 1, wrap: false, fixed: false, top, first_h: height, row_h: height, row_gap: 0.0,
            next_top: top, last_from: usize::MAX, last_h: height, open_tops: Vec::new(), phase: 0.0,
            progress: false, outer: None, nested: None, own_h: None, own_top: 0.0, last_row: usize::MAX,
            pages: None }
    }
    /// With fixed rows: the height of the grid row starting at `start`.
    fn grid_h(&self, start: f32) -> f32 {
        if let Some(pages) = &self.pages { return pages.height(pages.page_at(start)); }
        let Some(rows) = self.nested else { return self.row_h };
        let height = rows.grid_height(rows.row_at(start));
        match self.own_h {
            Some(own) if own > 0.0 => {
                // End of the own row holding `start` (one at least
                // `MIN_SPLIT_COLUMN_HEIGHT` on: every row advances).
                let mut end = self.own_top + own;
                for _ in 0..10_000 {
                    if start < end - 0.01 { break; }
                    let at = rows.row_at(end);
                    let next = if (rows.row_start(at) - end).abs() <= 0.01 { end }
                        else { rows.row_start(at + 1).max(end + MIN_SPLIT_COLUMN_HEIGHT) };
                    end = next + own;
                }
                height.min((end - start).max(0.0))
            }
            _ => height,
        }
    }
    fn pitch(&self) -> f32 { self.row_h + self.row_gap }
    /// Row of column `k` within the segment.
    fn row(&self, k: usize) -> usize { if self.wrap { (k / self.n).min(self.last_row) } else { 0 } }
    /// Column of `k` within its row.
    fn index(&self, k: usize) -> usize {
        if !self.wrap { k } else if k / self.n >= self.last_row { k - self.last_row * self.n } else { k % self.n }
    }
    /// The column box height of `k` before balancing.
    fn full(&self, k: usize) -> f32 {
        if self.wrap && self.row(k) > 0 {
            if self.fixed && (self.nested.is_some() || self.pages.is_some()) { self.grid_h(self.top(k)) }
            else { self.row_h }
        } else { self.first_h }
    }
    /// The column box height of `k`.
    fn height(&self, k: usize) -> f32 {
        let full = self.full(k);
        if k >= self.last_from { self.last_h.min(full) } else { full }
    }
    /// The height the flow may fill in column `k`. A fragmentainer always
    /// takes some content (css-break-3 §4.4, progress), so rows and columns
    /// of a definite height progress even at zero height: a 10px block in a
    /// zero-height ten-column container is ten 1px slices (Chrome; WPT
    /// `multicol-zero-height-001`). Balanced heights are left alone.
    fn cap(&self, k: usize) -> f32 {
        let height = self.height(k);
        if self.wrap || self.progress { height.max(MIN_SPLIT_COLUMN_HEIGHT) } else { height }
    }
    /// Top of column `k`, relative to the container's content top.
    fn top(&self, k: usize) -> f32 {
        let row = self.row(k);
        if row == 0 { return self.top; }
        if self.fixed {
            if let Some(pages) = &self.pages { return pages.top(pages.page_at(self.top) + row); }
            if self.outer.is_none() && self.nested.is_none() {
                return self.next_top + (row - 1) as f32 * self.pitch();
            }
            let mut top = self.next_top;
            for _ in 1..row { top = self.next_row_top(top); }
            return top;
        }
        match self.open_tops.get(row - 1) {
            Some(&top) => top,
            None => self.open_tops.last().copied().unwrap_or(self.top)
                + (row - self.open_tops.len()) as f32 * self.pitch(),
        }
    }
    /// Without fixed rows: opens the rows up to the one holding `k`, each
    /// below the tallest column content of the previous one.
    fn open_rows(&mut self, k: usize, cursors: &[f32]) {
        if !self.wrap || self.fixed { return; }
        while self.open_tops.len() < self.row(k) {
            let previous = self.open_tops.len();
            let tallest = cursors.iter().skip(previous * self.n).take(self.n).copied().fold(0.0, f32::max);
            let top = self.top(previous * self.n) + tallest + self.row_gap;
            self.open_tops.push(top);
        }
    }
    /// With fixed rows: the segment starting at `y`, which is in a row
    /// (possibly at its end) or in a gap, where it moves to the next row.
    fn at(&self, y: f32) -> (f32, f32, f32) {
        let start = self.grid_row(y);
        let offset = y - start;
        let next = self.next_row_top(start);
        let row_h = self.grid_h(start);
        if offset <= 0.01 || offset < row_h - 0.01 {
            (y, (start + row_h - y).max(0.0), next)
        } else {
            (next, self.grid_h(next), self.next_row_top(next))
        }
    }
    /// With fixed rows: where a spanner of height `h` goes after content
    /// ending at `y`: there, when it fits in what is left of the row or the
    /// row is untouched; otherwise at the next row's top, which it may
    /// overflow, crossing gaps (css-multicol-2 §4.1).
    fn spanner_top(&self, y: f32, h: f32) -> f32 {
        let start = self.grid_row(y);
        let offset = y - start;
        let row_h = self.grid_h(start);
        if offset <= 0.01 || (offset < row_h - 0.01 && y + h <= start + row_h + 0.01) {
            y
        } else {
            self.next_row_top(start)
        }
    }
    /// With fixed rows: top of the row after the one starting at `top`. On
    /// a fixed pitch one row height and gap below. In an outer column flow
    /// that keeps rows whole (`outer`), a gap reaching the outer column end
    /// is truncated there (css-break-3 §5.2; css-align-3 §8.1), and a row
    /// that does not fit in what is left of an outer column starts the next
    /// one (Chrome 157 pushes it; WPT css-multicol `column-height-007`,
    /// `-027`, `-028`).
    fn next_row_top(&self, top: f32) -> f32 {
        if let Some(pages) = &self.pages { return pages.top(pages.page_at(top) + 1); }
        if let Some(rows) = self.nested { return rows.row_start(rows.row_at(top) + 1); }
        let next = top + self.pitch();
        let Some((first_h, outer_h)) = self.outer.filter(|outer| outer.1 > 0.0) else { return next };
        // End of the outer column holding `y` (a column end belongs to it).
        let column_end = |y: f32| if y < first_h - 0.01 { first_h }
            else { first_h + ((y - first_h + 0.01) / outer_h).floor().max(0.0) * outer_h + outer_h };
        let row_end_column = column_end(top + self.row_h - 0.01);
        let next = if next >= row_end_column - 0.01 { row_end_column } else { next };
        let end = column_end(next);
        let column_start = end - if end <= first_h + 0.01 { first_h } else { outer_h };
        if next > column_start + 0.01 && next + self.row_h > end + 0.01 { end } else { next }
    }
    /// With fixed rows: top of the row holding `y`, or of the row whose gap
    /// holds it.
    fn grid_row(&self, y: f32) -> f32 {
        if let Some(pages) = &self.pages { return pages.top(pages.page_at(y)); }
        if let Some(rows) = self.nested { return rows.row_start(rows.row_at(y)); }
        let pitch = self.pitch();
        if self.outer.is_none() {
            let row = if pitch > 0.0 { ((y - self.phase) / pitch + 1e-4).floor().max(0.0) } else { 0.0 };
            return self.phase + row * pitch;
        }
        let mut top = self.phase;
        for _ in 0..100_000 {
            let next = self.next_row_top(top);
            if next > y + 0.005 || next <= top + 0.001 { break; }
            top = next;
        }
        top
    }
}

/// Publishes one multicol row per row of a wrapping segment, each with the
/// columns of `occupied` that fall in it (rules only separate columns that
/// both hold content, css-multicol-1 §4).
#[allow(clippy::too_many_arguments)]
fn publish_wrap_rows(rows: &mut Vec<MulticolRow>, occupied: &mut Vec<std::ops::Range<usize>>,
    slots: &ColumnSlots, cursors: &[f32], nest_shift: &dyn Fn(f32) -> (f32, f32),
    first_x: f32, col_w: f32, gap: f32, rtl: bool) {
    let taken = std::mem::take(occupied);
    let n = slots.n.max(1);
    let last_row = slots.row(cursors.len().saturating_sub(1));
    for row in 0..=last_row {
        // The last row of a nested container's own height also holds its
        // overflow columns (`ColumnSlots::last_row`).
        let (start, end) = (row * n, if row == slots.last_row { cursors.len().max((row + 1) * n) } else { (row + 1) * n });
        let height = if slots.fixed { slots.full(start) }
            else { cursors.iter().skip(start).take(n).copied().fold(0.0f32, f32::max) };
        let ranges: Vec<std::ops::Range<usize>> = taken.iter()
            .filter_map(|range| {
                let (a, b) = (range.start.max(start), range.end.min(end));
                (a < b).then(|| a - start..b - start)
            }).collect();
        let (dx, dy) = nest_shift(slots.top(start));
        let first_column = Rect::new(first_x + dx, slots.top(start) + dy, col_w, height);
        let row_gap_before = row > 0 && slots.pages.is_none() && rows.last().is_some_and(|previous| {
            let previous = previous.first_column;
            previous.x == first_column.x && (first_column.y - previous.bottom() - slots.row_gap).abs() < 0.01
        });
        rows.push(MulticolRow {
            first_column,
            column_advance: [if rtl { -(col_w + gap) } else { col_w + gap }, 0.0],
            column_axis: 0,
            column_count: end - start,
            row_gap_before,
            positioned_rule_height: 0.0,
            occupied_columns: ranges.into_boxed_slice(),
            line_ranges: None,
        });
    }
}

/// Columns the flow of `items` uses with a height per column, or `None`
/// when it needs more than `limit` or a box cannot fit (the same rules as
/// `balanced_column_height_with_edges`' trials).
fn simulate_column_flow(items: &[(f32, bool, bool, bool)], edges: &[ColumnFlowEdges],
    splits: &[Option<SplitFlow>], floats: &[Option<f32>], cap: &dyn Fn(usize) -> f32,
    limit: usize, strict_avoid: bool) -> Option<usize> {
    let mut column = 0usize;
    let mut used = 0.0f32;
    let mut empty = true;
    let mut break_after = false;
    let mut last = 0usize;
    // The flow state before the items a parallel flow resumes at
    // (`SplitFlow::parallel_from`).
    let mut saved: Vec<(usize, (usize, f32, bool, bool))> = Vec::new();
    let resumes = |index: usize| splits.iter().flatten().any(|split| split.parallel_from == Some(index));
    for (index, &(h, _, before, after)) in items.iter().enumerate() {
        let edge = edges.get(index).copied().unwrap_or_default();
        let split = splits.get(index).and_then(Option::as_ref);
        if resumes(index) { saved.push((index, (column, used, empty, break_after))); }
        if let Some(state) = split.and_then(|split| split.parallel_from)
            .and_then(|from| saved.iter().find(|(at, _)| *at == from)).map(|(_, state)| *state)
        {
            (column, used, empty, break_after) = state;
        }
        if let Some(float_h) = floats.get(index).copied().flatten() {
            let float_column = match split {
                Some(split) => {
                    let placement = place_split_flow_caps(split, &edge, false, !empty, used,
                        &|c| cap(column + c));
                    if placement.overflows { return None; }
                    column + placement.end_column
                }
                None if !empty && used + float_h > cap(column) => column + 1,
                None => column,
            };
            if float_column >= limit { return None; }
            last = last.max(float_column);
            if float_column == column { empty = false; }
            continue;
        }
        let forced = (before || break_after) && !(empty && column == 0);
        if let Some(split) = split {
            let placement = place_split_flow_caps(split, &edge, forced, !empty, used, &|c| cap(column + c));
            // A height at which an avoided break must be taken does not fit
            // (css-break-3 §4.4: balancing honours `avoid` where it can; WPT
            // css-multicol `multicol-fill-balance-nested-000`).
            if placement.overflows || strict_avoid && placement.relaxed || column + placement.end_column >= limit {
                return None;
            }
            last = last.max(column + placement.end_column);
            column += placement.flow_column;
            used = placement.flow_end + edge.trailing;
        } else if forced || (!empty && used + h - edge.trailing > cap(column)) {
            column += 1;
            used = if forced { edge.forced_start } else { edge.unforced_start };
        } else {
            used += h;
        }
        if column >= limit { return None; }
        empty = false;
        break_after = after;
        last = last.max(column);
    }
    Some(last + 1)
}

/// With fixed rows, balances the segment's last row (column-fill balance,
/// or a row that a spanner ends): earlier rows fill to the row height and
/// the last one gets the smallest height that keeps the rest in it.
fn balance_last_row(slots: &mut ColumnSlots, items: &[(f32, bool, bool, bool)],
    edges: &[ColumnFlowEdges], splits: &[Option<SplitFlow>], floats: &[Option<f32>]) {
    if !slots.wrap || !slots.fixed || items.is_empty() { return; }
    let Some(used) = simulate_column_flow(items, edges, splits, floats, &|k| slots.cap(k), usize::MAX, false)
        else { return };
    let first = slots.row(used - 1) * slots.n;
    let limit = first + slots.n;
    let full = slots.full(first);
    let mut trial = slots.clone();
    trial.last_from = first;
    let mut fits = |height: f32| {
        trial.last_h = height;
        simulate_column_flow(items, edges, splits, floats, &|k| trial.cap(k), limit, true).is_some()
    };
    if !fits(full) { return; }
    let (mut lower, mut upper) = (0.0f32, full);
    if fits(lower) { upper = lower; }
    loop {
        let middle = lower + (upper - lower) / 2.0;
        if middle <= lower || middle >= upper { break; }
        if fits(middle) { upper = middle; } else { lower = middle; }
    }
    slots.last_from = first;
    slots.last_h = upper;
}

/// One column-flow child's block-axis contributions with sibling margins
/// collapsed. `flow` follows the previous sibling in the same column;
/// `unforced_start` drops the leading margin after an unforced break and
/// `forced_start` keeps only the child's own after a forced one (css-break-3
/// §5.2). Each includes the child's trailing margin, which is excluded when
/// testing whether it fits because a following break truncates it.
#[derive(Clone, Copy, Debug, Default)]
struct ColumnFlowEdges {
    flow: f32,
    unforced_start: f32,
    forced_start: f32,
    trailing: f32,
    /// Border-box tops for the same three cases, which a splittable child
    /// needs to place its first fragment (`place_split_flow`).
    follow_top: f32,
    unforced_top: f32,
    forced_top: f32,
    first_page_left: Option<bool>,
    requested_page_left: Option<bool>,
    /// Number of inner slots to the destination of an authored outer break.
    forced_column_advance: usize,
    /// `break-after: avoid` on the previous sibling or `break-before:
    /// avoid` on this one (css-break-3 §3.1): balancing prefers a height
    /// that keeps the two in one column.
    avoid_before: bool,
    /// In rows an outer column flow cuts (`NestedColumnRows`): a run that
    /// would overflow a short first-row column with no allowed break, or
    /// take an avoided one, moves whole to the next taller column instead
    /// (`place_split_flow_caps`).
    skip_short: bool,
}

impl ColumnFlowEdges {
    fn measure(child: &WebCore, previous: CollapsedMarginGroup) -> Self {
        let follows = adjoining_block_placement(child, 0.0, previous, false);
        let forced = adjoining_block_placement(child, 0.0, CollapsedMarginGroup::default(), false);
        let unforced = adjoining_block_placement(child, 0.0, CollapsedMarginGroup::default(), true);
        let border_h = child.layout.border_rect.h;
        let end = |placement: &AdjoiningBlockPlacement| if placement.through { placement.flow_y }
            else { placement.physical_y + border_h + placement.bottom.value() };
        let trailing = if follows.through { 0.0 } else { follows.bottom.value() };
        // Relative to a cursor that already includes `previous`, so `flow` is
        // the cursor advance in the same column.
        ColumnFlowEdges {
            flow: end(&follows),
            unforced_start: end(&unforced),
            forced_start: end(&forced),
            trailing,
            follow_top: follows.physical_y,
            unforced_top: unforced.physical_y,
            forced_top: forced.physical_y,
            first_page_left: None,
            requested_page_left: None,
            forced_column_advance: 0,
            avoid_before: false,
            skip_short: false,
        }
    }
}

/// A column-flow child that may be split between columns instead of moving
/// whole (css-break-3 §4). Its subtree is flattened into pieces in block
/// order, in coordinates relative to its border top from the first
/// (column-width) layout: line boxes of inline-only blocks (class C breaks
/// between them, honouring `orphans`/`widows`), empty definite-height blocks
/// (breakable anywhere, as in Chrome 154), and monolithic leaves. Class A
/// breaks fall between sibling boxes at any depth. Boxes fragment with
/// `box-decoration-break: slice`; a break before a piece puts the outermost
/// box starting there at the column top, truncating adjoining margins.
#[derive(Clone, Debug)]
struct SplitFlow {
    pieces: Vec<FlowPiece>,
    /// `boxes[0]` is the child itself; wrappers precede their descendants.
    boxes: Vec<SplitBox>,
    /// Child border bottom below the last piece (bottom padding/borders).
    tail: f32,
    /// Largest unbreakable run, a lower bound for any column height.
    largest_run: f32,
    /// A sized spanner wrapper's own space after its last spanner, whose
    /// children there overflow it: the flow resumes where the item at this
    /// index started, those children running on in parallel (Chrome 154;
    /// WPT `parallel-flow-after-spanner-002`).
    parallel_from: Option<usize>,
    /// The fragmentation context the flow breaks into (`FragmentKind`).
    kind: FragmentKind,
    /// The relative block offset of the box being flattened
    /// (`SplitBox::rel_dy`).
    rel_dy: f32,
    /// Flows beside the sequence of `pieces`: the lanes of a flex line, grid
    /// row or table row that holds several of them (each fragments on its
    /// own, css-break-3 §4; css-grid-1 §12; css-flexbox-1 §12), and floats
    /// of a split wrapper. Each starts in the segment of its anchor piece
    /// holding its top and is placed by the same `place_split_flow_caps`.
    parallel: Vec<ParallelFlow>,
}

/// A sub-flow laid beside the main sequence (`SplitFlow::parallel`). Its
/// pieces are relative to `origin` (a document y of the first layout); its
/// box paths are relative to the column-flow child, like the main flow's.
#[derive(Clone, Debug)]
struct ParallelFlow {
    anchor: usize,
    origin: f32,
    flow: SplitFlow,
    kind: LaneKind,
    /// The last piece of the row group the lane belongs to (`anchor` for
    /// the other kinds).
    last: usize,
    /// The lane's first-layout top relative to its flow's origin (what
    /// `apply_parallel_flows` derives as `origin` minus the flow origin).
    offset: f32,
    /// A row lane whose space above it, in its row, is its first item's
    /// margin: like a margin before any break opportunity it may move to
    /// the next column, truncated (css-break-3 §5.2; WPT css-break
    /// `flexbox/multi-line-row-flex-fragmentation-043`). In paged flex rows
    /// with delayed heads, alignment offsets also start in their own page.
    leads: bool,
    /// A delayed flex lane can start in the row's continuation piece.
    use_row_segments: bool,
}

/// What a `ParallelFlow` is beside its flow.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LaneKind {
    /// An item or cell of a row group (grid row, flex line, table row
    /// band): the group ends after its tallest lane, so a break that pushes
    /// a lane's content grows the row (css-break-3 §4.4; css-grid-1 §12;
    /// css-flexbox-1 §12; css-tables-3 fragmentation). Placed inline by
    /// `place_row_lanes`.
    Row,
    /// A float of a split wrapper, which runs beside the flow.
    Float,
    /// The content of an item whose box does not grow with it
    /// (`Growth::Consumed`), running on past the box beside what follows.
    Overflow,
}

/// How a split box's block size responds to breaks inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Growth {
    /// Its size comes from its content: content a break pushes down pushes
    /// its end too (the first-layout end is shifted with the content).
    Content,
    /// Its block size does not depend on its content after the first layout
    /// (a definite `height`, a definite track or stretched cross size that
    /// its content overflows): each fragment consumes the fragmentainer
    /// space it covers and the box ends when its size is used up, its
    /// content overflowing past that end (css-break-3 §4.4, the remaining
    /// fragments get only what is left; css-grid-1 §12: definite tracks do
    /// not grow; Chrome 157 probe `agent-tools/mcr7/c/grows2.html`).
    Consumed,
    /// An empty fixed border box counts its repeated decoration against
    /// the specified block size (WPT css-break `box-decoration-break-clone-007`).
    ClonedBorderBox,
    /// A stretched item or a table cell of a row group: it fills its row,
    /// so it ends where the grown row ends (`stretch_row_item`).
    Stretch,
}

/// Where a flow resumes after something placed: a column counted like
/// `SplitSegment::column` and the block offset in that column. Ordered by
/// column, then offset (paged media may give columns their own sizes; the
/// pair stays meaningful there).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SplitResume {
    column: usize,
    offset: f32,
}

impl SplitResume {
    fn after(self, other: SplitResume) -> bool {
        self.column > other.column || self.column == other.column && self.offset > other.offset + 0.01
    }
}

/// A row lane's placement, made where its group is placed
/// (`place_row_lanes`): the segment of the anchor piece it starts in, that
/// segment's column, and the lane's own placement from there.
#[derive(Debug)]
struct LanePlacement {
    column: usize,
    placement: SplitPlacement,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PieceKind { Leaf, Line, Continuous, PageEndMargin }

#[derive(Clone, Debug)]
struct FlowPiece {
    kind: PieceKind,
    top: f32,
    bottom: f32,
    /// Where a break before this piece starts the next column: the border
    /// top of the outermost box that begins with this piece.
    start_top: f32,
    breakable: bool,
    /// A forced column break precedes this piece (`break-before`/`-after`
    /// inside the child); the box starting there keeps `forced_margin`.
    forced: bool,
    forced_page_left: Option<bool>,
    forced_margin: f32,
    /// The break before this piece is only avoided (`break-*: avoid`), not
    /// forbidden: when no earlier break in the column can take its place, it
    /// is taken anyway (css-break-3 §4.4 relaxes avoid rules first).
    avoided: bool,
    /// A `Continuous` piece inside a `break-inside: avoid` box: it splits
    /// only where no earlier break in the column can take its place
    /// (css-break-3 §4.4, rule 3 relaxed last; `flatten_split_box`).
    avoid_inside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BoxKind { Wrapper, Lines, Continuous, Leaf }

#[derive(Clone, Debug)]
struct SplitBox {
    /// Effective-children path from the column-flow child.
    path: Vec<usize>,
    kind: BoxKind,
    top: f32,
    bottom: f32,
    content_top: f32,
    bottom_edges: f32,
    /// Inclusive piece range.
    first: usize,
    last: usize,
    /// First-layout containing block (x, width) and parent font size, for
    /// laying a split paragraph out again.
    cb_x: f32,
    cb_w: f32,
    parent_font: f32,
    /// Top and bottom padding plus border repeated at every break inside a
    /// `box-decoration-break: clone` box (css-break-3 §5.4); zero for slice.
    clone_top: f32,
    clone_bottom: f32,
    /// These repeated edges belong to a table header or footer.
    repeats_table_sections: bool,
    /// The block-axis relative offset (css-position-3 §3.1) this box's
    /// first-layout rectangles carry, its own and its relatively positioned
    /// ancestors' below the flow's root, which its pieces leave out: it is
    /// applied after fragmentation, to every fragment (css-break-3 §5;
    /// `flow_relative_dy`).
    rel_dy: f32,
    growth: Growth,
}

impl SplitFlow {
    /// Cloned top edges at a column top before piece `k`: those of every box
    /// that started before `k` and continues through it.
    fn repeat_top(&self, k: usize) -> f32 {
        self.boxes.iter().filter(|b| b.first < k && k <= b.last).map(|b| b.clone_top).sum()
    }
    /// Cloned bottom edges a column must keep free below piece `k` for a
    /// break after it: boxes holding `k` that continue past it (with
    /// `within`, also those that a break inside `k` itself would cut).
    fn reserve_bottom(&self, k: usize, within: bool) -> f32 {
        self.boxes.iter().filter(|b| b.first <= k && (k < b.last || within && k <= b.last))
            .map(|b| b.clone_bottom).sum()
    }
    /// Cloned top and bottom edges of the strict ancestors of `boxes[index]`,
    /// which bound its continuation fragments.
    fn ancestor_clone_edges(&self, index: usize) -> (f32, f32) {
        let b = &self.boxes[index];
        self.boxes[..index].iter().filter(|a| a.first <= b.first && b.last <= a.last
            && b.path.starts_with(&a.path))
            .fold((0.0, 0.0), |(top, bottom), a| (top + a.clone_top, bottom + a.clone_bottom))
    }
}

#[derive(Clone, Copy, Debug)]
struct SplitSegment {
    column: usize,
    /// Column coordinate = first-layout coordinate + shift.
    shift: f32,
    /// Where the segment's content may start in its column: below floats
    /// there that a box which avoids floats cannot sit beside
    /// (`place_split_flow_floors`); 0 otherwise.
    floor: f32,
}

/// Where one splittable child lands, in column coordinates (0 is the row's
/// column top); columns count from the one the flow was in.
#[derive(Debug, Default)]
struct SplitPlacement {
    /// 1 when the whole box first moved to the next column.
    start_column: usize,
    blank_columns: Vec<usize>,
    first_page_left: Option<bool>,
    segments: Vec<SplitSegment>,
    /// Per piece: first and last segment.
    piece_segments: Vec<(usize, usize)>,
    /// Same-page continuation boundaries inserted after overflowing
    /// monolithic page content: (next piece, segment, previous end).
    clone_boundaries: Vec<CloneBoundary>,
    end_column: usize,
    /// Border-box bottom of the child's last fragment.
    end: f32,
    /// A column overflowed where no break was allowed: the height is too
    /// small for balancing.
    overflows: bool,
    /// An avoided break (`break-*: avoid`, orphans, widows) was taken.
    relaxed: bool,
    /// The child moved past short columns to a taller one (`skip_short`).
    skipped: bool,
    /// Where the flow after the child resumes: the column holding its own
    /// border-box end, and that end. Descendants overflowing the child's
    /// sized box continue past it in later columns as a parallel flow while
    /// the next sibling follows the box itself (Chrome 154; css-break-3
    /// §4.1; WPT css-multicol `multicol-span-all-children-height-013`,
    /// `spanner-in-child-after-parallel-flow-004`).
    flow_column: usize,
    flow_end: f32,
    /// Per `SplitFlow::parallel` lane, the placement of a row lane, made
    /// where its group was placed (`place_row_lanes`); `None` for the
    /// other kinds, which `apply_parallel_flows` places itself.
    lanes: Vec<Option<LanePlacement>>,
    /// Per row group (its anchor piece), where the flow resumes after it:
    /// the later of its own end and its tallest lane's end.
    rows: Vec<(usize, SplitResume)>,
}

#[derive(Clone, Copy, Debug)]
struct CloneBoundary {
    before_piece: usize,
    segment: usize,
    end: f32,
}

impl SplitPlacement {
    /// Border-box fragments of `boxes[index]`: (column, top, bottom).
    fn box_fragments(&self, split: &SplitFlow, index: usize, height: f32) -> Vec<(usize, f32, f32)> {
        self.box_fragments_caps(split, index, &|_| height)
    }

    /// `box_fragments` with a height per column (counted like `segments`).
    /// A wrapper whose descendants overflow it ends in the segment holding
    /// its own border-box end and has zero-height fragments where they
    /// continue (`own_end_segment`).
    fn box_fragments_caps(&self, split: &SplitFlow, index: usize, height: &dyn Fn(usize) -> f32)
        -> Vec<(usize, f32, f32)> {
        let b = &split.boxes[index];
        let (first, last) = (self.piece_segments[b.first].0, self.piece_segments[b.last].1);
        let (above, below) = split.ancestor_clone_edges(index);
        let own_end = self.own_end(split, index, height);
        (first..=last).map(|segment| {
            let SplitSegment { column, shift, floor } = self.segments[segment];
            if own_end.is_some_and(|(end, _)| segment > end) { return (column, above, above, false, false); }
            let ends = own_end.map_or(segment == last, |(end, _)| segment == end);
            let cloned = b.clone_top > 0.0 || b.clone_bottom > 0.0;
            let starts_clone_fragment = self.clone_boundaries.iter().find(|boundary|
                boundary.segment == segment && b.first < boundary.before_piece
                    && b.last >= boundary.before_piece).filter(|_| cloned);
            let ends_clone_fragment = self.clone_boundaries.iter().find(|boundary|
                boundary.segment == segment + 1 && b.first < boundary.before_piece
                    && b.last >= boundary.before_piece).filter(|_| cloned);
            // A cloned box whose content made its 1px of progress past a
            // column its repeated edges overfill ends below that content
            // (`MIN_SPLIT_COLUMN_HEIGHT`), not at the column end.
            let cut = match self.segments.get(segment + 1).filter(|_| b.clone_bottom > 0.0) {
                Some(next) => (height(column) - below)
                    .max(above + b.clone_top - next.shift + shift + b.clone_bottom),
                None => height(column) - below,
            };
            let top = if let Some(boundary) = starts_clone_fragment {
                boundary.end + b.clone_bottom
            } else if segment == first { b.top + shift } else { above + floor };
            let bottom = if let Some(boundary) = ends_clone_fragment {
                boundary.end + b.clone_bottom
            } else if ends { own_end.map_or(b.bottom + shift, |(_, bottom)| bottom) } else { cut };
            (column, top, bottom, starts_clone_fragment.is_some(), ends)
        }).fold(Vec::with_capacity(last + 1 - first), |mut fragments: Vec<(usize, f32, f32)>,
            (column, top, bottom, starts_clone_fragment, ends)| {
            // A row that grew inside a column continues that column in a
            // segment of its own (`place_row_lanes`). The box ends at the
            // final segment's bottom, even when the earlier segment's
            // provisional cut extended to the column boundary.
            match fragments.last_mut() {
                Some(previous) if previous.0 == column && !starts_clone_fragment => {
                    previous.2 = if ends { bottom } else { previous.2.max(bottom) };
                }
                _ => fragments.push((column, top, bottom)),
            }
            fragments
        })
    }

    /// Where `boxes[index]` ends when that is not where its last piece
    /// takes it: (segment, border-box bottom in that segment's column). A
    /// `Growth::Consumed` box ends when the fragments it covers have used up
    /// its first-layout block size (`consumed_end`); a wrapper whose
    /// descendants overflow it ends at its own end (`own_end_segment`).
    fn own_end(&self, split: &SplitFlow, index: usize, height: &dyn Fn(usize) -> f32) -> Option<(usize, f32)> {
        let b = &split.boxes[index];
        if b.growth == Growth::ClonedBorderBox { return Some((self.piece_segments[b.last].1, self.end)); }
        self.consumed_end(split, index, height).or_else(|| self.own_end_segment(split, index, height)
            .map(|segment| (segment, split.boxes[index].bottom + self.segments[segment].shift)))
    }

    /// The end of a `Growth::Consumed` box: every fragment but the last
    /// runs to its column end (the box continues past each break), and the
    /// last, in the segment of its last content, gets what is left of its
    /// first-layout block size, possibly nothing (css-break-3 §4.4). Breaks
    /// that push its content leave space empty but still consumed, so the
    /// box does not grow and its content overflows its end (Chrome 157: a
    /// 200px track item whose content runs over three 100px columns has
    /// fragments of 100, 100 and 0; a forced break inside a 50px box gives
    /// 100 and 0, WPT css-break `flexbox/single-line-column-flex-
    /// fragmentation-032`). Boxes with cloned edges keep the
    /// content-following end.
    fn consumed_end(&self, split: &SplitFlow, index: usize, height: &dyn Fn(usize) -> f32)
        -> Option<(usize, f32)> {
        let b = &split.boxes[index];
        if b.growth != Growth::Consumed || b.clone_top > 0.0 || b.clone_bottom > 0.0 { return None; }
        let (first, last) = (self.piece_segments[b.first].0, self.piece_segments[b.last].1);
        let (above, below) = split.ancestor_clone_edges(index);
        let mut remaining = b.bottom - b.top;
        for segment in first..=last {
            let SplitSegment { column, shift, floor } = self.segments[segment];
            let top = if segment == first { b.top + shift } else { above + floor };
            let cut = height(column) - below;
            if segment == last { return Some((segment, top + remaining.max(0.0))); }
            // Where the flow resumes after this segment, in the flow: a box
            // whose own end comes first is not broken, only its overflowing
            // content runs on (WPT css-break `flexbox/multi-line-row-flex-
            // fragmentation-093`); one broken before its end fills the
            // column (`-032` above).
            let next = self.segments[segment + 1];
            if b.bottom <= above + next.floor - next.shift + 0.01 {
                return Some((segment, top + remaining.clamp(0.0, (cut - top).max(0.0))));
            }
            remaining -= (cut - top).max(0.0);
        }
        None
    }

    /// The segment holding the own border-box end of wrapper `boxes[index]`
    /// when its descendants' pieces overflow that end: the first one whose
    /// column has room for the end, before the segment of its last piece.
    fn own_end_segment(&self, split: &SplitFlow, index: usize, height: &dyn Fn(usize) -> f32)
        -> Option<usize> {
        let b = &split.boxes[index];
        if b.kind != BoxKind::Wrapper || split.pieces[b.last].bottom <= b.bottom + 0.5 { return None; }
        let (first, last) = (self.piece_segments[b.first].0, self.piece_segments[b.last].1);
        (first..last).find(|&segment| {
            let SplitSegment { column, shift, .. } = self.segments[segment];
            b.bottom + shift <= height(column) + 0.01
        })
    }

    /// Per segment, its column and the bottom of the content it holds (a
    /// piece continuing past the column reaches the column end).
    fn segment_extents(&self, split: &SplitFlow, height: &dyn Fn(usize) -> f32) -> Vec<(usize, f32)> {
        let mut extents: Vec<(usize, f32)> = Vec::new();
        let cloned_border_box = split.boxes.first().is_some_and(|b| b.growth == Growth::ClonedBorderBox);
        for (k, piece) in split.pieces.iter().enumerate() {
            let (first, last) = self.piece_segments[k];
            for segment in first..=last {
                let SplitSegment { column, shift, .. } = self.segments[segment];
                let bottom = if segment != last { height(column) }
                    else if cloned_border_box { self.end }
                    else { piece.bottom + shift + if k + 1 == split.pieces.len() { split.tail } else { 0.0 } };
                match extents.last_mut() {
                    Some(extent) if extent.0 == column => extent.1 = extent.1.max(bottom),
                    _ => extents.push((column, bottom)),
                }
            }
        }
        extents
    }
}

/// The last column with content, at least `col_idx`: a parallel flow past
/// a child's own end reaches rows after the one the flow is in (WPT
/// `multicol-nested-026`: a 200%-wide overflow of a sized block in a nested
/// container gives it a second row).
fn furthest_column(col_cursor: &[f32], col_idx: usize) -> usize {
    col_cursor.iter().rposition(|&h| h > 0.0).map_or(col_idx, |k| k.max(col_idx))
}

/// Columns shorter than this never split a box: each split must advance.
/// It is also the content a column takes when nothing fits (css-break-3
/// §4.4 only asks for *some* progress). 1px follows Blink's minimum
/// fragmentainer block-size, which the WPT references encode: css-multicol
/// `multicol-span-all-children-height-003` ("1px column boxes") and
/// `multicol-zero-height-003` (two 1px fragments of a 2px cloned box).
pub(super) const MIN_SPLIT_COLUMN_HEIGHT: f32 = 1.0;
const MAX_FLOW_COLUMNS: usize = 1 << 16;

/// Greedy placement of one splittable child at column height `height`, the
/// same rule for balancing trials and final layout. `used` is the flow
/// cursor in the current column; `occupied` whether it holds anything.
fn place_split_flow(split: &SplitFlow, edge: &ColumnFlowEdges, forced: bool, occupied: bool,
    used: f32, height: f32) -> SplitPlacement {
    place_split_flow_caps(split, edge, forced, occupied, used, &|_| height)
}

/// `place_split_flow` with a height per column, counted from the column
/// the flow is in (css-multicol-2 rows: a short first row after a spanner,
/// a balanced last row).
fn place_split_flow_caps(split: &SplitFlow, edge: &ColumnFlowEdges, forced: bool, occupied: bool,
    used: f32, cap: &dyn Fn(usize) -> f32) -> SplitPlacement {
    place_split_flow_floors(split, edge, forced, occupied, used, cap, &|_| 0.0)
}

/// `place_split_flow_caps` where content in column `c` (counted the same
/// way) may start only `floor(c)` below its top: a box that avoids floats
/// (a BFC root, CSS 2 §9.5) continues below the floats of a later column it
/// cannot sit beside (WPT css-break `float-005`–`008`: a flow root after a
/// float pushed to the next column skips that float's part there).
#[allow(clippy::too_many_arguments)]
fn place_split_flow_floors(split: &SplitFlow, edge: &ColumnFlowEdges, forced: bool, occupied: bool,
    used: f32, cap: &dyn Fn(usize) -> f32, floor: &dyn Fn(usize) -> f32) -> SplitPlacement {
    let pieces = &split.pieces;
    let n = pieces.len();
    let cloned_border_edges = split.boxes.first().filter(|b| b.growth == Growth::ClonedBorderBox)
        .map_or(0.0, |b| b.clone_top + b.clone_bottom);
    let mut cloned_border_progress = 0.0;
    let mut column = 0;
    // A forced break before the box's first piece (one of its first
    // descendants' `break-before`) propagates to the box (css-break-3
    // §3.1) when the column already holds something.
    let forced = forced || occupied && pieces.first().is_some_and(|piece| piece.forced);
    // A first line trimmed at a column start (`trim_line_boundaries` raises
    // its `start_top`) keeps that trim when the whole item starts the next
    // column (css-inline-3 §4; Chrome 157; WPT css-inline
    // `text-box-trim-multicol-012`: orphans push both lines).
    let lead_trim = pieces.first().map_or(0.0, |piece| (piece.start_top - piece.top).max(0.0));
    let side = pieces[0].forced_page_left.or(edge.requested_page_left);
    let forced_column = edge.forced_column_advance.max(1);
    let leading_blank = forced && super::paged::skips_page_side(edge.first_page_left, forced_column, side);
    let mut top = if forced {
        column = forced_column + usize::from(leading_blank);
        edge.forced_top - lead_trim
    } else { used + edge.follow_top };
    let head_end = (1..n).find(|&k| pieces[k].breakable).unwrap_or(n);
    // An avoid box's empty space is kept whole while a break before it can
    // take its place (`FlowPiece::avoid_inside`).
    let continuous_head = pieces[0].kind == PieceKind::Continuous && !pieces[0].avoid_inside;
    let head = if continuous_head { pieces[0].top }
        else { pieces[head_end - 1].bottom + if head_end == n { split.tail } else { 0.0 } };
    if !forced && occupied && (top + head > cap(0) || (continuous_head && top + pieces[0].top >= cap(0))) {
        column = 1;
        top = edge.unforced_top - lead_trim;
    }
    let splits_at = |column: usize| cap(column) >= MIN_SPLIT_COLUMN_HEIGHT && cap(column).is_finite();
    // A column whose floor leaves no room is skipped: the content goes on
    // in the next column with room, never below its column's end.
    let with_room = |mut column: usize| {
        for _ in 0..64 {
            let below = floor(column);
            if below <= 0.0 || below < cap(column) - MIN_SPLIT_COLUMN_HEIGHT { break; }
            column += 1;
        }
        column
    };
    let mut placement = SplitPlacement { start_column: column, first_page_left: edge.first_page_left, ..Default::default() };
    if leading_blank { placement.blank_columns.push(forced_column); }
    let mut shift = top;
    column = with_room(column);
    shift += floor(column);
    placement.start_column = column;
    placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
    // The last allowed break in the current column, for falling back to
    // when a later piece cannot break before itself (orphans/widows).
    let mut candidate: Option<usize> = None;
    // The piece the current column starts with, unless it starts part-way
    // through a continuous one.
    let mut column_first: Option<usize> = Some(0);
    // In rows an outer flow cuts, the first later column taller than
    // `column`, when the run from piece `j` to the next allowed break fits
    // there whole. Moving the run there breaks at the end of the outer
    // fragmentainer, which violates nothing, rather than taking an avoided
    // break or overflowing here (css-break-3 §4.4; Chrome 157 leaves the
    // short columns empty; WPT css-multicol `multicol-nested-013`, `-016`).
    let roomier = |column: usize, j: usize| -> Option<usize> {
        if !edge.skip_short { return None; }
        let end = (j + 1..n).find(|&m| pieces[m].breakable).unwrap_or(n);
        let lead = if j == 0 { edge.unforced_top } else { split.repeat_top(j) };
        let need = pieces[end - 1].bottom + if end == n { split.tail } else { 0.0 } - pieces[j].start_top + lead;
        let taller = (column + 1..column + 64).find(|&c| cap(c) > cap(column) + 0.01)?;
        (need <= cap(taller) + 0.01).then_some(taller)
    };
    // Moves piece `j` and what follows to column `to`: the columns between
    // hold empty fragments of the boxes that continue through them.
    let skip_to = |placement: &mut SplitPlacement, from: usize, to: usize, j: usize| -> f32 {
        placement.skipped = true;
        if j == 0 {
            placement.segments.clear();
            placement.piece_segments.clear();
            placement.start_column = to;
            placement.segments.push(SplitSegment { column: to, shift: edge.unforced_top - lead_trim, floor: 0.0 });
            return edge.unforced_top - lead_trim;
        }
        let shift = split.repeat_top(j) - pieces[j].start_top;
        placement.piece_segments.truncate(j);
        for column in from + 1..=to { placement.segments.push(SplitSegment { column, shift, floor: 0.0 }); }
        shift
    };
    let mut k = 0;
    while k < n {
        let piece = &pieces[k];
        // A page-only monolithic leaf may run past its own page fragment and
        // end partway through a later page. If following content continues
        // there, a cloned ancestor has two fragments at that point: one ends
        // with its cloned bottom edge and the next starts with its cloned top
        // edge (css-break-3 §4.4, §5.4; WPT css-page
        // `monolithic-overflow-032-print.tentative`). Columns keep their
        // ordinary overflow behavior.
        if split.kind == FragmentKind::Page && k > 0 && !piece.forced
            && pieces[k - 1].kind == PieceKind::Leaf
            && let Some(&(first_segment, last_segment)) = placement.piece_segments.get(k - 1)
            && placement.segments[first_segment..=last_segment].windows(2)
                .any(|pair| pair[0].column != pair[1].column)
        {
            let end_segment = placement.segments[last_segment];
            let previous = &pieces[k - 1];
            let end = previous.bottom + end_segment.shift;
            let (clone_top, clone_edges, seam_edges) = split.boxes.iter()
                .filter(|b| b.first < k && b.last >= k)
                .fold((0.0, 0.0, 0.0), |(top, all, seam), b| {
                    let edges = b.clone_top + b.clone_bottom;
                    let seam_edges = if b.repeats_table_sections { 0.0 } else { edges };
                    (top + b.clone_top, all + edges, seam + seam_edges)
                });
            let mut resume_shift = shift + seam_edges;
            if seam_edges < clone_edges {
                resume_shift = resume_shift.max(clone_top + floor(column) - piece.start_top);
            }
            if clone_edges > 0.0 && end >= previous.top + end_segment.shift
                && (piece.top - previous.bottom).abs() <= 0.5
                && end + resume_shift - shift < cap(column) - 0.01
            {
                // The repeated sections already occupy this sheet's edges.
                // Preserve the seam for continuous paint of the spill.
                shift = resume_shift;
                let segment = placement.segments.len();
                placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
                placement.clone_boundaries.push(CloneBoundary { before_piece: k, segment, end });
            } else if clone_top > 0.0 && piece.start_top >= previous.bottom - 0.01 {
                // A row can resume below a repeated table header even when
                // its first line is inset from the previous cell's end.
                // Keep the overflow in its original segment and move only
                // the content that follows it below the repeated edges.
                let minimum_start = clone_top + floor(column);
                if piece.start_top + shift < minimum_start - 0.01 {
                    shift = minimum_start - piece.start_top;
                    placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
                }
            }
        }
        let extra = if k + 1 == n { split.tail } else { 0.0 };
        let repeat = split.repeat_top(k);
        let height = cap(column);
        let page_end_margin = piece.kind == PieceKind::PageEndMargin;
        let overflows = if piece.kind == PieceKind::Continuous {
            piece.top + shift + split.reserve_bottom(k, true) >= height
        } else { piece.bottom + shift + extra + split.reserve_bottom(k, false) > height };
        let can_break = splits_at(column) && k > 0 && piece.breakable && piece.top + shift > repeat;
        if k > 0 && piece.forced {
            column += 1;
            if super::paged::skips_page_side(edge.first_page_left, column, piece.forced_page_left) {
                placement.blank_columns.push(column);
                column += 1;
            }
            shift = repeat - piece.start_top + piece.forced_margin;
            column = with_room(column);
            shift += floor(column);
            placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
            candidate = None;
            column_first = Some(k);
        } else if can_break && overflows && k + 1 == n
            && (piece.kind == PieceKind::Leaf || page_end_margin)
            && piece.bottom - piece.top <= 0.01 && extra <= 0.01
            && (!page_end_margin || piece.start_top + shift <= height + 0.01)
        {
            // Only a truncated child margin is left (the empty end piece of
            // `split_flow_with`): the box ends at this column's end, with no
            // empty fragment in the next one (css-break-3 §5.2; Chrome 157;
            // WPT css-break `trailing-child-margin-000`).
            shift = height - piece.top;
            placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
        } else if can_break && overflows && !page_end_margin {
            column += 1;
            shift = repeat - piece.start_top;
            column = with_room(column);
            shift += floor(column);
            placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
            candidate = None;
            column_first = Some(k);
        } else if overflows && k > 0 && !page_end_margin && (piece.kind != PieceKind::Continuous
            || piece.avoided && !split.parallel.iter().any(|lane| lane.anchor == k))
        {
            // Space that starts at the column end behind an avoided break
            // (an empty item with `break-before: avoid`) has nothing to
            // split here: the break falls earlier, as before a monolithic
            // piece (css-break-3 §4.4; WPT css-break
            // `flexbox/multi-line-column-flex-fragmentation-027`). A row
            // whose lanes break on their own is not such space
            // (`multi-line-row-flex-fragmentation-037`).
            if let Some(j) = candidate.take().filter(|&j| column_first != Some(j)) {
                column += 1;
                shift = split.repeat_top(j) - pieces[j].start_top;
                column = with_room(column);
                shift += floor(column);
                placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
                placement.piece_segments.truncate(j);
                column_first = Some(j);
                k = j;
                continue;
            }
            if let Some(j) = column_first && let Some(to) = roomier(column, j) {
                shift = skip_to(&mut placement, column, to, j);
                column = to;
                column_first = Some(j);
                k = j;
                continue;
            }
            if piece.avoided && splits_at(column) && piece.top + shift > repeat {
                column += 1;
                shift = repeat - piece.start_top;
                column = with_room(column);
                shift += floor(column);
                placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
                placement.relaxed = true;
                column_first = Some(k);
            } else {
                placement.overflows = true;
            }
        } else if overflows && k == 0 && piece.kind != PieceKind::Continuous && splits_at(column)
            && let Some(to) = roomier(column, 0).filter(|_| column_first == Some(0))
        {
            shift = skip_to(&mut placement, column, to, 0);
            column = to;
            continue;
        } else if overflows && k == 0 && piece.kind != PieceKind::Continuous && splits_at(column) {
            // Nothing breaks before the box's first unbreakable piece in a
            // column it starts (css-break-3 §4.1: there is no class A break
            // before a first child), so with the leading margin it overflows
            // the column: the balanced height is too small (WPT css-multicol
            // `multicol-fill-balance-009`: 50px margin + 50px monolithic
            // block balances to 100px, not 50px).
            placement.overflows = true;
        } else if can_break {
            candidate = Some(k);
        }
        // Space inside an avoid box that runs past the column end breaks
        // before the box (or an earlier allowed break) when there is one.
        // Not when that break already starts this column (no progress).
        if piece.kind == PieceKind::Continuous && piece.avoid_inside && splits_at(column)
            && piece.bottom + shift + extra + split.reserve_bottom(k, true) > cap(column) + 0.01
            && placement.segments.len() < 4096
            && let Some(j) = candidate.take().filter(|&j| column_first != Some(j))
        {
            column += 1;
            shift = split.repeat_top(j) - pieces[j].start_top;
            column = with_room(column);
            shift += floor(column);
            placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
            placement.piece_segments.truncate(j);
            column_first = Some(j);
            k = j;
            continue;
        }
        if piece.kind == PieceKind::Continuous && piece.avoid_inside && splits_at(column)
            && piece.bottom + shift + extra + split.reserve_bottom(k, true) > cap(column) + 0.01
            && let Some(j) = column_first && let Some(to) = roomier(column, j)
        {
            shift = skip_to(&mut placement, column, to, j);
            column = to;
            k = j;
            continue;
        }
        let first_segment = placement.segments.len() - 1;
        if splits_at(column) && piece.kind == PieceKind::Continuous {
            // Each split advances by at least MIN_SPLIT_COLUMN_HEIGHT; the
            // cap only bounds pathological inputs.
            // A cloned box repeats its edges (and its ancestors') around
            // every internal break.
            let (reserve, repeat) = (split.reserve_bottom(k, true), split.boxes.iter()
                .filter(|b| b.first <= k && k <= b.last).map(|b| b.clone_top).sum::<f32>());
            // The sibling at a cloned page continuation needs space for the
            // wrapper's bottom edges even when it ends exactly at the page
            // edge. Its trailing extent may already include those edges.
            let after_monolithic = placement.clone_boundaries.last().is_some_and(|boundary|
                boundary.before_piece == k && boundary.segment == first_segment);
            let repeated_table_edge = split.kind == FragmentKind::Page && split.boxes.iter().any(|b|
                b.repeats_table_sections && b.clone_bottom > 0.0 && b.first <= k && k < b.last);
            let mut start = f32::NEG_INFINITY;
            while (piece.bottom + shift + extra - cloned_border_progress > cap(column)
                || (after_monolithic || repeated_table_edge) && piece.bottom + shift + reserve > cap(column))
                && placement.segments.len() < 4096
                && splits_at(column)
            {
                let mut reached = cap(column) - reserve - shift;
                // css-break-3 §4.4 progress: content that starts right after
                // the edges a cloned box repeats at the column top still takes
                // 1px of the column, even when those edges alone fill it
                // (Chrome 157: a 2px box with 5px cloned borders in zero-height
                // columns is two fragments of 1px; WPT `multicol-zero-height-003`).
                let from = piece.top.max(start);
                let progress = from + MIN_SPLIT_COLUMN_HEIGHT;
                if repeat + reserve > 0.0 && from + shift <= repeat + 0.01 && reached < progress {
                    // The rest of the content is within that 1px: it stays.
                    if progress >= piece.bottom { break; }
                    reached = progress;
                }
                if reached <= piece.top || reached < start + MIN_SPLIT_COLUMN_HEIGHT { break; }
                start = reached;
                cloned_border_progress += cloned_border_edges;
                column += 1;
                shift = repeat - reached;
                column = with_room(column);
                shift += floor(column);
                placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
                candidate = None;
                column_first = None;
                placement.relaxed |= piece.avoid_inside;
            }
        }
        // Paged media: what follows a monolithic piece that overflows its
        // page continues after that piece, on the page where it ends, and
        // the pages it covers hold nothing else. css-break-3 §4.4 lets a UA
        // slice monolithic content that does not fit a page across pages
        // ("in paged media … may be split"); Chrome does, and the content
        // after it then follows its end (WPT css-page
        // `monolithic-overflow-*`). In a column flow the overflow only bleeds
        // into the next column and the next content starts at that column's
        // top (css-multicol-1 §8.1, Chrome 154), hence the Page-only branch.
        if split.kind == FragmentKind::Page && piece.kind != PieceKind::Continuous && splits_at(column) {
            while piece.bottom + shift + extra > cap(column) + 0.01 && placement.segments.len() < 4096 {
                shift -= cap(column);
                column += 1;
                column = with_room(column);
                shift += floor(column);
                placement.segments.push(SplitSegment { column, shift, floor: floor(column) });
                candidate = None;
            }
        }
        placement.piece_segments.push((first_segment, placement.segments.len() - 1));
        // The last piece of a row group: its lanes are placed here, and the
        // flow resumes after the tallest of them (`place_row_lanes`).
        if split.parallel.iter().any(|lane| lane.kind != LaneKind::Float && lane.last == k)
            && let Some((anchor, resume, stretch_bottom)) = place_row_lanes(split, &mut placement, k, cap)
        {
            let own = SplitResume { column, offset: piece.bottom + shift };
            let grown = resume.after(own);
            // Stretched items fill the grown row, or else the row as the
            // first layout sized it: their own end, which an item
            // overflowing the row does not move (WPT css-break
            // `flexbox/single-line-row-flex-fragmentation-049`).
            let target = if grown { resume } else {
                row_point(&placement, anchor, k, stretch_bottom, cap).unwrap_or(own)
            };
            placement.rows.retain(|&(other, _)| other != anchor);
            placement.rows.push((anchor, target));
            if grown {
                // The row grows: what follows starts below its tallest lane,
                // in a segment of its own (in the same column, too).
                for c in column + 1..resume.column {
                    placement.segments.push(SplitSegment { column: c, shift: -piece.bottom, floor: 0.0 });
                }
                column = resume.column;
                shift = resume.offset - piece.bottom;
                placement.segments.push(SplitSegment { column, shift, floor: 0.0 });
                placement.piece_segments[k].1 = placement.segments.len() - 1;
                candidate = None;
                column_first = None;
            }
        }
        k += 1;
    }
    // Content of lanes past the flow's end needs its columns too
    // (balancing; `place_row_lanes`).
    placement.end_column = placement.lanes.iter().flatten()
        .fold(column, |end, lane| end.max(lane.column + lane.placement.end_column));
    placement.end = pieces[n - 1].bottom + shift + split.tail - cloned_border_progress;
    if cloned_border_progress > 0.0 {
        placement.end = placement.end.max(floor(column) + cloned_border_edges);
    }
    placement.flow_column = column;
    placement.flow_end = placement.end;
    // A valid empty state, not a skip: a line of a column flexbox whose
    // items all run in lanes of their own (`flatten_sequence_item` moves a
    // `Growth::Consumed` or overflowing item, boxes and content, into a
    // nested `LaneKind::Overflow` lane, leaving only its anchor piece here)
    // has no box of its own. Those lanes were placed above
    // (`place_row_lanes`) and are applied by `apply_parallel_flows`; only
    // the own-box end adjustment below has nothing to adjust.
    let Some(root) = split.boxes.first() else { return placement };
    if let Some((segment, end)) = placement.own_end(split, 0, cap) {
        placement.flow_column = placement.segments[segment].column;
        placement.flow_end = end;
    }
    // What follows a box that does not grow starts where its size is used
    // up (`Growth::Consumed`), its overflowing content running on beside.
    if root.growth == Growth::Consumed && root.clone_top <= 0.0 && root.clone_bottom <= 0.0
        && let Some(point) = consumed_point(&placement.box_fragments_caps(split, 0, cap), root.bottom - root.top)
    {
        placement.flow_column = point.column;
        placement.flow_end = point.offset;
    }
    placement
}

/// Moves a split column-flow child, still in its first (column 0) layout at
/// `pass_x`, to its fragments: monolithic pieces shift with their column
/// segment, split paragraphs are laid out again with planned lines, and
/// every split box keeps its first fragment (to the column end) as its
/// border box and publishes all of them in `box_fragments`.
#[allow(clippy::too_many_arguments)]
/// `fc`, when given, is the float context of the first column, which split
/// paragraphs starting there are laid out against again.
#[allow(clippy::too_many_arguments)]
fn apply_split_placement(engine: &LayoutEngine, child: &mut WebCore, split: &SplitFlow,
    placement: &SplitPlacement, column_x: &dyn Fn(usize) -> f32, base: usize, row_top: f32,
    pass_x: f32, height: f32, metrics: (u32, f32, f32, bool), root_font_px: f32,
    fc: Option<&mut FloatContext>) {
    apply_split_placement_in(engine, child, split, placement, &ColumnBoxes { x: column_x,
        top: &|_| row_top, height: &|_| height, enclosing_oofs: None }, base, pass_x, metrics, root_font_px, fc);
}

/// The enclosing flow kept these out-of-flow records before it placed this item.
struct EnclosingColumnOofs<'a> {
    items: &'a [ColumnOof],
    item_path: &'a [usize],
}

/// Column boxes by column index: document x and top, and block size.
struct ColumnBoxes<'a> {
    x: &'a dyn Fn(usize) -> f32,
    top: &'a dyn Fn(usize) -> f32,
    height: &'a dyn Fn(usize) -> f32,
    enclosing_oofs: Option<&'a EnclosingColumnOofs<'a>>,
}

#[allow(clippy::too_many_arguments)]
fn apply_split_placement_in(engine: &LayoutEngine, child: &mut WebCore, split: &SplitFlow,
    placement: &SplitPlacement, boxes: &ColumnBoxes<'_>, base: usize,
    pass_x: f32, metrics: (u32, f32, f32, bool), root_font_px: f32,
    fc: Option<&mut FloatContext>) {
    let origin = child.layout.border_rect.y;
    apply_split_placement_at(engine, child, split, placement, boxes, base, pass_x, metrics, root_font_px,
        fc, origin);
}

#[derive(Clone, Copy)]
struct ClonedFloatColumns {
    first: usize,
    last: usize,
    top: f32,
    bottom: f32,
}

impl ClonedFloatColumns {
    fn height(self, column: usize, height: f32) -> f32 {
        if (self.first..self.last).contains(&column) { height - self.bottom } else { height }
    }

    fn floor(self, column: usize) -> f32 {
        if (self.first + 1..=self.last).contains(&column) { self.top } else { 0.0 }
    }
}

/// A sole, breakable float starts at its cloned wrapper's content edge.
/// A repeated start edge can make a later segment's shift look eligible
/// even though that segment's content starts below the float's source
/// position. Use the first segment if its content opening holds the float.
fn parallel_lane_start(split: &SplitFlow, placement: &SplitPlacement, lane: &ParallelFlow,
    offset: f32, height: &dyn Fn(usize) -> f32) -> (usize, Option<ClonedFloatColumns>) {
    let (first, last) = placement.piece_segments[lane.anchor];
    if split.kind == FragmentKind::Column && lane.kind == LaneKind::Float
        && first < last && split.parallel.len() == 1
        && let ([wrapper], [anchor], [float], [piece]) = (split.boxes.as_slice(), split.pieces.as_slice(),
            lane.flow.boxes.as_slice(), lane.flow.pieces.as_slice())
        && wrapper.kind == BoxKind::Wrapper && float.kind == BoxKind::Continuous && float.path.len() == 1
        && (wrapper.clone_top > 0.0 || wrapper.clone_bottom > 0.0)
        && anchor.kind == PieceKind::Continuous && piece.kind == PieceKind::Continuous && !piece.avoid_inside
        && (offset - wrapper.content_top).abs() <= 0.01
    {
        let start = placement.segments[first];
        let end = placement.segments[last];
        let used = offset + start.shift;
        let columns = ClonedFloatColumns { first: start.column, last: end.column,
            top: wrapper.clone_top, bottom: wrapper.clone_bottom };
        if end.column > start.column && end.column - start.column == last - first
            && used >= 0.0 && used + 0.01 < columns.height(start.column, height(start.column))
            && (start.column + 1..=end.column).all(|c|
                columns.height(c, height(c)) - columns.floor(c) >= MIN_SPLIT_COLUMN_HEIGHT)
        {
            return (first, Some(columns));
        }
    }
    let segment = (first..=last).rev().find(|&s| offset + placement.segments[s].shift >= -0.01)
        .unwrap_or(first);
    (segment, None)
}

/// Places the lanes beside the main sequence (`SplitFlow::parallel`) of a
/// flow whose first-layout origin is `origin`: each starts in the segment
/// of its anchor piece that holds its top, at its own offset there, and
/// fragments on its own from that column (css-break-3 §4; a row's items
/// break independently, css-grid-1 §12, css-flexbox-1 §12).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn apply_parallel_flows(engine: &LayoutEngine, child: &mut WebCore, split: &SplitFlow,
    placement: &SplitPlacement, boxes: &ColumnBoxes<'_>, base: usize, pass_x: f32,
    metrics: (u32, f32, f32, bool), root_font_px: f32, origin: f32) {
    for (index, lane) in split.parallel.iter().enumerate() {
        // A row lane was placed with its group (`place_row_lanes`).
        if let Some(Some(placed)) = placement.lanes.get(index) {
            let column = placed.column;
            apply_split_placement_at(engine, child, &lane.flow, &placed.placement, boxes, base + column, pass_x,
                metrics, root_font_px, None, lane.origin);
            // The measured flex row has already stretched items within a
            // single sheet, including their individual block-end margins.
            let uncut_measured_row = lane.use_row_segments && {
                let first = placement.piece_segments[lane.anchor].0;
                let last = placement.piece_segments[lane.last].1;
                placement.segments[first].column == placement.segments[last].column
            };
            if !uncut_measured_row
                && let Some(&(_, resume)) = placement.rows.iter().find(|(anchor, _)| *anchor == lane.anchor)
            {
                stretch_row_items(child, &lane.flow, &placed.placement, boxes, base + column,
                    SplitResume { column: resume.column.saturating_sub(column), offset: resume.offset });
            }
            continue;
        }
        let offset = lane.origin - origin;
        let (segment, clones) = parallel_lane_start(split, placement, lane, offset, &|c| (boxes.height)(base + c));
        let SplitSegment { column, shift, .. } = placement.segments[segment];
        let used = offset + shift;
        let height = |c: usize| {
            let height = (boxes.height)(c);
            clones.map_or(height, |edges| edges.height(c - base, height))
        };
        let cap = |j: usize| height(base + column + j);
        let floor = |j: usize| clones.map_or(0.0, |edges| edges.floor(column + j));
        let occupied = used > 0.5 && !(is_float_lane(child, lane) && float_lane_leads(split, placement, lane,
            segment, offset));
        let first_page_left = if lane.flow.kind == FragmentKind::Page { engine.page_side_at(base + column) } else { None };
        let edge = ColumnFlowEdges { first_page_left, ..Default::default() };
        let sub = place_split_flow_floors(&lane.flow, &edge, false, occupied, used, &cap, &floor);
        #[cfg(test)]
        if is_float_lane(child, lane) && std::env::var_os("WC_MC_TRACE_CLONED_FLOAT").is_some() {
            let (first, last) = placement.piece_segments[lane.anchor];
            eprintln!("clone float apply path={:?} anchor={} anchor_range={:?} offset={offset} selected={segment} column={column} used={used} occupied={occupied} parent_segments={:?} float_segments={:?}",
                lane.flow.boxes[0].path, lane.anchor, (first, last), placement.segments, sub.segments);
            for b in split.boxes.iter().filter(|b| b.clone_top > 0.0 || b.clone_bottom > 0.0) {
                eprintln!("clone float ancestor path={:?} pieces={:?} physical_segments={:?} edges={:?}",
                    b.path, (b.first, b.last), (placement.piece_segments[b.first], placement.piece_segments[b.last]),
                    (b.clone_top, b.clone_bottom));
            }
        }
        // The placement and the fragment rectangles must share the cloned
        // block-end budget. The physical column origins are unchanged.
        let lane_boxes = ColumnBoxes { x: boxes.x, top: boxes.top, height: &height,
            enclosing_oofs: boxes.enclosing_oofs };
        apply_split_placement_at(engine, child, &lane.flow, &sub, &lane_boxes, base + column, pass_x, metrics,
            root_font_px, None, lane.origin);
    }
}

/// Places the row lanes of the group whose last piece is `last` (its
/// anchor's segments are placed), and the overflow lanes anchored there
/// (`LaneKind::Overflow`, whose content past their item's end needs its
/// columns, e.g. when balancing): each starts in the anchor segment holding
/// its top, as `apply_parallel_flows` starts the other lanes, through the
/// same `place_split_flow_caps` (balancing trials included), and is stored
/// in `placement.lanes`. Returns the group's anchor and the latest lane end
/// (`lane_end`), in the flow's columns.
#[inline(never)]
fn place_row_lanes(split: &SplitFlow, placement: &mut SplitPlacement, last: usize, cap: &dyn Fn(usize) -> f32)
    -> Option<(usize, SplitResume, f32)> {
    let mut found: Option<(usize, SplitResume)> = None;
    // The first-layout end of the row's stretched items, in the flow.
    let mut stretch_bottom = f32::NEG_INFINITY;
    for (index, lane) in split.parallel.iter().enumerate() {
        if lane.kind == LaneKind::Float || lane.last != last { continue; }
        let (first, anchor_end) = placement.piece_segments[lane.anchor];
        let end = if lane.use_row_segments { placement.piece_segments[last].1 } else { anchor_end };
        let segment = (first..=end).rev().find(|&s| lane.offset + placement.segments[s].shift >= -0.01)
            .unwrap_or(first);
        let SplitSegment { column, shift, .. } = placement.segments[segment];
        let used = lane.offset + shift;
        let lane_cap = |j: usize| cap(column + j);
        // A row lane cannot break before itself: its row moves when a
        // lane's head does not fit (`push_row_pieces`, which counts avoided
        // breaks as breaks), so it starts in its row as in an empty column,
        // unless a margin leads it (`ParallelFlow::leads`).
        let occupied = used > 0.5 && (lane.kind != LaneKind::Row || lane.leads);
        let first_page_left = placement.first_page_left.map(|left| left != (column % 2 != 0));
        let edge = ColumnFlowEdges { first_page_left, ..Default::default() };
        let sub = place_split_flow_caps(&lane.flow, &edge, false, occupied, used, &lane_cap);
        // A lane that does not fit the trial height makes the height too
        // small for balancing, as the main flow's pieces do.
        placement.overflows |= lane.kind == LaneKind::Row && sub.overflows;
        let row_bottom = split.pieces[last].bottom - lane.offset;
        if lane.kind == LaneKind::Row && let Some(depth) = lane.flow.boxes.first().map(|b| b.path.len()) {
            stretch_bottom = lane.flow.boxes.iter().filter(|b| b.path.len() == depth && b.growth == Growth::Stretch)
                .fold(stretch_bottom, |bottom, b| bottom.max(b.bottom + lane.offset));
        }
        if lane.kind == LaneKind::Row && let Some(end) = lane_end(&lane.flow, &sub, &lane_cap, row_bottom) {
            let end = SplitResume { column: column + end.column, offset: end.offset };
            if found.is_none_or(|(_, latest)| end.after(latest)) { found = Some((lane.anchor, end)); }
        }
        if placement.lanes.len() < split.parallel.len() {
            placement.lanes.resize_with(split.parallel.len(), || None);
        }
        placement.lanes[index] = Some(LanePlacement { column, placement: sub });
    }
    found.map(|(anchor, end)| (anchor, end, stretch_bottom))
}

/// Where first-layout offset `at` of the row group `anchor..=last` lies
/// once placed: in the first of its segments whose column holds it
/// (`None` for an infinite `at`).
fn row_point(placement: &SplitPlacement, anchor: usize, last: usize, at: f32, cap: &dyn Fn(usize) -> f32)
    -> Option<SplitResume> {
    if !at.is_finite() { return None; }
    let (first, end) = (placement.piece_segments[anchor].0, placement.piece_segments[last].1);
    let segment = (first..=end).find(|&s| {
        let SplitSegment { column, shift, .. } = placement.segments[s];
        at + shift <= cap(column) + 0.01
    }).unwrap_or(end);
    let SplitSegment { column, shift, .. } = placement.segments[segment];
    Some(SplitResume { column, offset: at + shift })
}

/// Where a row lane needs its row to reach: the end of its last item. An
/// item whose size comes from its content ends with it; a `Consumed` one at
/// its own end, its overflow left out (css-grid-1 §12: a definite track
/// does not grow); a stretched one where its content ends, the stretch
/// itself following the row (`stretch_row_items`). An item reaching past
/// its row in the first layout (a definite height in a definite row)
/// counts only down to the row's first-layout end `row_bottom` (relative
/// to the lane's origin): the row grows with its items, not with their
/// overflow. Columns count from the lane's first.
fn lane_end(flow: &SplitFlow, sub: &SplitPlacement, cap: &dyn Fn(usize) -> f32, row_bottom: f32)
    -> Option<SplitResume> {
    let depth = flow.boxes.first()?.path.len();
    let (index, b) = flow.boxes.iter().enumerate().rfind(|(_, b)| b.path.len() == depth)?;
    if b.growth == Growth::Stretch {
        let segment = sub.segments[sub.piece_segments[b.last].1];
        let edges = if matches!(b.kind, BoxKind::Leaf | BoxKind::Continuous) { 0.0 } else { b.bottom_edges };
        return Some(SplitResume { column: segment.column, offset: flow.pieces[b.last].bottom + segment.shift + edges });
    }
    let fragments = sub.box_fragments_caps(flow, index, cap);
    // A `Consumed` box needs the row only until its own size is used up;
    // its fragments run on, empty, with its overflowing content.
    if (b.growth == Growth::Consumed || b.bottom > row_bottom + 0.5)
        && let Some(point) = consumed_point(&fragments, b.bottom.min(row_bottom) - b.top)
    {
        return Some(point);
    }
    let &(column, _, bottom) = fragments.last()?;
    Some(SplitResume { column, offset: bottom })
}

/// Where `size` of block size, laid along `fragments` (column, top,
/// bottom) from the first one's top, is used up: what follows a box that
/// does not grow resumes there, not after its overflowing content.
fn consumed_point(fragments: &[(usize, f32, f32)], size: f32) -> Option<SplitResume> {
    let mut remaining = size.max(0.0);
    for &(column, top, bottom) in fragments {
        if remaining <= bottom - top + 0.01 { return Some(SplitResume { column, offset: top + remaining }); }
        remaining -= (bottom - top).max(0.0);
    }
    None
}

/// Stretches the `Growth::Stretch` items of a placed row lane to the end of
/// their row, `resume` (in the lane's columns): a stretched item or a table
/// cell fills its row (css-align-3 §6.1 `stretch`; css-tables-3 §3.8), the
/// row having grown with the content a break pushed in any of its lanes
/// (css-grid-1 §12, css-flexbox-1 §12). Items already ending there are
/// left as they are.
#[inline(never)]
fn stretch_row_items(child: &mut WebCore, flow: &SplitFlow, sub: &SplitPlacement, boxes: &ColumnBoxes<'_>,
    base: usize, resume: SplitResume) {
    let Some(depth) = flow.boxes.first().map(|b| b.path.len()) else { return };
    let height = |column: usize| (boxes.height)(base + column);
    for (index, b) in flow.boxes.iter().enumerate() {
        if b.path.len() != depth || b.growth != Growth::Stretch { continue; }
        let current = sub.box_fragments_caps(flow, index, &height);
        let (Some(&(first_column, top, _)), Some(&(end_column, _, end))) = (current.first(), current.last())
            else { continue };
        if end_column == resume.column && (end - resume.offset).abs() <= 0.01 || resume.column < first_column {
            continue;
        }
        let fragments: Vec<(usize, f32, f32)> = (first_column..=resume.column).map(|column|
            (column, if column == first_column { top } else { 0.0 },
                if column == resume.column { resume.offset } else { height(column) })).collect();
        let node = child_at_mut(child, &b.path);
        let layout = &mut node.layout;
        let delta = (fragments[0].2 - fragments[0].1) - layout.border_rect.h;
        layout.border_rect.h += delta;
        layout.padding_rect.h = (layout.padding_rect.h + delta).max(0.0);
        layout.content_rect.h = (layout.content_rect.h + delta).max(0.0);
        layout.margin_rect.h = (layout.margin_rect.h + delta).max(0.0);
        if fragments.len() > 1 {
            layout.scroll_height = layout.scroll_height.min(layout.content_rect.h);
            let border = layout.border_rect;
            let inset = border.x - (boxes.x)(base + first_column);
            layout.box_fragments = fragments.iter().map(|&(column, top, bottom)|
                Rect::new((boxes.x)(base + column) + inset, (boxes.top)(base + column) + top + b.rel_dy, border.w,
                    (bottom - top).max(0.0))).collect();
        } else {
            clear_split_fragments(node);
        }
    }
}

/// Whether `lane` is a float of a split wrapper (`flatten_split_box_inner`).
fn is_float_lane(child: &WebCore, lane: &ParallelFlow) -> bool {
    lane.flow.boxes.first().is_some_and(|b| child_at(child, &b.path).style.box_.float != Float::None)
}

/// Whether a float lane starts its column's content: the flow's part in
/// segment `segment` begins at the column top and only box edges (a cloned
/// border, padding) come before the float. Such a float is not pushed to
/// the next column, which would leave this one with nothing (css-break-3
/// §4.4 progress; WPT css-break `box-decoration-break-clone-013`).
fn float_lane_leads(split: &SplitFlow, placement: &SplitPlacement, lane: &ParallelFlow, segment: usize,
    offset: f32) -> bool {
    let Some(k0) = (0..split.pieces.len()).find(|&k| placement.piece_segments[k].1 >= segment) else {
        return false;
    };
    if placement.piece_segments[k0].0 != segment || k0 > lane.anchor { return false; }
    let shift = placement.segments[segment].shift;
    split.pieces[k0].start_top + shift <= 0.5
        && split.pieces[k0..lane.anchor].iter().all(|piece| piece.bottom - piece.top <= 0.5)
        && offset <= split.pieces[lane.anchor].top + 0.5
}

#[allow(clippy::too_many_arguments)]
fn apply_split_placement_at(engine: &LayoutEngine, child: &mut WebCore, split: &SplitFlow,
    placement: &SplitPlacement, boxes: &ColumnBoxes<'_>, base: usize,
    pass_x: f32, (count, width, gap, rtl): (u32, f32, f32, bool), root_font_px: f32,
    mut fc: Option<&mut FloatContext>, origin: f32) {
    let column_x = boxes.x;
    if !placement.blank_columns.is_empty() {
        engine.record_blank_pages(placement.blank_columns.iter().map(|column| base + column));
    }
    // Floats inside lines laid out again (`float_lane_in_lines`) are placed
    // after them, from their first-layout rects.
    let late_lanes = float_lane_in_lines(split);
    let float_rects: Vec<(Vec<usize>, f32, f32)> = if late_lanes {
        split.parallel.iter().filter(|lane| lane.kind == LaneKind::Float).filter_map(|lane| {
            let path = &lane.flow.boxes.first()?.path;
            let rect = child_at(child, path).layout.border_rect;
            Some((path.clone(), rect.x, rect.y))
        }).collect()
    } else { Vec::new() };
    if !split.parallel.is_empty() && !late_lanes {
        apply_parallel_flows(engine, child, split, placement, boxes, base, pass_x, (count, width, gap, rtl),
            root_font_px, origin);
    }
    let offset = |segment: usize| {
        let SplitSegment { column, shift, .. } = placement.segments[segment];
        (column_x(base + column) - pass_x, (boxes.top)(base + column) + shift - origin)
    };
    let height_at = |column: usize| (boxes.height)(base + column);
    // In paged media one monolithic span can cross sheet boundaries without
    // breaking its enclosing cloned box until the following piece. Keep the
    // placement's page-local rectangles for flow bookkeeping and join them
    // only here, where the page geometry is known (css-break-3 §4.4, §5.4).
    let monolithic_spans: Vec<_> = placement.clone_boundaries.iter().filter_map(|boundary| {
        let piece = boundary.before_piece - 1;
        let &(first, last) = placement.piece_segments.get(piece)?;
        if last + 1 != boundary.segment
            || placement.piece_segments.get(boundary.before_piece)?.0 != boundary.segment
        {
            return None;
        }
        let (dx, dy) = offset(first);
        let aligned = (first + 1..=last).all(|segment| {
            let (x, y) = offset(segment);
            (x - dx).abs() < 0.01 && (y - dy).abs() < 0.01
        });
        let start = placement.segments[first].column;
        let end = placement.segments[last].column;
        (aligned && start < end).then_some((piece, start, end))
    }).collect();
    // Repeated table sections, measured on the first layout.
    let repeats: Vec<(usize, TableRepeats)> = split.boxes.iter().enumerate()
        .filter(|(_, b)| b.kind == BoxKind::Wrapper && (b.clone_top > 0.0 || b.clone_bottom > 0.0))
        .filter_map(|(index, b)| {
            let table = child_at(child, &b.path);
            (table.used_display() == Display::Table).then(|| (index, table_section_repeats(table, split.kind)))
        }).collect();
    // Descendants first; wrappers only move their own rectangles.
    for (index, b) in split.boxes.iter().enumerate().rev() {
        let mut fragments = placement.box_fragments_caps(split, index, &height_at);
        let first_segment = placement.piece_segments[b.first].0;
        let (dx, dy) = offset(first_segment);
        // A flex or grid item keeps the size its container gave it when its
        // lines are laid out again.
        // So does a table cell, laid out at its row's height.
        let cell = b.kind == BoxKind::Lines
            && matches!(child_at(child, &b.path).used_display(), Display::TableCell | Display::TableHeaderCell);
        let item = cell || b.kind == BoxKind::Lines && !b.path.is_empty()
            && is_split_container(child_at(child, &b.path[..b.path.len() - 1]));
        let node = child_at_mut(child, &b.path);
        // A table's grid box (`principal_box_rects`), on the first layout.
        let grid = (node.used_display() == Display::Table).then(|| node.layout.box_fragments.first().copied())
            .flatten();
        for &(piece, start, end) in &monolithic_spans {
            if b.kind == BoxKind::Leaf && b.first == piece && b.last == piece {
                // Moving the unsplit leaf leaves one continuous rectangle
                // for the print renderer to clip to each page area.
                fragments.truncate(1);
                break;
            }
            if b.kind != BoxKind::Wrapper || grid.is_some() || b.first > piece || b.last <= piece
                || b.clone_top <= 0.0 && b.clone_bottom <= 0.0
                || placement.own_end(split, index, &height_at).is_some()
            {
                continue;
            }
            // A page can contain the end of one span and the start of
            // another. Join from its last rectangle through the first one
            // on the ending page, leaving the next cloned fragment there.
            if let Some(first) = fragments.iter().rposition(|fragment| fragment.0 == start)
                && let Some(last) = fragments.iter().position(|fragment| fragment.0 == end)
                && first < last
            {
                fragments[first].2 = (boxes.top)(base + end) - (boxes.top)(base + start)
                    + fragments[last].2;
                fragments.drain(first + 1..=last);
            }
        }
        match b.kind {
            BoxKind::Wrapper => {
                let layout = &mut node.layout;
                for rect in [&mut layout.content_rect, &mut layout.padding_rect,
                    &mut layout.border_rect, &mut layout.margin_rect] {
                    rect.x += dx;
                    rect.y += dy;
                }
                if grid.is_some() && let Some(rect) = layout.box_fragments.first_mut() {
                    rect.x += dx;
                    rect.y += dy;
                }
            }
            BoxKind::Lines if fragments.len() > 1 => {
                let mut lines = Vec::with_capacity(b.last + 1 - b.first);
                let first_column = placement.segments[first_segment].column;
                for k in (b.first..=b.last).filter(|&k| split.pieces[k].kind == PieceKind::Line) {
                    let segment = placement.segments[placement.piece_segments[k].0];
                    lines.push((segment.column - first_column, split.pieces[k].top + segment.shift));
                }
                // Columns in other rows (or rows starting lower) are not one
                // inline advance apart: give their origins explicitly.
                let last_column = lines.last().map_or(0, |line| line.0);
                let first_x = column_x(base + first_column);
                let first_top = (boxes.top)(base + first_column);
                let origins: Vec<(f32, f32)> = (0..=last_column).map(|j| {
                    let column = base + first_column + j;
                    (column_x(column) - first_x, (boxes.top)(column) - first_top)
                }).collect();
                let uniform = origins.iter().enumerate().all(|(j, &(dx, dy))| dy.abs() < 0.01
                    && (dx - j as f32 * if rtl { -(width + gap) } else { width + gap }).abs() < 0.01);
                let outer_oof_paths = boxes.enclosing_oofs.into_iter().flat_map(|owner| {
                    owner.items.iter().filter_map(move |oof| {
                        if oof.static_only { return None; }
                        let relative = oof.path.strip_prefix(owner.item_path)?.strip_prefix(b.path.as_slice())?;
                        (!relative.is_empty()).then(|| relative.into())
                    })
                }).collect();
                let previous = engine.multicol_line_plan.replace(Some(std::sync::Arc::new(PlannedLineColumns {
                    owner: node.node_id, count, width, gap, rtl,
                    origins: (!uniform).then(|| origins.into_boxed_slice()),
                    column_height: height_at(first_column),
                    leading: b.content_top + placement.segments[first_segment].shift,
                    trailing: b.bottom_edges,
                    lines: lines.into_boxed_slice(),
                    outer_oof_paths,
                })));
                let border_y = origin + b.top + dy + b.rel_dy;
                node.layout.layout_dirty = true;
                match fc.as_deref_mut().filter(|_| first_column == 0 && !item) {
                    Some(fc) => {
                        let margin_top = node.layout.resolved_margin_top;
                        let mut fc = fc.clone();
                        engine.layout_box_with_fc(node, &Constraints::new(b.cb_w, b.cb_x + dx,
                            border_y - margin_top, b.parent_font, root_font_px), Some(&mut fc));
                    }
                    None => {
                        let mut constraints = Constraints::new(b.cb_w, b.cb_x + dx, border_y,
                            b.parent_font, root_font_px);
                        if item {
                            constraints.forced_width = Some(node.layout.content_rect.w);
                            constraints.force_independent_formatting_context = true;
                        }
                        // The root of a fragmented absolute flow supplies its
                        // unfragmented height to its own positioned descendants.
                        // Fragment publication below restores the physical box sizes.
                        let absolute_column_root = split.kind == FragmentKind::Column && b.path.is_empty()
                            && node.style.box_.position == Position::Absolute;
                        if absolute_column_root || cell || item && b.growth != Growth::Content {
                            constraints.forced_height = Some(node.layout.content_rect.h);
                        }
                        engine.layout_box(node, &constraints);
                    }
                }
                *engine.multicol_line_plan.borrow_mut() = previous;
                let residual = border_y - node.layout.border_rect.y;
                if residual.abs() > 0.01 {
                    shift_rects(node, 0.0, residual);
                }
            }
            _ => {
                if dx.abs() > 0.0 || dy.abs() > 0.0 {
                    shift_rects(node, dx, dy);
                }
            }
        }
        // The backing box of a block-only inline supplies its containing
        // block size. The child fragments determine its scrollable extent.
        let block_only_inline = b.kind == BoxKind::Wrapper && node.used_display() == Display::Inline;
        if fragments.len() > 1 && block_only_inline {
            let origin = node.layout.content_rect.y;
            let height = fragments.iter().map(|&(column, _, bottom)|
                (boxes.top)(base + column) + bottom + b.rel_dy - origin).fold(0.0, f32::max);
            node.layout.publish_inline_wrapper_column_height(height);
        } else if fragments.len() > 1 {
            // The first fragment runs to the column end.
            let layout = &mut node.layout;
            let excess = layout.border_rect.h - (fragments[0].2 - fragments[0].1);
            if excess > 0.01 {
                layout.border_rect.h -= excess;
                layout.padding_rect.h = (layout.padding_rect.h - excess).max(0.0);
                layout.content_rect.h = (layout.content_rect.h - excess).max(0.0);
                layout.margin_rect.h = (layout.margin_rect.h - excess).max(0.0);
                // The cut-off part continues in the later fragments, not
                // below the first one: it adds no block-axis overflow there
                // (WPT css-multicol `equal-gap-and-rule` scrolled the page).
                layout.scroll_height = layout.scroll_height.min(layout.content_rect.h);
            }
            let border = layout.border_rect;
            let inset = border.x - column_x(base + fragments[0].0);
            layout.box_fragments = match grid {
                // A table publishes its grid box's fragments: the parts of
                // its wrapper's fragments the grid covers (captions stay
                // outside).
                Some(grid) => grid_fragments(grid, &fragments, placement, first_segment, origin, inset
                    + grid.x - (border.x - dx), &|column| column_x(base + column),
                    &|column| (boxes.top)(base + column)),
                None => fragments.iter().map(|&(column, top, bottom)|
                    Rect::new(column_x(base + column) + inset, (boxes.top)(base + column) + top, border.w,
                        (bottom - top).max(0.0)))
                    .collect(),
            };
            if b.rel_dy != 0.0 {
                for rect in &mut layout.box_fragments { rect.y += b.rel_dy; }
            }
            if split.kind == FragmentKind::Column && b.kind == BoxKind::Wrapper
                && b.rel_dy == 0.0 && node.used_display() == Display::Table
                && node.style.text.writing_mode == WritingMode::HorizontalTB && !node.style.text.border_collapse
            {
                // Table column strips are decorations, outside the split pieces.
                // The native table layout gives each strip the same block extent.
                let project = |mut strip: Rect| {
                    strip.x = border.x - dx;
                    grid_fragments(strip, &fragments, placement, first_segment, origin, inset,
                        &|column| column_x(base + column), &|column| (boxes.top)(base + column))
                };
                place_table_column_background_fragments(node, &project, border.x - dx);
            }
        } else {
            clear_split_fragments(node);
        }
    }
    for (index, sections) in repeats {
        if sections == (None, None) { continue; }
        let b = &split.boxes[index];
        let table = child_at_mut(child, &b.path);
        let fragments = if split.kind == FragmentKind::Page {
            let first = placement.segments[placement.piece_segments[b.first].0].column;
            let last = placement.segments[placement.piece_segments[b.last].1].column;
            page_table_repeat_fragments(&table.layout.box_fragments, base + first..=base + last, boxes, b.rel_dy)
        } else {
            table.layout.box_fragments.clone()
        };
        let above_spill = split.kind == FragmentKind::Page
            && monolithic_spans.iter().any(|&(piece, _, _)| b.first <= piece && piece <= b.last);
        place_table_section_repeats(table, &fragments, sections, above_spill);
    }
    if late_lanes {
        for (path, x, y) in float_rects {
            let float = child_at_mut(child, &path);
            let (dx, dy) = (x - float.layout.border_rect.x, y - float.layout.border_rect.y);
            if dx.abs() > 0.0 || dy.abs() > 0.0 { shift_rects(float, dx, dy); }
        }
        apply_parallel_flows(engine, child, split, placement, boxes, base, pass_x, (count, width, gap, rtl),
            root_font_px, origin);
    }
}

/// Publish the column and column group strips on the grid's existing
/// column breaks. Their cell clips stay in unfragmented local coordinates.
fn place_table_column_background_fragments(table: &mut WebCore, project: &dyn Fn(Rect) -> Vec<Rect>,
    source_x: f32) {
    fn position_part(part: &mut WebCore, project: &dyn Fn(Rect) -> Vec<Rect>, source_x: f32,
        projected: &mut Option<Vec<Rect>>) {
        let layout = &mut part.layout;
        let border = layout.border_rect;
        let fragments = projected.get_or_insert_with(|| project(border));
        let first = fragments[0];
        let dx = first.x - source_x;
        let dy = first.y - border.y;
        for rect in [&mut layout.content_rect, &mut layout.padding_rect,
            &mut layout.border_rect, &mut layout.margin_rect] {
            rect.x += dx;
            rect.y += dy;
        }
        let inset = border.x - source_x;
        layout.box_fragments = fragments.iter().map(|r| Rect::new(r.x + inset, r.y, border.w, r.h)).collect();
    }

    let mut projected = None;
    for part in table.effective_children_mut() {
        match part.used_display() {
            Display::TableColumnGroup => {
                for column in part.effective_children_mut() {
                    if column.used_display() == Display::TableColumn {
                        position_part(column, project, source_x, &mut projected);
                    }
                }
                position_part(part, project, source_x, &mut projected);
            }
            Display::TableColumn => position_part(part, project, source_x, &mut projected),
            _ => {}
        }
    }
}

/// A split table's grid box fragments: per fragment of the table (its
/// wrapper, `fragments` as (column, top, bottom) for the segments from
/// `first_segment`), the part the first-layout grid box `grid` covers, at
/// x inset `inset` in its column.
fn grid_fragments(grid: Rect, fragments: &[(usize, f32, f32)], placement: &SplitPlacement,
    first_segment: usize, origin: f32, inset: f32, column_x: &dyn Fn(usize) -> f32,
    column_top: &dyn Fn(usize) -> f32) -> Vec<Rect> {
    let (grid_top, grid_bottom) = (grid.y - origin, grid.bottom() - origin);
    let mut rects: Vec<Rect> = fragments.iter().filter_map(|&(column, top, bottom)| {
        // A column may hold several segments (a grown row continues in one
        // of its own): the grid starts with the first and ends with the last.
        let in_column = |s: &&SplitSegment| s.column == column;
        let segments = placement.segments.get(first_segment..)?;
        let first_shift = segments.iter().find(in_column)?.shift;
        let last_shift = segments.iter().rev().find(in_column)?.shift;
        let (top, bottom) = (top.max(grid_top + first_shift), bottom.min(grid_bottom + last_shift));
        (bottom > top + 0.01).then(|| Rect::new(column_x(column) + inset, column_top(column) + top, grid.w,
            bottom - top))
    }).collect();
    if rects.is_empty() {
        let (column, top, _) = fragments[0];
        rects.push(Rect::new(column_x(column) + inset, column_top(column) + top, grid.w, 0.0));
    }
    rects
}

type TableRepeats = (Option<(usize, f32, f32)>, Option<(usize, f32, f32)>);

/// A monolithic row may leave grid rectangles that span several sheets,
/// and a cloned seam can put multiple rectangles on one sheet. Repeated
/// sections need one grid extent per physical sheet.
fn page_table_repeat_fragments(fragments: &[Rect], columns: std::ops::RangeInclusive<usize>,
    boxes: &ColumnBoxes<'_>, relative_y: f32) -> Vec<Rect> {
    let mut sheets: Vec<_> = columns.map(|column| {
        let top = (boxes.top)(column) + relative_y;
        (top, top + (boxes.height)(column), None::<Rect>)
    }).collect();
    for fragment in fragments {
        let start = sheets.partition_point(|&(_, bottom, _)| bottom <= fragment.y);
        for (sheet_top, sheet_bottom, extent) in sheets[start..].iter_mut() {
            if *sheet_top >= fragment.bottom() { break; }
            let top = (*sheet_top).max(fragment.y);
            let bottom = (*sheet_bottom).min(fragment.bottom());
            if bottom <= top { continue; }
            if let Some(rect) = extent {
                let top = rect.y.min(top);
                rect.h = rect.bottom().max(bottom) - top;
                rect.y = top;
            } else {
                *extent = Some(Rect::new(fragment.x, top, fragment.w, bottom - top));
            }
        }
    }
    sheets.into_iter().filter_map(|(_, _, extent)| extent).collect()
}

/// Records where a split table repeats its header and footer
/// (`table_section_repeats`): the section's own border box, then one box
/// per other fragment of the table, at that fragment's top (header) or in
/// the space its content leaves at its bottom (footer). Painting replays the
/// section there (`display_list_builder::paint_repeated_table_section`).
#[inline(never)]
fn place_table_section_repeats(table: &mut WebCore, fragments: &[Rect], (header, footer): TableRepeats,
    above_spill: bool) {
    table.layout.set_table_repeats_above_spill(above_spill && fragments.len() > 1);
    let Some(first) = fragments.first().copied().filter(|_| fragments.len() > 1) else { return };
    let last = fragments.len() - 1;
    let children = table.effective_children_mut();
    if let Some((h, _, offset)) = header && let Some(section) = children.get_mut(h) {
        let own = section.layout.border_rect;
        section.layout.set_table_repeats_above_spill(above_spill);
        section.layout.box_fragments = std::iter::once(own).chain(fragments[1..].iter().map(|fragment|
            Rect::new(own.x + fragment.x - first.x, fragment.y + offset, own.w, own.h))).collect();
    }
    if let Some((f, space, offset)) = footer && let Some(section) = children.get_mut(f) {
        let own = section.layout.border_rect;
        section.layout.set_table_repeats_above_spill(above_spill);
        // The footer itself sits in the last fragment.
        let end = fragments[last];
        section.layout.box_fragments = std::iter::once(own).chain(fragments[..last].iter().map(|fragment|
            Rect::new(own.x + fragment.x - end.x, fragment.bottom() - space + offset, own.w, own.h))).collect();
    }
}

/// Lays out a float of the column flow at the column width, shrinking an
/// auto width to fit as `layout_float_child` does.
fn layout_column_float(engine: &LayoutEngine, child: &mut WebCore, natural: &Constraints) {
    if let Some(prepared) = prepare_float_constraints(engine, child, natural) {
        engine.layout_box(child, &prepared);
        return;
    }
    engine.layout_box(child, natural);
    if child.style.box_.width.is_auto() && !child.skips_contents()
        && child.style.box_.display != Display::Table
        && let Some(shrink) = float_shrink_constraints_after_layout(engine, child, natural)
    {
        engine.layout_box(child, &shrink);
    }
}

/// The flow position a float of the column flow starts from.
struct ColumnFloatSlot {
    /// Current column of the row and the flow cursor in it.
    column: usize,
    cursor: f32,
    empty: bool,
    /// Column height of the row.
    height: f32,
    /// Document x of the float's first (column-width) layout.
    pass_x: f32,
    col_w: f32,
    count: u32,
    gap: f32,
    rtl: bool,
    font_px: f32,
    root_font_px: f32,
}

/// Per column from `col_idx` (index 0 is that column), where a column-flow
/// child that avoids floats (a BFC root, CSS 2 §9.5) may start if it
/// continues there: below the floats pushed to that later column that
/// overlap it across (`place_split_flow_floors`). Empty when none apply.
#[inline(never)]
fn column_float_floors(child: &WebCore, fcs: &[FloatContext], col_idx: usize, pass_x: f32, skip: bool)
    -> Vec<f32> {
    if skip || fcs.len() <= col_idx + 1
        || !(node_establishes_bfc(child) || matches!(child.used_display(), Display::FlowRoot | Display::Flex
            | Display::Grid | Display::Table))
    {
        return Vec::new();
    }
    let margin = child.layout.margin_rect;
    let (left, right) = (margin.x - pass_x, margin.right() - pass_x);
    let floors: Vec<f32> = (col_idx..fcs.len()).map(|column| if column == col_idx { 0.0 } else {
        fcs[column].floats.iter().filter(|float| float.rect.h > 0.0
            && float.rect.x < right - 0.01 && float.rect.right() > left + 0.01)
            .fold(0.0f32, |floor, float| floor.max(float.clear))
    }).collect();
    if floors.iter().all(|&floor| floor <= 0.0) { Vec::new() } else { floors }
}

/// Where a float of the column flow starts looking for room: the flow
/// cursor, unless an earlier float was pushed to a later column while the
/// flow stayed. Its outer top may not be above that float's (CSS 2 §9.5.1
/// rule 5), so it starts in that column, at that float's top (WPT
/// css-break `float-000`). A float that clears starts below the floats it
/// clears, in the last column holding one (§9.5.2; `float-001`). Returns
/// (column, cursor, empty).
#[inline(never)]
fn column_float_start(clear: Clear, column: usize, cursor: f32, empty: bool, fcs: &[FloatContext])
    -> (usize, f32, bool) {
    let (mut column, mut cursor, mut empty) = (column, cursor, empty);
    if let Some(last) = (column + 1..fcs.len()).rev().find(|&k| !fcs[k].floats.is_empty()) {
        cursor = fcs[last].floats.iter().fold(0.0f32, |y, float| y.max(float.rect.y));
        (column, empty) = (last, false);
    }
    if clear != Clear::None {
        if let Some(last) = (column + 1..fcs.len()).rev().find(|&k| fcs[k].clear_y(0.0, clear) > 0.01) {
            (column, cursor, empty) = (last, 0.0, false);
        }
        let below = fcs.get(column).map_or(cursor, |fc| fc.clear_y(cursor, clear));
        if below > cursor + 0.01 { (cursor, empty) = (below, false); }
    }
    (column, cursor, empty)
}

/// Places a float of the column flow (css-multicol-1 §3, CSS 2 §9.5.1): at
/// the flow cursor in the current column when its margin box fits there or
/// the column is empty, otherwise at the top of the next column, while the
/// flow itself stays (Chrome 154). A fragmentable float splits at the
/// column end like a block. Each column's float context receives the
/// float's fragment there. Returns (column, margin-box bottom) per fragment.
/// Known exception (user decision 2026-11-27, following Chrome 157): WPT
/// css-break `float-with-large-margin-bottom-cross-page-001/002-print`
/// (Mozilla references) keep a float whose bottom margin runs past the page
/// on that page; the whole margin box moves to the next page here.
fn place_column_float(engine: &LayoutEngine, child: &mut WebCore, split: Option<&SplitFlow>,
    float_h: f32, slot: ColumnFloatSlot, column_x: &dyn Fn(usize) -> f32, column_top: &dyn Fn(usize) -> f32,
    fcs: &mut Vec<FloatContext>) -> Vec<(usize, f32)> {
    let ColumnFloatSlot { column, cursor, empty, height, pass_x, col_w, count, gap, rtl,
        font_px, root_font_px } = slot;
    let (column, cursor, empty) = column_float_start(child.style.box_.clear, column, cursor, empty, fcs);
    let layout = &child.layout;
    let float_w = if layout.resolved_margin_left < 0.0 || layout.resolved_margin_right < 0.0 {
        layout.border_rect.w + layout.resolved_margin_left + layout.resolved_margin_right
    } else { layout.margin_rect.w.max(0.0) };
    let (margin_top, margin_bottom) = (layout.resolved_margin_top, layout.resolved_margin_bottom);
    let side = if child.style.box_.float == Float::Right { FloatSide::Right } else { FloatSide::Left };
    let ensure = |fcs: &mut Vec<FloatContext>, last: usize| while fcs.len() <= last {
        let index = fcs.len();
        fcs.push(FloatContext { floats: Vec::new(), origin_x: column_x(index), origin_y: column_top(index) });
    };
    if let Some(split) = split {
        let edge = ColumnFlowEdges { follow_top: margin_top, forced_top: margin_top, ..Default::default() };
        let placement = place_split_flow(split, &edge, false, !empty, cursor, height);
        if placement.segments.len() > 1 {
            let fragments = placement.box_fragments(split, 0, height);
            let last = fragments.len() - 1;
            ensure(fcs, column + fragments[last].0);
            let (first_column, top, bottom) = fragments[0];
            let (mut left, mut right) = (0.0, col_w);
            fcs[column + first_column].margin_box_width(top, (bottom - top).max(0.01), col_w,
                &mut left, &mut right);
            let local_x = if side == FloatSide::Left { left } else { right - float_w };
            let margin_x = child.layout.margin_rect.x - pass_x;
            let shifted = |c: usize| column_x(c) + local_x - margin_x;
            // A later column may start a later row (`column-wrap: wrap`,
            // css-multicol-2 §4.2; the page flow's pages): each fragment
            // takes its own column's top.
            apply_split_placement_in(engine, child, split, &placement, &ColumnBoxes { x: &shifted,
                top: column_top, height: &|_| height, enclosing_oofs: None }, column, pass_x, (count, col_w, gap, rtl), root_font_px,
                None);
            return fragments.iter().enumerate().map(|(index, &(c, top, bottom))| {
                let (top, bottom) = (top - if index == 0 { margin_top } else { 0.0 },
                    bottom + if index == last { margin_bottom } else { 0.0 });
                fcs[column + c].floats.push(crate::layout::FloatItem {
                    rect: Rect::new(local_x, top, float_w.max(0.0), bottom - top),
                    side: side.clone(), clear: bottom, shape: None, shape_margin: 0.0,
                });
                (column + c, bottom)
            }).collect();
        }
    }
    let (target, y) = if empty || cursor + float_h <= height { (column, cursor) } else { (column + 1, 0.0) };
    ensure(fcs, target);
    let font = child.style.font_size_px(font_px, root_font_px);
    let shape_margin = engine.res_len_for_style(&child.style, &child.style.shape_margin, font, col_w,
        root_font_px);
    let reference = crate::layout::float_shape_reference(&child.style, &child.layout, root_font_px);
    let image_shape = crate::layout::FloatImageShapeScope::enter(child);
    let placed = fcs[target].place_float_in(engine, font, 0.0, y, float_w, float_h, col_w, side,
        &child.style.shape_outside, shape_margin, reference);
    drop(image_shape);
    let dx = column_x(target) + placed.x - child.layout.margin_rect.x;
    let dy = column_top(target) + placed.y - child.layout.margin_rect.y;
    if dx.abs() > 0.0 || dy.abs() > 0.0 {
        shift_rects(child, dx, dy);
    }
    clear_split_fragments(child);
    vec![(target, placed.y + float_h)]
}

/// Marks every box a previous column pass split (it has block fragments)
/// for relayout; returns whether any was found.
pub(super) fn dirty_split_fragments(node: &mut WebCore, depth: usize) -> bool {
    let mut found = node.layout.box_fragments.len() > unsplit_fragment_count(node) && fragmentable_display(node)
        || !node.layout.transform_fragments().is_empty()
        || node.layout.inline_wrapper_has_column_fragments();
    // Repeated table header and footer positions (`table_section_repeats`).
    if matches!(node.used_display(), Display::TableHeaderGroup | Display::TableFooterGroup) {
        node.layout.box_fragments.clear();
    }
    if depth < 32 && node.layout.line_cache.is_empty() {
        for child in node.effective_children_mut() {
            found |= dirty_split_fragments(child, depth + 1);
        }
    }
    if found { node.layout.layout_dirty = true; }
    found
}

/// Displays whose principal box a column flow may split into block
/// fragments (`box_fragments`): blocks, flow roots, list items, flex and
/// grid containers, tables and their cells (`flatten_split_container`).
pub(crate) fn fragmentable_display(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem
        | Display::Flex | Display::Grid | Display::Table | Display::TableCell | Display::TableHeaderCell
        | Display::TableCaption)
}

/// Fragments a box keeps when it is not split: a table's grid border box
/// (`layout_table`), nothing for the others.
fn unsplit_fragment_count(node: &WebCore) -> usize {
    usize::from(node.used_display() == Display::Table)
}

/// Drops the column fragments of a box that is no longer split (a table
/// keeps its grid box; a split one is laid out again, `dirty_split_fragments`).
fn clear_split_fragments(node: &mut WebCore) {
    if fragmentable_display(node) {
        let keep = unsplit_fragment_count(node);
        node.layout.box_fragments.truncate(keep);
    } else if node.used_display() == Display::Inline {
        node.layout.clear_inline_wrapper_column_fragments();
    }
}

/// Style and box conditions under which a box may fragment.
fn may_fragment(node: &WebCore) -> bool {
    may_fragment_with(node, false, FragmentKind::Column)
}

/// `may_fragment`, also accepting a float when `float_root` (a float in the
/// column flow fragments like a block, Chrome 154). `column-span: all`
/// stops only a column-flow item (`float_root`) from fragmenting: below a
/// box the column flow does not see through (a formatting-context root, a
/// box with edges) it does not span and is ordinary column content
/// (css-multicol-1 §6.1; WPT `intrinsic-size-004`).
/// Whether a transformed box stays whole in a fragmentation context: its
/// transform is not a 2D map of its own plane (3D functions, a 3D
/// rendering context, perspective, a hidden back face) or follows a motion
/// path. Fragments of a 2D transform each turn around their own origin
/// (css-break-3 §5); 3D planes are not split here.
pub(crate) fn transform_keeps_whole(node: &WebCore) -> bool {
    let style = &node.style;
    let effects = &style.effects;
    [&effects.css_transform, &effects.css_translate, &effects.css_rotate, &effects.css_scale].iter()
        .any(|transform| transform.ops.iter().any(crate::types::TransformOp::is_3d))
        || style.has_offset_path()
        || style.transform_style_3d == "preserve-3d"
        || !(effects.perspective.is_empty() || effects.perspective == "none")
        || effects.backface_visibility == "hidden"
}

/// An inline with only block flow has no intervening line box to split.
/// Its child blocks can continue through columns along their existing paths.
fn column_block_only_inline(node: &WebCore, kind: FragmentKind) -> bool {
    kind == FragmentKind::Column && node.used_display() == Display::Inline
        && !has_box_edges(node) && !node.style.has_transform()
        // Filter Effects 1 §5 keeps the filter's containing block and paint
        // group while the CSS boxes take their usual fragmented geometry.
        && (node.style.rare().filter.is_empty()
            || matches!(node.style.effects.css_filter.ops.as_slice(), [FilterOp::Blur(_)]))
        && !node.style.box_.top.has_percentage() && !node.style.box_.bottom.has_percentage()
        && super::inline_layout::wraps_only_block_flow(node)
}

fn may_fragment_with(node: &WebCore, float_root: bool, kind: FragmentKind) -> bool {
    let style = &node.style;
    (fragmentable_display(node) || column_block_only_inline(node, kind))
        // A relatively positioned box fragments and each fragment is offset;
        // an out-of-flow box fragments as the root of its own split
        // (`fragment_column_oofs`).
        && (matches!(style.box_.position, Position::Static | Position::Relative)
            || float_root && matches!(style.box_.position, Position::Absolute | Position::Fixed))
        && (float_root || style.box_.float == Float::None)
        && style.text.writing_mode == WritingMode::HorizontalTB
        // `overflow: clip` is not a scroll container and fragments
        // (css-break-3 §4.1; each fragment clips to its own clip edge,
        // `fragment_overflow_clip_rects`; WPT css-overflow
        // `overflow-clip-margin-mul-column-*`, css-break `overflow-clip-*`).
        // Not with `overflow-y: clip` beside a visible x: Chrome clips each
        // fragment's own contents, so what overflows the box's end into the
        // next column hides while the first column's wide content still
        // shows over it (css-break `overflow-clip-004`). One clip region for
        // all fragments cannot do both, and the box stays monolithic.
        && matches!((style.box_.overflow_x, style.box_.overflow_y),
            (Overflow::Visible, Overflow::Visible) | (Overflow::Clip, Overflow::Clip | Overflow::Visible))
        // `break-inside: avoid` is not monolithic (css-break-3 §4.1): the
        // box fragments with its inner breaks avoided (`flatten_split_box`).
        && !establishes_column_context(style)
        && !(float_root && is_column_spanner(node))
        // A 2D transform applies per fragment, each around its own origin
        // (css-break-3 §5.5; `renderer::fragment_transform`). 3D rendering
        // contexts keep their plane whole.
        && !(style.has_transform() && transform_keeps_whole(node))
        && !node.is_atomic_inline_replaced() && !node.skips_contents()
        && node.shadow_root.is_none()
        // Layout containment allows breaks inside (css-contain-2 §3.1;
        // WPT css-contain `contain-layout-breaks-001`).
        && !node.has_width_containment() && !node.has_height_containment()
        && !node.has_paint_containment()
        && !matches!(node.tag.as_str(), "textarea" | "button" | "fieldset" | "legend" | "object"
            | "embed" | "hr" | "marquee")
        // The root and body fragment across pages (css-page-3 §3); inside
        // a multicol they stay whole.
        && (kind == FragmentKind::Page || !matches!(node.tag.as_str(), "html" | "body"))
        && node.layout.multicol.is_none()
}

/// The block-axis offset of relatively positioned `node` (whose containing
/// block is `cb_w` wide) that its first layout applied, for
/// `flatten_split_box`. Fragmentation comes first, then relative
/// positioning moves each fragment (css-break-3 §5; Chrome 157: a `top:
/// 10px` paragraph split 70/60 lies at 10px below each column part; WPT
/// css-break `out-of-flow-in-multicolumn-042`, `-058`). Percentage insets,
/// whose basis the flattening does not know, keep the offset in the flow.
fn flow_relative_dy(node: &WebCore, cb_w: f32, parent_font: f32, root_font_px: f32, engine: &LayoutEngine) -> f32 {
    let style = &node.style;
    if style.box_.position != Position::Relative || style.box_.top.has_percentage()
        || style.box_.bottom.has_percentage() { return 0.0; }
    let own_font = style.font_size_px(parent_font, root_font_px);
    // This fragment measurement has no containing style. Use the direction
    // of the box as before when recovering its initial block-axis offset.
    let rtl = style.text.direction == Direction::RTL;
    relative_offset_in(engine, node, own_font, cb_w, None, rtl, root_font_px).1
}

/// Flattens `node` (at `path` below the child, whose first-layout border top
/// is `origin`) into `split`. Returns false when the subtree cannot be
/// represented (the caller then keeps the child whole).
///
/// A `break-inside: avoid` box flattens like any other, with every
/// unforced break inside it avoided rather than allowed: placement first
/// falls back to a break before it, and only breaks inside when there is
/// none, i.e. when the box does not fit a whole fragmentainer (css-break-3
/// §4.4: avoid rules are relaxed when there are not enough break
/// opportunities; Chrome 157 splits a 200px avoid box over two 100px
/// columns; WPT css-multicol `multicol-nested-028`, `-030`, `-031`).
fn flatten_split_box(node: &WebCore, path: Vec<usize>, origin: f32, cb: (f32, f32),
    parent_font: f32, root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine) -> bool {
    flatten_split_box_as(node, path, origin, cb, parent_font, root_font_px, split, depth, engine, None)
}

/// `flatten_split_box` for a flex or grid item or a table cell (`item`,
/// with how its size responds to breaks, `item_growth`), whose lines may
/// not fill its content box: it was stretched past them or sized below
/// them. Its lines still break (css-break-3 §4.1 class C); the box gets
/// `item`'s growth.
#[allow(clippy::too_many_arguments)]
fn flatten_split_box_as(node: &WebCore, path: Vec<usize>, origin: f32, cb: (f32, f32),
    parent_font: f32, root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine,
    item: Option<Growth>) -> bool {
    let first = split.pieces.len();
    let own_box = split.boxes.len();
    // A relatively positioned box below the root is measured where the flow
    // put it; its offset is applied to its fragments after placement.
    let rel = if depth > 0 { flow_relative_dy(node, cb.1, parent_font, root_font_px, engine) } else { 0.0 };
    split.rel_dy += rel;
    let flattened = flatten_split_box_inner(node, path, origin + rel, cb, parent_font, root_font_px, split, depth,
        engine, item);
    split.rel_dy -= rel;
    if !flattened {
        return false;
    }
    if let Some(growth) = item && let Some(b) = split.boxes.get_mut(own_box) {
        b.growth = growth;
        // A box whose size is its content's reaches the end of content that
        // overflowed its first layout (`item_growth`).
        if growth == Growth::Content && let Some(end) = split.pieces[first..].iter().map(|piece| piece.bottom)
            .reduce(f32::max).filter(|&end| end + b.bottom_edges > b.bottom + 0.5)
        {
            b.bottom = end + b.bottom_edges;
        }
    }
    if node.style.break_inside.avoids(split.kind) {
        for (k, piece) in split.pieces.iter_mut().enumerate().skip(first) {
            if piece.kind == PieceKind::Continuous { piece.avoid_inside = true; }
            if k > first && piece.breakable && !piece.forced {
                piece.breakable = false;
                piece.avoided = true;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn flatten_split_box_inner(node: &WebCore, path: Vec<usize>, origin: f32, cb: (f32, f32),
    parent_font: f32, root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine,
    item: Option<Growth>) -> bool {
    let kind = split.kind;
    let layout = &node.layout;
    let top = layout.border_rect.y - origin;
    let bottom = layout.border_rect.bottom() - origin;
    let content_top = layout.content_rect.y - origin;
    let bottom_edges = layout.resolved_pad_bottom + layout.resolved_border_bottom;
    let first = split.pieces.len();
    let own_font = node.style.font_size_px(parent_font, root_font_px);
    let (clone_top, clone_bottom) = if node.style.rare().box_decoration_break
        == crate::types::BoxDecorationBreak::Clone { ((content_top - top).max(0.0), bottom_edges) }
        else { (0.0, 0.0) };
    let push_box = |split: &mut SplitFlow, kind, growth| {
        split.boxes.push(SplitBox { path: path.clone(), kind, top, bottom, content_top, bottom_edges,
            first, last: split.pieces.len() - 1, cb_x: cb.0, cb_w: cb.1, parent_font,
            clone_top, clone_bottom, repeats_table_sections: false, rel_dy: split.rel_dy, growth });
    };
    let piece = |kind, top: f32, bottom: f32| FlowPiece { kind, top, bottom, start_top: top, breakable: true,
        forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false };
    // The root may be a float or out-of-flow box (`column_split_flow_in`),
    // or a spanner fragmenting in rows an outer flow cuts
    // (`spanner_split_flow`), which is neither.
    // So may a float that roots its own lane (`is_parallel_float`): floats
    // fragment in a fragmented flow at any depth (css-break-3 §4; WPT
    // css-break `float-in-self-collapsing-block-000`).
    let lane_float = depth > 0 && split.pieces.is_empty() && split.boxes.is_empty() && is_parallel_float(node);
    let fragments = depth < 32 && may_fragment_with(node, (depth == 0 || lane_float) && !is_column_spanner(node),
        kind);
    if fragments && !layout.line_cache.is_empty() {
        // Lines around floats (`flatten_float_lines`).
        if let Some(flattened) = flatten_float_lines(node, &path, origin, parent_font, root_font_px, split, depth,
            engine, item) {
            return flattened;
        }
        let lines = &layout.line_cache;
        let content_bottom = layout.content_rect.bottom() - origin;
        let line_bottom = lines.last().map_or(0.0, |line| line.y + line.height - origin);
        let fills = (line_bottom - content_bottom).abs() <= 0.5;
        // An item's lines break whatever its box: stretched past them, or
        // sized (`height`, a track, a definite cross size) above or below
        // them (`flatten_split_box_as`).
        let item_lines = item.is_some() && (lines.len() >= 2 || !fills);
        let clearing_lines = node.style.box_.height.is_auto() && starts_with_clearing_break(node);
        // In an ordinary column-flow block, a fixed height still permits breaks
        // between lines. Space left at those breaks consumes the fixed size
        // (css-break-3 §4.1 and §5.3).
        let height = &node.style.box_.height;
        let fixed_column_lines = kind == FragmentKind::Column && item.is_none() && fills
            && !height.is_auto() && !height.has_percentage() && in_column_flow(node)
            && node.style.box_.float == Float::None
            && matches!(node.used_display(), Display::Block | Display::FlowRoot | Display::ListItem);
        if (lines.len() >= 2 && fills && (height.is_auto() || fixed_column_lines)
            || item_lines || clearing_lines)
            && (lines[0].y - origin - content_top).abs() <= 0.5
            && super::inline_layout::supports_inline_columns(node,
                super::inline_layout::has_split_inline_flow(node))
        {
            let (n, orphans, widows) = (lines.len(), node.style.text.orphans.max(1) as usize,
                node.style.text.widows.max(1) as usize);
            // A break that `orphans`/`widows` forbid is avoided, not
            // impossible: with no allowed break left in the column it is
            // taken (css-break-3 §4.4 relaxes rules 4 and 5; Chrome 157 puts
            // one line per 30px column of a nested multicol whose orphans
            // and widows are 2; WPT css-multicol `multicol-nested-015`).
            {
                let mut previous = content_top;
                for (i, line) in lines.iter().enumerate() {
                    let mut line_piece = piece(PieceKind::Line, line.y - origin, line.y + line.height - origin);
                    if i > 0 {
                        line_piece.breakable = i >= orphans && n - i >= widows;
                        line_piece.avoided = !line_piece.breakable;
                    }
                    if clearing_lines && i > 0 && line_piece.top > previous + 0.5 {
                        split.pieces.push(piece(PieceKind::Continuous, previous, line_piece.top));
                    }
                    // The first line carries the box's top edges.
                    if i == 0 { line_piece.start_top = top; }
                    previous = line_piece.bottom;
                    split.pieces.push(line_piece);
                }
                // An explicit trailing clearance and the unused part of a
                // fixed-size item are fragmentable space after the last line.
                if (clearing_lines || item == Some(Growth::Consumed)) && content_bottom > line_bottom + 0.5 {
                    split.pieces.push(piece(PieceKind::Continuous, line_bottom, content_bottom));
                }
                let growth = if fixed_column_lines { Growth::Consumed } else { Growth::Content };
                push_box(split, BoxKind::Lines, growth);
                return true;
            }
        }
        // A sized box taller than its lines: the lines stay together and the
        // empty space below them breaks anywhere (Chrome 154 splits a 200px
        // block holding one line 100/100 over two 100px columns; WPT
        // css-multicol `multicol-span-all-rule-001`).
        let sized = !node.style.box_.height.is_auto() || !(node.style.box_.min_height.is_auto()
            || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0)));
        let line_top = lines[0].y - origin;
        if sized && content_bottom > line_bottom + 0.5 && line_top >= content_top - 0.5
            && node.effective_children().iter().all(|child| oof_child_follows(node, child))
        {
            let mut head = piece(PieceKind::Leaf, content_top, line_bottom);
            head.start_top = top;
            split.pieces.push(head);
            split.pieces.push(piece(PieceKind::Continuous, line_bottom, content_bottom));
            push_box(split, BoxKind::Continuous, Growth::Content);
            return true;
        }
    } else if fragments && layout.line_cache.is_empty() {
        let in_flow: Vec<usize> = node.effective_children().iter().enumerate()
            .filter(|(_, child)| in_column_flow(child)).map(|(i, _)| i).collect();
        if in_flow.is_empty() {
            if layout.content_rect.h > 0.0 && node.effective_children().iter()
                .all(|child| oof_child_follows(node, child))
            {
                let mut continuous = piece(PieceKind::Continuous, content_top, layout.content_rect.bottom() - origin);
                continuous.start_top = top;
                split.pieces.push(continuous);
                let growth = if depth == 0 && item.is_none() && kind == FragmentKind::Column
                    && node.style.text.writing_mode == WritingMode::HorizontalTB
                    && node.used_display() == Display::Block
                    && node.style.box_.box_sizing == BoxSizing::BorderBox
                    && (clone_top > 0.0 || clone_bottom > 0.0)
                    && matches!(&node.style.box_.height, CssLength::Px(height) if height.is_finite() && *height > 0.0)
                    && matches!(node.style.box_.position, Position::Static | Position::Relative)
                    && node.style.box_.float == Float::None
                    && node.effective_children().iter().all(|child|
                        child.used_display() == Display::None || multicol_collapsed_whitespace(child))
                {
                    Growth::ClonedBorderBox
                } else { Growth::Content };
                push_box(split, BoxKind::Continuous, growth);
                return true;
            }
        } else if is_split_container(node) {
            let index = split.boxes.len();
            // A flex or grid container of definite height does not grow
            // with its rows (css-break-3 §4.4); a table's height is a minimum.
            let growth = if node.used_display() != Display::Table && !node.style.box_.height.is_auto() {
                Growth::Consumed } else { Growth::Content };
            split.boxes.push(SplitBox { path: path.clone(), kind: BoxKind::Wrapper, top, bottom,
                content_top, bottom_edges, first, last: first, cb_x: cb.0, cb_w: cb.1, parent_font,
                clone_top, clone_bottom, repeats_table_sections: false, rel_dy: split.rel_dy, growth });
            let flattened = if node.used_display() == Display::Table {
                flatten_split_table(node, &path, origin, &in_flow, own_font, root_font_px, split, depth, engine,
                    index)
            } else {
                flatten_split_container(node, &path, origin, &in_flow, own_font, root_font_px, split, depth,
                    engine)
            };
            if !flattened || split.pieces.len() == first {
                return false;
            }
            close_split_wrapper(node, origin, top, content_top, first, index, split);
            return true;
        } else if node.effective_children().iter().all(|child| child.used_display() == Display::None
            || ((child.style.box_.float == Float::None || is_parallel_float(child))
                && oof_child_follows(node, child)
                && (!in_column_flow(child) || ((child.style.is_block_level()
                    || column_block_only_inline(child, kind))
                    && child.style.box_.position != Position::Sticky
                    && child.layout.box_fragments.len() <= 1))))
        {
            let index = split.boxes.len();
            split.boxes.push(SplitBox { path: path.clone(), kind: BoxKind::Wrapper, top, bottom,
                content_top, bottom_edges, first, last: first, cb_x: cb.0, cb_w: cb.1, parent_font,
                clone_top, clone_bottom, repeats_table_sections: false, rel_dy: split.rel_dy, growth: Growth::Content });
            let child_cb = (layout.content_rect.x, layout.content_rect.w);
            let mut break_after = false;
            let mut after_left = None;
            let mut floats: Vec<(f32, usize, SplitFlow)> = Vec::new();
            for (position, &i) in in_flow.iter().enumerate() {
                let mut child_path = path.clone();
                child_path.push(i);
                let child = &node.effective_children()[i];
                if child.style.box_.float != Float::None {
                    // A float runs beside the flow from where it starts.
                    let float_origin = child.layout.border_rect.y;
                    let mut flow = SplitFlow { pieces: Vec::new(), boxes: Vec::new(), tail: 0.0,
                        largest_run: 0.0, parallel_from: None, kind, rel_dy: split.rel_dy, parallel: Vec::new() };
                    let margin = child.layout.margin_rect;
                    if !flatten_split_box(child, child_path, float_origin, (margin.x, margin.w), own_font,
                        root_font_px, &mut flow, depth + 1, engine) { return false; }
                    floats.push((float_origin, split.pieces.len(), flow));
                    // A float before the wrapper's first in-flow child that
                    // pushes that child's margin edge below the content
                    // edge leaves a gap there: a class C break (css-break-3
                    // §4.1). A zero-height piece at the content edge anchors
                    // the float, so the break after the float is possible
                    // and the float stays when the child moves on (WPT
                    // css-break `class-c-breakpoint-after-float-003`).
                    let next_edge = in_flow[position + 1..].iter()
                        .map(|&k| &node.effective_children()[k])
                        .find(|next| next.style.box_.float == Float::None)
                        .map(|next| next.layout.border_rect.y - next.layout.resolved_margin_top.max(0.0) - origin);
                    if split.pieces.len() == first && next_edge.is_some_and(|edge| edge > content_top + 0.5) {
                        let mut gap = piece(PieceKind::Leaf, content_top, content_top);
                        gap.start_top = top;
                        split.pieces.push(gap);
                    }
                    continue;
                }
                // Clearance below floats of this wrapper (CSS 2.1 §9.5.2) is
                // space beside them that breaks anywhere, like the space
                // beside a float (css-break-3 §4.1): the cleared box follows
                // their fragments instead of starting the next fragmentainer
                // at its top, over their continuation (Chrome; WPT html
                // `tables/table-row-pagination-002-print`). Limit: a float
                // pushed whole to the next fragmentainer still leaves the
                // cleared box short of its end.
                if child.layout.has_clearance && child.style.box_.clear != Clear::None && !floats.is_empty() {
                    let edge = child.layout.border_rect.y - child.layout.resolved_margin_top.max(0.0) - origin;
                    let from = if split.pieces.len() > first { split.pieces[split.pieces.len() - 1].bottom }
                        else { content_top };
                    if edge > from + 0.5 { split.pieces.push(piece(PieceKind::Continuous, from, edge)); }
                }
                // Forced breaks belong to the child's own first piece.
                let child_first = split.pieces.len();
                if !flatten_split_box(child, child_path, origin, child_cb,
                    own_font, root_font_px, split, depth + 1, engine) {
                    return false;
                }
                // css-break-3 §3.1: forced breaks between siblings at any depth.
                if (break_after || engine.forced_break_before(child, kind))
                    && let Some(piece) = split.pieces.get_mut(child_first)
                {
                    // css-break-3 §5.2: the margin after a forced break is
                    // kept, a negative one too (WPT css-break
                    // `underflow-from-next-page-print`); margins forced at
                    // the same piece collapse (CSS 2.1 §8.3.1). It is the
                    // child's margin collapsed with those of its first
                    // descendants (WPT html `details-page-break-after-1-print`:
                    // the `<p>`'s margin collapses through `::details-content`).
                    let margin = leading_margin_chain(child);
                    piece.forced_margin = if piece.forced { collapse_two(piece.forced_margin, margin) } else { margin };
                    piece.forced = true;
                    piece.forced_page_left = piece.forced_page_left
                        .or(engine.requested_page_side(kind, child.style.break_before)).or(after_left);
                    piece.breakable = true;
                }
                let after = fragmentation_break_after(child, kind);
                break_after = after.forces(kind);
                after_left = engine.requested_page_side(kind, after);
            }
            // A box that holds only floats anchors them with its own
            // content: empty space breaks anywhere, an empty content box is a
            // point the floats run on from (WPT css-break
            // `tall-float-pushed-to-next-fragmentainer-003`,
            // `float-in-self-collapsing-block-000`).
            if split.pieces.len() == first && !floats.is_empty() {
                let content_bottom = layout.content_rect.bottom() - origin;
                let mut anchor = if content_bottom > content_top + 0.5 {
                    piece(PieceKind::Continuous, content_top, content_bottom)
                } else { piece(PieceKind::Leaf, content_top, content_top) };
                anchor.start_top = top;
                split.pieces.push(anchor);
            }
            if split.pieces.len() == first { return false; }
            if kind == FragmentKind::Page && !node.style.box_.height.is_auto()
                && node.used_overflow().1 == Overflow::Visible
                && split.pieces.last().is_some_and(|piece| piece.bottom > bottom + 0.5)
            {
                // Visible overflow paints past the fixed-height wrapper's
                // end, but the following sibling starts at the wrapper edge.
                split.boxes[index].growth = Growth::Consumed;
            }
            close_split_wrapper(node, origin, top, content_top, first, index, split);
            let mut forced = split.pieces.iter().enumerate().skip(first)
                .filter_map(|(index, piece)| piece.forced.then_some(index))
                .peekable();
            for (float_origin, next_piece, flow) in floats {
                let at = float_origin - origin;
                // A float's margin can place its measured border below a
                // following forced break. Keep its anchor on its own side
                // of the break and preserve its offset for placement.
                let end = if kind == FragmentKind::Page {
                    while forced.peek().is_some_and(|&index| index < next_piece) {
                        forced.next();
                    }
                    forced.peek().copied().unwrap_or(split.pieces.len())
                } else {
                    split.pieces.len()
                };
                let anchor = (first..end).rev().find(|&k| split.pieces[k].top <= at + 0.5)
                    .unwrap_or(first);
                split.parallel.push(ParallelFlow { anchor, origin: float_origin - split.rel_dy, flow,
                    kind: LaneKind::Float, last: anchor, offset: at, leads: true, use_row_segments: false });
            }
            return true;
        }
    }
    // Monolithic: moved whole.
    split.pieces.push(piece(PieceKind::Leaf, top, bottom));
    push_box(split, BoxKind::Leaf, Growth::Content);
    true
}

/// The top margin of `node` collapsed with those of its first in-flow
/// descendants that adjoin it (CSS 2.1 §8.3.1): what a forced break before
/// it keeps (css-break-3 §5.2). The chain stops at border or padding, a
/// formatting-context root, line content, a float, a non-block child and a
/// child with clearance (which does not collapse with its parent).
fn leading_margin_chain(node: &WebCore) -> f32 {
    let first_margin = node.layout.resolved_margin_top;
    let (mut positive, mut negative) = (first_margin.max(0.0), first_margin.min(0.0));
    let mut cur = node;
    let mut chained = false;
    for _ in 0..32 {
        if cur.layout.resolved_border_top + cur.layout.resolved_pad_top > 0.0 || node_establishes_bfc(cur)
            || !cur.layout.line_cache.is_empty() { break; }
        let Some(first) = cur.effective_children().iter().find(|c| in_column_flow(c)) else { break };
        if !first.style.is_block_level() || first.style.box_.float != Float::None || first.layout.has_clearance {
            break;
        }
        let margin = first.layout.resolved_margin_top;
        positive = positive.max(margin);
        negative = negative.min(margin);
        chained = true;
        cur = first;
    }
    if chained { positive + negative } else { first_margin }
}

/// Records in the column float contexts the fragments of the floats a split
/// column-flow child holds outside its formatting-context roots: they
/// belong to the multicol's formatting context, so later siblings clear
/// them in the columns they reach (CSS 2 §9.5.2; WPT css-break
/// `float-in-self-collapsing-block-000`). `columns` is the range the child
/// spans; `top` gives a column's document top.
#[inline(never)]
fn register_split_floats(node: &WebCore, fcs: &mut Vec<FloatContext>, column_x: &dyn Fn(usize) -> f32,
    top: &dyn Fn(usize) -> f32, column_for: &dyn Fn(Rect, Rect) -> Option<usize>, depth: usize) {
    if depth > 32 { return; }
    for child in node.effective_children() {
        // Split by now, so `is_parallel_float` no longer holds.
        if child.style.box_.float != Float::None && child.used_display() != Display::None
            && matches!(child.style.box_.position, Position::Static | Position::Relative)
        {
            let side = if child.style.box_.float == Float::Right { FloatSide::Right } else { FloatSide::Left };
            let (fragments, whole) = if child.layout.box_fragments.len() >= 2 {
                (child.layout.box_fragments.as_slice(), false)
            } else {
                (std::slice::from_ref(&child.layout.margin_rect), true)
            };
            for &rect in fragments {
                let border = if whole { child.layout.border_rect } else { rect };
                let Some(column) = column_for(rect, border) else { continue };
                while fcs.len() <= column {
                    let index = fcs.len();
                    fcs.push(FloatContext { floats: Vec::new(), origin_x: column_x(index), origin_y: top(index) });
                }
                let local = Rect::new(rect.x - column_x(column), rect.y - top(column), rect.w, rect.h);
                fcs[column].floats.push(crate::layout::FloatItem { rect: local, side: side.clone(),
                    clear: local.bottom(), shape: None, shape_margin: 0.0 });
            }
        } else if in_column_flow(child) && child.style.box_.float == Float::None && !node_establishes_bfc(child)
            && !matches!(child.used_display(), Display::FlowRoot | Display::Flex | Display::Grid | Display::Table)
        {
            register_split_floats(child, fcs, column_x, top, column_for, depth + 1);
        }
    }
}

/// A float inside a split box, which runs beside the flow as a
/// `ParallelFlow` from the piece where it starts (CSS 2 §9.5; css-break-3
/// §4: floats fragment in a fragmented flow). Here it moves with that
/// piece's column; it is laid out whole (`flatten_split_box` keeps a
/// non-root float monolithic).
fn is_parallel_float(child: &WebCore) -> bool {
    child.style.box_.float != Float::None
        && matches!(child.style.box_.position, Position::Static | Position::Relative)
        && child.used_display() != Display::None
        && child.layout.box_fragments.len() <= 1
}

/// Whether `node`'s in-flow content is one inline formatting context that
/// holds floats: inline-level content only (no in-flow block), some of it
/// not collapsible white space, and a float that runs beside the flow
/// (`is_parallel_float`), either a child or inside its inline boxes.
fn inline_run_with_floats(node: &WebCore) -> bool {
    let children = node.effective_children();
    !children.iter().any(is_in_flow_block)
        && children.iter().any(non_whitespace_in_flow_inline)
        && !inline_floats(node, 16.0, 16.0).is_empty()
}

/// The floats of `node`'s inline formatting context that run beside the
/// flow, as (path below `node`, the font size of their parent), in tree
/// order: its float children and those of its inline boxes.
fn inline_floats(node: &WebCore, font: f32, root_font_px: f32) -> Vec<(Vec<usize>, f32)> {
    fn walk(node: &WebCore, font: f32, root_font_px: f32, prefix: &mut Vec<usize>,
        out: &mut Vec<(Vec<usize>, f32)>, depth: usize) {
        if depth > 32 { return; }
        for (index, child) in node.effective_children().iter().enumerate() {
            prefix.push(index);
            if is_parallel_float(child) {
                out.push((prefix.clone(), font));
            } else if !child.is_text_node() && matches!(child.used_display(), Display::Inline | Display::Contents)
                && child.style.box_.float == Float::None
            {
                walk(child, child.style.font_size_px(font, root_font_px), root_font_px, prefix, out, depth + 1);
            }
            prefix.pop();
        }
    }
    let mut out = Vec::new();
    walk(node, node.style.font_size_px(font, root_font_px), root_font_px, &mut Vec::new(), &mut out, 0);
    out
}

/// CSS 2.1 §9.2.1.1, §9.4.2 in a column flow: a multicol target whose
/// content is inline-level boxes and floats is one inline formatting
/// context, not a list of column-flow items. Each inline child laid out as
/// an item of its own lost the lines around the floats (WPT css-break
/// `line-pushed-by-float-000`: an inline-block after a full-width float
/// sat beside it in the first column). Its children go into one anonymous
/// block, the column-flow item, whose lines and floats fragment together
/// (`flatten_float_lines`). The container's own pass unwraps it again
/// (`wrap_mixed_children_in_anonymous_blocks`); a later pass that sees
/// through the wrapper (`distribution_path_in`) stops above it instead.
/// Not with out-of-flow children, whose paths the container's pass holds.
fn wrap_inline_float_run(node: &mut WebCore, mut path: Vec<usize>, kind: FragmentKind) -> Vec<usize> {
    if kind != FragmentKind::Column { return path; }
    let target = child_at(node, &path);
    if target.tag == "anonymous-block" && !target.layout.details_content_box {
        if !path.is_empty() && inline_run_with_floats(target) { path.pop(); }
        return path;
    }
    if target.shadow_root.is_some() || target.skips_contents()
        || target.style.text.writing_mode != WritingMode::HorizontalTB
        || target.effective_children().iter().any(|child| matches!(child.style.box_.position,
            Position::Absolute | Position::Fixed))
        || !inline_run_with_floats(target)
        || super::inline_layout::supports_inline_columns(target, false)
    {
        return path;
    }
    let target = child_at_mut(node, &path);
    let mut anon = make_anonymous_block(target);
    anon.children = std::mem::take(&mut target.children);
    target.layout.line_cache.clear();
    target.layout.inline_runs.clear();
    target.children.push(anon);
    path
}

/// `flatten_split_box_inner` for a block whose inline formatting context
/// holds floats (`inline_floats`): its lines are `Line` pieces, as for any
/// paragraph; the space between them that floats pushed lines below
/// (CSS 2.1 §9.5: a line that does not fit beside a float moves down) is a
/// `Continuous` piece that breaks anywhere, as the space beside a float
/// does (css-break-3 §4.1); and each float is a `ParallelFlow` from the
/// piece where it starts, fragmenting on its own (css-break-3 §4). Laid
/// out whole, the first layout's lines and floats then map one to one onto
/// the columns (Chrome 157; WPT css-break `inline-with-float-001`).
/// `None` when the box does not qualify; `Some(false)` when a float cannot
/// be represented.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn flatten_float_lines(node: &WebCore, path: &[usize], origin: f32, parent_font: f32, root_font_px: f32,
    split: &mut SplitFlow, depth: usize, engine: &LayoutEngine, item: Option<Growth>) -> Option<bool> {
    let layout = &node.layout;
    let lines = &layout.line_cache;
    if item.is_some() || lines.is_empty() || !node.style.box_.height.is_auto()
        || node.style.text.writing_mode != WritingMode::HorizontalTB
        || node.style.is_line_clamp_container() || super::inline_layout::has_split_inline_flow(node)
        || node.effective_children().iter().any(is_in_flow_block)
    {
        return None;
    }
    let floats = inline_floats(node, parent_font, root_font_px);
    if floats.is_empty() { return None; }
    let top = layout.border_rect.y - origin;
    let content_top = layout.content_rect.y - origin;
    let mut content_bottom = layout.content_rect.bottom() - origin;
    let line_bottom = lines.last().map_or(0.0, |line| line.y + line.height - origin);
    if lines[0].y - origin < content_top - 0.5 || content_bottom < line_bottom - 0.5 { return None; }
    // Only a formatting-context root's auto height reaches its floats (CSS
    // 2.1 §10.6.3, §10.6.7). A column-flow item laid out on its own (the
    // anonymous block of `wrap_inline_float_run`) may come back sized to
    // them; below its last line it is their space, not the box's: they
    // overflow it (Chrome 157: WPT css-break `widows-orphans-022`, the box
    // ends with its widows; css-multicol `multicol-fill-balance-036`, where
    // that space balanced as breakable flow).
    let floats_bottom = floats.iter()
        .map(|(float_path, _)| child_at(node, float_path).layout.margin_rect.bottom() - origin)
        .fold(f32::NEG_INFINITY, f32::max);
    // A `<br clear>` reaches past the floats it clears in its own right
    // (CSS 2.1 §9.5.2; WPT CSS2 `floats-clear-multicol-001`).
    fn clearing_br(node: &WebCore, depth: usize) -> bool {
        depth < 32 && node.effective_children().iter().any(|child| (child.tag == "br"
            && child.style.box_.clear != Clear::None)
            || (child.style.box_.float == Float::None && clearing_br(child, depth + 1)))
    }
    let float_sized = !node_establishes_bfc(node) && content_bottom > line_bottom + 0.5 && !clearing_br(node, 0)
        && (content_bottom - floats_bottom).abs() <= 0.5
        && (node.style.box_.min_height.is_auto()
            || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0)));
    if float_sized { content_bottom = line_bottom; }
    let bottom_edges = layout.resolved_pad_bottom + layout.resolved_border_bottom;
    let bottom = if float_sized { line_bottom + bottom_edges } else { layout.border_rect.bottom() - origin };
    let piece = |kind, top: f32, bottom: f32| FlowPiece { kind, top, bottom, start_top: top, breakable: true,
        forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false };
    let first = split.pieces.len();
    let (n, orphans, widows) = (lines.len(), node.style.text.orphans.max(1) as usize,
        node.style.text.widows.max(1) as usize);
    let mut previous = content_top;
    for (i, line) in lines.iter().enumerate() {
        let (line_top, bottom) = (line.y - origin, line.y + line.height - origin);
        // A break between lines follows `orphans` and `widows`
        // (`flatten_split_box_inner`), on either side of the space floats
        // pushed the line down by.
        let breakable = i == 0 || i >= orphans && n - i >= widows;
        if line_top > previous + 0.5 {
            let mut gap = piece(PieceKind::Continuous, previous, line_top);
            gap.breakable = breakable;
            gap.avoided = !breakable;
            split.pieces.push(gap);
        }
        let mut line_piece = piece(PieceKind::Line, line_top, bottom);
        line_piece.breakable = breakable;
        line_piece.avoided = !breakable;
        split.pieces.push(line_piece);
        previous = previous.max(bottom);
    }
    // Floats reaching below the last line extend a block that contains them.
    if content_bottom > previous + 0.5 {
        split.pieces.push(piece(PieceKind::Continuous, previous, content_bottom));
    }
    split.pieces[first].start_top = top;
    let (clone_top, clone_bottom) = if node.style.rare().box_decoration_break
        == crate::types::BoxDecorationBreak::Clone { ((content_top - top).max(0.0), bottom_edges) }
        else { (0.0, 0.0) };
    let cb = (layout.content_rect.x, layout.content_rect.w);
    split.boxes.push(SplitBox { path: path.to_vec(), kind: BoxKind::Lines, top, bottom,
        content_top, bottom_edges, first, last: split.pieces.len() - 1, cb_x: cb.0, cb_w: cb.1,
        parent_font, clone_top, clone_bottom, repeats_table_sections: false, rel_dy: split.rel_dy, growth: Growth::Content });
    for (float_path, parent_font) in floats {
        let float = child_at(node, &float_path);
        let mut child_path = path.to_vec();
        child_path.extend_from_slice(&float_path);
        let float_origin = float.layout.border_rect.y;
        let mut flow = SplitFlow { pieces: Vec::new(), boxes: Vec::new(), tail: 0.0, largest_run: 0.0,
            parallel_from: None, kind: split.kind, rel_dy: split.rel_dy, parallel: Vec::new() };
        let margin = float.layout.margin_rect;
        if !flatten_split_box(float, child_path, float_origin, (margin.x, margin.w), parent_font, root_font_px,
            &mut flow, depth + 1, engine) { return Some(false); }
        let at = float_origin - origin;
        let anchor = (first..split.pieces.len()).rev().find(|&k| split.pieces[k].top <= at + 0.5).unwrap_or(first);
        split.parallel.push(ParallelFlow { anchor, origin: float_origin - split.rel_dy, flow, kind: LaneKind::Float,
            last: anchor, offset: at, leads: true, use_row_segments: false });
    }
    Some(true)
}

/// Whether a float lane of `split` lies inside one of its `Lines` boxes
/// (`flatten_float_lines`): laying those lines out again lays the float
/// out at its first-layout place, so the lanes are placed after the boxes.
fn float_lane_in_lines(split: &SplitFlow) -> bool {
    split.parallel.iter().any(|lane| lane.kind == LaneKind::Float && lane.flow.boxes.first().is_some_and(|float|
        split.boxes.iter().any(|b| b.kind == BoxKind::Lines && float.path.len() > b.path.len()
            && float.path.starts_with(&b.path))))
}

thread_local! {
    /// Float floors of the column-flow child being laid out again
    /// (`FloatFloorScope`): float node id and the lowest document y its
    /// margin top may take. Layout runs on one thread (no worker pool in
    /// `layout/`: a box's subtree is laid out by the call that lays the box
    /// out, on its thread; a parallel layout would need this table passed
    /// along), so a thread-local table reaches every float the re-layout places.
    static FLOAT_FLOORS: std::cell::RefCell<Vec<(u32, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
    static FORCED_PAGE_STARTS: std::cell::RefCell<Vec<(u32, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// (float-floor re-layouts, floats pushed again after one), for tests.
    static FLOAT_FLOOR_STATS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// Installs a float-floor table for its lifetime and restores the previous
/// one on drop, early returns and unwinding included. Every column flow
/// enters an empty one (`layout_columns`), so a nested multicol never sees
/// the floors of the flow around it.
struct FloatFloorScope {
    floors: Vec<(u32, f32)>,
    forced_page_starts: Vec<(u32, f32)>,
}

impl FloatFloorScope {
    fn enter(floors: Vec<(u32, f32)>) -> Self {
        Self::enter_with_starts(floors, Vec::new())
    }

    fn enter_with_starts(floors: Vec<(u32, f32)>, forced_page_starts: Vec<(u32, f32)>) -> Self {
        Self {
            floors: FLOAT_FLOORS.with(|table| table.replace(floors)),
            forced_page_starts: FORCED_PAGE_STARTS.with(|table| table.replace(forced_page_starts)),
        }
    }
}

impl Drop for FloatFloorScope {
    fn drop(&mut self) {
        FLOAT_FLOORS.with(|table| table.replace(std::mem::take(&mut self.floors)));
        FORCED_PAGE_STARTS.with(|table| table.replace(std::mem::take(&mut self.forced_page_starts)));
    }
}

fn forced_page_flow_start(node_id: u32) -> Option<f32> {
    if node_id == 0 { return None; }
    FORCED_PAGE_STARTS.with(|table| table.borrow().iter().find(|&&(id, _)| id == node_id)
        .map(|&(_, start)| start))
}

/// Return the start of each affected forced page in the initial measurement's
/// coordinates. Measuring the following block at that start shares the same
/// float context and admits only exclusions still active on the new sheet.
#[inline(never)]
fn nested_forced_page_starts(child: &WebCore, split: &SplitFlow, placement: &SplitPlacement,
    top: &dyn Fn(usize) -> f32) -> Vec<(u32, f32)> {
    if split.kind != FragmentKind::Page || split.parallel.is_empty() { return Vec::new(); }
    let origin = child.layout.border_rect.y;
    let first = placement.segments[placement.piece_segments[0].0];
    let offset = origin - top(first.column) - first.shift;
    split.pieces.iter().enumerate().skip(1).filter(|(_, piece)| piece.forced)
        .filter_map(|(index, piece)| {
            let segment = placement.segments[placement.piece_segments[index].0];
            if segment.column == first.column { return None; }
            let start = offset + top(segment.column) + piece.start_top + segment.shift - piece.forced_margin;
            let current = origin + piece.start_top;
            if start <= current + 0.01 { return None; }
            let overlaps = split.parallel.iter().filter(|lane| lane.kind == LaneKind::Float && lane.anchor < index)
                .filter_map(|lane| lane.flow.boxes.first())
                .any(|box_| {
                    let float = child_at(child, &box_.path);
                    let margin = float.layout.margin_rect;
                    margin.y < start && margin.bottom() > current
                });
            if !overlaps { return None; }
            split.boxes.iter().filter(|box_| box_.first == index && !box_.path.is_empty())
                .min_by_key(|box_| box_.path.len())
                .map(|box_| child_at(child, &box_.path).node_id)
                .filter(|&id| id != 0).map(|id| (id, start))
        }).collect()
}

/// The floor that a float-floor re-layout sets for float `node_id`
/// (`FloatFloorScope`): the lowest document y its margin top may take.
pub(crate) fn float_floor(node_id: u32) -> Option<f32> {
    if node_id == 0 { return None; }
    FLOAT_FLOORS.with(|table| table.borrow().iter().find(|(id, _)| *id == node_id).map(|&(_, floor)| floor))
}

#[cfg(test)]
pub(crate) fn float_floor_stats_for_test() -> (usize, usize) { FLOAT_FLOOR_STATS.with(std::cell::Cell::get) }

/// The floats of `split` (a column-flow child whose first-layout border
/// top is `origin`) that placement pushes below where the first layout put
/// them: a float that does not fit what is left of its column, being
/// monolithic or avoiding breaks inside, moves to the next one (css-break-3
/// §4.4; Chrome 157; WPT css-break `tall-float-pushed-to-next-fragmentainer-000`).
/// The first layout flowed lines and blocks around it where it was, so
/// those beside its old place are wrong. Per float: its node id and the
/// document y its margin top would need to move down to in the first
/// layout's coordinates (where its first fragment lands, counted along the
/// columns), the floor of a re-layout (`FloatFloorScope`). Mirrors
/// `apply_parallel_flows`.
#[inline(never)]
fn pushed_float_floors(child: &WebCore, split: &SplitFlow, placement: &SplitPlacement, cap: &dyn Fn(usize) -> f32)
    -> Vec<(u32, f32)> {
    let origin = child.layout.border_rect.y;
    let mut floors = Vec::new();
    for (index, lane) in split.parallel.iter().enumerate() {
        if lane.kind != LaneKind::Float || placement.lanes.get(index).is_some_and(Option::is_some)
            || lane.flow.pieces.is_empty() { continue; }
        let Some(root) = lane.flow.boxes.first() else { continue };
        let float = child_at(child, &root.path);
        if float.node_id == 0 { continue; }
        let offset = lane.origin - origin;
        let (segment, clones) = parallel_lane_start(split, placement, lane, offset, cap);
        let SplitSegment { column, shift, .. } = placement.segments[segment];
        let used = offset + shift;
        let lane_cap = |j: usize| {
            let height = cap(column + j);
            clones.map_or(height, |edges| edges.height(column + j, height))
        };
        let floor = |j: usize| clones.map_or(0.0, |edges| edges.floor(column + j));
        let occupied = used > 0.5 && !float_lane_leads(split, placement, lane, segment, offset);
        let sub = place_split_flow_floors(&lane.flow, &ColumnFlowEdges::default(), false, occupied, used,
            &lane_cap, &floor);
        #[cfg(test)]
        if std::env::var_os("WC_MC_TRACE_CLONED_FLOAT").is_some() {
            let (first, last) = placement.piece_segments[lane.anchor];
            eprintln!("clone float floor path={:?} anchor={} anchor_range={:?} offset={offset} selected={segment} column={column} used={used} occupied={occupied} parent_segments={:?} float_segments={:?}",
                root.path, lane.anchor, (first, last), placement.segments, sub.segments);
        }
        let Some(&landed) = sub.piece_segments.first().and_then(|&(s, _)| sub.segments.get(s)) else { continue };
        // Where its border top lands (`start_top`: a float's first piece may
        // start at its content top).
        let at = lane.flow.pieces[0].start_top + landed.shift;
        let pushed = if landed.column == 0 { at - used } else {
            (lane_cap(0) - used).max(0.0) + (1..landed.column).map(&lane_cap).sum::<f32>() + at
        };
        if pushed > 0.5 && pushed.is_finite() {
            let margin_top = float.layout.border_rect.y - float.layout.resolved_margin_top;
            floors.push((float.node_id, margin_top + pushed));
        }
    }
    floors
}

/// Marks the boxes from `child` down to each float of `floors` dirty, so a
/// re-layout places those floats again.
fn dirty_float_paths(child: &mut WebCore, floors: &[(u32, f32)], depth: usize) -> bool {
    if depth > 64 { return false; }
    let mut found = floors.iter().any(|&(id, _)| id == child.node_id && id != 0);
    for grandchild in child.effective_children_mut() {
        found |= dirty_float_paths(grandchild, floors, depth + 1);
    }
    if found { child.layout.layout_dirty = true; }
    found
}

/// Ends wrapper `split.boxes[index]`, whose pieces start at `first`.
fn close_split_wrapper(node: &WebCore, origin: f32, top: f32, content_top: f32, first: usize,
    index: usize, split: &mut SplitFlow) {
    // A sized wrapper's content below its last child is empty space
    // that breaks anywhere, like a childless block with a height
    // (css-break-3 §4.4): it continues into the next columns rather
    // than holding the last child's fragment open (WPT css-multicol
    // `column-rule-002`).
    let content_bottom = node.layout.content_rect.bottom() - origin;
    let children_bottom = split.pieces.last().map_or(content_top, |piece| piece.bottom);
    // Paged tables already distribute specified height among their rows.
    // Their trailing grid spacing stays at the table's edge.
    if !(split.kind == FragmentKind::Page && node.used_display() == Display::Table)
        && content_bottom > children_bottom + 0.5
        && (!node.style.box_.height.is_auto() || !(node.style.box_.min_height.is_auto()
            || matches!(node.style.box_.min_height, CssLength::Zero | CssLength::Px(0.0))))
    {
        split.pieces.push(FlowPiece { kind: PieceKind::Continuous, top: children_bottom,
            bottom: content_bottom, start_top: children_bottom, breakable: true, forced: false, forced_page_left: None,
            forced_margin: 0.0, avoided: false, avoid_inside: false });
    }
    // A box that clips its block-axis overflow ends the flow at its own end:
    // what overflows it is not fragmented and stays, clipped, in its last
    // fragment (Chrome 157: a 200px child of a 40px `overflow: clip` box in
    // 50px columns is one 200px fragment). Its pieces stop at that end.
    if node.used_overflow().1 == Overflow::Clip {
        let end = node.layout.border_rect.bottom() - origin;
        clip_flow_at(split, first, end, 0);
    }
    // A break before the wrapper's first piece starts at its top.
    let start = &mut split.pieces[first];
    start.start_top = start.start_top.min(top);
    split.boxes[index].last = split.pieces.len() - 1;
}

/// Ends `flow`'s pieces from `from` on, and those of the lanes anchored
/// there (at any depth, each in its own coordinates), at `end`
/// (`close_split_wrapper` for an `overflow: clip` box): the clipped
/// overflow of a grid or flex item's lines makes no more fragmentainers
/// (WPT css-page `margin-boxes/dimensions-008-print` reference).
fn clip_flow_at(flow: &mut SplitFlow, from: usize, end: f32, depth: usize) {
    if depth > 32 { return; }
    for piece in flow.pieces[from..].iter_mut().filter(|piece| piece.bottom > end + 0.01) {
        if piece.top >= end - 0.01 {
            // Clipped content never reaches the fragmentation line, so its
            // forced breaks open no fragmentainer either (WPT css-break
            // `grid-container-fragmentation-007/008`).
            piece.breakable = false;
            piece.avoided = false;
            piece.forced = false;
            piece.forced_page_left = None;
            piece.forced_margin = 0.0;
            piece.kind = PieceKind::Leaf;
        }
        piece.top = piece.top.min(end);
        piece.start_top = piece.start_top.min(end);
        piece.bottom = end;
    }
    for lane in flow.parallel.iter_mut().filter(|lane| lane.anchor >= from) {
        clip_flow_at(&mut lane.flow, 0, end - lane.offset, depth + 1);
    }
}

/// Flex and grid containers, which a fragmentation context splits between
/// their lines or rows and inside their items (css-flexbox-1 §12,
/// css-grid-1 §12).
fn is_split_container(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::Flex | Display::Grid | Display::Table)
}

/// The repeated header and footer of a split table (css-tables-3
/// fragmentation; CSS 2 §17.2: a UA may repeat them on each page): its
/// first in-flow part when that is a header group and its last when that is
/// a footer group, each with the block space a fragment keeps for it (the
/// section and the border spacing that separates it), measured in the grid
/// box (captions are left out: the parts are row groups and rows).
/// (child index, space, offset of the section in that space).
fn table_section_repeats(table: &WebCore, kind: FragmentKind) -> TableRepeats {
    let children = table.effective_children();
    let mut parts: Vec<usize> = (0..children.len()).filter(|&i| in_column_flow(&children[i])
        && matches!(children[i].used_display(), Display::TableRowGroup | Display::TableHeaderGroup
            | Display::TableFooterGroup | Display::TableRow)).collect();
    let clone = table.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone;
    if parts.len() < 2 || clone && kind != FragmentKind::Page { return (None, None); }
    parts.sort_by(|&a, &b| children[a].layout.border_rect.y.total_cmp(&children[b].layout.border_rect.y));
    let (content, _, border) = table.layout.principal_box_rects(table.used_display());
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    // The outside border spacing belongs to the original start/end of the
    // table grid. A repeated section reserves only the spacing toward the
    // body. Cloned border and padding already have their own fragment budget.
    let header = (children[first].used_display() == Display::TableHeaderGroup).then(|| {
        let next = children[parts[1]].layout.border_rect.y;
        let top = children[first].layout.border_rect.y;
        if kind == FragmentKind::Page {
            let inset = if clone { content.y - border.y } else { 0.0 };
            (first, (next - top).max(0.0), inset)
        } else {
            (first, (next - content.y).max(0.0), top - content.y)
        }
    });
    let footer = (children[last].used_display() == Display::TableFooterGroup).then(|| {
        let previous = children[parts[parts.len() - 2]].layout.border_rect.bottom();
        let section = children[last].layout.border_rect;
        let offset = section.y - previous;
        if kind == FragmentKind::Page {
            let inset = if clone { border.bottom() - content.bottom() } else { 0.0 };
            (last, (section.bottom() - previous).max(0.0), offset - inset)
        } else {
            (last, (content.bottom() - previous).max(0.0), offset)
        }
    });
    (header, footer)
}

/// Flattens a table into `split`: its captions are blocks, its row groups are
/// wrappers, and its rows break between each other (css-tables-3
/// fragmentation; css-break-3 §4.1 class A). Rows joined by a row-spanning
/// cell form one band; a band whose cells hold breaks is one piece that
/// breaks anywhere, with each column of cells a `ParallelFlow`; a band of
/// one cell flattens that cell in sequence. A repeated header or footer
/// (`table_section_repeats`) reserves its space in every fragment through
/// the table box's repeated edges, as `box-decoration-break: clone` does.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn flatten_split_table(node: &WebCore, path: &[usize], origin: f32, in_flow: &[usize], own_font: f32,
    root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine, index: usize) -> bool {
    let children = node.effective_children();
    if !children.iter().all(|child| oof_child_follows(node, child)) { return false; }
    let mut parts: Vec<usize> = Vec::with_capacity(in_flow.len());
    for &i in in_flow {
        match children[i].used_display() {
            Display::TableColumn | Display::TableColumnGroup => {}
            Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup | Display::TableRow
                | Display::TableCaption => parts.push(i),
            _ => return false,
        }
    }
    parts.sort_by(|&a, &b| children[a].layout.border_rect.y.total_cmp(&children[b].layout.border_rect.y));
    let (header, footer) = table_section_repeats(node, split.kind);
    split.boxes[index].repeats_table_sections = header.is_some() || footer.is_some();
    if let Some((_, space, _)) = header { split.boxes[index].clone_top += space; }
    if let Some((_, space, _)) = footer { split.boxes[index].clone_bottom += space; }
    let mut rows: Vec<usize> = Vec::new();
    let mut break_after = false;
    let mut after_left = None;
    let child_path = |i: usize| { let mut p = path.to_vec(); p.push(i); p };
    // A grid without rows, made tall by the table's height, is empty space
    // that breaks anywhere (css-break-3 §4.4; WPT css-break
    // `table/specified-block-size-003`).
    let mut empty_grid = node.layout.box_fragments.first().copied().filter(|grid| grid.h > 0.0
        && parts.iter().all(|&i| children[i].used_display() == Display::TableCaption));
    for (n, &i) in parts.iter().enumerate() {
        let part = &children[i];
        if let Some(grid) = empty_grid.filter(|grid| part.layout.border_rect.y >= grid.y - 0.5) {
            push_empty_grid(split, grid, origin);
            empty_grid = None;
        }
        if part.used_display() == Display::TableCaption {
            // A caption is a block of the table wrapper, before or after
            // its grid (css-tables-3 §3.6.2).
            let first = split.pieces.len();
            let margin = part.layout.margin_rect;
            if !flatten_split_box(part, child_path(i), origin, (margin.x, margin.w), own_font, root_font_px,
                split, depth + 1, engine) { return false; }
            if (break_after || engine.forced_break_before(part, split.kind))
                && let Some(piece) = split.pieces.get_mut(first)
            {
                piece.forced = true;
                piece.forced_page_left = piece.forced_page_left
                    .or(engine.requested_page_side(split.kind, part.style.break_before)).or(after_left);
                piece.breakable = true;
            }
            break_after = part.style.break_after.forces(split.kind);
            after_left = engine.requested_page_side(split.kind, part.style.break_after);
            continue;
        }
        if part.used_display() == Display::TableRow {
            rows.push(i);
            if parts.get(n + 1).is_some_and(|&next| children[next].used_display() == Display::TableRow) {
                continue;
            }
            if !flatten_table_rows(node, path, &std::mem::take(&mut rows), origin, own_font, root_font_px,
                split, depth, engine, &mut break_after, &mut after_left) { return false; }
            continue;
        }
        let first = split.pieces.len();
        let group = split.boxes.len();
        let layout = &part.layout;
        split.boxes.push(SplitBox { path: child_path(i), kind: BoxKind::Wrapper, top: layout.border_rect.y - origin,
            bottom: layout.border_rect.bottom() - origin, content_top: layout.content_rect.y - origin,
            bottom_edges: 0.0, first, last: first, cb_x: layout.margin_rect.x, cb_w: layout.margin_rect.w,
            parent_font: own_font, clone_top: 0.0, clone_bottom: 0.0, repeats_table_sections: false, rel_dy: split.rel_dy, growth: Growth::Content });
        let group_rows: Vec<usize> = part.effective_children().iter().enumerate()
            .filter(|(_, row)| in_column_flow(row)).map(|(r, _)| r).collect();
        if group_rows.iter().any(|&r| part.effective_children()[r].used_display() != Display::TableRow) {
            return false;
        }
        let group_font = part.style.font_size_px(own_font, root_font_px);
        if group_rows.is_empty() {
            split.pieces.push(FlowPiece { kind: PieceKind::Leaf, top: layout.border_rect.y - origin,
                bottom: layout.border_rect.bottom() - origin, start_top: layout.border_rect.y - origin,
                breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false });
        } else if !flatten_table_rows(part, &child_path(i), &group_rows, origin, group_font, root_font_px,
            split, depth + 1, engine, &mut break_after, &mut after_left) { return false; }
        // A forced break before or after a row group.
        if engine.forced_break_before(part, split.kind) && let Some(piece) = split.pieces.get_mut(first) {
            piece.forced = true;
            piece.forced_page_left = piece.forced_page_left.or(engine.requested_page_side(split.kind, part.style.break_before));
            piece.breakable = true;
        }
        break_after |= part.style.break_after.forces(split.kind);
        after_left = engine.requested_page_side(split.kind, part.style.break_after).or(after_left);
        // A repeated header or footer is not broken inside (Chrome).
        if header.is_some_and(|(h, ..)| h == i) || footer.is_some_and(|(f, ..)| f == i) {
            let top = layout.border_rect.y - origin;
            split.pieces.truncate(first);
            split.boxes.truncate(group + 1);
            split.parallel.retain(|lane| lane.anchor < first);
            split.pieces.push(FlowPiece { kind: PieceKind::Leaf, top, bottom: layout.border_rect.bottom() - origin,
                start_top: top, breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false });
            split.boxes[group].kind = BoxKind::Leaf;
        }
        split.boxes[group].last = split.pieces.len() - 1;
    }
    if let Some(grid) = empty_grid { push_empty_grid(split, grid, origin); }
    true
}

/// The grid box of a table without rows (`flatten_split_table`).
fn push_empty_grid(split: &mut SplitFlow, grid: Rect, origin: f32) {
    let (top, bottom) = (grid.y - origin, grid.bottom() - origin);
    split.pieces.push(FlowPiece { kind: PieceKind::Continuous, top, bottom, start_top: top, breakable: true,
        forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false });
}

/// Rows `rows` of `owner` (a table or row group at `owner_path`), flattened
/// band by band (`flatten_split_table`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn flatten_table_rows(owner: &WebCore, owner_path: &[usize], rows: &[usize], origin: f32, owner_font: f32,
    root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine,
    break_after: &mut bool, after_left: &mut Option<bool>) -> bool {
    let kind = split.kind;
    let children = owner.effective_children();
    let mut rows = rows.to_vec();
    rows.sort_by(|&a, &b| children[a].layout.border_rect.y.total_cmp(&children[b].layout.border_rect.y));
    let row_path = |r: usize| { let mut p = owner_path.to_vec(); p.push(r); p };
    // Each row's cells, and its block extent with its row-spanning cells.
    let mut cells: Vec<Vec<usize>> = Vec::with_capacity(rows.len());
    for &r in &rows {
        let row = &children[r];
        let list: Vec<usize> = row.effective_children().iter().enumerate()
            .filter(|(_, cell)| in_column_flow(cell)).map(|(c, _)| c).collect();
        if list.iter().any(|&c| !matches!(row.effective_children()[c].used_display(),
            Display::TableCell | Display::TableHeaderCell))
            || !row.effective_children().iter().all(|cell| oof_child_follows(row, cell))
        {
            return false;
        }
        cells.push(list);
    }
    let mut avoid_after = false;
    let extent = |n: usize| {
        let row = &children[rows[n]];
        cells[n].iter().fold(row.layout.border_rect.bottom(),
            |bottom, &c| bottom.max(row.effective_children()[c].layout.border_rect.bottom()))
    };
    let mut start = 0;
    while start < rows.len() {
        let mut end = start + 1;
        let mut bottom = extent(start);
        while end < rows.len() && children[rows[end]].layout.border_rect.y < bottom - 0.5 {
            bottom = bottom.max(extent(end));
            end += 1;
        }
        let first = split.pieces.len();
        let band_top = children[rows[start]].layout.border_rect.y - origin;
        let side = |before: bool| rows[start..end].iter().rev().flat_map(|&index| {
            let row = &children[index];
            row.effective_children().iter().rev().chain(std::iter::once(row))
        }).find_map(|node| engine.requested_page_side(kind,
            if before { node.style.break_before } else { node.style.break_after }));
        let forced_left = side(true).or(*after_left);
        *after_left = side(false);
        let forced = *break_after || rows[start..end].iter().any(|&r| engine.forced_break_before(&children[r], kind)
            || children[r].effective_children().iter().any(|cell| engine.forced_break_before(cell, kind)));
        *break_after = rows[start..end].iter().any(|&r| children[r].style.break_after.forces(kind)
            || children[r].effective_children().iter().any(|cell| cell.style.break_after.forces(kind)));
        let avoid = rows[start..end].iter().any(|&r| children[r].style.break_inside.avoids(kind));
        // `break-before`/`break-after: avoid` on rows and their cells apply
        // between rows (css-break-3 §3.2; WPT css-break
        // `table/break-avoidance-001`).
        let avoid_before = std::mem::take(&mut avoid_after)
            || rows[start..end].iter().any(|&r| children[r].style.break_before.avoids(kind)
                || children[r].effective_children().iter().any(|cell| cell.style.break_before.avoids(kind)));
        avoid_after = rows[start..end].iter().any(|&r| children[r].style.break_after.avoids(kind)
            || children[r].effective_children().iter().any(|cell| cell.style.break_after.avoids(kind)));
        // (row n, cell index, border box), by top.
        let mut members: Vec<(usize, usize, Rect)> = Vec::new();
        for n in start..end {
            let row = &children[rows[n]];
            members.extend(cells[n].iter().map(|&c| (n, c, row.effective_children()[c].layout.border_rect)));
        }
        members.sort_by(|a, b| a.2.y.total_cmp(&b.2.y).then(a.2.x.total_cmp(&b.2.x)));
        let row_layout = |n: usize| &children[rows[n]].layout;
        let push_row = |split: &mut SplitFlow, n: usize, kind: BoxKind, first: usize, last: usize| {
            let layout = row_layout(n);
            split.boxes.push(SplitBox { path: row_path(rows[n]), kind, top: layout.border_rect.y - origin,
                bottom: layout.border_rect.bottom() - origin, content_top: layout.content_rect.y - origin,
                bottom_edges: 0.0, first, last, cb_x: layout.margin_rect.x, cb_w: layout.margin_rect.w,
                parent_font: owner_font, clone_top: 0.0, clone_bottom: 0.0, repeats_table_sections: false, rel_dy: split.rel_dy, growth: Growth::Content });
        };
        let row_font = |n: usize| children[rows[n]].style.font_size_px(owner_font, root_font_px);
        let cell_cb = |n: usize, c: usize| {
            let margin = children[rows[n]].effective_children()[c].layout.margin_rect;
            (margin.x, margin.w)
        };
        let cell_path = |n: usize, c: usize| { let mut p = row_path(rows[n]); p.push(c); p };
        if end == start + 1 && members.len() == 1 && !avoid {
            // One cell: its content is the row's sequence.
            let row_box = split.boxes.len();
            push_row(split, start, BoxKind::Wrapper, first, first);
            let (n, c, _) = members[0];
            if !flatten_split_box(&children[rows[n]].effective_children()[c], cell_path(n, c), origin, cell_cb(n, c),
                row_font(n), root_font_px, split, depth + 2, engine) { return false; }
            split.boxes[row_box].last = split.pieces.len() - 1;
        } else {
            let group: Vec<(usize, Rect)> = members.iter().enumerate().map(|(m, &(.., rect))| (m, rect)).collect();
            let lanes = split_lanes(&group);
            if lanes.iter().any(|lane| lane.windows(2).any(|w| group[w[1]].1.y < group[w[0]].1.bottom() - 0.5)) {
                return false;
            }
            let mut flows = Vec::with_capacity(lanes.len());
            let mut breakable = false;
            if !avoid {
                for lane in &lanes {
                    let lane_origin = group[lane[0]].1.y;
                    let mut flow = SplitFlow { pieces: Vec::new(), boxes: Vec::new(), tail: 0.0, largest_run: 0.0,
                        parallel_from: None, kind, rel_dy: split.rel_dy, parallel: Vec::new() };
                    // A cell fills its row (css-tables-3 §3.8), grown or not.
                    for &m in lane {
                        let (n, c, _) = members[m];
                        if !flatten_split_box_as(&children[rows[n]].effective_children()[c], cell_path(n, c),
                            lane_origin, cell_cb(n, c), row_font(n), root_font_px, &mut flow, depth + 2, engine,
                            Some(Growth::Stretch))
                        { return false; }
                    }
                    breakable |= !flow.parallel.is_empty() || flow.pieces.iter().enumerate()
                        .any(|(k, piece)| piece.kind == PieceKind::Continuous || k > 0 && (piece.breakable || piece.avoided));
                    flows.push((lane_origin, flow));
                }
            }
            let (anchor, last) = push_row_pieces(split, band_top, bottom - origin, breakable, &flows, origin, false);
            for n in start..end {
                push_row(split, n, if breakable { BoxKind::Wrapper } else { BoxKind::Leaf }, anchor, last);
            }
            if breakable {
                let rel_dy = split.rel_dy;
                split.parallel.extend(flows.into_iter().map(|(lane_origin, flow)| ParallelFlow { anchor,
                    origin: lane_origin - rel_dy, flow, kind: LaneKind::Row, last, offset: lane_origin - origin,
                    leads: false, use_row_segments: false }));
            }
        }
        if forced && let Some(piece) = split.pieces.get_mut(first) {
            piece.forced = true;
            piece.forced_page_left = piece.forced_page_left.or(forced_left);
            piece.breakable = true;
        } else if avoid_before && start > 0 {
            split.pieces[first].breakable = false;
            split.pieces[first].avoided = true;
        }
        split.pieces[first].start_top = split.pieces[first].start_top.min(band_top);
        start = end;
    }
    true
}

/// Flattens `child`, an item of a sequence down the block axis (a
/// single-line flexbox, a grid column, a line of a multi-line column
/// flexbox), into `split` at `origin`; `followed` when an item follows it.
/// An item whose content overflows it runs that overflow on beside the
/// items after it (css-break-3 §4.1 parallel flow; WPT css-break
/// `flexbox/single-line-column-flex-fragmentation-053`): it is a lane
/// anchored at its own box. So does the content of an item that fragments
/// and does not grow (`Growth::Consumed`): its box is empty space that
/// breaks anywhere, consuming the columns it covers, and what follows
/// starts at its end, not its content's (css-break-3 §4.4; WPT css-break
/// `flexbox/single-line-column-flex-fragmentation-011`,
/// `grid/grid-item-fragmentation-014`). The last overflowing item of auto
/// size simply continues the sequence.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn flatten_sequence_item(node: &WebCore, child: &WebCore, path: Vec<usize>, origin: f32, cb: (f32, f32),
    own_font: f32, root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine,
    followed: bool) -> bool {
    let child_first = split.pieces.len();
    let (boxes, lanes) = (split.boxes.len(), split.parallel.len());
    let growth = item_growth(child, node, false);
    if !flatten_split_box_as(child, path.clone(), origin, cb, own_font, root_font_px, split, depth + 1, engine,
        Some(growth)) { return false; }
    let rect = child.layout.border_rect;
    let consumed = growth == Growth::Consumed
        && matches!(split.boxes.get(boxes).map(|b| b.kind), Some(BoxKind::Lines | BoxKind::Wrapper));
    if consumed || followed
        && split.pieces[child_first..].iter().any(|piece| piece.bottom > rect.bottom() - origin + 0.5)
    {
        split.pieces.truncate(child_first);
        split.boxes.truncate(boxes);
        split.parallel.truncate(lanes);
        let mut flow = SplitFlow { pieces: Vec::new(), boxes: Vec::new(), tail: 0.0, largest_run: 0.0,
            parallel_from: None, kind: split.kind, rel_dy: split.rel_dy, parallel: Vec::new() };
        if !flatten_split_box_as(child, path, rect.y, cb, own_font, root_font_px, &mut flow, depth + 1, engine,
            Some(growth)) { return false; }
        let (top, bottom) = (rect.y - origin, rect.bottom() - origin);
        let kind = if consumed { PieceKind::Continuous } else { PieceKind::Leaf };
        split.pieces.push(FlowPiece { kind, top, bottom, start_top: top,
            breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false });
        split.parallel.push(ParallelFlow { anchor: child_first, origin: rect.y - split.rel_dy, flow,
            kind: LaneKind::Overflow, last: child_first, offset: rect.y - origin, leads: true, use_row_segments: false });
    }
    true
}

/// How flex or grid item `item` of `container` responds to breaks inside
/// it, from its style and first layout (`Growth`). `row`: it is one of
/// several lanes of a row group. A definite `height`, or content that
/// overflows its box (a definite track, a definite stretched cross size, a
/// flexed size below its content), keeps its size: `Consumed`. A box
/// stretched past its content in a row of lanes follows the row
/// (`Stretch`); alone in its row only something definite made it taller,
/// so it keeps its size too. Otherwise its size is its content's
/// (`Content`). Chrome 157 agrees on each case (`agent-tools/mcr7/c/grows2.html`:
/// auto, 1fr and fit-content rows of an auto-height grid grow; a 200px
/// track, `height`, a definite row flexbox's stretch and `minmax(0, 1fr)` in
/// a definite grid do not).
fn item_growth(item: &WebCore, container: &WebCore, row: bool) -> Growth {
    let layout = &item.layout;
    let content_bottom = layout.content_rect.bottom();
    let content_end = match layout.line_cache.last() {
        Some(line) => line.y + line.height,
        None => item.effective_children().iter().filter(|child| in_column_flow(child))
            .map(|child| child.layout.margin_rect.bottom()).fold(layout.content_rect.y, f32::max),
    };
    // An item of a column flexbox of indefinite height grows with its
    // content even when flexing made it shorter than that content, unless
    // both its height and the flex basis it takes are definite: its
    // fragmented size is its content's (WPT css-break
    // `flexbox/single-line-column-flex-fragmentation-050`, `-052`, `-054`,
    // `-055`; `-051` keeps a definite basis and height; a definite container
    // keeps it, `-053`).
    let column_flex = container.used_display() == Display::Flex
        && matches!(container.style.layout.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse);
    let basis = &item.style.layout.flex_basis;
    let definite_basis = basis.is_auto() || matches!(basis, CssLength::Px(_) | CssLength::Percent(_));
    if column_flex && container.style.box_.height.is_auto()
        && (item.style.box_.height.is_auto() || !definite_basis)
    {
        return Growth::Content;
    }
    if !item.style.box_.height.is_auto() || content_end > content_bottom + 0.5 { return Growth::Consumed; }
    if row && stretches_in_block_axis(item, container) { return Growth::Stretch; }
    if !row && content_end < content_bottom - 0.5 { return Growth::Consumed; }
    Growth::Content
}

/// Whether `item` stretches to its row's block size (css-align-3 §6.1): a
/// grid item or an item of a row flexbox whose `align-self` resolves to
/// `stretch` (or `normal`), with an auto height and no auto block margins.
fn stretches_in_block_axis(item: &WebCore, container: &WebCore) -> bool {
    if container.used_display() == Display::Flex
        && !matches!(container.style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
    {
        return false;
    }
    let stretch = match item.style.layout.align_self {
        AlignSelf::Auto => container.style.layout.align_items == AlignItems::Stretch,
        AlignSelf::Stretch => true,
        _ => false,
    };
    stretch && item.style.box_.height.is_auto() && !item.style.spacing.margin_top.is_auto()
        && !item.style.spacing.margin_bottom.is_auto()
}

/// The lanes of a row group (members sorted by top): members whose inline
/// extents overlap, connected, each a sequence down the block axis (a
/// column flex line, a grid column within rows that spanning items join).
/// Indices into `group`, each lane sorted by top.
fn split_lanes(group: &[(usize, Rect)]) -> Vec<Vec<usize>> {
    let mut lane_of: Vec<usize> = (0..group.len()).collect();
    fn root(lane_of: &mut [usize], mut k: usize) -> usize {
        while lane_of[k] != k { lane_of[k] = lane_of[lane_of[k]]; k = lane_of[k]; }
        k
    }
    for a in 0..group.len() {
        for b in a + 1..group.len() {
            let (ra, rb) = (group[a].1, group[b].1);
            if ra.x < rb.right() - 0.5 && rb.x < ra.right() - 0.5 {
                let (x, y) = (root(&mut lane_of, a), root(&mut lane_of, b));
                lane_of[x.max(y)] = x.min(y);
            }
        }
    }
    let mut lanes: Vec<Vec<usize>> = Vec::new();
    let mut lane_index: Vec<Option<usize>> = vec![None; group.len()];
    for k in 0..group.len() {
        let r = root(&mut lane_of, k);
        match lane_index[r] {
            Some(lane) => lanes[lane].push(k),
            None => { lane_index[r] = Some(lanes.len()); lanes.push(vec![k]); }
        }
    }
    lanes
}

/// The pieces of a row of lanes side by side (`top`..`bottom`, relative to
/// the flow origin `origin` the lanes' own origins are documents ys for).
/// A row whose lanes cannot break is one monolithic piece. Otherwise it
/// breaks anywhere below its head: the tallest run any lane must start
/// with before its first break, which moves the whole row to the next
/// fragmentainer when it does not fit (Chrome: an item that cannot start
/// there takes its line or row along; WPT css-break
/// `flexbox/single-line-row-flex-fragmentation-014`). Returns the first
/// (anchor) and last piece.
fn push_row_pieces(split: &mut SplitFlow, top: f32, bottom: f32, breakable: bool,
    lanes: &[(f32, SplitFlow)], origin: f32, independent_heads: bool) -> (usize, usize) {
    let piece = |kind, top: f32, bottom: f32| FlowPiece { kind, top, bottom, start_top: top, breakable: true,
        forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false };
    let first = split.pieces.len();
    if !breakable {
        split.pieces.push(piece(PieceKind::Leaf, top, bottom));
        return (first, first);
    }
    let head = lanes.iter().filter(|(lane_origin, _)| !independent_heads || *lane_origin - origin <= top + 0.5)
        .map(|(lane_origin, flow)| {
        let pieces = &flow.pieces;
        let Some(start) = pieces.first() else { return 0.0 };
        let run = if start.kind == PieceKind::Continuous && !start.avoid_inside { start.top } else {
            // An avoided break (`orphans`, `widows`, `break-*: avoid`) is
            // still one: the lane relaxes it when nothing else fits
            // (css-break-3 §4.4; WPT css-break `grid/grid-item-fragmentation-023`).
            let end = (1..pieces.len()).find(|&k| pieces[k].breakable || pieces[k].avoided)
                .unwrap_or(pieces.len());
            pieces[end - 1].bottom + if end == pieces.len() { flow.tail } else { 0.0 }
        };
        lane_origin - origin - top + run
    }).fold(0.0f32, f32::max);
    if head > 0.5 && head < bottom - top - 0.5 {
        split.pieces.push(piece(PieceKind::Leaf, top, top + head));
        split.pieces.push(piece(PieceKind::Continuous, top + head, bottom));
        (first, first + 1)
    } else {
        split.pieces.push(piece(if head > 0.5 { PieceKind::Leaf } else { PieceKind::Continuous }, top, bottom));
        (first, first)
    }
}

fn split_group_end(members: &[(usize, Rect)], start: usize, single_group: bool) -> (usize, f32) {
    let mut end = start + 1;
    let mut group_bottom = members[start].1.bottom();
    while end < members.len() && (single_group || members[end].1.y < group_bottom - 0.5) {
        group_bottom = group_bottom.max(members[end].1.bottom());
        end += 1;
    }
    (end, group_bottom)
}

fn has_trailing_flex_break(node: &WebCore) -> bool {
    node.used_display() == Display::Flex && node.style.text.writing_mode == WritingMode::HorizontalTB
        && (node.style.layout.flex_wrap == FlexWrap::Nowrap
            || matches!(node.style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse))
}

/// A flexbox propagates the last row's or column item's break to its block
/// end (css-flexbox-1 §12). Use the row groups that its splitter uses.
fn fragmentation_break_after(node: &WebCore, kind: FragmentKind) -> BreakValue {
    let authored = node.style.break_after;
    if kind != FragmentKind::Page || !has_trailing_flex_break(node)
        || authored.required_page_left(false).is_some()
    {
        return authored;
    }
    let mut fallback = authored;
    let mut pending = vec![node];
    while let Some(item) = pending.pop() {
        let value = item.style.break_after;
        if value.required_page_left(false).is_some() { return value; }
        if value.forces(kind) { fallback = value; }
        if !has_trailing_flex_break(item) { continue; }
        let children = item.effective_children();
        let inflow = children.iter().enumerate().filter(|(_, child)| in_column_flow(child));
        let direction = item.style.layout.flex_direction;
        if matches!(direction, FlexDirection::Column | FlexDirection::ColumnReverse) {
            if let Some((_, last)) = inflow.max_by(|(left_index, left), (right_index, right)| {
                let order = (left.style.layout.order, left_index).cmp(&(right.style.layout.order, right_index));
                if direction == FlexDirection::ColumnReverse { order.reverse() } else { order }
            }) {
                pending.push(last);
            }
            continue;
        }
        let mut members: Vec<_> = inflow
            .map(|(index, child)| (index, child.layout.border_rect)).collect();
        if members.is_empty() { continue; }
        members.sort_by(|a, b| a.1.y.total_cmp(&b.1.y).then(a.1.x.total_cmp(&b.1.x)));
        let mut start = 0;
        loop {
            let (end, _) = split_group_end(&members, start, item.style.layout.flex_wrap == FlexWrap::Nowrap);
            if end == members.len() { break; }
            start = end;
        }
        let trailing = &mut members[start..];
        trailing.sort_by_key(|&(index, _)| (children[index].style.layout.order, index));
        pending.extend(trailing.iter().map(|&(index, _)| &children[index]));
    }
    fallback
}

/// Flattens the in-flow children of a flex or grid container into `split`
/// (css-break-3 §4.1 class A breaks between rows and lines; css-grid-1
/// §12, css-flexbox-1 §12). Members whose block extents overlap form a row
/// group (a grid row, rows joined by a spanning item, a flex line, all the
/// lines of a multi-line column flexbox). A group with one lane is a
/// sequence like a block's children. Lanes side by side fragment each on
/// its own: the group is one piece that breaks anywhere and each lane is
/// a `ParallelFlow` anchored there, or, when nothing in it can break, one
/// monolithic piece that moves its members. Returns false when the members
/// cannot be represented (the container then stays whole).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn flatten_split_container(node: &WebCore, path: &[usize], origin: f32, in_flow: &[usize],
    own_font: f32, root_font_px: f32, split: &mut SplitFlow, depth: usize, engine: &LayoutEngine) -> bool {
    let kind = split.kind;
    let children = node.effective_children();
    if !children.iter().all(|child| oof_child_follows(node, child))
        || in_flow.iter().any(|&i| children[i].style.box_.position == Position::Sticky
            || children[i].layout.box_fragments.len() > 1)
    {
        return false;
    }
    let mut members: Vec<(usize, Rect)> = in_flow.iter().map(|&i| (i, children[i].layout.border_rect)).collect();
    if members.iter().any(|(_, r)| ![r.x, r.y, r.w, r.h].into_iter().all(f32::is_finite)) { return false; }
    let content_top = node.layout.content_rect.y;
    let page_rows = node.layout.page_flex_rows();
    let measured_rows = kind == FragmentKind::Page && node.used_display() == Display::Flex
        && !page_rows.is_empty() && members.iter().all(|&(index, rect)| {
            page_rows.get(index).copied().flatten().is_some_and(|row| {
                rect.y >= content_top + row.top - 0.5 && rect.bottom() <= content_top + row.bottom + 0.5
            })
        });
    members.sort_by(|a, b| {
        let row_order = if measured_rows {
            let (left, right) = (page_rows[a.0].unwrap(), page_rows[b.0].unwrap());
            left.top.total_cmp(&right.top).then(left.index.cmp(&right.index))
        } else {
            std::cmp::Ordering::Equal
        };
        row_order.then(a.1.y.total_cmp(&b.1.y)).then(a.1.x.total_cmp(&b.1.x))
    });
    // An item's containing block is its grid area or flex line slot: its
    // margin box, which a split paragraph item is laid out in again.
    let item_cb = |i: usize| { let margin = children[i].layout.margin_rect; (margin.x, margin.w) };
    let child_path = |i: usize| { let mut p = path.to_vec(); p.push(i); p };
    let mut break_after = false;
    let mut after_left = None;
    let mut avoid_after = false;
    let flow_end = node.layout.content_rect.y - origin;
    let keep_column_item_margin = kind == FragmentKind::Page && node.used_display() == Display::Flex
        && node.style.layout.flex_wrap == FlexWrap::Nowrap
        && matches!(node.style.layout.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse);
    // The lines of a multi-line column flexbox run down the block axis side
    // by side, each its own sequence from the container's top: one group
    // whose lanes are the lines, however their items' rows happen to line up
    // (an item pushed in one line does not move the other's; WPT css-break
    // `flexbox/multi-line-column-flex-fragmentation-015`).
    let column_lines = node.used_display() == Display::Flex
        && matches!(node.style.layout.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse)
        && split_lanes(&members).len() > 1;
    let mut start = 0;
    while start < members.len() {
        let (end, group_top, group_bottom) = if measured_rows {
            let row = page_rows[members[start].0].unwrap();
            let length = members[start..].iter().take_while(|&&(index, _)| page_rows[index] == Some(row)).count();
            (start + length, content_top + row.top - origin, content_top + row.bottom)
        } else {
            let (end, bottom) = split_group_end(&members, start, column_lines);
            (end, members[start].1.y - origin, bottom)
        };
        let group = &members[start..end];
        let lanes = split_lanes(group);
        #[cfg(test)]
        if kind == FragmentKind::Page && node.used_display() == Display::Flex
            && matches!(node.style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
            && std::env::var_os("WC_TRACE_PAGE_FLEX_LINES").is_some()
        {
            eprintln!("PAGE-FLEX-SPLIT container={:?} group={group:?} lanes={lanes:?}",
                node.layout.border_rect);
        }
        // `break-before`/`break-after: avoid` between rows and lines
        // (css-break-3 §3.2).
        // The items at the group's edges: the first and last of each line
        // for the lines of a column flexbox, every item of a row.
        let heads: Vec<usize> = if column_lines { lanes.iter().map(|lane| group[lane[0]].0).collect() }
            else { group.iter().map(|&(i, _)| i).collect() };
        let tails: Vec<usize> = if column_lines { lanes.iter().filter_map(|lane| lane.last()).map(|&m| group[m].0).collect() }
            else { heads.clone() };
        let avoid_before = std::mem::take(&mut avoid_after)
            || heads.iter().any(|&i| children[i].style.break_before.avoids(kind));
        avoid_after = tails.iter().any(|&i| children[i].style.break_after.avoids(kind));
        // Space above the first row that no item fills (an empty part of a
        // track above an end-aligned item) breaks anywhere, like empty block
        // space (css-break-3 §4.4; WPT css-break
        // `grid/grid-item-fragmentation-004`). Gaps between rows and lines
        // stay between pieces, so a break truncates them (css-align-3 §8.1;
        // WPT css-break `flexbox/multi-line-row-flex-fragmentation-084`).
        if start == 0 && group_top > flow_end + 0.5 {
            split.pieces.push(FlowPiece { kind: PieceKind::Continuous, top: flow_end, bottom: group_top,
                start_top: flow_end, breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false });
        }
        let group_first = split.pieces.len();
        // Each lane runs down the block axis.
        if lanes.iter().any(|lane| lane.windows(2).any(|w| group[w[1]].1.y < group[w[0]].1.bottom() - 0.5)) {
            return false;
        }
        if lanes.len() == 1 {
            for (k, &(i, _)) in group.iter().enumerate() {
                let followed = start + k + 1 < members.len();
                let child = &children[i];
                let child_first = split.pieces.len();
                if !flatten_sequence_item(node, child, child_path(i), origin, item_cb(i), own_font, root_font_px,
                    split, depth, engine, followed) { return false; }
                if (break_after || engine.forced_break_before(child, kind))
                    && let Some(piece) = split.pieces.get_mut(child_first)
                {
                    // css-break-3 §5.2: the margin after a forced break is
                    // kept, a negative one too (WPT css-break
                    // `underflow-from-next-page-print`); margins forced at
                    // the same piece collapse (CSS 2.1 §8.3.1).
                    let margin = child.layout.resolved_margin_top;
                    piece.forced_margin = if piece.forced { collapse_two(piece.forced_margin, margin) } else { margin };
                    piece.forced = true;
                    piece.forced_page_left = piece.forced_page_left
                        .or(engine.requested_page_side(kind, child.style.break_before)).or(after_left);
                    piece.breakable = true;
                }
                if keep_column_item_margin && start + k > 0
                    && let Some(piece) = split.pieces.get_mut(child_first).filter(|piece| !piece.forced)
                {
                    // Gaps end at the break. The next flex item's own
                    // non-collapsing margin belongs to its leading edge.
                    piece.start_top -= child.layout.resolved_margin_top.max(0.0);
                }
                let after = fragmentation_break_after(child, kind);
                break_after = after.forces(kind);
                after_left = engine.requested_page_side(kind, after);
            }
        } else {
            // A delayed item in a measured flex row starts in the page that
            // holds its own offset. Its head does not move the whole row.
            let independent_heads = measured_rows && heads.iter().any(|&i|
                children[i].layout.resolved_margin_top > 0.5);
            let mut forced = break_after || heads.iter().any(|&i| engine.forced_break_before(&children[i], kind));
            let mut forced_left = heads.iter().rev().find_map(|&i|
                engine.requested_page_side(kind, children[i].style.break_before)).or(after_left);
            (break_after, after_left) = tails.iter().fold((false, None), |(forced, side), &i| {
                let after = fragmentation_break_after(&children[i], kind);
                (forced || after.forces(kind), engine.requested_page_side(kind, after).or(side))
            });
            let mut flows = Vec::with_capacity(lanes.len());
            let mut leads = Vec::with_capacity(lanes.len());
            let mut breakable = independent_heads;
            for lane in &lanes {
                let lane_origin = group[lane[0]].1.y;
                let mut flow = SplitFlow { pieces: Vec::new(), boxes: Vec::new(), tail: 0.0, largest_run: 0.0,
                    parallel_from: None, kind, rel_dy: split.rel_dy, parallel: Vec::new() };
                for (n, &m) in lane.iter().enumerate() {
                    let i = group[m].0;
                    // A flex line is a sequence of items, as a single line is.
                    if column_lines {
                        let item_first = flow.pieces.len();
                        if !flatten_sequence_item(node, &children[i], child_path(i), lane_origin, item_cb(i),
                            own_font, root_font_px, &mut flow, depth, engine, n + 1 < lane.len()) { return false; }
                        // Breaks between the items of a line follow their
                        // `break-*` values as in a single line (css-break-3
                        // §3.1, §3.2).
                        if n > 0 && let Some(piece) = flow.pieces.get_mut(item_first) {
                            let before = &children[group[lane[n - 1]].0].style.break_after;
                            if before.forces(kind) || engine.forced_break_before(&children[i], kind) {
                                piece.forced = true;
                                piece.forced_page_left = piece.forced_page_left
                                    .or(engine.requested_page_side(kind, children[i].style.break_before))
                                    .or(engine.requested_page_side(kind, *before));
                                piece.breakable = true;
                            } else if before.avoids(kind) || children[i].style.break_before.avoids(kind) {
                                piece.breakable = false;
                                piece.avoided = true;
                            }
                        }
                        continue;
                    }
                    if !flatten_split_box_as(&children[i], child_path(i), lane_origin, item_cb(i), own_font,
                        root_font_px, &mut flow, depth + 1, engine, Some(item_growth(&children[i], node, true)))
                    { return false; }
                }
                breakable |= !flow.parallel.is_empty() || flow.pieces.iter().enumerate()
                    .any(|(k, piece)| piece.kind == PieceKind::Continuous || k > 0 && (piece.breakable || piece.avoided));
                // A forced break at the start of a lane's first item applies
                // before the row (css-break-3 §3.1 propagation; WPT css-break
                // `flexbox/multi-line-row-flex-fragmentation-025`).
                if let Some(piece) = flow.pieces.first() {
                    forced |= piece.forced;
                    forced_left = piece.forced_page_left.or(forced_left);
                }
                flows.push((lane_origin, flow));
                leads.push(children[group[lane[0]].0].layout.resolved_margin_top > 0.5
                    || independent_heads && lane_origin - origin > group_top + 0.5);
            }
            let (anchor, last) = push_row_pieces(split, group_top, group_bottom - origin,
                breakable, &flows, origin, independent_heads);
            split.pieces[anchor].forced = forced;
            split.pieces[anchor].forced_page_left = forced_left;
            if breakable {
                let rel_dy = split.rel_dy;
                split.parallel.extend(flows.into_iter().zip(leads).map(|((lane_origin, flow), leads)| ParallelFlow {
                    anchor, origin: lane_origin - rel_dy, flow, kind: LaneKind::Row, last, offset: lane_origin - origin,
                    leads, use_row_segments: independent_heads }));
            } else {
                for &(i, rect) in group {
                    let layout = &children[i].layout;
                    let (cb_x, cb_w) = item_cb(i);
                    split.boxes.push(SplitBox { path: child_path(i), kind: BoxKind::Leaf, top: rect.y - origin,
                        bottom: rect.bottom() - origin, content_top: layout.content_rect.y - origin,
                        bottom_edges: layout.resolved_pad_bottom + layout.resolved_border_bottom,
                        first: anchor, last: anchor, cb_x, cb_w, parent_font: own_font,
                        clone_top: 0.0, clone_bottom: 0.0, repeats_table_sections: false, rel_dy: split.rel_dy, growth: Growth::Content });
                }
            }
        }
        // Placement falls back to an earlier break, or takes this one when
        // there is none (WPT css-break `grid/grid-item-fragmentation-037`,
        // `-038`).
        if avoid_before && start > 0 && let Some(piece) = split.pieces.get_mut(group_first)
            && !piece.forced
        {
            piece.breakable = false;
            piece.avoided = true;
        }
        start = end;
    }
    true
}

/// The spanners of multicol container `node` in its column-flow order
/// (wrapped ones included), with whether each is the flow's first and
/// last content. Empty for any other box.
fn nested_spanners(node: &WebCore, kind: FragmentKind) -> Vec<(&WebCore, bool, bool)> {
    if !establishes_column_context(&node.style) || node.style.text.writing_mode != WritingMode::HorizontalTB {
        return Vec::new();
    }
    let (items, _) = column_flow_items(node, kind == FragmentKind::Column);
    // Wrapper heads and fillers are flow space of their own.
    let content: Vec<Option<&WebCore>> = items.iter().filter_map(|item| {
        if is_wrapper_filler(item) || item.last() == Some(&WRAPPER_HEAD) { return Some(None); }
        let child = child_at(node, item);
        (in_column_flow(child) && !multicol_collapsed_whitespace(child)).then_some(Some(child))
    }).collect();
    let last = content.len().saturating_sub(1);
    content.iter().enumerate().filter_map(|(index, child)| child.filter(|child| is_column_spanner(child))
        .map(|child| (child, index == 0, index == last))).collect()
}

/// Whether a forced break precedes (`before`) or follows a column-flow
/// item: its own `break-before`/`break-after`, or, for a nested multicol
/// container, that of a spanner that is its first (last) content. A
/// spanner lies in its container's own flow, which the outer columns
/// fragment, so the break propagates to the container (css-break-3 §3.1;
/// css-multicol-1 §6.1; WPT css-multicol `spanner-fragmentation-009`,
/// `-011`).
fn column_item_forces(engine: &LayoutEngine, node: &WebCore, kind: FragmentKind, before: bool) -> bool {
    let forces = |node: &WebCore| if before { engine.forced_break_before(node, kind) }
        else { fragmentation_break_after(node, kind).forces(kind) };
    std::iter::successors(Some(node), |&node| inline_block_boundary(node, before)).any(|item| {
        forces(item) || nested_spanners(item, kind).into_iter()
            .any(|(spanner, first, last)| (if before { first } else { last }) && forces(spanner))
            || kind == FragmentKind::Page && establishes_column_context(&item.style) && {
                let mut items = nested_column_page_items(item);
                let boundary = if before { items.next() } else { items.next_back() };
                boundary.is_some_and(|child| has_page_column_break(child, before))
            }
    })
}

/// Page breaks that have to cross an inner column context (CSS Break 3 §4.3).
fn has_page_column_break(node: &WebCore, before: bool) -> bool {
    std::iter::successors(Some(node), |&node| inline_block_boundary(node, before)).any(|child| {
        let value = if before { child.style.break_before }
            else { fragmentation_break_after(child, FragmentKind::Page) };
        matches!(value, BreakValue::Page | BreakValue::All)
    })
}

fn nested_column_page_items(node: &WebCore) -> impl DoubleEndedIterator<Item = &WebCore> {
    let (items, _) = column_flow_items(node, false);
    items.into_iter().filter_map(move |item| {
        if is_wrapper_filler(&item) || item.last() == Some(&WRAPPER_HEAD) { return None; }
        let child = child_at(node, &item);
        (in_column_flow(child) && child.style.box_.float == Float::None
            && !multicol_collapsed_whitespace(child)).then_some(child)
    })
}

/// Inline wrappers around only block flow leave the first and last block at
/// the surrounding flow's break boundary (CSS Break 3 §3.1.1).
fn inline_block_boundary(node: &WebCore, before: bool) -> Option<&WebCore> {
    if node.used_display() != Display::Inline || !super::inline_layout::wraps_only_block_flow(node) {
        return None;
    }
    let mut children = node.effective_children().iter().filter(|child| is_in_flow_block(child));
    if before { children.next() } else { children.next_back() }
}

/// The physical side requested by an item, including a boundary spanner.
fn column_item_page_side(engine: &LayoutEngine, node: &WebCore, kind: FragmentKind, before: bool) -> Option<bool> {
    if kind != FragmentKind::Page { return None; }
    let side = |node: &WebCore| engine.requested_page_side(kind,
        if before { node.style.break_before } else { fragmentation_break_after(node, kind) });
    std::iter::successors(Some(node), |&node| inline_block_boundary(node, before)).fold(None, |page_side, item| {
        nested_spanners(item, kind).into_iter().rev().filter(|&(_, first, last)| if before { first } else { last })
            .find_map(|(spanner, _, _)| side(spanner)).or_else(|| side(item)).or(page_side)
    })
}

/// Whether nested multicol `node`, which fits in what is left of the outer
/// column, still needs its rows cut by the outer flow: a spanner's content
/// overflows it past `limit` (a document y), or a forced break before or
/// after a spanner inside it moves what follows to the next outer column
/// (css-break-3 §3, §4.1; WPT css-multicol `spanner-fragmentation-004`,
/// `-010`, `-012`).
fn nested_needs_rows(engine: &LayoutEngine, node: &WebCore, limit: f32) -> bool {
    let kind = engine.fragment_kind();
    if kind == FragmentKind::Page {
        let mut items = nested_column_page_items(node);
        if let Some(mut previous) = items.next() {
            for item in items {
                if has_page_column_break(previous, false) || has_page_column_break(item, true) {
                    return true;
                }
                previous = item;
            }
        }
    }
    nested_spanners(node, kind).into_iter().any(|(spanner, first, last)| {
        if !first && engine.forced_break_before(spanner, kind) || !last && spanner.style.break_after.forces(kind) {
            return true;
        }
        // Its in-flow descendants' border boxes (an explicit stack: no
        // frame per tree level).
        let mut stack: Vec<&WebCore> = spanner.effective_children().iter().collect();
        while let Some(box_) = stack.pop() {
            if !in_column_flow(box_) || box_.is_text_node() { continue; }
            if box_.layout.border_rect.bottom() > limit + 0.01 { return true; }
            stack.extend(box_.effective_children().iter());
        }
        false
    })
}

/// Whether multicol container `node`, laid out whole with an auto height,
/// has more columns than its column count: forced breaks made overflow
/// columns. In an outer fragmentation context those go to the next outer
/// fragmentainers instead (css-multicol-1 §8.1, nested multicol; Chrome
/// 157; WPT css-multicol `resize-in-strict-containment-nested`).
fn forced_overflow_columns(node: &WebCore) -> bool {
    let auto = |length: &CssLength| length.is_auto() || length.is_none();
    auto(&node.style.box_.height) && auto(&node.style.box_.max_height)
        && node.style.layout.column_height.is_auto()
        && node.layout.multicol.as_deref().is_some_and(|geometry| geometry.rows.iter().any(|row|
            row.occupied_columns.iter().any(|range| range.end > geometry.nominal_column_count as usize)))
}

/// Whether an out-of-flow box that multicol container `node` fragments
/// itself (`collect_column_oofs`) reaches below `limit`, the outer column
/// end: its columns then continue in the next outer fragmentainers, so the
/// container is cut into rows even when its in-flow content fits
/// (css-break-3 §2, css-multicol-1 §8.1; Chrome 157: a 400px abspos in an
/// empty nested multicol takes four 100px inner columns over two outer
/// columns; WPT css-break `out-of-flow-in-multicolumn-021`, css-multicol
/// `fixed-in-nested-multicol-with-viewport-container`).
fn nested_oofs_reach_past(node: &WebCore, limit: f32) -> bool {
    let mut oofs = Vec::new();
    collect_column_oofs(node, &mut Vec::new(), None, None, &mut oofs, 0, false);
    oofs.iter().filter(|oof| !oof.static_only).any(|oof| {
        let layout = &child_at(node, &oof.path).layout;
        layout.box_fragments.len() < 2 && layout.border_rect.h > 0.0
            && layout.border_rect.bottom() > limit + 0.01
    })
}

/// How `fragment_nested_multicol` laid a nested multicol container out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NestedCut {
    /// Not cut: it fits, or cannot be cut.
    Whole,
    /// Cut into rows from where it starts.
    Rows,
    /// Its first row could not hold its first content (a monolithic piece,
    /// or the lines `orphans` keeps together): it starts at the next outer
    /// column, cut into rows from there (css-break-3 §4.4; WPT
    /// css-multicol `multicol-nested-007`, `-009`, `-022`).
    Pushed,
}

/// Lays `child`, a multicol container of an outer column flow whose
/// columns are `column_h` tall, out again with its column rows cut at the
/// outer column ends (`NestedColumnRows`), when it does not fit in the one
/// starting at `column_top` (css-multicol-1 §8). `avoid_before`: the break
/// before it is avoided (`break-before`/`break-after: avoid`).
///
/// Moving it to the next outer column breaks before it. When that break is
/// avoided, it stays and its first row violates `orphans`/`widows` or a
/// `break-inside: avoid` instead, unless even then its first row cannot
/// hold its first content (css-break-3 §4.4 ranks avoid rules over
/// orphans/widows; Chrome 157; WPT css-multicol `multicol-nested-015`,
/// `-019`, `-020`).
#[allow(clippy::too_many_arguments)]
fn fragment_nested_multicol(engine: &LayoutEngine, child: &mut WebCore, constraints: &Constraints,
    border_top: f32, column_top: f32, column_h: f32, advance: f32, avoid_before: bool, grid: OuterGrid)
    -> NestedCut {
    let Some(target_path) = nested_multicol_target(child) else { return NestedCut::Whole };
    let style = &child.style;
    let layout = &child.layout;
    let target = child_at(child, &target_path);
    // A float is cut only where it starts its column (the column flow's
    // float branch): there it is never pushed on.
    let floating = style.box_.float != Float::None;
    // A relatively positioned container is cut like a static one: its
    // offset moves every fragment after placement (css-position-3 §3.1 with
    // css-break-3 §5; WPT css-break `out-of-flow-in-multicolumn-016`).
    if is_column_spanner(child) || floating && !target_path.is_empty()
        || !matches!(style.box_.position, Position::Static | Position::Relative)
        || style.text.writing_mode != WritingMode::HorizontalTB
        || [style, &target.style].iter().any(|style| style.box_.overflow_x != Overflow::Visible
            || style.box_.overflow_y != Overflow::Visible || style.has_transform())
        || style.break_inside.avoids_column() || target.style.break_inside.avoids_column()
        || !column_h.is_finite() || column_h <= 0.0
        || border_top + layout.border_rect.h <= column_top + column_h + 0.01
            && !nested_needs_rows(engine, target, child.layout.border_rect.y - border_top + column_top + column_h)
            && !forced_overflow_columns(target)
            && !nested_oofs_reach_past(target, child.layout.border_rect.y - border_top + column_top + column_h)
    {
        return NestedCut::Whole;
    }
    // `box-decoration-break: clone` repeats the block-axis edges in every
    // fragment, so each row is that much shorter (css-break-3 §5.4).
    let (clone_top, clone_bottom) = if target_path.is_empty() { nested_clone_edges(child) } else { (0.0, 0.0) };
    // The multicol's content top below the item's border top (a table
    // cell's below its table's).
    let leading = target.layout.content_rect.y - layout.border_rect.y;
    let owner = target.node_id;
    let row_h = column_h - clone_top - clone_bottom;
    let at_top = column_h - leading - clone_bottom;
    let first_h = (column_top + column_h - border_top - leading - clone_bottom).min(at_top);
    if row_h <= 0.0 || at_top <= 0.0 { return NestedCut::Whole; }
    // A table cell may be laid out more than once by its table (measured,
    // then stretched to its row): every layout takes the rows.
    let repeat = !target_path.is_empty();
    let lay = |child: &mut WebCore, first_h: f32| -> Option<NestedColumnRows> {
        let previous = engine.nested_column_rows.replace(Some(NestedColumnRows { owner,
            first_h, row_h, advance, applied: false, first_row_fits: true, first_row_fits_relaxed: true,
            repeat, outer_kind: engine.fragment_kind(), grid }));
        child.layout.layout_dirty = true;
        engine.layout_box(child, constraints);
        let dy = border_top - child.layout.border_rect.y;
        if dy.abs() > 0.01 { shift_rects(child, 0.0, dy); }
        engine.nested_column_rows.replace(previous).filter(|rows| rows.applied)
    };
    let pushed = first_h < at_top - 0.5;
    let whole_h = child.layout.border_rect.h;
    // An inline-only container sets only `first_row_fits` (from its first
    // `orphans` lines); relaxed, its first line must fit.
    let relaxed_fits = |rows: &NestedColumnRows, child: &WebCore|
        match child_at(child, &target_path).layout.line_cache.first() {
            Some(line) => line.height <= rows.first_h + 0.01,
            None => rows.first_row_fits_relaxed,
        };
    match lay(child, first_h.max(0.0)) {
        // No column content to cut rows from: its content box is empty space
        // that breaks anywhere, like an empty block with a height (WPT
        // css-multicol `nested-after-float-clearance`: a 200px empty nested
        // multicol spans two 100px outer columns).
        None if child_at(child, &target_path).effective_children().iter().all(|c| !in_column_flow(c)) =>
            NestedCut::Rows,
        None => NestedCut::Whole,
        Some(rows) if rows.first_row_fits || !pushed || floating => NestedCut::Rows,
        Some(rows) if avoid_before && relaxed_fits(&rows, child) => NestedCut::Rows,
        // One that fits a whole column moves there uncut, laid out whole
        // again so that the flow measures its whole height.
        Some(_) if whole_h <= column_h + 0.01 => {
            child.layout.layout_dirty = true;
            engine.layout_box(child, constraints);
            let dy = border_top - child.layout.border_rect.y;
            if dy.abs() > 0.01 { shift_rects(child, 0.0, dy); }
            NestedCut::Whole
        }
        Some(_) => if lay(child, at_top).is_some() { NestedCut::Pushed } else { NestedCut::Whole },
    }
}

/// css-inline-3 §4 at column boundaries (WPT css-inline
/// `text-box-trim-multicol-*`): a line that starts a column is trimmed at
/// its over side, one that ends a column at its under side, when the
/// nearest box from the line's holder up to the multicol container
/// (`multicol_flags`) that sets `text-box-trim` for that side is the
/// container itself, or a box with `box-decoration-break: clone`
/// (css-break-3 §5.4); a `slice` box that sets the side trims only its own
/// first and last line (Chrome 157). A break before a line then starts the
/// column at its trimmed over side (`start_top`), and the line fits a
/// column down to its trimmed under side (`bottom`); lines inside a column
/// keep their places.
fn trim_line_boundaries(engine: &LayoutEngine, multicol_flags: u8, child: &WebCore, split: &mut SplitFlow) {
    use crate::css::text_box::{TRIM_END, TRIM_START};
    let boxes: Vec<(Vec<usize>, usize, usize)> = split.boxes.iter().filter(|b| b.kind == BoxKind::Lines)
        .map(|b| (b.path.clone(), b.first, b.last)).collect();
    for (path, first, last) in boxes {
        let holder = child_at(child, &path);
        if holder.style.text.writing_mode != WritingMode::HorizontalTB { continue; }
        let side = |flag: u8| -> bool {
            for depth in (0..=path.len()).rev() {
                let node = child_at(child, &path[..depth]);
                if node.style.rare().text_box_trim & flag != 0 {
                    return node.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone;
                }
            }
            multicol_flags & flag != 0
        };
        let (start, end) = (side(TRIM_START), side(TRIM_END));
        if !start && !end { continue; }
        let mut line = 0usize;
        for k in first..=last.min(split.pieces.len().saturating_sub(1)) {
            if split.pieces[k].kind != PieceKind::Line { continue; }
            let (over, under) = super::text_box_trim::line_trim_amounts(engine, holder, line);
            let piece = &mut split.pieces[k];
            // The box's first line too, when no edges of its own come first
            // (its start is that line's top), as Chrome 157 trims a line at a
            // column start (frag12 probes c001-c009).
            if start && (piece.start_top - piece.top).abs() < 0.01 {
                piece.start_top = piece.top + over.min(piece.bottom - piece.top);
            }
            if end { piece.bottom = (piece.bottom - under).max(piece.top); }
            line += 1;
        }
    }
}

/// The boxes of `split` (the flow of column-flow item `child`) that are
/// multicol containers kept whole inside it (`may_fragment_with`), which
/// `fragment_wrapped_multicol` may cut: horizontal, in flow, visible
/// overflow, untransformed.
fn wrapped_multicol_targets(child: &WebCore, split: &SplitFlow) -> Vec<usize> {
    split.boxes.iter().enumerate().filter(|(_, b)| b.kind == BoxKind::Leaf && !b.path.is_empty())
        .filter(|(_, b)| can_relayout_wrapped_multicol(child_at(child, &b.path)))
        .map(|(index, _)| index).collect()
}

fn can_relayout_wrapped_multicol(node: &WebCore) -> bool {
    let style = &node.style;
    establishes_column_context(style) && style.text.writing_mode == WritingMode::HorizontalTB
        && style.box_.float == Float::None && !is_column_spanner(node)
        && matches!(style.box_.position, Position::Static | Position::Relative)
        && style.box_.overflow_x == Overflow::Visible && style.box_.overflow_y == Overflow::Visible
        && !style.has_transform() && !style.break_inside.avoids_column()
        && style.rare().box_decoration_break != crate::types::BoxDecorationBreak::Clone
}

/// Turns box `index` of `split` (a `wrapped_multicol_targets` box) into
/// breakable space from its content top to its border bottom.
fn continuous_target(child: &WebCore, split: &mut SplitFlow, index: usize) {
    let path = split.boxes[index].path.clone();
    let content_top = child_at(child, &path).layout.content_rect.y - child.layout.border_rect.y
        - split.boxes[index].rel_dy;
    let b = &mut split.boxes[index];
    b.kind = BoxKind::Continuous;
    let piece = &mut split.pieces[b.first];
    piece.kind = PieceKind::Continuous;
    piece.top = content_top.clamp(piece.top, piece.bottom);
}

/// Marks the boxes on `path` inside `child` (and `child`) for layout.
fn mark_path_dirty(child: &mut WebCore, path: &[usize]) {
    child.layout.layout_dirty = true;
    let mut node = child;
    for &k in path {
        let Some(next) = node.effective_children_mut().get_mut(k) else { return };
        next.layout.layout_dirty = true;
        node = next;
    }
}

/// Lays `child` out whole again at `border_top` (a cut of the multicol at
/// `path` inside it was given up).
fn relayout_whole(engine: &LayoutEngine, child: &mut WebCore, constraints: &Constraints, border_top: f32,
    path: &[usize]) {
    mark_path_dirty(child, path);
    engine.layout_box(child, constraints);
    let dy = border_top - child.layout.border_rect.y;
    if dy.abs() > 0.01 { shift_rects(child, 0.0, dy); }
}

/// Measure one direct nested multicol at the start of an absolute box against
/// the same finite fragmentainer chosen for that box.
#[inline(never)]
fn split_positioned_wrapped_multicol(engine: &LayoutEngine, node: &mut WebCore,
    original: Option<SplitFlow>, columns: PositionedNestedColumns, font_px: f32, root_font_px: f32) -> Option<SplitFlow>
{
    let column_h = columns.height;
    let style = &node.style.box_;
    #[cfg(test)]
    let trace = std::env::var_os("WC_MC_TRACE_OOF_COLUMNS").is_some();
    #[cfg(test)]
    if trace {
        eprintln!("OOF wrapped args pos={:?} width={:?} height={:?} insets={:?} edge={} transform={} lines={} cap={column_h}",
            style.position, style.width, style.height, [&style.top, &style.right, &style.bottom, &style.left],
            has_box_edges(node), node.style.has_transform(), node.layout.line_cache.len());
    }
    if style.position != Position::Absolute || !style.width.is_auto() || !style.height.is_auto()
        || [&style.top, &style.right, &style.bottom, &style.left].into_iter().any(|length| !length.is_auto())
        || has_box_edges(node) || node.style.has_transform() || !node.layout.line_cache.is_empty()
        || !column_h.is_finite() || column_h < MIN_SPLIT_COLUMN_HEIGHT
    {
        return original;
    }
    let mut children = node.effective_children().iter().enumerate()
        .filter(|(_, child)| child.used_display() != Display::None && !multicol_collapsed_whitespace(child));
    let Some((index, nested)) = children.next() else { return original; };
    if children.next().is_some() || !can_relayout_wrapped_multicol(nested) { return original; }
    let path = [index];
    let margin = node.layout.margin_rect;
    let top = node.layout.border_rect.y;
    #[cfg(test)]
    if trace {
        eprintln!("OOF wrapped nested_y={} root_y={top} height={:?} column_height={:?} fill={:?}",
            nested.layout.content_rect.y, nested.style.box_.height, nested.style.layout.column_height,
            nested.style.layout.column_fill);
    }
    if nested.layout.content_rect.y != top || !nested.style.box_.height.is_auto()
        || !nested.style.layout.column_height.is_auto() || nested.style.layout.column_fill != ColumnFill::Auto
    {
        return original;
    }
    let constraints = Constraints::new(margin.w, margin.x, margin.y, font_px, root_font_px);
    let remeasured = fragment_wrapped_multicol(engine, node, &constraints, top, &path,
        column_h, column_h, columns.advance, columns.grid);
    #[cfg(test)]
    if trace { eprintln!("OOF wrapped remeasure={remeasured}"); }
    if !remeasured { return original; }
    let measured = split_flow_with(node, true, margin.x, margin.w, font_px, root_font_px, engine, Some(&path));
    if measured.is_some() && columns.finite_slots.is_none_or(|count|
        node.layout.border_rect.h <= count as f32 * column_h + 0.01)
    {
        return measured;
    }
    relayout_whole(engine, node, &constraints, top, &path);
    original
}

/// `fragment_nested_multicol` for the multicol at `path` inside split item
/// `child` (`wrapped_multicol_targets`), whose content box starts `room`
/// above the end of the outer fragmentainer it lands in: `child` is laid
/// out again at `border_top` with that multicol's rows cut there, then at
/// each outer fragmentainer end (`NestedColumnRows`). Returns whether it was
/// cut; when not, `child` is laid out whole. A first row that cannot hold
/// the first content (`NestedCut::Pushed` for an item) is not cut here.
#[allow(clippy::too_many_arguments)]
fn fragment_wrapped_multicol(engine: &LayoutEngine, child: &mut WebCore, constraints: &Constraints,
    border_top: f32, path: &[usize], room: f32, column_h: f32, advance: f32, grid: OuterGrid) -> bool {
    let target = child_at(child, path);
    let content = target.layout.content_rect;
    let end = content.y + room;
    if room <= 0.0 || column_h <= 0.0 || !column_h.is_finite()
        || content.bottom() <= end + 0.01 && !nested_needs_rows(engine, target, end)
            && !forced_overflow_columns(target) && !nested_oofs_reach_past(target, end)
    {
        return false;
    }
    let owner = target.node_id;
    let previous = engine.nested_column_rows.replace(Some(NestedColumnRows { owner, first_h: room,
        row_h: column_h, advance, applied: false, first_row_fits: true, first_row_fits_relaxed: true,
        repeat: false, outer_kind: engine.fragment_kind(), grid }));
    mark_path_dirty(child, path);
    engine.layout_box(child, constraints);
    let dy = border_top - child.layout.border_rect.y;
    if dy.abs() > 0.01 { shift_rects(child, 0.0, dy); }
    let rows = engine.nested_column_rows.replace(previous).filter(|rows| rows.applied);
    if rows.is_some_and(|rows| rows.first_row_fits) { return true; }
    relayout_whole(engine, child, constraints, border_top, path);
    false
}

/// The multicol container whose rows `fragment_nested_multicol` cuts for
/// column-flow item `child`: the item itself, or the one cell of a table
/// item with a single row (anonymous or not, without captions), which the
/// table's height then follows (css-multicol-1 §8; Chrome 157; WPT
/// css-multicol `table/table-cell-multicol-nested-001`…`-003`).
fn nested_multicol_target(child: &WebCore) -> Option<Vec<usize>> {
    if establishes_column_context(&child.style) { return Some(Vec::new()); }
    if child.used_display() != Display::Table { return None; }
    let mut path = Vec::new();
    let mut node = child;
    // Table, optional row group, row, cell: each level holds one box.
    for _ in 0..3 {
        let mut boxes = node.effective_children().iter().enumerate()
            .filter(|(_, c)| c.used_display() != Display::None && !(c.is_text_node()
                && c.text.trim().is_empty()));
        let (index, only) = boxes.next()?;
        if boxes.next().is_some() { return None; }
        path.push(index);
        node = only;
        match node.used_display() {
            Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup | Display::TableRow => {}
            Display::TableCell => return establishes_column_context(&node.style).then_some(path),
            _ => return None,
        }
    }
    None
}

/// Block fragments of the multicol cell of table item `child`
/// (`nested_multicol_target`) once the table is split: the parts of its
/// border box each table fragment holds, the table's content being the
/// cell's rows stacked (`fragment_nested_multicol`).
fn follow_nested_cell_fragments(child: &mut WebCore) {
    if child.used_display() != Display::Table { return; }
    let Some(path) = nested_multicol_target(child).filter(|path| !path.is_empty()) else { return };
    let table = child.layout.border_rect;
    let fragments = child.layout.box_fragments.clone();
    let cell = child_at_mut(child, &path);
    if fragments.len() <= 1 {
        cell.layout.box_fragments.clear();
        return;
    }
    let border = cell.layout.border_rect;
    let (top, bottom) = (border.y - table.y, border.bottom() - table.y);
    let mut stacked = 0.0f32;
    let mut rects = Vec::new();
    for fragment in &fragments {
        let (from, to) = (top.max(stacked), bottom.min(stacked + fragment.h));
        if to > from + 0.01 || rects.is_empty() && to >= from {
            rects.push(Rect::new(fragment.x + border.x - table.x, fragment.y + from - stacked, border.w, to - from));
        }
        stacked += fragment.h;
    }
    if rects.len() <= 1 { return; }
    let layout = &mut cell.layout;
    let excess = layout.border_rect.h - rects[0].h;
    if excess > 0.01 {
        layout.border_rect.h -= excess;
        layout.padding_rect.h = (layout.padding_rect.h - excess).max(0.0);
        layout.content_rect.h = (layout.content_rect.h - excess).max(0.0);
        layout.margin_rect.h = (layout.margin_rect.h - excess).max(0.0);
    }
    layout.box_fragments = rects;
}

/// Top and bottom padding plus border that a `box-decoration-break: clone`
/// box repeats at each break; zero for `slice`.
fn nested_clone_edges(child: &WebCore) -> (f32, f32) {
    let layout = &child.layout;
    if child.style.rare().box_decoration_break != crate::types::BoxDecorationBreak::Clone { return (0.0, 0.0); }
    ((layout.content_rect.y - layout.border_rect.y).max(0.0),
        layout.resolved_pad_bottom + layout.resolved_border_bottom)
}

/// The flow of a multicol container whose rows `fragment_nested_multicol`
/// cut: its content box breaks anywhere, like a sized empty block.
fn nested_multicol_split(child: &WebCore, cb_x: f32, cb_w: f32, font_px: f32) -> SplitFlow {
    let layout = &child.layout;
    let origin = layout.border_rect.y;
    let content_top = layout.content_rect.y - origin;
    let content_bottom = layout.content_rect.bottom() - origin;
    let bottom = layout.border_rect.h;
    let (clone_top, clone_bottom) = nested_clone_edges(child);
    let pieces = vec![FlowPiece { kind: PieceKind::Continuous, top: content_top, bottom: content_bottom,
        start_top: 0.0, breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false, avoid_inside: false }];
    let boxes = vec![SplitBox { path: Vec::new(), kind: BoxKind::Continuous, top: 0.0, bottom, content_top,
        bottom_edges: layout.resolved_pad_bottom + layout.resolved_border_bottom, first: 0, last: 0,
        cb_x, cb_w, parent_font: font_px, clone_top, clone_bottom, repeats_table_sections: false, rel_dy: 0.0, growth: Growth::Content }];
    let tail = (bottom - content_bottom).max(0.0);
    SplitFlow { pieces, boxes, tail, largest_run: content_top + tail, parallel_from: None,
        kind: FragmentKind::Column, rel_dy: 0.0, parallel: Vec::new() }
}

/// Classifies a column-flow child laid out at the column width at
/// (`cb_x`, its border top).
/// In the flow being laid out, which fragments into `engine.fragment_kind()`
/// fragmentainers.
fn column_split_flow_in(child: &WebCore, cb_x: f32, cb_w: f32, font_px: f32, root_font_px: f32,
    engine: &LayoutEngine) -> Option<SplitFlow> {
    split_flow_with(child, true, cb_x, cb_w, font_px, root_font_px, engine, None)
}

/// `column_split_flow_in` for a spanner laid out at the container's
/// content width (`cb_x`, `cb_w`): in rows an outer column flow cuts
/// (`NestedColumnRows`), it lies in the container's own flow and fragments
/// there like any block (css-multicol-1 §6.1, css-break-3 §4).
fn spanner_split_flow(spanner: &WebCore, cb_x: f32, cb_w: f32, font_px: f32, root_font_px: f32,
    engine: &LayoutEngine) -> Option<SplitFlow> {
    split_flow_with(spanner, false, cb_x, cb_w, font_px, root_font_px, engine, None)
}

fn split_flow_with(child: &WebCore, float_root: bool, cb_x: f32, cb_w: f32, font_px: f32, root_font_px: f32,
    engine: &LayoutEngine, measured_multicol: Option<&[usize]>) -> Option<SplitFlow> {
    let kind = engine.fragment_kind();
    if !may_fragment_with(child, float_root, kind) { return None; }
    let origin = child.layout.border_rect.y;
    let mut split = SplitFlow { pieces: Vec::new(), boxes: Vec::new(), tail: 0.0, largest_run: 0.0,
        parallel_from: None, kind, rel_dy: 0.0, parallel: Vec::new() };
    if !flatten_split_box(child, Vec::new(), origin, (cb_x, cb_w), font_px, root_font_px, &mut split, 0, engine)
        || split.boxes[0].kind == BoxKind::Leaf
    {
        return None;
    }
    if let Some(path) = measured_multicol {
        let index = split.boxes.iter().position(|b| b.kind == BoxKind::Leaf && b.path.as_slice() == path)?;
        continuous_target(child, &mut split, index);
    }
    // A last in-flow child's bottom margin that the child holds (a flow
    // root's, a flex item's) is truncated by a break inside it (css-break-3
    // §5.2; Chrome 157): an empty breakable piece at the content end, after
    // which only the bottom padding and border remain, so the next sibling
    // starts the next column as in the reference of WPT css-break
    // `flexbox/single-line-row-flex-fragmentation-040`; when nothing else
    // is left the box ends at the column end (`place_split_flow_floors`).
    let content_end = child.layout.content_rect.bottom() - origin;
    let last_bottom = split.pieces.last().map_or(0.0, |piece| piece.bottom);
    let holds_margins = matches!(child.used_display(), Display::Block | Display::FlowRoot | Display::ListItem
        | Display::Flex | Display::Grid);
    let margin_ends = child.effective_children().iter().enumerate().filter(|(_, c)| holds_margins && !c.is_text_node()
        && is_in_flow_block(c) && !matches!(c.used_display(), Display::Table | Display::InlineTable))
        .map(|(index, c)| (c.layout.margin_rect.bottom() - origin, c.layout.border_rect.bottom() - origin,
            (c.tag == "body").then_some(index)))
        .fold((f32::NEG_INFINITY, 0.0f32, None), |a, b| if b.0 > a.0 + 0.01 { b } else { a });
    // The final body margin can follow padding or a border. Keep the
    // body's edge as the start of the truncatable margin at a page break.
    let page_margin_box = if kind == FragmentKind::Page && child.tag == "html"
        && margin_ends.1 > last_bottom + 0.5 && margin_ends.0 > margin_ends.1 + 0.5
        && let Some(index) = margin_ends.2
    {
        split.boxes.iter().position(|b| b.path == [index] && b.kind == BoxKind::Wrapper
            && b.clone_top == 0.0 && b.clone_bottom == 0.0)
    } else { None };
    // Only the margin lies between the last piece and the content end,
    // except for the final edge of a paged body. Cloned decorations have
    // their own accounting.
    if split.parallel.is_empty() && split.boxes[0].kind != BoxKind::Lines && content_end > last_bottom + 0.5
        && (margin_ends.0 - content_end).abs() <= 0.5
        && ((margin_ends.1 - last_bottom).abs() <= 0.5 || page_margin_box.is_some())
        && child.style.rare().box_decoration_break != crate::types::BoxDecorationBreak::Clone
        && !split.pieces.is_empty()
    {
        let (kind, start_top) = if page_margin_box.is_some() {
            (PieceKind::PageEndMargin, margin_ends.1)
        } else { (PieceKind::Leaf, content_end) };
        split.pieces.push(FlowPiece { kind, top: content_end, bottom: content_end,
            start_top, breakable: true, forced: false, forced_page_left: None, forced_margin: 0.0, avoided: false,
            avoid_inside: false });
        let last = split.pieces.len() - 1;
        split.boxes[0].last = last;
        if let Some(index) = page_margin_box { split.boxes[index].last = last; }
    }
    if !split.pieces.iter().enumerate().skip(1).any(|(_, piece)| piece.breakable || piece.avoided)
            && split.pieces.iter().all(|piece| piece.kind != PieceKind::Continuous)
            // Floats beside the flow fragment on their own (`ParallelFlow`).
            && split.parallel.is_empty()
    {
        return None;
    }
    // Below the last piece to the child's own end (`flatten_float_lines`
    // may end it above its first-layout border box).
    let end = split.boxes[0].bottom - split.boxes[0].top;
    split.tail = (end - split.pieces.last().map_or(0.0, |piece| piece.bottom)).max(0.0);
    let mut run_start = 0.0f32;
    for (k, piece) in split.pieces.iter().enumerate() {
        if k == 0 || piece.breakable { run_start = piece.start_top; }
        let bottom = if piece.kind == PieceKind::Continuous && !piece.avoid_inside { piece.top } else { piece.bottom };
        let extra = if k + 1 == split.pieces.len() { split.tail } else { 0.0 };
        split.largest_run = split.largest_run.max(bottom + extra - run_start);
    }
    split.largest_run = split.largest_run.max(row_lane_run(&split, 0));
    // A float beside the lines (`flatten_float_lines`) runs in a lane of its
    // own and, like a float column-flow item, must fit a column: its largest
    // unbreakable run, a monolithic one's whole margin box (Chrome 157
    // balances a 20px float with 40px margins after one line to 100px; WPT
    // css-multicol `multicol-fill-balance-036`).
    for lane in split.parallel.iter().filter(|lane| lane.kind == LaneKind::Float) {
        let Some(root) = lane.flow.boxes.first() else { continue };
        let run = if root.kind == BoxKind::Leaf { super::float_margin_box_height(child_at(child, &root.path)) }
            else { flow_largest_run(&lane.flow) };
        split.largest_run = split.largest_run.max(run);
    }
    Some(split)
}

/// The tallest run of `flow`'s pieces that no break, allowed or only
/// avoided, divides.
fn flow_largest_run(flow: &SplitFlow) -> f32 {
    let mut run_start = 0.0f32;
    let mut run = 0.0f32;
    for (k, piece) in flow.pieces.iter().enumerate() {
        if k == 0 || piece.breakable || piece.avoided { run_start = piece.start_top; }
        let bottom = if piece.kind == PieceKind::Continuous && !piece.avoid_inside { piece.top } else { piece.bottom };
        run = run.max(bottom - run_start);
    }
    run
}

/// The tallest run of a row lane (`LaneKind::Row`) that no break, allowed
/// or only avoided, divides: a column must hold it, so balancing starts no
/// lower (a pushed line otherwise overflowed a balanced column, WPT
/// css-break `grid/grid-item-fragmentation-021`). Nested lanes count too.
fn row_lane_run(split: &SplitFlow, depth: usize) -> f32 {
    if depth > 32 { return 0.0; }
    split.parallel.iter().filter(|lane| lane.kind == LaneKind::Row).fold(0.0f32, |largest, lane| {
        largest.max(flow_largest_run(&lane.flow)).max(row_lane_run(&lane.flow, depth + 1))
    })
}

/// Balanced height for column-flow children whose sibling margins collapse
/// and truncate at breaks; see `balanced_column_height` for the search.
fn balanced_flow_height(items: &[(f32, bool, bool, bool)], edges: &[ColumnFlowEdges],
    splits: &[Option<SplitFlow>], floats: &[Option<f32>], columns: usize) -> f32 {
    balanced_column_height_with_edges(items, Some(edges), splits, floats, columns)
}

#[cfg(test)]
fn balanced_column_height(items: &[(f32, bool, bool, bool)], columns: usize) -> f32 {
    balanced_column_height_with_edges(items, None, &[], &[], columns)
}

fn balanced_column_height_with_edges(items: &[(f32, bool, bool, bool)],
    edges: Option<&[ColumnFlowEdges]>, splits: &[Option<SplitFlow>], floats: &[Option<f32>],
    columns: usize) -> f32 {
    let (mut upper, mut lower) = balanced_column_bounds(items, columns);
    let float_at = |index: usize| floats.get(index).copied().flatten();
    // Forced breaks cut the flow into runs; like Chrome 154's initial
    // balancing guess, the spare columns go to the runs that need them most
    // and the tallest share bounds the height from below. A run after a
    // forced break keeps its first child's leading margin.
    let mut run_guess = 0.0f32;
    if columns > 1 && (1..items.len()).any(|i| items[i].2 || items[i - 1].3) {
        let mut runs: Vec<f32> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let starts = i == 0 || item.2 || items[i - 1].3;
            let flow = match edges { Some(edges) if starts && i > 0 => edges[i].forced_start, _ => item.0 };
            if starts { runs.push(0.0); }
            if let Some(run) = runs.last_mut() { *run += flow.max(0.0); }
        }
        let mut parts = vec![1usize; runs.len()];
        for _ in runs.len()..columns {
            let Some(j) = (0..runs.len()).max_by(|&a, &b|
                (runs[a] / parts[a] as f32).total_cmp(&(runs[b] / parts[b] as f32))) else { break };
            parts[j] += 1;
        }
        let guess = runs.iter().zip(&parts).map(|(run, &part)| run / part as f32).fold(0.0, f32::max);
        if guess.is_finite() {
            upper = upper.max(guess);
            run_guess = guess;
        }
    }
    let split_at = |index: usize| splits.get(index).and_then(Option::as_ref);
    // Descendants overflowing a split child's sized box, or a split float,
    // flow on past the child's own advance in parallel with the next
    // siblings: one column holds the flow only when it reaches their end
    // too (Chrome 154 balances 20+20 over a 200px overflow to 200/4; WPT
    // `multicol-span-all-children-height-013`, a 180px float before a
    // spanner to 90: `spanner-in-child-after-parallel-flow-001`).
    let (mut flow, mut reach) = (0.0f32, 0.0f32);
    for (index, item) in items.iter().enumerate() {
        if let Some(split) = split_at(index) {
            // Lanes past the flow's end reach on too (`place_row_lanes`).
            let extent = split.parallel.iter().filter(|lane| lane.kind != LaneKind::Float)
                .filter_map(|lane| lane.flow.pieces.last().map(|piece| lane.offset + piece.bottom + lane.flow.tail))
                .fold(split.pieces.last().map_or(0.0, |piece| piece.bottom) + split.tail, f32::max);
            // Past the child's own border box (a negative margin shortens
            // its flow, not its box; WPT `multicol-span-all-015`).
            let own = split.boxes.first().map_or(extent, |b| b.bottom);
            if float_at(index).is_some() || extent > own + 0.5 { reach = reach.max(flow + extent); }
        }
        flow += item.0.max(0.0);
    }
    if reach > upper { upper = reach; }
    if (0..items.len()).any(|index| split_at(index).is_some()) {
        // A splittable child need not fit whole: only its largest
        // unbreakable piece bounds the height from below.
        let largest = items.iter().enumerate().map(|(index, item)| match split_at(index) {
            Some(split) => split.largest_run,
            None => item.0.max(0.0),
        }).fold(0.0, f32::max);
        // A parallel flow (`SplitFlow::parallel_from`) restarts where its
        // source item started, so it overlaps that item instead of adding to
        // the flow: a sized wrapper's 50px left after its last spanner, under
        // 200px of overflowing content, balances to 100/100, not 125/75
        // (WPT `multicol-span-all-children-height-004a`).
        let extent = if splits.iter().flatten().any(|split| split.parallel_from.is_some()) {
            let mut starts = vec![0.0f32; items.len()];
            let (mut flow, mut end) = (0.0f32, 0.0f32);
            for (index, item) in items.iter().enumerate() {
                if let Some(from) = split_at(index).and_then(|split| split.parallel_from) {
                    flow = starts.get(from).copied().unwrap_or(flow);
                }
                starts[index] = flow;
                flow += item.0.max(0.0);
                end = end.max(flow);
            }
            end
        } else { upper };
        lower = largest.max(extent / columns as f32).min(upper);
    }
    // A float adds nothing to the flow, but a monolithic one must fit a
    // column: Chrome 154 balances an 80px float after a 30px block to 80px.
    // Placement after `upper` may still overflow; the column cursors include
    // the float then.
    for (index, height) in floats.iter().enumerate() {
        if let Some(height) = height.filter(|_| split_at(index).is_none()) {
            upper = upper.max(height);
            lower = lower.max(height);
        }
    }
    lower = lower.max(run_guess).min(upper);
    if columns <= 1 || !upper.is_finite() {
        return upper;
    }
    let fits = |height: f32| column_flow_trial(items, edges, splits, floats, columns, height).is_some();
    if fits(lower) {
        return lower;
    }
    loop {
        let middle = lower + (upper - lower) / 2.0;
        if middle <= lower || middle >= upper {
            return upper;
        }
        if fits(middle) {
            upper = middle;
        } else {
            lower = middle;
        }
    }
}

/// One balancing trial at `height`: whether the flow fits `columns`
/// columns, and the items an avoided break moved to the next column
/// instead. css-break-3 §4.4: where a column end would break before an
/// item with `break-before: avoid` (or after one with `break-after:
/// avoid`), the break falls before the last item of the column that allows
/// one, as in Chrome 154 (WPT `multicol-span-all-018`: 60 | 20+40+20 over
/// 80px columns, not 60+20 | 40+20). Without such a point the trial fails,
/// so the search ends at a height that honours the avoidance (WPT
/// `balance-break-avoidance-001`).
fn column_flow_trial(items: &[(f32, bool, bool, bool)], edges: Option<&[ColumnFlowEdges]>,
    splits: &[Option<SplitFlow>], floats: &[Option<f32>], columns: usize, height: f32)
    -> Option<Vec<usize>> {
    #[cfg(test)]
    multicol_bounds_tests::record_trial();
    let split_at = |index: usize| splits.get(index).and_then(Option::as_ref);
    let float_at = |index: usize| floats.get(index).copied().flatten();
    let resumes = |index: usize| splits.iter().flatten().any(|split| split.parallel_from == Some(index));
    let mut column = 0;
    let mut used = 0.0;
    let mut empty = true;
    let mut break_after = false;
    // The flow state before the items a parallel flow resumes at
    // (`SplitFlow::parallel_from`).
    let mut saved: Vec<(usize, (usize, f32, bool, bool))> = Vec::new();
    // Items moved to the next column in place of an avoided break.
    let mut fallbacks: Vec<usize> = Vec::new();
    // The last item of the current column a break may fall before, with
    // the flow state before it.
    let mut candidate: Option<(usize, (usize, f32, bool, bool))> = None;
    let mut index = 0;
    while index < items.len() {
        #[cfg(test)]
        multicol_bounds_tests::record_trial_item();
        let (h, _, before, after) = items[index];
        let edge = edges.map(|edges| edges[index]);
        if resumes(index) { saved.push((index, (column, used, empty, break_after))); }
        if let Some(state) = split_at(index).and_then(|split| split.parallel_from)
            .and_then(|from| saved.iter().find(|(at, _)| *at == from)).map(|(_, state)| *state)
        {
            (column, used, empty, break_after) = state;
            candidate = None;
        }
        if let Some(float_h) = float_at(index) {
            // A float that does not fit moves to the next column; the
            // flow stays where it is (Chrome 154).
            let float_column = match split_at(index) {
                Some(split) => {
                    let placement = place_split_flow(split, &edge.unwrap_or_default(), false,
                        !empty, used, height);
                    if placement.overflows { return None; }
                    column + placement.end_column
                }
                None if !empty && used + float_h > height => column + 1,
                None => column,
            };
            if float_column >= columns { return None; }
            if float_column == column { empty = false; }
            index += 1;
            continue;
        }
        let forced = (before || break_after) && !(empty && column == 0);
        let fallback = fallbacks.contains(&index);
        // A fallback item sees a full column: it moves on whole or breaks
        // at its start.
        let occupied = fallback || match edge { Some(_) => !empty, None => used > 0.0 };
        let used_here = if fallback { height } else { used };
        let trailing = edge.map_or(0.0, |edge| edge.trailing);
        let avoid = !forced && !fallback && occupied && edge.is_some_and(|edge| edge.avoid_before);
        if !forced && !fallback && !avoid && occupied {
            candidate = Some((index, (column, used, empty, break_after)));
        }
        let mut violated = false;
        if let (Some(split), Some(edge)) = (split_at(index), edge) {
            let placement = place_split_flow(split, &edge, forced, occupied, used_here, height);
            // A parallel flow past the child's end needs its columns too.
            if placement.overflows || column + placement.end_column >= columns {
                return None;
            }
            // Only whole boxes honour `avoid`: a split box may break inside
            // instead (Chrome 154 keeps a heading's `break-after: avoid`
            // from moving the text after it; WPT `multicol-collapsing-001`).
            // An empty sized box (no lines) that moves whole to the next
            // column breaks before itself, the avoided break (Chrome 154;
            // WPT `balance-break-avoidance-002`: 25+50+25|50, not
            // 25+50|25+50).
            if avoid && split.boxes.iter().all(|b| b.kind != BoxKind::Lines) {
                // Breaking inside it when it would fit whole in a column
                // (a sliver before the break included) is the avoided
                // break too: Chrome 154 grows the columns until the box
                // follows its sibling whole, not by a pixel.
                let fragments = placement.box_fragments(split, 0, height);
                let inside = fragments.len() > 1 && (h <= height + 0.01 || fragments.first()
                    .is_some_and(|&(column, top, bottom)| column == 0 && bottom - top < 1.0));
                violated = placement.start_column > 0 || inside;
            }
            if !violated {
                column += placement.flow_column;
                used = placement.flow_end + edge.trailing;
            }
        } else if forced || (occupied && used_here + h - trailing > height) {
            if avoid {
                violated = true;
            } else {
                column += 1;
                used = match edge {
                    Some(edge) if forced => edge.forced_start,
                    Some(edge) => edge.unforced_start,
                    None => h,
                };
            }
        } else {
            used += h;
        }
        if violated {
            // Break before the column's last allowed point instead.
            match candidate.take() {
                Some((at, state)) if at < index && state.0 == column => {
                    (column, used, empty, break_after) = state;
                    fallbacks.push(at);
                    index = at;
                    continue;
                }
                _ => return None,
            }
        }
        if column >= columns {
            return None;
        }
        empty = false;
        break_after = after;
        index += 1;
    }
    Some(fallbacks)
}

fn balanced_column_bounds(items: &[(f32, bool, bool, bool)], columns: usize) -> (f32, f32) {
    #[cfg(test)]
    if multicol_bounds_tests::reference_enabled() {
        let upper: f32 = items.iter().map(|item| {
            multicol_bounds_tests::record_bound_item(); item.0.max(0.0)
        }).sum();
        let lower = items.iter().map(|item| {
            multicol_bounds_tests::record_bound_item(); item.0.max(0.0)
        }).fold(0.0, f32::max).max(upper / columns as f32);
        return (upper, lower);
    }
    let mut largest = 0.0f32;
    // Keep Iterator::sum's identity and addition order; only fuse the maximum walk.
    let upper: f32 = items.iter().map(|item| {
        #[cfg(test)]
        multicol_bounds_tests::record_bound_item();
        let height = item.0.max(0.0);
        largest = largest.max(height);
        height
    }).sum();
    (upper, largest.max(upper / columns as f32))
}

#[cfg(test)]
mod multicol_bounds_tests {
    use super::*;
    #[test]
    fn stitched_anchor_scope_uses_the_final_outer_columns() {
        let cols = [
            Rect::new(8.0, 60.0, 150.0, 100.0),
            Rect::new(168.0, 60.0, 150.0, 100.0),
            Rect::new(328.0, 60.0, 150.0, 100.0),
            Rect::new(488.0, 60.0, 150.0, 100.0),
        ];
        let mut layout = LayoutBox::default();
        layout.box_fragments = vec![cols[0], cols[1], cols[2], Rect::new(488.0, 60.0, 150.0, 24.0)];
        layout.resolved_border_left = 1.0;
        layout.resolved_border_right = 2.0;
        layout.resolved_border_top = 3.0;
        layout.resolved_border_bottom = 4.0;

        assert_eq!(stitched_column_containing_rects(&layout, &cols), Some((
            Rect::new(8.0, 60.0, 150.0, 324.0),
            Rect::new(9.0, 63.0, 147.0, 317.0),
        )));
        let anchor = [
            Rect::new(182.0, 142.0, 20.0, 18.0),
            Rect::new(252.0, 76.0, 20.0, 84.0),
            Rect::new(342.0, 60.0, 20.0, 48.0),
        ];
        assert_eq!(anchor.map(|rect| flow_rect(&cols, rect).unwrap()), [
            Rect::new(22.0, 242.0, 20.0, 18.0),
            Rect::new(92.0, 176.0, 20.0, 84.0),
            Rect::new(22.0, 260.0, 20.0, 48.0),
        ]);
    }

    thread_local! {
        static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(std::cell::Cell::get) }
    fn record(index: usize) { WORK.with(|work| { let mut counts = work.get(); counts[index] += 1; work.set(counts); }); }
    pub(super) fn record_bound_item() { record(0); }
    pub(super) fn record_trial() { record(1); }
    pub(super) fn record_trial_item() { record(2); }
    struct Scope(bool, [usize; 3]);
    impl Scope {
        fn enter(reference: bool) -> Self {
            Self(REFERENCE.with(|flag| flag.replace(reference)), WORK.with(|work| work.replace([0; 3])))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) { REFERENCE.with(|flag| flag.set(self.0)); WORK.with(|work| work.set(self.1)); }
    }
    #[test]
    fn multicol_bounds_reference_exact_bits_visits_and_search_sequence() {
        let cases = [vec![], vec![0.0], vec![-0.0, -0.0], vec![3.25, 97.5, 8.125, 2.0],
            vec![16_777_216.0, 1.0, 1.0, 0.125], vec![-5.0, -0.0, 0.0, 0.25],
            vec![f32::NAN, 1.0, f32::from_bits(0x7fc01234)],
            vec![f32::INFINITY, 1.0], vec![f32::NEG_INFINITY, -0.0], vec![f32::MAX, f32::MAX]];
        for heights in cases { for columns in [1, 2, 3, 128] { for breaks in [false, true] {
            let items: Vec<_> = heights.iter().enumerate().map(|(i, &h)|
                (h, false, breaks && i % 3 == 1, breaks && i % 4 == 2)).collect();
            let run = |reference| {
                let _scope = Scope::enter(reference);
                let (upper, lower) = balanced_column_bounds(&items, columns);
                let bounds_work = WORK.with(std::cell::Cell::get);
                WORK.with(|work| work.set([0; 3]));
                let height = balanced_column_height(&items, columns);
                ([upper.to_bits(), lower.to_bits(), height.to_bits()], bounds_work, WORK.with(std::cell::Cell::get))
            };
            let expected = run(true); let actual = run(false);
            assert_eq!(actual.0, expected.0, "{heights:?}/{columns}/{breaks}");
            assert_eq!(actual.1, [items.len(), 0, 0]);
            assert_eq!(expected.1, [2 * items.len(), 0, 0]);
            assert_eq!(actual.2[0], items.len()); assert_eq!(expected.2[0], 2 * items.len());
            assert_eq!(actual.2[1..], expected.2[1..], "search trials and item visits unchanged");
        } } }
    }
    fn compare(a: &WebCore, b: &WebCore) {
        assert_eq!((&a.tag, &a.text, a.node_id, &a.style), (&b.tag, &b.text, b.node_id, &b.style));
        assert_eq!(format!("{:?}", a.layout), format!("{:?}", b.layout), "{} #{}", a.tag, a.node_id);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
    }
    #[test]
    fn multicol_bounds_reference_spans_breaks_exclusions_resize_fonts_callbacks_pixels() {
        let _environment = crate::layout::inline_layout::capture_font_metric_environment().install();
        crate::layout::inline_layout::set_font_metric_override("Later Column Fixture",
            crate::layout::inline_layout::FontMetricOverride { size_adjust: Some(1.25), ..Default::default() });
        for fill in ["auto", "balance"] { for direction in ["ltr", "rtl"] {
            let seed = crate::parse_html(&format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Later Column Fixture','Rune Cache Fixture'}}\
                #columns{{columns:3;column-gap:7.25px;column-fill:{fill};direction:{direction};max-height:170px}}\
                p{{margin:2.5px 0}}.span{{column-span:all}}.float{{float:left;width:17px;height:30px;shape-outside:circle(45%)}}widget{{display:block}}</style>\
                <section id=columns><div><p>Neutral words ffi wrap across columns</p><p style='break-before:column'>Forced break</p>\
                <div class=span>Spanner words</div><p><i class=float></i>Words beside exclusion</p><widget></widget>\
                <p style='break-after:column'>Another forced boundary</p><p>Final words with content</p></div></section>"));
            for scale in [1.0, 2.0] { for tiles in [false, true] { for callbacks in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiles;
                let mut metrics = Vec::new();
                for arrived in [false, true] {
                    if arrived {
                        let mut face = renderer.font_system.db().faces().next().unwrap().clone();
                        face.id = fontdb::ID::dummy();
                        face.families = vec![("Later Column Fixture".into(), fontdb::Language::English_UnitedStates)];
                        renderer.font_system.db_mut().push_face_info(face);
                    }
                    let mut run = |reference| {
                        let _scope = Scope::enter(reference);
                        let mut doc = seed.clone();
                        crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
                        let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system);
                        engine.viewport_h = 240.0; engine.scale = scale;
                        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                        if callbacks {
                            let capture = calls.clone();
                            engine.component_registry.register("widget", std::sync::Arc::new(move |node, width| {
                                capture.lock().unwrap().push((node.node_id, width.to_bits())); (23.25, 19.5)
                            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                        }
                        let mut results = Vec::new();
                        for (pass, width) in [420.0, 420.0, 240.0, 500.0].into_iter().enumerate() {
                            if pass == 2 {
                                let target = doc.get_element_by_id("columns").unwrap();
                                doc.set_attribute(target, "style", "column-count:2;font-size:19px");
                            }
                            engine.layout(&mut doc, width);
                            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
                            results.push((doc.root.clone(), pixels.data().to_vec()));
                        }
                        let calls = calls.lock().unwrap().clone();
                        (results, calls, WORK.with(std::cell::Cell::get))
                    };
                    let expected = run(true); let actual = run(false);
                    assert!(actual.2[0] > 0, "fixture must exercise balancing reductions");
                    assert_eq!(expected.2[0], 2 * actual.2[0]);
                    assert_eq!(actual.2[1..], expected.2[1..]); assert_eq!(actual.1, expected.1);
                    if callbacks { assert!(!actual.1.is_empty(), "component callback must run"); }
                    for (pass, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
                        compare(&a.0, &b.0);
                        assert!(a.1 == b.1, "{fill}/{direction}/DPR{scale}/tiles{tiles}/callbacks{callbacks}/font{arrived}/pass{pass} first pixel {:?}",
                            a.1.chunks_exact(4).zip(b.1.chunks_exact(4)).position(|(a, b)| a != b));
                    }
                    let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system);
                    let mut style = ComputedStyle::default(); style.font.font_family = "Later Column Fixture, Rune Cache Fixture".into();
                    metrics.push(engine.measure_text_for_style("Neutral words ffi", 16.0, &style).to_bits());
                }
                assert_ne!(metrics[0], metrics[1], "actual font arrival must change metrics");
            } } }
        } }
    }
}

/// Line clearance can span multiple fragmentainers even when the
/// containing block starts beside the first fragment of the float.
fn starts_with_clearing_break(node: &WebCore) -> bool {
    node.effective_children().iter().find(|child|
        child.used_display() != Display::None && !multicol_collapsed_whitespace(child))
        .is_some_and(|child| child.tag == "br" && child.style.box_.clear == Clear::Both)
}

/// Project the earlier floats onto the same continuous block axis used
/// by the inline measurement. The fragment plan cuts the resulting gap
/// across the real columns and publishes its physical geometry.
fn column_line_clearance_context(columns: &[FloatContext], first: usize, origin_x: f32,
    origin_y: f32, height: &dyn Fn(usize) -> f32) -> FloatContext {
    let mut context = FloatContext { origin_x, origin_y, floats: Vec::new() };
    let mut offset = 0.0;
    for (column, local) in columns.iter().enumerate().skip(first) {
        context.floats.extend(local.floats.iter().cloned().map(|mut float| {
            float.rect.y += offset;
            float.clear += offset;
            float
        }));
        offset += height(column);
    }
    context
}

fn multicol_collapsed_whitespace(node: &WebCore) -> bool {
    node.is_text_node()
        && node
            .text
            .chars()
            .all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'))
        && !node.style.text.white_space.preserves_spaces() && !node.style.text.white_space.preserves_breaks()
}

/// In-flow block descendants that take part in an ancestor's line clamp. A
/// descendant with its own `line-clamp` owns its lines and their flags, and
/// one that establishes an independent formatting context is skipped: its
/// lines are not counted (css-overflow-4 §5.4; WPT `webkit-line-clamp-011`,
/// `-012`, `-013`, `-029`). A rendered `fieldset` establishes one too
/// (HTML §15.3.13; WPT `webkit-line-clamp-027`).
pub(super) fn clamp_participant(child: &WebCore) -> bool {
    is_in_flow_block(child) && child.style.clamp_lines().is_none()
        && !node_establishes_bfc(child) && child.tag != "fieldset"
}

/// css-overflow-4 `line-clamp` (and legacy `-webkit-line-clamp`): count the
/// lines of in-flow block descendants in flow order. When content follows the
/// `limit`-th line, flag that line for the clamp ellipsis and return its
/// bottom edge, where the clamped box ends.
fn clamp_descendant_lines(children: &mut [WebCore], limit: usize) -> Option<f32> {
    clamp_descendant_lines_followed(children, limit, false)
}

/// `clamp_descendant_lines` for a slice that content in the same flow
/// follows (`content_follows`: a split inline flow's later lines or blocks,
/// WPT `line-clamp-030`): the `limit`-th line is then flagged even when
/// nothing in `children` comes after it.
pub(super) fn clamp_descendant_lines_followed(children: &mut [WebCore], limit: usize, content_follows: bool)
    -> Option<f32>
{
    // Pass 1: the bottom of the limit-th line, and whether anything follows.
    // Content without lines (an empty block with a height, an independent
    // formatting context) after that line still makes the box clamp (WPT
    // `line-clamp-036`).
    fn find(children: &[WebCore], remaining: &mut usize, bottom: &mut Option<f32>) -> bool {
        for child in children {
            if bottom.is_some() {
                if follows_clamp_point(child) { return true; }
                continue;
            }
            if !clamp_participant(child) { continue; }
            if child.layout.line_cache.is_empty() {
                if find(&child.children, remaining, bottom) { return true; }
                continue;
            }
            for line in &child.layout.line_cache {
                if bottom.is_some() { return true; }
                *remaining -= 1;
                if *remaining == 0 { *bottom = Some(line.y + line.height); }
            }
        }
        false
    }
    // Pass 2: flag the limit-th line and hide the in-flow boxes and floats
    // after it (css-overflow-4 `continue: collapse`; WPT `line-clamp-017`,
    // `line-clamp-with-floats-*`). Lines after the flagged one in its own
    // box are skipped at paint. Absolutely positioned boxes stay visible
    // unless a hidden box contains them: their containing block then follows
    // the clamp point (WPT `line-clamp-with-abspos-*`).
    fn mark(children: &mut [WebCore], remaining: &mut usize, found: &mut bool) {
        for child in children.iter_mut() {
            if *found {
                if !matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
                    child.layout.clamp_hidden = true;
                }
                continue;
            }
            if !clamp_participant(child) { continue; }
            if child.layout.line_cache.is_empty() {
                mark(&mut child.children, remaining, found);
                continue;
            }
            if *remaining <= child.layout.line_cache.len() {
                child.layout.line_cache[*remaining - 1].has_clamped_continuation = true;
                *found = true;
                continue;
            }
            *remaining -= child.layout.line_cache.len();
        }
    }
    let mut bottom = None;
    if !find(children, &mut limit.clone(), &mut bottom) && !content_follows { return None; }
    bottom?;
    mark(children, &mut limit.clone(), &mut false);
    bottom
}

/// css-overflow-4 §5.4 in a vertical flow: the block offset, from the flow's
/// block-start, where a clamp over block descendants ends the box. That is the
/// block-end edge of the `limit`-th line, plus the block-end padding and border
/// of the boxes around it. `None` when no content follows that line.
/// Descendants' lines are kept in their own logical space, so each is mapped
/// to physical space (`InlineFlowGeometry::physical_rect`). It is measured
/// from its top-level child's margin-box block-start edge, which is
/// independent of where that child currently sits. In vertical-rl, a box
/// around five 40px lines clamped at 3 is 120px wide, not 200px (WPT css-grid
/// `grid-align-baseline-line-clamp-002`, "Wrapping div").
fn vertical_clamp_end(node: &WebCore, paths: &[BlockChildPath<'_>], offsets: &[f32], limit: usize, rtl: bool)
    -> Option<f32>
{
    // The block-end offset of the `remaining`-th line of `child` from
    // `edge`, the physical block-start edge it is measured from. Returns
    // Err when a box's lines cannot be mapped (no logical geometry).
    fn find(child: &WebCore, edge: f32, rtl: bool, remaining: &mut usize) -> Result<Option<f32>, ()> {
        if !clamp_participant(child) { return Ok(None); }
        let end_edges = if rtl { child.layout.content_rect.x - child.layout.border_rect.x }
            else { child.layout.border_rect.right() - child.layout.content_rect.right() };
        if !child.layout.line_cache.is_empty() {
            if *remaining > child.layout.line_cache.len() {
                *remaining -= child.layout.line_cache.len();
                return Ok(None);
            }
            let line = &child.layout.line_cache[*remaining - 1];
            let mapping = child.layout.inline_flow_geometry().ok_or(())?;
            let rect = mapping.physical_rect(child.layout.content_rect, Rect::new(line.x, line.y, line.width, line.height));
            let end = if rtl { edge - rect.x } else { rect.right() - edge };
            return Ok(Some(end + end_edges));
        }
        for grandchild in &child.children {
            if let Some(end) = find(grandchild, edge, rtl, remaining)? { return Ok(Some(end + end_edges)); }
        }
        Ok(None)
    }
    let total: usize = paths.iter().map(|path| clamp_participant_lines(grid_child_ref(node, path))).sum();
    let mut remaining = limit;
    for (index, (path, offset)) in paths.iter().zip(offsets).enumerate() {
        let child = grid_child_ref(node, path);
        let edge = if rtl { child.layout.margin_rect.right() } else { child.layout.margin_rect.x };
        let Some(end) = find(child, edge, rtl, &mut remaining).ok()? else { continue };
        let follows = total > limit || paths[index + 1..].iter().any(|path| follows_clamp_point(grid_child_ref(node, path)));
        return follows.then_some(offset + end);
    }
    None
}

/// Lines an enclosing line-clamp container still keeps, and the content
/// bottom its height clamp allows, while a block it clamps lays out.
#[derive(Clone, Copy, Debug)]
pub(super) struct AncestorClamp {
    pub(super) lines: Option<usize>,
    pub(super) bottom: Option<f32>,
    /// The container clamps with the legacy `-webkit-line-clamp`, whose
    /// ellipsis never displaces a line's content whole (WPT css-grid
    /// `grid-align-baseline-line-clamp-001`: a nested block's third line
    /// keeps its inline-block beside the ellipsis).
    pub(super) legacy: bool,
    /// Content follows this block inside the clamping container.
    pub(super) content_after: bool,
}

thread_local! {
    pub(super) static ANCESTOR_CLAMP: std::cell::Cell<Option<AncestorClamp>> = const { std::cell::Cell::new(None) };
}

/// Restores the enclosing value when a block's children are done.
struct AncestorClampScope(Option<AncestorClamp>);

impl Drop for AncestorClampScope {
    fn drop(&mut self) { ANCESTOR_CLAMP.set(self.0); }
}

/// The lines of `child` an ancestor's clamp counts.
pub(super) fn clamp_participant_lines(child: &WebCore) -> usize {
    if !clamp_participant(child) { return 0; }
    if !child.layout.line_cache.is_empty() { return child.layout.line_cache.len(); }
    child.children.iter().map(clamp_participant_lines).sum()
}

/// Content that, placed after a clamp point, makes the clamp take effect:
/// any rendered in-flow box or float, but not collapsible white space.
pub(super) fn follows_clamp_point(child: &WebCore) -> bool {
    !matches!(child.used_display(), Display::None)
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        && !(child.is_text_node() && !child.style.text.white_space.preserves_spaces()
            && child.text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')))
}

/// A box whose own lines were clamped (`line-clamp` on an inline formatting
/// context) hides the atomic inlines, floats and blocks laid out after its
/// last line, as content after the clamp point (css-overflow-4 §5.4; WPT
/// `line-clamp-032`, `line-clamp-with-floats-003`). Absolutely positioned
/// children stay: their containing block contains the clamp point.
pub(super) fn hide_children_after_own_clamp(node: &mut WebCore) {
    let bottom = node.layout.line_cache.last().filter(|line| line.has_clamped_continuation)
        .map(|line| line.y + line.height);
    // Children of a box without lines are flagged by an ancestor's
    // `clamp_descendant_lines` instead.
    if node.layout.line_cache.is_empty()
        || (bottom.is_none() && !node.children.iter().any(|child| child.layout.clamp_hidden)) { return; }
    match bottom {
        Some(bottom) => hide_inline_content_below(node, bottom, true),
        // A split block's line took the clamp (`split_flow_clamp`): the
        // blocks it hid stay hidden.
        None if node.layout.clamped_descendant_line() => {}
        None => for child in &mut node.children { child.layout.clamp_hidden = false; },
    }
}

/// `hide_inline_content_below` for a vertical box whose lines are logical:
/// the atomic inlines, floats and blocks past the block-end edge of its
/// clamped line (left of it in the -rl modes) are content after the clamp
/// point.
fn hide_vertical_content_after_clamp(node: &mut WebCore) {
    let Some(mapping) = node.layout.inline_flow_geometry().copied() else { return };
    let Some(line) = node.layout.line_cache.iter().find(|line| line.has_clamped_continuation) else { return };
    let rect = mapping.physical_rect(node.layout.content_rect, Rect::new(line.x, line.y, line.width, line.height));
    let rtl = matches!(mapping.writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    for child in &mut node.children {
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) || child.is_text_node() { continue; }
        let margin = child.layout.margin_rect;
        child.layout.clamp_hidden = if rtl { margin.right() <= rect.x + 0.5 } else { margin.x >= rect.right() - 0.5 };
    }
}

/// The atomic inlines, floats and blocks of an inline formatting context
/// placed below its clamped line are content after the clamp point; inline
/// boxes that continue past that line lose the fragments on dropped lines
/// (WPT `block-ellipsis-004`) when `trim`: only a box that lays out again
/// whenever its clamp changes may lose them (its own clamp).
fn hide_inline_content_below(node: &mut WebCore, bottom: f32, trim: bool) {
    for child in &mut node.children {
        child.layout.clamp_hidden = !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && !child.is_text_node() && child.layout.margin_rect.y >= bottom - 0.5;
    }
    fn trim_fragments(children: &mut [WebCore], bottom: f32) {
        for child in children {
            if child.used_display() != Display::Inline || child.is_text_node() { continue; }
            if child.layout.box_fragments.len() > 1 {
                child.layout.box_fragments.retain(|rect| rect.y < bottom - 0.5);
            }
            trim_fragments(&mut child.children, bottom);
        }
    }
    if trim { trim_fragments(&mut node.children, bottom); }
    // An absolutely positioned box inside an inline box whose every
    // fragment lies after the clamp point has a hidden containing block, so
    // it is hidden too (WPT `line-clamp-with-abspos-017`: the ellipsis
    // displaced the inline box's start to a dropped line).
    fn hide_positioned_in_hidden_inlines(children: &mut [WebCore], bottom: f32) {
        for child in children {
            if child.used_display() != Display::Inline || child.is_text_node() || child.is_atomic_inline_replaced() {
                continue;
            }
            let hidden = !child.layout.box_fragments.is_empty()
                && child.layout.box_fragments.iter().all(|rect| rect.y >= bottom - 0.5);
            for grandchild in &mut child.children {
                if matches!(grandchild.style.box_.position, Position::Absolute | Position::Fixed) {
                    grandchild.layout.clamp_hidden = hidden;
                }
            }
            hide_positioned_in_hidden_inlines(&mut child.children, bottom);
        }
    }
    hide_positioned_in_hidden_inlines(&mut node.children, bottom);
}

/// css-overflow-4 §5.4.1: the floats of a line-clamp container's block
/// formatting context are clipped to its unshaped block-end content edge
/// (WPT `line-clamp-with-floats-005`, `-011`). Floats of a box that is no
/// longer a line-clamp container lose the clip. A container then settles its
/// scroll extents again, without its invisible content or the clipped part
/// of its floats (`line-clamp-with-floats-010`).
pub(super) fn set_clamp_float_clips(engine: &LayoutEngine, node: &mut WebCore) {
    fn walk(children: &mut [WebCore], bottom: Option<f32>) {
        for child in children {
            if child.style.box_.float != Float::None {
                let clip = bottom.map(|bottom| bottom - child.layout.margin_rect.y);
                child.layout.set_clamp_float_clip(clip);
            } else if !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
                && !child.is_text_node() && !node_establishes_bfc(child)
                && !child.is_atomic_inline_replaced()
            {
                walk(&mut child.children, bottom);
            }
        }
    }
    let container = node.style.is_line_clamp_container();
    if !container && !node.layout.clamp_float_clip_owner() { return; }
    node.layout.set_clamp_float_clip_owner(container);
    let bottom = container.then(|| node.layout.content_rect.y + node.layout.content_rect.h);
    walk(&mut node.children, bottom);
    if container {
        let content = node.layout.content_rect;
        let flow_w = node.layout.line_cache.iter().map(|line| line.x + line.width - content.x)
            .fold(content.w, f32::max);
        super::settle_scroll_extents(engine, node, (content.x, content.y), (content.w, content.h),
            flow_w, content.h);
    }
}

/// The in-flow block structure of a line-clamp container's block formatting
/// context, in flow order: where its possible clamp points lie.
enum ClampEvent {
    Start(Vec<usize>),
    Line(Vec<usize>, usize),
    End(Vec<usize>),
    /// An in-flow box whose lines do not take part (an independent
    /// formatting context, or a box with its own clamp).
    Opaque(Vec<usize>),
}

fn clamp_events(children: &[WebCore], path: &mut Vec<usize>, out: &mut Vec<ClampEvent>) {
    for (index, child) in children.iter().enumerate() {
        if !is_in_flow_block(child) { continue; }
        path.push(index);
        if !clamp_participant(child) {
            out.push(ClampEvent::Opaque(path.clone()));
        } else {
            out.push(ClampEvent::Start(path.clone()));
            if child.layout.line_cache.is_empty() {
                clamp_events(&child.children, path, out);
            } else {
                out.extend((0..child.layout.line_cache.len()).map(|line| ClampEvent::Line(path.clone(), line)));
            }
            out.push(ClampEvent::End(path.clone()));
        }
        path.pop();
    }
}

fn node_at<'a>(children: &'a [WebCore], path: &[usize]) -> &'a WebCore {
    let (first, rest) = path.split_first().expect("non-empty clamp path");
    if rest.is_empty() { &children[*first] } else { node_at(&children[*first].children, rest) }
}

fn node_at_mut<'a>(children: &'a mut [WebCore], path: &[usize]) -> &'a mut WebCore {
    let (first, rest) = path.split_first().expect("non-empty clamp path");
    if rest.is_empty() { &mut children[*first] } else { node_at_mut(&mut children[*first].children, rest) }
}

/// Hide the in-flow boxes and floats after `path` in flow order: content
/// after a clamp point (css-overflow-4 §5.4.1 invisible boxes).
fn hide_after_clamp_path(children: &mut [WebCore], path: &[usize]) {
    let Some((first, rest)) = path.split_first() else { return };
    for child in children.iter_mut().skip(first + 1) {
        if !matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            child.layout.clamp_hidden = true;
        }
    }
    hide_after_clamp_path(&mut children[*first].children, rest);
}

/// The border-box bottom of a box whose content ends at `y`: a box with a
/// content-based automatic height shrinks to it within its `min-height` /
/// `max-height`; any other keeps its used height (css-overflow-4 §5.4.1;
/// WPT `line-clamp-auto-035`, `-042`, `-044`, `-046`, `-047`).
fn clamped_box_bottom(engine: &LayoutEngine, node: &WebCore, y: f32, font_px: f32, root_font_px: f32) -> f32 {
    let layout = &node.layout;
    let border_bottom = layout.border_rect.y + layout.border_rect.h;
    if !node.style.box_.height.is_auto() || node.has_height_containment() { return border_bottom; }
    let content_bottom = layout.content_rect.y + layout.content_rect.h;
    let extra = if node.style.box_.box_sizing == BoxSizing::BorderBox {
        layout.border_rect.h - layout.content_rect.h
    } else { 0.0 };
    let resolve = |length: &CssLength, fallback: f32| if length.is_auto() || length.is_none() || length.has_percentage() {
        fallback
    } else {
        (engine.res_len_for_style(&node.style, length, font_px, 0.0, root_font_px) - extra).max(0.0)
    };
    let min = resolve(&node.style.box_.min_height, 0.0);
    let max = resolve(&node.style.box_.max_height, f32::INFINITY).max(min);
    layout.content_rect.y + (y - layout.content_rect.y).max(0.0).clamp(min, max) + (border_bottom - content_bottom)
}

/// A box's border-box bottom and its own bottom margin.
fn box_bottom_and_margin(node: &WebCore) -> (f32, f32) {
    let bottom = node.layout.border_rect.y + node.layout.border_rect.h;
    (bottom, ((node.layout.margin_rect.y + node.layout.margin_rect.h) - bottom).max(0.0))
}

/// `box_bottom_and_margin` for the clamp point after the box at `path`. A
/// self-collapsing box's margins collapse with the bottom margin of the
/// in-flow sibling before it, so the point sits at that sibling's border
/// bottom with the largest of those margins (CSS 2.1 §8.3.1; WPT
/// `line-clamp-auto-032`).
fn clamp_point_bottom_and_margin(children: &[WebCore], path: &[usize]) -> (f32, f32) {
    let (bottom, margin) = box_bottom_and_margin(node_at(children, path));
    let (last, parent) = path.split_last().expect("non-empty clamp path");
    let siblings = if parent.is_empty() { children } else { node_at(children, parent).children.as_slice() };
    let self_collapsing = |child: &WebCore| child.layout.border_rect.h.abs() < 0.01
        && child.layout.line_cache.is_empty();
    if !self_collapsing(&siblings[*last]) { return (bottom, margin); }
    let mut collapsed = 0.0f32;
    for sibling in siblings[..=*last].iter().rev().filter(|child| is_in_flow_block(child)) {
        if self_collapsing(sibling) {
            collapsed = collapsed.max(sibling.layout.resolved_margin_top).max(sibling.layout.resolved_margin_bottom);
            continue;
        }
        let (bottom, margin) = box_bottom_and_margin(sibling);
        return (bottom, collapsed.max(margin));
    }
    (bottom, margin)
}

/// The content height a line-clamp container has when its content ends at
/// border edge `y`, with `margin` the bottom margin of the box ending there,
/// inside the boxes along `chain` (outermost first). Each box with a
/// content-based height ends there (`clamped_box_bottom`); a bottom margin
/// collapses through boxes without bottom padding or border, and the
/// container, a formatting context root, holds the last one (WPT
/// `line-clamp-auto-029`, `-030`). With `apply`, the boxes are shortened to
/// those heights (recorded in `clamp_shrink` for `restore_clamp_shrink`).
#[allow(clippy::too_many_arguments)]
fn clamp_chain_height(engine: &LayoutEngine, children: &mut [WebCore], chain: &[usize], mut y: f32,
    mut margin: f32, content_y: f32, font_px: f32, root_font_px: f32, apply: bool) -> f32 {
    let mut fonts = Vec::with_capacity(chain.len());
    let mut font = font_px;
    for depth in 1..=chain.len() {
        font = node_at(children, &chain[..depth]).style.font_size_px(font, root_font_px);
        fonts.push(font);
    }
    for depth in (1..=chain.len()).rev() {
        let node = node_at_mut(children, &chain[..depth]);
        let layout = &node.layout;
        let border_bottom = layout.border_rect.y + layout.border_rect.h;
        let own_margin = ((layout.margin_rect.y + layout.margin_rect.h) - border_bottom).max(0.0);
        let bottom_edges = border_bottom - (layout.content_rect.y + layout.content_rect.h);
        let through = clamped_box_bottom(engine, node, y, fonts[depth - 1], root_font_px);
        // The child's margin collapses through this box's bottom when nothing
        // separates them and the box ends right at the child.
        let (bottom, next_margin) = if bottom_edges.abs() < 0.01 && (through - y).abs() < 0.01 {
            (through, margin.max(own_margin))
        } else {
            (clamped_box_bottom(engine, node, y + margin, fonts[depth - 1], root_font_px), own_margin)
        };
        if apply {
            let layout = &mut node.layout;
            let delta = layout.border_rect.y + layout.border_rect.h - bottom;
            if delta > 0.01 {
                layout.content_rect.h = (layout.content_rect.h - delta).max(0.0);
                layout.padding_rect.h -= delta;
                layout.border_rect.h -= delta;
                layout.margin_rect.h -= delta;
                let total = layout.clamp_shrink().map_or(0.0, |(before, _)| before) + delta;
                let shrunk = layout.border_rect.h;
                layout.set_clamp_shrink(Some((total, shrunk)));
            }
        }
        (y, margin) = (bottom, next_margin);
    }
    y + margin - content_y
}

/// Undo `clamp_chain_height` before a clamp container lays out again, for
/// boxes not laid out since (their border box still has the shrunk height).
fn restore_clamp_shrink(children: &mut [WebCore]) {
    for child in children.iter_mut() {
        let shrink = child.layout.clamp_shrink();
        if shrink.is_some() { child.layout.set_clamp_shrink(None); }
        if let Some((delta, shrunk)) = shrink
            && (child.layout.border_rect.h - shrunk).abs() < 0.001
        {
            child.layout.content_rect.h += delta;
            child.layout.padding_rect.h += delta;
            child.layout.border_rect.h += delta;
            child.layout.margin_rect.h += delta;
        }
        if is_in_flow_block(child) && child.style.clamp_lines().is_none() {
            restore_clamp_shrink(&mut child.children);
        }
    }
}

/// css-overflow-4 §5.4.1 auto clamp point of a line-clamp container whose
/// content overflows its height limit: the last possible clamp point (between
/// two line boxes of an inline formatting context in its block formatting
/// context, or between two in-flow block siblings) such that it and every
/// earlier one keep the container within `limit`; at worst the container's
/// start. Content after it is hidden, and the line box right before it, if
/// nothing in flow comes between, takes the block ellipsis (WPT
/// `line-clamp-auto-034`, `-036`). Returns the clamped content height.
fn auto_clamp_descendants(engine: &LayoutEngine, node: &mut WebCore, content_y: f32, limit: f32,
    font_px: f32, root_font_px: f32) -> Option<f32> {
    let mut events = Vec::new();
    clamp_events(&node.children, &mut Vec::new(), &mut events);
    if events.is_empty() { return None; }
    // A trimmed container's kept last line is its last formatted line, so
    // it fits the limit trimmed (`text_box_trim::clamp_allowance`).
    let trims = node.style.rare().text_box_trim != 0;
    let first_ascent = if trims { events.iter().find_map(|event| match event {
        ClampEvent::Line(path, index) => Some(node_at(&node.children, path).layout.line_cache[*index].ascent),
        _ => None,
    }) } else { None };
    let style = node.style.clone();
    let allowance = |holder: &WebCore, line: Option<&crate::types::LayoutLine>| match line {
        Some(line) if trims => super::text_box_trim::clamp_allowance(engine, &style, holder, first_ascent,
            line.ascent, line.height),
        _ => 0.0,
    };
    // (event index the point follows, container height there)
    let mut chosen: Option<(usize, f32)> = None;
    for (index, pair) in events.windows(2).enumerate() {
        let height = match pair {
            [ClampEvent::Line(a, line), ClampEvent::Line(b, _)] if a == b => {
                let box_ = node_at(&node.children, a);
                let kept = &box_.layout.line_cache[*line];
                let bottom = kept.y + kept.height - allowance(box_, Some(kept));
                clamp_chain_height(engine, &mut node.children, a, bottom, 0.0, content_y, font_px, root_font_px, false)
            }
            [ClampEvent::End(a) | ClampEvent::Opaque(a), ClampEvent::Start(b) | ClampEvent::Opaque(b)]
                if a[..a.len() - 1] == b[..b.len() - 1] =>
            {
                let (bottom, margin) = clamp_point_bottom_and_margin(&node.children, a);
                // A box ending at its last formatted line.
                let trimmed = if trims {
                    super::text_box_trim::last_formatted_line(node_at(&node.children, a))
                        .map_or(0.0, |(holder, line)| allowance(holder, Some(line)))
                } else { 0.0 };
                clamp_chain_height(engine, &mut node.children, &a[..a.len() - 1], bottom - trimmed, margin, content_y,
                    font_px, root_font_px, false)
            }
            _ => continue,
        };
        if height > limit + 0.01 { break; }
        chosen = Some((index, height));
    }
    let Some((index, height)) = chosen else {
        // The container's start: nothing in flow stays.
        for child in &mut node.children {
            if !matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
                child.layout.clamp_hidden = true;
            }
        }
        return Some(0.0);
    };
    let path = match &events[index] {
        ClampEvent::Line(path, _) | ClampEvent::End(path) | ClampEvent::Opaque(path) | ClampEvent::Start(path) => path.clone(),
    };
    let (chain, bottom, margin) = match &events[index] {
        ClampEvent::Line(path, line) => {
            let line = &node_at(&node.children, path).layout.line_cache[*line];
            (path.as_slice(), line.y + line.height, 0.0)
        }
        _ => {
            let (bottom, margin) = clamp_point_bottom_and_margin(&node.children, &path);
            (&path[..path.len() - 1], bottom, margin)
        }
    };
    let chain = chain.to_vec();
    let height = clamp_chain_height(engine, &mut node.children, &chain, bottom, margin, content_y,
        font_px, root_font_px, true).max(height);
    hide_after_clamp_path(&mut node.children, &path);
    // The ellipsis goes on the line box the point follows, past closing
    // boundaries only.
    let ellipsis = events[..=index].iter().rev().find(|event| !matches!(event, ClampEvent::End(_)));
    if let Some(ClampEvent::Line(path, line)) = ellipsis {
        node_at_mut(&mut node.children, path).layout.line_cache[*line].has_clamped_continuation = true;
        engine.note_clamped_line();
    }
    if let ClampEvent::Line(path, _) = &events[index] {
        hide_inline_content_below(node_at_mut(&mut node.children, path), bottom, false);
    }
    Some(height.max(0.0))
}

/// Undo a previous `clamp_descendant_lines` flag; descendants may not relayout.
pub(super) fn clear_descendant_clamp_flags(children: &mut [WebCore]) {
    for child in children.iter_mut() {
        child.layout.clamp_hidden = false;
        if !is_in_flow_block(child) || child.style.clamp_lines().is_some() { continue; }
        for line in &mut child.layout.line_cache { line.has_clamped_continuation = false; }
        clear_descendant_clamp_flags(&mut child.children);
    }
}

pub(crate) fn is_in_flow_block(c: &WebCore) -> bool {
    !matches!(c.used_display(), Display::None)
        && matches!(c.style.box_.float, Float::None)
        && matches!(
            c.style.box_.position,
            Position::Static | Position::Relative | Position::Sticky
        )
        && (c.style.is_block_level() || super::inline_layout::wraps_only_block_flow(c))
}

/// Whether `child` of a block container with block children opens an
/// anonymous block (the rule `wrap_mixed_children_in_anonymous_blocks`
/// follows): in-flow inline content other than collapsible white space.
pub(crate) fn opens_anonymous_block(child: &WebCore) -> bool {
    is_in_flow_inline(child) && !(child.is_text_node()
        && child.text.chars().all(|ch| ch.is_ascii_whitespace())
        && super::is_collapsed_whitespace_text(child))
}

fn is_in_flow_inline(c: &WebCore) -> bool {
    !matches!(c.used_display(), Display::None)
        && matches!(c.style.box_.float, Float::None)
        && matches!(
            c.style.box_.position,
            Position::Static | Position::Relative | Position::Sticky
        )
        && (c.style.is_inline_level() || c.is_text_node() || contents_holds_only_inline_flow(c))
        && !super::inline_layout::wraps_only_block_flow(c)
}

/// A `display: contents` element whose generated boxes are all inline-level
/// joins its parent's inline run instead of interrupting it.
fn contents_holds_only_inline_flow(c: &WebCore) -> bool {
    c.used_display() == Display::Contents
        && !c.effective_children().is_empty()
        && c.effective_children().iter().all(|child| {
            child.used_display() == Display::None
                || !matches!(child.style.box_.position, Position::Static | Position::Relative | Position::Sticky)
                || !matches!(child.style.box_.float, Float::None)
                || is_in_flow_inline(child)
        })
}

fn has_renderable_content(anon: &WebCore) -> bool {
    anon.children
        .iter()
        .any(|c| !c.is_text_node() || !c.text.chars().all(|ch| ch.is_ascii_whitespace())
            || !super::is_collapsed_whitespace_text(c))
}

pub(crate) fn make_anonymous_block(parent: &WebCore) -> WebCore {
    let mut anon = WebCore::new("anonymous-block");
    // CSS 2.1 anonymous boxes inherit inherited properties only; all other
    // properties have their initial values, not the parent's decorations/content.
    let mut style = ComputedStyle::default();
    style.inherit_from(&parent.style);
    // `inherit_from` hands elements the root's own computed writing mode
    // (css-writing-modes-4 §8); an anonymous box belongs to the root's box
    // and flows in its used one (WPT `wm-propagation-body-042`..`054`).
    if parent.style.rare().root_own_writing.is_some() {
        style.text.writing_mode = parent.style.text.writing_mode;
        style.text.direction = parent.style.text.direction;
    }
    style.box_.display = Display::Block;
    anon.style = std::sync::Arc::new(style);
    anon.node_id = 0;
    anon.layout.layout_dirty = true;
    anon
}

/// Recursively unwraps synthetic block and table fragments in the tree
/// so that cascading and re-layout operate on clean, idempotent DOM structures.
pub fn unwrap_all_anonymous_blocks(node: &mut WebCore) {
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        // Flatten here before borrowing children for traversal. Repeating also
        // removes nested synthetic wrappers while preserving sibling order.
        let is_fragment = |child: &WebCore| {
            matches!(
                child.tag.as_str(),
                "anonymous-block"
                    | "anonymous-table"
                    | "anonymous-table-row"
                    | "anonymous-table-cell"
            )
        };
        for children in std::iter::once(&mut node.children)
            .chain(node.shadow_root.iter_mut().map(|shadow| &mut shadow.children)) {
            while children.iter().any(is_fragment) {
                node.layout.layout_dirty = true;
                let old_children = std::mem::take(children);
                for child in old_children {
                    if is_fragment(&child) {
                        children.extend(child.children);
                    } else {
                        children.push(child);
                    }
                }
            }
        }
        if let Some(shadow) = &mut node.shadow_root {
            pending.extend(shadow.children.iter_mut());
        }
        pending.extend(node.children.iter_mut());
    }
}

pub(crate) fn unwrap_anonymous_children(node: &mut WebCore) {
    // The `::details-content` box is not a mixed-content fragment; it stays.
    while node.effective_children().iter().any(|c| c.tag == "anonymous-block" && !c.layout.details_content_box) {
        // The removed fragment owned the inline layout. Its parent cannot
        // reuse geometry until that text layout has been reconstructed.
        node.layout.layout_dirty = true;
        let old_children = std::mem::take(node.effective_children_mut());
        for child in old_children {
            if child.tag == "anonymous-block" && !child.layout.details_content_box {
                node.effective_children_mut().extend(child.children);
            } else {
                node.effective_children_mut().push(child);
            }
        }
    }
}

#[inline]
fn mixed_guard_visit() {
    #[cfg(test)]
    BLOCK_MIXED_GUARD_VISITS.with(|visits| visits.set(visits.get() + 1));
}

fn non_whitespace_in_flow_inline(child: &WebCore) -> bool {
    if contents_holds_only_inline_flow(child) {
        return child.effective_children().iter().any(non_whitespace_in_flow_inline);
    }
    is_in_flow_inline(child) && !(child.is_text_node() && child.text.chars().all(|ch| {
        #[cfg(test)]
        BLOCK_MIXED_WHITESPACE_INSPECTIONS.with(|count| count.set(count.get() + 1));
        ch.is_ascii_whitespace()
    }) && super::is_collapsed_whitespace_text(child))
}

/// `child` (the `index`th of its parent) is block flow: a block-level box,
/// or a `display: contents` element whose boxes include block flow
/// (`contents_flags`, from `contents_block_flow_flags`).
fn is_block_flow_child(child: &WebCore, index: usize, contents_flags: &[bool]) -> bool {
    is_in_flow_block(child) || contents_flags.get(index).copied().unwrap_or(false)
}

/// CSS Display 3 §2.5: a `display: contents` element's boxes are its
/// parent's, so the parent's anonymous-block decision (CSS 2.1 §9.2.1.1) runs
/// over the flattened list. For each child, whether it is a `display:
/// contents` element whose boxes include block flow; empty (no allocation)
/// when `node` has no such child. Bottom-up, so each element is classified
/// once per pass: each contents child first gets its own inline runs wrapped
/// (`wrap_contents_children`), which also answers its flag.
///
/// Anonymous blocks are tree nodes and cannot span two DOM parents, so an
/// inline run that straddles the contents boundary (`a <c>b <div/></c>`)
/// becomes two anonymous blocks, `a` and `b` on separate lines, where Chrome
/// keeps one line (`contents_straddling_inline_run_breaks_at_the_boundary`).
#[inline(never)]
fn contents_block_flow_flags(node: &mut WebCore) -> Vec<bool> {
    let is_contents = |c: &WebCore| c.used_display() == Display::Contents && !c.is_text_node();
    let is_anon = |c: &WebCore| c.tag == "anonymous-block" && !c.layout.details_content_box;
    if !node.effective_children().iter().any(|c| is_contents(c)
        || is_anon(c) && c.children.iter().any(|g| is_contents(g)))
    {
        return Vec::new();
    }
    // Previous anonymous blocks go first, so the flags index the children
    // the classification sees.
    if node.effective_children().iter().any(|c| is_anon(c)) {
        let old_children = std::mem::take(node.effective_children_mut());
        for child in old_children {
            if is_anon(&child) {
                node.effective_children_mut().extend(child.children);
            } else {
                node.effective_children_mut().push(child);
            }
        }
    }
    node.effective_children_mut().iter_mut()
        .map(|child| is_contents(child) && wrap_contents_children(child))
        .collect()
}

/// Wrap a `display: contents` element's own mixed inline/block children
/// (its boxes join its parent's block flow), and answer whether those boxes
/// include block flow.
#[inline(never)]
fn wrap_contents_children(node: &mut WebCore) -> bool {
    let flags = contents_block_flow_flags(node);
    let block_flow = node.effective_children().iter().enumerate().any(|(index, child)|
        is_block_flow_child(child, index, &flags)
            || child.tag == "anonymous-block" && !child.layout.details_content_box);
    if let Some(mixed_without_wrappers) = fused_mixed_guard(node, &flags) {
        wrap_mixed_children_in_anonymous_blocks_inner(node, mixed_without_wrappers, &flags);
    }
    block_flow
}

#[cfg(test)]
fn original_mixed_guard(node: &WebCore, contents_flags: &[bool]) -> bool {
    node.effective_children().iter().any(|child| {
        mixed_guard_visit(); child.tag == "anonymous-block" && !child.layout.details_content_box
    }) || (node.effective_children().iter().enumerate().any(|(index, child)| {
        mixed_guard_visit(); is_block_flow_child(child, index, contents_flags)
    }) && node.effective_children().iter().any(|child| {
        mixed_guard_visit();
        non_whitespace_in_flow_inline(child)
    }))
}

// Some(true) proves mixed flow without wrappers; Some(false) requires the
// original post-unwrapping classification. No proof survives this call.
fn fused_mixed_guard(node: &WebCore, contents_flags: &[bool]) -> Option<bool> {
    let mut block = false;
    let mut inline = false;
    for (index, child) in node.effective_children().iter().enumerate() {
        mixed_guard_visit();
        if child.tag == "anonymous-block" && !child.layout.details_content_box { return Some(false); }
        if !block && is_block_flow_child(child, index, contents_flags) {
            block = true;
            // Inline-only parents never inspect text. Revisit just the prefix
            // once a block establishes that inline classification is needed.
            inline = node.effective_children()[..index].iter().any(|candidate| {
                mixed_guard_visit();
                non_whitespace_in_flow_inline(candidate)
            });
        }
        if block && !inline { inline = non_whitespace_in_flow_inline(child); }
    }
    (block && inline).then_some(true)
}

pub fn wrap_mixed_children_in_anonymous_blocks(node: &mut WebCore) {
    // Most blocks do not need normalization. Keep their path outside the
    // frame that owns/moves WebCore boxes, especially during deep layout.
    let contents_flags = contents_block_flow_flags(node);
    #[cfg(test)]
    if BLOCK_REPEAT_MIXED_GUARD.with(|flag| flag.get()) {
        if original_mixed_guard(node, &contents_flags) {
            wrap_mixed_children_in_anonymous_blocks_inner(node, false, &contents_flags);
        }
        return;
    }
    if let Some(mixed_without_wrappers) = fused_mixed_guard(node, &contents_flags) {
        wrap_mixed_children_in_anonymous_blocks_inner(node, mixed_without_wrappers, &contents_flags);
    }
}

#[inline(never)]
fn wrap_mixed_children_in_anonymous_blocks_inner(node: &mut WebCore, mixed_without_wrappers: bool,
    contents_flags: &[bool])
{
    // First, unwrap any anonymous blocks from a previous layout pass so that
    // re-layout is idempotent and doesn't create nested anonymous blocks.
    if !mixed_without_wrappers && node.effective_children().iter().any(|c| {
        mixed_guard_visit(); c.tag == "anonymous-block" && !c.layout.details_content_box
    }) {
        let old_children = std::mem::take(node.effective_children_mut());
        for child in old_children {
            if child.tag == "anonymous-block" && !child.layout.details_content_box {
                node.effective_children_mut().extend(child.children);
            } else {
                node.effective_children_mut().push(child);
            }
        }
    }

    // `contents_flags` index these children: when it is non-empty,
    // `contents_block_flow_flags` already unwrapped the previous wrappers.
    if !mixed_without_wrappers && !node.effective_children().iter().enumerate().any(|(index, child)| {
        mixed_guard_visit(); is_block_flow_child(child, index, contents_flags)
    }) {
        return;
    }

    let has_non_whitespace_inline = mixed_without_wrappers || node.effective_children().iter().any(|c| {
        mixed_guard_visit();
        non_whitespace_in_flow_inline(c)
    });

    if !has_non_whitespace_inline {
        return;
    }

    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();

    let old_children = std::mem::take(node.effective_children_mut());
    let mut new_children: Vec<WebCore> = Vec::with_capacity(old_children.len());
    let mut current_anon: Option<WebCore> = None;
    let make_inline_run = || {
        let mut anonymous = make_anonymous_block(node);
        // CSS Writing Modes §2.2: these block-container bidi values govern
        // its immediate inline sequences, including generated wrappers.
        let bidi = node.style.box_.unicode_bidi;
        if matches!(bidi, UnicodeBidi::Override | UnicodeBidi::IsolateOverride | UnicodeBidi::Plaintext) {
            std::sync::Arc::make_mut(&mut anonymous.style).box_.unicode_bidi = bidi;
        }
        anonymous
    };

    // css-pseudo-4 §2.4: the parent's first formatted line, and so its
    // `::first-letter`, lies in an anonymous block made before any in-flow block.
    let mut first_line_taken = false;
    for child in old_children {
        if child.used_display() == Display::None {
            // Boxless children remain in DOM order without interrupting an
            // anonymous inline formatting context.
            if let Some(anon) = current_anon.as_mut() {
                anon.children.push(child);
            } else {
                new_children.push(child);
            }
        } else if is_in_flow_block(&child) {
            if let Some(anon) = current_anon.take() {
                if has_renderable_content(&anon) {
                    new_children.push(anon);
                }
            }
            first_line_taken = true;
            new_children.push(child);
        } else if child.tag == "::first-letter" && !first_line_taken {
            // A boxed (floated) first letter belongs to the anonymous block
            // that holds the first line, whose inline content then skips the
            // letter's bytes (`FirstLetterScope`).
            let anon = current_anon.get_or_insert_with(|| {
                let mut anon = make_inline_run();
                if node.style.first_letter_style.is_some() {
                    std::sync::Arc::make_mut(&mut anon.style).first_letter_style = node.style.first_letter_style.clone();
                }
                anon
            });
            anon.children.push(child);
        } else if current_anon.is_some() && (!matches!(child.style.box_.float, Float::None)
            || matches!(child.style.box_.position, Position::Absolute | Position::Fixed))
        {
            // Floats and out-of-flow boxes participate in the current inline
            // formatting context: they do not end the line around them
            // (Chrome keeps `a <abs> b` on one line). Selector matching sees
            // through anonymous blocks (`SelectorTreeView::NormalizedFormatting`).
            current_anon.as_mut().unwrap().children.push(child);
        } else if is_in_flow_inline(&child) {
            // Preserved white space (a pre-wrap newline) makes a line of its
            // own; collapsible white space opens no anonymous block.
            if current_anon.is_none() && !opens_anonymous_block(&child) {
                // Inter-block whitespace text node, leave as is
                new_children.push(child);
            } else {
                let anon = current_anon.get_or_insert_with(|| {
                    let mut anon = make_inline_run();
                    if !first_line_taken && node.style.first_letter_style.is_some() {
                        std::sync::Arc::make_mut(&mut anon.style).first_letter_style = node.style.first_letter_style.clone();
                    }
                    // css-text-3 §7.1: the first line of an anonymous block
                    // after an in-flow block is not a first formatted line
                    // for the inherited `text-indent` (WPT css-text
                    // `text-indent/text-indent-length-002`).
                    if first_line_taken {
                        std::sync::Arc::make_mut(&mut anon.style).text.text_indent_flags |=
                            crate::css::property_defs::TEXT_INDENT_CONTINUATION;
                    }
                    anon
                });
                anon.children.push(child);
            }
        } else {
            // Out-of-flow boxes remain real children of the block container.
            // Anonymous block boxes are layout fragments, not DOM parents; if
            // an absolutely positioned button is wrapped here, selectors like
            // `.form > .button` stop matching and resource scheduling sees the
            // wrong ancestor chain.
            if let Some(anon) = current_anon.take()
                && has_renderable_content(&anon)
            {
                new_children.push(anon);
            }
            new_children.push(child);
        }
    }
    if let Some(anon) = current_anon {
        if has_renderable_content(&anon) {
            new_children.push(anon);
        }
    }
    *node.effective_children_mut() = new_children;
}

#[cfg(test)]
mod block_work_tests {
    use super::*;

    fn contents_rects(html: &str) -> (crate::types::Rect, crate::types::Rect) {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 800.0, 600.0);
        frame.update_frame();
        let host = frame.doc.get_element_by_id("host").unwrap();
        let block = frame.doc.get_element_by_id("d").unwrap();
        (frame.doc.get_bounding_client_rect(host).unwrap(), frame.doc.get_bounding_client_rect(block).unwrap())
    }

    /// CSS Display 3 §2.5 + CSS 2.1 §9.2.1.1: the inline run before a block
    /// inside a `display: contents` element gets its own anonymous block (a
    /// slot showing fallback text and a block, WPT shadow-dom
    /// `slot-fallback-content-003`). It overlapped the block.
    #[test]
    fn contents_text_before_a_block_gets_an_anonymous_block() {
        let (host, block) = contents_rects("<style>body{margin:0;font:16px/20px sans-serif}</style>\
            <div id=host><span style='display:contents'>SLOT1<div id=d>A</div></span></div>");
        assert_eq!((block.y, host.h), (20.0, 40.0), "host {host:?} block {block:?}");
        // Text beside a contents element that holds only a block.
        let (host, block) = contents_rects("<style>body{margin:0;font:16px/20px sans-serif}</style>\
            <div id=host>text<span style='display:contents'><div id=d>A</div></span></div>");
        assert_eq!((block.y, host.h), (20.0, 40.0), "host {host:?} block {block:?}");
        // Nested contents chains classify through every level.
        let (host, block) = contents_rects("<style>body{margin:0;font:16px/20px sans-serif}</style>\
            <div id=host>x<b style='display:contents'><i style='display:contents'>y<div id=d>A</div></i></b></div>");
        assert_eq!((block.y, host.h), (40.0, 60.0), "host {host:?} block {block:?}");
    }

    /// KNOWN DIFFERENCE from Chrome (pinned): anonymous blocks are tree nodes
    /// and cannot span two DOM parents, so an inline run straddling the
    /// contents boundary breaks there: `a` and `b` take two lines where
    /// Chrome keeps `a b` on one (`contents_block_flow_flags`).
    #[test]
    fn contents_straddling_inline_run_breaks_at_the_boundary() {
        let (host, block) = contents_rects("<style>body{margin:0;font:16px/20px sans-serif}</style>\
            <div id=host>a <span style='display:contents'>b <div id=d>D</div></span></div>");
        assert_eq!((block.y, host.h), (40.0, 60.0), "host {host:?} block {block:?}");
    }

    #[test]
    fn negative_horizontal_margins_do_not_invent_scrollable_width() {
        let mut doc = crate::parse_html("<style>body{margin:0}#host{width:800px;margin:auto}#bleed{width:1000px;margin-left:-500px;margin-right:-500px;position:relative;left:50%;height:50px}</style><div id=host><div id=bleed></div></div>");
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 600.0;
        engine.layout(&mut doc, 1000.0);
        let bleed = doc.find_webcore(doc.get_element_by_id("bleed").unwrap()).unwrap();
        assert_eq!(bleed.layout.margin_rect.w, 0.0);
        assert!((bleed.layout.border_rect.x - 0.0).abs() < 0.01);
        assert!((crate::types::Document::scroll_width(&doc.root) - 1000.0).abs() < 0.01);
    }

    #[test]
    fn empty_negative_margin_row_does_not_pan_the_viewport() {
        for content in ["", "<div style='width:1200px;height:20px'></div>"] {
            let mut doc = crate::parse_html(&format!("<style>body{{margin:0}}#row{{margin:0 -15px}}</style><div id=row>{content}</div>"));
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 600.0;
            engine.layout(&mut doc, 1000.0);
            let expected = if content.is_empty() { 1000.0 } else { 1185.0 };
            assert!((crate::types::Document::scroll_width(&doc.root) - expected).abs() < 0.01);
            assert_eq!(doc.scroll_viewport_by_user(80.0, 0.0, 1000.0, 600.0), !content.is_empty());
            assert_eq!(doc.scroll_x, if content.is_empty() { 0.0 } else { 80.0 });
        }
    }

    #[test]
    fn inline_content_minimum_can_grow_a_preferred_aspect_ratio() {
        for (extra, height) in [("", 200.0), ("overflow:clip", 200.0),
            ("min-height:0", 100.0), ("overflow:hidden", 100.0),
            ("max-height:150px", 150.0)] {
            let mut doc = crate::parse_html(&format!("<style>body{{margin:0}}#figure{{width:100px;aspect-ratio:1;{extra}}}img{{width:100px;height:100px;vertical-align:top}}</style><figure id=figure><img><noscript><img></noscript></figure>"));
            let mut engine = LayoutEngine::new();
            engine.layout(&mut doc, 400.0);
            let figure = doc.find_webcore(doc.get_element_by_id("figure").unwrap()).unwrap();
            assert!((figure.layout.content_rect.h - height).abs() < 0.01,
                "{extra}: {} != {height}, min={:?}, lines={:?}", figure.layout.content_rect.h,
                figure.style.box_.min_height, figure.layout.line_cache);
        }
    }

    fn mixed_guard_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool, usize, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                BLOCK_REPEAT_MIXED_GUARD.with(|flag| flag.set(self.0));
                BLOCK_MIXED_GUARD_VISITS.with(|visits| visits.set(self.1));
                BLOCK_MIXED_WHITESPACE_INSPECTIONS.with(|count| count.set(self.2));
            }
        }
        let _restore = Restore(BLOCK_REPEAT_MIXED_GUARD.with(|flag| flag.replace(legacy)),
            BLOCK_MIXED_GUARD_VISITS.with(|visits| visits.replace(0)),
            BLOCK_MIXED_WHITESPACE_INSPECTIONS.with(|count| count.replace(0)));
        let result = run();
        (result, BLOCK_MIXED_GUARD_VISITS.with(|visits| visits.get()))
    }

    fn mixed_guard_tree(node: &WebCore, out: &mut Vec<(String, String, std::sync::Arc<ComputedStyle>)>) {
        out.push((node.tag.clone(), node.text.to_string(), node.style.clone()));
        for child in &node.children { mixed_guard_tree(child, out); }
    }

    #[test]
    fn block_mixed_guard_fusion_matches_old_guard_and_unwrapped_tree() {
        let child = |display, position, float| {
            let mut child = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut child.style);
            style.box_.display = display;
            style.box_.position = position;
            style.box_.float = float;
            child
        };
        let mut variants = vec![
            child(Display::Block, Position::Static, Float::None),
            child(Display::Inline, Position::Static, Float::None),
            child(Display::Contents, Position::Static, Float::None),
            child(Display::None, Position::Static, Float::None),
            child(Display::Block, Position::Absolute, Float::None),
            child(Display::Inline, Position::Fixed, Float::None),
            child(Display::Block, Position::Static, Float::Left),
            child(Display::Block, Position::Static, Float::Right),
        ];
        for text in [" \t\n", "words", "\u{a0}"] {
            let doc = crate::parse_html(&format!("<section id=target>{text}</section>"));
            let mut text = crate::dom::query_selector(&doc.root, "#target").unwrap().children[0].clone();
            std::sync::Arc::make_mut(&mut text.style).box_.display = Display::Inline;
            variants.push(text);
        }
        let mut anon = child(Display::Block, Position::Static, Float::None);
        anon.tag = "anonymous-block".into();
        anon.node_id = 0;
        anon.children.push(variants[1].clone());
        variants.push(anon);
        for first in &variants {
            for second in &variants {
                let mut parent = WebCore::new("section");
                parent.children = vec![first.clone(), second.clone()];
                assert_eq!(fused_mixed_guard(&parent, &[]).is_some(), original_mixed_guard(&parent, &[]));
                let run = |legacy| mixed_guard_reference(legacy, || {
                    let mut node = parent.clone();
                    wrap_mixed_children_in_anonymous_blocks(&mut node);
                    let mut tree = Vec::new();
                    mixed_guard_tree(&node, &mut tree);
                    tree
                }).0;
                assert_eq!(run(false), run(true));
            }
        }
        // An old wrapper after already-proven mixed flow must still be unwrapped.
        let mut parent = WebCore::new("section");
        parent.children = vec![variants[0].clone(), variants[1].clone(), variants.last().unwrap().clone()];
        assert_eq!(fused_mixed_guard(&parent, &[]), Some(false));
        let run = |legacy| mixed_guard_reference(legacy, || {
            let mut node = parent.clone();
            wrap_mixed_children_in_anonymous_blocks(&mut node);
            let mut tree = Vec::new();
            mixed_guard_tree(&node, &mut tree);
            tree
        }).0;
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn block_mixed_guard_fusion_inline_only_never_inspects_long_text_whitespace() {
        for text in [" \t\n".repeat(65536), "words ".repeat(65536)] {
            let doc = crate::parse_html(&format!("<section id=target>{text}<span>tail</span></section>"));
            let mut parent = crate::dom::query_selector(&doc.root, "#target").unwrap().clone();
            for child in &mut parent.children {
                std::sync::Arc::make_mut(&mut child.style).box_.display = Display::Inline;
            }
            let run = |legacy, parent: &WebCore| mixed_guard_reference(legacy, || {
                let mut node = parent.clone();
                wrap_mixed_children_in_anonymous_blocks(&mut node);
                let inspections = BLOCK_MIXED_WHITESPACE_INSPECTIONS.with(|count| count.get());
                let mut tree = Vec::new();
                mixed_guard_tree(&node, &mut tree);
                (tree, inspections)
            }).0;
            let actual = run(false, &parent);
            let expected = run(true, &parent);
            assert_eq!(actual.0, expected.0);
            assert_eq!(actual.1, 0);
            assert_eq!(expected.1, 0);
            // Once a block arrives, preceding inline content must participate.
            let mut block = WebCore::new("div");
            std::sync::Arc::make_mut(&mut block.style).box_.display = Display::Block;
            parent.children.push(block);
            let actual = run(false, &parent);
            let expected = run(true, &parent);
            assert_eq!(actual.0, expected.0);
            assert!(actual.1 > 0);
            assert!(expected.1 > 0);
        }
    }

    #[test]
    fn block_mixed_guard_fusion_strictly_reduces_classification_visits() {
        let mut parent = WebCore::new("section");
        parent.children = (0..128).map(|_| {
            let mut child = WebCore::new("div");
            std::sync::Arc::make_mut(&mut child.style).box_.display = Display::Block;
            child
        }).collect();
        let run = |legacy, parent: &WebCore| mixed_guard_reference(legacy, || {
            let mut node = parent.clone();
            wrap_mixed_children_in_anonymous_blocks(&mut node);
        }).1;
        assert_eq!(run(false, &parent), 128);
        assert_eq!(run(true, &parent), 257);
        std::sync::Arc::make_mut(&mut parent.children[127].style).box_.display = Display::Inline;
        assert!(run(false, &parent) < run(true, &parent));
    }

    #[test]
    fn block_mixed_guard_fusion_preserves_cold_resize_and_mutation_geometry() {
        let source = "<style>body{margin:0}section{width:80%;position:relative;border:2px solid;padding:3px}#float{float:left;width:45px;height:30px}.abs{position:absolute;width:15px;height:12px}</style><section>before words <span id=change>inline words</span><div id=float></div><div id=block style='height:25px'>block words</div><span style='display:contents'>contents words <b>nested</b></span><span class=abs></span><span style='display:none'>hidden</span> after words</section>";
        let run = |legacy| mixed_guard_reference(legacy, || {
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(source), 500.0, 400.0);
            let mut snapshots = Vec::new();
            for (pass, width) in [500.0, 180.0, 640.0, 260.0].into_iter().enumerate() {
                if pass > 0 {
                    let id = frame.doc.get_element_by_id("change").unwrap();
                    frame.doc.set_attribute(id, "style", match pass {
                        1 => "display:block;font-size:20px;margin:7px 0",
                        2 => "display:none",
                        _ => "display:inline;position:relative;left:3px",
                    });
                    let block = frame.doc.get_element_by_id("block").unwrap();
                    frame.doc.set_attribute(block, "style", if pass == 2 {
                        "display:inline;height:25px"
                    } else { "display:block;height:25px" });
                    frame.resize(width, 400.0);
                    frame.mark_layout_dirty();
                }
                frame.update_frame();
                let mut snapshot = Vec::new();
                geometry(&frame.doc.root, &mut snapshot);
                snapshots.push(snapshot);
            }
            snapshots
        });
        assert_eq!(run(false).0, run(true).0);
    }

    fn baseline_search_reference<R>(reference: bool, run: impl FnOnce() -> R) -> (R, [usize; 2]) {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                BLOCK_REPEAT_BASELINE_SEARCH.with(|flag| flag.set(self.0));
                BLOCK_BASELINE_SEARCH_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(
            BLOCK_REPEAT_BASELINE_SEARCH.with(|flag| flag.replace(reference)),
            BLOCK_BASELINE_SEARCH_WORK.with(|work| work.replace([0; 2])),
        );
        let result = run();
        (result, BLOCK_BASELINE_SEARCH_WORK.with(|work| work.get()))
    }

    #[test]
    fn block_baseline_absence_elides_repeated_empty_subtree_searches() {
        let source = format!("<!doctype html><style>body{{margin:0}}div{{padding:1px}}</style>\
            <main><p>Current genuine baseline</p>{}<div id=empty></div>{}</main>",
            "<div>".repeat(48), "</div>".repeat(48));
        let run = |reference| baseline_search_reference(reference, || {
            let mut doc = crate::parse_html(&source);
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 400.0;
            engine.layout(&mut doc, 500.0);
            snapshot(&doc)
        });
        let expected = run(true);
        let actual = run(false);
        assert_eq!(actual.0, expected.0);
        assert!(actual.1[1] >= 48, "completed empty branches must be reused");
        assert!(actual.1[0] * 2 < expected.1[0],
            "baseline node visits must fall by more than half: {:?} vs {:?}", actual.1, expected.1);
        BASELINE_ABSENCE.with(|cache| assert!(cache.borrow().is_none()));
    }

    #[test]
    fn block_baseline_absence_preserves_resize_mutation_and_translated_geometry() {
        for mode in ["horizontal-tb", "vertical-rl"] {
            let source = format!("<!doctype html><style>body{{margin:0}}#host{{width:80%;\
                writing-mode:{mode};padding:3.125px;position:relative;left:0.375px;top:1.625px}}\
                p{{margin:2.375px}}.empty{{padding:1.125px}}</style>\
                <section id=host><p>office ffi mixed \u{05d0}\u{05d1} text that wraps</p>\
                <div class=empty><div class=empty><div id=target></div></div></div>\
                <div style='float:left'>float baseline excluded</div>\
                <div style='position:absolute'>absolute baseline excluded</div>\
                <div style='position:fixed'>fixed baseline excluded</div>\
                <div style='display:none'>hidden baseline excluded</div>\
                <div style='overflow:hidden'><p>overflow baseline excluded</p></div>\
                <div style='contain:layout'><p>contained baseline excluded</p></div></section>");
            let run = |reference| baseline_search_reference(reference, || {
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                let mut snapshots = Vec::new();
                for (pass, width) in [500.0, 180.0, 640.0, 240.0, 500.0].into_iter().enumerate() {
                    if pass > 0 {
                        let id = frame.doc.get_element_by_id("target").unwrap();
                        frame.doc.set_attribute(id, "style", match pass {
                            1 => "display:block;padding:2.125px",
                            2 => "display:block;position:relative;top:0.625px",
                            3 => "overflow:hidden",
                            _ => "display:block;contain:layout",
                        });
                        frame.doc.find_webcore_mut(id).unwrap().text = if pass == 1 || pass == 2 {
                            "new genuine baseline after empty subtree".into()
                        } else { String::new() };
                        frame.resize(width, 400.0);
                        frame.mark_layout_dirty();
                    }
                    frame.update_frame();
                    snapshots.push(snapshot(&frame.doc));
                    BASELINE_ABSENCE.with(|cache| assert!(cache.borrow().is_none()));
                }
                snapshots
            });
            assert_eq!(run(false).0, run(true).0, "writing mode {mode}");
        }
    }

    #[test]
    fn block_baseline_absence_is_bounded_callback_free_and_unwind_scoped() {
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("unrelated-probe", std::sync::Arc::new(|_, _| (80.0, 20.0)),
            std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        let mut node = WebCore::new("div");
        node.node_id = 1;
        let mut style = ComputedStyle::default();
        style.box_.display = Display::Block;
        node.style = std::sync::Arc::new(style);
        {
            let _scope = BaselineAbsenceScope::enter(&engine);
            build_box_rects(&mut node, &ResolvedBox::default(), 0.0, 0.0, 100.0, 10.0, 0.0, 0.0);
            BASELINE_ABSENCE.with(|cache| assert!(cache.borrow().as_ref().unwrap().nodes.is_empty()));
        }
        let engine = LayoutEngine::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _scope = BaselineAbsenceScope::enter(&engine);
            build_box_rects(&mut node, &ResolvedBox::default(), 0.0, 0.0, 100.0, 10.0, 0.0, 0.0);
            BASELINE_ABSENCE.with(|cache| assert_eq!(cache.borrow().as_ref().unwrap().nodes.len(), 1));
            for id in 2..=8193 {
                node.node_id = id;
                build_box_rects(&mut node, &ResolvedBox::default(), 0.0, 0.0, 100.0, 10.0, 0.0, 0.0);
            }
            BASELINE_ABSENCE.with(|cache| assert_eq!(cache.borrow().as_ref().unwrap().nodes.len(), 1));
            // Positive current-line results override any earlier absence entry.
            node.layout.line_cache.push(LayoutLine { y: 16_777_216.0, ascent: 0.75,
                height: 2.0, ..Default::default() });
            shift_rects(&mut node, 0.0, 1.25);
            assert_eq!(find_last_in_flow_baseline(&node).unwrap().to_bits(),
                (node.layout.line_cache[0].y + node.layout.line_cache[0].ascent).to_bits());
            build_box_rects(&mut node, &ResolvedBox::default(), 0.0, 0.0, 100.0, 10.0, 0.0, 0.0);
            BASELINE_ABSENCE.with(|cache| assert!(cache.borrow().as_ref().unwrap().nodes.is_empty()));
            panic!("baseline scope unwind");
        }));
        assert!(result.is_err());
        BASELINE_ABSENCE.with(|cache| assert!(cache.borrow().is_none()));
    }

    fn parent_flow_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { BLOCK_REPEAT_PARENT_FLOW_CLASSIFICATION.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(BLOCK_REPEAT_PARENT_FLOW_CLASSIFICATION.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn block_parent_flow_classification_elides_repeated_cold_parent_scans() {
        let children = "<span><div style='height:3px'></div></span>".repeat(24);
        let doc = crate::parse_html(&format!("<span id=target>{children}</span>"));
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let run = |reference| parent_flow_reference(reference, || {
            let engine = LayoutEngine::new();
            let mut node = target.clone();
            let mut rb = engine.res_box(&node.style, 16.0, 500.0, 16.0);
            rb.content_width = Some(300.0);
            BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.set(0));
            BLOCK_PARENT_FLOW_TOPOLOGY_VISITS.with(|calls| calls.set(0));
            layout_block_pass(&engine, &mut node, &rb,
                &Constraints::new(500.0, 11.0, 17.0, 16.0, 16.0), None, false, false);
            let mut snapshot = Vec::new();
            geometry(&node, &mut snapshot);
            (snapshot, BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.get()),
                BLOCK_PARENT_FLOW_TOPOLOGY_VISITS.with(|calls| calls.get()))
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, 1);
        assert_eq!(expected.1, 24);
        assert_eq!(actual.2, 49);
        assert_eq!(expected.2, 0);
    }

    #[test]
    fn block_parent_flow_true_classification_survives_anonymous_normalization() {
        let doc = crate::parse_html("<span id=target><div></div><span><div></div></span></span>");
        let mut node = crate::dom::query_selector(&doc.root, "#target").unwrap().clone();
        let engine = LayoutEngine::new();
        let mut retained = false;
        BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.set(0));
        assert!(parent_wraps_only_block_flow(&engine, &node, &mut retained));
        assert!(retained);
        wrap_mixed_children_in_anonymous_blocks(&mut node);
        assert!(!node.children.iter().any(|child| child.tag == "anonymous-block"));
        // Pure block wrappers need no inline line box. A previously normalized
        // anonymous block must still preserve the cached true classification.
        let first = node.children.remove(0);
        let mut anonymous = make_anonymous_block(&node);
        anonymous.children.push(first);
        node.children.insert(0, anonymous);
        assert!(super::super::inline_layout::wraps_only_block_flow(&node));
        assert!(parent_wraps_only_block_flow(&engine, &node, &mut retained));
        assert_eq!(BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.get()), 1);
    }

    #[test]
    fn block_parent_flow_classification_preserves_resize_mutation_and_geometry() {
        for mode in ["horizontal-tb", "vertical-rl"] {
            for direction in ["ltr", "rtl"] {
                let source = format!("<style>body{{margin:0}}#host{{width:80%;writing-mode:{mode};\
                    direction:{direction};padding:7px}}.leaf{{height:23px;width:60%;margin:3px}}\
                    </style><section id=host><span id=target><span id=wrapper><div class=leaf></div></span>\
                    <span><div class=leaf></div></span><span><div class=leaf></div></span>\
                    <span style='display:none'>hidden text</span></span></section>");
                let run = |reference| parent_flow_reference(reference, || {
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("wrapper").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "float:left;width:40%;font-size:23px",
                                2 => "display:block;width:50%;padding:5%",
                                _ => "display:inline;position:relative;left:3px",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        snapshots.push(snapshot(&frame.doc));
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "{mode}/{direction}");
            }
        }
    }

    #[test]
    fn block_parent_flow_classification_keeps_false_and_callback_results_unretained() {
        let doc = crate::parse_html("<span id=target><div></div>inline text</span>");
        let node = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let mut engine = LayoutEngine::new();
        let mut retained = false;
        BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.set(0));
        for _ in 0..3 { assert!(!parent_wraps_only_block_flow(&engine, node, &mut retained)); }
        assert!(!retained);
        assert_eq!(BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.get()), 3);

        engine.component_registry.register("unrelated-probe", std::sync::Arc::new(|_, _| (80.0, 20.0)),
            std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        let doc = crate::parse_html("<span id=target><span><div></div></span></span>");
        let node = crate::dom::query_selector(&doc.root, "#target").unwrap();
        BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.set(0));
        for _ in 0..3 { assert!(parent_wraps_only_block_flow(&engine, node, &mut retained)); }
        assert!(!retained);
        assert_eq!(BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.get()), 3);

        let doc = crate::parse_html("<span id=target><template shadowrootmode=open>\
            <div></div></template></span>");
        let node = crate::dom::query_selector(&doc.root, "#target").unwrap();
        assert!(node.shadow_root.is_some());
        let engine = LayoutEngine::new();
        let mut retained = false;
        for _ in 0..2 {
            assert_eq!(parent_wraps_only_block_flow(&engine, node, &mut retained),
                super::super::inline_layout::wraps_only_block_flow(node));
            assert!(!retained);
        }
    }

    fn spanner_measurement_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { BLOCK_MULTICOL_MEASURE_SPANNERS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(BLOCK_MULTICOL_MEASURE_SPANNERS.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn block_multicol_spanners_elide_discarded_cold_subtree_layouts() {
        let source = "<style>body{margin:0}#columns{columns:3;column-gap:12px;width:480px}\
            .span{column-span:all;padding:3%;border:2px solid}p{margin:4px 0}\
            </style><section id=columns><p>first column item</p><div class=span>\
            <p>Spanning text wraps differently in the narrow provisional column than in the full container.</p>\
            <div style='width:50%;height:20px'></div></div><p>next column item</p>\
            <div class=span style='height:90px'><div style='float:left;width:25%;height:25px'></div>\
            <p>Wrapping text beside a float belongs to the full width spanner.</p>\
            <div style='width:60%;height:50%;clear:both'></div></div><p>last column item</p></section>";
        let run = |reference| spanner_measurement_reference(reference, || {
            let mut doc = crate::parse_html(source);
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 600.0;
            BLOCK_MULTICOL_SPANNER_MEASUREMENTS.with(|calls| calls.set(0));
            engine.layout(&mut doc, 800.0);
            (snapshot(&doc), BLOCK_MULTICOL_SPANNER_MEASUREMENTS.with(|calls| calls.get()),
                engine.layout_call_count())
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, 0);
        assert_eq!(expected.1, 2);
        assert!(actual.2 < expected.2, "cold layout calls: {} vs {}", actual.2, expected.2);
    }

    #[test]
    fn block_multicol_spanner_elision_preserves_resize_span_mutation_and_float_geometry() {
        for fill in ["balance", "auto"] {
            for direction in ["ltr", "rtl"] {
                let source = format!("<style>body{{margin:0}}#columns{{columns:3;column-gap:13px;\
                    column-fill:{fill};direction:{direction};height:260px}}\
                    .span{{column-span:all;padding:3%;border:2px solid}}p{{margin:7px 0}}\
                    </style><section id=columns><p>before spanning content</p>\
                    <div id=span class=span><div style='float:right;width:30%;height:35px'></div>\
                    <p>Several words wrap beside the float and across different available column widths.</p>\
                    <div style='width:70%;height:25px;clear:both'></div></div>\
                    <p style='break-before:column'>after spanning content</p>\
                    <div class=span style='height:70px'><div style='width:40%;height:50%'></div></div>\
                    <p style='break-after:column'>last content</p></section>");
                let run = |reference| spanner_measurement_reference(reference, || {
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 190.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("span").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "column-span:none;font-size:23px;padding:5%",
                                2 => "column-span:all;font-size:19px;width:80%;padding:2%",
                                _ => "column-span:all;height:120px;padding:7px",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        snapshots.push(snapshot(&frame.doc));
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "{fill}/{direction}");
            }
        }
    }

    #[test]
    fn block_multicol_spanners_preserve_callback_sequence_and_dependent_fallbacks() {
        for style in ["position:relative", "writing-mode:vertical-rl", "overflow:auto",
            "container-type:inline-size", "anchor-name:--spanner", "display:grid"]
        {
            let source = format!("<style>#columns{{columns:2;width:300px}}\
                #span{{column-span:all;{style}}}</style><section id=columns>\
                <p>before</p><div id=span>spanning text</div><p>after</p></section>");
            let doc = crate::parse_html(&source);
            let spanner = crate::dom::query_selector(&doc.root, "#span").unwrap();
            assert!(!spanner_has_independent_layout_inputs(spanner, 0), "{style}");
            assert_eq!(spanner_measurement_reference(false, || layout_snapshots(&source)),
                spanner_measurement_reference(true, || layout_snapshots(&source)), "{style}");
        }
        let source = "<style>#columns{columns:2;width:300px}#span{column-span:all}\
            x-spanner-probe{display:block}</style><section id=columns><p>before</p>\
            <div id=span><x-spanner-probe></x-spanner-probe></div><p>after</p></section>";
        let run = |reference| spanner_measurement_reference(reference, || {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let measure_calls = calls.clone();
            let mut engine = LayoutEngine::new();
            engine.component_registry.register("x-spanner-probe", std::sync::Arc::new(move |_, _| {
                measure_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (80.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let mut doc = crate::parse_html(source);
            BLOCK_MULTICOL_SPANNER_MEASUREMENTS.with(|count| count.set(0));
            engine.layout(&mut doc, 500.0);
            (snapshot(&doc), calls.load(std::sync::atomic::Ordering::Relaxed),
                BLOCK_MULTICOL_SPANNER_MEASUREMENTS.with(|count| count.get()))
        });
        let actual = run(false);
        assert!(actual.1 > 0);
        assert_eq!(actual.2, 1);
        assert_eq!(actual, run(true));
    }

    fn float_two_pass_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { BLOCK_FLOAT_TWO_PASS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(BLOCK_FLOAT_TWO_PASS.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn block_simple_float_avoids_provisional_subtree_layout_with_cold_geometry_parity() {
        for side in ["left", "right"] {
            for direction in ["ltr", "rtl"] {
                let html = format!("<style>body{{margin:0}}#parent{{width:480px;direction:{direction}}}\
                    #float{{float:{side};padding:3%;border:2px solid black;margin:3px -4px 8px 7px}}\
                    </style><section id=parent><div id=float><div>short text</div>\
                    <p>second short line</p><div>third line</div></div><div style='height:10px;clear:both'></div></section>");
                let run = |legacy| float_two_pass_reference(legacy, || {
                    let mut doc = crate::parse_html(&html);
                    let mut engine = LayoutEngine::new();
                    engine.viewport_h = 400.0;
                    engine.layout(&mut doc, 500.0);
                    (snapshot(&doc), engine.layout_call_count())
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0, expected.0, "{side}/{direction}");
                assert!(actual.1 < expected.1, "cold subtree layout calls: {} vs {}", actual.1, expected.1);
            }
        }
    }

    /// Relative descendants (row 55): their offsets shift them after layout
    /// and never feed min/max-content, so the float takes the one-pass path
    /// with two-pass parity: percentage insets, a relative span in text, a
    /// relative block holding an absolute box. Sticky stays two-pass.
    #[test]
    fn block_float_with_relative_descendants_is_prepared_with_two_pass_parity() {
        for (content, prepared) in [
            ("<div style='position:relative;left:10%;top:5px'>shifted words here</div>", true),
            ("text <span style='position:relative;left:7px;top:-3px'>relative span</span> more", true),
            ("<div style='position:relative'>a b<div style='position:absolute;left:25%'>abs</div></div>", true),
            ("<div style='position:relative;right:15%;bottom:10%'><p>para</p><div>block</div></div>", true),
            ("<div style='position:sticky;top:0'>sticky</div>", false),
        ] {
            let html = format!("<style>body{{margin:0}}#float{{float:left}}</style>\
                <div id=float>{content}</div><p>after the float</p>");
            let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
            let node = crate::dom::query_selector(&doc.root, "#float").unwrap();
            let engine = LayoutEngine::new();
            assert_eq!(prepare_float_constraints(&engine, node,
                &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0)).is_some(), prepared, "{content}");
            // `layout_snapshots` also records text nodes' `layout.baseline`,
            // which is only ever shifted (a count of relative shifts, larger
            // after two passes); `geometry` leaves it out for text.
            let laid_out = |two_pass| float_two_pass_reference(two_pass, || {
                let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
                let mut out = Vec::new();
                crate::tests::test_deep_layout_perf::geometry(&doc.root, &mut out);
                out
            });
            assert_eq!(laid_out(false), laid_out(true), "{content}");
        }
    }

    #[test]
    fn block_simple_float_sizing_preserves_resize_mutation_and_shape_placement() {
        let html = "<style>body{margin:0}#parent{width:80%;padding:7px;margin:11px}\
            #float{float:left;min-width:2em;max-width:70%;padding:3%;border:2px solid black;\
            shape-outside:circle(50%);shape-margin:3px}#text{font-size:16px}\
            </style><section id=parent><div id=float><div id=text>short words</div></div>\
            <div>following text beside the float with wrapping words</div><div style='clear:both'>end</div></section>";
        let run = |legacy| float_two_pass_reference(legacy, || {
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 500.0, 400.0);
            let mut snapshots = Vec::new();
            for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                if pass > 0 {
                    let id = frame.doc.get_element_by_id("text").unwrap();
                    frame.doc.set_attribute(id, "style", if pass == 1 {
                        "font-size:20px;width:50%"
                    } else { "font-size:12px;width:auto" });
                    frame.resize(width, 400.0);
                    frame.mark_layout_dirty();
                }
                frame.update_frame();
                assert!(!frame.engine.intrinsic_measurement_memo.is_active());
                snapshots.push(snapshot(&frame.doc));
            }
            snapshots
        });
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn block_float_preparation_keeps_layout_dependent_inputs_on_two_pass_path() {
        for content in [
            "<div style='width:50%'>percentage</div>",
            "<div style='height:50%'>percentage height</div>",
            "<div style='display:grid'><div>grid</div></div>",
            "<div style='display:flex'><div>flex</div></div>",
            "<div style='display:contents'><span>contents</span></div>",
            "<div style='writing-mode:vertical-rl'>vertical</div>",
            "<img width=80 height=20>",
            "<span>inline</span><div>mixed flow</div>",
        ] {
            let html = format!("<style>#float{{float:left}}</style><div id=float>{content}</div>");
            let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
            let node = crate::dom::query_selector(&doc.root, "#float").unwrap();
            let engine = LayoutEngine::new();
            assert!(prepare_float_constraints(&engine, node,
                &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0)).is_none(), "{content}");
            assert_eq!(float_two_pass_reference(false, || layout_snapshots(&html)),
                float_two_pass_reference(true, || layout_snapshots(&html)));
        }
        // An absolutely positioned descendant is out of flow and skipped by
        // intrinsic sizing: the one-pass path takes it, with two-pass parity.
        let html = "<style>#float{float:left}</style><div id=float>text<div style='position:absolute'>positioned</div></div>";
        let doc = crate::tests::harness::parse_and_layout(html, 500.0);
        let node = crate::dom::query_selector(&doc.root, "#float").unwrap();
        assert!(prepare_float_constraints(&LayoutEngine::new(), node,
            &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0)).is_some());
        // Box geometry only: the full snapshot also holds cache keys (the
        // positioned box's `last_containing_width` records the provisional
        // pass) and text-node baselines, which only count `shift_rects` calls.
        fn rects(node: &WebCore, out: &mut Vec<String>) {
            let l = &node.layout;
            out.push(format!("{} {:?} {:?} {:?} {:?} {:?}", node.tag, l.margin_rect, l.border_rect,
                l.content_rect, l.box_fragments, l.line_cache.iter().map(|line| (line.x, line.y, line.width))
                    .collect::<Vec<_>>()));
            for child in &node.children { rects(child, out); }
        }
        let geometry = |legacy| float_two_pass_reference(legacy, || {
            let doc = crate::tests::harness::parse_and_layout(html, 500.0);
            let mut out = Vec::new();
            rects(&doc.root, &mut out);
            out
        });
        assert_eq!(geometry(false), geometry(true));
        let doc = crate::tests::harness::parse_and_layout(
            "<style>#float{float:left}</style><div id=float>plain text</div>", 500.0);
        let node = crate::dom::query_selector(&doc.root, "#float").unwrap();
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("unrelated-component", std::sync::Arc::new(|_, _| (1.0, 1.0)),
            std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        assert!(prepare_float_constraints(&engine, node,
            &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0)).is_none());
    }

    fn static_storage_reference<R>(full: bool, run: impl FnOnce() -> R) -> (R, BlockWork) {
        struct Restore(bool, BlockWork);
        impl Drop for Restore {
            fn drop(&mut self) {
                BLOCK_FULL_STATIC_STORAGE.with(|flag| flag.set(self.0));
                BLOCK_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(
            BLOCK_FULL_STATIC_STORAGE.with(|flag| flag.replace(full)),
            BLOCK_WORK.with(|work| work.replace(BlockWork::default())),
        );
        let result = run();
        (result, BLOCK_WORK.with(|work| work.get()))
    }

    #[test]
    fn block_sparse_static_storage_initializes_only_positioned_child_slots() {
        let flow = "<div style='height:1px'></div>".repeat(128);
        let html = format!("<style>#target{{position:relative;width:240px}}\
            .abs{{position:absolute;width:20px;height:10px}}</style><section id=target>\
            <div class=abs></div><div class=abs style='display:none'></div>{flow}\
            <div class=abs></div></section>");
        let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let run = |full| static_storage_reference(full, || {
            let mut node = target.clone();
            let engine = LayoutEngine::new();
            let rb = engine.res_box(&node.style, 16.0, 500.0, 16.0);
            layout_block_pass(&engine, &mut node, &rb,
                &Constraints::new(500.0, 11.0, 17.0, 16.0, 16.0), None, false, false);
            let mut result = Vec::new();
            geometry(&node, &mut result);
            result
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1.static_slots, 3);
        assert_eq!(expected.1.static_slots, 131);
        assert_eq!(actual.1.static_captures, 2);
        assert_eq!(actual.1.static_reads, 3);
        assert_eq!(actual.1.static_captures, expected.1.static_captures);
        assert_eq!(actual.1.static_reads, expected.1.static_reads);
    }

    #[test]
    fn block_sparse_static_storage_preserves_float_vertical_resize_and_position_mutation() {
        for mode in ["horizontal-tb", "vertical-rl"] {
            for direction in ["ltr", "rtl"] {
                let html = format!("<style>body{{margin:0}}#target{{position:relative;width:240px;\
                    height:180px;writing-mode:{mode};direction:{direction};padding:7px;margin:11px}}\
                    .abs{{position:absolute;width:20px;height:10px}}\
                    #float{{float:left;width:60px;height:40px;margin:3px -4px 8px 7px}}\
                    </style><section id=target><div id=hidden class=abs style='display:none'></div>\
                    <div id=float></div><div style='height:23px'></div><div style='display:contents'>\
                    <div class=abs></div><div style='height:17px;clear:both'></div></div>\
                    <div class=abs></div><div style='height:13px'></div></section>");
                let run = |full| static_storage_reference(full, || {
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 500.0, 400.0);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("hidden").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "display:block;position:static;height:12px",
                                2 => "display:block;position:fixed;width:30px;height:20px",
                                _ => "display:block;position:absolute;width:25px;height:15px",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        snapshots.push(snapshot(&frame.doc));
                    }
                    snapshots
                });
                assert_eq!(run(false).0, run(true).0, "{mode}/{direction}");
            }
        }
    }

    fn float_query_scope_reference<R>(old: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                BLOCK_FLOAT_QUERY_SCOPE_REFERENCE.with(|flag| flag.set(self.0));
                BLOCK_FLOAT_QUERY_SCOPE_STARTS.with(|count| count.set(self.1));
            }
        }
        let _restore = Restore(BLOCK_FLOAT_QUERY_SCOPE_REFERENCE.with(|flag| flag.replace(old)),
            BLOCK_FLOAT_QUERY_SCOPE_STARTS.with(|count| count.replace(0)));
        let result = run();
        (result, BLOCK_FLOAT_QUERY_SCOPE_STARTS.with(|count| count.get()))
    }

    #[test]
    fn block_float_query_scope_reuses_admission_and_descendant_queries_before_mutation() {
        let html = format!("<style>#float{{float:left;width:auto;min-width:min-content;max-width:max-content;font:16px/20px monospace}}</style><div id=float>{}</div>",
            "<div><span>Longword label with spaces</span></div>".repeat(24));
        let doc = crate::tests::harness::parse_and_layout(&html, 640.0);
        let source = crate::dom::query_selector(&doc.root, "#float").unwrap();
        for (width, font, root_font) in [(640.0, 16.0, 16.0), (500.0, 19.0, 18.0)] {
            let run = |old| float_query_scope_reference(old, || {
                let mut node = source.clone();
                let engine = LayoutEngine::new();
                let constraints = Constraints::new(width, 17.0, 23.0, font, root_font);
                engine.layout_box(&mut node, &constraints);
                assert!(!engine.intrinsic_measurement_memo.is_active());
                let mut before = Vec::new();
                geometry(&node, &mut before);
                engine.intrinsic_measurement_memo.reset_admission_node_visits();
                super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
                super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                let shrink = float_shrink_constraints_after_layout(&engine, &node, &constraints)
                    .expect("fixture must exercise the immutable clamp after its paired query");
                let visits = engine.intrinsic_measurement_memo.admission_node_visits();
                let evaluations = [super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
                    super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get())];
                let mut after = Vec::new();
                geometry(&node, &mut after);
                assert_eq!(before, after, "numeric scope must not mutate geometry");
                assert!(!engine.intrinsic_measurement_memo.is_active());
                engine.layout_box(&mut node, &shrink);
                assert!(!engine.intrinsic_measurement_memo.is_active());
                let mut placed = Vec::new();
                geometry(&node, &mut placed);
                ([shrink.available_width.to_bits(), shrink.x.to_bits(), shrink.y.to_bits(),
                    shrink.parent_font_px.to_bits(), shrink.root_font_px.to_bits(),
                    shrink.forced_width.unwrap().to_bits()], visits, evaluations, placed)
            });
            let (actual, scopes) = run(false);
            let (expected, old_scopes) = run(true);
            assert_eq!(actual.0, expected.0);
            assert_eq!(actual.3, expected.3);
            assert_eq!(scopes, 1);
            assert_eq!(old_scopes, 0);
            assert!(actual.1 > 0);
            assert_eq!(expected.1, 2 * actual.1, "two admission walks become one");
            assert!(actual.2[0] + actual.2[1] < expected.2[0] + expected.2[1],
                "identical descendant keys must reuse evaluations: {:?} vs {:?}", actual.2, expected.2);
        }
    }

    #[test]
    fn block_float_query_scope_resize_text_font_exclusions_geometry_and_pixels_match_old() {
        for extra in ["min-width:min-content;max-width:max-content", "min-width:max-content",
            "max-width:max-content", "min-width:0;max-width:none"] {
            for scale in [1.0, 2.0] {
                let run = |old| float_query_scope_reference(old, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.font_system.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale;
                    engine.viewport_h = 220.0;
                    let html = format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}#float{{float:left;width:auto;{extra};padding:2%;border:1px solid;margin:3px 5px}}p{{margin:0}}</style><div id=float><div><span id=text>Float words with wrapping</span></div><div><span>More words</span></div></div><p>Following text flows beside the float and then beneath it.</p><p style='clear:both'>Cleared content</p>");
                    let mut doc = crate::parse_html(&html);
                    let mut results = Vec::new();
                    for (pass, width) in [480.0, 180.0, 360.0].into_iter().enumerate() {
                        if pass > 0 {
                            let text = doc.get_element_by_id("text").unwrap();
                            doc.set_text_content(text, if pass == 1 { "Changed longer unbreakableword" } else { "Short text" });
                            doc.set_attribute(text, "style", if pass == 1 { "font-size:21px" } else { "font-size:13px" });
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout(&mut doc, width);
                        assert!(!engine.intrinsic_measurement_memo.is_active());
                        let state = snapshot(&doc);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (220.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        results.push((state, pixels.data().to_vec()));
                    }
                    results
                });
                let (actual, scopes) = run(false);
                let (expected, old_scopes) = run(true);
                assert_eq!(old_scopes, 0);
                if extra == "min-width:0;max-width:none" {
                    assert_eq!(scopes, 0, "ordinary float sizing must not add a scope");
                } else { assert!(scopes > 0, "fixture must reach the guarded fallback"); }
                for (pass, ((state, pixels), (old_state, old_pixels))) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(state, old_state, "{extra} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "{extra} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn block_float_query_scope_preserves_both_component_registries_and_leaf_fallbacks() {
        struct Probe(std::sync::Arc<std::sync::Mutex<Vec<u32>>>);
        impl Component for Probe {
            fn measure(&self, _: &WebCore, width: f32) -> (f32, f32) {
                self.0.lock().unwrap().push(width.to_bits()); (31.0, 17.0)
            }
            fn paint(&self, _: &WebCore, _: &mut tiny_skia::Pixmap,
                _: f32, _: f32, _: f32, _: f32, _: f32) {}
        }
        // Fixture layout uses an empty registry; exclude its eligible scope
        // from the registered-engine exclusion counters below.
        let doc = crate::tests::harness::parse_and_layout("<style>#float{float:left;width:auto;min-width:min-content;max-width:max-content}neutral-probe{display:block}</style><div id=float><neutral-probe></neutral-probe></div>", 640.0);
        for trait_component in [false, true] {
            let run = |old| float_query_scope_reference(old, || {
                let mut node = crate::dom::query_selector(&doc.root, "#float").unwrap().clone();
                let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let mut engine = LayoutEngine::new();
                if trait_component {
                    engine.component_registry.register_component("neutral-probe", Probe(calls.clone()));
                } else {
                    let capture = calls.clone();
                    engine.component_registry.register("neutral-probe", std::sync::Arc::new(move |_, width| {
                        capture.lock().unwrap().push(width.to_bits()); (31.0, 17.0)
                    }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                }
                crate::css::cascade::mark_layout_subtree_dirty(&mut node);
                let constraints = Constraints::new(640.0, 17.0, 23.0, 16.0, 16.0);
                engine.layout_box(&mut node, &constraints);
                let shrink = float_shrink_constraints_after_layout(&engine, &node, &constraints);
                assert!(!engine.intrinsic_measurement_memo.is_active());
                if let Some(shrink) = shrink { engine.layout_box(&mut node, &shrink); }
                let mut state = Vec::new();
                geometry(&node, &mut state);
                let calls = calls.lock().unwrap().clone();
                (state, calls)
            });
            let (actual, scopes) = run(false);
            let (expected, _) = run(true);
            assert_eq!(scopes, 0);
            assert!(!actual.1.is_empty());
            assert_eq!(actual, expected, "trait_component={trait_component}");
        }
        let mut leaf = WebCore::new("div");
        std::sync::Arc::make_mut(&mut leaf.style).box_.min_width = CssLength::MinContent;
        std::sync::Arc::make_mut(&mut leaf.style).box_.max_width = CssLength::MaxContent;
        let engine = LayoutEngine::new();
        let constraints = Constraints::new(640.0, 0.0, 0.0, 16.0, 16.0);
        engine.layout_box(&mut leaf, &constraints);
        let (_, scopes) = float_query_scope_reference(false, ||
            float_shrink_constraints_after_layout(&engine, &leaf, &constraints));
        assert_eq!(scopes, 0);
        assert!(!engine.intrinsic_measurement_memo.is_active());
        let doc = crate::tests::harness::parse_and_layout("<style>#float{float:left;min-width:min-content;max-width:max-content}</style><div id=float><span>Nested words</span></div>", 640.0);
        let node = crate::dom::query_selector(&doc.root, "#float").unwrap();
        let outer = engine.intrinsic_measurement_memo.begin(&engine, node);
        let (_, scopes) = float_query_scope_reference(false, ||
            float_shrink_constraints_after_layout(&engine, node, &constraints));
        assert_eq!(scopes, 0, "an existing immutable scope needs no extra outer scope");
        assert!(engine.intrinsic_measurement_memo.is_active());
        drop(outer);
        assert!(!engine.intrinsic_measurement_memo.is_active());
    }

    fn width_query_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { BLOCK_REPEAT_WIDTH_MEASUREMENTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(BLOCK_REPEAT_WIDTH_MEASUREMENTS.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn block_single_intrinsic_inline_width_skips_discarded_maximum_walk() {
        for keyword in ["min-content", "max-content"] {
            for mode in ["horizontal-tb", "vertical-rl"] {
                let html = format!("<style>#target{{display:inline-block;width:{keyword};writing-mode:{mode};\
                    padding:3%;border:2px solid black;box-sizing:border-box}}</style>\
                    <section id=target><div><img width=80 height=20><img width=40 height=20></div></section>");
                let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
                let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
                for available in [180.0, 500.0] {
                    let run = |legacy| width_query_reference(legacy, || {
                        let mut node = target.clone();
                        let engine = LayoutEngine::new();
                        let rb = engine.res_box(&node.style, 16.0, available, 16.0);
                        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        layout_block_pass(&engine, &mut node, &rb,
                            &Constraints::new(available, 0.0, 0.0, 16.0, 16.0), None, false, false);
                        let evaluations = super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get());
                        assert!(!engine.intrinsic_measurement_memo.is_active());
                        let mut result = Vec::new();
                        geometry(&node, &mut result);
                        (result, evaluations)
                    });
                    let actual = run(false);
                    let expected = run(true);
                    assert_eq!(actual.0, expected.0, "{keyword}/{mode}/{available}");
                    assert!(actual.1 < expected.1, "discarded maximum walk: {} vs {}", actual.1, expected.1);
                }
            }
        }
    }

    #[test]
    fn block_first_width_and_limits_share_measurements_before_child_mutation() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>#target{width:max-content;min-width:max-content;max-width:max-content}</style>\
             <section id=target><div><img width=80 height=20></div></section>", 500.0);
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let run = |legacy| width_query_reference(legacy, || {
            let mut node = target.clone();
            let engine = LayoutEngine::new();
            let rb = engine.res_box(&node.style, 16.0, 500.0, 16.0);
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
            layout_block_pass(&engine, &mut node, &rb,
                &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0), None, false, false);
            let evaluations = super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get());
            assert!(!engine.intrinsic_measurement_memo.is_active());
            let mut result = Vec::new();
            geometry(&node, &mut result);
            (result, evaluations)
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert!(actual.1 < expected.1, "cold maximum evaluations: {} vs {}", actual.1, expected.1);
    }

    #[test]
    fn block_width_query_reuse_preserves_float_writing_modes_resize_and_mutation() {
        for mode in ["horizontal-tb", "vertical-rl"] {
            for direction in ["ltr", "rtl"] {
                let html = format!("<style>body{{margin:0}}#target{{writing-mode:{mode};direction:{direction};\
                    width:fit-content;min-width:min-content;max-width:max-content;padding:3%;border:2px solid black}}\
                    #float{{float:left;width:50px;height:30px;margin-right:7px}}\
                    </style><section id=target><div id=float></div><div id=child>\
                    words with wrapping and sizing</div><div style='clear:both'>following words</div></section>");
                let run = |legacy| width_query_reference(legacy, || {
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 500.0, 400.0);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("child").unwrap();
                            frame.doc.set_attribute(id, "style", if pass == 1 {
                                "width:50%;font-size:20px"
                            } else { "width:auto;font-size:12px" });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        assert!(!frame.engine.intrinsic_measurement_memo.is_active());
                        snapshots.push(snapshot(&frame.doc));
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "{mode}/{direction}");
            }
        }
    }

    #[test]
    fn block_width_query_reuse_does_not_memoize_component_callbacks() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>#target{display:inline-block;width:max-content;min-width:max-content;max-width:max-content}\
             x-block-probe{display:block}</style><section id=target><x-block-probe></x-block-probe></section>", 500.0);
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let run = |legacy| width_query_reference(legacy, || {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let measure_calls = calls.clone();
            let mut engine = LayoutEngine::new();
            engine.component_registry.register("x-block-probe", std::sync::Arc::new(move |_, _| {
                measure_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (80.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let mut node = target.clone();
            let rb = engine.res_box(&node.style, 16.0, 500.0, 16.0);
            layout_block_pass(&engine, &mut node, &rb,
                &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0), None, false, false);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            let mut result = Vec::new();
            geometry(&node, &mut result);
            (result, calls.load(std::sync::atomic::Ordering::Relaxed))
        });
        let actual = run(false);
        let expected = run(true);
        assert!(actual.1 > 0);
        assert_eq!(actual, expected);
    }

    struct StaticBaselineScope(bool);

    impl Drop for StaticBaselineScope {
        fn drop(&mut self) {
            STATIC_POSITION_BASELINE.with(|baseline| baseline.set(self.0));
        }
    }

    fn with_static_baseline<T>(baseline: bool, run: impl FnOnce() -> T) -> (T, BlockWork) {
        let _scope = StaticBaselineScope(
            STATIC_POSITION_BASELINE.with(|state| state.replace(baseline)),
        );
        with_baseline(false, run)
    }

    #[test]
    fn dense_static_positions_preserve_absent_and_captured_values_after_shifts() {
        for baseline in [true, false] {
            with_static_baseline(baseline, || {
                let mut positions = BlockStaticPositions::new(4);
                positions.capture(1, Some(-0.0), -13.5);
                positions.capture(3, None, 27.0);
                assert_eq!(positions.get(0), (None, None));
                assert_eq!(positions.get(2), (None, None));
                assert_eq!(positions.get(1).0.unwrap().to_bits(), (-0.0_f32).to_bits());

                let mut parent = WebCore::new("div");
                let mut child = WebCore::new("div");
                child.layout.abs_static_x = Some(-0.0);
                child.layout.abs_static_y = Some(-13.5);
                parent.children.push(child);
                shift_rects(&mut parent, 19.0, 31.0);
                assert_eq!(parent.children[0].layout.abs_static_x, Some(19.0));
                assert_eq!(parent.children[0].layout.abs_static_y, Some(17.5));
                assert_eq!(positions.get(1), (Some(-0.0), Some(-13.5)));
                assert_eq!(positions.get(3), (None, Some(27.0)));
            });
        }
    }

    #[test]
    fn dense_static_positions_match_cold_geometry_and_capture_operation_counts() {
        let fixtures = [
            "<style>body{margin:0}section{position:relative;direction:rtl;width:230px;padding:7px;margin:11px}.abs{position:absolute;width:23px;height:17px}</style><section><div style='height:29px'></div><div class=abs></div><div style='display:none;position:absolute'></div><div style='height:13px'></div><div class=abs></div></section>",
            "<style>body{margin:0}section{position:relative;width:260px;padding:9px;margin:13px}#float{float:left;position:relative;left:7px;top:5px;width:63px;height:47px;margin:3px -4px 8px 7px}.abs{position:absolute;width:19px;height:11px}#clear{clear:both;height:17px}</style><section><div id=float><div class=abs></div></div><div class=abs></div><div id=clear></div><div class=abs></div><p>Following flow</p></section>",
            "<style>body{margin:0}section{position:relative;width:240px;margin:15px;padding:8px}.abs{position:absolute;width:21px;height:12px}</style><section><div style='height:18px'></div><div style='display:contents'><div class=abs></div><span style='display:contents'><div style='height:31px'></div><div class=abs></div></span></div><p>End</p></section>",
            "<style>body{margin:0}#host{display:block;position:relative;width:250px;margin:17px;padding:6px}</style><div id=host><template shadowrootmode=open><div style='height:23px'></div><div style='display:contents'><div style='position:absolute;width:25px;height:14px'></div><div style='height:19px'></div></div><div style='position:absolute;width:18px;height:13px'></div></template></div>",
        ];
        for html in fixtures {
            let (expected, baseline) = with_static_baseline(true, || layout_snapshots(html));
            let (actual, dense) = with_static_baseline(false, || layout_snapshots(html));
            // The first snapshot is cold; subsequent snapshots cover reuse and resize.
            assert_eq!(actual, expected, "{html}");
            assert!(dense.static_captures > 0, "fixture missed static capture: {html}");
            assert_eq!(dense.static_captures, baseline.static_captures, "{html}");
            assert_eq!(dense.static_reads, baseline.static_reads, "{html}");
            assert!(baseline.static_hash_operations > 0, "{html}");
            assert_eq!(dense.static_hash_operations, 0, "{html}");
        }
    }

    struct BaselineScope(bool, BlockWork);

    impl Drop for BaselineScope {
        fn drop(&mut self) {
            BLOCK_BASELINE.with(|baseline| baseline.set(self.0));
            BLOCK_WORK.with(|work| work.set(self.1));
        }
    }

    fn with_baseline<T>(baseline: bool, run: impl FnOnce() -> T) -> (T, BlockWork) {
        let _scope = BaselineScope(
            BLOCK_BASELINE.with(|state| state.replace(baseline)),
            BLOCK_WORK.with(|work| work.replace(BlockWork::default())),
        );
        let result = run();
        (result, BLOCK_WORK.with(|work| work.get()))
    }

    fn with_direct_index_reference<T>(reference: bool, run: impl FnOnce() -> T) -> (T, BlockWork) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { BLOCK_DIRECT_INDEX_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(BLOCK_DIRECT_INDEX_REFERENCE.with(|flag| flag.replace(reference)));
        with_baseline(false, run)
    }

    #[test]
    fn block_direct_index_range_elides_all_index_buffers_and_writes() {
        for count in [0, 1, 128] {
            let doc = crate::parse_html(&format!("<section id=parent>{}</section>",
                "<div></div>".repeat(count)));
            let parent = doc.find_webcore(doc.get_element_by_id("parent").unwrap()).unwrap();
            let collect = |reference| with_direct_index_reference(reference, || {
                let paths = collect_block_children(parent);
                assert_eq!(paths.len(), count);
                // Retain values beyond iteration, as the positioned/flow lists do.
                let retained = paths.iter().collect::<Vec<_>>();
                retained.iter().map(|path| path.to_vec()).collect::<Vec<_>>()
            });
            let (actual, work) = collect(false);
            let (expected, old) = collect(true);
            assert_eq!(actual, expected);
            assert_eq!(actual, collect_grid_children(parent));
            assert_eq!((work.owned_path_buffers, work.direct_index_writes), (0, 0));
            assert_eq!((old.owned_path_buffers, old.direct_index_writes),
                (usize::from(count != 0), count));
        }
        let doc = crate::parse_html("<section id=parent><div style='display:contents'><p></p><span style='display:contents'><div></div></span></div><p></p></section>");
        let parent = doc.find_webcore(doc.get_element_by_id("parent").unwrap()).unwrap();
        let collect = |reference| with_direct_index_reference(reference, ||
            collect_block_children(parent).iter().map(|path| path.to_vec()).collect::<Vec<_>>());
        let (actual, work) = collect(false);
        let (expected, old) = collect(true);
        assert_eq!(actual, expected);
        assert_eq!(actual, collect_grid_children(parent));
        assert_eq!(work.owned_path_buffers, old.owned_path_buffers);
        assert_eq!(work.direct_index_writes, 0);
    }

    #[test]
    fn block_direct_index_range_preserves_styles_geometry_and_pixels_on_resize_mutation() {
        for extra in ["", "direction:rtl;margin-trim:block inline", "columns:2;column-gap:11px"] {
            for scale in [1.0, 2.0] {
                let run = |reference| with_direct_index_reference(reference, || {
                    let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    let mut renderer = crate::Renderer::from_font_system(fonts);
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale;
                    engine.viewport_h = 240.0;
                    let mut doc = crate::parse_html(&format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}section{{position:relative;padding:5px;{extra}}}p{{margin:7px 3px}}#float{{float:left;width:37px;height:31px}}#absolute{{position:absolute}}#fixed{{position:fixed;right:2px;top:3px}}#hidden{{display:none}}</style><section><div id=float></div><p>First text with wrapping words.</p><div id=wrapper><p>Nested line</p><p style='clear:both'>Cleared line</p></div><span id=absolute>Absolute</span><span id=fixed>Fixed</span><div id=hidden>Hidden</div><p>Last line</p></section>"));
                    let mut results = Vec::new();
                    for (pass, width) in [320.0, 180.0, 420.0].into_iter().enumerate() {
                        if pass == 2 {
                            let wrapper = doc.get_element_by_id("wrapper").unwrap();
                            doc.set_attribute(wrapper, "style", "display:contents;color:#c02341;font-size:19px");
                            let hidden = doc.get_element_by_id("hidden").unwrap();
                            doc.set_attribute(hidden, "style", "display:block;height:13px");
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        engine.layout(&mut doc, width);
                        let mut state = snapshot(&doc);
                        fn styles(node: &WebCore, out: &mut Vec<String>) {
                            out.push(format!("{:?}", node.style));
                            for child in node.effective_children() { styles(child, out); }
                        }
                        styles(&doc.root, &mut state);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                            (240.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        results.push((state, pixels.data().to_vec()));
                    }
                    results
                });
                let (actual, work) = run(false);
                let (expected, old) = run(true);
                assert_eq!(work.direct_index_writes, 0);
                assert!(old.direct_index_writes > 0);
                assert!(work.owned_path_buffers < old.owned_path_buffers);
                for (pass, ((state, pixels), (old_state, old_pixels))) in
                    actual.iter().zip(&expected).enumerate() {
                    assert_eq!(state, old_state, "{extra} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "{extra} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        let layout = &node.layout;
        out.push(format!("{:?}", (
            (&node.tag, node.attributes.get("id"), &node.text),
            (layout.content_rect, layout.padding_rect, layout.border_rect,
                layout.margin_rect, layout.baseline),
            (layout.collapsed_margin_top, layout.collapsed_margin_bottom,
                layout.scroll_width, layout.scroll_height, layout.scroll_left, layout.scroll_top),
            (layout.abs_static_x, layout.abs_static_y, &layout.box_fragments,
                &layout.collapsed_border_segments),
            (layout.layout_dirty, layout.last_containing_width, layout.last_containing_height,
                layout.escaping_float_count),
            &layout.inline_runs,
        )));
        for line in &layout.line_cache {
            // Compare shaped positions, not the internal fingerprint used to cache them.
            out.push(format!("{:?}", (
                (line.text_start, line.text_length, line.x, line.y, line.width, line.height),
                (line.ascent, line.descent, line.extra_space_per_word, line.text_x_offset, line.word_justify_from),
                (&line.visual_segments, &line.char_x, line.has_clamped_continuation),
            )));
        }
        for child in node.effective_children() {
            geometry(child, out);
        }
    }

    fn composed_fixture_source(shadow: bool, columns: bool, nested: bool, rtl: bool) -> String {
        let compose = |contents: String| if shadow {
            format!("<template shadowrootmode=open>{contents}</template><div id=ignored style='height:900px'>Ignored light content</div>")
        } else { contents };
        let contents = if columns {
            "<p id=first style='margin:0'>First neutral column paragraph with wrapping words.</p>\
             <p id=second style='margin:0;break-before:column'>Second forced column.</p>\
             <div id=span style='column-span:all;height:23px;background:#f04761'>Spanning row</div>\
             <p id=third style='margin:0;break-after:column'>Third column paragraph.</p>\
             <p id=last style='margin:0'>Last neutral paragraph with wrapping words.</p>\
             <div style='display:none;height:700px'>Hidden</div>".to_owned()
        } else {
            "<span>Visible composed text</span><p style='margin:0'>Composed block paragraph.</p>".to_owned()
        };
        let contents = if nested {
            format!("<div id=wrapper>{}</div>", compose(contents))
        } else { contents };
        let style = if columns { "display:block;column-count:2;column-gap:12px" }
            else { "display:inline" };
        let direction = if rtl { "rtl" } else { "ltr" };
        format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}</style>\
            <div style='height:60px'></div><main><x-host id=host style='{style};direction:{direction}'>{}</x-host></main>",
            compose(contents))
    }

    fn composed_geometry(node: &WebCore, out: &mut Vec<String>) {
        let l = &node.layout;
        out.push(format!("{:?}", (&node.tag, &node.text, node.attributes.get("id"),
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect),
            (l.baseline, l.scroll_width, l.scroll_height), &l.box_fragments)));
        for line in &l.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits), line.word_justify_from,
                &line.char_x, &line.visual_segments)));
        }
        for child in node.effective_children() { composed_geometry(child, out); }
    }

    fn composed_fixture_run(shadow: bool, columns: bool, nested: bool, rtl: bool,
        scale: f32, tiled: bool) -> Vec<(Vec<String>, Vec<u8>)> {
        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        fonts.db_mut().set_serif_family("Rune Cache Fixture");
        let mut renderer = crate::Renderer::from_font_system(fonts);
        renderer.use_tiles = tiled;
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut renderer.font_system);
        engine.scale = scale;
        engine.viewport_h = 400.0;
        let mut doc = crate::parse_html(&composed_fixture_source(shadow, columns, nested, rtl));
        let mut result = Vec::new();
        for width in [320.0, 180.0, 480.0] {
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            engine.layout(&mut doc, width);
            let mut geometry = Vec::new();
            composed_geometry(&doc.root, &mut geometry);
            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                (400.0 * scale) as u32).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut pixels, scale);
            assert!(pixels.data().chunks_exact(4).any(|p| p != [255, 255, 255, 255]),
                "the composed fixture must actually paint");
            result.push((geometry, pixels.data().to_vec()));
        }
        result
    }

    fn assert_composed_fixture(columns: bool, nested: bool) {
        for rtl in [false, true] {
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    let actual = composed_fixture_run(true, columns, nested, rtl, scale, tiled);
                    let expected = composed_fixture_run(false, columns, nested, rtl, scale, tiled);
                    for (pass, ((geometry, pixels), (reference, reference_pixels))) in
                        actual.iter().zip(&expected).enumerate() {
                        let context = format!("columns={columns} nested={nested} rtl={rtl} DPR={scale} tiled={tiled} pass={pass}");
                        assert_eq!(geometry.len(), reference.len(), "{context}");
                        for (index, (a, b)) in geometry.iter().zip(reference).enumerate() {
                            assert_eq!(a, b, "geometry entry {index}: {context}");
                        }
                        assert_eq!(pixels.len(), reference_pixels.len(), "{context}");
                        assert!(pixels == reference_pixels, "first pixel difference {:?}: {context}",
                            pixels.chunks_exact(4).zip(reference_pixels.chunks_exact(4))
                                .enumerate().find(|(_, (a, b))| a != b));
                    }
                }
            }
        }
    }

    #[test]
    fn block_composed_empty_inline_does_not_skip_shadow_content() {
        let mut doc = crate::parse_html("<x-host id=host style='display:inline'><template shadowrootmode=open><span>Visible</span></template></x-host>");
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 320.0);
        let host = doc.find_webcore(doc.get_element_by_id("host").unwrap()).unwrap();
        assert!(host.children.is_empty(), "fixture must expose the old light-child gate");
        assert!(!host.effective_children().is_empty());
        assert!(!is_empty_line_neutral_inline(host));
        let mut empty_doc = crate::parse_html("<span id=empty style='display:inline;margin:0px;padding:0px;border:0px none;background:transparent'></span>");
        engine.layout(&mut empty_doc, 320.0);
        let empty = empty_doc.find_webcore(empty_doc.get_element_by_id("empty").unwrap()).unwrap();
        for edge in [&empty.style.spacing.margin_top, &empty.style.spacing.margin_right,
            &empty.style.spacing.margin_bottom, &empty.style.spacing.margin_left,
            &empty.style.spacing.padding_top, &empty.style.spacing.padding_right,
            &empty.style.spacing.padding_bottom, &empty.style.spacing.padding_left] {
            assert!(matches!(edge, CssLength::Px(value) if *value == 0.0),
                "fixture must meet the literal-pixel fast-path guard: {edge:?}");
        }
        assert!(is_empty_line_neutral_inline(empty), "retain the genuinely empty fast path");
        assert_composed_fixture(false, false);
    }

    #[test]
    fn block_composed_multicol_spans_breaks_wrappers_and_ignored_light_parity() {
        for nested in [false, true] {
            let mut doc = crate::parse_html(&composed_fixture_source(true, true, nested, false));
            let mut engine = LayoutEngine::new();
            engine.layout(&mut doc, 320.0);
            let host = doc.find_webcore(doc.get_element_by_id("host").unwrap()).unwrap();
            assert_eq!(distribution_path(host), if nested { vec![0] } else { vec![] });
            assert_composed_fixture(true, nested);
        }
    }

    fn snapshot(doc: &Document) -> Vec<String> {
        let mut result = Vec::new();
        geometry(&doc.root, &mut result);
        for scroll in [(0.0, 0.0), (13.0, 29.0)] {
            for point in [(2.0, 2.0), (35.0, 45.0), (150.0, 110.0), (300.0, 200.0)] {
                let id = crate::layout::hit_test::hit_test_box_at_scrolled(&doc.root, point, scroll, 0);
                // Fresh documents have different registry ids; compare the hit identity.
                result.push(format!("{:?}", doc.find_webcore(id)
                    .map(|node| (&node.tag, node.attributes.get("id")))));
            }
        }
        result
    }

    fn layout_snapshots(html: &str) -> Vec<Vec<String>> {
        let mut doc = crate::parse_html(html);
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 820.0;
        engine.layout(&mut doc, 1280.0);
        let mut snapshots = vec![snapshot(&doc)];
        if let Some(id) = doc.get_element_by_id("scroll") {
            let node = doc.find_webcore_mut(id).unwrap();
            node.layout.scroll_top = 17.0;
            node.layout.scroll_left = 9.0;
        }
        // Reuse and resize both exercise placement of already measured subtrees.
        engine.layout_no_cascade(&mut doc, 1280.0);
        snapshots.push(snapshot(&doc));
        engine.layout_no_cascade(&mut doc, 713.0);
        snapshots.push(snapshot(&doc));
        snapshots
    }

    #[test]
    fn block_direct_paths_match_flattened_paths_and_shadow_children() {
        for html in [
            "<div id=parent><div></div><div style='display:none'></div><p></p></div>",
            "<div id=parent><div style='display:contents'><div></div><span style='display:contents'><p></p></span></div><div></div></div>",
            "<div id=parent><template shadowrootmode=open><div></div><div></div></template></div>",
        ] {
            let doc = crate::parse_html(html);
            let parent = doc.find_webcore(doc.get_element_by_id("parent").unwrap()).unwrap();
            let expected = collect_grid_children(parent);
            let (actual, _) = with_baseline(false, || {
                collect_block_children(parent).iter().map(|path| path.to_vec()).collect::<Vec<_>>()
            });
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn block_path_buffers_reduce_work_with_geometry_parity() {
        let mut html = String::from("<style>body{margin:0}section,div{margin:0;padding:0}</style><section>");
        for _ in 0..32 {
            html.push_str("<div><div><div style='height:10px'></div></div></div>");
        }
        html.push_str("</section>");
        let (expected, baseline) = with_baseline(true, || layout_snapshots(&html));
        let (actual, optimized) = with_baseline(false, || layout_snapshots(&html));
        assert_eq!(actual, expected);
        assert!(optimized.owned_path_buffers < baseline.owned_path_buffers,
            "baseline={baseline:?} optimized={optimized:?}");
    }

    #[test]
    fn block_placement_baseline_parity_for_formatting_and_positioned_content() {
        let fixtures = [
            "<style>body{margin:0}section{width:320px}p{margin:13px 0 -7px}#empty{margin:19px 0 -3px}</style><section><div id=empty></div><p>First line</p><div><p>Nested line</p></div><p>Last line</p></section>",
            "<style>body{margin:0}#float{float:left;width:65px;height:85px;margin:3px -4px 8px 7px}#bfc{overflow:hidden;width:160px}#clear{clear:both}</style><section><div id=float></div><span>Inline before</span><div><p>Flow around the float</p></div><div id=bfc>Independent context</div><p id=clear>Cleared text</p></section>",
            "<style>body{margin:0}section{position:relative;margin:11px;padding:9px;width:310px}#relative{position:relative;left:7px;top:5px}#captured{transform:translateX(0);margin:8px}#fixed{position:fixed;left:3px;top:4px}#absolute{position:absolute}</style><section><div id=relative><p>Moved content</p><span id=absolute>Static position</span></div><div id=captured><div id=fixed>Captured fixed</div></div><div style='position:fixed;left:1px;top:2px'>Viewport fixed</div></section>",
            "<style>body{margin:0}#scroll{overflow:auto;width:180px;height:60px;padding:7px;position:relative}#wide{width:250px;height:120px}</style><div id=scroll><div id=wide><p>Scrollable text wraps here</p><a id=link href='/target'>Link</a></div><div style='position:absolute;left:220px;top:130px;width:15px;height:20px'></div></div>",
            "<style>body{margin:0}section{writing-mode:vertical-rl;direction:rtl;width:210px;height:160px;margin-trim:block inline}p{margin:8px 11px;width:30px;height:50px}</style><section><p>One</p><p>Two</p></section>",
            "<style>body{margin:0}section{direction:rtl;width:300px;margin-trim:block inline}p{width:80px;height:30px;margin:12px 10px}#middle{margin-left:auto;margin-right:auto}</style><section><p>First</p><div style='display:contents'><p id=middle>Middle</p><p>Last</p></div></section>",
            "<style>body{margin:0}section{counter-reset:item;columns:2;width:320px}p{counter-increment:item}p:before{content:counter(item) '. '}</style><section><p>First item</p><p>Second item</p><p>Third item</p></section>",
            "<style>body{margin:0}#host{display:block;margin:12px;padding:4px;text-decoration:underline}</style><div id=host><template shadowrootmode=open><div><p>Shadow line</p><div style='display:contents'><div style='height:20px'></div></div></div></template></div>",
            "<style>body{margin:0}section{display:flex;flex-direction:column;width:360px}article{display:flex}main{flex:1;min-width:0}p{margin:7px}</style><section><article><main><div><p>Nested flex measurement text</p></div></main><aside style='width:40px'>Side</aside></article></section>",
        ];
        for html in fixtures {
            let (expected, _) = with_baseline(true, || layout_snapshots(html));
            let (actual, _) = with_baseline(false, || layout_snapshots(html));
            assert_eq!(actual, expected, "{html}");
        }
    }
}

#[cfg(test)]
mod empty_margin_group_tests {
    use super::{CollapsedMarginGroup, margins_collapse_through_laid_out_block};

    #[test]
    fn empty_margin_groups_nested_mixed_signs_keep_extrema() {
        for (parent, following, expected) in [
            (15.0_f32, 0.0, 10.0), (15.0, 15.0, 10.0), (15.0, 30.0, 20.0),
            (-15.0, 0.0, 5.0), (15.0, -25.0, -5.0),
        ] {
            let html = format!("<style>body{{margin:0}}#host{{display:flow-root}}#parent{{margin-top:{parent}px}}#empty{{margin:20px 0 -10px;height:0;min-height:0}}#after{{height:10px;margin-top:{following}px}}</style><div id=host><div id=parent><div><div id=empty></div></div></div><div id=after></div></div>");
            let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
            let parent_box = crate::dom::query_selector(&doc.root, "#parent").unwrap();
            let after = crate::dom::query_selector(&doc.root, "#after").unwrap();
            let group = parent_box.layout.collapsed_margin_top_group();
            assert_eq!(group.positive, 20.0);
            assert_eq!(group.negative, parent.min(-10.0));
            assert_eq!(parent_box.layout.border_rect.h, 0.0);
            assert!((after.layout.border_rect.y - expected).abs() < 0.01,
                "parent={parent} following={following}: {:?}", after.layout.border_rect);
        }
    }

    #[test]
    fn empty_margin_groups_preserve_boundaries_and_nonempty_lines() {
        for (guard, contents, expected) in [
            ("height:0;min-height:0", "", 20.0),
            ("border-bottom:1px solid", "", 36.0),
            ("padding-bottom:1px", "", 36.0),
            ("display:flow-root", "", 35.0),
            ("height:1px", "", 36.0),
            ("min-height:1px", "", 36.0),
            ("", "text", 55.0),
        ] {
            let html = format!("<style>body{{margin:0;font:16px/20px Arial}}#host{{display:flow-root}}#before{{height:10px}}#empty{{margin:20px 0 -10px;{guard}}}#after{{height:10px;margin-top:15px}}</style><div id=host><div id=before></div><div id=empty>{contents}</div><div id=after></div></div>");
            let doc = crate::tests::harness::parse_and_layout(&html, 500.0);
            let empty = crate::dom::query_selector(&doc.root, "#empty").unwrap();
            let after = crate::dom::query_selector(&doc.root, "#after").unwrap();
            assert!((empty.layout.border_rect.y - 30.0).abs() < 0.01,
                "physical edge for {guard}: {:?}", empty.layout.border_rect);
            assert!((after.layout.border_rect.y - expected).abs() < 0.01,
                "guard={guard} contents={contents}: {:?}", after.layout.border_rect);
        }
        let doc = crate::tests::harness::parse_and_layout("<style>body{margin:0}#float{float:left;width:20px;height:80px}#empty{clear:both;margin:20px 0 -10px}#after{height:10px}</style><div id=float></div><div id=empty></div><div id=after></div>", 500.0);
        let empty = crate::dom::query_selector(&doc.root, "#empty").unwrap();
        let float = crate::dom::query_selector(&doc.root, "#float").unwrap();
        assert!(!margins_collapse_through_laid_out_block(empty));
        assert!(empty.layout.border_rect.y >= float.layout.border_rect.bottom());
    }

    #[test]
    fn empty_margin_groups_caption_chain_cold_warm_resize_and_signed_margins() {
        for (top, bottom, group) in [(5.0, 13.0, 13.0), (-5.0, -13.0, -13.0),
            (5.0, -13.0, -8.0), (-5.0, 13.0, 8.0)] {
            let html = format!("<style>body{{margin:0}}#host{{display:flow-root;width:100%}}#reserve{{height:192px;min-height:192px}}.caption{{margin:{top}px 0 {bottom}px;min-height:0}}@media(max-width:1023px){{#reserve{{height:309px;min-height:309px}}}}</style><div id=host><div id=first><div id=reserve></div><p class=caption> </p></div><div id=second><div style='height:0;min-height:0'><script></script></div><p class=caption> </p></div><div id=after style='height:10px'></div></div>");
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 1440.0, 900.0);
            for width in [1440.0, 1439.0, 1441.0, 800.0, 640.0, 1440.0] {
                frame.resize(width, 900.0);
                frame.update_frame();
                let cold = crate::tests::harness::parse_and_layout(&html, width);
                let reserve = if width < 1024.0 { 309.0 } else { 192.0 };
                for (id, expected_h) in [("first", reserve), ("second", 0.0)] {
                    let selector = format!("#{id}");
                    let warm = crate::dom::query_selector(&frame.doc.root, &selector).unwrap();
                    let fresh = crate::dom::query_selector(&cold.root, &selector).unwrap();
                    assert!((warm.layout.border_rect.h - expected_h).abs() < 0.01,
                        "{top}/{bottom}/{width}/{id}: {:?}", warm.layout.border_rect);
                    assert_eq!(warm.layout.border_rect, fresh.layout.border_rect);
                }
                let after = crate::dom::query_selector(&frame.doc.root, "#after").unwrap();
                let first_caption = crate::dom::query_selector(&frame.doc.root, "#first .caption").unwrap();
                let second_caption = crate::dom::query_selector(&frame.doc.root, "#second .caption").unwrap();
                assert!((first_caption.layout.border_rect.y - reserve - top).abs() < 0.01,
                    "physical caption edge {top}/{bottom}/{width}: {:?}", first_caption.layout.border_rect);
                assert!((second_caption.layout.border_rect.y - reserve - group).abs() < 0.01,
                    "parent-adjoining caption {top}/{bottom}/{width}: {:?}", second_caption.layout.border_rect);
                assert!((after.layout.border_rect.y - reserve - group).abs() < 0.01,
                    "{top}/{bottom}/{width}: {:?}", after.layout.border_rect);
            }
        }
    }

    #[test]
    fn empty_margin_groups_clone_reset_and_zero_net_preparation() {
        let mut doc = crate::parse_html("<div id=box></div>");
        let id = doc.get_element_by_id("box").unwrap();
        let node = doc.get_box_by_id_mut(id).unwrap();
        let group = CollapsedMarginGroup::from_margin(20.0)
            .adjoining(CollapsedMarginGroup::from_margin(-20.0));
        node.layout.set_collapsed_margin_groups(group, CollapsedMarginGroup::default());
        assert_eq!(node.layout.collapsed_margin_top, 0.0);
        assert!(!crate::layout::preparation::completed_placement_closed(node));
        let copy = node.layout.clone();
        node.layout.set_collapsed_margins(3.0, 4.0);
        assert_eq!(copy.collapsed_margin_top_group(), group);
        assert_eq!(node.layout.collapsed_margin_top_group(), CollapsedMarginGroup::from_margin(3.0));
        node.layout.set_collapsed_margins(0.0, 0.0);
        assert!(node.layout.collapsed_margin_groups_are_empty());
        assert!(crate::layout::preparation::completed_placement_closed(node));
    }
}

#[cfg(test)]
mod independent_float_band_tests {
    #[test]
    fn empty_bfc_fits_beside_full_width_float_without_hiding_following_preview() {
        for side in ["left", "right"] {
            for width in [120.0, 240.0] {
                let html = format!("<style>body{{margin:0}}#clip{{width:{width}px;height:39px;overflow:hidden}}#float{{float:{side};width:100%;height:16px;position:relative;top:3px}}#empty{{overflow:hidden;height:14px;position:relative;top:7px}}#preview{{height:16px}}</style><div id=clip><div id=row><div id=float></div><div id=empty></div></div><div id=preview>Preview</div></div>");
                let doc = crate::tests::harness::parse_and_layout(&html, 800.0);
                let find = |id| crate::dom::query_selector(&doc.root, id).unwrap();
                let empty = find("#empty").layout.border_rect;
                assert_eq!(empty.w, 0.0, "{side}/{width}: {empty:?}");
                assert_eq!(empty.y, 7.0, "relative offsets must not force float clearance");
                assert_eq!(empty.x, if side == "left" { width } else { 0.0 });
                assert_eq!(find("#row").layout.border_rect.h, 14.0);
                assert_eq!(find("#preview").layout.border_rect.y, 14.0);
            }
        }
    }

    #[test]
    fn auto_independent_float_band_preserves_edges_percentage_basis_and_positioned_children() {
        for display in ["flex", "grid"] {
            for side in ["left", "right"] {
                for extra in ["", "max-width:40%", "min-width:280px", "width:300px"] {
                    let html = format!("<style>body{{margin:0}}#parent{{width:400px}}#float{{float:{side};width:150px;height:100px;margin:0 10px}}#bfc{{display:{display};position:relative;transform:translateX(0);margin:0 7px;padding:5%;border:2px solid;{extra}}}#child{{height:20px;min-width:0}}#abs,#fixed{{position:absolute;right:0;top:0;width:50%;height:5px}}#fixed{{position:fixed}}</style><div id=parent><div id=float></div><div id=bfc><div id=child></div><div id=abs></div><div id=fixed></div></div></div>");
                    let doc = crate::tests::harness::parse_and_layout(&html, 800.0);
                    let bfc = crate::dom::query_selector(&doc.root, "#bfc").unwrap();
                    let content = match extra {
                        "max-width:40%" => 160.0,
                        // Chrome 154: a 280px minimum does not fit beside
                        // the float, so the box moves below it and fills the
                        // full 386px line (342px content).
                        "min-width:280px" => 342.0,
                        "width:300px" => 300.0,
                        // Chrome 154: the 7px margins may lie under the
                        // float's 170px margin box; only the border box avoids it.
                        _ => 179.0,
                    };
                    let below = matches!(extra, "min-width:280px" | "width:300px");
                    let expected_x = if side == "left" && !below { 170.0 } else { 7.0 };
                    assert!((bfc.layout.content_rect.w - content).abs() < 0.01,
                        "{display}/{side}/{extra}: {:?}", bfc.layout.content_rect);
                    assert!((bfc.layout.border_rect.x - expected_x).abs() < 0.01);
                    assert!((bfc.layout.border_rect.y - if below { 100.0 } else { 0.0 }).abs() < 0.01);
                    assert!((bfc.layout.border_rect.w - content - 44.0).abs() < 0.01);
                    for id in ["abs", "fixed"] {
                        let child = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
                        assert!((child.layout.border_rect.w - bfc.layout.padding_rect.w * 0.5).abs() < 0.01,
                            "positioned {id}/{display}/{side}/{extra}: {:?}", child.layout.border_rect);
                        assert!((child.layout.border_rect.right() - bfc.layout.padding_rect.right()).abs() < 0.01);
                    }
                }
            }
        }
    }

    fn responsive_source(display: &str) -> String {
        format!("<style>body{{margin:0}}#outer{{margin:0 20px}}#main{{display:grid}}#article{{display:flow-root}}#media{{width:100%;height:200px}}#info{{box-sizing:border-box;width:100%}}#title{{height:48px}}#byline{{display:{display};margin-top:5px;height:15px}}#coverage{{height:18px;margin-top:20px}}#aside{{height:50px}}@media(min-width:768px){{#media{{float:right;width:60%;margin-left:20px}}#info{{width:40%;padding-right:16px}}}}@media(min-width:1024px){{#outer{{display:grid;grid-template-columns:calc(100% - 380px) 340px;gap:40px}}}}@media(min-width:1280px){{#info{{padding-right:24px}}}}</style><div id=outer><div id=main><div id=article><div id=media></div><div id=info><div id=title></div><div id=byline><span></span></div><div id=coverage></div></div></div></div><div id=aside></div></div>")
    }

    #[test]
    fn auto_independent_float_band_cold_warm_resize_matches_breakpoint_geometry() {
        let widths = [1280.0, 640.0, 800.0, 767.0, 768.0, 769.0, 1023.0,
            1024.0, 1025.0, 1279.0, 1280.0, 1281.0, 1280.0];
        for display in ["flex", "grid"] {
            let html = responsive_source(display);
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 1280.0, 900.0);
            for width in widths {
                frame.resize(width, 900.0);
                frame.update_frame();
                let cold = crate::tests::harness::parse_and_layout(&html, width);
                for id in ["outer", "main", "article", "media", "info", "title", "byline", "coverage", "aside"] {
                    let selector = format!("#{id}");
                    let warm = crate::dom::query_selector(&frame.doc.root, &selector).unwrap();
                    let fresh = crate::dom::query_selector(&cold.root, &selector).unwrap();
                    for (actual, expected) in [
                        (warm.layout.padding_rect.x, fresh.layout.padding_rect.x),
                        (warm.layout.padding_rect.y, fresh.layout.padding_rect.y),
                        (warm.layout.padding_rect.w, fresh.layout.padding_rect.w),
                        (warm.layout.padding_rect.h, fresh.layout.padding_rect.h),
                    ] {
                        assert!((actual - expected).abs() < 0.01,
                            "{display}/{width}/{id}: warm={:?} cold={:?}", warm.layout.padding_rect, fresh.layout.padding_rect);
                    }
                }
                let byline = crate::dom::query_selector(&frame.doc.root, "#byline").unwrap();
                let info = crate::dom::query_selector(&frame.doc.root, "#info").unwrap();
                let area = width - 40.0 - if width >= 1024.0 { 380.0 } else { 0.0 };
                let expected_width = if width < 768.0 { area }
                    else { area * 0.4 - if width < 1280.0 { 20.0 } else { 24.0 } };
                assert!((byline.layout.border_rect.w - expected_width).abs() < 0.02,
                    "{display}/{width}: {:?}", byline.layout.border_rect);
                assert!((byline.layout.border_rect.y - info.layout.content_rect.y - 53.0).abs() < 0.01);
                let coverage = crate::dom::query_selector(&frame.doc.root, "#coverage").unwrap();
                assert!((coverage.layout.border_rect.y - info.layout.content_rect.y - 88.0).abs() < 0.01);
            }
        }
    }
}

#[cfg(test)]
mod rtl_block_width_tests {
    #[test]
    fn rtl_block_width_equation_uses_containing_direction_and_keeps_auto_margins() {
        for (direction, margin, expected_x) in [
            ("rtl", "margin:0", 220.2),
            ("ltr", "margin:0", 220.2),
            ("ltr", "margin-left:10px;margin-right:20px", 200.2),
            ("rtl", "margin-left:auto;margin-right:auto", 110.1),
            ("rtl", "margin-left:0;margin-right:auto", 0.0),
        ] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}#parent{{direction:rtl;width:770px}}
                #content{{display:block;direction:{direction};width:549.8px;{margin};height:40px}}
                </style><article id=parent><div id=content></div></article>"#),1280.0);
            let content = crate::dom::query_selector(&doc.root,"#content").unwrap();
            assert!((content.layout.border_rect.x-expected_x).abs()<0.5,
                "{direction}/{margin}: {:?}",content.layout.border_rect);
            assert!((content.layout.border_rect.w-549.8).abs()<0.01,"{:?}",content.layout.border_rect);
        }
    }
}

#[cfg(test)]
mod float_floor_scope_tests {
    use super::{float_floor, FloatFloorScope};

    /// A floor table holds only inside its scope; a nested empty scope (a
    /// nested column flow, `layout_columns`) hides the outer one, and each
    /// restores the previous table on drop, unwinding included.
    #[test]
    fn float_floor_scopes_nest_and_restore() {
        assert_eq!(float_floor(7), None);
        {
            let _outer = FloatFloorScope::enter(vec![(7, 50.0)]);
            assert_eq!(float_floor(7), Some(50.0));
            assert_eq!(float_floor(0), None);
            {
                let _inner = FloatFloorScope::enter(Vec::new());
                assert_eq!(float_floor(7), None);
            }
            assert_eq!(float_floor(7), Some(50.0));
            let unwound = std::panic::catch_unwind(|| {
                let _scope = FloatFloorScope::enter(vec![(7, 90.0)]);
                assert_eq!(float_floor(7), Some(90.0));
                panic!("unwind");
            });
            assert!(unwound.is_err());
            assert_eq!(float_floor(7), Some(50.0));
        }
        assert_eq!(float_floor(7), None);
    }
}
