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
    if depth >= 64 || node.tag == "anonymous-block" || node.shadow_root.is_some() || node.skips_contents()
        || !matches!(node.used_display(), Display::Block | Display::Inline | Display::FlowRoot)
        || node.style.writing_mode != WritingMode::HorizontalTB
        || (node.style.position != Position::Static
            && !(root && positioned_root && matches!(node.style.position, Position::Absolute | Position::Fixed)))
        || (!root && node.style.float != Float::None)
        || node.style.aspect_ratio.is_some()
        || !node.style.height.is_auto()
        || node.style.width.has_percentage()
        || node.style.width.intrinsic().is_some()
        || node.style.min_width.intrinsic().is_some()
        || node.style.max_width.intrinsic().is_some()
        || node.style.min_height.has_percentage() || node.style.max_height.has_percentage()
        || node.style.overflow_x != Overflow::Visible || node.style.overflow_y != Overflow::Visible
        || node.has_width_containment() || node.has_height_containment() || node.style.contain_layout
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
            || !zero(&node.style.margin_top) || !zero(&node.style.margin_bottom)
            || !zero(&node.style.padding_top) || !zero(&node.style.padding_bottom)
            || node.style.border_top_style != BorderStyle::None
            || node.style.border_bottom_style != BorderStyle::None
            || node.style.align_content != AlignContent::Stretch
            || node.style.vertical_align != VerticalAlign::Baseline
            || node.style.margin_trim != "none"
            || !(node.style.min_height.is_auto() || zero(&node.style.min_height))
            || !(node.style.max_height.is_auto() || node.style.max_height.is_none())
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
    if !node.style.width.is_auto()
        || !matches!(node.used_display(), Display::Block | Display::FlowRoot)
        || !engine.component_registry.map.is_empty()
        || !engine.component_registry.components.is_empty()
        || !shrink_to_fit_inputs_are_layout_independent(node, true, 0, false)
    { return None; }
    // This guard excludes inputs derived from provisional geometry. The paired
    // query's immutable scope ends before the sole layout at the chosen width.
    let sizes = engine.intrinsic_sizes(node, constraints.parent_font_px, constraints.root_font_px);
    let width = sizes.max_content.min(constraints.available_width.max(sizes.min_content));
    let mut result = *constraints;
    if width < constraints.available_width {
        let font_px = node.style.font_size_px(constraints.parent_font_px, constraints.root_font_px);
        let mut rb = engine.res_box_for_node(node, font_px, constraints.available_width, constraints.root_font_px);
        let outer_width = width + rb.padding_left + rb.padding_right + rb.border_left
            + rb.border_right + rb.margin_left + rb.margin_right;
        let edges = rb.padding_left + rb.padding_right + rb.border_left
            + rb.border_right + rb.margin_left + rb.margin_right;
        rb.content_width = Some((outer_width - edges).max(0.0));
        engine.clamp_resolved_content_width(&mut rb, node, constraints.available_width, font_px, constraints.root_font_px);
        result.forced_width = rb.content_width;
    }
    Some(result)
}

fn float_shrink_constraints_after_layout(
    engine: &LayoutEngine, node: &WebCore, natural: &Constraints,
) -> Option<Constraints> {
    let share_queries = engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty()
        && (!node.children.is_empty() || node.shadow_root.is_some())
        && (node.style.min_width.intrinsic().is_some()
            || node.style.max_width.intrinsic().is_some())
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
    let intrinsic = engine.intrinsic_sizes(node, natural.parent_font_px, natural.root_font_px);
    let intrinsic_w = intrinsic.max_content
        .min(natural.available_width.max(intrinsic.min_content));
    if intrinsic_w < natural.available_width {
        let shrink_w = intrinsic_w
            + node.layout.resolved_pad_left
            + node.layout.resolved_pad_right
            + node.layout.resolved_border_left
            + node.layout.resolved_border_right
            + node.layout.resolved_margin_left
            + node.layout.resolved_margin_right;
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
    matches!(style.float, Float::Left | Float::Right)
        || (establishes_column_context(style)
            && matches!(style.display, Display::Block | Display::FlowRoot | Display::ListItem | Display::InlineBlock))
        || establishes_containment_formatting_context(style)
        || style.align_content != AlignContent::Stretch
        || matches!(style.overflow_x, Overflow::Hidden | Overflow::Auto | Overflow::Scroll)
        || matches!(style.overflow_y, Overflow::Hidden | Overflow::Auto | Overflow::Scroll)
        || matches!(
            style.display,
            Display::InlineBlock
                | Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::Table
                | Display::FlowRoot
        )
        || matches!(style.position, Position::Absolute | Position::Fixed)
}

fn establishes_containment_formatting_context(style: &ComputedStyle) -> bool {
    // Containment cannot create a formatting context on a non-atomic inline,
    // internal ruby/table box (except cells), or an element with no box.
    if matches!(
        style.display,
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
    style.contain_layout
        || style.contain_paint
        || style.container_type != ContainerType::Normal
        || (style.content_visibility != ContentVisibility::Visible
            && !matches!(
                style.display,
                Display::Table | Display::TableCell | Display::TableHeaderCell
            ))
}

#[cfg(test)]
#[path = "../tests/test_box_text_decoration.rs"]
mod box_text_decoration_tests;

fn text_decoration_source(engine: &LayoutEngine, style: &std::sync::Arc<ComputedStyle>, font_px: f32)
    -> Option<std::sync::Arc<ComputedStyle>> {
    if style.text_decoration.underline
        || style.text_decoration.overline
        || style.text_decoration.strikethrough
    {
        Some(match super::inline_layout::decoration_paint_style(engine, style, font_px) {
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
            || !matches!(node.style.overflow_x, Overflow::Visible)
            || !matches!(node.style.overflow_y, Overflow::Visible) { return None; }
        if let Some(line) = node.layout.line_cache.last() {
            if line.height > 0.0 { return Some(line.y + line.ascent); }
        }
        for child in node.effective_children().iter().rev() {
            if child.style.position == Position::Absolute
                || child.style.position == Position::Fixed
                || matches!(child.used_display(), Display::None)
                || !matches!(child.style.float, Float::None) { continue; }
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
                std::sync::Arc::make_mut(&mut node.style).display = Display::Block;
                node.layout.line_cache.push(LayoutLine { y: 16_777_216.0,
                    ascent: 0.75, height, ..Default::default() });
                for depth in 0..20 {
                    let mut parent = WebCore::new("div");
                    std::sync::Arc::make_mut(&mut parent.style).display = Display::Block;
                    let mut fallback = WebCore::new("span");
                    fallback.layout.line_cache.push(LayoutLine { y: depth as f32,
                        ascent: 0.125, height: 2.0, ..Default::default() });
                    if depth == 4 {
                        let style = std::sync::Arc::make_mut(&mut node.style);
                        match variant {
                            1 => style.contain_layout = true,
                            2 => style.overflow_x = Overflow::Hidden,
                            3 => style.overflow_y = Overflow::Clip,
                            4 => style.position = Position::Absolute,
                            5 => style.position = Position::Fixed,
                            6 => style.display = Display::None,
                            7 => style.float = Float::Left,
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
            if node.tag == "div" { styles.push((node.node_id, node.style.color)); }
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
    if parent.text_decoration.underline {
        run_style.text_decoration.underline = true;
    }
    if parent.text_decoration.overline {
        run_style.text_decoration.overline = true;
    }
    if parent.text_decoration.strikethrough {
        run_style.text_decoration.strikethrough = true;
    }
    run_style.text_decoration_color = Some(parent.text_decoration_color.unwrap_or(parent.color));
    if matches!(run_style.text_decoration_style, TextDecorationStyle::Solid) {
        run_style.text_decoration_style = parent.text_decoration_style;
    }
    super::inline_layout::propagate_decoration_thickness(run_style, parent);
}

fn propagate_text_decoration_to_inline_runs(node: &mut WebCore, parent: &ComputedStyle) {
    for run in &mut node.layout.inline_runs {
        apply_parent_text_decoration(&mut run.style, parent);
    }
    let blockified_items = matches!(node.used_display(),
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid);
    for child in &mut node.children {
        if matches!(child.style.position, Position::Absolute | Position::Fixed)
            || child.is_atomic_inline_replaced()
            || (!blockified_items && (child.style.float != Float::None
                || matches!(child.used_display(), Display::InlineBlock
                    | Display::InlineFlex | Display::InlineGrid))) {
            continue;
        }
        propagate_text_decoration_to_inline_runs(child, parent);
    }
}

pub(super) fn propagate_box_text_decoration(engine: &LayoutEngine, node: &mut WebCore, font_px: f32) {
    if let Some(source) = text_decoration_source(engine, &node.style, font_px) {
        propagate_text_decoration_to_inline_runs(node, &source);
    }
}

/// Can top margin of this box collapse with its first child's top margin?
/// Mirrors C++ CanCollapseTopWithFirstChild.
pub(super) fn can_collapse_top_with_first_child(node: &WebCore, rbox: &ResolvedBox) -> bool {
    if establishes_bfc(&node.style) {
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
    if establishes_bfc(&node.style) {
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
    if !(node.style.min_height.is_auto()
        || matches!(node.style.min_height, CssLength::Zero | CssLength::Px(0.0))) {
        return false;
    }
    if !node.layout.line_cache.is_empty() {
        return false;
    }
    true
}

fn margin_trim_has(value: &str, keyword: &str) -> bool {
    value
        .split_whitespace()
        .any(|part| part.eq_ignore_ascii_case(keyword))
}

fn trim_child_margin_left(node: &mut WebCore, amount: f32) {
    if amount <= 0.0 {
        return;
    }
    shift_rects(node, -amount, 0.0);
    node.layout.margin_rect.x += amount;
    node.layout.margin_rect.w = (node.layout.margin_rect.w - amount).max(0.0);
    node.layout.resolved_margin_left = (node.layout.resolved_margin_left - amount).max(0.0);
}

fn trim_child_margin_right(node: &mut WebCore, amount: f32) {
    if amount <= 0.0 {
        return;
    }
    node.layout.margin_rect.w = (node.layout.margin_rect.w - amount).max(0.0);
    node.layout.resolved_margin_right = (node.layout.resolved_margin_right - amount).max(0.0);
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
    if !(node.style.min_height.is_auto()
        || matches!(node.style.min_height, CssLength::Zero | CssLength::Px(0.0))) {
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
    let bfc = establishes_bfc(&node.style);
    for child in node.effective_children() {
        if matches!(child.used_display(), Display::None) {
            continue;
        }
        if matches!(child.style.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        if !matches!(child.style.float, Float::None) {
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

pub(super) fn margins_collapse_through_laid_out_block(node: &WebCore) -> bool {
    !establishes_bfc(&node.style)
        && node.style.clear == Clear::None
        && (node.style.height.is_auto() || matches!(node.style.height, CssLength::Zero | CssLength::Px(0.0)))
        && (node.style.min_height.is_auto() || matches!(node.style.min_height, CssLength::Zero | CssLength::Px(0.0)))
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
    let through = margins_collapse_through_laid_out_block(child);
    let own_top = child.layout.collapsed_margin_top_group();
    let top = if through { own_top.adjoining(child.layout.collapsed_margin_bottom_group()) } else { own_top };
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
    if let crate::types::CssLength::Px(px) = node.style.width {
        if px >= 0.0 {
            return px;
        }
    }

    // For row-direction flex containers, the intrinsic width is the SUM of all
    // flex items' intrinsic widths (+ padding/border/margin), not the max of their
    // laid-out margin_rect positions (which reflect the container width, not content).
    let is_row_flex = matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        && matches!(
            node.style.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
    if is_row_flex {
        let mut total = 0.0f32;
        for ch in node.effective_children() {
            if matches!(ch.used_display(), Display::None) {
                continue;
            }
            if matches!(ch.style.position, Position::Absolute | Position::Fixed) {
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
        if matches!(ch.style.position, Position::Absolute | Position::Fixed) {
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
        if !matches!(ch.style.float, Float::None) {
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
        let is_fluid_width_container = (ch.style.width.is_auto()
            || ch.style.width.has_percentage())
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
                    Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
                )
            {
                continue;
            }
            // Fixed-width or non-block child. Avoid counting auto margins (e.g. `margin: 0 auto`
            // on a centered image): those expand to the container width during layout but are
            // not part of the element's intrinsic size.
            let has_auto_h_margin =
                ch.style.margin_left.is_auto() || ch.style.margin_right.is_auto();
            let rw = if has_auto_h_margin {
                // Content + padding + border + any non-auto margins.
                ch.layout.content_rect.w
                    + ch.layout.resolved_pad_left
                    + ch.layout.resolved_pad_right
                    + ch.layout.resolved_border_left
                    + ch.layout.resolved_border_right
                    + (if ch.style.margin_left.is_auto() {
                        0.0
                    } else {
                        ch.layout.resolved_margin_left
                    })
                    + (if ch.style.margin_right.is_auto() {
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
    if node.style.writing_mode != WritingMode::HorizontalTB { return; }
    let spare = (content_h - natural_h).max(0.0);
    let offset = match node.style.align_content {
        AlignContent::Center | AlignContent::SpaceAround | AlignContent::SpaceEvenly => spare / 2.0,
        AlignContent::FlexEnd => spare,
        _ => 0.0,
    };
    if offset != 0.0 {
        for child in node.effective_children_mut() {
            if !matches!(child.style.position, Position::Absolute | Position::Fixed) {
                shift_rects(child, 0.0, offset);
            }
        }
        for line in &mut node.layout.line_cache { line.y += offset; }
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

pub(super) fn relative_offset(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> (f32, f32) {
    if !matches!(node.style.position, Position::Relative) {
        return (0.0, 0.0);
    }
    let dx = if !node.style.left.is_auto() {
        engine.res_len(&node.style.left, font_px, containing_w, root_font_px)
    } else if !node.style.right.is_auto() {
        -engine.res_len(&node.style.right, font_px, containing_w, root_font_px)
    } else {
        0.0
    };
    let dy = if !node.style.top.is_auto() {
        engine.res_len(&node.style.top, font_px, containing_w, root_font_px)
    } else if !node.style.bottom.is_auto() {
        -engine.res_len(&node.style.bottom, font_px, containing_w, root_font_px)
    } else {
        0.0
    };
    (dx, dy)
}

fn find_last_in_flow_baseline(node: &WebCore) -> Option<f32> {
    find_in_flow_baseline_shallow(node, 0)
}

#[inline]
fn local_in_flow_baseline(node: &WebCore) -> std::ops::ControlFlow<Option<f32>> {
    #[cfg(test)]
    BLOCK_BASELINE_SEARCH_WORK.with(|work| {
        let mut value = work.get(); value[0] += 1; work.set(value);
    });
    // Layout containment prevents descendant baselines from escaping the box.
    if node.has_layout_containment()
        || !matches!(node.style.overflow_x, Overflow::Visible)
        || !matches!(node.style.overflow_y, Overflow::Visible)
    {
        return std::ops::ControlFlow::Break(None);
    }
    if let Some(last_line) = node.layout.line_cache.last() {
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
    child.style.position != Position::Absolute
        && child.style.position != Position::Fixed
        && !matches!(child.used_display(), Display::None)
        && matches!(child.style.float, Float::None)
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
    for child in node.effective_children().iter().rev() {
        if !in_flow_baseline_child(child) { continue; }
        if let Some(b) = find_in_flow_baseline_shallow(child, depth + 1) {
            return Some(b);
        }
    }
    None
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
    let (width, height) = crate::layout::scroll_extents_from_children(
        engine, node, origin.0, origin.1, flow.0, flow.1,
    );
    node.layout.scroll_width = width;
    node.layout.scroll_height = height;
    super::clamp_scroll_offsets(node, scrollport.0, scrollport.1);
}

// ─── Block formatting context layout ─────────────────────────────────────────

#[derive(Clone, Copy)]
pub(super) struct OutsideMarkerPlacement {
    border: Rect,
    line_y: f32,
    line_height: f32,
    rtl: bool,
}

pub(super) fn outside_marker_placement(node: &WebCore, font_px: f32, root_font_px: f32) -> Option<OutsideMarkerPlacement> {
    if node.used_display() != Display::ListItem
        || node.style.list_style_position != ListStylePosition::Outside
    { return None; }
    // Outside markers belong to the principal border box, not the nearest
    // positioned ancestor or an inline static-position slot.
    let (line_y, line_h) = node.layout.line_cache.first()
        .map(|line| (line.y, line.height))
        .unwrap_or((node.layout.content_rect.y,
            node.style.line_height.resolve(font_px, font_px, root_font_px)));
    Some(OutsideMarkerPlacement { border: node.layout.border_rect, line_y,
        line_height: line_h, rtl: node.style.direction == Direction::RTL })
}

impl OutsideMarkerPlacement {
    pub(super) fn place(self, marker: &mut WebCore) -> bool {
        if marker.tag != "::marker" { return false; }
        let x = if self.rtl { self.border.right() }
            else { self.border.x - marker.layout.margin_rect.w };
        let y = self.line_y + (self.line_height - marker.layout.margin_rect.h) / 2.0;
        let dx = x - marker.layout.margin_rect.x;
        let dy = y - marker.layout.margin_rect.y;
        shift_rects(marker, dx, dy);
        true
    }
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
    mut parent_fc: Option<&mut FloatContext>,
) -> f32 {
    let _baselines = BaselineAbsenceScope::enter(engine);
    let auto_scrollbar = super::needs_auto_scrollbar_measurement(engine, node);
    let first_height = layout_block_pass(engine, node, rbox, c, parent_fc.as_deref_mut(), false);
    if auto_scrollbar && node.layout.scroll_height > node.layout.content_rect.h + 0.5 {
        // overflow:auto establishes a BFC, so the first pass did not mutate
        // the parent's float context. Only the child width changes on retry.
        layout_block_pass(engine, node, rbox, c, parent_fc, true)
    } else {
        first_height
    }
}

pub(crate) fn bfc_float_band(
    context: &FloatContext, rbox: &ResolvedBox, constraints: &Constraints,
) -> (f32, f32) {
    let mut left = 0.0;
    let mut right = constraints.available_width;
    context.available_width_in(
        constraints.x - context.origin_x,
        constraints.y + rbox.margin_top - context.origin_y,
        constraints.parent_font_px * 1.2,
        constraints.available_width,
        &mut left, &mut right,
    );
    let width = (right - left).max(0.0);
    // A fully occupied float band is still a valid zero-width interval.
    // Discarding it makes an empty BFC unnecessarily clear the float.
    if width + 0.5 < constraints.available_width {
        (constraints.x + left, width)
    } else { (constraints.x, constraints.available_width) }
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
}

struct BlockFinishState<'a> {
    child_y: f32,
    inline_line_h: f32,
    prev_bottom_group: CollapsedMarginGroup,
    first_child_collapsed: bool,
    first_margin_group: CollapsedMarginGroup,
    last_in_flow_path: Option<BlockChildPath<'a>>,
    block_in_flow_paths: Vec<BlockChildPath<'a>>,
    abs_children: Vec<(BlockChildPath<'a>, usize)>,
    abs_static: BlockStaticPositions,
}

// This phase runs after ordinary child recursion has unwound.
#[inline(never)]
fn finish_block_pass(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: &BlockPassGeometry, fc: &FloatContext, float_count_before: usize,
    is_bfc: bool, can_collapse_bottom: bool, state: BlockFinishState<'_>,
) -> f32 {
    let BlockPassGeometry { containing_w, content_w, content_x, content_y,
        child_content_w, left_gutter, margin_left, margin_right, preferred_h, .. } = *geometry;
    let BlockFinishState { mut child_y, inline_line_h, prev_bottom_group,
        first_child_collapsed, first_margin_group, last_in_flow_path,
        block_in_flow_paths, abs_children, abs_static } = state;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    if !matches!(node.style.writing_mode, WritingMode::HorizontalTB)
        && !block_in_flow_paths.is_empty()
        && node.layout.line_cache.is_empty()
    {
        let rtl_block_flow = matches!(
            node.style.writing_mode,
            WritingMode::VerticalRL | WritingMode::SidewaysRL
        );
        let mut block_cursor = if rtl_block_flow {
            content_x + content_w
        } else {
            content_x
        };
        let mut inline_extent = 0.0f32;
        for path in &block_in_flow_paths {
            let child = grid_child_ref(node, path);
            let child_w = child.layout.margin_rect.w;
            let target_x = if rtl_block_flow {
                block_cursor - child_w
            } else {
                block_cursor
            };
            let target_y = content_y;
            let dx = target_x - child.layout.margin_rect.x;
            let dy = target_y - child.layout.margin_rect.y;
            if dx.abs() > 0.01 || dy.abs() > 0.01 {
                shift_rects(grid_child_mut(node, path), dx, dy);
            }
            if rtl_block_flow {
                block_cursor -= child_w;
            } else {
                block_cursor += child_w;
            }
            let child = grid_child_ref(node, path);
            inline_extent = inline_extent.max(child.layout.margin_rect.h);
        }
        child_y = inline_extent;
    }

    // Flush trailing inline line
    if inline_line_h > 0.0 {
        child_y += inline_line_h;
    }

    let trims_block_start = margin_trim_has(&node.style.margin_trim, "block")
        || margin_trim_has(&node.style.margin_trim, "block-start");
    if trims_block_start {
        if let Some(first_path) = block_in_flow_paths.first() {
            let mt = grid_child_ref(node, first_path)
                .layout
                .resolved_margin_top
                .max(0.0);
            if mt > 0.0 {
                for path in &block_in_flow_paths {
                    shift_rects(grid_child_mut(node, path), 0.0, -mt);
                }
                child_y = (child_y - mt).max(0.0);
            }
        }
    }

    // ─── Parent-last-child bottom margin collapsing ───────────────────────────
    let _last_child_collapsed_bottom = if last_in_flow_path.is_some() {
        if can_collapse_bottom {
            let lcb = prev_bottom_group.value();
            child_y -= lcb;
            lcb
        } else {
            0.0
        }
    } else {
        0.0
    };

    let trims_block_end = margin_trim_has(&node.style.margin_trim, "block")
        || margin_trim_has(&node.style.margin_trim, "block-end");
    if trims_block_end {
        if let Some(last_path) = block_in_flow_paths.last() {
            let mb = grid_child_ref(node, last_path)
                .layout
                .resolved_margin_bottom
                .max(0.0);
            if mb > 0.0 {
                child_y = (child_y - mb).max(0.0);
            }
        }
    }

    let trims_inline_start = margin_trim_has(&node.style.margin_trim, "inline")
        || margin_trim_has(&node.style.margin_trim, "inline-start");
    if trims_inline_start {
        if let Some(first_path) = block_in_flow_paths.first() {
            let first = grid_child_ref(node, first_path);
            if node.style.direction == Direction::RTL {
                let mr = first.layout.resolved_margin_right.max(0.0);
                trim_child_margin_right(grid_child_mut(node, first_path), mr);
            } else {
                let ml = first.layout.resolved_margin_left.max(0.0);
                trim_child_margin_left(grid_child_mut(node, first_path), ml);
            }
        }
    }

    let trims_inline_end = margin_trim_has(&node.style.margin_trim, "inline")
        || margin_trim_has(&node.style.margin_trim, "inline-end");
    if trims_inline_end {
        if let Some(last_path) = block_in_flow_paths.last() {
            let last = grid_child_ref(node, last_path);
            if node.style.direction == Direction::RTL {
                let ml = last.layout.resolved_margin_left.max(0.0);
                trim_child_margin_left(grid_child_mut(node, last_path), ml);
            } else {
                let mr = last.layout.resolved_margin_right.max(0.0);
                trim_child_margin_right(grid_child_mut(node, last_path), mr);
            }
        }
    }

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
    let float_bottom = if is_bfc {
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
    if empty_editing_host {
        let line_h = crate::layout::inline_layout::strut_line_height(
            engine,
            node,
            font_px,
            root_font_px,
            0.0,
        );
        node.layout.line_cache.push(LayoutLine {
            text_start: 0,
            text_length: 0,
            x: content_x
                + if node.style.direction == Direction::RTL {
                    content_w
                } else {
                    0.0
                },
            y: content_y,
            width: 0.0,
            height: line_h,
            ascent: line_h,
            descent: 0.0,
            extra_space_per_word: 0.0,
            text_x_offset: 0.0,
            visual_segments: Vec::new(),
            char_x: Vec::new(),
            has_clamped_continuation: false,
            char_x_key: 0,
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

    let content_h = match preferred_h {
        Some(h) if rbox.ratio_has_content_height_minimum(node) => h.max(natural_h),
        Some(h) => h,
        None => natural_h,
    };

    // Apply min/max-height
    let (min_h, max_h) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    let content_h = content_h.clamp(min_h, max_h);

    if node.style.writing_mode != WritingMode::HorizontalTB && node.layout.line_cache.is_empty() {
        // The inline-start edge of vertical RTL flow is the content bottom.
        // Wait for used height (including min/max and aspect ratio) before mapping.
        for path in &block_in_flow_paths {
            let child = grid_child_ref(node, path);
            let target_y = content_y
                + if inline_start_side(node.style.writing_mode, node.style.direction)
                    == PhysicalSide::Bottom
                {
                    content_h - child.layout.margin_rect.h
                } else {
                    0.0
                };
            let dy = target_y - child.layout.margin_rect.y;
            if dy.abs() > 0.01 {
                shift_rects(grid_child_mut(node, path), 0.0, dy);
            }
            let child_font_px = grid_child_ref(node, path)
                .style
                .font_size_px(font_px, root_font_px);
            apply_relative_offset(
                engine,
                grid_child_mut(node, path),
                child_font_px,
                child_content_w,
                root_font_px,
            );
        }
    }

    align_flow_content(node, natural_h, content_h);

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

    // ─── Absolute/fixed children ──────────────────────────────────────────────
    // Use the padding box as the containing block for positioned children
    // (CSS: containing block for absolutely positioned elements is the padding box
    //  of the nearest positioned ancestor).
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        node.layout.padding_rect
    } else {
        engine.pos_cb.get()
    };
    for (index, (path, dom_idx)) in abs_children.iter().enumerate() {
        let (sx, sy) = abs_static.get(static_position_slot(index, *dom_idx));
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
        // Only force-shift to containing block origin when we have NO static position info.
        // When static position is available, layout_positioned_static already placed it correctly.
        if sx.is_none() && sy.is_none() {
            let child = grid_child_mut(node, path);
            let all_auto = child.style.left.is_auto()
                && child.style.right.is_auto()
                && child.style.top.is_auto()
                && child.style.bottom.is_auto();
            if all_auto && matches!(child.style.position, Position::Absolute) {
                let dx = containing_rect.x - child.layout.border_rect.x;
                let dy = containing_rect.y - child.layout.border_rect.y;
                if dx != 0.0 || dy != 0.0 {
                    crate::layout::shift_rects(child, dx, dy);
                }
            }
        }
    }

    // Positioned children must be in this pass's coordinates before their
    // bounds contribute to the local scroll extent (including temporary origins).
    // ─── Scroll extent ────────────────────────────────────────────────────────
    let flow_scroll_w = node
        .layout
        .line_cache
        .iter()
        .map(|line| line.x + line.width - content_x)
        .fold(child_content_w, f32::max);
    let flow_scroll_h = child_y.max(float_bottom).max(inline_bottom).max(content_h);
    finish_scroll_extents(engine, node, (content_x, content_y),
        (child_content_w, content_h), (flow_scroll_w, flow_scroll_h));

    // ─── Collapsed margins (pass-through to parent) ───────────────────────────
    let mut top_group = CollapsedMarginGroup::from_margin(rbox.margin_top);
    let mut bottom_group = CollapsedMarginGroup::from_margin(rbox.margin_bottom);

    if !is_bfc && is_empty_block(node, rbox) {
        // Empty descendants do not separate the parent's adjoining margins.
        let mut own = top_group;
        for path in &block_in_flow_paths {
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

    node.layout.layout_dirty = false;
    node.layout.last_containing_width = containing_w;
    node.layout.escaping_float_count = if is_bfc {
        0
    } else {
        fc.floats.len().saturating_sub(float_count_before)
    };

    node.layout.margin_rect.h
}

// Resolve the pass geometry without keeping sizing temporaries across recursion.
#[inline(never)]
fn prepare_block_geometry(
    engine: &LayoutEngine, node: &WebCore, rbox: &ResolvedBox, c: &Constraints,
    parent_fc: Option<&FloatContext>, is_bfc: bool, auto_scrollbar_present: bool,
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
    if is_bfc && matches!(node.style.float, Float::None) && rbox.content_width.is_none() {
        if let Some(fc) = parent_fc.as_ref() {
            (x, containing_w) = bfc_float_band(fc, rbox, c);
        }
    }

    // Reuse only this immutable sizing interval, never the mutable child pass.
    // Single-keyword and definite sizing avoid the eligibility subtree walk.
    let intrinsic_minimum = node.style.min_width.intrinsic().is_some();
    let intrinsic_maximum = node.style.max_width.intrinsic().is_some();
    let repeated_intrinsic_width = (intrinsic_minimum && intrinsic_maximum)
        || (rbox.content_width.is_none() && node.style.width.intrinsic().is_some()
            && (intrinsic_minimum || intrinsic_maximum));
    #[cfg(test)]
    let repeated_intrinsic_width = repeated_intrinsic_width
        && !BLOCK_REPEAT_WIDTH_MEASUREMENTS.with(|flag| flag.get());
    let width_measurements = repeated_intrinsic_width
        .then(|| engine.intrinsic_measurement_memo.begin(engine, node));
    // These single-bound keywords do not consume the fallback available size.
    // Keep callback-bearing engines on the old evaluation path.
    let keyword_replaces_fallback = matches!(node.style.width.intrinsic(),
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
                    if matches!(node.style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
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
        .width
        .intrinsic()
        .filter(|_| rbox.content_width.is_none())
    {
        Some(kind) => {
            engine.intrinsic_width(&kind, node, raw_w, font_px, root_font_px, containing_w)
        }
        None => raw_w,
    };

    // Apply min/max-width constraints, converting from border-box to content-box when needed.
    // CSS: with box-sizing:border-box, min/max-width refer to the border box, not the content box.
    let bb_extra = if node.style.box_sizing == crate::types::BoxSizing::BorderBox {
        rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
    } else {
        0.0
    };
    // The available width an intrinsic keyword on min-/max-width measures
    // against. A keyword names a CONTENT size directly, so `box-sizing` has
    // nothing to convert and `bb_extra` does not apply to it.
    let avail_w = (containing_w - rbox.h_space()).max(0.0);
    let min_w = match engine.res_len_sizing(
        &node.style.min_width,
        node,
        avail_w,
        font_px,
        containing_w,
        root_font_px,
    ) {
        Some(v) => v,
        None => {
            let v = engine.res_len(&node.style.min_width, font_px, containing_w, root_font_px);
            (v - bb_extra).max(0.0)
        }
    };
    let max_w = match engine.res_len_sizing(
        &node.style.max_width,
        node,
        avail_w,
        font_px,
        containing_w,
        root_font_px,
    ) {
        Some(v) => v,
        None if node.style.max_width.is_none() || node.style.max_width.is_auto() => f32::MAX,
        None => {
            let v = engine.res_len(&node.style.max_width, font_px, containing_w, root_font_px);
            (v - bb_extra).max(0.0)
        }
    };
    let max_w = max_w.max(min_w);
    let content_w = raw_w.max(min_w).min(max_w);
    drop(width_measurements);

    // A definite inline size transfers through the preferred ratio before
    // descendants resolve percentage heights. The ratio uses the sizing box.
    let preferred_h = rbox.preferred_content_height(&node.style, content_w);
    let (min_h, max_h) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    let preferred_h = preferred_h.map(|height| height.clamp(min_h, max_h));
    let child_h = if node.used_display() == Display::Inline || node.tag == "anonymous-block" {
        c.available_height
    } else {
        preferred_h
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

    // Auto margin centering (CSS 2.1 §10.3.3 / css-sizing): resolve after
    // min/max-width clamping so `width:auto; max-width:...; margin:0 auto`
    // centers the clamped box instead of sticking to inline-start.
    // CSS 2.1 §10.3.3 applies only to block-level non-replaced elements in normal flow.
    // Floats are out of normal flow; their auto horizontal margins compute to 0
    // (CSS 2.1 §10.3.5). Bootstrap/Visual Composer columns commonly combine
    // `float:left`, percentage widths, and inherited `margin:auto`, and those
    // columns must still sit side-by-side.
    // For inline-level elements (inline-block, inline-flex, etc.), auto margins evaluate to 0 (CSS 2.1 §10.3.10).
    let left_is_auto = node.style.margin_left.is_auto();
    let right_is_auto = node.style.margin_right.is_auto();
    let is_block_box = node.style.is_block_level()
        && !matches!(
            node.used_display(),
            Display::InlineBlock | Display::Inline | Display::InlineFlex | Display::InlineGrid
        );
    let is_normal_flow_block = is_block_box && matches!(node.style.float, Float::None);
    let (margin_left, margin_right) = if is_normal_flow_block && (left_is_auto || right_is_auto) {
        let non_margin_space = rbox.border_left
            + rbox.padding_left
            + content_w
            + rbox.padding_right
            + rbox.border_right;
        let available = (containing_w - non_margin_space).max(0.0);
        if !node.style.width.is_auto() || available > 0.0 {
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
    } else if !matches!(node.style.float, Float::None) {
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
        child_content_w, left_gutter, margin_left, margin_right, preferred_h, child_h }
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
    let BlockPassGeometry { child_h, child_content_w, content_x, content_y, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let child_c = |available_width: f32, cx: f32, cy: f32| match child_h {
        Some(h) => Constraints::with_height(available_width, h, cx, cy, font_px, root_font_px),
        None => Constraints::new(available_width, cx, cy, font_px, root_font_px),
    };
    let natural_constraints = child_c(child_content_w, content_x, content_y + float_child_y);
    if let Some(prepared) = prepare_float_constraints(engine, grid_child_ref(node, path), &natural_constraints) {
        engine.layout_box(grid_child_mut(node, path), &prepared);
    } else {
        // Layout float to get natural size
        engine.layout_box(grid_child_mut(node, path), &natural_constraints);
        // Tables already shrink using their column widths and border spacing.
        if grid_child_ref(node, path).style.width.is_auto()
            && !grid_child_ref(node, path).skips_contents()
            && grid_child_ref(node, path).style.display != Display::Table
        {
            // A laid-out line omits nested floats and may already be
            // wrapped. It cannot substitute for preferred intrinsic sizes.
            if let Some(shrink_c) = float_shrink_constraints_after_layout(
                engine, grid_child_ref(node, path), &natural_constraints,
            ) {
                engine.layout_box(grid_child_mut(node, path), &shrink_c);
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
    let placed = fc.place_float_in(
        engine,
        ch.style.font_size_px(font_px, root_font_px),
        local_x,
        content_y + float_child_y - fc.origin_y,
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
        grid_child_ref(node, path).style.position,
        Position::Relative | Position::Sticky
    ) {
        let rel_font_px = grid_child_ref(node, path)
            .style
            .font_size_px(font_px, root_font_px);
        apply_relative_offset(
            engine,
            grid_child_mut(node, path),
            rel_font_px,
            child_content_w,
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
    let BlockPassGeometry { child_h, child_content_w, content_x, content_y, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let child_c = |available_width: f32, cx: f32, cy: f32| match child_h {
        Some(h) => Constraints::with_height(available_width, h, cx, cy, font_px, root_font_px),
        None => Constraints::new(available_width, cx, cy, font_px, root_font_px),
    };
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
        if ch.style.width.is_auto()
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
            propagate_text_decoration_to_inline_runs(grid_child_mut(node, path), parent);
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
            // anonymous line's strut descent below them.
            let line_min = crate::layout::inline_layout::strut_line_height(
                engine,
                node,
                font_px,
                root_font_px,
                child_mh,
            );
            if line_min > inline_line_h {
                inline_line_h = line_min;
            }
        }

        if matches!(
            grid_child_ref(node, path).style.position,
            Position::Relative | Position::Sticky
        ) {
            let rel_font_px = grid_child_ref(node, path)
                .style
                .font_size_px(font_px, root_font_px);
            apply_relative_offset(
                engine,
                grid_child_mut(node, path),
                rel_font_px,
                child_content_w,
                root_font_px,
            );
        }
    }
    (child_y, inline_x, inline_line_start_x, inline_line_h)
}
#[inline(never)]
fn position_laid_out_block_child(
    engine: &LayoutEngine, node: &mut WebCore, path: &[usize], c: &Constraints,
    geometry: &BlockPassGeometry, fc: &FloatContext, mut child_y: f32,
    prev_bottom_group: CollapsedMarginGroup, parent_top_adjoins: bool,
) -> (f32, AdjoiningBlockPlacement) {
    let BlockPassGeometry { child_content_w, content_x, content_y, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let ch = grid_child_ref(node, path);
    let placement = adjoining_block_placement(ch, child_y, prev_bottom_group, parent_top_adjoins);
    let collapses_through = placement.through;
    let child_bottom_group = placement.bottom;
    let flow_y = placement.flow_y;
    // A collapsed-through box has a physical edge as if it had a bottom
    // border; its own bottom margin affects following flow, not that edge.
    let physical_y = placement.physical_y;
    child_y = physical_y;

    let ch = grid_child_ref(node, path);
    let child_h = ch.layout.margin_rect.h;
    let child_outer_w = ch.layout.margin_rect.w;
    let mut left_edge = 0.0f32;
    let mut right_edge = child_content_w;
    let child_is_bfc = establishes_bfc(&ch.style);
    if child_is_bfc {
        let local_x = content_x - fc.origin_x;
        let mut placement_y = content_y + child_y;
        loop {
            let next_clear = fc.available_width_in_with_next_clear(
                local_x,
                placement_y - fc.origin_y,
                child_h,
                child_content_w,
                placement_y - fc.origin_y + 0.001,
                &mut left_edge,
                &mut right_edge,
            );
            let constrained = left_edge > 0.0 || right_edge < child_content_w;
            if !constrained || child_outer_w <= right_edge - left_edge + 0.5 {
                break;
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
    let flow_left_edge = if node.style.direction == Direction::RTL
        && !ch.style.margin_left.is_auto()
        && !ch.style.margin_right.is_auto()
    {
        right_edge - child_outer_w
    } else {
        left_edge
    };
    let table_auto_margin_left = if ch.used_display() == Display::Table
        && (ch.style.margin_left.is_auto() || ch.style.margin_right.is_auto())
    {
        let free = (right_edge - left_edge - ch.layout.border_rect.w).max(0.0);
        if ch.style.margin_left.is_auto() && ch.style.margin_right.is_auto() {
            free / 2.0
        } else if ch.style.margin_left.is_auto() {
            (free - child_margin_right).max(0.0)
        } else {
            child_margin_left
        }
    } else {
        child_margin_left
    };
    let cx = content_x
        + flow_left_edge
        + table_auto_margin_left
        + child_rbox_copy.border_left
        + child_rbox_copy.padding_left;
    let cy = content_y + child_y + child_border_top + child_pad_top;
    let ch = grid_child_ref(node, path);
    let dx = cx - ch.layout.content_rect.x;
    let dy = cy - ch.layout.content_rect.y;
    shift_rects(grid_child_mut(node, path), dx, dy);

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
        grid_child_ref(node, path).style.position,
        Position::Relative | Position::Sticky
    ) {
        let rel_font_px = grid_child_ref(node, path)
            .style
            .font_size_px(font_px, root_font_px);
        apply_relative_offset(
            engine,
            grid_child_mut(node, path),
            rel_font_px,
            child_content_w,
            root_font_px,
        );
    }
    (child_y, placement)
}
#[inline(never)]
fn layout_block_columns(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    geometry: &BlockPassGeometry, abs_children: &[(BlockChildPath<'_>, usize)],
) -> f32 {
    let BlockPassGeometry { containing_w, content_w, content_x, content_y,
        child_content_w, left_gutter, margin_left, margin_right, .. } = *geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let (min_h, max_h) = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    let column_height_limit = rbox.content_height.map(|height| height.clamp(min_h, max_h))
        .or_else(|| max_h.is_finite().then_some(max_h));
    let col_h = layout_columns(
        engine,
        node,
        column_height_limit,
        content_x,
        content_y,
        child_content_w,
        font_px,
        root_font_px,
    );
    let content_h = match rbox.content_height {
        Some(h) => h,
        None => col_h,
    };
    let content_h = content_h.clamp(min_h, max_h);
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
        node.layout.padding_rect
    } else {
        engine.pos_cb.get()
    };
    for (path, _) in abs_children {
        let child = grid_child_mut(node, path);
        layout_positioned(engine, child, containing_rect, font_px, root_font_px);
    }
    finish_scroll_extents(engine, node, (content_x, content_y),
        (child_content_w, content_h), (child_content_w, col_h.max(content_h)));
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = containing_w;
    node.layout.last_containing_height = c.available_height;
    node.layout.escaping_float_count = 0;
    node.layout.margin_rect.h
}
fn layout_block_pass(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    parent_fc: Option<&mut FloatContext>,
    auto_scrollbar_present: bool,
) -> f32 {
    let is_bfc = c.force_independent_formatting_context || establishes_bfc(&node.style);
    let decorating_style = text_decoration_source(engine, &node.style, c.parent_font_px);
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    let geometry = prepare_block_geometry(engine, node, rbox, c,
        parent_fc.as_deref(), is_bfc, auto_scrollbar_present);
    let BlockPassGeometry { containing_w, content_w, content_x, content_y,
        child_content_w, left_gutter, margin_left, margin_right, preferred_h, child_h } = geometry;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let child_c = |available_width: f32, cx: f32, cy: f32| match child_h {
        Some(h) => Constraints::with_height(available_width, h, cx, cy, font_px, root_font_px),
        None => Constraints::new(available_width, cx, cy, font_px, root_font_px),
    };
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
    let mut abs_children: Vec<(BlockChildPath<'_>, usize)> = Vec::new(); // (path, dom_index)
    for (idx, path) in eff_children.iter().enumerate() {
        let child = grid_child_ref(node, &path);
        if matches!(child.style.position, Position::Absolute | Position::Fixed) {
            abs_children.push((path, idx));
        }
    }

    // ─── Float context ────────────────────────────────────────────────────────
    // BFC roots always get their own float context so that their floated children
    // are contained within them (CSS §9.4.1).  Non-BFC blocks share the parent's
    // float context so floats can escape and affect ancestor layout.
    let mut fc_owned;
    let fc = if is_bfc {
        fc_owned = FloatContext::default();
        fc_owned.origin_x = content_x;
        fc_owned.origin_y = content_y;
        &mut fc_owned
    } else if let Some(f) = parent_fc {
        f
    } else {
        fc_owned = FloatContext::default();
        fc_owned.origin_x = content_x;
        fc_owned.origin_y = content_y;
        &mut fc_owned
    };
    let float_count_before = fc.floats.len();

    // ─── Multi-column layout (early return path) ──────────────────────────────
    if establishes_column_context(&node.style) && !node.effective_children().is_empty() {
        return layout_block_columns(engine, node, rbox, c, &geometry, &abs_children);
    }

    // ─── Main block children loop ─────────────────────────────────────────────
    let mut child_y = 0.0f32;
    let mut prev_bottom_group = CollapsedMarginGroup::default();
    let mut is_first_in_flow = true;
    let mut first_child_collapsed = false;
    let mut first_margin_group = CollapsedMarginGroup::default();
    let mut last_in_flow_path: Option<BlockChildPath<'_>> = None;
    let mut block_in_flow_paths: Vec<BlockChildPath<'_>> = Vec::new();
    // If the parent passed a float context with floats, children need to
    // receive it so their inline content wraps around those floats.
    let mut seen_float = !is_bfc && !fc.floats.is_empty();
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

    for (eff_idx, child_path) in eff_children.iter().enumerate() {
        let path: &[usize] = &child_path;
        // Advance by the collected DOM order even for hidden/inert children.
        // Captures and final positioned layout must use the same dense rank.
        let static_index = abs_children.get(next_absolute_index)
            .filter(|(_, dom_index)| *dom_index == eff_idx)
            .map(|_| {
                let index = next_absolute_index;
                next_absolute_index += 1;
                index
            });
        let ch = grid_child_ref(node, path);
        let child_display = ch.used_display();
        let child_float = ch.style.float;
        let child_clear = ch.style.clear;
        let child_position = ch.style.position;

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
            // Record absolute document-space static position for this abs child.
            // content_x/content_y are already in document space; inline_x/child_y
            // are relative to that content origin.
            let sy = content_y + child_y;
            let sx = if node.style.direction == Direction::RTL {
                None
            } else {
                Some(content_x + inline_x.max(inline_line_start_x))
            };
            if let Some(index) = static_index {
                abs_static.capture(static_position_slot(index, eff_idx), sx, sy);
            }
            // Also store on the node itself for deeply nested abs elements whose
            // containing block is an ancestor further up the tree.
            let child = grid_child_mut(node, path);
            child.layout.abs_static_x = sx;
            child.layout.abs_static_x_is_right_edge = false;
            child.layout.abs_static_y = Some(sy);
            continue;
        }

        // A cleared float moves itself below earlier floats without advancing
        // the normal-flow cursor used by following siblings.
        let mut float_child_y = child_y;
        match child_clear {
            Clear::None => {}
            clear => {
                let cleared_y = fc.clear_y(content_y + child_y - fc.origin_y, clear)
                    - (content_y - fc.origin_y);
                if matches!(child_float, Float::None) {
                    child_y = cleared_y;
                    prev_bottom_group = CollapsedMarginGroup::default();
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

        if !matches!(child_float, Float::None) {
            seen_float = true;
            (inline_x, inline_line_start_x) = layout_float_child(
                engine, node, path, c, &geometry, fc, child_float, float_child_y,
                inline_x, inline_line_start_x, &inline_line_paths,
            );
            continue;
        }

        if child_is_block_flow {
            // Progressive layout: defer children below the viewport cutoff
            let cutoff = engine.progressive_cutoff;
            if cutoff > 0.0 && (content_y + child_y) > cutoff {
                // Give deferred child a zero-height placeholder
                let child = grid_child_mut(node, path);
                child.layout.content_rect =
                    crate::types::Rect::new(content_x, content_y + child_y, child_content_w, 0.0);
                child.layout.padding_rect = child.layout.content_rect;
                child.layout.border_rect = child.layout.content_rect;
                child.layout.margin_rect = child.layout.content_rect;
                child.layout.layout_dirty = true; // will be laid out in remainder pass
                continue;
            }

            let child = grid_child_ref(node, path);
            // Both containing dimensions must match: percentage-height children
            // need layout when a flex stretch establishes their height.
            // Just reposition them at the current child_y.
            let can_skip = !child.layout.layout_dirty
                && !child.has_dirty_descendant
                && !child.has_dirty_layout_descendant
                && child.layout.escaping_float_count == 0
                && child.layout.last_containing_width > 0.0
                && (child.layout.last_containing_width - child_content_w).abs() < 0.01
                && super::same_containing_height(child.layout.last_containing_height, child_h)
                && child.layout.margin_rect.h > 0.0;
            if can_skip {
                // Reposition only — keep cached geometry
                let child = grid_child_mut(node, path);
                let dx = content_x - child.layout.margin_rect.x;
                let dy = (content_y + child_y) - child.layout.margin_rect.y;
                if dx.abs() > 0.01 || dy.abs() > 0.01 {
                    crate::layout::shift_rects(child, dx, dy);
                }
            } else {
                let child_is_bfc_pre = establishes_bfc(&grid_child_ref(node, path).style);
                // A child that does NOT establish a BFC shares this one, and
                // that matters before any float has been seen: the floats
                // INSIDE it belong to our context, so later siblings avoid them
                // too. Gating on `seen_float` meant the first such child built
                // its own context and its floats vanished from the parent's
                // list — a float overflowing an `overflow: visible` block
                // stopped affecting everything after it.
                if child_is_bfc_pre {
                    engine.layout_box_with_fc(
                        grid_child_mut(node, path),
                        &child_c(child_content_w, content_x, content_y + child_y),
                        Some(&mut *fc),
                    );
                } else {
                    engine.layout_box_with_fc(
                        grid_child_mut(node, path),
                        &child_c(child_content_w, content_x, content_y + child_y),
                        Some(&mut *fc),
                    );
                }
            }

            if let Some(parent) = decorating_style.as_ref() {
                propagate_text_decoration_to_inline_runs(grid_child_mut(node, path), parent);
            }

            let parent_top_adjoins = is_first_in_flow && can_collapse_top && !seen_float;
            let (next_y, placement) = position_laid_out_block_child(
                engine, node, path, c, &geometry, fc, child_y, prev_bottom_group, parent_top_adjoins,
            );
            if parent_top_adjoins {
                first_child_collapsed = true;
                first_margin_group = first_margin_group.adjoining(placement.top);
            } else {
                is_first_in_flow = false;
            }
            child_y = next_y;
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
        }
    }

    finish_block_pass(engine, node, rbox, c, &geometry, fc, float_count_before,
        is_bfc, can_collapse_bottom, BlockFinishState {
            child_y, inline_line_h, prev_bottom_group, first_child_collapsed,
            first_margin_group, last_in_flow_path, block_in_flow_paths,
            abs_children, abs_static,
        })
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
        &node.style.padding_left, &node.style.padding_right,
        &node.style.padding_top, &node.style.padding_bottom,
        &node.style.margin_left, &node.style.margin_right,
        &node.style.margin_top, &node.style.margin_bottom,
    ].iter().any(|length| !matches!(length, CssLength::Px(value) if *value == 0.0))
        || [
            (node.style.border_left_style, &node.style.border_left_width),
            (node.style.border_right_style, &node.style.border_right_width),
            (node.style.border_top_style, &node.style.border_top_width),
            (node.style.border_bottom_style, &node.style.border_bottom_width),
        ].iter().any(|(style, length)| {
            !matches!(style, BorderStyle::None | BorderStyle::Hidden)
                && !matches!(length, CssLength::Px(value) if *value == 0.0)
        })
        || node.style.background_color.a > 0
        || !node.style.background_image_url.is_empty()
        || node.has_background_image(None);
    !has_box_decoration
}

// ─── Multi-column layout ──────────────────────────────────────────────────────

/// Returns true if this element establishes a multi-column container.
pub fn establishes_column_context(style: &ComputedStyle) -> bool {
    style.column_count.is_some() || !style.column_width.is_auto()
}

/// A child that takes part in column flow.
fn in_column_flow(c: &WebCore) -> bool {
    !matches!(c.used_display(), Display::None)
        && !matches!(c.style.position, Position::Absolute | Position::Fixed)
        && !(c.tag == "#text" && c.text.chars().all(|ch| ch.is_ascii_whitespace()))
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
        if !child.style.width.is_auto() || !child.style.height.is_auto() {
            return path;
        }
        if child.style.break_inside.avoids_column() {
            return path;
        }
        if child.style.column_span_all {
            return path;
        }
        path.push(i);
        cur = child;
    }
    path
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
        || node.style.position != Position::Static
        || node.style.writing_mode != WritingMode::HorizontalTB
        || node.style.container_type != ContainerType::Normal
        || node.style.contain_layout || node.has_width_containment() || node.has_height_containment()
        || !matches!(node.style.anchor_name.as_str(), "" | "none")
        || node.style.overflow_x != Overflow::Visible || node.style.overflow_y != Overflow::Visible
        || node.is_atomic_inline_replaced()
        || establishes_column_context(&node.style)
        || node.style.before_style.is_some() || node.style.after_style.is_some()
        || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
    { return false; }
    node.effective_children().iter().all(|child|
        spanner_has_independent_layout_inputs(child, depth + 1))
}

/// Lay out node's children in a multi-column arrangement.
/// Returns the total content height.
pub fn layout_columns(
    engine: &LayoutEngine,
    node: &mut WebCore,
    height_limit: Option<f32>,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    // 1. Determine column gap
    let gap = if !node.style.column_gap.is_auto() {
        engine.res_len(&node.style.column_gap, font_px, content_w, root_font_px)
    } else {
        font_px // Default gap is 1em
    };

    // 2. Determine column count
    let col_count_from_width = if !node.style.column_width.is_auto() {
        let cw = engine.res_len(&node.style.column_width, font_px, content_w, root_font_px);
        if cw > 0.0 {
            ((content_w + gap) / (cw + gap)).floor().max(1.0) as u32
        } else {
            1
        }
    } else {
        u32::MAX
    };

    let n_cols = match node.style.column_count {
        Some(c) if c > 0 => {
            let c = c as u32;
            if !node.style.column_width.is_auto() {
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

    // 4. First-pass layout to get child heights (with span-all flag)
    let path = distribution_path(node);
    // Callback-bearing engines retain the original observable sequence.
    let elide_spanner_measurements = n_cols > 1 && engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let elide_spanner_measurements = elide_spanner_measurements
        && !BLOCK_MULTICOL_MEASURE_SPANNERS.with(|flag| flag.get());
    let mut child_heights: Vec<(f32, bool, bool, bool)> = Vec::new();
    {
        let target = child_at_mut(node, &path);
        for child in target.effective_children_mut().iter_mut() {
            if multicol_collapsed_whitespace(child) {
                clear_layout_subtree(child);
                continue;
            }
            if matches!(child.used_display(), Display::None) {
                clear_layout_subtree(child);
                continue;
            }
            if matches!(child.style.position, Position::Absolute | Position::Fixed) {
                continue;
            }
            // Balancing excludes spanners, and final placement measures their
            // full-width height. No provisional column-width geometry is used.
            let h = if child.style.column_span_all && elide_spanner_measurements
                && spanner_has_independent_layout_inputs(child, 0)
            {
                0.0
            } else {
                #[cfg(test)]
                if child.style.column_span_all {
                    BLOCK_MULTICOL_SPANNER_MEASUREMENTS.with(|calls| calls.set(calls.get() + 1));
                }
                engine.layout_box(child,
                    &Constraints::new(col_w, content_x, content_y, font_px, root_font_px))
            };
            child_heights.push((
                h,
                child.style.column_span_all,
                child.style.break_before.forces_column(),
                child.style.break_after.forces_column(),
            ));
        }
    }

    // 5. Distribute children into columns
    // A spanner ends a separately balanced column row, even with column-fill:
    // auto. Search measured atomic items, not repeated layout passes.
    let mut row_budgets = vec![f32::MAX; child_heights.len()];
    let mut start = 0;
    while start < child_heights.len() {
        let end = (start..child_heights.len())
            .find(|&i| child_heights[i].1)
            .unwrap_or(child_heights.len());
        let balanced = node.style.column_fill || end < child_heights.len();
        let budget = if balanced {
            balanced_column_height(&child_heights[start..end], n_cols as usize)
                .min(height_limit.unwrap_or(f32::MAX))
        } else {
            height_limit.unwrap_or(f32::MAX)
        };
        row_budgets[start..end].fill(budget);
        start = end + 1;
    }

    let mut col_idx = 0usize;
    let mut col_cursor: Vec<f32> = vec![0.0];
    let mut in_flow_idx = 0usize;
    let mut pending_column_break = false;
    let mut consumed_row_height = 0.0f32;
    // Tracks the y-offset added by column-span:all elements
    let mut span_all_y_offset = 0.0f32;
    let rtl = node.style.direction == Direction::RTL;

    let target = child_at_mut(node, &path);
    let children = target.effective_children_mut();
    for i in 0..children.len() {
        if multicol_collapsed_whitespace(&children[i]) {
            continue;
        }
        if matches!(children[i].used_display(), Display::None) {
            clear_layout_subtree(&mut children[i]);
            continue;
        }
        if matches!(
            children[i].style.position,
            Position::Absolute | Position::Fixed
        ) {
            continue;
        }

        let (child_h, _, _, _) = child_heights[in_flow_idx];
        let target_col_h = row_budgets[in_flow_idx];
        in_flow_idx += 1;

        // column-span: all — lay out across full width, then resume all columns below it
        if children[i].style.column_span_all {
            let max_col_y = col_cursor.iter().cloned().fold(0.0f32, f32::max)
                .max(consumed_row_height);
            let span_y = content_y + span_all_y_offset + max_col_y;
            // Re-layout at full content_w to get correct height (first pass used col_w)
            let actual_span_h = engine.layout_box(
                &mut children[i],
                &Constraints::new(content_w, content_x, span_y, font_px, root_font_px),
            );
            span_all_y_offset += max_col_y + actual_span_h;
            col_cursor.clear();
            col_cursor.push(0.0);
            col_idx = 0;
            pending_column_break = false;
            consumed_row_height = 0.0;
            continue;
        }

        // css-break-3 §3: a forced break moves to the next column whether or
        // not the current one is full. `avoid` is advisory and ignored here.
        let forced = children[i].style.break_before.forces_column();
        // A column that has received nothing yet cannot be "too full" — the
        // check ran before anything was placed, so one item taller than the
        // average skipped its whole column and piled the rest into the last.
        let overflows = col_cursor[col_idx] > 0.0 && col_cursor[col_idx] + child_h > target_col_h;
        if overflows {
            consumed_row_height = consumed_row_height.max(target_col_h);
        }
        if forced || pending_column_break || overflows {
            col_idx += 1;
            // Continuous media creates overflow columns beyond column-count.
            // Storage grows only when an actual child advances the flow.
            if col_idx == col_cursor.len() {
                col_cursor.push(0.0);
            }
        }

        let advance = col_idx as f32 * (col_w + gap);
        let col_x = if rtl {
            content_x + content_w - col_w - advance
        } else {
            content_x + advance
        };
        let col_y = content_y + span_all_y_offset + col_cursor[col_idx];

        // Re-layout child at its column position
        engine.layout_box(
            &mut children[i],
            &Constraints::new(col_w, col_x, col_y, font_px, root_font_px),
        );

        if let Some(max_col_h) = height_limit {
            if children[i].layout.border_rect.h > max_col_h {
                let diff = children[i].layout.border_rect.h - max_col_h;
                children[i].layout.border_rect.h = max_col_h;
                children[i].layout.content_rect.h =
                    (children[i].layout.content_rect.h - diff).max(0.0);
                children[i].layout.padding_rect.h =
                    (children[i].layout.padding_rect.h - diff).max(0.0);
                children[i].layout.margin_rect.h =
                    (children[i].layout.margin_rect.h - diff).max(0.0);
            }
        }

        col_cursor[col_idx] += children[i].layout.margin_rect.h;

        let forced_after = children[i].style.break_after.forces_column();
        pending_column_break = forced_after;
    }

    let max_col_y = col_cursor.iter().cloned().fold(0.0f32, f32::max)
        .max(consumed_row_height);
    let total_h = span_all_y_offset + max_col_y;

    // The wrappers this saw through are still real boxes. Give each the
    // container's content area so painting and hit-testing do not read the
    // stale single-column geometry from the first pass.
    let span = Rect::new(content_x, content_y, content_w, total_h);
    let mut cur: &mut WebCore = node;
    for &i in &path {
        let tmp = cur;
        cur = &mut tmp.effective_children_mut()[i];
        cur.layout.content_rect = span;
        cur.layout.padding_rect = span;
        cur.layout.border_rect = span;
        cur.layout.margin_rect = span;
    }
    total_h
}

/// Minimum fitting height for the current atomic-child fragmentation model.
/// The feasible upper bound is retained throughout the search, avoiding a
/// rounded-down budget that would move an extra item into the final column.
fn balanced_column_height(items: &[(f32, bool, bool, bool)], columns: usize) -> f32 {
    let (mut upper, mut lower) = balanced_column_bounds(items, columns);
    if columns <= 1 || !upper.is_finite() {
        return upper;
    }
    let fits = |height: f32| {
        #[cfg(test)]
        multicol_bounds_tests::record_trial();
        let mut column = 0;
        let mut used = 0.0;
        let mut break_after = false;
        for &(h, _, before, after) in items {
            #[cfg(test)]
            multicol_bounds_tests::record_trial_item();
            if before || break_after || (used > 0.0 && used + h > height) {
                column += 1;
                used = 0.0;
            }
            if column >= columns {
                return false;
            }
            used += h;
            break_after = after;
        }
        true
    };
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
                    let mut style = ComputedStyle::default(); style.font_family = "Later Column Fixture, Rune Cache Fixture".into();
                    metrics.push(engine.measure_text_for_style("Neutral words ffi", 16.0, &style).to_bits());
                }
                assert_ne!(metrics[0], metrics[1], "actual font arrival must change metrics");
            } } }
        } }
    }
}

fn multicol_collapsed_whitespace(node: &WebCore) -> bool {
    node.is_text_node()
        && node
            .text
            .chars()
            .all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'))
        && matches!(
            node.style.white_space,
            WhiteSpace::Normal | WhiteSpace::Nowrap
        )
}

fn is_in_flow_block(c: &WebCore) -> bool {
    !matches!(c.used_display(), Display::None)
        && matches!(c.style.float, Float::None)
        && matches!(
            c.style.position,
            Position::Static | Position::Relative | Position::Sticky
        )
        && (c.style.is_block_level() || super::inline_layout::wraps_only_block_flow(c))
}

fn is_in_flow_inline(c: &WebCore) -> bool {
    !matches!(c.used_display(), Display::None)
        && matches!(c.style.float, Float::None)
        && matches!(
            c.style.position,
            Position::Static | Position::Relative | Position::Sticky
        )
        && (c.style.is_inline_level() || c.is_text_node())
        && !super::inline_layout::wraps_only_block_flow(c)
}

fn has_renderable_content(anon: &WebCore) -> bool {
    anon.children
        .iter()
        .any(|c| !c.is_text_node() || !c.text.chars().all(|ch| ch.is_ascii_whitespace()))
}

fn make_anonymous_block(parent: &WebCore) -> WebCore {
    let mut anon = WebCore::new("anonymous-block");
    // CSS 2.1 anonymous boxes inherit inherited properties only; all other
    // properties have their initial values, not the parent's decorations/content.
    let mut style = ComputedStyle::default();
    style.inherit_from(&parent.style);
    style.display = Display::Block;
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
    while node.effective_children().iter().any(|c| c.tag == "anonymous-block") {
        // The removed fragment owned the inline layout. Its parent cannot
        // reuse geometry until that text layout has been reconstructed.
        node.layout.layout_dirty = true;
        let old_children = std::mem::take(node.effective_children_mut());
        for child in old_children {
            if child.tag == "anonymous-block" {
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
    is_in_flow_inline(child) && !(child.is_text_node() && child.text.chars().all(|ch| {
        #[cfg(test)]
        BLOCK_MIXED_WHITESPACE_INSPECTIONS.with(|count| count.set(count.get() + 1));
        ch.is_ascii_whitespace()
    }))
}

#[cfg(test)]
fn original_mixed_guard(node: &WebCore) -> bool {
    node.effective_children().iter().any(|child| {
        mixed_guard_visit(); child.tag == "anonymous-block"
    }) || (node.effective_children().iter().any(|child| {
        mixed_guard_visit(); is_in_flow_block(child)
    }) && node.effective_children().iter().any(|child| {
        mixed_guard_visit();
        non_whitespace_in_flow_inline(child)
    }))
}

// Some(true) proves mixed flow without wrappers; Some(false) requires the
// original post-unwrapping classification. No proof survives this call.
fn fused_mixed_guard(node: &WebCore) -> Option<bool> {
    let mut block = false;
    let mut inline = false;
    for (index, child) in node.effective_children().iter().enumerate() {
        mixed_guard_visit();
        if child.tag == "anonymous-block" { return Some(false); }
        if !block && is_in_flow_block(child) {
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
    #[cfg(test)]
    if BLOCK_REPEAT_MIXED_GUARD.with(|flag| flag.get()) {
        if original_mixed_guard(node) {
            wrap_mixed_children_in_anonymous_blocks_inner(node, false);
        }
        return;
    }
    if let Some(mixed_without_wrappers) = fused_mixed_guard(node) {
        wrap_mixed_children_in_anonymous_blocks_inner(node, mixed_without_wrappers);
    }
}

#[inline(never)]
fn wrap_mixed_children_in_anonymous_blocks_inner(node: &mut WebCore, mixed_without_wrappers: bool) {
    // First, unwrap any anonymous blocks from a previous layout pass so that
    // re-layout is idempotent and doesn't create nested anonymous blocks.
    if !mixed_without_wrappers && node.effective_children().iter().any(|c| {
        mixed_guard_visit(); c.tag == "anonymous-block"
    }) {
        let old_children = std::mem::take(node.effective_children_mut());
        for child in old_children {
            if child.tag == "anonymous-block" {
                node.effective_children_mut().extend(child.children);
            } else {
                node.effective_children_mut().push(child);
            }
        }
    }

    if !mixed_without_wrappers && !node.effective_children().iter().any(|child| {
        mixed_guard_visit(); is_in_flow_block(child)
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
            new_children.push(child);
        } else if !matches!(child.style.float, Float::None) && current_anon.is_some() {
            // Floats participate in the current inline formatting context;
            // blockification does not end the line that precedes them.
            current_anon.as_mut().unwrap().children.push(child);
        } else if is_in_flow_inline(&child) {
            let is_ws =
                child.is_text_node() && child.text.chars().all(|ch| ch.is_ascii_whitespace());
            if is_ws && current_anon.is_none() {
                // Inter-block whitespace text node, leave as is
                new_children.push(child);
            } else {
                let anon = current_anon.get_or_insert_with(|| make_anonymous_block(node));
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
                figure.style.min_height, figure.layout.line_cache);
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
            style.display = display;
            style.position = position;
            style.float = float;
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
            std::sync::Arc::make_mut(&mut text.style).display = Display::Inline;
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
                assert_eq!(fused_mixed_guard(&parent).is_some(), original_mixed_guard(&parent));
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
        assert_eq!(fused_mixed_guard(&parent), Some(false));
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
                std::sync::Arc::make_mut(&mut child.style).display = Display::Inline;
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
            std::sync::Arc::make_mut(&mut block.style).display = Display::Block;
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
            std::sync::Arc::make_mut(&mut child.style).display = Display::Block;
            child
        }).collect();
        let run = |legacy, parent: &WebCore| mixed_guard_reference(legacy, || {
            let mut node = parent.clone();
            wrap_mixed_children_in_anonymous_blocks(&mut node);
        }).1;
        assert_eq!(run(false, &parent), 128);
        assert_eq!(run(true, &parent), 257);
        std::sync::Arc::make_mut(&mut parent.children[127].style).display = Display::Inline;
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
        style.display = Display::Block;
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
                &Constraints::new(500.0, 11.0, 17.0, 16.0, 16.0), None, false);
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
            "<div style='position:absolute'>positioned</div>",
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
                &Constraints::new(500.0, 11.0, 17.0, 16.0, 16.0), None, false);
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
        std::sync::Arc::make_mut(&mut leaf.style).min_width = CssLength::MinContent;
        std::sync::Arc::make_mut(&mut leaf.style).max_width = CssLength::MaxContent;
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
                            &Constraints::new(available, 0.0, 0.0, 16.0, 16.0), None, false);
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
                &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0), None, false);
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
                &Constraints::new(500.0, 0.0, 0.0, 16.0, 16.0), None, false);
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
                (line.ascent, line.descent, line.extra_space_per_word, line.text_x_offset),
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
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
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
        for edge in [&empty.style.margin_top, &empty.style.margin_right,
            &empty.style.margin_bottom, &empty.style.margin_left,
            &empty.style.padding_top, &empty.style.padding_right,
            &empty.style.padding_bottom, &empty.style.padding_left] {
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
                        "min-width:280px" => 280.0,
                        "width:300px" => 300.0,
                        _ => 172.0,
                    };
                    let below = matches!(extra, "min-width:280px" | "width:300px");
                    let expected_x = if side == "left" && !below { 177.0 } else { 7.0 };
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
