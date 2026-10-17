use super::{Constraints, IntrinsicSizes};
#[allow(unused_imports)]
use crate::css::parse_single_track;
use crate::css::property_defs::{
    SAFETY_ALIGN_ITEMS, SAFETY_ALIGN_SELF, SAFETY_JUSTIFY_ITEMS, SAFETY_JUSTIFY_SELF,
};
use crate::layout::block::{apply_relative_offset, unwrap_anonymous_children};
use crate::layout::{LayoutEngine, ResolvedBox, layout_positioned, shift_rects};
use crate::types::*;

#[cfg(test)]
thread_local! {
    static GRID_FORCE_COLUMN_MEASUREMENTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_COLUMN_MEASUREMENT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_FORCE_PAIRED_CONTENT_QUERIES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_CONTENT_QUERY_CALLS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    static GRID_REPEAT_PREPARATION_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_ROW_TRACK_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_REPEAT_ROW_CONTENT_INPUTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Preparations, contribution visits, track classifications, spanning copies.
    static GRID_ROW_CONTENT_INPUT_WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    static GRID_SUBGRID_CONTEXT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_SPAN_WIDTH_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_REPEAT_COUNT_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_COLLECT_THEN_FILTER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_CHILD_PATH_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_ORDER_PATH_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_REPEAT_ITEM_WIDTH_CLAMPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_REPEAT_FITTED_CONTENT_QUERIES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_REPEAT_OCCUPANCY_ROW_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_OCCUPANCY_ROW_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GRID_SEPARATE_ITEM_MEASUREMENT_SCOPES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRID_REPEAT_PLACEMENT_BOX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Actual initial resolutions, post-layout resolutions, local box reuses.
    static GRID_PLACEMENT_BOX_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    static GRID_CERTIFIED_SPAN_GROUP_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SUBGRID_REPEAT_CHILD_PLACEMENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SUBGRID_CHILD_PLACEMENT_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Group classifications, classification track probes, flexible-span probes.
    static GRID_SPAN_CLASSIFICATION_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
}

fn retained_span_width(width: f32, resolve: impl FnOnce() -> f32) -> f32 {
    #[cfg(test)]
    if GRID_REPEAT_PREPARATION_REFERENCE.with(|flag| flag.get()) { return resolve(); }
    let _ = resolve;
    width
}

struct RowTrackMeasurements {
    inline: [Option<Option<f32>>; 4],
    overflow: Vec<Option<Option<f32>>>,
    rows: usize,
}

impl RowTrackMeasurements {
    fn new(rows: usize) -> Self {
        // Placement already uses this bound; out-of-range rows retain the
        // uncached resolver rather than expanding per-pass state indefinitely.
        Self { inline: [None; 4], overflow: Vec::new(), rows: rows.min(MAX_GRID_SPAN) }
    }

    fn get(&mut self, row: usize, resolve: impl FnOnce() -> Option<f32>) -> Option<f32> {
        #[cfg(test)]
        if GRID_REPEAT_PREPARATION_REFERENCE.with(|flag| flag.get()) {
            GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.set(calls.get() + 1));
            return resolve();
        }
        let cached = if row < self.inline.len() { self.inline.get(row) }
            else { self.overflow.get(row - self.inline.len()) };
        if let Some(Some(value)) = cached { return *value; }
        #[cfg(test)]
        GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.set(calls.get() + 1));
        let value = resolve();
        if row < self.rows {
            if row < self.inline.len() { self.inline[row] = Some(value); }
            else {
                let index = row - self.inline.len();
                if self.overflow.len() <= index { self.overflow.resize(index + 1, None); }
                self.overflow[index] = Some(value);
            }
        }
        value
    }
}

fn with_pass_subgrid_context<R>(
    retained: &mut Option<SubgridContext>, col_span: (usize, usize), row_span: (usize, usize),
    build: impl FnOnce() -> SubgridContext, apply: impl FnOnce(&SubgridContext) -> R,
) -> R {
    let build = || {
        #[cfg(test)]
        GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.set(calls.get() + 1));
        build()
    };
    #[cfg(test)]
    if GRID_REPEAT_PREPARATION_REFERENCE.with(|flag| flag.get()) {
        return apply(&build());
    }
    // All common parent arrays are immutable in this pass. Measurement and
    // final positioning own separate contexts; no child mutation is cached.
    let context = retained.get_or_insert_with(build);
    context.col_span = col_span;
    context.row_span = row_span;
    apply(context)
}

#[derive(Clone, Copy)]
enum ColumnContentDemand { Both, Minimum, Maximum }

fn column_content_demand(
    tracks: &[GridTrackSize], implicit: &GridTrackSize, start: usize, end: usize,
) -> ColumnContentDemand {
    #[cfg(test)]
    if GRID_FORCE_PAIRED_CONTENT_QUERIES.with(|flag| flag.get()) { return ColumnContentDemand::Both; }
    if end.saturating_sub(start) != 1 { return ColumnContentDemand::Both; }
    match tracks.get(start).unwrap_or(implicit).kind {
        GridTrackKind::MinContent => ColumnContentDemand::Minimum,
        GridTrackKind::MaxContent => ColumnContentDemand::Maximum,
        _ => ColumnContentDemand::Both,
    }
}

fn measure_column_content(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
    width_basis: Option<f32>, stretched_height: Option<f32>, demand: ColumnContentDemand,
) -> IntrinsicSizes {
    #[cfg(test)]
    GRID_CONTENT_QUERY_CALLS.with(|calls| {
        let (minimum, maximum) = calls.get();
        calls.set((minimum + usize::from(!matches!(demand, ColumnContentDemand::Maximum)),
            maximum + usize::from(!matches!(demand, ColumnContentDemand::Minimum))));
    });
    if matches!(demand, ColumnContentDemand::Both) {
        return if let Some(height) = stretched_height {
            engine.intrinsic_sizes_with_stretched_height(child, font_px, root_font_px, width_basis, height)
        } else if let Some(width) = width_basis {
            engine.intrinsic_sizes_with_width_basis(child, font_px, root_font_px, width)
        } else {
            engine.intrinsic_sizes(child, font_px, root_font_px)
        };
    }
    // Match the paired helpers' accounting and inputs, including the current
    // stretched-height helper's lack of a separate LayoutIntrinsic span.
    let _profile = stretched_height.is_none().then(||
        crate::profile::span(crate::profile::Phase::LayoutIntrinsic));
    let height = super::IntrinsicHeightBasis { containing: None, forced_content: stretched_height };
    let value = match demand {
        ColumnContentDemand::Minimum => engine.min_content_width_inner(
            child, font_px, root_font_px, true, width_basis, height),
        ColumnContentDemand::Maximum => engine.max_content_width_inner(
            child, font_px, root_font_px, true, width_basis, height),
        ColumnContentDemand::Both => unreachable!(),
    };
    // Only one contribution is consumed for a plain single-track span. Keep
    // the existing clamping/edge pipeline by filling the unused slot equally.
    IntrinsicSizes { min_content: value, max_content: value }
}

fn measure_grid_item_column_contribution(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
    content_w: f32, width_basis: Option<f32>, stretched_height: Option<f32>, demand: ColumnContentDemand,
) -> (IntrinsicSizes, ResolvedBox) {
    let clamp = !matches!(child.style.min_width, CssLength::Auto | CssLength::Zero | CssLength::Px(0.0))
        && !child.style.min_width.has_percentage();
    let repeated_constraints = child.style.min_width.intrinsic().is_some()
        || child.style.max_width.intrinsic().is_some();
    #[cfg(test)]
    let repeated_constraints = repeated_constraints
        && !GRID_REPEAT_ITEM_WIDTH_CLAMPS.with(|flag| flag.get());
    let shared_scope = clamp && repeated_constraints;
    #[cfg(test)]
    let shared_scope = shared_scope && !GRID_SEPARATE_ITEM_MEASUREMENT_SCOPES.with(|flag| flag.get());
    // The contribution and both clamps borrow one immutable item. Nested
    // scopes retain distinct sizing keys and end before any item layout.
    let _measurements = shared_scope.then(|| engine.intrinsic_measurement_memo.begin(engine, child));
    let sizes = measure_column_content(engine, child, font_px, root_font_px, width_basis, stretched_height, demand);
    let child_font = child.style.font_size_px(font_px, root_font_px);
    let outer_box = engine.res_box(&child.style, child_font, width_basis.unwrap_or(0.0), root_font_px);
    let sizes = if clamp {
        let _constraints = repeated_constraints.then(|| engine.intrinsic_measurement_memo.begin(engine, child));
        let mut box_sizes = outer_box;
        box_sizes.content_width = Some(sizes.min_content);
        clamp_column_contribution(engine, &mut box_sizes, child, content_w, width_basis,
            child_font, root_font_px);
        let minimum = box_sizes.content_width.unwrap_or(sizes.min_content);
        box_sizes.content_width = Some(sizes.max_content);
        clamp_column_contribution(engine, &mut box_sizes, child, content_w, width_basis,
            child_font, root_font_px);
        IntrinsicSizes {
            min_content: minimum + box_sizes.h_space(),
            max_content: box_sizes.content_width.unwrap_or(sizes.max_content) + box_sizes.h_space(),
        }
    } else {
        IntrinsicSizes {
            min_content: sizes.min_content + outer_box.h_space(),
            max_content: sizes.max_content + outer_box.h_space(),
        }
    };
    (sizes, outer_box)
}

fn clamp_column_contribution(
    engine: &LayoutEngine, rbox: &mut ResolvedBox, child: &WebCore,
    available: f32, width_basis: Option<f32>, font_px: f32, root_font_px: f32,
) {
    if width_basis.is_some() || !child.style.max_width.has_percentage() {
        engine.clamp_resolved_content_width(rbox, child, width_basis.unwrap_or(available),
            font_px, root_font_px);
        return;
    }
    // Sizing 3 5.2.1: a cyclic percentage maximum is `none` for a
    // non-replaced contribution. This caller only clamps non-percentage minima.
    // Compressible replaced minima have already been zero-resolved by the
    // intrinsic measurement helper; do not impose the maximum a second time.
    let extra = if child.style.box_sizing == BoxSizing::BorderBox {
        rbox.inner_h_space()
    } else { 0.0 };
    let minimum = engine.res_len_sizing(&child.style.min_width, child,
        (available - rbox.h_space()).max(0.0), font_px, available, root_font_px)
        .unwrap_or_else(|| (engine.res_len_for_style(&child.style, &child.style.min_width,
            font_px, 0.0, root_font_px) - extra).max(0.0));
    rbox.content_width = rbox.content_width.map(|width| width.max(minimum));
}

fn column_span_needs_intrinsic_measurement(
    tracks: &[GridTrackSize], implicit: &GridTrackSize, start: usize, end: usize,
) -> bool {
    // Fixed tracks overwrite both contributions and are ineligible in every
    // spanning growth phase. Keep all other track kinds on the full path.
    let needed = start >= end || (start..end).any(|index|
        tracks.get(index).unwrap_or(implicit).kind != GridTrackKind::Fixed);
    #[cfg(test)]
    let needed = needed || GRID_FORCE_COLUMN_MEASUREMENTS.with(|flag| flag.get());
    #[cfg(test)]
    if needed { GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.set(calls.get() + 1)); }
    needed
}

fn grid_item_minimum_column_contribution(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
    width_basis: Option<f32>, outer: &ResolvedBox, sizes: IntrinsicSizes,
    tracks: &[GridTrackSize], implicit: &GridTrackSize, start: usize, end: usize,
) -> f32 {
    if !child.style.width.is_auto() && !child.style.width.has_percentage() {
        return sizes.min_content;
    }
    let edges = outer.h_space();
    match child.style.min_width {
        CssLength::Auto => {
            let content_based = matches!(child.style.overflow_x, Overflow::Visible | Overflow::Clip)
                && (start..end).any(|index| {
                    let track = tracks.get(index).unwrap_or(implicit);
                    track.kind == GridTrackKind::Auto || track.kind == GridTrackKind::FitContent
                        || track.kind == GridTrackKind::Fractional
                        || track.kind == GridTrackKind::MinMax && track.min_kind == GridTrackKind::Auto
                })
                && (end.saturating_sub(start) <= 1
                    || !matches!(span_growth_group(Some((tracks, implicit)), start, end), SpanGrowthGroup::Flexible));
            if content_based { sizes.min_content } else { edges }
        }
        CssLength::MinContent => sizes.min_content,
        CssLength::MaxContent => sizes.max_content,
        _ => {
            // Grid 12.5: an auto/dependent preferred width contributes its
            // used minimum, not its min-content size. Cyclic minima resolve
            // their percentage against zero (Sizing 3, section 5.2.2).
            let basis = if child.style.min_width.has_percentage() { 0.0 }
                else { width_basis.unwrap_or(0.0) };
            let content = engine.res_len_sizing(&child.style.min_width, child,
                (basis - edges).max(0.0), font_px, basis, root_font_px)
                .unwrap_or_else(|| {
                    let value = engine.res_len_for_style(&child.style, &child.style.min_width,
                        font_px, basis, root_font_px);
                    let extra = if child.style.box_sizing == BoxSizing::BorderBox {
                        outer.inner_h_space()
                    } else { 0.0 };
                    (value - extra).max(0.0)
                });
            content + edges
        }
    }
}

/// Resolve a child by path through `display: contents` wrappers.
pub fn grid_child_ref<'a>(node: &'a WebCore, path: &[usize]) -> &'a WebCore {
    let mut n = node;
    for &i in path {
        n = &n.effective_children()[i];
    }
    n
}
pub fn grid_child_mut<'a>(node: &'a mut WebCore, path: &[usize]) -> &'a mut WebCore {
    let mut n = node;
    for &i in path {
        n = &mut n.effective_children_mut()[i];
    }
    n
}

/// Collect effective children, flattening `display: contents`.
/// Used by grid, and also by block/flex layout for display:contents support.
pub fn collect_grid_children(node: &WebCore) -> Vec<Vec<usize>> {
    collect_grid_children_matching(node, |_| true)
}

fn is_in_flow_grid_item(child: &WebCore) -> bool {
    child.used_display() != Display::None
        && !matches!(child.style.position, Position::Absolute | Position::Fixed)
        && !(child.is_text_node() && child.text.chars().all(|ch| ch.is_ascii_whitespace()))
}

fn collect_ordered_grid_items(node: &WebCore) -> Vec<Vec<usize>> {
    let mut previous_order = i32::MIN;
    let mut ordered = true;
    let mut items = collect_grid_children_matching(node, |child| {
        if !is_in_flow_grid_item(child) { return false; }
        ordered &= child.style.order >= previous_order;
        previous_order = child.style.order;
        true
    });
    #[cfg(test)]
    let ordered = ordered && !GRID_COLLECT_THEN_FILTER.with(|flag| flag.get());
    // Collection already has each leaf borrowed, so the common all-zero order
    // needs neither sorting nor repeated root-to-leaf style lookups.
    if !ordered {
        items.sort_by_key(|path| {
            #[cfg(test)]
            GRID_ORDER_PATH_QUERIES.with(|calls| calls.set(calls.get() + 1));
            grid_child_ref(node, path).style.order
        });
    }
    items
}

fn collect_grid_children_matching(
    node: &WebCore, mut include: impl FnMut(&WebCore) -> bool,
) -> Vec<Vec<usize>> {
    #[cfg(test)]
    if GRID_COLLECT_THEN_FILTER.with(|flag| flag.get()) {
        let mut result = Vec::new();
        collect_grid_inner(node, &mut Vec::new(), &mut result, &mut |_| true);
        result.retain(|path| include(grid_child_ref(node, path)));
        return result;
    }
    let mut result = Vec::new();
    let mut path = Vec::new();
    collect_grid_inner(node, &mut path, &mut result, &mut include);
    result
}
fn collect_grid_inner(
    node: &WebCore, path: &mut Vec<usize>, result: &mut Vec<Vec<usize>>,
    include: &mut impl FnMut(&WebCore) -> bool,
) {
    for (idx, child) in node.effective_children().iter().enumerate() {
        path.push(idx);
        if matches!(child.used_display(), Display::Contents) {
            collect_grid_inner(child, path, result, include);
        } else if include(child) {
            #[cfg(test)]
            GRID_CHILD_PATH_COPIES.with(|calls| calls.set(calls.get() + 1));
            result.push(path.clone());
        }
        path.pop();
    }
}

/// Intrinsic column sizes for automatic placement or bounded numeric columns.
/// Complex placement/sizing retains the caller's existing fallback.
pub(crate) fn intrinsic_column_sizes(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> Option<IntrinsicSizes> {
    if !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
        || !matches!(node.style.grid_auto_flow, GridAutoFlow::Row | GridAutoFlow::Column)
        || node.style.subgrid_columns
        || (node.style.grid_auto_flow == GridAutoFlow::Column && node.style.subgrid_rows)
        || !node.style.rare().auto_repeat_columns.is_empty()
        || !node.style.rare().grid_template_areas.is_empty()
        || node.style.column_gap.has_percentage()
    {
        return None;
    }
    let column_flow = node.style.grid_auto_flow == GridAutoFlow::Column;
    let explicit_tracks = &node.style.rare().grid_template_columns;
    if explicit_tracks.is_empty() && !column_flow {
        return None;
    }
    let intrinsic_kind = |kind| matches!(kind,
        GridTrackKind::Fixed | GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent);
    let supported_track = |track: &GridTrackSize| match track.kind {
        GridTrackKind::Fractional => track.value == 0.0 || track.value >= 1.0,
        GridTrackKind::MinMax => intrinsic_kind(track.min_kind)
            && (intrinsic_kind(track.max_kind)
                || (track.max_kind == GridTrackKind::Fractional
                    && (track.max_value == 0.0 || track.max_value >= 1.0))),
        kind => intrinsic_kind(kind),
    };
    if !explicit_tracks.iter().all(supported_track) {
        return None;
    }
    let items = collect_ordered_grid_items(node);
    for path in &items {
        let child = grid_child_ref(node, path);
        if !child.style.grid_column_start_name.is_empty()
            || !child.style.grid_column_end_name.is_empty()
            || !child.style.grid_row_start_name.is_empty()
            || !child.style.grid_row_end_name.is_empty()
            || !child.style.grid_area.is_empty()
            || child.style.min_width.has_percentage()
        {
            return None;
        }
    }
    let has_placement = items.iter().any(|path| {
        let style = &grid_child_ref(node, path).style;
        style.grid_column_start != 0 || style.grid_column_end != 0
            || style.grid_row_start != 0 || style.grid_row_end != 0
    });
    let numeric_columns = if has_placement {
        if explicit_tracks.len() > MAX_GRID_SPAN { return None; }
        let mut descendants: Vec<_> = items.iter().map(|path| grid_child_ref(node, path)).collect();
        while let Some(child) = descendants.pop() {
            // Definite rows can transfer percentage heights into intrinsic
            // widths. This pass has no stretched-height basis to supply.
            if child.style.height.has_percentage() || child.style.min_height.has_percentage()
                || child.style.max_height.has_percentage()
            { return None; }
            descendants.extend(child.effective_children());
        }
        let names = std::collections::HashMap::new();
        let mut columns = Vec::with_capacity(items.len());
        let mut occupied = Vec::new();
        let mut automatic = Vec::new();
        for path in &items {
            let child = grid_child_ref(node, path);
            let (start_span, start) = decode_grid_line(child.style.grid_column_start);
            if start_span || start == 0 {
                // Only ordinary 1x1 automatic items share this bounded pass.
                // Full placement locks currently recognize definite starts,
                // not end-only or start-span/end-line forms.
                if column_flow || explicit_tracks.is_empty()
                    || child.style.grid_column_start != 0 || child.style.grid_column_end != 0
                    || child.style.grid_row_start != 0 || child.style.grid_row_end != 0
                { return None; }
                automatic.push(columns.len());
                columns.push((0, 0));
                continue;
            }
            let (start, end) = resolve_axis_lines(
                child.style.grid_column_start, child.style.grid_column_end,
                "", "", explicit_tracks.len(), &names,
            );
            if start < 0 || end <= start || end as usize > explicit_tracks.len() {
                return None;
            }
            columns.push((start as usize, end as usize));
            let (row_start_span, row_start) = decode_grid_line(child.style.grid_row_start);
            if (row_start_span || row_start == 0) && child.style.grid_row_end != 0 {
                return None;
            }
            if !row_start_span && row_start != 0 {
                let (rs, re) = resolve_axis_lines(
                    child.style.grid_row_start, child.style.grid_row_end, "", "",
                    node.style.rare().grid_template_rows.len(), &names,
                );
                if rs < 0 || re <= rs || re as usize > MAX_GRID_SPAN { return None; }
                occupied.push((start as usize, end as usize, rs as usize, re as usize));
            }
        }
        if !automatic.is_empty() {
            // Fully definite items reserve their cells before sparse row-flow
            // auto placement. Partially definite items need the full pass.
            if occupied.len() + automatic.len() != items.len() { return None; }
            let mut occupancy = Vec::new();
            for &(cs, ce, rs, re) in &occupied {
                for row in rs..re {
                    ensure_row(&mut occupancy, row, explicit_tracks.len());
                    for column in cs..ce { occupancy[row][column] = true; }
                }
            }
            let (mut row, mut column) = (0, 0);
            for index in automatic {
                loop {
                    if column == explicit_tracks.len() { row += 1; column = 0; }
                    if row >= MAX_GRID_SPAN { return None; }
                    ensure_row(&mut occupancy, row, explicit_tracks.len());
                    if !occupancy[row][column] { break; }
                    column += 1;
                }
                columns[index] = (column, column + 1);
                occupancy[row][column] = true;
                column += 1;
            }
        }
        // Reuse spanning distribution only for definite and auto tracks here;
        // mixed intrinsic/flexible span phases require the full track solver.
        if columns.iter().any(|&(start, end)| end - start > 1)
            && explicit_tracks.iter().any(|track|
                !matches!(track.kind, GridTrackKind::Fixed | GridTrackKind::Auto))
        {
            return None;
        }
        Some(columns)
    } else { None };
    // With no definite placements or spans, column flow fills the explicit
    // row count before creating the next implicit column (Grid §8.5).
    let rows = node.style.rare().grid_template_rows.len().max(1);
    let implicit_columns = if column_flow && numeric_columns.is_none() {
        items.len().div_ceil(rows)
    } else { 0 };
    if implicit_columns > explicit_tracks.len()
        && (0..implicit_columns - explicit_tracks.len()).any(|index|
            !supported_track(node.style.grid_auto_column_track(index as isize)))
    {
        return None;
    }
    let tracks = if implicit_columns > explicit_tracks.len() {
        let mut expanded = explicit_tracks.clone();
        expanded.extend((0..implicit_columns - explicit_tracks.len())
            .map(|index| node.style.grid_auto_column_track(index as isize).clone()));
        std::borrow::Cow::Owned(expanded)
    } else {
        std::borrow::Cow::Borrowed(explicit_tracks.as_slice())
    };
    if tracks.is_empty() {
        return Some(IntrinsicSizes { min_content: 0.0, max_content: 0.0 });
    }
    let mut minimum = vec![0.0_f32; tracks.len()];
    let mut min_content = minimum.clone();
    let mut max_content = minimum.clone();
    let mut minimum_spans = Vec::new();
    let mut min_content_spans = Vec::new();
    let mut max_content_spans = Vec::new();
    for (index, path) in items.iter().enumerate() {
        let child = grid_child_ref(node, path);
        let (column, end) = if let Some(columns) = &numeric_columns {
            columns[index]
        } else {
            let column = if column_flow { index / rows } else { index % tracks.len() };
            (column, column + 1)
        };
        if !column_span_needs_intrinsic_measurement(&tracks, &node.style.grid_auto_columns, column, end) {
            continue;
        }
        let sizes = measure_column_content(engine, child, font_px, root_font_px, None, None,
            column_content_demand(&tracks, &node.style.grid_auto_columns, column, end));
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let rb = engine.res_box(&child.style, child_font, 0.0, root_font_px);
        let edges = rb.h_space();
        let content_minimum = grid_item_minimum_column_contribution(engine, child,
            child_font, root_font_px, None, &rb,
            IntrinsicSizes { min_content: sizes.min_content + edges, max_content: sizes.max_content + edges },
            &tracks, &node.style.grid_auto_columns, column, end);
        if end - column > 1 {
            minimum_spans.push((column, end, content_minimum));
            min_content_spans.push((column, end, sizes.min_content + edges));
            max_content_spans.push((column, end, sizes.max_content + edges));
            continue;
        }
        minimum[column] = minimum[column].max(content_minimum);
        min_content[column] = min_content[column].max(sizes.min_content + edges);
        max_content[column] = max_content[column].max(sizes.max_content + edges);
    }
    let column_gap = engine.res_len(&node.style.column_gap, font_px, 0.0, root_font_px);
    if !minimum_spans.is_empty() {
        let eligible: Vec<_> = tracks.iter().map(|track| track.kind == GridTrackKind::Auto).collect();
        for (column, track) in tracks.iter().enumerate() {
            if track.kind == GridTrackKind::Fixed {
                minimum[column] = track.value.max(0.0);
                min_content[column] = minimum[column];
                max_content[column] = minimum[column];
            }
        }
        let track_context = Some((tracks.as_ref(), &node.style.grid_auto_columns));
        let mut scratch = TrackGrowthScratch::default();
        for (sizes, spans) in [(&mut minimum, &mut minimum_spans),
            (&mut min_content, &mut min_content_spans), (&mut max_content, &mut max_content_spans)]
        {
            grow_spanning_contributions_with_scratch(sizes, spans, column_gap,
                track_context, Some(&eligible), None, SpanGrowthPurpose::GrowthLimits, &mut scratch);
        }
    }
    let mut bases = minimum.clone();
    let mut maxima = minimum.clone();
    let mut factors = vec![0.0; tracks.len()];
    let component = |kind, value: f32, column| match kind {
        GridTrackKind::Fixed => value,
        GridTrackKind::MinContent => min_content[column],
        GridTrackKind::MaxContent => max_content[column],
        _ => minimum[column],
    };
    for (column, track) in tracks.iter().enumerate() {
        let (min_kind, min_value, max_kind, max_value) = match track.kind {
            GridTrackKind::Fractional => (GridTrackKind::Auto, 0.0, track.kind, track.value),
            GridTrackKind::MinMax => (track.min_kind, track.min_value, track.max_kind, track.max_value),
            kind => (kind, track.value, kind, track.value),
        };
        bases[column] = component(min_kind, min_value, column).max(0.0);
        maxima[column] = if max_kind == GridTrackKind::Fractional {
            factors[column] = max_value;
            // A zero factor is still a flexible track, not an auto track:
            // its intrinsic maximum is its base, not the overflowing content.
            if max_value == 0.0 { bases[column] } else { max_content[column].max(bases[column]) }
        } else {
            let limit = if max_kind == GridTrackKind::Auto { max_content[column] }
                else { component(max_kind, max_value, column) };
            limit.max(bases[column])
        };
    }
    let fraction = maxima.iter().zip(&factors).filter_map(|(maximum, factor)|
        (*factor > 0.0).then(|| maximum / factor)
    ).fold(0.0_f32, f32::max);
    expand_fr_tracks(&mut maxima, &factors, fraction);
    let gap = column_gap * tracks.len().saturating_sub(1) as f32;
    Some(IntrinsicSizes {
        min_content: bases.iter().sum::<f32>() + gap,
        max_content: maxima.iter().sum::<f32>() + gap,
    })
}

// ─── Subgrid support ─────────────────────────────────────────────────────────

/// Resolved track context passed from a parent grid into a subgrid child.
#[derive(Clone, Debug)]
pub struct SubgridContext {
    /// Parent line names in parent track coordinates, including area edges.
    pub col_line_names: std::collections::HashMap<String, Vec<usize>>,
    pub row_line_names: std::collections::HashMap<String, Vec<usize>>,
    pub line_origins: [usize; 2],
    /// Pixel widths of parent grid columns.
    pub col_px: Vec<f32>,
    /// X offsets of parent columns relative to parent content_x.
    pub col_x: Vec<f32>,
    /// Column gap from parent.
    pub col_gap: f32,
    /// Pixel heights of parent grid rows.
    pub row_heights: Vec<f32>,
    /// Y offsets of parent rows relative to parent content_y.
    pub row_y: Vec<f32>,
    /// Row gap from parent.
    pub row_gap: f32,
    /// 0-based column span this subgrid occupies: [start, end)
    pub col_span: (usize, usize),
    /// 0-based row span this subgrid occupies: [start, end)
    pub row_span: (usize, usize),
}

impl SubgridContext {
    fn inherited_col_px(&self) -> &[f32] {
        let (cs, ce) = self.col_span;
        &self.col_px[cs.min(self.col_px.len())..ce.min(self.col_px.len())]
    }
    fn inherited_row_heights(&self) -> &[f32] {
        let (rs, re) = self.row_span;
        &self.row_heights[rs.min(self.row_heights.len())..re.min(self.row_heights.len())]
    }
    fn local_col_x(&self) -> Vec<f32> {
        let (cs, ce) = self.col_span;
        let cs = cs.min(self.col_x.len());
        let ce = ce.min(self.col_x.len());
        let origin = self.col_x.get(cs).copied().unwrap_or(0.0);
        self.col_x[cs..ce].iter().map(|&x| x - origin).collect()
    }
    fn local_row_y(&self) -> Vec<f32> {
        let (rs, re) = self.row_span;
        let rs = rs.min(self.row_y.len());
        let re = re.min(self.row_y.len());
        let origin = self.row_y.get(rs).copied().unwrap_or(0.0);
        self.row_y[rs..re].iter().map(|&y| y - origin).collect()
    }
}

/// Layout a grid item that uses `grid-template-columns: subgrid` and/or
/// `grid-template-rows: subgrid`. Inherits track sizes from the parent.
pub fn layout_grid_subgrid(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    ctx: &SubgridContext,
    x: f32,
    y: f32,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    layout_grid_subgrid_inner(engine, node, rbox, ctx, x, y, font_px, root_font_px, None)
}

// Only ordinary block/inline flow can discard an unchanged temporary grid size.
// Positioning, dependent sizing and nested formatters keep canonical settlement.
fn subgrid_child_translation_supported(node: &WebCore, root: bool) -> bool {
    let style = &node.style;
    if (root && node.used_display() != Display::Block)
        || (!root && !node.is_text_node() && node.used_display() != Display::Inline)
        || (!root && (node.layout.baseline != 0.0 || !node.layout.line_cache.is_empty()))
        || style.position != Position::Static || style.float != Float::None
        || style.writing_mode != WritingMode::HorizontalTB
        || style.subgrid_columns || style.subgrid_rows || style.aspect_ratio.is_some()
        || crate::layout::block::establishes_column_context(style)
        || style.container_type != ContainerType::Normal
        || node.has_width_containment() || node.has_height_containment() || node.skips_contents()
        || style.content_visibility != ContentVisibility::Visible
        || node.shadow_root.is_some() || node.is_image_element()
        || matches!(node.tag.as_str(), "html" | "body" | "input" | "button" | "select"
            | "textarea" | "meter" | "progress" | "svg" | "math" | "canvas"
            | "video" | "audio" | "iframe" | "frame" | "frameset" | "object" | "embed")
        || !matches!(style.overflow_x, Overflow::Visible | Overflow::Clip)
        || !matches!(style.overflow_y, Overflow::Visible | Overflow::Clip)
        || super::establishes_positioned_containing_block(node)
        || super::establishes_fixed_positioned_containing_block(node)
        || [&style.width, &style.height, &style.min_width, &style.max_width,
            &style.min_height, &style.max_height, &style.margin_left, &style.margin_right,
            &style.margin_top, &style.margin_bottom, &style.padding_left, &style.padding_right,
            &style.padding_top, &style.padding_bottom].iter().any(|length| length.has_percentage())
    { return false; }
    if root && (!(style.min_width.is_auto() || style.min_width == CssLength::Zero
            || style.min_width == CssLength::Px(0.0))
        || !(style.max_width.is_auto() || style.max_width.is_none())
        || !(style.min_height.is_auto() || style.min_height == CssLength::Zero
            || style.min_height == CssLength::Px(0.0))
        || !(style.max_height.is_auto() || style.max_height.is_none())
        || style.width.intrinsic().is_some() || style.height.intrinsic().is_some())
    { return false; }
    node.children.iter().all(|child| subgrid_child_translation_supported(child, false))
}

fn subgrid_place_measured_child(
    engine: &LayoutEngine, child: &mut WebCore, width: f32, x: f32, y: f32,
    font: f32, root_font: f32, fresh: bool,
) {
    let constraints = Constraints::new(width, x, y, font, root_font)
        .with_independent_formatting_context();
    if !fresh {
        engine.layout_box(child, &constraints);
        return;
    }
    let cf = child.style.font_size_px(font, root_font);
    let rb = engine.res_box(&child.style, cf, width, root_font);
    let content_width = rb.content_width.unwrap_or_else(|| (width - rb.h_space()).max(0.0));
    let unchanged = fresh && [width, x, y, content_width, child.layout.content_rect.h]
        .iter().all(|value| value.is_finite())
        && content_width.to_bits() == child.layout.content_rect.w.to_bits()
        && rb.content_height.is_none_or(|height| height.to_bits() == child.layout.content_rect.h.to_bits());
    if unchanged {
        engine.check_geometry_cancellation();
        let dx = x - child.layout.margin_rect.x;
        let dy = y - child.layout.margin_rect.y;
        shift_rects(child, dx, dy);
        // Fragment-only inline/text descendants have no exported baseline.
        // Canonical fragment publication leaves their zero sentinel unchanged;
        // shift_rects correctly translates the block owner's real baseline.
        fn restore_unused_inline_baselines(node: &mut WebCore) {
            for child in &mut node.children {
                child.layout.baseline = 0.0;
                restore_unused_inline_baselines(child);
            }
        }
        restore_unused_inline_baselines(child);
        child.layout.layout_dirty = false;
        super::remember_box_constraints(child, &constraints);
        #[cfg(test)]
        SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.set(count.get() + 1));
    } else {
        engine.layout_box(child, &constraints);
    }
}

fn layout_grid_subgrid_inner(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    ctx: &SubgridContext,
    x: f32,
    y: f32,
    font_px: f32,
    root_font_px: f32,
    mut row_contributions: Option<&mut Vec<(usize, usize, f32)>>,
) -> f32 {
    let _profile = crate::profile::span(crate::profile::Phase::LayoutGrid);
    let _hot = crate::layout::perf::node_span("layout-grid", node.node_id);
    let track_lengths = GridTrackLengthContext::from_engine(engine);
    let content_x = x + rbox.margin_left + rbox.border_left + rbox.padding_left;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;

    let col_is_sub = node.style.subgrid_columns;
    let row_is_sub = node.style.subgrid_rows;

    // --- Column axis ---
    let (col_px, col_x_local, col_gap) = if col_is_sub {
        (
            ctx.inherited_col_px().to_vec(),
            ctx.local_col_x(),
            ctx.col_gap,
        )
    } else {
        let cw = rbox.content_width.unwrap_or_else(|| {
            ctx.inherited_col_px().iter().sum::<f32>()
                + ctx.col_gap * ctx.inherited_col_px().len().saturating_sub(1) as f32
                - rbox.margin_left - rbox.margin_right - rbox.inner_h_space()
        }).max(0.0);
        let tracks = resolve_track_sizes(
            &node.style.rare().grid_template_columns,
            &node.style.rare().auto_repeat_columns,
            cw,
            font_px,
            root_font_px,
            track_lengths,
        );
        let gap = engine.res_len(&node.style.column_gap, font_px, cw, root_font_px);
        let n = tracks.len().max(1);
        let dummy_widths = vec![0.0f32; n];
        let px = resolve_to_pixels(
            &tracks,
            &node.style.grid_auto_columns,
            cw,
            gap,
            n,
            font_px,
            root_font_px,
            &dummy_widths,
            &dummy_widths,
            track_lengths,
            node.style.justify_content == JustifyContent::Normal,
        );
        let x_offsets: Vec<f32> = {
            let mut xs = Vec::with_capacity(px.len());
            let mut cx = 0.0f32;
            for &w in &px {
                xs.push(cx);
                cx += w + gap;
            }
            xs
        };
        (px, x_offsets, gap)
    };

    let content_w: f32 =
        col_px.iter().sum::<f32>() + col_gap * col_px.len().saturating_sub(1) as f32;
    let _query_container_scope =
        engine.enter_query_container(node, content_w, rbox.content_height, font_px, root_font_px);
    let n_cols = col_px.len().max(1);
    // --- Collect visible items ---
    let item_indices = collect_ordered_grid_items(node);
    let n_items = item_indices.len();

    // CSS Grid §5.4: blockify grid items — inline items become block-level.
    for path in &item_indices {
        let child = grid_child_mut(node, path);
        match child.used_display() {
            Display::Inline => {
                std::sync::Arc::make_mut(&mut child.style).display = Display::Block;
            }
            Display::InlineFlex => {
                std::sync::Arc::make_mut(&mut child.style).display = Display::Flex;
            }
            Display::InlineGrid => {
                std::sync::Arc::make_mut(&mut child.style).display = Display::Grid;
            }
            _ => {}
        }
    }

    // --- Placement ---
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (mut sub_col_names, mut sub_row_names) = placement_line_names(&node.style, &area_map);
    if col_is_sub {
        inherit_subgrid_line_names(&mut sub_col_names, &ctx.col_line_names, ctx.col_span, ctx.line_origins[0]);
    }
    if row_is_sub {
        inherit_subgrid_line_names(&mut sub_row_names, &ctx.row_line_names, ctx.row_span, ctx.line_origins[1]);
    }
    let mut placements: Vec<(usize, usize, usize, usize)> = vec![(0, 1, 0, 1); n_items];
    let mut max_row = node
        .style
        .rare()
        .grid_template_rows
        .len()
        .max(node.style.rare().grid_template_areas.len());
    let mut max_col = n_cols;

    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        let n_sub_rows = if row_is_sub {
            ctx.inherited_row_heights().len()
        } else {
            node.style.rare().grid_template_rows.len()
        };
        let (cs, ce, rs, re) = resolve_placement(
            child,
            &area_map,
            n_cols,
            n_sub_rows,
            &sub_col_names,
            &sub_row_names,
        );
        placements[ii] = (cs, ce, rs, re);
        if ce > max_col {
            max_col = ce;
        }
        if re > max_row {
            max_row = re;
        }
    }

    // Auto-place (row-flow)
    let mut occ: Vec<Vec<bool>> = vec![vec![false; max_col.max(1)]; (max_row + n_items + 1).max(1)];
    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        if is_explicitly_placed(child, &area_map, &sub_col_names, &sub_row_names) {
            let (cs, ce, rs, re) = placements[ii];
            for r in rs..re {
                ensure_row(&mut occ, r, max_col);
                for c in cs..ce {
                    if c < occ[r].len() {
                        occ[r][c] = true;
                    }
                }
            }
        }
    }
    let mut auto_row = 0usize;
    let mut auto_col = 0usize;
    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        if is_explicitly_placed(child, &area_map, &sub_col_names, &sub_row_names) {
            continue;
        }

        // If column is definite but row is auto, preserve the resolved column
        // placement and only auto-place the row.
        let (pcs, pce, _, _) = placements[ii];
        let (cs_span, cs_val) = decode_grid_line(child.style.grid_column_start);
        let col_is_definite = (!cs_span && cs_val != 0)
            || (!child.style.grid_column_start_name.is_empty()
                && lookup_placement_line(
                    &child.style.grid_column_start_name,
                    &sub_col_names,
                    false,
                )
                .is_some());

        let (use_cs, use_ce, span_col) = if col_is_definite {
            // Column already resolved — keep it
            (pcs, pce, (pce - pcs).max(1))
        } else {
            let sc = get_span_col(child).min(n_cols);
            (auto_col, auto_col + sc, sc)
        };
        let span_row = get_span_row(child);

        // Auto-place the row
        if col_is_definite {
            auto_col = use_cs;
        }
        'outer: loop {
            if auto_row > MAX_GRID_SPAN {
                break 'outer;
            }
            ensure_row(&mut occ, auto_row + span_row, max_col);
            if auto_col + span_col > max_col {
                auto_row += 1;
                auto_col = if col_is_definite { use_cs } else { 0 };
                continue;
            }
            let mut fits = true;
            'chk: for r in auto_row..auto_row + span_row {
                ensure_row(&mut occ, r, max_col);
                for c in auto_col..auto_col + span_col {
                    if c < occ[r].len() && occ[r][c] {
                        fits = false;
                        break 'chk;
                    }
                }
            }
            if fits {
                break 'outer;
            }
            auto_col += 1;
            if auto_col + span_col > max_col {
                auto_row += 1;
                auto_col = if col_is_definite { use_cs } else { 0 };
            }
        }
        let final_cs = if col_is_definite { use_cs } else { auto_col };
        let final_ce = if col_is_definite {
            use_ce
        } else {
            auto_col + span_col
        };
        placements[ii] = (final_cs, final_ce, auto_row, auto_row + span_row);
        for r in auto_row..auto_row + span_row {
            ensure_row(&mut occ, r, max_col);
            for c in auto_col..auto_col + span_col {
                if c < occ[r].len() {
                    occ[r][c] = true;
                }
            }
        }
        if placements[ii].3 > max_row {
            max_row = placements[ii].3;
        }
        auto_col += span_col;
    }
    // CSS Grid 2: a subgridded axis has no implicit tracks. Resolve the
    // hypothetical placement, then clamp it to the inherited explicit grid.
    let n_rows = if row_is_sub {
        ctx.inherited_row_heights().len().max(1)
    } else {
        max_row.max(node.style.rare().grid_template_rows.len()).max(1)
    };

    // --- Row axis ---
    let sub_row_gap = if node.style.row_gap.is_auto() {
        ctx.row_gap
    } else {
        engine.res_len(&node.style.row_gap, font_px, content_w, root_font_px)
    };
    let retain_measurements = engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty() && n_items <= MAX_GRID_SPAN
        && engine.progressive_cutoff == 0.0 && !row_is_sub && row_contributions.is_none();
    #[cfg(test)]
    let retain_measurements = retain_measurements
        && !SUBGRID_REPEAT_CHILD_PLACEMENT.with(|flag| flag.get());
    let mut measured_children = Vec::new();
    let (row_heights, row_y_local, row_gap) = if row_is_sub && row_contributions.is_none() {
        let mut rows = ctx.inherited_row_heights().to_vec();
        rows.resize(n_rows, 0.0);
        let gap_delta = (ctx.row_gap - sub_row_gap) * 0.5;
        for (i, row) in rows.iter_mut().enumerate() {
            *row += if i == 0 { -(rbox.margin_top + rbox.border_top + rbox.padding_top) } else { gap_delta };
            *row += if i + 1 == n_rows { -(rbox.margin_bottom + rbox.border_bottom + rbox.padding_bottom) } else { gap_delta };
            *row = row.max(0.0);
        }
        let mut ys = ctx.local_row_y();
        ys.resize(n_rows, 0.0);
        for y in ys.iter_mut().skip(1) {
            *y -= rbox.margin_top + rbox.border_top + rbox.padding_top + gap_delta;
        }
        (rows, ys, sub_row_gap)
    } else {
        let rgap = if row_is_sub { sub_row_gap } else {
            engine.res_len(&node.style.row_gap, font_px, content_w, root_font_px)
        };
        let mut heights = vec![0.0f32; n_rows];
        if retain_measurements { measured_children.resize(n_items, None); }
        // First pass: measure children
        for (ii, path) in item_indices.iter().enumerate() {
            let (cs, ce, rs, re) = placements[ii];
            let cs = cs.min(n_cols.saturating_sub(1));
            let ce = ce.min(n_cols).max(cs + 1);
            let sw = span_width(&col_px, &col_x_local, cs, ce, col_gap, content_w);
            let child = grid_child_mut(node, path);
            let fresh = retain_measurements && child.layout.layout_dirty;
            engine.layout_box(
                child,
                &Constraints::new(sw, content_x, 0.0, font_px, root_font_px)
                    .with_independent_formatting_context(),
            );
            if fresh && !child.layout.layout_dirty && !child.has_dirty_layout_descendant
                && !child.has_dirty_descendant && subgrid_child_translation_supported(child, true)
            {
                measured_children[ii] = Some((sw, std::sync::Arc::clone(&child.style)));
            }
            let cf = child.style.font_size_px(font_px, root_font_px);
            let cr = engine.res_box(&child.style, cf, sw, root_font_px);
            let h = child.layout.border_rect.h + cr.margin_top + cr.margin_bottom;
            if let Some(contributions) = row_contributions.as_deref_mut() {
                let end = re.min(n_rows);
                let start = rs.min(n_rows.saturating_sub(1));
                let gap_delta = (rgap - ctx.row_gap) * 0.5;
                let before = if start == 0 {
                    rbox.margin_top + rbox.border_top + rbox.padding_top
                } else { gap_delta };
                let after = if end == n_rows {
                    rbox.margin_bottom + rbox.border_bottom + rbox.padding_bottom
                } else { gap_delta };
                contributions.push((ctx.row_span.0 + start, ctx.row_span.0 + end.max(start+1),
                    (h + before + after).max(0.0)));
            }
            let rspan = (re - rs).max(1);
            let hp = h / rspan as f32;
            for r in rs..re.min(n_rows) {
                if hp > heights[r] {
                    heights[r] = hp;
                }
            }
        }
        // Apply explicit row track sizes
        for (ri, track) in node.style.rare().grid_template_rows.iter().enumerate() {
            if ri < heights.len() {
                let px = track_to_px_with_context(
                    track,
                    content_w,
                    font_px,
                    root_font_px,
                    track_lengths,
                );
                if px > 0.0 && px > heights[ri] {
                    heights[ri] = px;
                }
            }
        }
        // Only final definite allocation participates in independent-axis
        // track growth. The parent's intrinsic contribution pass stays natural.
        let mut offset = 0.0;
        let mut used_gap = rgap;
        if !row_is_sub && row_contributions.is_none()
            && let Some(height) = rbox.content_height
        {
            let tracks = resolve_track_sizes(&node.style.rare().grid_template_rows, &[],
                height, font_px, root_font_px, track_lengths);
            heights = resolve_to_pixels(&tracks, &node.style.grid_auto_rows, height, rgap,
                n_rows, font_px, root_font_px, &heights, &heights, track_lengths,
                node.style.align_content == AlignContent::Stretch);
            let total = heights.iter().sum::<f32>() + rgap * heights.len().saturating_sub(1) as f32;
            let (start, extra_gap) = compute_align_content(node.style.align_content,
                (height - total).max(0.0), heights.len());
            offset = start;
            used_gap += extra_gap;
        }
        let ys: Vec<f32> = {
            let mut v = Vec::with_capacity(n_rows);
            let mut cy = offset;
            for &h in &heights {
                v.push(cy);
                cy += h + used_gap;
            }
            v
        };
        (heights, ys, used_gap)
    };

    // --- Second pass: position children ---
    let node_align_items = node.style.align_items;
    let node_justify_items = node.style.justify_items;
    let node_align_safe = node.style.align_safety & SAFETY_ALIGN_ITEMS != 0;
    let node_justify_safe = node.style.align_safety & SAFETY_JUSTIFY_ITEMS != 0;
    for (ii, path) in item_indices.iter().enumerate() {
        let (cs, ce, rs, re) = placements[ii];
        let cs = cs.min(n_cols.saturating_sub(1));
        let ce = ce.min(n_cols).max(cs + 1);
        let rs = rs.min(n_rows.saturating_sub(1));
        let re = re.min(n_rows).max(rs + 1);

        let sw = span_width(&col_px, &col_x_local, cs, ce, col_gap, content_w);
        let cell_h =
            row_heights[rs..re].iter().sum::<f32>() + row_gap * (re - rs).saturating_sub(1) as f32;
        let ix = content_x + col_x_local.get(cs).copied().unwrap_or(0.0);
        let iy = content_y + row_y_local.get(rs).copied().unwrap_or(0.0);

        let child = grid_child_mut(node, path);
        let measured = measured_children.get(ii).and_then(Option::as_ref);
        let fresh_geometry = measured.is_some_and(|(width, style)| {
            width.to_bits() == sw.to_bits() && std::sync::Arc::ptr_eq(style, &child.style)
                && !child.layout.layout_dirty && !child.layout.intrinsic_dirty
                && !child.has_dirty_layout_descendant && !child.has_dirty_descendant
                && child.layout.last_containing_width.to_bits() == sw.to_bits()
                && child.layout.last_containing_height.is_none()
                && child.layout.last_forced_width.is_none() && child.layout.last_forced_height.is_none()
                && child.layout.last_independent_formatting_context
        });
        let cf = child.style.font_size_px(font_px, root_font_px);
        let eff_justify = effective_justify_self(child, node_justify_items);
        let eff_align = effective_align_self_grid(child, node_align_items);
        let saved_w = if child.style.width.is_auto() && child.style.width.intrinsic().is_none() {
            let cr = engine.res_box(&child.style, cf, sw, root_font_px);
            let css_w = if eff_justify == AlignItems::Stretch {
                stretched_grid_item_content_width(sw, &cr, child.style.box_sizing)
            } else {
                fitted_grid_item_css_width(engine, child, &cr, sw, font_px, root_font_px)
            };
            let saved = child.style.width.clone();
            std::sync::Arc::make_mut(&mut child.style).width = CssLength::Px(css_w);
            child.layout.layout_dirty = true;
            Some(saved)
        } else {
            None
        };
        if eff_align == AlignItems::Stretch
            && child.style.height.is_auto()
            && child.style.height.intrinsic().is_none()
            && !child.style.margin_top.is_auto() && !child.style.margin_bottom.is_auto()
        {
            let cr = engine.res_box(&child.style, cf, sw, root_font_px);
            let css_h = if child.style.box_sizing == BoxSizing::BorderBox {
                (cell_h - cr.margin_top - cr.margin_bottom).max(0.0)
            } else {
                (cell_h
                    - cr.margin_top
                    - cr.margin_bottom
                    - cr.padding_top
                    - cr.padding_bottom
                    - cr.border_top
                    - cr.border_bottom)
                    .max(0.0)
            };
            let saved = child.style.height.clone();
            std::sync::Arc::make_mut(&mut child.style).height = CssLength::Px(css_h);
            subgrid_place_measured_child(engine, child, sw, ix, iy, font_px, root_font_px, fresh_geometry);
            std::sync::Arc::make_mut(&mut child.style).height = saved;
        } else {
            subgrid_place_measured_child(engine, child, sw, ix, iy, font_px, root_font_px, fresh_geometry);
        }
        if let Some(saved) = saved_w {
            std::sync::Arc::make_mut(&mut child.style).width = saved;
        }

        let cr = engine.res_box(&child.style, cf, sw, root_font_px);
        let cell_w = sw;
        let dx_align = grid_inline_alignment_offset(
            child,
            eff_justify,
            cell_w,
            cr.margin_left,
            cr.margin_right,
            node_justify_safe,
        );
        let dy_align = grid_block_alignment_offset(child, eff_align, cell_h,
            cr.margin_top, cr.margin_bottom, node_align_safe);
        let target_x = ix + cr.margin_left + dx_align;
        let target_y = iy + cr.margin_top + dy_align;
        let dx = target_x - child.layout.border_rect.x;
        let dy = target_y - child.layout.border_rect.y;
        shift_rects(child, dx, dy);

        if matches!(child.style.position, Position::Relative | Position::Sticky) {
            apply_relative_offset(engine, child, cf, content_w, root_font_px);
        }
    }

    let total_h =
        row_y_local.last().copied().unwrap_or(0.0) + row_heights.last().copied().unwrap_or(0.0);
    let ch = rbox.content_height.unwrap_or(total_h);

    node.layout.layout_dirty = false;
    layout_abs_children(
        engine,
        node,
        font_px,
        root_font_px,
        Some(AbsGridAreas {
            x: content_x,
            y: content_y,
            col_x: &col_x_local,
            col_w: &col_px,
            row_y: &row_y_local,
            row_h: &row_heights,
            explicit: [n_cols, n_rows],
            origins: [0; 2],
        }),
    );
    finish_grid(
        engine,
        node,
        rbox,
        content_x,
        content_y,
        content_w,
        ch,
        font_px,
        root_font_px,
        Some(ch),
        row_is_sub,
    )
}

/// CSS Grid layout.
/// Returns total outer height.
/// Mirrors C++ LayoutGrid.
fn subtree_uses_percentage_block_size(root: &WebCore) -> bool {
    if matches!(
        root.style.display,
        Display::Block | Display::Grid | Display::Flex
    ) && !root.style.subgrid_columns
        && !root.style.subgrid_rows
    {
        // These formatting contexts pass their resolved height to descendants,
        // not the incoming grid-area height. Stretch changes are handled by the
        // caller, so only the item's own sizing can require this second pass.
        return root.style.height.has_percentage()
            || root.style.min_height.has_percentage()
            || root.style.max_height.has_percentage();
    }
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.used_display() == Display::None {
            continue;
        }
        if node.style.height.has_percentage()
            || node.style.min_height.has_percentage()
            || node.style.max_height.has_percentage()
        {
            return true;
        }
        // An unchanged explicit block size shields its descendants from the
        // grid area's newly definite height; their percentage basis is local.
        if matches!(node.style.height, CssLength::Px(height) if height.is_finite()) {
            // Out-of-flow descendants may use a containing block outside this
            // fixed-size box. Keep the conservative dependency check for them.
            let mut descendants: Vec<_> = node.children.iter().collect();
            let mut escapes_block = false;
            while let Some(descendant) = descendants.pop() {
                if descendant.used_display() == Display::None {
                    continue;
                }
                if matches!(
                    descendant.style.position,
                    Position::Absolute | Position::Fixed
                ) {
                    escapes_block = true;
                    break;
                }
                descendants.extend(&descendant.children);
            }
            if !escapes_block {
                continue;
            }
        }
        pending.extend(&node.children);
    }
    false
}

pub fn layout_grid(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    let _profile = crate::profile::span(crate::profile::Phase::LayoutGrid);
    let _hot = crate::layout::perf::node_span("layout-grid", node.node_id);
    let track_lengths = GridTrackLengthContext::from_engine(engine);
    unwrap_anonymous_children(node);
    // A streamed style can replace an earlier block/inline formatting context.
    // Grid items now own the text; the container's old lines must not paint too.
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.inline_input_key = 0;

    let containing_w = c.available_width;
    let x = c.x;
    let y = c.y;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let mut content_w = match rbox.content_width {
        Some(w) => w,
        None => (containing_w - rbox.h_space()).max(0.0),
    };
    if let Some(kind) = node
        .style
        .width
        .intrinsic()
        .filter(|_| rbox.content_width.is_none())
    {
        content_w =
            engine.intrinsic_width(&kind, node, content_w, font_px, root_font_px, containing_w);
    }
    let mut resolved_box = *rbox;
    let height_limits = engine.resolved_content_height_limits(
        &node.style,
        rbox,
        c.available_height,
        font_px,
        root_font_px,
    );
    if let Some(height) = resolved_box.content_height {
        resolved_box.content_height = Some(height.clamp(height_limits.0, height_limits.1));
    }
    resolved_box.content_width = Some(content_w);
    engine.clamp_resolved_content_width(
        &mut resolved_box,
        node,
        containing_w,
        font_px,
        root_font_px,
    );
    content_w = resolved_box.content_width.unwrap();
    if node.used_display() == Display::Grid
        && matches!(node.style.float, Float::None)
        && !c.force_independent_formatting_context
        && c.forced_width.is_none()
    {
        let left_auto = node.style.margin_left.is_auto();
        let right_auto = node.style.margin_right.is_auto();
        if left_auto || right_auto {
            let border_w = content_w
                + rbox.padding_left
                + rbox.padding_right
                + rbox.border_left
                + rbox.border_right;
            let free = (containing_w
                - border_w
                - if left_auto { 0.0 } else { rbox.margin_left }
                - if right_auto { 0.0 } else { rbox.margin_right })
            .max(0.0);
            if left_auto && right_auto {
                resolved_box.margin_left = free / 2.0;
                resolved_box.margin_right = free / 2.0;
            } else if left_auto {
                resolved_box.margin_left = free;
            } else {
                resolved_box.margin_right = free;
            }
        }
    }
    let rbox = &resolved_box;
    let content_x = x + rbox.margin_left + rbox.border_left + rbox.padding_left;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;

    let col_gap = engine.res_len(&node.style.column_gap, font_px, content_w, root_font_px);
    let row_gap = engine.res_len(&node.style.row_gap, font_px, content_w, root_font_px);

    // Resolve column track sizes (pass gap for auto-fill/fit count)
    let col_gap_for_count =
        engine.res_len(&node.style.column_gap, font_px, content_w, root_font_px);
    let mut col_tracks = resolve_track_sizes_with_gap(
        &node.style.rare().grid_template_columns,
        &node.style.rare().auto_repeat_columns,
        content_w,
        font_px,
        root_font_px,
        col_gap_for_count,
        track_lengths,
    );
    let mut row_tracks = node.style.rare().grid_template_rows.clone();
    let _query_container_scope =
        engine.enter_query_container(node, content_w, rbox.content_height, font_px, root_font_px);

    // Collect visible items (non-abs-positioned)
    // CSS Grid §4: whitespace-only anonymous grid items are not rendered
    // display:contents wrappers are flattened so their children become grid items
    let item_indices = collect_ordered_grid_items(node);
    // Sort by order property (CSS order: default 0)

    // CSS Grid §5.4: blockify grid items — inline items become block-level.
    for path in &item_indices {
        let child = grid_child_mut(node, path);
        match child.used_display() {
            Display::Inline => {
                std::sync::Arc::make_mut(&mut child.style).display = Display::Block;
            }
            Display::InlineFlex => {
                std::sync::Arc::make_mut(&mut child.style).display = Display::Flex;
            }
            Display::InlineGrid => {
                std::sync::Arc::make_mut(&mut child.style).display = Display::Grid;
            }
            _ => {}
        }
    }

    let n_items = item_indices.len();
    if n_items == 0 && row_tracks.is_empty() && node.style.rare().grid_template_areas.is_empty() {
        let ch = rbox.content_height.unwrap_or(0.0);
        node.layout.layout_dirty = false;
        let result = finish_grid(
            engine,
            node,
            rbox,
            content_x,
            content_y,
            content_w,
            ch,
            font_px,
            root_font_px,
            c.available_height,
            false,
        );
        layout_abs_children(engine, node, font_px, root_font_px, None);
        return result;
    }

    // ── Grid placement algorithm ─────────────────────────────────────────────

    // Named area lookup
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (col_line_names, row_line_names) = placement_line_names(&node.style, &area_map);

    let n_explicit_cols = col_tracks.len();
    let n_explicit_rows = row_tracks.len();

    // Negative line numbers refer to the explicit grid, including its single
    // line when it has no tracks. Preserve preceding implicit tracks until all
    // placements have been resolved, then translate them to storage indices.
    let mut origins = [0usize; 2];
    for path in &item_indices {
        let child = grid_child_ref(node, path);
        let axes = [
            resolve_axis_lines(child.style.grid_column_start, child.style.grid_column_end,
                &child.style.grid_column_start_name, &child.style.grid_column_end_name,
                n_explicit_cols, &col_line_names),
            resolve_axis_lines(child.style.grid_row_start, child.style.grid_row_end,
                &child.style.grid_row_start_name, &child.style.grid_row_end_name,
                n_explicit_rows, &row_line_names),
        ];
        for (axis, (start, _)) in axes.into_iter().enumerate() {
            origins[axis] = origins[axis].max((-start).max(0) as usize);
        }
    }

    // Pre-compute area dimensions from grid-template-areas
    let area_cols = if !node.style.rare().grid_template_areas.is_empty() {
        node.style.rare().grid_template_areas[0].len()
    } else {
        0
    };
    let area_rows = node.style.rare().grid_template_areas.len();

    // Placement result: (col_start, col_end, row_start, row_end) — all 0-based
    let mut placements: Vec<(usize, usize, usize, usize)> = vec![(0, 1, 0, 1); n_items];

    // Pass 1: Place items with explicit positions
    // Grid 1 section 7.1: explicit tracks exist even when no item occupies them.
    let mut max_row = n_explicit_rows.max(area_rows) + origins[1];
    let mut max_col = if n_explicit_cols > 0 {
        n_explicit_cols
    } else if area_cols > 0 {
        area_cols
    } else {
        1
    } + origins[0];

    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        let (cs, ce, rs, re) = resolve_placement_with_origin(
            child,
            &area_map,
            n_explicit_cols,
            n_explicit_rows,
            &col_line_names,
            &row_line_names,
            origins,
        );
        placements[ii] = (cs, ce, rs, re);
        if ce > max_col {
            max_col = ce;
        }
        if re > max_row {
            max_row = re;
        }
    }

    col_tracks.splice(0..0, (0..origins[0]).map(|index|
        node.style.grid_auto_column_track(index as isize - origins[0] as isize).clone()));
    row_tracks.splice(0..0, (0..origins[1]).map(|index|
        node.style.grid_auto_row_track(index as isize - origins[1] as isize).clone()));

    // Pass 2: Auto-place remaining items
    let col_flow = matches!(
        node.style.grid_auto_flow,
        GridAutoFlow::Column | GridAutoFlow::ColumnDense
    );
    let dense = matches!(
        node.style.grid_auto_flow,
        GridAutoFlow::RowDense | GridAutoFlow::ColumnDense
    );

    let mut occ: Vec<Vec<bool>> = vec![vec![false; max_col.max(1)]; (max_row + n_items + 1).max(1)];

    // Mark explicitly placed items
    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        if is_explicitly_placed(child, &area_map, &col_line_names, &row_line_names) {
            let (cs, ce, rs, re) = placements[ii];
            for r in rs..re {
                ensure_row(&mut occ, r, max_col);
                for c in cs..ce {
                    if c < occ[r].len() {
                        occ[r][c] = true;
                    }
                }
            }
        }
    }

    // Step 2 (CSS Grid spec §8.5): items with a definite row but auto column.
    // They are locked to their specified row; only the column is auto-placed.
    // The column cursor advances independently per row-start key.
    {
        let mut row_cursors: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();
        for (ii, path) in item_indices.iter().enumerate() {
            let child = grid_child_ref(node, path);
            if is_explicitly_placed(child, &area_map, &col_line_names, &row_line_names) {
                continue;
            }
            // Row-locked: row_start is a definite line (positive/negative or named, not span/auto)
            let (rs_is_span, rs_val) = decode_grid_line(child.style.grid_row_start);
            let rs_has_name = !child.style.grid_row_start_name.is_empty()
                && lookup_placement_line(&child.style.grid_row_start_name, &row_line_names, false)
                    .is_some();
            if !rs_has_name && (rs_is_span || rs_val == 0) {
                continue;
            } // not row-locked

            let span_col = get_span_col(child);
            let (_, _, rs, re) = placements[ii];

            let mut col = row_cursors.get(&rs).copied().unwrap_or(0);
            loop {
                let needed = col + span_col;
                if needed > max_col {
                    max_col = needed;
                }
                ensure_row(&mut occ, re, max_col);
                let mut fits = true;
                'chk2: for r in rs..re {
                    ensure_row(&mut occ, r, max_col);
                    for c in col..col + span_col {
                        if c < occ[r].len() && occ[r][c] {
                            fits = false;
                            break 'chk2;
                        }
                    }
                }
                if fits {
                    break;
                }
                col += 1;
            }

            placements[ii] = (col, col + span_col, rs, re);
            for r in rs..re {
                ensure_row(&mut occ, r, max_col);
                for c in col..col + span_col {
                    if c < occ[r].len() {
                        occ[r][c] = true;
                    }
                }
            }
            if re > max_row {
                max_row = re;
            }
            row_cursors.insert(rs, col + span_col);
        }
    }

    // In column flow these items have a definite placement on the major axis.
    // In row flow they must be placed alongside fully automatic items in DOM
    // order below, otherwise a later fixed-column item steals an earlier row.
    if col_flow {
        for (ii, path) in item_indices.iter().enumerate() {
            let child = grid_child_ref(node, path);
            if is_explicitly_placed(child, &area_map, &col_line_names, &row_line_names) {
                continue;
            }
            // Check for row-locked (handled in step 2)
            let (rs_is_span, rs_val) = decode_grid_line(child.style.grid_row_start);
            let rs_has_name = !child.style.grid_row_start_name.is_empty()
                && lookup_placement_line(&child.style.grid_row_start_name, &row_line_names, false)
                    .is_some();
            if !rs_is_span && rs_val != 0 {
                continue;
            }
            if rs_has_name {
                continue;
            } // row-locked via name, handled in step 2
            // Check if column IS explicitly set (via number or named line)
            let (cs_is_span, cs_val) = decode_grid_line(child.style.grid_column_start);
            let cs_has_name = !child.style.grid_column_start_name.is_empty()
                && lookup_placement_line(
                    &child.style.grid_column_start_name,
                    &col_line_names,
                    false,
                )
                .is_some();
            if !cs_has_name && (cs_is_span || cs_val == 0) {
                continue;
            } // not column-locked

            // Use columns from pass 1 placement
            let (cs, ce, _rs, _re) = placements[ii];
            let span_row = get_span_row(child);

            // Find first available row at these columns
            let mut row = 0usize;
            loop {
                ensure_row(&mut occ, row + span_row, max_col);
                let mut fits = true;
                'chk3: for r in row..row + span_row {
                    ensure_row(&mut occ, r, max_col);
                    for c in cs..ce {
                        if c < occ[r].len() && occ[r][c] {
                            fits = false;
                            break 'chk3;
                        }
                    }
                }
                if fits {
                    break;
                }
                row += 1;
            }

            placements[ii] = (cs, ce, row, row + span_row);
            for r in row..row + span_row {
                ensure_row(&mut occ, r, max_col);
                for c in cs..ce {
                    if c < occ[r].len() {
                        occ[r][c] = true;
                    }
                }
            }
            if row + span_row > max_row {
                max_row = row + span_row;
            }
        }
    }

    // Step 3: Auto-place remaining (auto row AND auto column)
    let mut auto_row = 0usize;
    let mut auto_col = 0usize;

    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        if is_explicitly_placed(child, &area_map, &col_line_names, &row_line_names) {
            continue;
        }
        // Skip row-locked items (handled in step 2)
        let (rs_is_span2, rs_val2) = decode_grid_line(child.style.grid_row_start);
        let rs_has_name2 = !child.style.grid_row_start_name.is_empty()
            && lookup_placement_line(&child.style.grid_row_start_name, &row_line_names, false)
                .is_some();
        if rs_has_name2 || (!rs_is_span2 && rs_val2 != 0) {
            continue;
        }
        // In column flow, column-locked items were placed in the preceding pass.
        let (cs_is_span2, cs_val2) = decode_grid_line(child.style.grid_column_start);
        let cs_has_name2 = !child.style.grid_column_start_name.is_empty()
            && lookup_placement_line(&child.style.grid_column_start_name, &col_line_names, false)
                .is_some();
        let column_locked = cs_has_name2 || (!cs_is_span2 && cs_val2 != 0);
        if col_flow && column_locked {
            continue;
        }

        let span_col = if column_locked && !col_flow {
            placements[ii].1.saturating_sub(placements[ii].0).max(1)
        } else {
            get_span_col(child)
        };
        let span_row = get_span_row(child).max(1);
        // If span exceeds grid columns, expand the grid to fit
        if span_col > max_col {
            max_col = span_col;
        }

        if dense {
            auto_row = 0;
            auto_col = 0;
        }

        if !col_flow && column_locked {
            let (column, end, _, _) = placements[ii];
            if column < auto_col {
                auto_row += 1;
            }
            auto_col = column;
            max_col = max_col.max(end);
            loop {
                ensure_row(&mut occ, auto_row + span_row, max_col);
                let fits = (auto_row..auto_row + span_row)
                    .all(|row| (column..end).all(|col| !occ[row][col]));
                if fits || auto_row > MAX_GRID_SPAN {
                    break;
                }
                auto_row += 1;
            }
        } else if col_flow {
            // Column-flow: fill down each column, then move to next column
            // Number of rows per column = explicit row track count (or unlimited if none)
            let col_row_limit = n_rows_from_template(&row_tracks);
            // auto_col = current column, auto_row = current row within column
            'outer_col: loop {
                if auto_row > MAX_GRID_SPAN || auto_col > MAX_GRID_SPAN {
                    break 'outer_col;
                }
                ensure_row(&mut occ, auto_row + span_row, max_col);
                if auto_row + span_row > col_row_limit {
                    // Move to next column
                    auto_col += 1;
                    auto_row = 0;
                    if auto_col >= max_col {
                        max_col += 1;
                        ensure_row(&mut occ, 1, max_col);
                    }
                    ensure_row(&mut occ, auto_row + span_row, max_col);
                    continue;
                }
                let mut fits = true;
                'check_col: for r in auto_row..auto_row + span_row {
                    ensure_row(&mut occ, r, max_col);
                    for c in auto_col..auto_col + span_col {
                        if c < occ[r].len() && occ[r][c] {
                            fits = false;
                            break 'check_col;
                        }
                    }
                }
                if fits {
                    break 'outer_col;
                }
                auto_row += 1;
            }
        } else {
            // Row-flow: fill across each row, then move to next row
            'outer: loop {
                if auto_row > MAX_GRID_SPAN {
                    break 'outer;
                }
                ensure_row(&mut occ, auto_row + span_row, max_col);
                if auto_col + span_col > max_col {
                    auto_row += 1;
                    auto_col = 0;
                    ensure_row(&mut occ, auto_row + span_row, max_col);
                    continue;
                }
                let mut fits = true;
                'check: for r in auto_row..auto_row + span_row {
                    ensure_row(&mut occ, r, max_col);
                    for c in auto_col..auto_col + span_col {
                        if c < occ[r].len() && occ[r][c] {
                            fits = false;
                            break 'check;
                        }
                    }
                }
                if fits {
                    break 'outer;
                }
                auto_col += 1;
                if auto_col + span_col > max_col {
                    auto_row += 1;
                    auto_col = 0;
                }
            }
        }

        placements[ii] = (auto_col, auto_col + span_col, auto_row, auto_row + span_row);

        // Mark occupied
        if auto_row + span_row <= MAX_GRID_SPAN {
            for r in auto_row..auto_row + span_row {
                ensure_row(&mut occ, r, max_col);
                for c in auto_col..auto_col + span_col {
                    if c < occ[r].len() {
                        occ[r][c] = true;
                    }
                }
            }
        }
        if re_from(&placements[ii]) > max_row {
            max_row = re_from(&placements[ii]);
        }

        if col_flow {
            auto_row += span_row;
        } else {
            auto_col += span_col;
        }
    }

    if node.style.rare().auto_fit_columns {
        let last_occupied_col = placements
            .iter()
            .map(|(_, end, _, _)| *end)
            .max()
            .unwrap_or(1);
        if last_occupied_col < col_tracks.len() {
            col_tracks.truncate(last_occupied_col);
            max_col = last_occupied_col;
        }
    }
    let n_explicit_cols = col_tracks.len();

    let n_rows = if max_row > 0 {
        max_row
    } else {
        // Auto rows based on child count
        ((n_items + max_col - 1) / max_col).max(1)
    };
    if n_rows == 0 {
        let ch = rbox.content_height.unwrap_or(0.0);
        node.layout.layout_dirty = false;
        let result = finish_grid(
            engine,
            node,
            rbox,
            content_x,
            content_y,
            content_w,
            ch,
            font_px,
            root_font_px,
            c.available_height,
            false,
        );
        layout_abs_children(engine, node, font_px, root_font_px, None);
        return result;
    }

    // ── Resolve column pixel widths ──────────────────────────────────────────

    let column_end = col_tracks.len();
    col_tracks.extend((column_end..max_col).map(|index|
        node.style.grid_auto_column_track((index - column_end) as isize).clone()));
    let row_end = row_tracks.len();
    row_tracks.extend((row_end..n_rows).map(|index|
        node.style.grid_auto_row_track((index - row_end) as isize).clone()));

    // Measure items for intrinsic track sizing (CSS Grid §12.5).
    // A track needs BOTH contributions: `min-content` and the min side of a
    // `minmax()` size from the min-content widths, `max-content`/`auto` from
    // the max-content widths. Using max-content for both made `min-content` a
    // synonym for `max-content`.
    let n_measured_cols = n_explicit_cols.max(max_col);
    // Fixed row spans already supply a definite block-axis estimate during
    // column sizing (Grid section 12.3). Only fully definite rows can supply
    // the extra gaps from block-axis content distribution at this stage.
    let mut row_track_measurements = RowTrackMeasurements::new(max_row);
    let estimated_row_gap = rbox.content_height.and_then(|height| {
        let total = (0..max_row).try_fold(0.0, |sum, row| {
            row_track_measurements.get(row, || definite_row_track_size(
                row_tracks.get(row).unwrap_or(&node.style.grid_auto_rows),
                rbox.content_height, font_px, root_font_px, track_lengths)).map(|size| sum + size)
        })? + row_gap * max_row.saturating_sub(1) as f32;
        Some(row_gap + compute_align_content(node.style.align_content,
            (height - total).max(0.0), max_row).1)
    }).unwrap_or(row_gap);
    let mut col_content_widths = vec![0.0f32; n_measured_cols];
    let mut col_min_widths = vec![0.0f32; n_measured_cols];
    // (start, end, automatic minimum, min-content, max-content) per item.
    let mut col_spans: Vec<(usize, usize, f32, f32, f32)> = Vec::with_capacity(item_indices.len());
    for (ii, path) in item_indices.iter().enumerate() {
        let (cs, ce, rs, re) = placements[ii];
        let child = grid_child_ref(node, path);
        if !column_span_needs_intrinsic_measurement(&col_tracks, &node.style.grid_auto_columns,
            cs.min(n_measured_cols), ce.min(n_measured_cols))
        {
            continue;
        }
        // intrinsic_sizes (unified) rather than layout_box(10000), which would
        // leak the dummy width into the child's cached layout.
        // Percentages use the grid area, not the container. Until every track
        // in this span is definite, preferred/max percentages are cyclic and
        // use their initial values for intrinsic contributions (Sizing 3 5.2.1).
        let width_basis = (cs..ce).try_fold(0.0, |width, column| {
            definite_row_track_size(col_tracks.get(column).unwrap_or(&node.style.grid_auto_columns),
                Some(content_w), font_px, root_font_px, track_lengths)
                .map(|track| width + track)
        }).map(|width| width + col_gap * ce.saturating_sub(cs + 1) as f32);
        // Definite row spans, or a sole zero-minimum auto track stretched to
        // the container height, give percentage descendants a height basis
        // before column sizing. Intrinsic auto-height rows cannot supply it.
        let can_stretch = effective_align_self_grid(child, node.style.align_items) == AlignItems::Stretch
            && child.style.height.is_auto()
            && !child.style.margin_top.is_auto() && !child.style.margin_bottom.is_auto();
        let stretched_height = can_stretch.then(|| {
            (rs..re).try_fold(0.0, |sum, row| {
                row_track_measurements.get(row, || definite_row_track_size(
                    row_tracks.get(row).unwrap_or(&node.style.grid_auto_rows),
                    rbox.content_height, font_px, root_font_px, track_lengths)).map(|size| sum + size)
            }).map(|height| height + estimated_row_gap * re.saturating_sub(rs + 1) as f32)
        }).flatten().or_else(|| rbox.content_height.filter(|_| {
            can_stretch && max_row == 1 && rs == 0 && re == 1 && row_tracks.len() == 1
                && row_tracks[0].kind == GridTrackKind::MinMax
                && row_tracks[0].min_kind == GridTrackKind::Fixed
                && row_tracks[0].min_value == 0.0
                && row_tracks[0].max_kind == GridTrackKind::Auto
                && node.style.align_content == AlignContent::Stretch
        }));
        let stretched_content_height = if let Some(height) = stretched_height {
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let rb = engine.res_box(&child.style, child_font, content_w, root_font_px);
            Some((height - rb.inner_v_space() - rb.margin_top - rb.margin_bottom).max(0.0))
        } else { None };
        let (sz, outer_box) = measure_grid_item_column_contribution(engine, child, font_px, root_font_px,
            content_w, width_basis,
            stretched_content_height,
            column_content_demand(&col_tracks, &node.style.grid_auto_columns,
                cs.min(n_measured_cols), ce.min(n_measured_cols)));
        col_spans.push((
            cs.min(n_measured_cols),
            ce.min(n_measured_cols),
            grid_item_minimum_column_contribution(engine, child, child.style.font_size_px(font_px, root_font_px),
                root_font_px, width_basis, &outer_box, sz, &col_tracks,
                &node.style.grid_auto_columns, cs.min(n_measured_cols), ce.min(n_measured_cols)),
            sz.min_content,
            sz.max_content,
        ));
    }
    drop(row_track_measurements);
    // Initialize single-track contributions before the spanning stages (Grid
    // section 12.5). Spans contribute excess over existing sizes, not a floor
    // obtained by dividing the item's whole size by its span.
    let sizing_kinds: Vec<_> = (0..n_measured_cols).map(|index| {
        let track = col_tracks.get(index).unwrap_or(&node.style.grid_auto_columns);
        match track.kind {
            GridTrackKind::MinMax => (track.min_kind, track.max_kind),
            GridTrackKind::FitContent => (GridTrackKind::Auto, GridTrackKind::MaxContent),
            kind => (kind, kind),
        }
    }).collect();
    for &(cs, ce, minimum, mn, mx) in &col_spans {
        if ce.saturating_sub(cs) == 1 && cs < n_measured_cols {
            let (min_kind, max_kind) = sizing_kinds[cs];
            col_min_widths[cs] = col_min_widths[cs].max(match min_kind {
                GridTrackKind::MinContent => mn,
                GridTrackKind::MaxContent => mx,
                _ => minimum,
            });
            col_content_widths[cs] = col_content_widths[cs].max(
                if max_kind == GridTrackKind::MinContent { mn } else { mx });
        }
    }
    let mut min_eligible = vec![true; n_measured_cols];
    let mut max_eligible = vec![true; n_measured_cols];
    for index in 0..n_measured_cols {
        let track = col_tracks
            .get(index)
            .unwrap_or(&node.style.grid_auto_columns);
        let (min_kind, min_value, min_calc, max_kind, max_value, max_calc) =
            if track.kind == GridTrackKind::MinMax {
                (
                    track.min_kind,
                    track.min_value,
                    track.min_calc_length.as_ref(),
                    track.max_kind,
                    track.max_value,
                    track.max_calc_length.as_ref(),
                )
            } else {
                (
                    track.kind,
                    track.value,
                    track.calc_length.as_ref(),
                    track.kind,
                    track.value,
                    track.calc_length.as_ref(),
                )
            };
        for (kind, value, calc, sizes, eligible) in [
            (
                min_kind,
                min_value,
                min_calc,
                &mut col_min_widths,
                &mut min_eligible,
            ),
            (
                max_kind,
                max_value,
                max_calc,
                &mut col_content_widths,
                &mut max_eligible,
            ),
        ] {
            if matches!(
                kind,
                GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Calc
            ) {
                sizes[index] = resolve_track_component_px(
                    kind,
                    value,
                    value,
                    calc,
                    content_w,
                    font_px,
                    root_font_px,
                    0.0,
                    0.0,
                    track_lengths,
                )
                .max(0.0);
                eligible[index] = false;
            }
        }
        col_content_widths[index] = col_content_widths[index].max(col_min_widths[index]);
    }
    let fit_limits = (0..n_measured_cols).any(|index| {
        col_tracks.get(index).unwrap_or(&node.style.grid_auto_columns).kind == GridTrackKind::FitContent
    }).then(|| {
        (0..n_measured_cols).map(|index| {
            let track = col_tracks.get(index).unwrap_or(&node.style.grid_auto_columns);
            if track.kind == GridTrackKind::FitContent {
                resolve_track_component_px(track.max_kind, track.max_value, track.max_value,
                    track.max_calc_length.as_ref(), content_w, font_px, root_font_px,
                    col_min_widths[index], col_content_widths[index], track_lengths)
                    .max(col_min_widths[index])
            } else {
                f32::INFINITY
            }
        }).collect::<Vec<_>>()
    });
    for index in 0..n_measured_cols {
        col_content_widths[index] = col_content_widths[index].max(col_min_widths[index]);
        if let Some(limits) = &fit_limits {
            col_content_widths[index] = col_content_widths[index].min(limits[index]);
        }
    }
    let mut fit_limits = fit_limits;
    let mut base_limits = max_eligible.iter().enumerate()
        .any(|(index, eligible)| !eligible && min_eligible[index]).then(|| {
        max_eligible.iter().enumerate().map(|(index, eligible)| {
            if *eligible { f32::INFINITY } else { col_content_widths[index] }
        }).collect::<Vec<_>>()
    });
    let column_group = |start, end| span_growth_group(Some((&col_tracks, &node.style.grid_auto_columns)), start, end);
    col_spans.sort_by_key(|&(start, end, _, _, _)| column_group(start, end));
    let mut contribution_spans = Vec::new();
    let mut scratch = TrackGrowthScratch::default();
    let mut first = 0;
    while first < col_spans.len() {
        let group = column_group(col_spans[first].0, col_spans[first].1);
        let mut end = first + 1;
        while end < col_spans.len() && column_group(col_spans[end].0, col_spans[end].1) == group { end += 1; }
        if !matches!(group, SpanGrowthGroup::NonFlexible(0 | 1)) {
            for phase in [
                IntrinsicGrowthPhase::Minimum,
                IntrinsicGrowthPhase::MinContentMinimum,
                IntrinsicGrowthPhase::MaxContentMinimum,
                IntrinsicGrowthPhase::MinContentMaximum,
                IntrinsicGrowthPhase::MaxContentMaximum,
            ] {
                for (index, &(min_kind, max_kind)) in sizing_kinds.iter().enumerate() {
                    min_eligible[index] = match phase {
                        IntrinsicGrowthPhase::Minimum => !matches!(min_kind, GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Calc),
                        IntrinsicGrowthPhase::MinContentMinimum => matches!(min_kind, GridTrackKind::MinContent | GridTrackKind::MaxContent),
                        IntrinsicGrowthPhase::MaxContentMinimum => min_kind == GridTrackKind::MaxContent,
                        _ => false,
                    };
                    max_eligible[index] = match phase {
                        IntrinsicGrowthPhase::MinContentMaximum => !matches!(max_kind, GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Calc),
                        IntrinsicGrowthPhase::MaxContentMaximum => matches!(max_kind, GridTrackKind::Auto | GridTrackKind::MaxContent | GridTrackKind::Fractional),
                        _ => false,
                    };
                }
                contribution_spans.clear();
                contribution_spans.extend(col_spans[first..end].iter().map(|&(start, end, minimum, mn, mx)| {
                    (start, end, match phase {
                        IntrinsicGrowthPhase::Minimum => minimum,
                        IntrinsicGrowthPhase::MinContentMinimum | IntrinsicGrowthPhase::MinContentMaximum => mn,
                        _ => mx,
                    })
                }));
                if phase == IntrinsicGrowthPhase::MinContentMaximum {
                    for index in 0..n_measured_cols {
                        col_content_widths[index] = col_content_widths[index].max(col_min_widths[index]);
                        if let Some(limits) = &mut fit_limits {
                            limits[index] = limits[index].max(col_min_widths[index]);
                        }
                    }
                }
                let (sizes, eligible, limits, purpose) = if matches!(phase, IntrinsicGrowthPhase::Minimum | IntrinsicGrowthPhase::MinContentMinimum | IntrinsicGrowthPhase::MaxContentMinimum) {
                    if let Some(limits) = &mut base_limits {
                        for (limit, base) in limits.iter_mut().zip(&col_min_widths) {
                            *limit = limit.max(*base);
                        }
                    }
                    (&mut col_min_widths, &min_eligible, base_limits.as_deref(), SpanGrowthPurpose::BaseSizes(phase))
                } else {
                    (&mut col_content_widths, &max_eligible, fit_limits.as_deref(), SpanGrowthPurpose::GrowthLimits)
                };
                grow_spanning_contributions_in_group(sizes, &mut contribution_spans, col_gap,
                    Some((&col_tracks, &node.style.grid_auto_columns)), Some(eligible), limits, purpose,
                    Some(group), &mut scratch);
            }
        }
        first = end;
    }
    // A track's min-content contribution can never exceed its max-content one.
    for c in 0..n_measured_cols {
        if col_min_widths[c] > col_content_widths[c] {
            col_content_widths[c] = col_min_widths[c];
        }
    }

    let col_px = resolve_to_pixels(
        &col_tracks,
        &node.style.grid_auto_columns,
        content_w,
        col_gap,
        n_explicit_cols.max(max_col),
        font_px,
        root_font_px,
        &col_content_widths,
        &col_min_widths,
        track_lengths,
        node.style.justify_content == JustifyContent::Normal,
    );
    let n_cols_actual = col_px.len();
    // justify-content: compute extra horizontal space distribution
    let grid_total_w: f32 =
        col_px.iter().sum::<f32>() + col_gap * n_cols_actual.saturating_sub(1) as f32;
    let extra_x = (content_w - grid_total_w).max(0.0);
    let (grid_offset_x, extra_gap_col) =
        compute_justify_content(node.style.justify_content, extra_x, n_cols_actual);

    // Column X positions (including justify-content offset)
    let is_rtl = node.style.direction == crate::types::Direction::RTL;
    let col_x: Vec<f32> = {
        let mut xs = vec![0.0f32; n_cols_actual];
        if is_rtl {
            // RTL: column 0 is at the RIGHT, column N-1 at the LEFT
            // col_x values are relative to content_x (added later at positioning)
            let total_gaps = col_gap * n_cols_actual.saturating_sub(1) as f32
                + extra_gap_col * n_cols_actual.saturating_sub(1) as f32;
            let total_cols: f32 = col_px.iter().sum::<f32>();
            let mut cx = grid_offset_x + total_cols + total_gaps;
            for i in 0..n_cols_actual {
                cx -= col_px[i];
                xs[i] = cx;
                cx -= col_gap + extra_gap_col;
            }
        } else {
            let mut cx = grid_offset_x;
            for i in 0..n_cols_actual {
                xs[i] = cx;
                cx += col_px[i] + col_gap + extra_gap_col;
            }
        }
        xs
    };

    // ── First pass: layout all items to get row heights ──────────────────────

    let mut row_heights: Vec<f32> = vec![0.0; n_rows];
    // (row_start, row_end, outer height) per item — applied in two phases below.
    let mut row_spans: Vec<(usize, usize, f32)> = Vec::new();
    let mut subgrid_row_spans = Vec::new();
    let node_align_items = node.style.align_items;
    // Distance from an item's margin edge to its first baseline, per item, for
    // the items that take part in baseline alignment (Box Alignment §9).
    let mut item_ascent: Vec<Option<f32>> = Vec::with_capacity(item_indices.len());
    let mut column_subgrid_measurement = None;
    let mut row_subgrid_measurement = None;
    // Columns and their distributed gutters are immutable through both row
    // passes. Retain exact sums rather than changing floating-point grouping.
    let mut item_span_widths = Vec::with_capacity(item_indices.len());

    for (ii, path) in item_indices.iter().enumerate() {
        let (cs, ce, rs, re) = placements[ii];
        let cs = cs.min(n_cols_actual.saturating_sub(1));
        let ce = ce.min(n_cols_actual).max(cs + 1);

        // Compute span width
        // ⛔ A grid AREA spans the gutters between its tracks, INCLUDING the
        // extra a content-distribution value put there. Passing the bare
        // `col_gap` left a spanning item short by `extra_gap_col * (span-1)`
        // in a `justify-content: space-*` grid.
        let span_w = span_width(&col_px, &col_x, cs, ce, col_gap + extra_gap_col, content_w);
        item_span_widths.push(span_w);

        let child = grid_child_mut(node, path);
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let crbox = engine.res_box(&child.style, child_font, span_w, root_font_px);

        // Subgrid descendants contribute to parent tracks. Measure using the
        // same placement pass that will later position them in those tracks.
        let child_is_col_subgrid = child.style.subgrid_columns
            && !child.style.subgrid_rows
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid);

        let child_is_row_subgrid = child.style.subgrid_rows
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid);
        if child_is_col_subgrid || child_is_row_subgrid {
            let retained = if child_is_row_subgrid { &mut row_subgrid_measurement }
                else { &mut column_subgrid_measurement };
            with_pass_subgrid_context(retained, (cs, ce), (rs, re), || SubgridContext {
                col_line_names: col_line_names.clone(),
                row_line_names: row_line_names.clone(),
                line_origins: origins,
                col_px: col_px.clone(),
                col_x: col_x.clone(),
                col_gap,
                row_heights: if child_is_row_subgrid { vec![0.0; n_rows] } else { vec![] },
                row_y: vec![0.0; n_rows],
                row_gap,
                col_span: (cs, ce),
                row_span: (rs, re),
            }, |sctx| layout_grid_subgrid_inner(
                engine,
                child,
                &crbox,
                sctx,
                content_x,
                0.0,
                font_px,
                root_font_px,
                child_is_row_subgrid.then_some(&mut subgrid_row_spans),
            ));
        } else {
            #[cfg(test)]
            crate::frame::inset_animation_work_tests::table_trace("grid-natural", child, None,
                || serde_json::json!({"span_width": span_w}));
            engine.layout_box(
                child,
                &Constraints::new(span_w, content_x, 0.0, font_px, root_font_px)
                    .with_independent_formatting_context(),
            );
        }

        let h = child.layout.border_rect.h + crbox.margin_top + crbox.margin_bottom;
        row_spans.push((rs, re.min(n_rows), h));
        // A baseline-aligned item is never stretched, so the height and
        // baseline it has here are the ones it keeps.
        item_ascent.push(
            if matches!(
                effective_align_self_grid(child, node_align_items),
                AlignItems::Baseline | AlignItems::LastBaseline
            ) && !grid_has_auto_block_margin(child) && re.saturating_sub(rs) == 1
            {
                Some(child.layout.baseline - child.layout.margin_rect.y)
            } else {
                None
            },
        );
    }

    drop(column_subgrid_measurement);
    drop(row_subgrid_measurement);
    // ⛔ TWO PHASES, in this order (CSS Grid §12.5). Tracks are sized from
    // single-span items first; only then does a spanning item contribute, and
    // what it contributes is the EXCESS over the tracks it already spans,
    // shared among them — never its whole size divided by its span and used as
    // a floor. That floor let one tall spanning item inflate every short track
    // it crossed: a 6810px sidebar pushed two ~40px rows to 1811px each.
    //
    let row_factors: Vec<f32> = (0..n_rows)
        .map(|r| {
            let track = row_tracks.get(r).unwrap_or(&node.style.grid_auto_rows);
            match track.kind {
                GridTrackKind::Fractional => track.value.max(0.0),
                GridTrackKind::MinMax if track.max_kind == GridTrackKind::Fractional => {
                    track.max_value.max(0.0)
                }
                _ => 0.0,
            }
        })
        .collect();
    let row_has_flex: Vec<bool> = (0..n_rows)
        .map(|r| {
            let track = row_tracks.get(r).unwrap_or(&node.style.grid_auto_rows);
            track.kind == GridTrackKind::Fractional
                || track.kind == GridTrackKind::MinMax
                    && track.max_kind == GridTrackKind::Fractional
        })
        .collect();
    let mut row_base_spans = row_spans.clone();
    for (ii, (rs, re, h)) in row_base_spans.iter_mut().enumerate() {
        let has_auto_minimum = (*rs..*re).any(|row| {
            let track = row_tracks.get(row).unwrap_or(&node.style.grid_auto_rows);
            matches!(track.kind, GridTrackKind::Auto | GridTrackKind::FitContent)
                || track.kind == GridTrackKind::MinMax && track.min_kind == GridTrackKind::Auto
        });
        if !row_has_flex[*rs..*re].iter().any(|flex| *flex) && !has_auto_minimum {
            continue;
        }
        let (cs, ce, _, _) = placements[ii];
        let cs = cs.min(n_cols_actual.saturating_sub(1));
        let ce = ce.min(n_cols_actual).max(cs + 1);
        let span_w = retained_span_width(item_span_widths[ii], ||
            span_width(&col_px, &col_x, cs, ce, col_gap + extra_gap_col, content_w));
        let track = row_tracks.get(*rs).unwrap_or(&node.style.grid_auto_rows);
        let auto_min = has_auto_minimum || track.kind == GridTrackKind::Fractional;
        if track.kind == GridTrackKind::MinMax
            && matches!(
                track.min_kind,
                GridTrackKind::MinContent | GridTrackKind::MaxContent
            )
        {
            continue;
        }
        if track.kind == GridTrackKind::MinMax
            && matches!(
                track.min_kind,
                GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Calc
            )
            && *re - *rs == 1
        {
            *h = 0.0;
            continue;
        }
        let child = grid_child_mut(node, &item_indices[ii]);
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let crbox = engine.res_box(&child.style, child_font, span_w, root_font_px);
        if crbox.content_height.is_some() {
            continue;
        }
        let content_min = auto_min
            && (*re - *rs == 1 || !row_has_flex[*rs..*re].iter().any(|flex| *flex))
            && matches!(child.style.overflow_y, Overflow::Visible | Overflow::Clip);
        if child.style.min_height.is_auto() && content_min {
            continue;
        }
        let minimum = engine.res_len(
            &child.style.min_height,
            child_font,
            rbox.content_height.unwrap_or(0.0),
            root_font_px,
        );
        let inner = if child.style.box_sizing == BoxSizing::BorderBox {
            minimum.max(crbox.inner_v_space())
        } else {
            minimum + crbox.inner_v_space()
        };
        *h = inner + crbox.margin_top + crbox.margin_bottom;
    }
    row_base_spans.extend_from_slice(&subgrid_row_spans);
    for &(rs, re, h) in &row_base_spans {
        if re.saturating_sub(rs) <= 1 {
            if rs < n_rows && h > row_heights[rs] {
                row_heights[rs] = h;
            }
        }
    }
    // ── Baseline alignment groups (Box Alignment §9) ────────────────────────
    // The items whose row START is row R and whose `align-self` is a baseline
    // value share a baseline: each is pushed down by the group's largest ascent
    // minus its own. The row must then be tall enough for the shifted group,
    // which is max-ascent + max-descent — larger than the tallest item whenever
    // two items lean opposite ways.
    let mut row_baseline: Vec<Option<f32>> = vec![None; n_rows];
    {
        let mut descent: Vec<f32> = vec![0.0; n_rows];
        for (ii, &(rs, _re, h)) in row_spans.iter().enumerate() {
            if rs >= n_rows {
                continue;
            }
            if let Some(a) = item_ascent[ii] {
                if row_baseline[rs].map_or(true, |m| a > m) {
                    row_baseline[rs] = Some(a);
                }
                if h - a > descent[rs] {
                    descent[rs] = h - a;
                }
            }
        }
        for r in 0..n_rows {
            if let Some(a) = row_baseline[r] {
                let need = a + descent[r];
                if need > row_heights[r] {
                    row_heights[r] = need;
                }
            }
        }
    }

    let cyclic_row_bases = (rbox.content_height.is_none()
        && (0..n_rows).any(|row| {
            track_contains_percentage(row_tracks.get(row).unwrap_or(&node.style.grid_auto_rows))
        }))
    .then(|| row_heights.clone());
    let mut spanning: Vec<(usize, usize, f32)> = row_base_spans
        .iter()
        .copied()
        .filter(|(rs, re, _)| re.saturating_sub(*rs) > 1)
        .collect();
    let mut row_growth_scratch = TrackGrowthScratch::default();
    let combined_row_maxima = (!subgrid_row_spans.is_empty()).then(|| {
        row_spans.iter().chain(&subgrid_row_spans).copied().collect::<Vec<_>>()
    });
    let row_maxima = combined_row_maxima.as_deref().unwrap_or(&row_spans);
    let retain_row_inputs = true;
    #[cfg(test)]
    let retain_row_inputs = !GRID_REPEAT_ROW_CONTENT_INPUTS.with(|flag| flag.get());
    let mut row_inputs = retain_row_inputs.then(|| RowContentInputs::new(
        n_rows, &row_tracks, &node.style.grid_auto_rows, row_maxima,
    ));
    resolve_row_content_sizes(
        &mut row_heights,
        &mut spanning,
        &row_tracks,
        &node.style.grid_auto_rows,
        rbox.content_height,
        row_gap,
        font_px,
        root_font_px,
        track_lengths,
        row_maxima,
        &mut row_growth_scratch,
        row_inputs.as_mut(),
    );

    let row_factor_sum: f32 = row_factors.iter().sum();
    let partial_flex_bases = (rbox.content_height.is_none()
        && row_has_flex.iter().any(|flex| *flex)
        && (row_factor_sum > 0.0 && row_factor_sum < 1.0
            || height_limits.0 > 0.0
            || height_limits.1.is_finite()))
    .then(|| row_heights.clone());
    // Expand flexible rows against definite space or intrinsic contributions.
    if let Some(container_h) = rbox.content_height {
        let total_gap = row_gap * n_rows.saturating_sub(1) as f32;
        // Resolve percentage rows
        for (ri, track) in row_tracks.iter().enumerate() {
            if ri < row_heights.len() && track.kind == GridTrackKind::Percent {
                row_heights[ri] = (track.value / 100.0 * container_h).max(0.0);
            }
        }
        let fraction = find_fr_size(&row_heights, &row_factors, container_h - total_gap);
        expand_fr_tracks(&mut row_heights, &row_factors, fraction);
    } else if row_has_flex.iter().any(|flex| *flex) {
        // Grid §12.7: indefinite space uses the largest fraction required by
        // a flexible base or an item's max-content contribution, not equal rows.
        let mut fraction = row_heights
            .iter()
            .zip(&row_factors)
            .filter(|(_, factor)| **factor > 0.0)
            .map(|(base, factor)| base / factor.max(1.0))
            .fold(0.0_f32, f32::max);
        for &(rs, re, height) in row_spans.iter().chain(&subgrid_row_spans) {
            if row_has_flex[rs..re].iter().any(|flex| *flex) {
                let space = height - row_gap * (re - rs).saturating_sub(1) as f32;
                fraction = fraction.max(find_fr_size(
                    &row_heights[rs..re],
                    &row_factors[rs..re],
                    space,
                ));
            }
        }
        expand_fr_tracks(&mut row_heights, &row_factors, fraction);
    }

    // CSS Grid §11.1 steps 2-3: the grid container's size is found first, with
    // cyclic percentages treated as `auto`; the tracks are then sized again
    // with the percentages resolved against that size. The container keeps the
    // size step 2 gave it, so a percentage row may overflow it — that is what
    // Chrome does with `grid-template-rows: 50% auto` in an auto-height grid.
    let intrinsic_grid_height = if rbox.content_height.is_none() {
        let natural = if node.has_height_containment() {
            engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
        } else {
            row_heights.iter().sum::<f32>() + row_gap * n_rows.saturating_sub(1) as f32
        };
        Some(natural.clamp(height_limits.0, height_limits.1))
    } else {
        None
    };
    if let Some(basis) = intrinsic_grid_height {
        if let Some(bases) = &cyclic_row_bases {
            row_heights.copy_from_slice(bases);
            resolve_row_content_sizes(
                &mut row_heights,
                &mut spanning,
                &row_tracks,
                &node.style.grid_auto_rows,
                Some(basis),
                row_gap,
                font_px,
                root_font_px,
                track_lengths,
                row_maxima,
                &mut row_growth_scratch,
                row_inputs.as_mut(),
            );
        }
        // Intrinsic sizing establishes the auto container's height first.
        // Fraction sums below one then consume only that fraction of its
        // available height; retain the intrinsic container size, like percentages.
        if let Some(mut bases) = partial_flex_bases {
            for r in 0..n_rows {
                if cyclic_row_bases.is_some() || !row_has_flex[r] {
                    bases[r] = row_heights[r];
                }
            }
            let fraction = find_fr_size(
                &bases,
                &row_factors,
                basis - row_gap * n_rows.saturating_sub(1) as f32,
            );
            expand_fr_tracks(&mut bases, &row_factors, fraction);
            row_heights = bases;
        } else if cyclic_row_bases.is_some() && row_has_flex.iter().any(|flex| *flex) {
            let fraction = find_fr_size(
                &row_heights,
                &row_factors,
                basis - row_gap * n_rows.saturating_sub(1) as f32,
            );
            expand_fr_tracks(&mut row_heights, &row_factors, fraction);
        }
    }

    drop(row_growth_scratch);
    // ── §12.7 Stretch auto Tracks, block axis ────────────────────────────────
    // With `align-content: normal | stretch` the leftover definite free space
    // is divided EQUALLY among the rows whose MAX sizing function is `auto`.
    // `stretch` is the initial value, so this is what every grid does by
    // default: without it a `height:400px` grid with two auto rows left them at
    // content height and wasted the rest of the box.
    if node.style.align_content == AlignContent::Stretch {
        if let Some(container_h) = rbox.content_height.or(intrinsic_grid_height) {
            let n_explicit_rows = row_tracks.len();
            let auto_rows: Vec<usize> = (0..n_rows)
                .filter(|&r| {
                    let t = if r < n_explicit_rows {
                        &row_tracks[r]
                    } else {
                        &node.style.grid_auto_rows
                    };
                    track_max_is_auto(t)
                })
                .collect();
            if !auto_rows.is_empty() {
                let used: f32 = row_heights.iter().take(n_rows).sum::<f32>()
                    + row_gap * n_rows.saturating_sub(1) as f32;
                let leftover = container_h - used;
                if leftover > 0.01 {
                    let share = leftover / auto_rows.len() as f32;
                    for r in auto_rows {
                        row_heights[r] += share;
                    }
                }
            }
        }
    }

    // align-content: compute extra vertical space distribution
    let grid_total_h: f32 =
        row_heights.iter().sum::<f32>() + row_gap * n_rows.saturating_sub(1) as f32;
    let container_h = rbox
        .content_height
        .or(intrinsic_grid_height)
        .unwrap_or(grid_total_h);
    let extra_y = (container_h - grid_total_h).max(0.0);
    let (grid_offset_y, extra_gap_row) =
        compute_align_content(node.style.align_content, extra_y, n_rows);

    // Row Y positions (including align-content offset)
    let row_y: Vec<f32> = {
        let mut ys = Vec::with_capacity(n_rows);
        let mut cy = grid_offset_y;
        for i in 0..n_rows {
            ys.push(cy);
            cy += row_heights[i] + row_gap + extra_gap_row;
        }
        ys
    };

    // ── Second pass: position items ─────────────────────────────────────────

    let node_align_items = node.style.align_items;
    let node_justify_items = node.style.justify_items;
    let node_align_safe = node.style.align_safety & SAFETY_ALIGN_ITEMS != 0;
    let node_justify_safe = node.style.align_safety & SAFETY_JUSTIFY_ITEMS != 0;
    let mut positioned_subgrid_context = None;
    for (ii, path) in item_indices.iter().enumerate() {
        let (cs, ce, rs, re) = placements[ii];
        let cs = cs.min(n_cols_actual.saturating_sub(1));
        let ce = ce.min(n_cols_actual).max(cs + 1);
        let rs = rs.min(n_rows.saturating_sub(1));
        let re = re.min(n_rows).max(rs + 1);

        let span_w = retained_span_width(item_span_widths[ii], ||
            span_width(&col_px, &col_x, cs, ce, col_gap + extra_gap_col, content_w));
        let cell_h = row_heights[rs..re].iter().sum::<f32>()
            + (row_gap + extra_gap_row) * (re - rs).saturating_sub(1) as f32;

        // In RTL grids, col_x is reversed so col_x[cs] may be > col_x[ce-1].
        // Use the minimum x across the span as the left edge.
        let ix = if is_rtl && ce > cs {
            let min_x = col_x[cs..ce].iter().copied().fold(f32::MAX, f32::min);
            content_x + min_x
        } else {
            content_x + col_x.get(cs).copied().unwrap_or(0.0)
        };
        let iy = content_y + row_y.get(rs).copied().unwrap_or(0.0);

        let child = grid_child_mut(node, path);
        let child_font = child.style.font_size_px(font_px, root_font_px);
        #[cfg(test)]
        GRID_PLACEMENT_BOX_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
        let crbox = engine.res_box(&child.style, child_font, span_w, root_font_px);

        // Check for subgrid child
        let child_is_subgrid = (child.style.subgrid_columns || child.style.subgrid_rows)
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid);

        if child_is_subgrid {
            let used_box = allocated_subgrid_item_box(engine, child, &crbox, span_w, cell_h,
                node_justify_items, node_align_items, child_font, root_font_px);
            with_pass_subgrid_context(&mut positioned_subgrid_context, (cs, ce), (rs, re), || SubgridContext {
                col_line_names: col_line_names.clone(),
                row_line_names: row_line_names.clone(),
                line_origins: origins,
                col_px: col_px.clone(),
                col_x: col_x.clone(),
                col_gap,
                row_heights: row_heights.clone(),
                row_y: row_y.clone(),
                row_gap,
                col_span: (cs, ce),
                row_span: (rs, re),
            }, |sctx| layout_grid_subgrid(engine, child, &used_box, sctx, ix, iy, font_px, root_font_px));
            // Align subgrid box within its cell
            let dx_align = if child.style.subgrid_columns { 0.0 } else {
                grid_inline_alignment_offset(child, effective_justify_self(child, node_justify_items),
                    span_w, used_box.margin_left, used_box.margin_right, node_justify_safe)
            };
            let dy_align = if child.style.subgrid_rows { 0.0 } else {
                match effective_align_self_grid(child, node_align_items) {
                    AlignItems::Baseline | AlignItems::LastBaseline if !grid_has_auto_block_margin(child) =>
                        match (row_baseline.get(rs).copied().flatten(), item_ascent.get(ii).copied().flatten()) {
                            (Some(group), Some(own)) => (group - own).max(0.0), _ => 0.0,
                        },
                    align => grid_block_alignment_offset(child, align, cell_h,
                        used_box.margin_top, used_box.margin_bottom, node_align_safe),
                }
            };
            let target_x = ix + used_box.margin_left + dx_align;
            let target_y = iy + used_box.margin_top + dy_align;
            let ddx = target_x - child.layout.border_rect.x;
            let ddy = target_y - child.layout.border_rect.y;
            if ddx.abs() > 0.01 || ddy.abs() > 0.01 {
                shift_rects(child, ddx, ddy);
            }
            if matches!(child.style.position, Position::Relative | Position::Sticky) {
                apply_relative_offset(engine, child, child_font, content_w, root_font_px);
            }
            continue;
        }

        // Handle justify-self / align-self
        let eff_justify = effective_justify_self(child, node_justify_items);
        let eff_align = effective_align_self_grid(child, node_align_items);
        let saved_w = if child.style.width.is_auto() && child.style.width.intrinsic().is_none() {
            let css_w = if eff_justify == AlignItems::Stretch {
                stretched_grid_item_content_width(span_w, &crbox, child.style.box_sizing)
            } else {
                fitted_grid_item_css_width(engine, child, &crbox, span_w, font_px, root_font_px)
            };
            let measured_w = if child.style.box_sizing == BoxSizing::BorderBox {
                child.layout.border_rect.w
            } else {
                child.layout.content_rect.w
            };
            if (css_w - measured_w).abs() <= 0.01 {
                None
            } else {
                let saved = child.style.width.clone();
                std::sync::Arc::make_mut(&mut child.style).width = CssLength::Px(css_w);
                child.layout.layout_dirty = true;
                Some(saved)
            }
        } else {
            None
        };

        // Stretch align-self: set explicit height and re-layout
        let stretch_height = if eff_align == AlignItems::Stretch
            && child.style.height.is_auto()
            && child.style.height.intrinsic().is_none()
        {
            // Compute the height value to assign to child.style.height.
            // resolve_box will later interpret this through box-sizing:
            //   border-box → subtracts padding+border from the assigned value
            //   content-box → uses the assigned value as-is
            // So for border-box we pass (cell_h - margins) and let resolve_box
            // subtract padding+border. For content-box we subtract them ourselves.
            let css_h = if child.style.box_sizing == BoxSizing::BorderBox {
                (cell_h - crbox.margin_top - crbox.margin_bottom).max(0.0)
            } else {
                (cell_h
                    - crbox.margin_top
                    - crbox.margin_bottom
                    - crbox.padding_top
                    - crbox.padding_bottom
                    - crbox.border_top
                    - crbox.border_bottom)
                    .max(0.0)
            };
            let measured_h = if child.style.box_sizing == BoxSizing::BorderBox {
                child.layout.border_rect.h
            } else {
                child.layout.content_rect.h
            };
            ((css_h - measured_h).abs() > 0.01).then_some(css_h)
        } else {
            None
        };
        let reuse_measurement = saved_w.is_none()
            && stretch_height.is_none()
            && !child.layout.layout_dirty
            && !child.has_dirty_layout_descendant
            && (child.layout.last_containing_width - span_w).abs() < 0.01
            && matches!(child.style.position, Position::Static | Position::Relative)
            && !subtree_uses_percentage_block_size(child);
        if let Some(css_h) = stretch_height {
            #[cfg(test)]
            crate::frame::inset_animation_work_tests::table_trace("grid-stretch", child, None,
                || serde_json::json!({"span_width": span_w, "cell_height": cell_h,
                    "assigned_css_height": css_h}));
            let saved_h = child.style.height.clone();
            std::sync::Arc::make_mut(&mut child.style).height = CssLength::Px(css_h);
            child.layout.layout_dirty = true;
            engine.layout_box(
                child,
                &Constraints::with_height(span_w, cell_h, ix, iy, font_px, root_font_px)
                    .with_independent_formatting_context(),
            );
            std::sync::Arc::make_mut(&mut child.style).height = saved_h;
        } else if !reuse_measurement {
            #[cfg(test)]
            crate::frame::inset_animation_work_tests::table_trace("grid-final-no-reuse", child, None,
                || serde_json::json!({"span_width": span_w, "cell_height": cell_h,
                    "saved_width": saved_w.is_some(),
                    "percentage_block_size": subtree_uses_percentage_block_size(child)}));
            engine.layout_box(
                child,
                &Constraints::with_height(span_w, cell_h, ix, iy, font_px, root_font_px)
                    .with_independent_formatting_context(),
            );
        }
        if let Some(saved) = saved_w {
            std::sync::Arc::make_mut(&mut child.style).width = saved;
        }

        // The measured-placement branch made no style changes or layout calls.
        // Every other branch re-resolves after restoring temporary dimensions.
        let reuse_box = reuse_measurement;
        #[cfg(test)]
        let reuse_box = reuse_box && !GRID_REPEAT_PLACEMENT_BOX.with(|flag| flag.get());
        let crbox = if reuse_box {
            #[cfg(test)]
            GRID_PLACEMENT_BOX_WORK.with(|work| { let mut counts = work.get(); counts[2] += 1; work.set(counts); });
            crbox
        } else {
            #[cfg(test)]
            GRID_PLACEMENT_BOX_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
            engine.res_box(&child.style, child_font, span_w, root_font_px)
        };
        if eff_justify == AlignItems::Stretch
            && child.style.width.is_auto()
            && child.style.width.intrinsic().is_none()
        {
            let mut stretched_box = crbox;
            stretched_box.content_width = Some((span_w - crbox.h_space()).max(0.0));
            engine.clamp_resolved_content_width(
                &mut stretched_box,
                child,
                span_w,
                child_font,
                root_font_px,
            );
            let target_margin_w = stretched_box.content_width.unwrap_or(0.0) + crbox.h_space();
            let current_margin_w = child.layout.margin_rect.w;
            if (current_margin_w - target_margin_w).abs() > 0.5 {
                set_grid_item_inline_extent(child, target_margin_w, &crbox);
            }
        }
        let cell_w = span_w;

        let dx_align = grid_inline_alignment_offset(
            child,
            eff_justify,
            cell_w,
            crbox.margin_left,
            crbox.margin_right,
            node_justify_safe,
        );
        let dy_align = match eff_align {
            // Box Alignment §9: shift the item down by the row group's largest
            // ascent minus its own, so every member's baseline lands on the
            // same line. `last baseline` uses the same recorded baseline —
            // only one baseline per box is tracked.
            AlignItems::Baseline | AlignItems::LastBaseline if !grid_has_auto_block_margin(child) => {
                match (
                    row_baseline.get(rs).copied().flatten(),
                    item_ascent.get(ii).copied().flatten(),
                ) {
                    (Some(group), Some(own)) => (group - own).max(0.0),
                    _ => 0.0,
                }
            }
            align => grid_block_alignment_offset(child, align, cell_h,
                crbox.margin_top, crbox.margin_bottom, node_align_safe),
        };

        // Target border_rect position
        let target_x = ix + crbox.margin_left + dx_align;
        let target_y = iy + crbox.margin_top + dy_align;

        let dx = target_x - child.layout.border_rect.x;
        let dy = target_y - child.layout.border_rect.y;
        shift_rects(child, dx, dy);

        // Apply relative offset
        if matches!(child.style.position, Position::Relative | Position::Sticky) {
            apply_relative_offset(engine, child, child_font, content_w, root_font_px);
        }
    }

    let total_h = row_y.last().copied().unwrap_or(0.0) + row_heights.last().copied().unwrap_or(0.0);

    let ch = rbox
        .content_height
        .unwrap_or(intrinsic_grid_height.unwrap_or(total_h));

    // Collapsed margins: no pass-through
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
    node.layout.layout_dirty = false;

    let result = finish_grid(
        engine,
        node,
        rbox,
        content_x,
        content_y,
        content_w,
        ch,
        font_px,
        root_font_px,
        c.available_height,
        false,
    );
    layout_abs_children(
        engine,
        node,
        font_px,
        root_font_px,
        Some(AbsGridAreas {
            x: content_x,
            y: content_y,
            col_x: &col_x,
            col_w: &col_px,
            row_y: &row_y,
            row_h: &row_heights,
            explicit: [n_explicit_cols.saturating_sub(origins[0]), n_explicit_rows],
            origins,
        }),
    );
    result
}

// ─── Placement helpers ────────────────────────────────────────────────────────

fn build_area_map(
    areas: &[Vec<String>],
) -> std::collections::HashMap<String, (usize, usize, usize, usize)> {
    let mut map = std::collections::HashMap::new();
    for (r, row) in areas.iter().enumerate() {
        for (c, name) in row.iter().enumerate() {
            if name == "." {
                continue;
            }
            let e = map.entry(name.clone()).or_insert((c, c + 1, r, r + 1));
            if c < e.0 {
                e.0 = c;
            }
            if c + 1 > e.1 {
                e.1 = c + 1;
            }
            if r < e.2 {
                e.2 = r;
            }
            if r + 1 > e.3 {
                e.3 = r + 1;
            }
        }
    }
    map
}

fn placement_line_names(
    style: &ComputedStyle,
    areas: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
) -> (
    std::collections::HashMap<String, Vec<usize>>,
    std::collections::HashMap<String, Vec<usize>>,
) {
    let mut columns = style.grid_col_line_names.clone();
    let mut rows = style.grid_row_line_names.clone();
    for (name, &(cs, ce, rs, re)) in areas {
        for (suffix, col, row) in [("-start", cs, rs), ("-end", ce, re)] {
            let line_name = format!("{name}{suffix}");
            for (names, index) in [(&mut columns, col), (&mut rows, row)] {
                let indices = names.entry(line_name.clone()).or_default();
                indices.push(index);
                indices.sort_unstable();
                indices.dedup();
            }
        }
    }
    (columns, rows)
}

fn inherit_subgrid_line_names(
    local: &mut std::collections::HashMap<String, Vec<usize>>,
    parent: &std::collections::HashMap<String, Vec<usize>>,
    (start, end): (usize, usize),
    origin: usize,
) {
    #[cfg(test)]
    if subgrid_line_inheritance_tests::reference_enabled() {
        return subgrid_line_inheritance_tests::reference(local, parent, (start, end), origin);
    }
    for (name, indices) in parent {
        let mut inherited = indices.iter().filter_map(|&line| {
            #[cfg(test)]
            subgrid_line_inheritance_tests::record(0);
            let index = line + origin;
            if (start..=end).contains(&index) { Some(index - start) } else { None }
        }).peekable();
        if inherited.peek().is_none() { continue; }
        #[cfg(test)]
        subgrid_line_inheritance_tests::record(1);
        let entries = local.entry(name.clone()).or_default();
        entries.extend(inherited);
        #[cfg(test)]
        {
            subgrid_line_inheritance_tests::observe(entries);
            subgrid_line_inheritance_tests::record(2);
        }
        entries.sort_unstable();
        entries.dedup();
    }
}

#[cfg(test)]
mod subgrid_line_inheritance_tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct Work {
        // Index probes, cloned keys/entry requests, sort+dedup passes.
        counts: [usize; 3],
        peak_len: usize,
        peak_capacity: usize,
    }
    thread_local! {
        static REFERENCE: Cell<bool> = const { Cell::new(false) };
        static WORK: Cell<Work> = const { Cell::new(Work {
            counts: [0; 3], peak_len: 0, peak_capacity: 0,
        }) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
    pub(super) fn record(index: usize) {
        WORK.with(|work| {
            let mut value = work.get(); value.counts[index] += 1; work.set(value);
        });
    }
    pub(super) fn observe(entries: &Vec<usize>) {
        WORK.with(|work| {
            let mut value = work.get();
            value.peak_len = value.peak_len.max(entries.len());
            value.peak_capacity = value.peak_capacity.max(entries.capacity());
            work.set(value);
        });
    }
    fn measured<T>(reference: bool, run: impl FnOnce() -> T) -> (T, Work) {
        struct Restore(bool, Work);
        impl Drop for Restore {
            fn drop(&mut self) {
                REFERENCE.with(|flag| flag.set(self.0));
                WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(REFERENCE.with(|flag| flag.replace(reference)),
            WORK.with(|work| work.replace(Work::default())));
        let result = run();
        (result, WORK.with(Cell::get))
    }

    // Independent pre-batching algorithm; do not delegate to production helpers.
    pub(super) fn reference(local: &mut HashMap<String, Vec<usize>>,
        parent: &HashMap<String, Vec<usize>>, (start, end): (usize, usize), origin: usize,
    ) {
        for (name, indices) in parent {
            for &line in indices {
                record(0);
                let index = line + origin;
                if (start..=end).contains(&index) {
                    record(1);
                    let entries = local.entry(name.clone()).or_default();
                    entries.push(index - start);
                    observe(entries);
                    record(2);
                    entries.sort_unstable();
                    entries.dedup();
                }
            }
        }
    }

    #[test]
    fn subgrid_line_batch_exact_maps_occurrences_and_input_order() {
        for order in 0..3 {
            let mut edge = vec![8, 4, 4, 0, 2, 6];
            let mut lane: Vec<_> = (0..=200).collect();
            if order == 1 { edge.reverse(); lane.reverse(); }
            if order == 2 { edge.rotate_left(2); lane.rotate_left(71); }
            let mut pairs = vec![
                ("edge".to_owned(), edge), ("lane".to_owned(), lane),
                ("area-start".to_owned(), vec![0, 3, 6]),
                ("area-end".to_owned(), vec![2, 5, 8]),
                ("outside".to_owned(), vec![1000]), ("empty".to_owned(), Vec::new()),
            ];
            if order == 1 { pairs.reverse(); }
            let parent: HashMap<_, _> = pairs.into_iter().collect();
            let parent_before = parent.clone();
            let seed = HashMap::from([
                ("edge".to_owned(), vec![4, 0, 4, 2]),
                ("untouched".to_owned(), vec![9, 1, 9]),
                ("area-start".to_owned(), vec![8, 2, 8]),
            ]);
            for start in 0..=9 { for end in 0..=9 { for origin in 0..=3 {
                let mut expected = seed.clone();
                let mut actual = seed.clone();
                let (_, old) = measured(true, ||
                    inherit_subgrid_line_names(&mut expected, &parent, (start, end), origin));
                let (_, new) = measured(false, ||
                    inherit_subgrid_line_names(&mut actual, &parent, (start, end), origin));
                assert_eq!(actual, expected, "order={order} {start}..={end} origin={origin}");
                assert_eq!(new.counts[0], old.counts[0]);
                assert!(new.counts[1] <= old.counts[1] && new.counts[2] <= old.counts[2]);
                for name in ["edge", "edge 2", "2 edge", "-1 edge", "edge -2",
                    "lane 3", "lane 999", "area", "absent"] {
                    for is_end in [false, true] {
                        assert_eq!(lookup_placement_line(name, &actual, is_end),
                            lookup_placement_line(name, &expected, is_end));
                    }
                }
            } } }
            assert_eq!(parent, parent_before);
        }
    }

    #[test]
    fn subgrid_line_batch_exact_work_nohit_and_reserved_storage() {
        let parent = HashMap::from([("track".to_owned(), (0..=128).collect())]);
        let mut old = HashMap::new();
        let mut actual = HashMap::new();
        let (_, old_work) = measured(true, ||
            inherit_subgrid_line_names(&mut old, &parent, (0, 128), 0));
        let (_, new_work) = measured(false, ||
            inherit_subgrid_line_names(&mut actual, &parent, (0, 128), 0));
        assert_eq!(actual, old);
        assert_eq!(old_work.counts, [129, 129, 129]);
        assert_eq!(new_work.counts, [129, 1, 1]);

        let mut entries = Vec::with_capacity(256);
        entries.extend([9, 1, 9]);
        let pointer = entries.as_ptr();
        let capacity = entries.capacity();
        let mut local = HashMap::from([("track".to_owned(), entries)]);
        for span in [(129, 200), (20, 10)] {
            let (_, work) = measured(false, ||
                inherit_subgrid_line_names(&mut local, &parent, span, 0));
            assert_eq!(work.counts, [129, 0, 0]);
            assert_eq!(local["track"], [9, 1, 9]);
            assert_eq!(local["track"].as_ptr(), pointer);
            assert_eq!(local["track"].capacity(), capacity);
            assert_eq!(local.len(), 1);
        }
        let singleton = HashMap::from([("track".to_owned(), vec![64])]);
        let (_, work) = measured(false, ||
            inherit_subgrid_line_names(&mut local, &singleton, (64, 64), 0));
        assert_eq!(work.counts, [1, 1, 1]);
        assert_eq!(local["track"], [0, 1, 9]);
        assert_eq!(local["track"].as_ptr(), pointer);
        assert_eq!(local["track"].capacity(), capacity);
        assert!(!local.contains_key("missing"));
    }

    #[test]
    fn subgrid_line_batch_duplicate_capacity_tradeoff_is_explicit() {
        let repeats = 4096;
        let parent = HashMap::from([("track".to_owned(), vec![2; repeats])]);
        let run = |reference| {
            let mut entries = Vec::with_capacity(repeats + 4);
            entries.extend([0, 2, 4, 6]);
            let pointer = entries.as_ptr();
            let capacity = entries.capacity();
            let mut local = HashMap::from([("track".to_owned(), entries)]);
            let (_, work) = measured(reference, ||
                inherit_subgrid_line_names(&mut local, &parent, (0, 128), 0));
            assert_eq!(local["track"], [0, 2, 4, 6]);
            assert_eq!(local["track"].as_ptr(), pointer);
            assert_eq!(local["track"].capacity(), capacity);
            assert_eq!(work.peak_capacity, capacity);
            (local, work)
        };
        let (old, old_work) = run(true);
        let (actual, new_work) = run(false);
        assert_eq!(actual, old);
        assert_eq!(old_work.counts, [repeats, repeats, repeats]);
        assert_eq!(new_work.counts, [repeats, 1, 1]);
        assert_eq!(old_work.peak_len, 5);
        assert_eq!(new_work.peak_len, repeats + 4,
            "batching retains duplicates until its final dedup, not constant-size union storage");
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        let bits = |r: Rect| [r.x, r.y, r.w, r.h].map(f32::to_bits);
        let l = &node.layout;
        out.push(format!("{:?}", (&node.tag, &node.text, node.attributes.get("id"),
            [l.content_rect, l.padding_rect, l.border_rect, l.margin_rect].map(bits),
            [l.baseline, l.scroll_width, l.scroll_height, l.scroll_left, l.scroll_top,
                l.resolved_margin_top, l.resolved_margin_right, l.resolved_margin_bottom,
                l.resolved_margin_left].map(f32::to_bits),
            l.box_fragments.iter().copied().map(bits).collect::<Vec<_>>())));
        for line in &l.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                line.char_x.iter().copied().map(f32::to_bits).collect::<Vec<_>>(),
                line.visual_segments.iter().map(|segment| (segment.logical_start, segment.length,
                    segment.level, segment.x.to_bits(), segment.width.to_bits())).collect::<Vec<_>>(),
                line.has_clamped_continuation)));
        }
        out.push(format!("children={} shadow={}", node.children.len(), node.shadow_root.is_some()));
        for child in &node.children { geometry(child, out); }
        if let Some(shadow) = &node.shadow_root {
            out.push("shadow".to_owned());
            for child in &shadow.children { geometry(child, out); }
        }
    }

    #[test]
    fn subgrid_line_batch_nested_axes_resize_mutation_geometry_and_pixels_exact() {
        for axes in ["columns", "rows", "both"] {
            for mode in ["horizontal-tb", "vertical-rl"] {
                for direction in ["ltr", "rtl"] {
                    for scale in [1.0, 2.0] {
                        let columns = axes != "rows";
                        let rows = axes != "columns";
                        let col_tracks = if columns { "subgrid [track track] [track]" }
                            else { "repeat(6,minmax(0,1fr))" };
                        let row_tracks = if rows { "subgrid [row row] [row]" }
                            else { "repeat(6,24px)" };
                        let placement = if columns { "track 2 / track 4" } else { "1 / 3" };
                        let row_placement = if rows { "row 2 / row 4" } else { "1 / 3" };
                        let late = if columns { "track -2 / -1" } else { "4 / -1" };
                        let source = format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;\
                            font:14px/18px 'Rune Cache Fixture'}}#grid{{display:grid;width:96%;\
                            grid-template-columns:[edge-start] repeat(6,[track] minmax(0,1fr)) [edge-end];\
                            grid-template-rows:[row-start] repeat(6,[row] 24px) [row-end];\
                            gap:3.25px;writing-mode:{mode};direction:{direction}}}\
                            #sub,#deep{{display:grid;grid-template-columns:{col_tracks};grid-template-rows:{row_tracks};\
                            min-width:0;gap:5.125px}}#sub{{grid-column:1/7;grid-row:1/7}}\
                            #nested{{display:grid;grid-template-columns:repeat(6,[track] minmax(0,1fr));\
                            grid-template-rows:repeat(6,[row] 24px);min-width:0;grid-column:1/5;grid-row:1/5;gap:2.25px}}\
                            #deep{{grid-column:1/7;grid-row:1/7}}\
                            .item{{min-width:0;padding:1.125px;border:1px solid;background:#def}}\
                            #named{{grid-column:{placement};grid-row:{row_placement}}}\
                            #late{{grid-column:{late};grid-row:5/7}}</style>\
                            <main id=grid><section id=sub><section id=nested><section id=deep><div class=item id=named>\
                            <span>office ffi wrapping words</span></div></section></section><div class=item id=late>Later</div>\
                            </section></main>");
                        // One font owner for both paths; no Frame resize machinery is used.
                        let mut renderer = crate::Renderer::from_font_system(
                            crate::layout::inline_layout::cache_test_font_system(false));
                        renderer.use_tiles = false;
                        let mut run = |reference| measured(reference, || {
                            let mut engine = LayoutEngine::new();
                            engine.font_system = Some(&mut renderer.font_system);
                            engine.viewport_h = 360.0;
                            engine.scale = scale;
                            let mut doc = crate::parse_html(&source);
                            let mut snapshots = Vec::new();
                            for (pass, width) in [420.0, 270.0, 500.0, 360.0].into_iter().enumerate() {
                                if pass == 2 {
                                    let grid = doc.get_element_by_id("grid").unwrap();
                                    doc.set_style_property(grid, "grid-template-columns",
                                        "[edge-start] repeat(8,[track] minmax(0,1fr)) [edge-end]");
                                    doc.set_style_property(grid, "grid-template-rows",
                                        "[row-start] repeat(8,[row] 24px) [row-end]");
                                    let item = doc.get_element_by_id("named").unwrap();
                                    doc.set_style_property(item, "font-size", "17px");
                                }
                                if pass == 3 {
                                    let sub = doc.get_element_by_id("sub").unwrap();
                                    doc.set_style_property(sub, "grid-column", "2/8");
                                    doc.set_style_property(sub, "grid-row", "2/8");
                                    doc.set_style_property(sub, "column-gap", "7.375px");
                                }
                                WORK.with(|work| work.set(Work::default()));
                                engine.layout(&mut doc, width);
                                let work = WORK.with(Cell::get);
                                assert!(work.counts[0] > 0, "fixture must inherit named lines");
                                let named = crate::dom::query_selector(&doc.root, "#named").unwrap();
                                assert!(named.layout.border_rect.w > 0.0 && named.layout.border_rect.h > 0.0);
                                let mut snapshot = Vec::new();
                                geometry(&doc.root, &mut snapshot);
                                let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                                    (360.0 * scale) as u32).unwrap();
                                renderer.invalidate_display_list();
                                renderer.render(&mut doc, &mut pixels, scale);
                                assert!(pixels.pixels().iter().any(|pixel|
                                    pixel.red() < 240 || pixel.green() < 240 || pixel.blue() < 240));
                                snapshots.push((snapshot, pixels.data().to_vec(), work));
                            }
                            snapshots
                        }).0;
                        let expected = run(true);
                        let actual = run(false);
                        for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                            let label = format!("{axes}/{mode}/{direction}/DPR={scale}/pass={pass}");
                            assert_eq!(actual.0, expected.0, "exact geometry {label}");
                            assert_eq!(actual.1, expected.1, "exact pixels {label}");
                            assert_eq!(actual.2.counts[0], expected.2.counts[0], "same probes {label}");
                            assert!(actual.2.counts[1] < expected.2.counts[1], "fewer key clones {label}");
                            assert!(actual.2.counts[2] < expected.2.counts[2], "fewer normalizations {label}");
                        }
                    }
                }
            }
        }
    }
}

/// Decode a grid line value from parse_grid_line encoding.
/// Returns (is_span, value) where:
///   is_span=true, value=N  means "span N"
///   is_span=false, value=N means explicit line N (1-based positive, or negative from end)
///   value=0 means auto
fn decode_grid_line(raw: i32) -> (bool, i32) {
    if raw <= -10000 {
        // Span encoding: -(span_count + 10000)
        (true, -(raw + 10000))
    } else {
        (false, raw)
    }
}

/// Look up a named line in the line-name map. Returns the first matching line index.
fn lookup_named_line(
    name: &str,
    line_names: &std::collections::HashMap<String, Vec<usize>>,
) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    if let Some((first, last)) = name.split_once(char::is_whitespace) {
        let numbered = last
            .trim()
            .parse::<isize>()
            .map(|n| (first, n))
            .or_else(|_| first.parse::<isize>().map(|n| (last.trim(), n)));
        if let Ok((line_name, n)) = numbered {
            if n != 0 {
                if let Some(indices) = line_names.get(line_name) {
                    return if n > 0 {
                        indices.get(n as usize - 1).copied()
                    } else {
                        indices
                            .get(indices.len().checked_sub((-n) as usize)?)
                            .copied()
                    };
                }
            }
        }
    }
    if let Some(indices) = line_names.get(name) {
        return indices.first().copied();
    }
    None
}

fn lookup_placement_line(
    name: &str,
    line_names: &std::collections::HashMap<String, Vec<usize>>,
    is_end: bool,
) -> Option<usize> {
    // Grid 1 section 8.3: only a bare identifier tries its area edge first.
    // Numbered names count the authored name, even when area edges exist.
    if !name.is_empty() && !name.chars().any(char::is_whitespace) {
        let suffix = if is_end { "-end" } else { "-start" };
        if let Some(index) = lookup_named_line(&format!("{name}{suffix}"), line_names) {
            return Some(index);
        }
    }
    lookup_named_line(name, line_names)
}

fn set_grid_item_inline_extent(child: &mut WebCore, target_margin_box_w: f32, rbox: &ResolvedBox) {
    let border_w = (target_margin_box_w - rbox.margin_left - rbox.margin_right).max(0.0);
    child.layout.margin_rect.w = target_margin_box_w;
    child.layout.border_rect.w = border_w;
    child.layout.padding_rect.w = (border_w - rbox.border_left - rbox.border_right).max(0.0);
    child.layout.content_rect.w =
        (child.layout.padding_rect.w - rbox.padding_left - rbox.padding_right).max(0.0);
    child.layout.scroll_width = child.layout.scroll_width.max(child.layout.content_rect.w);
}

/// Resolve a grid line start value to a 0-based column/row index.
fn resolve_line_start(raw: i32, n_explicit: usize) -> usize {
    let (is_span, val) = decode_grid_line(raw);
    if is_span || val == 0 {
        return 0;
    } // span or auto → 0 (auto-placed later)
    if val > 0 {
        (val as usize).saturating_sub(1)
    } else {
        let from_end = (-val) as usize;
        (n_explicit + 1).saturating_sub(from_end)
    }
}

/// Resolve a grid line start, with named line fallback.
fn resolve_line_start_named(
    raw: i32,
    name: &str,
    n_explicit: usize,
    line_names: &std::collections::HashMap<String, Vec<usize>>,
) -> usize {
    // Try named line first if numeric is auto
    if raw == 0 && !name.is_empty() {
        if let Some(idx) = lookup_placement_line(name, line_names, false) {
            return idx;
        }
    }
    resolve_line_start(raw, n_explicit)
}

/// Resolve a grid line end value to a 0-based column/row index.
fn resolve_line_end(raw: i32, start: usize, n_explicit: usize) -> usize {
    let (is_span, val) = decode_grid_line(raw);
    if is_span {
        start + val as usize
    } else if val == 0 {
        start + 1 // auto
    } else if val > 0 {
        (val as usize).saturating_sub(1).max(start + 1)
    } else {
        let from_end = (-val) as usize;
        let line = (n_explicit + 1).saturating_sub(from_end);
        line.max(start + 1)
    }
}

/// Resolve a grid line end, with named line fallback.
fn resolve_line_end_named(
    raw: i32,
    name: &str,
    start: usize,
    n_explicit: usize,
    line_names: &std::collections::HashMap<String, Vec<usize>>,
) -> usize {
    // Try named line first if numeric is auto
    if raw == 0 && !name.is_empty() {
        if let Some(idx) = lookup_placement_line(name, line_names, true) {
            return idx.max(start + 1);
        }
    }
    resolve_line_end(raw, start, n_explicit)
}

fn is_explicitly_placed(
    child: &WebCore,
    _area_map: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
    col_line_names: &std::collections::HashMap<String, Vec<usize>>,
    row_line_names: &std::collections::HashMap<String, Vec<usize>>,
) -> bool {
    if !child.style.grid_area.is_empty() {
        return lookup_placement_line(&child.style.grid_area, col_line_names, false).is_some()
            && lookup_placement_line(&child.style.grid_area, row_line_names, false).is_some();
    }
    let (cs_span, cs_val) = decode_grid_line(child.style.grid_column_start);
    let (rs_span, rs_val) = decode_grid_line(child.style.grid_row_start);
    // Column is definite if it has a numeric value OR a resolvable named line
    let col_definite = (!cs_span && cs_val != 0)
        || (!child.style.grid_column_start_name.is_empty()
            && lookup_placement_line(&child.style.grid_column_start_name, col_line_names, false)
                .is_some());
    let row_definite = (!rs_span && rs_val != 0)
        || (!child.style.grid_row_start_name.is_empty()
            && lookup_placement_line(&child.style.grid_row_start_name, row_line_names, false)
                .is_some());
    col_definite && row_definite
}

/// Resolve placement to (col_start, col_end, row_start, row_end), all 0-based.
fn resolve_axis_lines(
    start_raw: i32,
    end_raw: i32,
    start_name: &str,
    end_name: &str,
    explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>,
) -> (isize, isize) {
    let line = |raw, name: &str, is_end| {
        let (span, value) = decode_grid_line(raw);
        if span { return None; }
        if value != 0 {
            let position = if value > 0 { value as isize - 1 }
                else { explicit as isize + 1 + value as isize };
            return Some(position.clamp(-(MAX_GRID_SPAN as isize), explicit.max(MAX_GRID_SPAN) as isize));
        }
        lookup_placement_line(name, names, is_end).map(|v| v as isize)
    };
    let (start_span, start_value) = decode_grid_line(start_raw);
    let (end_span, end_value) = decode_grid_line(end_raw);
    let span = |value: i32| value.max(1).min(MAX_GRID_SPAN as i32) as isize;
    match (line(start_raw, start_name, false), line(end_raw, end_name, true)) {
        (Some(start), Some(end)) if start != end => (start.min(end), start.max(end)),
        (Some(start), _) => (start, start + if end_span { span(end_value) } else { 1 }),
        (_, Some(end)) => (end - if start_span { span(start_value) } else { 1 }, end),
        _ => (0, if start_span { span(start_value) } else if end_span { span(end_value) } else { 1 }),
    }
}

fn resolve_placement_with_origin(
    child: &WebCore,
    _area_map: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
    n_cols: usize,
    n_rows: usize,
    col_names: &std::collections::HashMap<String, Vec<usize>>,
    row_names: &std::collections::HashMap<String, Vec<usize>>,
    origins: [usize; 2],
) -> (usize, usize, usize, usize) {
    let area = &child.style.grid_area;
    let (cs, ce) = resolve_axis_lines(child.style.grid_column_start, child.style.grid_column_end,
        if area.is_empty() { &child.style.grid_column_start_name } else { area },
        if area.is_empty() { &child.style.grid_column_end_name } else { area }, n_cols, col_names);
    let (rs, re) = resolve_axis_lines(child.style.grid_row_start, child.style.grid_row_end,
        if area.is_empty() { &child.style.grid_row_start_name } else { area },
        if area.is_empty() { &child.style.grid_row_end_name } else { area }, n_rows, row_names);
    ((cs + origins[0] as isize).max(0) as usize, (ce + origins[0] as isize).max(1) as usize,
     (rs + origins[1] as isize).max(0) as usize, (re + origins[1] as isize).max(1) as usize)
}

fn resolve_placement(
    child: &WebCore,
    _area_map: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
    n_cols: usize,
    n_rows: usize,
    col_line_names: &std::collections::HashMap<String, Vec<usize>>,
    row_line_names: &std::collections::HashMap<String, Vec<usize>>,
) -> (usize, usize, usize, usize) {
    // A bare grid-area uses the same edge-name precedence as the longhands.
    if !child.style.grid_area.is_empty() {
        let name = &child.style.grid_area;
        let cs = resolve_line_start_named(0, name, n_cols, col_line_names);
        let ce = resolve_line_end_named(0, name, cs, n_cols, col_line_names);
        let rs = resolve_line_start_named(0, name, n_rows, row_line_names);
        let re = resolve_line_end_named(0, name, rs, n_rows, row_line_names);
        return (cs, ce, rs, re);
    }

    let cs = resolve_line_start_named(
        child.style.grid_column_start,
        &child.style.grid_column_start_name,
        n_cols,
        col_line_names,
    );
    let ce = resolve_line_end_named(
        child.style.grid_column_end,
        &child.style.grid_column_end_name,
        cs,
        n_cols,
        col_line_names,
    );
    let rs = resolve_line_start_named(
        child.style.grid_row_start,
        &child.style.grid_row_start_name,
        n_rows,
        row_line_names,
    );
    let re = resolve_line_end_named(
        child.style.grid_row_end,
        &child.style.grid_row_end_name,
        rs,
        n_rows,
        row_line_names,
    );

    (cs, ce, rs, re)
}

/// Maximum grid span/row/col to prevent pathological allocation.
const MAX_GRID_SPAN: usize = 200;

fn get_span_col(child: &WebCore) -> usize {
    let (end_is_span, end_val) = decode_grid_line(child.style.grid_column_end);
    if end_is_span {
        return end_val as usize;
    }
    let (start_is_span, start_val) = decode_grid_line(child.style.grid_column_start);
    if start_is_span {
        return start_val as usize;
    }
    if child.style.grid_column_end > 0 && child.style.grid_column_start > 0 {
        (child.style.grid_column_end - child.style.grid_column_start).max(1) as usize
    } else {
        1
    }
}

fn get_span_row(child: &WebCore) -> usize {
    let (end_is_span, end_val) = decode_grid_line(child.style.grid_row_end);
    if end_is_span {
        return end_val as usize;
    }
    let (start_is_span, start_val) = decode_grid_line(child.style.grid_row_start);
    if start_is_span {
        return start_val as usize;
    }
    if child.style.grid_row_end > 0 && child.style.grid_row_start > 0 {
        (child.style.grid_row_end - child.style.grid_row_start).max(1) as usize
    } else {
        1
    }
}

fn re_from(p: &(usize, usize, usize, usize)) -> usize {
    p.3
}

fn n_rows_from_template(row_tracks: &[GridTrackSize]) -> usize {
    if !row_tracks.is_empty() {
        row_tracks.len()
    } else {
        1
    }
}

fn ensure_row(occ: &mut Vec<Vec<bool>>, row: usize, n_cols: usize) {
    let row = row.min(MAX_GRID_SPAN);
    let n_cols = n_cols.min(MAX_GRID_SPAN).max(1);
    #[cfg(test)]
    if GRID_REPEAT_OCCUPANCY_ROW_SCAN.with(|flag| flag.get()) {
        while occ.len() <= row { occ.push(vec![false; n_cols]); }
        for r in occ.iter_mut() {
            GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.set(visits.get() + 1));
            while r.len() < n_cols { r.push(false); }
        }
        return;
    }
    // Placement matrices start rectangular and column counts only grow within
    // a pass. Keep new rows at that width; unchanged probes need no row walk.
    let previous_width = occ.first().map_or(0, Vec::len);
    while occ.len() <= row {
        occ.push(vec![false; n_cols.max(previous_width)]);
    }
    if n_cols <= previous_width { return; }
    // Extend existing rows if n_cols grew
    for r in occ.iter_mut() {
        #[cfg(test)]
        GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.set(visits.get() + 1));
        while r.len() < n_cols {
            r.push(false);
        }
    }
}

// ─── Track resolution ────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct GridTrackLengthContext {
    query: QueryContainerSizes,
    viewport_w: f32,
    viewport_h: f32,
}

impl GridTrackLengthContext {
    fn from_engine(engine: &LayoutEngine) -> Self {
        Self {
            query: engine.query_container_sizes.get(),
            viewport_w: engine.viewport_w,
            viewport_h: engine.viewport_h,
        }
    }

    fn resolve(self, length: &CssLength, font_px: f32, container: f32, root_font_px: f32) -> f32 {
        length.resolve_query_vp(
            font_px,
            container,
            root_font_px,
            self.viewport_w,
            self.viewport_h,
            self.query,
        )
    }
}

/// Resolve auto-repeat and other tracks to a final list.
fn resolve_track_sizes(
    tracks: &[GridTrackSize],
    auto_repeat: &[GridTrackSize],
    container: f32,
    font_px: f32,
    root_font_px: f32,
    lengths: GridTrackLengthContext,
) -> Vec<GridTrackSize> {
    resolve_track_sizes_with_gap(
        tracks,
        auto_repeat,
        container,
        font_px,
        root_font_px,
        0.0,
        lengths,
    )
}

fn resolve_track_sizes_with_gap(
    tracks: &[GridTrackSize],
    auto_repeat: &[GridTrackSize],
    container: f32,
    font_px: f32,
    root_font_px: f32,
    gap: f32,
    lengths: GridTrackLengthContext,
) -> Vec<GridTrackSize> {
    let mut result = Vec::new();
    let mut repeat_count = None;
    for t in tracks {
        if t.kind == GridTrackKind::Auto && t.value == -1.0 {
            // Auto-fill/fit placeholder — expand using auto_repeat_columns
            if !auto_repeat.is_empty() {
                // For auto-fill/fit, use the minimum track size to determine count.
                // minmax(200px, 1fr) → min is 200px, that determines how many fit.
                let count = *repeat_count.get_or_insert_with(|| auto_repeat_count(
                    auto_repeat, container, font_px, root_font_px, gap, lengths));
                for _ in 0..count {
                    for rt in auto_repeat {
                        result.push(rt.clone());
                    }
                }
            }
        } else {
            result.push(t.clone());
        }
    }
    if result.is_empty() && !auto_repeat.is_empty() {
        // Only auto-repeat — use minimum track sizes
        let count = *repeat_count.get_or_insert_with(|| auto_repeat_count(
            auto_repeat, container, font_px, root_font_px, gap, lengths));
        for _ in 0..count {
            for rt in auto_repeat {
                result.push(rt.clone());
            }
        }
    }
    result
}

fn auto_repeat_count(
    tracks: &[GridTrackSize], container: f32, font_px: f32, root_font_px: f32,
    gap: f32, lengths: GridTrackLengthContext,
) -> usize {
    #[cfg(test)]
    GRID_REPEAT_COUNT_RESOLUTIONS.with(|calls| calls.set(calls.get() + 1));
    let mut total_min = 0.0f32;
    for track in tracks {
        let px = if track.kind == GridTrackKind::MinMax {
            let minimum = grid_track_component(track.min_kind, track.min_value,
                track.min_calc_length.clone());
            let px = track_to_px_with_context(&minimum, container, font_px, root_font_px, lengths);
            if px > 0.0 { px } else {
                track_to_px_with_context(track, container, font_px, root_font_px, lengths).max(50.0)
            }
        } else {
            let px = track_to_px_with_context(track, container, font_px, root_font_px, lengths);
            if px > 0.0 { px } else { 50.0 }
        };
        total_min += px;
    }
    // N patterns and N-1 gutters must fit; preserve the existing 100-repeat bound.
    ((container + gap) / (total_min.max(1.0) + gap)).floor().max(1.0).min(100.0) as usize
}

/// Convert a single track to approximate pixel value for auto-fill estimation.
pub fn track_to_px(track: &GridTrackSize, container: f32, font_px: f32, root_font_px: f32) -> f32 {
    track_to_px_with_context(
        track,
        container,
        font_px,
        root_font_px,
        GridTrackLengthContext {
            query: QueryContainerSizes::default(),
            viewport_w: 0.0,
            viewport_h: 0.0,
        },
    )
}

fn track_to_px_with_context(
    track: &GridTrackSize,
    container: f32,
    font_px: f32,
    root_font_px: f32,
    lengths: GridTrackLengthContext,
) -> f32 {
    match track.kind {
        GridTrackKind::Fixed => track.value,
        GridTrackKind::Percent => track.value / 100.0 * container,
        GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent => 0.0,
        GridTrackKind::Fractional => 0.0, // resolved below
        GridTrackKind::MinMax => {
            // Use max value
            let max_t = grid_track_component(
                track.max_kind,
                track.max_value,
                track.max_calc_length.clone(),
            );
            track_to_px_with_context(&max_t, container, font_px, root_font_px, lengths)
        }
        GridTrackKind::FitContent => {
            // fit-content(X) = min(max-content, max(min-content, X))
            // For track_to_px we return the clamp limit (X resolved as length/percentage)
            if track.max_kind == GridTrackKind::Percent {
                track.max_value / 100.0 * container
            } else if track.max_kind == GridTrackKind::Calc {
                track
                    .max_calc_length
                    .as_ref()
                    .map(|l| lengths.resolve(l, font_px, container, root_font_px))
                    .unwrap_or(track.value)
            } else {
                track.value
            }
        }
        GridTrackKind::Subgrid => 0.0,
        GridTrackKind::Calc => {
            if let Some(ref len) = track.calc_length {
                lengths.resolve(len, font_px, container, root_font_px)
            } else {
                0.0
            }
        }
    }
}

fn grid_track_component(
    kind: GridTrackKind,
    value: f32,
    calc_length: Option<CssLength>,
) -> GridTrackSize {
    GridTrackSize {
        kind,
        value,
        calc_length,
        ..Default::default()
    }
}

fn track_contains_percentage(track: &GridTrackSize) -> bool {
    track.kind == GridTrackKind::Percent
        || track
            .calc_length
            .as_ref()
            .is_some_and(CssLength::has_percentage)
        || track.min_kind == GridTrackKind::Percent
        || track.max_kind == GridTrackKind::Percent
        || track
            .min_calc_length
            .as_ref()
            .is_some_and(CssLength::has_percentage)
        || track
            .max_calc_length
            .as_ref()
            .is_some_and(CssLength::has_percentage)
}

struct RowContentInputs {
    single_maxima: Vec<Option<f32>>,
    single_intrinsic_maximum: Vec<bool>,
    content_maximum: Vec<bool>,
    spanning_maxima: Vec<(usize, usize, f32)>,
}

impl RowContentInputs {
    fn new(count: usize, tracks: &[GridTrackSize], auto_track: &GridTrackSize,
        contributions: &[(usize, usize, f32)]) -> Self {
        #[cfg(test)]
        GRID_ROW_CONTENT_INPUT_WORK.with(|work| {
            let mut counts = work.get(); counts[0] += 1; work.set(counts);
        });
        let mut single_maxima = vec![None::<f32>; count];
        let mut spanning_maxima = Vec::new();
        for &(start, end, height) in contributions {
            #[cfg(test)]
            GRID_ROW_CONTENT_INPUT_WORK.with(|work| {
                let mut counts = work.get(); counts[1] += 1; work.set(counts);
            });
            if end == start + 1 && start < count && height > 0.0 {
                single_maxima[start] = Some(single_maxima[start].unwrap_or(0.0).max(height));
            } else if end.saturating_sub(start) > 1 {
                spanning_maxima.push((start, end, height));
                #[cfg(test)]
                GRID_ROW_CONTENT_INPUT_WORK.with(|work| {
                    let mut counts = work.get(); counts[3] += 1; work.set(counts);
                });
            }
        }
        let mut single_intrinsic_maximum = Vec::with_capacity(count);
        let mut content_maximum = Vec::with_capacity(count);
        for index in 0..count {
            #[cfg(test)]
            GRID_ROW_CONTENT_INPUT_WORK.with(|work| {
                let mut counts = work.get(); counts[2] += 1; work.set(counts);
            });
            let track = tracks.get(index).unwrap_or(auto_track);
            let maximum = if track.kind == GridTrackKind::MinMax { track.max_kind } else { track.kind };
            single_intrinsic_maximum.push(matches!(maximum,
                GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent | GridTrackKind::FitContent));
            content_maximum.push(matches!(track.kind, GridTrackKind::Auto | GridTrackKind::FitContent)
                || track.kind == GridTrackKind::MinMax
                    && matches!(track.max_kind, GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent));
        }
        Self { single_maxima, single_intrinsic_maximum, content_maximum, spanning_maxima }
    }
}

fn resolve_row_content_sizes(
    sizes: &mut [f32],
    spans: &mut [(usize, usize, f32)],
    tracks: &[GridTrackSize],
    auto_track: &GridTrackSize,
    basis: Option<f32>,
    gap: f32,
    font_px: f32,
    root_font_px: f32,
    lengths: GridTrackLengthContext,
    max_content_spans: &[(usize, usize, f32)],
    scratch: &mut TrackGrowthScratch,
    prepared: Option<&mut RowContentInputs>,
) {
    let mut owned_inputs;
    let inputs = if let Some(inputs) = prepared { inputs } else {
        owned_inputs = RowContentInputs::new(sizes.len(), tracks, auto_track, max_content_spans);
        &mut owned_inputs
    };
    debug_assert_eq!(inputs.single_maxima.len(), sizes.len());
    let resolve_fixed = |kind, value, calc: Option<&CssLength>| {
        let fixed = match kind {
            GridTrackKind::Fixed => true,
            GridTrackKind::Percent => basis.is_some(),
            GridTrackKind::Calc => basis.is_some() || !calc.is_some_and(CssLength::has_percentage),
            _ => false,
        };
        fixed.then(|| {
            resolve_track_component_px(
                kind,
                value,
                value,
                calc,
                basis.unwrap_or(0.0),
                font_px,
                root_font_px,
                0.0,
                0.0,
                lengths,
            )
            .max(0.0)
        })
    };
    let mut limits = vec![f32::INFINITY; sizes.len()];
    let eligible: Vec<bool> = sizes
        .iter_mut()
        .enumerate()
        .map(|(index, size)| {
            let track = tracks.get(index).unwrap_or(auto_track);
            if track.kind == GridTrackKind::MinMax {
                let minimum = resolve_fixed(
                    track.min_kind,
                    track.min_value,
                    track.min_calc_length.as_ref(),
                );
                let maximum = resolve_fixed(
                    track.max_kind,
                    track.max_value,
                    track.max_calc_length.as_ref(),
                );
                if let Some(minimum) = minimum {
                    *size = minimum;
                }
                if let Some(maximum) = maximum {
                    if matches!(track.min_kind, GridTrackKind::MinContent | GridTrackKind::MaxContent) {
                        // Intrinsic minima establish the base; the maximum must
                        // yield to it, not cap it (Grid 12.5, non-spanning items).
                        limits[index] = maximum.max(*size);
                    } else {
                        limits[index] = maximum.max(minimum.unwrap_or(0.0));
                        *size = size.min(limits[index]);
                    }
                }
                return minimum.is_none();
            }
            if let Some(fixed) = resolve_fixed(track.kind, track.value, track.calc_length.as_ref())
            {
                *size = fixed;
                limits[index] = fixed;
                false
            } else {
                true
            }
        })
        .collect();
    // Non-spanning items establish intrinsic growth limits before spanning
    // minima are distributed (Grid 1, 11.5). An empty track remains growable.
    let mut base_limits = limits.clone();
    for (index, maximum) in inputs.single_maxima.iter().copied().enumerate() {
        if inputs.single_intrinsic_maximum[index]
            && let Some(maximum) = maximum
        {
            base_limits[index] = base_limits[index].min(maximum.max(sizes[index]));
        }
    }
    grow_spanning_contributions_with_scratch(sizes, spans, gap, Some((tracks, auto_track)), Some(&eligible), Some(&base_limits),
        SpanGrowthPurpose::BaseSizes(IntrinsicGrowthPhase::Minimum), scratch);
    // The fit-content argument limits growth, not the automatic minimum.
    for (index, size) in sizes.iter().enumerate() {
        let track = tracks.get(index).unwrap_or(auto_track);
        if track.kind == GridTrackKind::FitContent
            && let Some(cap) = resolve_fixed(track.max_kind, track.max_value, track.max_calc_length.as_ref())
        {
            limits[index] = cap.max(*size);
        }
    }
    // Auto minima and intrinsic growth limits are different contributions.
    // Keep the latter out of the base size so definite space can constrain it.
    let content_maximum = &inputs.content_maximum;
    if content_maximum.iter().any(|maximum| *maximum) {
        let mut growth = sizes.to_vec();
        for (index, maximum) in inputs.single_maxima.iter().copied().enumerate() {
            if content_maximum[index] && let Some(maximum) = maximum {
                growth[index] = growth[index].max(maximum).min(limits[index]);
            }
        }
        grow_spanning_contributions_with_scratch(&mut growth, &mut inputs.spanning_maxima, gap,
            Some((tracks, auto_track)), Some(content_maximum), Some(&limits),
            SpanGrowthPurpose::GrowthLimits, scratch);
        for (index, maximum) in content_maximum.iter().enumerate() {
            if *maximum { limits[index] = growth[index].max(sizes[index]); }
        }
    }
    // In indefinite space, maximizing a non-flexible track uses its finite
    // growth limit, after spanning contributions have established base sizes.
    if basis.is_none() {
        for (size, limit) in sizes.iter_mut().zip(&limits) {
            if limit.is_finite() {
                *size = size.max(*limit);
            }
        }
    } else if let Some(container) = basis {
        for (size, limit) in sizes.iter().zip(&mut limits) {
            if !limit.is_finite() {
                *limit = *size;
            }
        }
        let free =
            container - gap * sizes.len().saturating_sub(1) as f32 - sizes.iter().sum::<f32>();
        maximize_track_sizes(sizes, &limits, free);
    }
}

fn maximize_track_sizes(base: &mut [f32], limits: &[f32], mut free: f32) {
    let mut open: Vec<usize> = (0..base.len()).filter(|&i| limits[i] > base[i]).collect();
    while free > 0.01 && !open.is_empty() {
        let share = free / open.len() as f32;
        let count = open.len();
        let mut used = 0.0;
        open.retain(|&i| {
            let room = limits[i] - base[i];
            let increase = room.min(share);
            base[i] += increase;
            used += increase;
            room > share
        });
        free -= used;
        if open.len() == count {
            break;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IntrinsicGrowthPhase {
    Minimum,
    MinContentMinimum,
    MaxContentMinimum,
    MinContentMaximum,
    MaxContentMaximum,
}

#[derive(Clone, Copy)]
enum SpanGrowthPurpose {
    BaseSizes(IntrinsicGrowthPhase),
    GrowthLimits,
}

#[derive(Default)]
struct TrackGrowthScratch {
    planned: Vec<f32>,
    increases: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SpanGrowthGroup {
    NonFlexible(usize),
    Flexible,
}

fn span_growth_group(
    tracks: Option<(&[GridTrackSize], &GridTrackSize)>,
    start: usize,
    end: usize,
) -> SpanGrowthGroup {
    #[cfg(test)]
    GRID_SPAN_CLASSIFICATION_WORK.with(|work| {
        let mut value = work.get(); value[0] += 1; work.set(value);
    });
    let crosses_flexible = tracks.is_some_and(|(explicit, implicit)| {
        (start..end).any(|index| {
            #[cfg(test)]
            GRID_SPAN_CLASSIFICATION_WORK.with(|work| {
                let mut value = work.get(); value[1] += 1; work.set(value);
            });
            let track = explicit.get(index).unwrap_or(implicit);
            track.kind == GridTrackKind::Fractional
                || track.kind == GridTrackKind::MinMax && track.max_kind == GridTrackKind::Fractional
        })
    });
    if crosses_flexible {
        SpanGrowthGroup::Flexible
    } else {
        SpanGrowthGroup::NonFlexible(end.saturating_sub(start))
    }
}

fn grow_spanning_contributions_limited(
    sizes: &mut [f32],
    spans: &mut [(usize, usize, f32)],
    gap: f32,
    tracks: Option<(&[GridTrackSize], &GridTrackSize)>,
    eligible: Option<&[bool]>,
    limits: Option<&[f32]>,
) {
    grow_spanning_contributions_with_scratch(sizes, spans, gap, tracks, eligible, limits,
        SpanGrowthPurpose::GrowthLimits, &mut TrackGrowthScratch::default());
}

fn grow_spanning_contributions_with_scratch(
    sizes: &mut [f32],
    spans: &mut [(usize, usize, f32)],
    gap: f32,
    tracks: Option<(&[GridTrackSize], &GridTrackSize)>,
    eligible: Option<&[bool]>,
    limits: Option<&[f32]>,
    purpose: SpanGrowthPurpose,
    scratch: &mut TrackGrowthScratch,
) {
    grow_spanning_contributions_in_group(sizes, spans, gap, tracks, eligible, limits,
        purpose, None, scratch);
}

// The column phase caller has already stably partitioned these endpoints by
// immutable track definitions. Eligibility and growth limits do not alter that
// classification; other callers retain the generic sorting route.
fn grow_spanning_contributions_in_group(
    sizes: &mut [f32],
    spans: &mut [(usize, usize, f32)],
    gap: f32,
    tracks: Option<(&[GridTrackSize], &GridTrackSize)>,
    eligible: Option<&[bool]>,
    limits: Option<&[f32]>,
    purpose: SpanGrowthPurpose,
    certified_group: Option<SpanGrowthGroup>,
    scratch: &mut TrackGrowthScratch,
) {
    #[cfg(test)]
    let certified_group = if GRID_CERTIFIED_SPAN_GROUP_DISABLED.with(|flag| flag.get()) {
        None
    } else { certified_group };
    if spans.is_empty() || sizes.is_empty() {
        return;
    }
    if certified_group.is_none() {
        spans.sort_by_key(|&(start, end, _)| span_growth_group(tracks, start, end));
    }
    scratch.planned.resize(sizes.len(), 0.0);
    if limits.is_some() { scratch.increases.resize(sizes.len(), 0.0); }
    let TrackGrowthScratch { planned, increases } = scratch;
    let mut first = 0;
    while first < spans.len() {
        let group = certified_group.unwrap_or_else(|| span_growth_group(tracks, spans[first].0, spans[first].1));
        let end_group = if certified_group.is_some() {
            spans.len()
        } else {
            let mut end = first + 1;
            while end < spans.len() && span_growth_group(tracks, spans[end].0, spans[end].1) == group {
                end += 1;
            }
            end
        };
        planned.fill(0.0);
        // Grid section 12.5: non-flexible spans grow by increasing span length;
        // all flexible spans see the same sizes and commit their maxima together.
        for &(start, end, want) in &spans[first..end_group] {
            if end <= start || end > sizes.len() {
                continue;
            }
            let extra =
                (want - sizes[start..end].iter().sum::<f32>() - gap * (end - start - 1) as f32).max(0.0);
            if extra <= 0.0 {
                continue;
            }
            let track_at = |index: usize| tracks.map(|(explicit, implicit)| explicit.get(index).unwrap_or(implicit));
            let is_flexible = |index: usize| {
                track_at(index).is_some_and(|track| {
                        track.kind == GridTrackKind::Fractional
                            || (track.kind == GridTrackKind::MinMax
                                && track.max_kind == GridTrackKind::Fractional)
                    })
            };
            let is_eligible = |index: usize| eligible.is_none_or(|eligible| eligible[index]);
            // Grid section 12.5 treats non-flexible neighbors as fixed when
            // the item crosses a flexible track, even if that track is ineligible.
            let crosses_flexible = if certified_group.is_some() {
                matches!(group, SpanGrowthGroup::Flexible)
            } else {
                (start..end).any(|index| {
                    #[cfg(test)]
                    GRID_SPAN_CLASSIFICATION_WORK.with(|work| {
                        let mut value = work.get(); value[2] += 1; work.set(value);
                    });
                    is_flexible(index)
                })
            };
            let selected = |index| is_eligible(index) && (!crosses_flexible || is_flexible(index));
            let eligible_count = (start..end).filter(|&index| selected(index)).count();
            if eligible_count == 0 {
                continue;
            }
            let factor = |index: usize| track_at(index).map_or(0.0, |track| {
                if track.kind == GridTrackKind::Fractional { track.value.max(0.0) }
                else if track.kind == GridTrackKind::MinMax && track.max_kind == GridTrackKind::Fractional { track.max_value.max(0.0) }
                else { 0.0 }
            });
            let needs_factor_sum = crosses_flexible;
            #[cfg(test)]
            let needs_factor_sum = needs_factor_sum || discarded_factor_tests::baseline_enabled();
            let factor_sum: f32 = if needs_factor_sum {
                (start..end).inspect(|_| {
                    #[cfg(test)]
                    discarded_factor_tests::record_visit();
                }).filter(|&index| selected(index)).map(factor).sum()
            } else { 0.0 };
            // Grid section 12.5: below one, allocate the fractional proportion
            // by factor and share the remainder equally among flexible tracks.
            let weight = |index: usize| {
                if !crosses_flexible { 1.0 / eligible_count as f32 }
                else if factor_sum >= 1.0 { factor(index) / factor_sum }
                else { factor(index) + (1.0 - factor_sum) / eligible_count as f32 }
            };
            if crosses_flexible && matches!(purpose, SpanGrowthPurpose::BaseSizes(_)) {
                // Flexible spans establish factor-proportional size floors,
                // not equal additions to already unequal single-track floors.
                // Keep non-affected tracks and gutters outside that budget.
                let budget = (want - gap * (end - start - 1) as f32
                    - (start..end).filter(|&index| !selected(index)).map(|index| sizes[index]).sum::<f32>()).max(0.0);
                for index in start..end {
                    if selected(index) {
                        let target = budget * weight(index);
                        let limit = limits.map_or(f32::INFINITY, |limits| limits[index]);
                        let increase = (target.min(limit) - sizes[index]).max(0.0);
                        planned[index] = planned[index].max(increase);
                    }
                }
                continue;
            }
            if limits.is_none() {
                for index in start..end {
                    if selected(index) {
                        planned[index] = planned[index].max(extra * weight(index));
                    }
                }
                continue;
            }
            increases[start..end].fill(0.0);
            let mut remaining = distribute_to_track_limits(sizes, increases, limits, start..end, extra, selected, weight);
            if remaining > 0.0 && matches!(purpose, SpanGrowthPurpose::BaseSizes(_)) {
                let non_affected = |index| !is_eligible(index) && (!crosses_flexible || is_flexible(index));
                remaining = distribute_to_track_limits(sizes, increases, limits, start..end, remaining, non_affected, weight);
            }
            if remaining > 0.0 && let SpanGrowthPurpose::BaseSizes(phase) = purpose {
                let preferred = |index: usize| track_at(index).is_some_and(|track| {
                    let maximum = if track.kind == GridTrackKind::MinMax { track.max_kind } else { track.kind };
                    if phase == IntrinsicGrowthPhase::MaxContentMinimum {
                        matches!(maximum, GridTrackKind::Auto | GridTrackKind::MaxContent | GridTrackKind::FitContent)
                    } else {
                        matches!(maximum, GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent | GridTrackKind::FitContent)
                    }
                });
                let has_preferred = (start..end).any(|index| selected(index) && preferred(index));
                let beyond = |index| selected(index) && (!has_preferred || preferred(index));
                let total_weight: f32 = (start..end).filter(|&index| beyond(index)).map(weight).sum();
                if total_weight > 0.0 {
                    for index in start..end {
                        if beyond(index) {
                            increases[index] += remaining * weight(index) / total_weight;
                        }
                    }
                }
            }
            for index in start..end {
                planned[index] = planned[index].max(increases[index]);
            }
        }
        for (size, increase) in sizes.iter_mut().zip(planned.iter()) {
            *size += increase;
        }
        first = end_group;
    }
}

#[cfg(test)]
mod discarded_factor_tests {
    use super::*;
    use std::sync::Arc;
    thread_local! {
        static BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static VISITS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }
    pub(super) fn baseline_enabled() -> bool { BASELINE.with(|flag| flag.get()) }
    pub(super) fn record_visit() {
        VISITS.with(|visits| { if let Some(count) = visits.get() { visits.set(Some(count + 1)); } });
    }
    struct Scope(bool, Option<usize>);
    impl Scope {
        fn enter(old: bool) -> Self {
            Self(BASELINE.with(|flag| flag.replace(old)), VISITS.with(|visits| visits.replace(Some(0))))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            BASELINE.with(|flag| flag.set(self.0)); VISITS.with(|visits| visits.set(self.1));
        }
    }

    #[test]
    fn grid_discarded_factor_scan_exact_track_bits_and_visits() {
        for (explicit, implicit, flexible) in [
            ("auto auto auto auto", "auto", false),
            ("20px minmax(0,40px) auto max-content", "auto", false),
            ("auto minmax(auto,0.25fr) auto auto", "auto", true),
            ("auto auto auto auto", "minmax(auto,2fr)", true),
        ] {
            let mut repeats = Vec::new();
            let tracks = crate::css::parse_track_list(explicit, &mut repeats);
            let auto = crate::css::parse_track_list(implicit, &mut repeats).remove(0);
            for purpose in [
                SpanGrowthPurpose::BaseSizes(IntrinsicGrowthPhase::Minimum),
                SpanGrowthPurpose::BaseSizes(IntrinsicGrowthPhase::MinContentMinimum),
                SpanGrowthPurpose::BaseSizes(IntrinsicGrowthPhase::MaxContentMinimum),
                SpanGrowthPurpose::BaseSizes(IntrinsicGrowthPhase::MinContentMaximum),
                SpanGrowthPurpose::BaseSizes(IntrinsicGrowthPhase::MaxContentMaximum),
                SpanGrowthPurpose::GrowthLimits,
            ] {
                for limited in [false, true] {
                    for eligible in [[true; 8], [false, true, false, true, false, true, false, true]] {
                        let run = |old| {
                            let _scope = Scope::enter(old);
                            let mut sizes = [1.25, 2.5, 3.75, 4.0, 1.0, 2.0, 3.0, 4.0];
                            let mut spans = [(0, 8, 400.125)];
                            let limits = [8.0, 30.0, 17.0, f32::INFINITY, 9.0, 12.0, 14.0, 15.0];
                            grow_spanning_contributions_with_scratch(&mut sizes, &mut spans, 0.125,
                                Some((&tracks, &auto)), Some(&eligible), limited.then_some(limits.as_slice()),
                                purpose, &mut TrackGrowthScratch::default());
                            (sizes.map(f32::to_bits), VISITS.with(|visits| visits.get().unwrap()))
                        };
                        let expected = run(true);
                        let actual = run(false);
                        assert_eq!(actual.0, expected.0, "{explicit}/{implicit}/limited{limited}");
                        assert_eq!(expected.1, 8);
                        assert_eq!(actual.1, if flexible { 8 } else { 0 });
                    }
                }
            }
        }
    }

    fn compare(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id, &actual.style),
            (&expected.tag, &expected.text, expected.node_id, &expected.style));
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "{} #{}", actual.tag, actual.node_id);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { compare(actual, expected); }
    }

    fn run(renderer: &mut crate::Renderer, seed: &Document, old: bool, scale: f32, callbacks: bool)
        -> (Vec<(WebCore, Vec<u8>)>, Vec<u32>, usize) {
        let _scope = Scope::enter(old);
        let mut doc = seed.clone();
        crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut renderer.font_system);
        engine.viewport_h = 240.0; engine.scale = scale;
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        if callbacks {
            let capture = calls.clone();
            engine.component_registry.register("widget", Arc::new(move |_, width| {
                capture.lock().unwrap().push(width.to_bits()); (31.25, 20.5)
            }), Arc::new(|_, _, _, _, _, _, _| {}));
        }
        let mut snapshots = Vec::new();
        for (pass, width) in [360.0, 360.0, 220.0, 360.0].into_iter().enumerate() {
            if pass == 2 {
                let grid = doc.get_element_by_id("grid").unwrap();
                doc.set_attribute(grid, "style", "grid-template-columns:minmax(0,1fr) auto auto;direction:rtl;font-size:19px");
            }
            engine.layout(&mut doc, width);
            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
            renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
            snapshots.push((doc.root.clone(), pixels.data().to_vec()));
        }
        let calls = calls.lock().unwrap().clone();
        (snapshots, calls, VISITS.with(|visits| visits.get().unwrap()))
    }

    #[test]
    fn grid_discarded_factor_scan_cold_warm_resize_fonts_callbacks_and_pixels() {
        let _environment = super::super::inline_layout::capture_font_metric_environment().install();
        super::super::inline_layout::set_font_metric_override("Later Grid Factor",
            super::super::inline_layout::FontMetricOverride { size_adjust: Some(1.25), ..Default::default() });
        let seed = crate::parse_html("<style>html{scrollbar-width:none}body{margin:0;font:16px/20px 'Later Grid Factor','Rune Cache Fixture'}\
            main{display:flex}#grid{display:grid;grid-template-columns:auto auto auto;gap:3px;width:90%}\
            .wide{grid-column:span 3;min-width:0;padding:2px;background:#ddeeff}\
            .pair{grid-column:span 2;min-width:0}widget{grid-column:span 2}</style>\
            <main><div id=grid><div class=wide>Wide neutral contribution words</div><div class=pair>Other content</div>\
            <div>Tail</div><widget></widget><div class=wide>Last row</div></div></main>");
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for callbacks in [false, true] {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut metrics = Vec::new();
                    for arrived in [false, true] {
                        if arrived {
                            let mut face = renderer.font_system.db().faces().next().unwrap().clone();
                            face.id = fontdb::ID::dummy();
                            face.families = vec![("Later Grid Factor".into(), fontdb::Language::English_UnitedStates)];
                            renderer.font_system.db_mut().push_face_info(face);
                        }
                        let expected = run(&mut renderer, &seed, true, scale, callbacks);
                        let actual = run(&mut renderer, &seed, false, scale, callbacks);
                        assert!(actual.2 < expected.2, "factor visits {} vs {}", actual.2, expected.2);
                        assert_eq!(actual.1, expected.1);
                        if callbacks { assert!(!actual.1.is_empty()); }
                        for (pass, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                            compare(&actual.0, &expected.0);
                            assert!(actual.1 == expected.1, "pixels DPR{scale}/tiles{tiled}/font{arrived}/pass{pass}");
                        }
                        let mut engine = LayoutEngine::new();
                        engine.font_system = Some(&mut renderer.font_system);
                        let mut style = ComputedStyle::default();
                        style.font_family = "Later Grid Factor, Rune Cache Fixture".into();
                        metrics.push(engine.measure_text_for_style("Wide neutral contribution", 16.0, &style).to_bits());
                    }
                    assert_ne!(metrics[0], metrics[1], "installed face must change actual metrics");
                }
            }
        }
    }
}

fn distribute_to_track_limits(
    sizes: &[f32],
    increases: &mut [f32],
    limits: Option<&[f32]>,
    range: std::ops::Range<usize>,
    mut remaining: f32,
    selected: impl Fn(usize) -> bool,
    weight: impl Fn(usize) -> f32,
) -> f32 {
    let capacity = |index: usize, increase: f32| {
        (limits.map_or(f32::INFINITY, |limits| limits[index]) - sizes[index] - increase).max(0.0)
    };
    while remaining > 0.0 {
        let active_weight: f32 = range.clone()
            .filter(|&index| selected(index) && capacity(index, increases[index]) > 0.0)
            .map(&weight).sum();
        if active_weight <= 0.0 {
            break;
        }
        let mut distributed = 0.0;
        for index in range.clone() {
            if selected(index) {
                let increase = (remaining * weight(index) / active_weight).min(capacity(index, increases[index]));
                increases[index] += increase;
                distributed += increase;
            }
        }
        if distributed <= 0.0 {
            break;
        }
        remaining = (remaining - distributed).max(0.0);
    }
    remaining
}

/// Resolve initialized intrinsic contributions, then maximize tracks, expand
/// flexible tracks, and stretch automatic tracks.
fn resolve_to_pixels(
    tracks: &[GridTrackSize],
    auto_cols: &GridTrackSize,
    container: f32,
    gap: f32,
    n_cols: usize,
    font_px: f32,
    root_font_px: f32,
    content_widths: &[f32],
    min_widths: &[f32],
    lengths: GridTrackLengthContext,
    stretch_auto_tracks: bool,
) -> Vec<f32> {
    let effective_n = tracks.len().max(n_cols);
    let total_gap = gap * effective_n.saturating_sub(1) as f32;

    // Per-track sizing state.
    let mut base = vec![0.0f32; effective_n];
    let mut limit = vec![0.0f32; effective_n];
    let mut fr_value = vec![0.0f32; effective_n];
    // A track only takes part in §12.7 "Stretch auto Tracks" when its MAX
    // sizing function is `auto` — a `min-content` or `max-content` track
    // freezes at its content size and leaves the leftover space unused.
    let mut max_is_auto = vec![false; effective_n];
    // Tracks Maximize (§12.6) may grow: everything whose growth limit exceeds
    // its base and that is not flexible (a flexible track's growth limit IS
    // its base size, so it is frozen from the start).

    let pct = |v: f32| v / 100.0 * container;

    for i in 0..effective_n {
        let mn = min_widths.get(i).copied().unwrap_or(0.0);
        let mx = content_widths.get(i).copied().unwrap_or(0.0).max(mn);
        let track = if i < tracks.len() {
            Some(&tracks[i])
        } else if auto_cols.kind != GridTrackKind::Auto {
            Some(auto_cols)
        } else {
            None
        };
        let t = match track {
            Some(t) => t,
            // Implicit track with `grid-auto-columns: auto`.
            None => {
                base[i] = mn;
                limit[i] = mx;
                max_is_auto[i] = true;
                continue;
            }
        };
        match t.kind {
            GridTrackKind::Fixed => {
                base[i] = t.value;
                limit[i] = t.value;
            }
            GridTrackKind::Percent => {
                base[i] = pct(t.value);
                limit[i] = base[i];
            }
            GridTrackKind::Calc => {
                let px = t
                    .calc_length
                    .as_ref()
                    .map(|l| lengths.resolve(l, font_px, container, root_font_px))
                    .unwrap_or(0.0);
                base[i] = px;
                limit[i] = px;
            }
            // `<flex>` is shorthand for `minmax(auto, <flex>)`: the base comes
            // from the content, the growth limit equals the base.
            GridTrackKind::Fractional => {
                fr_value[i] = t.value;
                base[i] = mn;
                limit[i] = mn;
            }
            GridTrackKind::Auto | GridTrackKind::Subgrid => {
                base[i] = mn;
                limit[i] = mx;
                max_is_auto[i] = true;
            }
            GridTrackKind::MinContent => {
                base[i] = mn;
                limit[i] = mn;
            }
            GridTrackKind::MaxContent => {
                base[i] = mx;
                limit[i] = mx;
            }
            GridTrackKind::FitContent => {
                // fit-content(x) = minmax(auto, max-content) clamped by x. Its
                // max sizing function is not `auto`, so §12.7 skips it.
                let clamp = resolve_track_component_px(
                    t.max_kind,
                    t.value,
                    t.max_value,
                    t.max_calc_length.as_ref(),
                    container,
                    font_px,
                    root_font_px,
                    mn,
                    mx,
                    lengths,
                );
                base[i] = mn;
                limit[i] = mx.min(clamp.max(mn));
            }
            GridTrackKind::MinMax => {
                base[i] = resolve_track_component_px(
                    t.min_kind,
                    t.min_value,
                    t.min_value,
                    t.min_calc_length.as_ref(),
                    container,
                    font_px,
                    root_font_px,
                    mn,
                    mx,
                    lengths,
                ).max(mn);
                if t.max_kind == GridTrackKind::Fractional {
                    fr_value[i] = t.max_value;
                    limit[i] = base[i];
                } else {
                    limit[i] = if matches!(t.max_kind, GridTrackKind::Auto | GridTrackKind::MinContent) {
                        mx
                    } else {
                        resolve_track_component_px(
                            t.max_kind,
                            t.max_value,
                            t.max_value,
                            t.max_calc_length.as_ref(),
                            container,
                            font_px,
                            root_font_px,
                            mn,
                            mx,
                            lengths,
                        )
                    };
                    if t.max_kind == GridTrackKind::Auto {
                        max_is_auto[i] = true;
                    }
                }
            }
        }
        if limit[i] < base[i] {
            limit[i] = base[i];
        }
        if base[i] < 0.0 {
            base[i] = 0.0;
        }
    }

    // ── §12.6 Maximize Tracks ────────────────────────────────────────────────
    // Distribute the free space equally to the base sizes, FREEZING each track
    // as it reaches its growth limit and continuing to grow the rest. One flat
    // share per track stretched a small `auto` column past its max-content
    // while a large sibling still needed room.
    let free = container - total_gap - base.iter().sum::<f32>();
    maximize_track_sizes(&mut base, &limit, free);

    // ── §12.8 Expand Flexible Tracks ─────────────────────────────────────────
    // ⛔ The leftover space for `fr` excludes the base sizes of the FLEXIBLE
    // tracks themselves. Counting a `minmax(50px, 1fr)` base against it charged
    // that track twice — once as free space and again as an fr share — so
    // `minmax(50px,1fr) 1fr` in a 300px grid gave 125 where Chrome gives 150,
    // and `repeat(auto-fill, minmax(80px,1fr))` never grew past 80.
    let fraction = find_fr_size(&base, &fr_value, container - total_gap);
    expand_fr_tracks(&mut base, &fr_value, fraction);

    // ── §12.7 Stretch auto Tracks ────────────────────────────────────────────
    // The remaining definite free space is divided equally among the tracks
    // whose MAX sizing function is `auto`, but only for `justify-content: normal`.
    let stretch: Vec<usize> = if stretch_auto_tracks {
        (0..effective_n).filter(|&i| max_is_auto[i]).collect()
    } else {
        Vec::new()
    };
    if !stretch.is_empty() {
        let leftover = container - total_gap - base.iter().sum::<f32>();
        if leftover > 0.01 {
            let share = leftover / stretch.len() as f32;
            for i in stretch {
                base[i] += share;
            }
        }
    }

    for v in base.iter_mut() {
        if *v < 0.0 {
            *v = 0.0;
        }
    }
    base
}

/// CSS Grid's "find the size of an fr", shared by both axes. Zero factors
/// retain their base; factors below one leave the specified fraction unfilled.
fn find_fr_size(base: &[f32], factors: &[f32], space: f32) -> f32 {
    if !factors.iter().any(|factor| *factor > 0.0) {
        return 0.0;
    }
    let mut flexible: Vec<bool> = factors.iter().map(|factor| *factor > 0.0).collect();
    loop {
        let mut leftover = space;
        let mut sum = 0.0;
        for i in 0..base.len() {
            if flexible[i] {
                sum += factors[i];
            } else {
                leftover -= base[i];
            }
        }
        let fraction = leftover.max(0.0) / sum.max(1.0);
        let mut froze = false;
        for i in 0..base.len() {
            if flexible[i] && fraction * factors[i] < base[i] {
                flexible[i] = false;
                froze = true;
            }
        }
        if !froze {
            return fraction;
        }
    }
}

fn expand_fr_tracks(base: &mut [f32], factors: &[f32], fraction: f32) {
    for (base, factor) in base.iter_mut().zip(factors) {
        *base = base.max(fraction * factor);
    }
}

fn definite_row_track_size(
    track: &GridTrackSize,
    basis: Option<f32>,
    font_px: f32,
    root_font_px: f32,
    lengths: GridTrackLengthContext,
) -> Option<f32> {
    let resolve = |kind, value, length: Option<&CssLength>| {
        let definite = match kind {
            GridTrackKind::Fixed => true,
            GridTrackKind::Percent => basis.is_some(),
            GridTrackKind::Calc => basis.is_some() || !length.is_some_and(CssLength::has_percentage),
            _ => false,
        };
        definite.then(|| resolve_track_component_px(kind, value, value, length,
            basis.unwrap_or(0.0), font_px, root_font_px, 0.0, 0.0, lengths).max(0.0))
    };
    if track.kind == GridTrackKind::MinMax {
        let minimum = resolve(track.min_kind, track.min_value, track.min_calc_length.as_ref())?;
        let maximum = resolve(track.max_kind, track.max_value, track.max_calc_length.as_ref())?;
        (maximum <= minimum).then_some(minimum)
    } else {
        resolve(track.kind, track.value, track.calc_length.as_ref())
    }
}

fn resolve_track_component_px(
    kind: GridTrackKind,
    value: f32,
    fallback_value: f32,
    calc_length: Option<&CssLength>,
    container: f32,
    font_px: f32,
    root_font_px: f32,
    min_content: f32,
    max_content: f32,
    lengths: GridTrackLengthContext,
) -> f32 {
    match kind {
        GridTrackKind::Fixed => value,
        GridTrackKind::Percent => value / 100.0 * container,
        GridTrackKind::Calc => calc_length
            .map(|l| lengths.resolve(l, font_px, container, root_font_px))
            .unwrap_or(fallback_value),
        GridTrackKind::MinContent => min_content,
        GridTrackKind::MaxContent => max_content,
        GridTrackKind::Auto | GridTrackKind::Subgrid => min_content,
        GridTrackKind::Fractional => min_content,
        GridTrackKind::FitContent => fallback_value,
        GridTrackKind::MinMax => fallback_value,
    }
}

fn span_width(
    col_px: &[f32],
    _col_x: &[f32],
    cs: usize,
    ce: usize,
    col_gap: f32,
    fallback: f32,
) -> f32 {
    #[cfg(test)]
    GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.set(calls.get() + 1));
    if col_px.is_empty() {
        return fallback;
    }
    let cs = cs.min(col_px.len().saturating_sub(1));
    let ce = ce.min(col_px.len());
    if cs >= ce {
        return col_px.get(cs).copied().unwrap_or(fallback);
    }
    let w: f32 = col_px[cs..ce].iter().sum::<f32>() + col_gap * (ce - cs).saturating_sub(1) as f32;
    w
}

// ─── Alignment helpers ────────────────────────────────────────────────────────

/// A track takes part in §12.7 "Stretch auto Tracks" only when its MAX sizing
/// function is `auto`. A `min-content` / `max-content` / fixed / `fr` track
/// freezes at the size it was given and leaves the leftover space unused.
fn track_max_is_auto(t: &GridTrackSize) -> bool {
    match t.kind {
        GridTrackKind::Auto => true,
        GridTrackKind::MinMax => t.max_kind == GridTrackKind::Auto,
        _ => false,
    }
}

fn allocated_subgrid_item_box(
    engine: &LayoutEngine, child: &WebCore, rbox: &ResolvedBox, area_w: f32, area_h: f32,
    justify_items: AlignItems, align_items: AlignItems, font_px: f32, root_font_px: f32,
) -> ResolvedBox {
    let mut used = *rbox;
    if child.style.subgrid_columns {
        used.content_width = Some((area_w - used.h_space()).max(0.0));
    } else {
        if child.style.width.is_auto() && child.style.width.intrinsic().is_none() {
            let stretch = effective_justify_self(child, justify_items) == AlignItems::Stretch
                && !child.style.margin_left.is_auto() && !child.style.margin_right.is_auto();
            let css_width = if stretch {
                stretched_grid_item_content_width(area_w, &used, child.style.box_sizing)
            } else { fitted_grid_item_css_width(engine, child, &used, area_w, font_px, root_font_px) };
            let extra = if child.style.box_sizing == BoxSizing::BorderBox { used.inner_h_space() } else { 0.0 };
            used.content_width = Some((css_width - extra).max(0.0));
        }
        engine.clamp_resolved_content_width(&mut used, child, area_w, font_px, root_font_px);
        let free = (area_w - used.content_width.unwrap_or(0.0) - used.h_space()).max(0.0);
        let auto_left = child.style.margin_left.is_auto();
        let auto_right = child.style.margin_right.is_auto();
        if auto_left { used.margin_left = free / if auto_right { 2.0 } else { 1.0 }; }
        if auto_right { used.margin_right = free / if auto_left { 2.0 } else { 1.0 }; }
    }
    if child.style.subgrid_rows {
        used.content_height = Some((area_h - used.margin_top - used.margin_bottom - used.inner_v_space()).max(0.0));
    } else {
        if child.style.height.has_percentage() && !child.style.height.is_auto() {
            let extra = if child.style.box_sizing == BoxSizing::BorderBox { used.inner_v_space() } else { 0.0 };
            used.content_height = Some((engine.res_len_for_style(&child.style, &child.style.height,
                font_px, area_h, root_font_px) - extra).max(0.0));
        } else if child.style.height.is_auto() && child.style.height.intrinsic().is_none()
            && effective_align_self_grid(child, align_items) == AlignItems::Stretch
            && !child.style.margin_top.is_auto() && !child.style.margin_bottom.is_auto()
        {
            used.content_height = Some((area_h - used.margin_top - used.margin_bottom - used.inner_v_space()).max(0.0));
        }
        let limits = engine.resolved_content_height_limits(&child.style, &used,
            Some(area_h), font_px, root_font_px);
        let natural = child.layout.content_rect.h;
        if let Some(height) = used.content_height {
            used.content_height = Some(height.clamp(limits.0, limits.1));
        } else if natural < limits.0 || natural > limits.1 {
            used.content_height = Some(natural.clamp(limits.0, limits.1));
        }
        let height = used.content_height.unwrap_or(natural);
        let free = (area_h - height - used.inner_v_space() - used.margin_top - used.margin_bottom).max(0.0);
        let auto_top = child.style.margin_top.is_auto();
        let auto_bottom = child.style.margin_bottom.is_auto();
        if auto_top { used.margin_top = free / if auto_bottom { 2.0 } else { 1.0 }; }
        if auto_bottom { used.margin_bottom = free / if auto_top { 2.0 } else { 1.0 }; }
    }
    used
}

fn effective_justify_self(child: &WebCore, parent: AlignItems) -> AlignItems {
    match child.style.justify_self {
        AlignSelf::Auto => parent,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::Baseline => AlignItems::Baseline,
        AlignSelf::LastBaseline => AlignItems::LastBaseline,
    }
}

fn effective_align_self_grid(child: &WebCore, parent: AlignItems) -> AlignItems {
    match child.style.align_self {
        AlignSelf::Auto => parent,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::Baseline => AlignItems::Baseline,
        AlignSelf::LastBaseline => AlignItems::LastBaseline,
    }
}

fn stretched_grid_item_content_width(
    area_w: f32,
    rbox: &ResolvedBox,
    box_sizing: BoxSizing,
) -> f32 {
    let outer = rbox.margin_left + rbox.margin_right;
    if box_sizing == BoxSizing::BorderBox {
        (area_w - outer).max(0.0)
    } else {
        (area_w
            - outer
            - rbox.padding_left
            - rbox.padding_right
            - rbox.border_left
            - rbox.border_right)
            .max(0.0)
    }
}

fn fitted_grid_item_css_width(
    engine: &LayoutEngine,
    child: &WebCore,
    rbox: &ResolvedBox,
    area_w: f32,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    let available_content = (area_w - rbox.h_space()).max(0.0);
    // Preserve content-only semantics; share collection only until both
    // immutable queries return, before the caller changes the item's width.
    let reuse_queries = !child.children.is_empty() || child.shadow_root.is_some();
    #[cfg(test)]
    let reuse_queries = reuse_queries && !GRID_REPEAT_FITTED_CONTENT_QUERIES.with(|flag| flag.get());
    let _measurements = reuse_queries.then(|| engine.intrinsic_measurement_memo.begin(engine, child));
    let min_content = engine.min_content_width_of_content(child, font_px, root_font_px);
    let max_content = engine.max_content_width_of_content(child, font_px, root_font_px);
    let content = max_content.min(available_content).max(min_content);
    if child.style.box_sizing == BoxSizing::BorderBox {
        content + rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
    } else {
        content
    }
}

fn grid_inline_alignment_offset(
    child: &WebCore,
    justify: AlignItems,
    cell_w: f32,
    margin_left: f32,
    margin_right: f32,
    parent_safe: bool,
) -> f32 {
    let free = cell_w - child.layout.border_rect.w - margin_left - margin_right;
    let left_auto = child.style.margin_left.is_auto();
    let right_auto = child.style.margin_right.is_auto();
    if left_auto || right_auto {
        let free = free.max(0.0);
        return if left_auto && right_auto {
            free / 2.0
        } else if left_auto {
            free
        } else {
            0.0
        };
    }
    let safe = grid_self_alignment_is_safe(child, true, parent_safe);
    if safe && free < 0.0 {
        return 0.0;
    }
    match justify {
        AlignItems::FlexEnd => free,
        AlignItems::Center => free / 2.0,
        _ => 0.0,
    }
}

fn grid_self_alignment_is_safe(child: &WebCore, inline: bool, parent_safe: bool) -> bool {
    let (alignment, bit) = if inline {
        (child.style.justify_self, SAFETY_JUSTIFY_SELF)
    } else {
        (child.style.align_self, SAFETY_ALIGN_SELF)
    };
    if alignment == AlignSelf::Auto { parent_safe }
    else { child.style.align_safety & bit != 0 }
}

fn grid_has_auto_block_margin(child: &WebCore) -> bool {
    child.style.margin_top.is_auto() || child.style.margin_bottom.is_auto()
}

fn grid_block_alignment_offset(
    child: &WebCore, alignment: AlignItems, area_height: f32,
    margin_top: f32, margin_bottom: f32, parent_safe: bool,
) -> f32 {
    let free = area_height - child.layout.border_rect.h - margin_top - margin_bottom;
    let top_auto = child.style.margin_top.is_auto();
    let bottom_auto = child.style.margin_bottom.is_auto();
    if top_auto || bottom_auto {
        return if top_auto { free.max(0.0) / if bottom_auto { 2.0 } else { 1.0 } }
            else { 0.0 };
    }
    if grid_self_alignment_is_safe(child, false, parent_safe) && free < 0.0 {
        return 0.0;
    }
    match alignment {
        AlignItems::Center => free / 2.0,
        AlignItems::FlexEnd => free,
        _ => 0.0,
    }
}

// ─── finish & abs children ───────────────────────────────────────────────────

fn finish_grid(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
    font_px: f32,
    root_font_px: f32,
    height_basis: Option<f32>,
    subgridded_block_axis: bool,
) -> f32 {
    let ch = rbox.content_height.unwrap_or_else(|| {
        if node.has_height_containment() {
            engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
        } else {
            content_h
        }
    });
    let (minimum, maximum) = if subgridded_block_axis { (0.0, f32::INFINITY) } else { engine.resolved_content_height_limits(
        &node.style,
        rbox,
        height_basis,
        font_px,
        root_font_px,
    ) };
    let ch = ch.clamp(minimum, maximum);
    node.layout.content_rect = Rect::new(content_x, content_y, content_w, ch);
    node.layout.padding_rect = Rect::new(
        content_x - rbox.padding_left,
        content_y - rbox.padding_top,
        content_w + rbox.padding_left + rbox.padding_right,
        ch + rbox.padding_top + rbox.padding_bottom,
    );
    node.layout.border_rect = Rect::new(
        node.layout.padding_rect.x - rbox.border_left,
        node.layout.padding_rect.y - rbox.border_top,
        node.layout.padding_rect.w + rbox.border_left + rbox.border_right,
        node.layout.padding_rect.h + rbox.border_top + rbox.border_bottom,
    );
    node.layout.margin_rect = Rect::new(
        node.layout.border_rect.x - rbox.margin_left,
        node.layout.border_rect.y - rbox.margin_top,
        node.layout.border_rect.w + rbox.margin_left + rbox.margin_right,
        node.layout.border_rect.h + rbox.margin_top + rbox.margin_bottom,
    );
    node.layout.baseline = node.layout.content_rect.y + ch;

    node.layout.resolved_margin_top = rbox.margin_top;
    node.layout.resolved_margin_right = rbox.margin_right;
    node.layout.resolved_margin_bottom = rbox.margin_bottom;
    node.layout.resolved_margin_left = rbox.margin_left;
    node.layout.resolved_border_top = rbox.border_top;
    node.layout.resolved_border_right = rbox.border_right;
    node.layout.resolved_border_bottom = rbox.border_bottom;
    node.layout.resolved_border_left = rbox.border_left;
    node.layout.resolved_pad_top = rbox.padding_top;
    node.layout.resolved_pad_right = rbox.padding_right;
    node.layout.resolved_pad_bottom = rbox.padding_bottom;
    node.layout.resolved_pad_left = rbox.padding_left;
    node.layout.resolved_content_width = content_w;
    crate::layout::update_scroll_extents_from_children(engine, node, content_x, content_y, content_w, ch);

    node.layout.margin_rect.h
}

struct AbsGridAreas<'a> {
    x: f32,
    y: f32,
    col_x: &'a [f32],
    col_w: &'a [f32],
    row_y: &'a [f32],
    row_h: &'a [f32],
    explicit: [usize; 2],
    origins: [usize; 2],
}

fn layout_abs_children(
    engine: &LayoutEngine,
    node: &mut WebCore,
    font_px: f32,
    root_font_px: f32,
    areas: Option<AbsGridAreas<'_>>,
) {
    let grid_is_containing_block = crate::layout::establishes_positioned_containing_block(node);
    let containing_rect = if grid_is_containing_block {
        node.layout.padding_rect
    } else {
        engine.pos_cb.get()
    };
    let abs_paths = collect_grid_children_matching(node, |child|
        matches!(child.style.position, Position::Absolute | Position::Fixed));
    if abs_paths.is_empty() {
        return;
    }
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (col_line_names, row_line_names) = placement_line_names(&node.style, &area_map);
    let static_rect = node.layout.content_rect;
    let justify_items = node.style.justify_items;
    let align_items = node.style.align_items;
    let justify_safe = node.style.align_safety & SAFETY_JUSTIFY_ITEMS != 0;
    let align_safe = node.style.align_safety & SAFETY_ALIGN_ITEMS != 0;
    let rtl = node.style.direction == Direction::RTL;
    for path in abs_paths {
        let area_rect = areas.as_ref().and_then(|tracks| {
            let child = grid_child_ref(node, &path);
            if !grid_is_containing_block || child.style.position != Position::Absolute
                || !is_explicitly_placed(child, &area_map, &col_line_names, &row_line_names)
            {
                return None;
            }
            let (cs, ce, rs, re) = resolve_placement_with_origin(
                child,
                &area_map,
                tracks.explicit[0],
                tracks.explicit[1],
                &col_line_names,
                &row_line_names,
                tracks.origins,
            );
            if cs >= ce || rs >= re || ce > tracks.col_w.len() || re > tracks.row_h.len() {
                return None;
            }
            let x0 = (cs..ce)
                .map(|i| tracks.col_x[i])
                .fold(f32::INFINITY, f32::min);
            let x1 = (cs..ce)
                .map(|i| tracks.col_x[i] + tracks.col_w[i])
                .fold(f32::NEG_INFINITY, f32::max);
            let y0 = tracks.row_y[rs];
            let y1 = tracks.row_y[re - 1] + tracks.row_h[re - 1];
            Some(Rect::new(tracks.x + x0, tracks.y + y0, x1 - x0, y1 - y0))
        });
        let child = grid_child_mut(node, &path);
        // Position §3.5.2: when the grid establishes the absolute containing
        // block, its specified grid area also supplies the static rectangle.
        // Otherwise use the parent's content edges, never a stale block pass.
        let static_rect = if grid_is_containing_block && child.style.position == Position::Absolute {
            area_rect.unwrap_or(containing_rect)
        } else {
            static_rect
        };
        child.layout.abs_static_x = Some(static_rect.x);
        child.layout.abs_static_x_is_right_edge = false;
        child.layout.abs_static_y = Some(static_rect.y);
        layout_positioned(
            engine,
            child,
            area_rect.unwrap_or(containing_rect),
            font_px,
            root_font_px,
        );
        let justify = effective_justify_self(child, justify_items);
        let align = effective_align_self_grid(child, align_items);
        let inline_free = static_rect.w - child.layout.margin_rect.w;
        let block_free = static_rect.h - child.layout.margin_rect.h;
        let x = static_rect.x + if inline_free < 0.0
            && grid_self_alignment_is_safe(child, true, justify_safe) {
            if rtl { inline_free } else { 0.0 }
        } else { match justify {
            AlignItems::Center => inline_free / 2.0,
            AlignItems::FlexEnd => if rtl { 0.0 } else { inline_free },
            _ => if rtl { inline_free } else { 0.0 },
        } };
        let y = static_rect.y + if block_free < 0.0
            && grid_self_alignment_is_safe(child, false, align_safe) {
            0.0
        } else { match align {
            AlignItems::Center => block_free / 2.0,
            AlignItems::FlexEnd => block_free,
            _ => 0.0,
        } };
        let dx = if child.style.left.is_auto() && child.style.right.is_auto() {
            x - child.layout.margin_rect.x
        } else { 0.0 };
        let dy = if child.style.top.is_auto() && child.style.bottom.is_auto() {
            y - child.layout.margin_rect.y
        } else { 0.0 };
        shift_rects(child, dx, dy);
        child.layout.abs_static_x = Some(x);
        child.layout.abs_static_x_is_right_edge = false;
        child.layout.abs_static_y = Some(y);
    }
    // Positioned children were measured against the grid's finalized box.
    // Publish their final bounds, not overflow retained from an earlier size.
    let rect = node.layout.content_rect;
    crate::layout::update_scroll_extents_from_children(
        engine, node, rect.x, rect.y, rect.w, rect.h,
    );
}

// ─── justify-content / align-content distribution ────────────────────────────

/// Returns (offset, extra_gap) for justify-content.
/// Mirrors C++ grid justify-content calculation.
fn compute_justify_content(jc: JustifyContent, extra: f32, n: usize) -> (f32, f32) {
    if n == 0 || extra <= 0.0 {
        return (0.0, 0.0);
    }
    match jc {
        JustifyContent::Center => (extra / 2.0, 0.0),
        JustifyContent::FlexEnd | JustifyContent::Right => (extra, 0.0),
        JustifyContent::SpaceBetween => {
            if n > 1 {
                (0.0, extra / (n - 1) as f32)
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceAround => {
            let g = extra / n as f32;
            (g / 2.0, g)
        }
        JustifyContent::SpaceEvenly => {
            let g = extra / (n + 1) as f32;
            (g, g)
        }
        JustifyContent::Normal | JustifyContent::FlexStart | JustifyContent::Left => (0.0, 0.0),
    }
}

/// Returns (offset, extra_gap) for align-content.
/// Mirrors C++ grid align-content calculation.
fn compute_align_content(ac: AlignContent, extra: f32, n: usize) -> (f32, f32) {
    if n == 0 || extra <= 0.0 {
        return (0.0, 0.0);
    }
    match ac {
        AlignContent::Center => (extra / 2.0, 0.0),
        AlignContent::FlexEnd => (extra, 0.0),
        AlignContent::SpaceBetween => {
            if n > 1 {
                (0.0, extra / (n - 1) as f32)
            } else {
                (0.0, 0.0)
            }
        }
        AlignContent::SpaceAround => {
            let g = extra / n as f32;
            (g / 2.0, g)
        }
        AlignContent::SpaceEvenly => {
            let g = extra / (n + 1) as f32;
            (g, g)
        }
        AlignContent::FlexStart | AlignContent::Stretch => (0.0, 0.0),
    }
}

#[cfg(test)]
mod column_measurement_elision_tests {
    use super::*;
    use std::sync::Arc;

    fn placement_box_reference<T>(repeat: bool, run: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool, [usize; 3]);
        impl Drop for Restore {
            fn drop(&mut self) {
                GRID_REPEAT_PLACEMENT_BOX.with(|flag| flag.set(self.0));
                GRID_PLACEMENT_BOX_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(GRID_REPEAT_PLACEMENT_BOX.with(|flag| flag.replace(repeat)),
            GRID_PLACEMENT_BOX_WORK.with(|work| work.replace([0; 3])));
        let result = run();
        (result, GRID_PLACEMENT_BOX_WORK.with(|work| work.get()))
    }

    fn placement_box_pixels(source: &Document, scale: f32, repeat: bool)
        -> ((Vec<Geometry>, Vec<std::sync::Arc<ComputedStyle>>, tiny_skia::Pixmap), [usize; 3])
    {
        placement_box_reference(repeat, || {
            let mut doc = source.clone();
            let mut renderer = crate::Renderer::from_font_system(super::super::inline_layout::cache_test_font_system(false));
            renderer.use_tiles = false;
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 240.0;
            engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 320.0);
            let mut snapshot = Vec::new(); geometry(&doc.root, &mut snapshot);
            let mut styles = Vec::new();
            Document::walk_all(&doc.root, &mut |node| styles.push(node.style.clone()));
            let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            (snapshot, styles, pixels)
        })
    }

    fn assert_placement_box_pixels(actual: &(Vec<Geometry>, Vec<Arc<ComputedStyle>>, tiny_skia::Pixmap),
        expected: &(Vec<Geometry>, Vec<Arc<ComputedStyle>>, tiny_skia::Pixmap), case: &str, scale: f32,
    ) {
        assert_eq!(actual.0.len(), expected.0.len(), "geometry count case={case} DPR={scale}");
        for (node, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
            assert_eq!(actual, expected, "geometry case={case} node={node} DPR={scale}");
        }
        assert_eq!(actual.1.len(), expected.1.len());
        for (node, (actual, expected)) in actual.1.iter().zip(&expected.1).enumerate() {
            assert!(actual == expected, "semantic style case={case} node={node} DPR={scale}");
        }
        assert_eq!(actual.2.data().len(), expected.2.data().len());
        let first = actual.2.data().iter().zip(expected.2.data()).position(|(a, b)| a != b);
        assert!(first.is_none(), "exact pixels case={case} DPR={scale} first_byte={first:?}");
    }

    #[test]
    fn grid_placement_box_reuse_exact_call_reduction_styles_geometry_pixels_dpr_1_2() {
        let html = format!("<style>body{{margin:0;background:white}}#g{{display:grid;width:240px;grid-template-columns:repeat(4,60px)}}.item{{width:30px;height:16px;padding:2px;border:1px solid blue;background:#def}}</style><div id=g>{}</div>",
            "<div class=item></div>".repeat(24));
        let source = crate::parse_html(&html);
        for scale in [1.0, 2.0] {
            let (actual, work) = placement_box_pixels(&source, scale, false);
            let (expected, old) = placement_box_pixels(&source, scale, true);
            assert_placement_box_pixels(&actual, &expected, "ordinary fixed items", scale);
            assert_eq!(work, [24, 0, 24], "actual placement res_box calls and local reuse");
            assert_eq!(old, [24, 24, 0], "forced old path resolves twice per item");
        }
    }

    #[test]
    fn grid_placement_box_reuse_stretch_fitted_percentage_subgrid_keep_fallbacks() {
        for (case, grid, item, content, subgrid) in [
            ("stretch", "align-items:stretch", "width:30px", "<div style='width:30px;height:20px;background:blue'></div>", false),
            ("fitted", "justify-items:start;align-items:start", "", "<div style='width:30px;height:20px;background:blue'></div>", false),
            ("percentage", "align-items:start", "width:30px;height:100%", "<div style='height:100%;background:blue'></div>", false),
            ("subgrid", "align-items:start", "display:grid;grid-template-columns:subgrid", "<div style='width:30px;height:20px;background:blue'></div>", true),
        ] {
            let source = crate::parse_html(&format!("<style>body{{margin:0;background:white}}#g{{display:grid;width:240px;grid-template-columns:240px;grid-template-rows:60px;{grid}}}</style><div id=g><div style='{item}'>{content}</div></div>"));
            for scale in [1.0, 2.0] {
                let (actual, work) = placement_box_pixels(&source, scale, false);
                let (expected, old) = placement_box_pixels(&source, scale, true);
                assert_placement_box_pixels(&actual, &expected, case, scale);
                assert_eq!(work, old, "fallback actual res_box calls case={case} DPR={scale}");
                assert_eq!(work[2], 0, "fallback must not reuse box case={case} DPR={scale}");
                assert!(work[0] > 0);
                if !subgrid { assert!(work[1] > 0, "ordinary fallback must re-resolve case={case}"); }
            }
        }
    }

    fn shared_item_scope_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_SEPARATE_ITEM_MEASUREMENT_SCOPES.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_SEPARATE_ITEM_MEASUREMENT_SCOPES.with(|flag| flag.replace(legacy)));
        run()
    }

    #[test]
    fn grid_single_kind_scope_reuses_descendants_with_unchanged_admission() {
        let doc = crate::parse_html("<div id=item style='min-width:min-content;max-width:max-content;padding:3px;border:2px solid'><section><article><img width=160 height=20></article></section></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let mut nodes = 0;
        Document::walk_all(item, &mut |_| nodes += 1);
        for demand in [ColumnContentDemand::Minimum, ColumnContentDemand::Maximum] {
            for width in [None, Some(320.0)] {
                for height in [None, Some(80.0)] {
                    let run = |legacy| shared_item_scope_reference(legacy, || {
                        let engine = LayoutEngine::new();
                        engine.intrinsic_measurement_memo.reset_admission_node_visits();
                        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        let (sizes, edges) = measure_grid_item_column_contribution(&engine, item,
                            16.0, 16.0, 320.0, width, height, demand);
                        assert!(!engine.intrinsic_measurement_memo.is_active());
                        let mut snapshot = Vec::new(); geometry(item, &mut snapshot);
                        (([sizes.min_content.to_bits(), sizes.max_content.to_bits()], format!("{edges:?}")),
                            engine.intrinsic_measurement_memo.admission_node_visits(),
                            [super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
                                super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get())], snapshot)
                    });
                    let actual = run(false);
                    let expected = run(true);
                    assert_eq!(actual.0, expected.0);
                    assert_eq!(actual.3, expected.3, "immutable contribution must not change geometry");
                    assert_eq!(actual.1, nodes);
                    assert_eq!(actual.1, expected.1, "single-kind lifetime widening must not add admission walks");
                    if width.is_none() && height.is_none() {
                        let kind = usize::from(matches!(demand, ColumnContentDemand::Maximum));
                        assert!(actual.2[kind] + 2 <= expected.2[kind],
                            "matching descendant queries must be reused: {:?} versus {:?}", actual.2, expected.2);
                    }
                }
            }
        }
    }

    #[test]
    fn grid_single_kind_scope_percentage_and_stretched_height_keys_remain_distinct() {
        let doc = crate::parse_html("<div id=item style='width:50%;height:100%'><img style='width:auto;height:100%;aspect-ratio:2/1' width=120 height=60></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        for demand in [ColumnContentDemand::Minimum, ColumnContentDemand::Maximum] {
            let engine = LayoutEngine::new();
            let _scope = engine.intrinsic_measurement_memo.begin(&engine, item);
            let kind = usize::from(matches!(demand, ColumnContentDemand::Maximum));
            let evaluations = || if kind == 0 {
                super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get())
            } else { super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()) };
            for (width, height) in [(Some(200.0), None), (Some(400.0), None),
                (Some(400.0), Some(40.0)), (Some(400.0), Some(80.0))] {
                let before = evaluations();
                let actual = measure_column_content(&engine, item, 16.0, 16.0, width, height, demand);
                assert!(evaluations() > before, "changed width/height key must remain a miss");
                let after = evaluations();
                let repeat = measure_column_content(&engine, item, 16.0, 16.0, width, height, demand);
                assert_eq!(evaluations(), after, "identical immutable key should hit");
                let fresh = LayoutEngine::new();
                let expected = measure_column_content(&fresh, item, 16.0, 16.0, width, height, demand);
                assert_eq!([actual.min_content.to_bits(), actual.max_content.to_bits()],
                    [expected.min_content.to_bits(), expected.max_content.to_bits()]);
                assert_eq!([repeat.min_content.to_bits(), repeat.max_content.to_bits()],
                    [expected.min_content.to_bits(), expected.max_content.to_bits()]);
            }
        }
    }

    #[test]
    fn grid_single_kind_scope_canonical_geometry_pixels_dpr_1_2() {
        for track in ["min-content", "max-content"] {
            let html = format!("<style>body{{margin:0;background:white}}#grid{{display:grid;width:480px;grid-template-columns:repeat(3,{track});gap:7px}}.item{{min-width:min-content;max-width:max-content;padding:3px;border:2px solid blue;background:#def}}</style><div id=grid>{}</div>",
                "<div class=item><section><img width=160 height=20></section></div>".repeat(12));
            let source = crate::parse_html(&html);
            for scale in [1.0, 2.0] {
                let run = |legacy| shared_item_scope_reference(legacy, || {
                    let mut doc = source.clone();
                    let mut renderer = crate::Renderer::from_font_system(super::super::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = false;
                    let mut engine = LayoutEngine::new();
                    engine.viewport_h = 400.0;
                    engine.scale = scale;
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.layout(&mut doc, 600.0);
                    assert!(!engine.intrinsic_measurement_memo.is_active());
                    let mut snapshot = Vec::new(); geometry(&doc.root, &mut snapshot);
                    let mut styles = Vec::new();
                    Document::walk_all(&doc.root, &mut |node| styles.push(node.style.clone()));
                    let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    (snapshot, styles, pixels)
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0, expected.0, "track={track} DPR={scale}");
                assert!(actual.1 == expected.1, "semantic styles track={track} DPR={scale}");
                let first = actual.2.data().iter().zip(expected.2.data()).position(|(a, b)| a != b);
                assert!(first.is_none(), "exact pixels track={track} DPR={scale} first_byte={first:?}");
            }
        }
    }

    #[test]
    fn grid_single_kind_scope_component_and_subgrid_exclusion_sequences() {
        grid_shared_item_scope_keeps_single_query_and_exclusion_paths_exact();
    }

    #[test]
    fn grid_shared_item_scope_halves_exact_admission_visits_without_mutation() {
        let doc = crate::parse_html("<div id=item style='min-width:min-content;max-width:max-content;padding:3px;border:2px solid'><section><img width=160 height=20></section></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let mut nodes = 0;
        Document::walk_all(item, &mut |_| nodes += 1);
        let before = { let mut out = Vec::new(); geometry(item, &mut out); out };
        for width in [None, Some(320.0)] {
            for height in [None, Some(80.0)] {
                let run = |legacy| shared_item_scope_reference(legacy, || {
                    let engine = LayoutEngine::new();
                    engine.intrinsic_measurement_memo.reset_admission_node_visits();
                    let (sizes, edges) = measure_grid_item_column_contribution(&engine, item, 16.0, 16.0,
                        320.0, width, height, ColumnContentDemand::Both);
                    assert!(!engine.intrinsic_measurement_memo.is_active());
                    ([sizes.min_content.to_bits(), sizes.max_content.to_bits(), edges.h_space().to_bits()],
                        engine.intrinsic_measurement_memo.admission_node_visits())
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0, expected.0);
                assert_eq!(actual.1, nodes);
                assert_eq!(expected.1, 2 * nodes);
                let mut after = Vec::new(); geometry(item, &mut after);
                assert_eq!(after, before);
            }
        }
    }

    #[test]
    fn grid_shared_item_scope_keeps_single_query_and_exclusion_paths_exact() {
        for (style, content, component) in [
            ("min-width:min-content;max-width:max-content", "<section><img width=160 height=20></section>", false),
            ("min-width:auto;max-width:none", "<section><img width=160 height=20></section>", false),
            ("min-width:50%;max-width:max-content", "<section><img width=160 height=20></section>", false),
            ("min-width:min-content;max-width:max-content", "<widget></widget><img width=160 height=20>", true),
            ("min-width:min-content;max-width:max-content", "<section style='display:grid;grid-template-columns:subgrid'><img width=160 height=20></section>", false),
        ] {
            let doc = crate::parse_html(&format!("<div id=item style='{style}'>{content}</div>"));
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
            for demand in [ColumnContentDemand::Minimum, ColumnContentDemand::Maximum, ColumnContentDemand::Both] {
                let run = |legacy| shared_item_scope_reference(legacy, || {
                    let mut engine = LayoutEngine::new();
                    let callbacks = Arc::new(std::sync::Mutex::new(Vec::new()));
                    if component {
                        let calls = callbacks.clone();
                        engine.component_registry.register("widget", Arc::new(move |_, width| {
                            calls.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
                        }), Arc::new(|_, _, _, _, _, _, _| {}));
                    }
                    engine.intrinsic_measurement_memo.reset_admission_node_visits();
                    let (sizes, _) = measure_grid_item_column_contribution(&engine, item, 16.0, 16.0,
                        320.0, Some(320.0), None, demand);
                    assert!(!engine.intrinsic_measurement_memo.is_active());
                    let calls = callbacks.lock().unwrap().clone();
                    ([sizes.min_content.to_bits(), sizes.max_content.to_bits()],
                        engine.intrinsic_measurement_memo.admission_node_visits(), calls)
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0, expected.0);
                assert_eq!(actual.2, expected.2, "callback sequence/{style}");
                if component { assert!(!actual.2.is_empty()); }
                if !matches!(demand, ColumnContentDemand::Both) || style.starts_with("min-width:auto")
                    || style.starts_with("min-width:50%") {
                    assert_eq!(actual.1, expected.1, "non-admitted path/{style}");
                }
            }
        }
    }

    #[test]
    fn grid_shared_item_scope_preserves_cold_resize_font_height_and_bidi_geometry() {
        for direction in ["ltr", "rtl"] {
            for mode in ["horizontal-tb", "vertical-rl"] {
                let source = format!("<!doctype html><style>body{{margin:0;font:12px 'Rune Cache Fixture'}}\
                    #g{{display:grid;grid-template-columns:minmax(min-content,auto) auto;grid-template-rows:80px auto;\
                    gap:9px;direction:{direction};writing-mode:{mode}}}\
                    .item{{min-width:min-content;max-width:fit-content(220px);padding:4%;border:2px solid;box-sizing:border-box}}\
                    </style><div id=g><div id=item class=item><span>Words that wrap at different widths</span>\
                    <img width=120 height=20></div><div class=item style='height:50%'><img width=100 height=30></div></div>");
                let run = |legacy| shared_item_scope_reference(legacy, || {
                    let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                    frame.engine.font_system = Some(&mut fonts);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("item").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "font-size:23px;min-width:max-content;max-width:max-content",
                                2 => "min-width:fit-content(45%);max-width:fit-content(260px);padding:7%",
                                _ => "min-width:70px;max-width:max-content;padding:3px",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        assert!(!frame.engine.intrinsic_measurement_memo.is_active());
                        let mut snapshot = Vec::new(); geometry(&frame.doc.root, &mut snapshot);
                        let mut lines = Vec::new();
                        Document::walk_all(&frame.doc.root, &mut |node| {
                            lines.push((node.layout.baseline, node.layout.box_fragments.clone(),
                                node.layout.line_cache.iter().map(|line| line.visual_segments.iter()
                                    .map(|segment| (segment.logical_start, segment.length, segment.level,
                                        segment.x, segment.width)).collect::<Vec<_>>()).collect::<Vec<_>>()));
                        });
                        snapshots.push((snapshot, lines));
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "{direction}/{mode}");
            }
        }
    }

    fn occupancy_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_REPEAT_OCCUPANCY_ROW_SCAN.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_REPEAT_OCCUPANCY_ROW_SCAN.with(|flag| flag.replace(legacy)));
        run()
    }

    #[test]
    fn grid_occupancy_stable_width_eliminates_quadratic_row_visits() {
        let run = |legacy| occupancy_reference(legacy, || {
            let mut occupancy = vec![vec![false; 16]; 512];
            occupancy[7][3] = true;
            occupancy[511][15] = true;
            GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.set(0));
            for row in 0..512 { ensure_row(&mut occupancy, row, 16); }
            (occupancy, GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.get()))
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, 0);
        assert_eq!(expected.1, 512 * 512);
    }

    #[test]
    fn grid_occupancy_growth_preserves_cells_and_exact_rectangular_storage() {
        let run = |legacy| occupancy_reference(legacy, || {
            let mut occupancy = Vec::new();
            let mut snapshots = Vec::new();
            GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.set(0));
            for (row, columns) in [(0, 0), (7, 1), (7, 4), (15, 4), (3, 4), (15, 8), (31, 8), (5, 8)] {
                ensure_row(&mut occupancy, row, columns);
                occupancy[row][columns.saturating_sub(1)] = true;
                snapshots.push(occupancy.clone());
            }
            (snapshots, GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.get()))
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, 1 + 8 + 16);
        assert!(actual.1 < expected.1);
        // Independent placement passes have no retained width across resize.
        for columns in [0, 1, 16, MAX_GRID_SPAN + 1] {
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            occupancy_reference(false, || ensure_row(&mut actual, 2, columns));
            occupancy_reference(true, || ensure_row(&mut expected, 2, columns));
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn grid_occupancy_cold_resize_and_mutation_keep_canonical_geometry() {
        for flow in ["row", "row dense", "column", "column dense"] {
            for direction in ["ltr", "rtl"] {
                let items: String = (0..48).map(|index| format!(
                    "<div class=item id=i{index}>Row {index} <b>words</b></div>")).collect();
                let source = format!("<!doctype html><style>body{{margin:0;font:12px 'Rune Cache Fixture'}}\
                    #g{{display:grid;grid-template-columns:[edge] 1fr auto [edge] 1fr;grid-template-rows:repeat(3,32px);\
                    grid-auto-flow:{flow};grid-auto-columns:40px;gap:3px;direction:{direction}}}\
                    .item{{border:1px solid;padding:2px}}#i3{{grid-column:1/3;grid-row:1/3}}\
                    #i9{{grid-column:3}}#i11{{grid-row:2}}#i15{{grid-column:span 2}}\
                    </style><div id=g>{items}<div style='display:contents'><div>Contents item</div>\
                    <div style='position:absolute;left:3px;top:2px'>Absolute</div></div>\
                    <section style='display:grid;grid-template-columns:subgrid;grid-column:1/4'>\
                    <div>Subgrid <span>text</span></div><div>Second</div></section></div>");
                let run = |legacy| occupancy_reference(legacy, || {
                    let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                    frame.engine.font_system = Some(&mut fonts);
                    let mut snapshots = Vec::new();
                    GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.set(0));
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("i9").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "grid-column:1/4;grid-row:span 2;font-size:18px",
                                2 => "grid-column:edge 2;order:-1",
                                _ => "grid-column:auto;grid-row:auto;display:none",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        let mut snapshot = Vec::new();
                        geometry(&frame.doc.root, &mut snapshot);
                        snapshots.push(snapshot);
                    }
                    (snapshots, GRID_OCCUPANCY_ROW_VISITS.with(|visits| visits.get()))
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0, expected.0, "{flow}/{direction}");
                assert!(actual.1 < expected.1, "{flow}/{direction}: {} vs {}", actual.1, expected.1);
                eprintln!("grid occupancy {flow}/{direction} row_visits={} legacy={}", actual.1, expected.1);
            }
        }
    }

    fn fitted_query_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_REPEAT_FITTED_CONTENT_QUERIES.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_REPEAT_FITTED_CONTENT_QUERIES.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn grid_fitted_item_queries_halve_cold_inline_collection_with_identical_width() {
        let doc = crate::parse_html("<style>#item{font-size:125%;text-indent:12px;\
            padding:4%;border:2px solid;box-sizing:border-box}</style>\
            <div id=item>one <b>longer words</b> three</div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let engine = LayoutEngine::new();
        for font in [12.0, 20.0] {
            for width in [100.0, 320.0] {
                let rb = engine.res_box(&item.style, item.style.font_size_px(font, 16.0), width, 16.0);
                let run = |reference| fitted_query_reference(reference, || {
                    super::super::INLINE_INTRINSIC_COLLECTIONS.with(|calls| calls.set(0));
                    let fitted = fitted_grid_item_css_width(&engine, item, &rb, width, font, 16.0);
                    assert!(!engine.intrinsic_measurement_memo.is_active());
                    (fitted, super::super::INLINE_INTRINSIC_COLLECTIONS.with(|calls| calls.get()))
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0.to_bits(), expected.0.to_bits());
                assert!(actual.1 > 0);
                assert_eq!(actual.1 * 2, expected.1);
            }
        }
    }

    #[test]
    fn grid_fitted_item_queries_preserve_resize_mutation_subgrid_and_writing_geometry() {
        for direction in ["ltr", "rtl"] {
            for mode in ["horizontal-tb", "vertical-rl"] {
                let source = format!("<style>body{{margin:0}}#grid{{display:grid;\
                    grid-template-columns:1fr auto;gap:9px;direction:{direction};writing-mode:{mode}}}\
                    .item{{justify-self:start;padding:3%;border:2px solid;box-sizing:border-box}}\
                    </style><div id=grid><div id=item class=item>one <b>longer words</b> three</div>\
                    <div class=item>second <i>formatted content</i></div>\
                    <section style='display:grid;grid-template-columns:subgrid;grid-column:1/3'>\
                    <div class=item>subgrid <b>wrapping words</b></div><div class=item>last</div>\
                    </section></div>");
                let run = |reference| fitted_query_reference(reference, || {
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("item").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "font-size:23px;text-indent:20px;min-width:min-content",
                                2 => "white-space:nowrap;max-width:fit-content(260px);justify-self:center",
                                _ => "padding:7%;justify-self:end;box-sizing:content-box",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        assert!(!frame.engine.intrinsic_measurement_memo.is_active());
                        let mut snapshot = Vec::new();
                        geometry(&frame.doc.root, &mut snapshot);
                        snapshots.push(snapshot);
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "{direction}/{mode}");
            }
        }
    }

    #[test]
    fn grid_fitted_item_queries_preserve_component_callbacks() {
        let doc = crate::parse_html("<style>x-fitted-probe{display:block}</style>\
            <div id=item><x-fitted-probe></x-fitted-probe></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let run = |reference| fitted_query_reference(reference, || {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let measure_calls = calls.clone();
            let mut engine = LayoutEngine::new();
            engine.component_registry.register("x-fitted-probe", std::sync::Arc::new(move |_, _| {
                measure_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (80.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let rb = engine.res_box(&item.style, 16.0, 300.0, 16.0);
            let fitted = fitted_grid_item_css_width(&engine, item, &rb, 300.0, 16.0, 16.0);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            (fitted.to_bits(), calls.load(std::sync::atomic::Ordering::Relaxed))
        });
        let actual = run(false);
        assert!(actual.1 > 0);
        assert_eq!(actual, run(true));
    }

    fn item_clamp_reference<R>(repeat: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_REPEAT_ITEM_WIDTH_CLAMPS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_REPEAT_ITEM_WIDTH_CLAMPS.with(|flag| flag.replace(repeat)));
        run()
    }

    #[test]
    fn grid_item_intrinsic_clamps_share_cold_subtree_measurements() {
        let items = "<div class=item><section><img width=160 height=20></section></div>".repeat(12);
        let source = format!("<style>body{{margin:0}}#grid{{display:grid;width:480px;\
            grid-template-columns:repeat(3,auto);gap:7px}}.item{{min-width:min-content;\
            max-width:max-content;padding:3px;border:2px solid}}</style><div id=grid>{items}</div>");
        let run = |repeat| item_clamp_reference(repeat, || {
            let mut doc = crate::parse_html(&source);
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 600.0;
            super::super::MIN_CONTENT_EVALUATIONS.with(|calls| calls.set(0));
            super::super::MAX_CONTENT_EVALUATIONS.with(|calls| calls.set(0));
            engine.layout(&mut doc, 800.0);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            let counts = (super::super::MIN_CONTENT_EVALUATIONS.with(|calls| calls.get()),
                super::super::MAX_CONTENT_EVALUATIONS.with(|calls| calls.get()));
            let mut snapshot = Vec::new();
            geometry(&doc.root, &mut snapshot);
            (snapshot, counts)
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert!(expected.1.0 >= actual.1.0 + 12, "min: {:?} vs {:?}", actual.1, expected.1);
        assert!(expected.1.1 >= actual.1.1 + 12, "max: {:?} vs {:?}", actual.1, expected.1);
    }

    #[test]
    fn grid_item_intrinsic_clamps_preserve_resize_mutation_and_writing_geometry() {
        for mode in ["horizontal-tb", "vertical-rl"] {
            for direction in ["ltr", "rtl"] {
                let source = format!("<style>body{{margin:0}}#grid{{display:grid;\
                    grid-template-columns:minmax(min-content,auto) auto;grid-template-rows:80px auto;\
                    gap:9px;writing-mode:{mode};direction:{direction}}}\
                    .item{{min-width:min-content;max-width:fit-content(220px);padding:4%;\
                    border:2px solid;box-sizing:border-box}}</style><div id=grid>\
                    <div id=item class=item><span>words that wrap at different widths</span>\
                    <img width=120 height=20></div><div class=item style='height:50%'>\
                    <img width=100 height=30></div></div>");
                let run = |repeat| item_clamp_reference(repeat, || {
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                    let mut snapshots = Vec::new();
                    for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let id = frame.doc.get_element_by_id("item").unwrap();
                            frame.doc.set_attribute(id, "style", match pass {
                                1 => "font-size:23px;min-width:max-content;max-width:max-content",
                                2 => "min-width:fit-content(45%);max-width:fit-content(260px);padding:7%",
                                _ => "min-width:70px;max-width:max-content;padding:3px",
                            });
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        assert!(!frame.engine.intrinsic_measurement_memo.is_active());
                        let mut snapshot = Vec::new();
                        geometry(&frame.doc.root, &mut snapshot);
                        snapshots.push(snapshot);
                    }
                    snapshots
                });
                assert_eq!(run(false), run(true), "{mode}/{direction}");
            }
        }
    }

    #[test]
    fn grid_item_intrinsic_clamps_do_not_reuse_component_callbacks() {
        let source = "<style>#grid{display:grid;grid-template-columns:auto auto}\
            .item{min-width:min-content;max-width:max-content}x-grid-probe{display:block}\
            </style><div id=grid><div class=item><x-grid-probe></x-grid-probe></div>\
            <div class=item><img width=100 height=20></div></div>";
        let run = |repeat| item_clamp_reference(repeat, || {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let measure_calls = calls.clone();
            let mut engine = LayoutEngine::new();
            engine.component_registry.register("x-grid-probe", std::sync::Arc::new(move |_, _| {
                measure_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (80.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let mut doc = crate::parse_html(source);
            engine.layout(&mut doc, 500.0);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            let mut snapshot = Vec::new();
            geometry(&doc.root, &mut snapshot);
            (snapshot, calls.load(std::sync::atomic::Ordering::Relaxed))
        });
        let actual = run(false);
        let expected = run(true);
        assert!(actual.1 > 0);
        assert_eq!(actual, expected);
    }

    fn collection_reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_COLLECT_THEN_FILTER.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_COLLECT_THEN_FILTER.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn grid_ordered_collection_skips_sort_lookups_and_keeps_stable_mutated_order() {
        let mut root = WebCore::new("div");
        for index in 0..24 {
            let mut child = WebCore::new("div");
            std::sync::Arc::make_mut(&mut child.style).order = index / 6 - 2;
            root.children.push(child);
        }
        for pass in 0..2 {
            let collect = |legacy| collection_reference(legacy, || {
                GRID_ORDER_PATH_QUERIES.with(|count| count.set(0));
                let paths = collect_ordered_grid_items(&root);
                (paths, GRID_ORDER_PATH_QUERIES.with(|count| count.get()))
            });
            let actual = collect(false);
            let expected = collect(true);
            assert_eq!(actual.0, expected.0);
            if pass == 0 {
                assert_eq!(actual.1, 0);
                assert!(expected.1 > 0);
                assert_eq!(actual.0, (0..24).map(|index| vec![index]).collect::<Vec<_>>());
            } else {
                assert!(actual.1 > 0);
                assert_eq!(actual.0[0], vec![23]);
            }
            std::sync::Arc::make_mut(&mut root.children[23].style).order = -10;
        }
    }

    #[test]
    fn grid_filtered_collection_copies_only_retained_paths_after_mutation() {
        let mut root = WebCore::new("div");
        let mut contents = WebCore::new("div");
        std::sync::Arc::make_mut(&mut contents.style).display = Display::Contents;
        for index in 0..24 {
            let mut child = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut child.style);
            match index % 4 {
                0 => style.display = Display::None,
                1 => style.position = Position::Absolute,
                2 => { child.tag = "#text".into(); child.text = " \n\t".into(); }
                _ => {}
            }
            contents.children.push(child);
        }
        root.children.push(contents);
        for pass in 0..2 {
            let collect = |legacy| collection_reference(legacy, || {
                GRID_CHILD_PATH_COPIES.with(|count| count.set(0));
                let paths = collect_grid_children_matching(&root, is_in_flow_grid_item);
                (paths, GRID_CHILD_PATH_COPIES.with(|count| count.get()))
            });
            let actual = collect(false);
            let expected = collect(true);
            assert_eq!(actual.0, expected.0);
            assert_eq!(actual.1, 6 + pass);
            assert_eq!(expected.1, 24);
            assert!(actual.0.iter().all(|path| path.len() == 2));
            std::sync::Arc::make_mut(&mut root.children[0].children[0].style).display = Display::Block;
        }
    }

    #[test]
    fn grid_filtered_collection_preserves_resize_and_mutation_geometry() {
        let source = "<style>body{margin:0}#g{display:grid;grid-template-columns:auto 1fr;gap:7px}\
            #wrapper{display:contents}#hidden{display:none}#absolute{position:absolute}\
            </style><div id=g> <div id=wrapper><div id=hidden>hidden</div>\
            <div id=item>wrapping grid text with several words</div> <div id=absolute>absolute</div>\
            <div>second item</div></div></div>";
        let run = |legacy| collection_reference(legacy, || {
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(source), 500.0, 400.0);
            let mut snapshots = Vec::new();
            for (width, style) in [(500.0, "display:none"), (180.0, "display:block;order:-1"),
                (620.0, "position:fixed"), (240.0, "display:block")]
            {
                let id = frame.doc.get_element_by_id("hidden").unwrap();
                frame.doc.set_attribute(id, "style", style);
                frame.resize(width, 400.0);
                frame.mark_layout_dirty();
                frame.update_frame();
                let mut snapshot = Vec::new();
                geometry(&frame.doc.root, &mut snapshot);
                snapshots.push(snapshot);
            }
            snapshots
        });
        assert_eq!(run(false), run(true));
    }

    fn repeated_preparation_reference<R>(enabled: bool, f: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_REPEAT_PREPARATION_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let previous = GRID_REPEAT_PREPARATION_REFERENCE.with(|flag| flag.replace(enabled));
        let _restore = Restore(previous);
        f()
    }

    fn reference<R>(force: bool, f: impl FnOnce() -> R) -> R {
        struct Restore(bool, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                GRID_FORCE_COLUMN_MEASUREMENTS.with(|flag| flag.set(self.0));
                GRID_FORCE_PAIRED_CONTENT_QUERIES.with(|flag| flag.set(self.1));
            }
        }
        let previous = GRID_FORCE_COLUMN_MEASUREMENTS.with(|flag| flag.replace(force));
        let previous_pair = GRID_FORCE_PAIRED_CONTENT_QUERIES.with(|flag| flag.replace(force));
        let _restore = Restore(previous, previous_pair);
        f()
    }

    #[derive(Debug, PartialEq)]
    struct Geometry {
        tag: String,
        text: String,
        border: Rect,
        content: Rect,
        margin: Rect,
        baseline: f32,
        lines: Vec<(f32, f32, f32, f32, usize, usize, Vec<f32>)>,
    }

    fn geometry(node: &WebCore, out: &mut Vec<Geometry>) {
        out.push(Geometry {
            tag: node.tag.clone(), text: node.text.clone(),
            border: node.layout.border_rect, content: node.layout.content_rect,
            margin: node.layout.margin_rect, baseline: node.layout.baseline,
            lines: node.layout.line_cache.iter().map(|line|
                (line.x, line.y, line.width, line.height, line.text_start,
                    line.text_length, line.char_x.clone())).collect(),
        });
        for child in &node.children { geometry(child, out); }
    }

    fn laid_out(source: &str, force: bool) -> (Document, usize) {
        GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.set(0));
        let doc = reference(force, || {
            let mut doc = crate::parse_html(source);
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 600.0;
            engine.layout(&mut doc, 800.0);
            doc
        });
        (doc, GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.get()))
    }

    #[test]
    fn grid_retained_span_widths_preserve_exact_sums_and_distributed_gutters() {
        let columns = [0.1, 80.0, 0.2, 140.0];
        repeated_preparation_reference(false, || {
            for (start, end) in [(0, 1), (0, 4), (1, 3), (3, 4)] {
                let width = span_width(&columns, &[], start, end, 12.5, 400.0);
                GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.set(0));
                for _ in 0..3 {
                    let retained = retained_span_width(width, ||
                        span_width(&columns, &[], start, end, 12.5, 400.0));
                    assert_eq!(retained.to_bits(), width.to_bits());
                }
                assert_eq!(GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.get()), 0);
            }
        });
    }

    #[test]
    fn grid_retained_span_widths_preserve_nested_subgrid_minmax_and_percentage_geometry() {
        for extra in ["", "direction:rtl;justify-content:space-between",
            "writing-mode:vertical-rl;justify-content:space-around"]
        {
            let source = format!(r#"<style>body{{margin:0}}#grid{{display:grid;width:420px;
                grid-template-columns:minmax(40px,100px) 25% auto;
                grid-template-rows:50% minmax(20px,auto) 1fr;gap:8px;{extra}}}
                .span{{grid-column:1/4;grid-row:1/3;min-height:0}}
                </style><div id=grid><section class=span style='display:grid;grid-template-columns:subgrid'>
                <div style='width:50%;height:50%'>percentage child</div><div>subgrid text</div>
                </section><div class=span style='display:grid;grid-template-columns:minmax(0,1fr) auto'>
                <div>nested grid wrapping text</div><div style='width:100%'>second</div></div>
                <div style='grid-column:2/4;grid-row:3;min-height:0'>last spanning item</div></div>"#);
            GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.set(0));
            let (optimized, _) = repeated_preparation_reference(false, || laid_out(&source, false));
            let calls = GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.get());
            GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.set(0));
            let (baseline, _) = repeated_preparation_reference(true, || laid_out(&source, false));
            let old_calls = GRID_SPAN_WIDTH_RESOLUTIONS.with(|calls| calls.get());
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            geometry(&optimized.root, &mut actual);
            geometry(&baseline.root, &mut expected);
            assert_eq!(actual, expected, "{extra}");
            assert!(calls < old_calls, "{extra}: {calls} versus {old_calls}");
        }
    }

    #[test]
    fn grid_row_growth_scratch_reuse_matches_fresh_percentage_and_intrinsic_passes() {
        let mut repeats = Vec::new();
        let tracks = crate::css::parse_track_list(
            "40px 25% minmax(20px,auto) fit-content(100px) minmax(0,1fr)", &mut repeats);
        let auto = GridTrackSize::auto();
        let lengths = GridTrackLengthContext {
            query: QueryContainerSizes::default(), viewport_w: 800.0, viewport_h: 600.0,
        };
        let contributions = [(0, 1, 60.0), (2, 3, 80.0), (3, 4, 90.0),
            (1, 4, 210.0), (2, 6, 300.0), (4, 6, 140.0)];
        let mut scratch = TrackGrowthScratch::default();
        for (basis, count) in [(None, 6), (Some(320.0), 6), (Some(480.0), 6), (None, 5)] {
            let maxima: Vec<_> = contributions.iter().copied().filter(|&(_, end, _)| end <= count).collect();
            let spans: Vec<_> = maxima.iter().copied().filter(|&(start, end, _)| end - start > 1).collect();
            let mut actual = vec![30.0; count];
            let mut expected = actual.clone();
            resolve_row_content_sizes(&mut actual, &mut spans.clone(), &tracks, &auto,
                basis, 8.0, 16.0, 16.0, lengths, &maxima, &mut scratch, None);
            resolve_row_content_sizes(&mut expected, &mut spans.clone(), &tracks, &auto,
                basis, 8.0, 16.0, 16.0, lengths, &maxima, &mut TrackGrowthScratch::default(), None);
            assert_eq!(actual, expected, "basis={basis:?}, count={count}");
            assert_eq!(actual[0], 40.0, "fixed tracks remain fixed");
            if let Some(basis) = basis { assert_eq!(actual[1], basis * 0.25); }
            assert_eq!(scratch.planned.len(), count);
            assert_eq!(scratch.increases.len(), count);
        }
    }

    #[test]
    fn grid_intrinsic_span_scratch_resets_between_contribution_phases() {
        let mut repeats = Vec::new();
        let tracks = crate::css::parse_track_list("40px auto auto", &mut repeats);
        let auto = GridTrackSize::auto();
        let eligible = [false, true, true];
        let mut scratch = TrackGrowthScratch::default();
        let mut allocation = None;
        for height in [100.0, 180.0, 260.0, 60.0] {
            let mut actual = [40.0, 10.0, 20.0];
            let mut expected = actual;
            let mut actual_spans = [(0, 3, height), (1, 3, height * 0.75)];
            let mut expected_spans = actual_spans;
            grow_spanning_contributions_with_scratch(&mut actual, &mut actual_spans, 8.0,
                Some((&tracks, &auto)), Some(&eligible), None, SpanGrowthPurpose::GrowthLimits,
                &mut scratch);
            grow_spanning_contributions_limited(&mut expected, &mut expected_spans, 8.0,
                Some((&tracks, &auto)), Some(&eligible), None);
            assert_eq!(actual, expected);
            assert_eq!(actual[0], 40.0);
            let pointer = scratch.planned.as_ptr();
            if let Some(previous) = allocation { assert_eq!(pointer, previous); }
            allocation = Some(pointer);
            assert!(scratch.increases.is_empty(), "unlimited phases need no increases buffer");
        }
    }

    fn certified_group_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_CERTIFIED_SPAN_GROUP_DISABLED.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_CERTIFIED_SPAN_GROUP_DISABLED.with(|flag| flag.replace(legacy)));
        run()
    }

    #[test]
    fn grid_certified_span_group_elides_five_phase_classification_exactly() {
        for flexible in [false, true] {
            let mut repeats = Vec::new();
            let tracks = crate::css::parse_track_list(
                &format!("{}minmax(auto,0.5fr)", "auto ".repeat(63)), &mut repeats);
            let auto = GridTrackSize::auto();
            let group = if flexible { SpanGrowthGroup::Flexible }
                else { SpanGrowthGroup::NonFlexible(32) };
            let source: Vec<_> = (0..128).map(|index| {
                let (start, end) = if flexible { (index % 2, 64) }
                    else { let start = index % 32; (start, start + 32) };
                (start, end, 400.25 + index as f32 * 0.3)
            }).collect();
            let run = |legacy| certified_group_reference(legacy, || {
                GRID_SPAN_CLASSIFICATION_WORK.with(|work| work.set([0; 3]));
                let mut scratch = TrackGrowthScratch::default();
                let mut results = Vec::new();
                let mut allocation = None;
                for (phase_index, phase) in [IntrinsicGrowthPhase::Minimum,
                    IntrinsicGrowthPhase::MinContentMinimum, IntrinsicGrowthPhase::MaxContentMinimum,
                    IntrinsicGrowthPhase::MinContentMaximum, IntrinsicGrowthPhase::MaxContentMaximum,
                ].into_iter().enumerate() {
                    let mut sizes: Vec<_> = (0..64).map(|index| 1.25 + index as f32 * 0.1).collect();
                    let mut spans = source.clone();
                    let eligible: Vec<_> = (0..64).map(|index| index % 3 != phase_index % 3).collect();
                    let limits: Vec<_> = (0..64).map(|index| if index % 5 == 0 { 8.5 } else { f32::INFINITY }).collect();
                    let purpose = if phase_index < 3 { SpanGrowthPurpose::BaseSizes(phase) }
                        else { SpanGrowthPurpose::GrowthLimits };
                    grow_spanning_contributions_in_group(&mut sizes, &mut spans, 0.3,
                        Some((&tracks, &auto)), Some(&eligible), Some(&limits), purpose,
                        Some(group), &mut scratch);
                    if let Some(pointer) = allocation { assert_eq!(pointer, scratch.planned.as_ptr()); }
                    allocation = Some(scratch.planned.as_ptr());
                    results.push((sizes.into_iter().map(f32::to_bits).collect::<Vec<_>>(),
                        spans.into_iter().map(|(start, end, want)| (start, end, want.to_bits())).collect::<Vec<_>>()));
                }
                (results, GRID_SPAN_CLASSIFICATION_WORK.with(|work| work.get()))
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual.0, expected.0, "flexible={flexible}");
            assert_eq!(actual.1, [0; 3]);
            assert!(expected.1.iter().all(|count| *count > 0), "reference work {:?}", expected.1);
        }
    }

    #[test]
    fn grid_certified_span_group_preserves_implicit_limits_and_invalid_ranges() {
        for (explicit, implicit, spans) in [
            ("20px auto", "minmax(auto,1fr)", vec![(0, 4, 160.25), (1, 4, 230.5), (2, 4, 100.0)]),
            ("auto minmax(auto,2fr)", "auto", vec![(0, 3, 160.25), (1, 4, 230.5), (1, 3, 100.0)]),
            ("auto auto", "auto", vec![(0, 2, -0.0), (1, 3, f32::NAN), (2, 4, 150.0), (3, 5, 200.0)]),
            ("auto auto", "auto", vec![(0, 0, 20.0), (2, 1, 30.0), (4, 4, 40.0)]),
        ] {
            let mut repeats = Vec::new();
            let tracks = crate::css::parse_track_list(explicit, &mut repeats);
            let implicit = crate::css::parse_track_list(implicit, &mut repeats).remove(0);
            let context = Some((tracks.as_slice(), &implicit));
            let group = span_growth_group(context, spans[0].0, spans[0].1);
            assert!(spans.iter().all(|&(start, end, _)| span_growth_group(context, start, end) == group));
            for eligible in [[true; 4], [false; 4], [true, false, true, false]] {
                for limited in [false, true] {
                    let limits = [8.0, 30.0, 17.0, f32::INFINITY];
                    let run = |legacy| certified_group_reference(legacy, || {
                        let mut sizes = [5.0, -0.0, 9.25, 3.5];
                        let mut spans = spans.clone();
                        grow_spanning_contributions_in_group(&mut sizes, &mut spans, 0.125,
                            context, Some(&eligible), limited.then_some(limits.as_slice()),
                            SpanGrowthPurpose::GrowthLimits, Some(group), &mut TrackGrowthScratch::default());
                        (sizes.map(f32::to_bits), spans.into_iter()
                            .map(|(start, end, want)| (start, end, want.to_bits())).collect::<Vec<_>>())
                    });
                    assert_eq!(run(false), run(true), "{explicit}/{implicit:?}/limited={limited}");
                }
            }
        }
        for empty_sizes in [false, true] {
            let mut sizes = if empty_sizes { Vec::new() } else { vec![1.0] };
            let mut spans = if empty_sizes { vec![(0, 1, 10.0)] } else { Vec::new() };
            GRID_SPAN_CLASSIFICATION_WORK.with(|work| work.set([0; 3]));
            grow_spanning_contributions_in_group(&mut sizes, &mut spans, 0.0, None, None,
                None, SpanGrowthPurpose::GrowthLimits, Some(SpanGrowthGroup::NonFlexible(1)),
                &mut TrackGrowthScratch::default());
            assert_eq!(GRID_SPAN_CLASSIFICATION_WORK.with(|work| work.get()), [0; 3]);
        }
    }

    fn certified_group_geometry(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (&node.tag, &node.text,
            (node.layout.border_rect, node.layout.padding_rect, node.layout.content_rect, node.layout.margin_rect),
            (node.layout.baseline, node.layout.scroll_width, node.layout.scroll_height),
            &node.layout.box_fragments)));
        for line in &node.layout.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                line.visual_segments.iter().map(|segment| (segment.logical_start, segment.length,
                    segment.level, segment.x.to_bits(), segment.width.to_bits())).collect::<Vec<_>>())));
        }
        for child in &node.children { certified_group_geometry(child, out); }
    }

    fn subgrid_placement_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { SUBGRID_REPEAT_CHILD_PLACEMENT.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(SUBGRID_REPEAT_CHILD_PLACEMENT.with(|flag| flag.replace(legacy)));
        run()
    }

    fn assert_subgrid_placement_geometry(actual: &[String], expected: &[String], context: &str) {
        assert_eq!(actual.len(), expected.len(), "geometry record count/{context}");
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            if actual != expected {
                let first = actual.chars().zip(expected.chars()).position(|(a, b)| a != b)
                    .unwrap_or_else(|| actual.chars().count().min(expected.chars().count()));
                let start = first.saturating_sub(100);
                let actual: String = actual.chars().skip(start).take(300).collect();
                let expected: String = expected.chars().skip(start).take(300).collect();
                panic!("first geometry difference/{context}: record={index}, character={first}\nactual: {actual}\nlegacy: {expected}");
            }
        }
    }

    fn subgrid_placement_source(extra: &str) -> String {
        format!("<style>body{{margin:0;padding:3.125px;background:white;\
            font:16px/20px 'Rune Cache Fixture'}}#grid{{display:grid;\
            grid-template-columns:1fr 1fr;gap:4.125px}}#sub{{display:grid;\
            grid-template-columns:subgrid;grid-column:1/3;align-items:start}}\
            .cell{{padding:2px;border:1px solid;min-width:0;min-height:0;\
            color:#234;background:#def;{extra}}}</style><main id=grid>\
            <section id=sub><div class=cell id=cell><span id=text>office ffi neutral words</span></div>\
            <div class=cell><span>second neutral wrapping words</span></div>\
            <div class=cell><span>third neutral words</span></div>\
            <div class=cell><span>fourth neutral words</span></div></section></main>")
    }

    #[test]
    fn subgrid_fresh_placement_cold_pixels_and_geometry_elide_canonical_visits() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for (direction, alignment) in [("ltr", "start"), ("rtl", "baseline"), ("rtl", "last baseline")] {
                let source = format!("{}<style>#grid{{direction:{direction}}}#sub{{align-items:{alignment}}}</style>",
                    subgrid_placement_source(""));
                let run = |legacy| subgrid_placement_reference(legacy, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 360.0, 400.0);
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    frame.engine.scale = scale;
                    frame.engine.reset_layout_call_count();
                    SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.set(0));
                    frame.update_frame();
                    let calls = frame.engine.layout_call_count();
                    let reuses = SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.get());
                    let mut geometry = Vec::new();
                    certified_group_geometry(&frame.doc.root, &mut geometry);
                    let text = crate::dom::query_selector(&frame.doc.root, "#cell").unwrap();
                    assert!(text.layout.line_cache.iter().any(|line| line.text_length > 0));
                    let mut pixmap = tiny_skia::Pixmap::new((360.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.render(&mut frame.doc, &mut pixmap, scale);
                    (geometry, pixmap.data().to_vec(), calls, reuses)
                });
                let actual = run(false);
                let expected = run(true);
                assert_subgrid_placement_geometry(&actual.0, &expected.0,
                    &format!("{direction}/{alignment}/DPR={scale}/tiled={tiled}"));
                assert_eq!(actual.1, expected.1, "cold pixels {direction}/{alignment}/DPR={scale}/tiled={tiled}");
                assert!(actual.3 >= 4, "four freshly measured ordinary cells must reuse placement: {}", actual.3);
                assert_eq!(expected.3, 0);
                assert!(expected.2 >= actual.2 + actual.3,
                    "each admitted reuse must remove a canonical visit: {} vs {}, reuses={}", actual.2, expected.2, actual.3);
                }
            }
        }
    }

    #[test]
    fn subgrid_fresh_placement_resize_mutation_and_changed_allocation_match_canonical() {
        for scale in [1.0, 2.0] {
            let source = subgrid_placement_source("");
            let run = |legacy| subgrid_placement_reference(legacy, || {
                let mut renderer = crate::Renderer::from_font_system(
                    super::super::inline_layout::cache_test_font_system(false));
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 360.0, 400.0);
                frame.engine.scale = scale;
                let mut snapshots = Vec::new();
                for (pass, width) in [360.0, 180.0, 420.0].into_iter().enumerate() {
                    if pass > 0 {
                        let text = frame.doc.get_element_by_id("text").unwrap();
                        frame.set_text_content(text, "changed office ffi neutral wrapping words");
                        let cell = frame.doc.get_element_by_id("cell").unwrap();
                        frame.doc.set_attribute(cell, "style", if pass == 1 {
                            "font-size:21px;width:70px;direction:rtl"
                        } else { "width:50%;height:50%;position:relative" });
                        let sub = frame.doc.get_element_by_id("sub").unwrap();
                        frame.doc.set_attribute(sub, "style", if pass == 1 {
                            "grid-template-rows:300px 300px;align-items:stretch"
                        } else { "grid-template-rows:auto auto;align-items:start" });
                        frame.resize(width, 400.0);
                        frame.mark_layout_dirty();
                    }
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.set(0));
                    frame.update_frame();
                    let reuses = SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.get());
                    let mut geometry = Vec::new();
                    certified_group_geometry(&frame.doc.root, &mut geometry);
                    let mut pixmap = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut frame.doc, &mut pixmap, scale);
                    snapshots.push((geometry, pixmap.data().to_vec(), reuses));
                }
                snapshots
            });
            let actual = run(false);
            let expected = run(true);
            for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                assert_subgrid_placement_geometry(&actual.0, &expected.0, &format!("DPR={scale}/pass={pass}"));
                assert_eq!(actual.1, expected.1, "pixels DPR={scale}/pass={pass}");
                if pass == 1 { assert_eq!(actual.2, 0, "changed stretch allocation must relayout every cell"); }
            }
        }
    }

    #[test]
    fn subgrid_fresh_placement_dependencies_and_callbacks_keep_canonical_visits() {
        for extra in ["position:sticky;top:0", "height:50%", "min-height:40px",
            "display:grid;grid-template-columns:subgrid", "contain:layout", "column-count:2", ""] {
            let callback = extra.is_empty();
            let source = subgrid_placement_source(extra);
            let source = if callback { source.replace("<span id=text>office ffi neutral words</span>",
                "<widget id=text style='display:block'></widget>") } else { source };
            let run = |legacy| subgrid_placement_reference(legacy, || {
                let mut doc = crate::parse_html(&source);
                let mut engine = LayoutEngine::new();
                let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                engine.font_system = Some(&mut fonts);
                let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                if callback {
                    let events = events.clone();
                    engine.component_registry.register("widget", std::sync::Arc::new(move |_, width| {
                        events.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
                    }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                }
                SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.set(0));
                engine.layout(&mut doc, 360.0);
                assert_eq!(SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.get()), 0, "{extra}");
                let mut geometry = Vec::new();
                certified_group_geometry(&doc.root, &mut geometry);
                let events = events.lock().unwrap().clone();
                (geometry, engine.layout_call_count(), events)
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual, expected, "{extra}/callback={callback}");
            if callback { assert!(!actual.2.is_empty()); }
        }
    }

    #[test]
    fn grid_certified_span_group_cold_resize_mutation_real_font_pixel_parity() {
        for direction in ["ltr", "rtl"] {
            for columns in ["minmax(min-content,auto) auto 40px auto", "minmax(auto,0.5fr) 2fr auto 40px"] {
                for scale in [1.0, 2.0] {
                    let source = format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture';background:white}}#grid{{display:grid;grid-template-columns:{columns};grid-auto-columns:auto;gap:3px;direction:{direction}}}.span{{padding:3px;border:1px solid;min-width:min-content;max-width:fit-content(260px);box-sizing:border-box}}</style><div id=grid><div class=span id=item style='grid-column:1/4'><span id=text>office ffi אבג wrapping words</span></div><div class=span style='grid-column:2/5'>another longer contribution</div><div class=span style='grid-column:1/3'>overlapping equal group</div><img width=31 height=17 style='grid-column:3/6;width:50%'></div>");
                    let run = |legacy| certified_group_reference(legacy, || {
                        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                        fonts.db_mut().set_serif_family("Rune Cache Fixture");
                        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                        let mut renderer = crate::Renderer::from_font_system(fonts);
                        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                        frame.engine.font_system = Some(&mut renderer.font_system);
                        frame.engine.scale = scale;
                        let mut snapshots = Vec::new();
                        for (pass, width) in [500.0, 180.0, 640.0].into_iter().enumerate() {
                            if pass > 0 {
                                let item = frame.doc.get_element_by_id("item").unwrap();
                                frame.doc.set_attribute(item, "style", if pass == 1 {
                                    "grid-column:1/5;font-size:21px;min-width:max-content"
                                } else { "grid-column:2/6;padding:4%;min-width:0" });
                                let text = frame.doc.get_element_by_id("text").unwrap();
                                frame.set_text_content(text, "changed office אבג content");
                                frame.resize(width, 400.0);
                                frame.mark_layout_dirty();
                            }
                            GRID_SPAN_CLASSIFICATION_WORK.with(|work| work.set([0; 3]));
                            frame.update_frame();
                            let work = GRID_SPAN_CLASSIFICATION_WORK.with(|work| work.get());
                            let mut geometry = Vec::new();
                            certified_group_geometry(&frame.doc.root, &mut geometry);
                            let mut pixmap = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut frame.doc, &mut pixmap, scale);
                            snapshots.push((geometry, pixmap.data().to_vec(), work));
                        }
                        snapshots
                    });
                    let actual = run(false);
                    let expected = run(true);
                    let mut reduced = false;
                    for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                        assert_eq!(actual.0, expected.0, "{direction}/{columns}/DPR={scale}/pass={pass}");
                        assert_eq!(actual.1, expected.1, "exact pixels/{direction}/{columns}/DPR={scale}/pass={pass}");
                        assert!(actual.2[0] <= expected.2[0]);
                        assert!(actual.2[1] <= expected.2[1]);
                        assert!(actual.2[2] <= expected.2[2]);
                        reduced |= actual.2[0] < expected.2[0] && actual.2[1] < expected.2[1];
                    }
                    assert!(reduced, "fixture must exercise certified phase reuse");
                }
            }
        }
    }

    #[test]
    fn grid_auto_repeat_prepares_count_once_without_retaining_previous_constraints() {
        let mut repeats = Vec::new();
        let pattern = crate::css::parse_track_list("minmax(20px,1fr) 25%", &mut repeats);
        let marker = GridTrackSize { kind: GridTrackKind::Auto, value: -1.0, ..Default::default() };
        let fixed = GridTrackSize { kind: GridTrackKind::Fixed, value: 7.0, ..Default::default() };
        let lengths = GridTrackLengthContext {
            query: QueryContainerSizes::default(), viewport_w: 800.0, viewport_h: 600.0,
        };
        for (container, count) in [(200.0, 2), (400.0, 3), (0.0, 1), (200.0, 2)] {
            GRID_REPEAT_COUNT_RESOLUTIONS.with(|calls| calls.set(0));
            let expanded = resolve_track_sizes_with_gap(&[marker.clone(), fixed.clone(), marker.clone()],
                &pattern, container, 16.0, 16.0, 10.0, lengths);
            assert_eq!(GRID_REPEAT_COUNT_RESOLUTIONS.with(|calls| calls.get()), 1);
            assert_eq!(expanded.len(), 4 * count + 1);
            assert_eq!(expanded[2 * count].value, 7.0);
            for index in (0..2 * count).chain(2 * count + 1..expanded.len()) {
                let expected = &pattern[if index < 2 * count { index % 2 } else { (index - 1) % 2 }];
                assert_eq!(expanded[index].kind, expected.kind);
                assert_eq!(expanded[index].value, expected.value);
                assert_eq!(expanded[index].min_value, expected.min_value);
                assert_eq!(expanded[index].max_value, expected.max_value);
            }
        }
        let fallback = resolve_track_sizes_with_gap(&[], &pattern, 400.0, 16.0, 16.0, 10.0, lengths);
        assert_eq!(fallback.len(), 6);
        let capped = resolve_track_sizes_with_gap(&[marker], &[fixed], 100_000.0,
            16.0, 16.0, 0.0, lengths);
        assert_eq!(capped.len(), 100);
    }

    #[test]
    fn grid_row_track_preparation_reuses_definite_and_indefinite_results_with_bounded_storage() {
        for baseline in [false, true] {
            GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.set(0));
            repeated_preparation_reference(baseline, || {
                let mut rows = RowTrackMeasurements::new(2);
                for _ in 0..8 {
                    assert_eq!(rows.get(0, || Some(70.0)), Some(70.0));
                    assert_eq!(rows.get(1, || None), None);
                }
                assert!(rows.overflow.is_empty(), "ordinary small grids allocate no row memo vector");
            });
            assert_eq!(GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.get()), if baseline { 16 } else { 2 });
        }
        repeated_preparation_reference(false, || {
            let mut rows = RowTrackMeasurements::new(MAX_GRID_SPAN + 100);
            assert_eq!(rows.get(MAX_GRID_SPAN - 1, || Some(10.0)), Some(10.0));
            assert!(rows.overflow.len() <= MAX_GRID_SPAN - rows.inline.len());
            let mut calls = 0;
            for _ in 0..2 {
                assert_eq!(rows.get(MAX_GRID_SPAN, || { calls += 1; Some(20.0) }), Some(20.0));
            }
            assert_eq!(calls, 2, "out-of-bound rows use the canonical resolver every time");
            let mut next_pass = RowTrackMeasurements::new(2);
            assert_eq!(next_pass.get(0, || Some(140.0)), Some(140.0), "new geometry inputs get fresh state");
        });
    }

    fn overlapping_row_fixture(rows: &str, extra: &str) -> String {
        let mut source = format!("<style>html{{font-size:20px}}body{{margin:0}}#grid{{display:grid;width:420px;height:240px;grid-template-columns:auto 80px;grid-template-rows:{rows};row-gap:8px;align-content:space-between;{extra}}}.item{{grid-column:1;grid-row:1/3;padding:4px;border:2px solid}}.item img{{width:auto;height:100%}}</style><div id=grid>");
        for _ in 0..24 { source.push_str("<div class=item>overlapping row text<img width=200 height=100></div>"); }
        source.push_str("</div>");
        source
    }

    #[test]
    fn grid_repeated_row_resolution_preserves_geometry_lines_and_percentage_height_basis() {
        for (rows, extra) in [
            ("calc(25% + 10px) minmax(40px,40px)", ""),
            ("auto 40px", "grid-auto-flow:row dense"),
            ("3rem 40px", "direction:rtl"),
            ("calc(10vh + 5px) 40px", "writing-mode:vertical-rl"),
        ] {
            let source = overlapping_row_fixture(rows, extra);
            GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.set(0));
            let (optimized, _) = repeated_preparation_reference(false, || laid_out(&source, false));
            let calls = GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.get());
            GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.set(0));
            let (baseline, _) = repeated_preparation_reference(true, || laid_out(&source, false));
            let old_calls = GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.get());
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            geometry(&optimized.root, &mut actual);
            geometry(&baseline.root, &mut expected);
            assert_eq!(actual, expected, "{rows}/{extra}");
            assert!(calls > 0 && calls < old_calls, "{rows}/{extra}: {calls} versus {old_calls}");
        }
    }

    fn mixed_subgrid_fixture(extra: &str) -> String {
        format!(r#"<style>body{{margin:0}}#grid{{display:grid;width:420px;
            grid-template-columns:[left] 100px [middle] 120px [next] 80px [right];
            grid-template-rows:[top] 40px [second] 50px [third] 60px [fourth] 70px [bottom];
            gap:8px;{extra}}}.columns{{display:grid;grid-template-columns:subgrid}}
            .rows{{display:grid;grid-template-rows:subgrid;grid-template-columns:auto auto}}
            .both{{display:grid;grid-template-columns:subgrid;grid-template-rows:subgrid}}
            </style><div id=grid>
            <section class=columns style='grid-column:1/3;grid-row:1'><div>first column</div><div>second column</div></section>
            <section class=columns style='grid-column:2/4;grid-row:4;column-gap:12px'><div>different span</div><div>last column</div></section>
            <section class=rows style='grid-column:3;grid-row:1/3'><div style='grid-row:1/3'>row span text</div><div>row second</div></section>
            <section class=both style='grid-column:1/3;grid-row:2/4'><div style='grid-column:left/middle'>named inherited line</div><div style='grid-row:1/3'>both axes</div></section>
            </div>"#)
    }

    #[test]
    fn grid_pass_subgrid_context_reuse_preserves_mixed_axes_spans_names_and_lines() {
        for extra in ["", "direction:rtl;grid-auto-flow:row dense", "writing-mode:vertical-rl"] {
            let source = mixed_subgrid_fixture(extra);
            GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.set(0));
            let (optimized, _) = repeated_preparation_reference(false, || laid_out(&source, false));
            let calls = GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.get());
            GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.set(0));
            let (baseline, _) = repeated_preparation_reference(true, || laid_out(&source, false));
            let old_calls = GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.get());
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            geometry(&optimized.root, &mut actual);
            geometry(&baseline.root, &mut expected);
            assert_eq!(actual, expected, "{extra}");
            assert!(calls > 0 && calls < old_calls, "{extra}: {calls} versus {old_calls}");
        }
    }

    #[test]
    fn grid_pass_subgrid_context_builds_once_and_updates_only_spans() {
        let mut retained = None;
        GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.set(0));
        let build = || SubgridContext {
            col_line_names: std::collections::HashMap::from([("edge".into(), vec![0, 2])]),
            row_line_names: std::collections::HashMap::new(), line_origins: [0, 0],
            col_px: vec![100.0, 200.0], col_x: vec![0.0, 108.0], col_gap: 8.0,
            row_heights: vec![40.0, 60.0], row_y: vec![0.0, 48.0], row_gap: 8.0,
            col_span: (0, 1), row_span: (0, 1),
        };
        repeated_preparation_reference(false, || {
            let first = with_pass_subgrid_context(&mut retained, (0, 1), (0, 1), build,
                |context| context.col_px.as_ptr());
            let second = with_pass_subgrid_context(&mut retained, (1, 2), (0, 2), build, |context| {
                assert_eq!(context.col_span, (1, 2));
                assert_eq!(context.row_span, (0, 2));
                assert_eq!(context.inherited_col_px(), &[200.0]);
                assert_eq!(context.inherited_row_heights(), &[40.0, 60.0]);
                assert_eq!(context.col_line_names["edge"], [0, 2]);
                context.col_px.as_ptr()
            });
            assert_eq!(first, second);
        });
        assert_eq!(GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.get()), 1);
    }

    #[test]
    #[ignore = "manual same-binary row resolution/subgrid preparation A/B benchmark"]
    fn grid_repeated_preparation_benchmark() {
        for source in [overlapping_row_fixture("calc(25% + 10px) minmax(40px,40px)", ""),
            mixed_subgrid_fixture("")] {
            for baseline in [true, false, false, true] {
                GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.set(0));
                GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.set(0));
                let start = std::time::Instant::now();
                repeated_preparation_reference(baseline, || {
                    for _ in 0..20 { std::hint::black_box(laid_out(&source, false)); }
                });
                eprintln!("grid preparation reference={baseline} iterations=20 row_resolutions={} context_builds={} elapsed={:?}",
                    GRID_ROW_TRACK_RESOLUTIONS.with(|calls| calls.get()),
                    GRID_SUBGRID_CONTEXT_BUILDS.with(|calls| calls.get()), start.elapsed());
            }
        }
    }

    #[test]
    fn fixed_grid_column_elision_preserves_geometry_and_reduces_measurements() {
        for (css, items) in [
            ("grid-template-columns:100px 120px 80px;grid-auto-flow:row dense;grid-template-rows:60px 80px",
                "<div style='grid-column:1/3;min-width:400px'>wide spanning content</div><div style='grid-row:1/3'><span style='display:block;height:50%'>percentage</span></div><div style='width:100%;box-sizing:border-box;padding:8px'>sized</div>"),
            ("grid-template-columns:[left] 100px [middle] 200px [right];direction:rtl;justify-content:space-between",
                "<div style='grid-column:left/right'>named span</div><div style='justify-self:center'>centered text</div>"),
            ("grid-auto-flow:column;grid-auto-columns:80px;grid-template-rows:40px 40px",
                "<div>first</div><div>second</div><div>third</div><div>fourth</div>"),
            ("grid-template-columns:100px 200px;writing-mode:vertical-rl",
                "<div>vertical text</div><div style='align-self:start'>second item</div>"),
            ("grid-template-columns:100px 200px",
                "<section style='display:grid;grid-template-columns:subgrid;grid-column:1/3'><div>nested first</div><div>nested second</div></section>"),
        ] {
            let source = format!("<style>body{{margin:0}}#grid{{display:grid;width:360px;gap:8px;{css}}}</style><div id=grid>{items}</div>");
            let (optimized, calls) = laid_out(&source, false);
            let (baseline, old_calls) = laid_out(&source, true);
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            geometry(&optimized.root, &mut actual);
            geometry(&baseline.root, &mut expected);
            assert_eq!(actual, expected, "{css}");
            assert!(calls < old_calls, "{css}: optimized={calls}, baseline={old_calls}");
        }
    }

    #[test]
    fn content_sensitive_grid_tracks_keep_column_measurements_and_parity() {
        for tracks in ["48px auto", "25% auto", "calc(100% - 250px) auto",
            "minmax(0,1fr) auto", "fit-content(120px) auto", "min-content max-content"] {
            let source = format!("<style>body{{margin:0}}#grid{{display:grid;width:360px;grid-template-columns:{tracks};gap:16px}}.item{{display:flex}}.item span{{width:50%}}</style><div id=grid><div class=item><span>one two three</span></div><div class=item>longer content here</div></div>");
            let (optimized, calls) = laid_out(&source, false);
            let (baseline, old_calls) = laid_out(&source, true);
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            geometry(&optimized.root, &mut actual);
            geometry(&baseline.root, &mut expected);
            assert_eq!(actual, expected, "{tracks}");
            assert!(calls > 0, "content-sensitive tracks still need measurement: {tracks}");
            assert!(calls <= old_calls, "{tracks}");
        }
    }

    #[test]
    fn fixed_grid_intrinsic_column_pass_elides_exact_item_call_count() {
        let source = "<style>#grid{display:grid;grid-template-columns:80px 100px 120px;gap:8px}</style><div id=grid><div>one two</div><div>three four</div><div>five six</div></div>";
        let (doc, _) = laid_out(source, false);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
        let engine = LayoutEngine::new();
        GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.set(0));
        let actual = reference(false, || intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap());
        assert_eq!(GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.get()), 0);
        let expected = reference(true, || intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap());
        assert_eq!(GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.get()), 3);
        assert_eq!(actual.min_content, expected.min_content);
        assert_eq!(actual.max_content, expected.max_content);
        assert_eq!(actual.max_content, 316.0);
    }

    #[test]
    fn plain_single_grid_track_query_elision_preserves_basis_edges_and_geometry() {
        for track in ["min-content", "max-content"] {
            for (rows, items) in [
                ("", "<div style='min-width:80px;max-width:180px;box-sizing:border-box;padding:8px;border:2px solid'>one two three four</div><div style='width:100%'>cyclic percentage width</div>"),
                ("grid-template-rows:60px 80px", "<div style='padding:4px;border:2px solid'><img width=200 height=100 style='height:100%;width:auto'></div><div style='height:50%;min-height:20px'>percentage row height</div>"),
                ("grid-auto-flow:row dense;direction:rtl", "<section style='display:flex;min-width:70px'><span>nested flex text</span></section><div style='justify-self:center'>center</div>"),
            ] {
                let source = format!("<style>html{{font-size:20px}}body{{margin:0}}#grid{{display:grid;width:360px;grid-template-columns:{track} {track};gap:8px;{rows}}}</style><div id=grid>{items}</div>");
                GRID_CONTENT_QUERY_CALLS.with(|calls| calls.set((0, 0)));
                let (optimized, _) = laid_out(&source, false);
                let queries = GRID_CONTENT_QUERY_CALLS.with(|calls| calls.get());
                GRID_CONTENT_QUERY_CALLS.with(|calls| calls.set((0, 0)));
                let (baseline, _) = laid_out(&source, true);
                let old_queries = GRID_CONTENT_QUERY_CALLS.with(|calls| calls.get());
                let mut actual = Vec::new();
                let mut expected = Vec::new();
                geometry(&optimized.root, &mut actual);
                geometry(&baseline.root, &mut expected);
                assert_eq!(actual, expected, "{track}/{rows}");
                if track == "min-content" {
                    assert_eq!(queries.1, 0);
                    assert_eq!(queries.0, old_queries.0);
                    assert!(old_queries.1 > 0);
                } else {
                    assert_eq!(queries.0, 0);
                    assert_eq!(queries.1, old_queries.1);
                    assert!(old_queries.0 > 0);
                }
            }
        }
    }

    #[test]
    fn plain_grid_track_intrinsic_pass_requests_only_consumed_width() {
        for track in ["min-content", "max-content"] {
            let source = format!("<style>#grid{{display:grid;grid-template-columns:repeat(3,{track});gap:8px}}</style><div id=grid><div>one two</div><div>three four</div><div>five six</div></div>");
            let (doc, _) = laid_out(&source, false);
            let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
            let engine = LayoutEngine::new();
            GRID_CONTENT_QUERY_CALLS.with(|calls| calls.set((0, 0)));
            let actual = reference(false, || intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap());
            assert_eq!(GRID_CONTENT_QUERY_CALLS.with(|calls| calls.get()),
                if track == "min-content" { (3, 0) } else { (0, 3) });
            GRID_CONTENT_QUERY_CALLS.with(|calls| calls.set((0, 0)));
            let expected = reference(true, || intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap());
            assert_eq!(GRID_CONTENT_QUERY_CALLS.with(|calls| calls.get()), (3, 3));
            assert_eq!(actual.min_content, expected.min_content);
            assert_eq!(actual.max_content, expected.max_content);
        }
    }

    #[test]
    fn spanning_and_minmax_grid_tracks_keep_both_width_queries() {
        for (tracks, placement) in [
            ("min-content max-content", "grid-column:1/3"),
            ("minmax(min-content,max-content)", ""),
            ("minmax(max-content,max-content)", ""),
            ("auto", ""), ("1fr", ""), ("fit-content(120px)", ""),
        ] {
            let source = format!("<style>body{{margin:0}}#grid{{display:grid;width:360px;grid-template-columns:{tracks}}}.item{{{placement}}}</style><div id=grid><div class=item>one two three four</div></div>");
            GRID_CONTENT_QUERY_CALLS.with(|calls| calls.set((0, 0)));
            let (optimized, _) = laid_out(&source, false);
            let queries = GRID_CONTENT_QUERY_CALLS.with(|calls| calls.get());
            assert!(queries.0 > 0 && queries.1 > 0, "{tracks}/{placement}: {queries:?}");
            let (baseline, _) = laid_out(&source, true);
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            geometry(&optimized.root, &mut actual);
            geometry(&baseline.root, &mut expected);
            assert_eq!(actual, expected, "{tracks}/{placement}");
        }
    }

    #[test]
    #[ignore = "manual same-binary single-kind grid intrinsic A/B benchmark"]
    fn plain_grid_track_query_benchmark() {
        for track in ["min-content", "max-content"] {
            let mut source = format!("<style>#grid{{display:grid;grid-template-columns:repeat(8,{track});gap:8px}}.item{{display:flex}}</style><div id=grid>");
            for _ in 0..64 { source.push_str("<div class=item><span>one two three four five six seven eight</span></div>"); }
            source.push_str("</div>");
            let (doc, _) = laid_out(&source, false);
            let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
            let engine = LayoutEngine::new();
            for force in [true, false, false, true] {
                GRID_CONTENT_QUERY_CALLS.with(|calls| calls.set((0, 0)));
                let start = std::time::Instant::now();
                reference(force, || {
                    for _ in 0..100 {
                        std::hint::black_box(intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap());
                    }
                });
                eprintln!("grid track={track} reference={force} iterations=100 width_queries={:?} elapsed={:?}",
                    GRID_CONTENT_QUERY_CALLS.with(|calls| calls.get()), start.elapsed());
            }
        }
    }

    #[test]
    #[ignore = "manual same-binary fixed-grid intrinsic A/B benchmark"]
    fn fixed_grid_column_measurement_benchmark() {
        let mut source = String::from("<style>#grid{display:grid;grid-template-columns:repeat(8,100px);gap:8px}.item{display:flex}.item span{display:block}</style><div id=grid>");
        for _ in 0..64 { source.push_str("<div class=item><span>one two three four five six seven eight</span></div>"); }
        source.push_str("</div>");
        let (doc, _) = laid_out(&source, false);
        let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
        let engine = LayoutEngine::new();
        for force in [true, false, false, true] {
            GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.set(0));
            let start = std::time::Instant::now();
            reference(force, || {
                for _ in 0..100 {
                    std::hint::black_box(intrinsic_column_sizes(&engine, grid, 16.0, 16.0).unwrap());
                }
            });
            eprintln!("fixed grid reference={force} iterations=100 intrinsic_item_calls={} elapsed={:?}",
                GRID_COLUMN_MEASUREMENT_CALLS.with(|calls| calls.get()), start.elapsed());
        }
    }
}

#[cfg(test)]
mod scrollable_column_minimum_tests {
    #[test]
    fn grid_scrollable_item_minimum_preserves_responsive_column_boundary() {
        for overflow in ["auto", "scroll", "hidden", "visible", "clip"] {
            for tracks in ["", "grid-template-columns:1fr", "grid-template-columns:auto"] {
                let html = format!("<style>body{{margin:0}}#outer{{margin:0 20px}}#main{{display:grid;{tracks}}}#strip{{display:flex;overflow:{overflow};padding:4px;border:2px solid}}#wide{{width:1100px;flex:none;height:20px}}#article{{height:30px}}#aside{{height:40px}}@media(min-width:1024px){{#outer{{display:grid;grid-template-columns:calc(100% - 380px) 340px;gap:40px}}}}</style><div id=outer><div id=main><div id=strip><div id=wide></div></div><div id=article></div></div><div id=aside></div></div>");
                for viewport in [800.0, 1000.0, 1280.0, 1600.0] {
                    let doc = crate::tests::harness::parse_and_layout(&html, viewport);
                    let main = crate::dom::query_selector(&doc.root, "#main").unwrap();
                    let strip = crate::dom::query_selector(&doc.root, "#strip").unwrap();
                    let article = crate::dom::query_selector(&doc.root, "#article").unwrap();
                    let aside = crate::dom::query_selector(&doc.root, "#aside").unwrap();
                    let available = viewport - 40.0 - if viewport >= 1024.0 { 380.0 } else { 0.0 };
                    let expected = if matches!(overflow, "visible" | "clip") {
                        available.max(1112.0)
                    } else { available };
                    assert!((main.layout.border_rect.w - available).abs() < 0.01);
                    assert!((strip.layout.border_rect.w - expected).abs() < 0.01,
                        "{overflow}/{tracks}/{viewport}: {:?}", strip.layout.border_rect);
                    assert!((article.layout.border_rect.w - expected).abs() < 0.01);
                    if viewport >= 1024.0 {
                        assert!((aside.layout.border_rect.x - (20.0 + available + 40.0)).abs() < 0.01);
                        if !matches!(overflow, "visible" | "clip") {
                            assert!(article.layout.border_rect.right() <= aside.layout.border_rect.x);
                        }
                    } else {
                        assert!(aside.layout.border_rect.y >= main.layout.border_rect.bottom());
                    }
                }
            }
        }
    }

    #[test]
    fn grid_scrollable_item_keeps_explicit_intrinsic_and_fixed_minima() {
        for (minimum, track, expected) in [
            ("auto", "auto", 300.0), ("600px", "auto", 600.0),
            ("min-content", "auto", 1100.0), ("auto", "min-content", 1100.0),
            ("auto", "max-content", 1100.0),
        ] {
            let html = format!("<style>body{{margin:0}}#grid{{display:grid;width:300px;grid-template-columns:{track}}}#strip{{display:flex;overflow:scroll;min-width:{minimum}}}#wide{{width:1100px;flex:none;height:20px}}</style><div id=grid><div id=strip><div id=wide></div></div></div>");
            let doc = crate::tests::harness::parse_and_layout(&html, 800.0);
            let strip = crate::dom::query_selector(&doc.root, "#strip").unwrap();
            assert!((strip.layout.border_rect.w - expected).abs() < 0.01,
                "{minimum}/{track}: {:?}", strip.layout.border_rect);
        }
    }

    #[test]
    fn grid_item_minimum_contribution_keeps_box_edges_and_preferred_width_caps() {
        for sizing in ["content-box", "border-box"] {
            for (width, minimum, maximum, expected) in [
                ("auto", "600px", "none", 600.0),
                ("auto", "600px", "100px", 600.0),
                ("200px", "auto", "100px", 100.0),
                ("50px", "600px", "100px", 600.0),
            ] {
                let html = format!("<style>body{{margin:0}}#grid{{display:grid;width:300px}}#strip{{display:flex;overflow:auto;box-sizing:{sizing};width:{width};min-width:{minimum};max-width:{maximum};padding:4px;border:2px solid;margin:0 7px}}#wide{{width:1100px;flex:none;height:20px}}#other{{height:20px}}</style><div id=grid><div id=strip><div id=wide></div></div><div id=other></div></div>");
                let doc = crate::tests::harness::parse_and_layout(&html, 800.0);
                let strip = crate::dom::query_selector(&doc.root, "#strip").unwrap();
                let other = crate::dom::query_selector(&doc.root, "#other").unwrap();
                let border = expected + if sizing == "content-box" { 12.0 } else { 0.0 };
                assert!((strip.layout.border_rect.w - border).abs() < 0.01,
                    "{sizing}/{width}/{minimum}/{maximum}: {:?}", strip.layout.border_rect);
                assert!((other.layout.border_rect.w - (border + 14.0).max(300.0)).abs() < 0.01);
                assert!((strip.layout.border_rect.x - 7.0).abs() < 0.01);
            }
        }
    }
}

#[cfg(test)]
mod intrinsic_row_minimum_tests {
    use super::*;

    #[test]
    fn grid_intrinsic_row_minimum_floors_fixed_growth_limit() {
        let lengths = GridTrackLengthContext {
            query: QueryContainerSizes::default(), viewport_w: 800.0, viewport_h: 600.0,
        };
        let mut scratch = TrackGrowthScratch::default();
        for minimum in [GridTrackKind::MinContent, GridTrackKind::MaxContent] {
            for basis in [None, Some(60.0), Some(300.0)] {
                let track = GridTrackSize { kind: GridTrackKind::MinMax,
                    min_kind: minimum, max_kind: GridTrackKind::Fixed, max_value: 40.0,
                    ..Default::default() };
                let mut sizes = [100.0];
                resolve_row_content_sizes(&mut sizes, &mut [], &[track], &GridTrackSize::auto(),
                    basis, 0.0, 16.0, 16.0, lengths, &[(0, 1, 100.0)], &mut scratch, None);
                assert_eq!(sizes, [100.0], "minimum={minimum:?} basis={basis:?}");
            }
        }
        for (track, expected) in [
            (GridTrackSize::fixed(40.0), 40.0),
            (GridTrackSize { kind: GridTrackKind::MinMax, min_kind: GridTrackKind::Fixed,
                min_value: 80.0, max_kind: GridTrackKind::Fixed, max_value: 40.0,
                ..Default::default() }, 80.0),
            (GridTrackSize { kind: GridTrackKind::FitContent, value: 40.0,
                max_kind: GridTrackKind::Fixed, max_value: 40.0, ..Default::default() }, 100.0),
        ] {
            let mut sizes = [100.0];
            resolve_row_content_sizes(&mut sizes, &mut [], &[track], &GridTrackSize::auto(),
                None, 0.0, 16.0, 16.0, lengths, &[(0, 1, 100.0)], &mut scratch, None);
            assert_eq!(sizes, [expected]);
        }
    }

    fn source(track: &str, implicit: bool, height: &str, item_height: f32) -> String {
        let rows = if implicit { format!("grid-auto-rows:{track}") }
            else { format!("grid-template-rows:{track} 20px") };
        format!("<style>body{{margin:0}}#grid{{display:grid;width:100%;align-content:start;{rows};{height};row-gap:7px}}#sample{{grid-row:1;height:{item_height}px;padding:5px;border:2px solid}}#marker{{grid-row:2;height:10px;align-self:start}}</style><div id=grid><div id=sample></div><div id=marker></div></div>")
    }

    #[test]
    fn grid_intrinsic_row_minimum_preserves_outer_contributions_and_responsive_positions() {
        for minimum in ["min-content", "max-content"] {
            for maximum in ["40px", "10%", "calc(20px + 5%)"] {
                for height in ["", "height:300px"] {
                    for implicit in [false, true] {
                        let html = source(&format!("minmax({minimum},{maximum})"), implicit, height, 100.0);
                        for viewport in [320.0, 640.0] {
                            let doc = crate::tests::harness::parse_and_layout(&html, viewport);
                            let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
                            let sample = crate::dom::query_selector(&doc.root, "#sample").unwrap();
                            let marker = crate::dom::query_selector(&doc.root, "#marker").unwrap();
                            assert!((sample.layout.border_rect.h - 114.0).abs() < 0.01);
                            assert!((marker.layout.border_rect.y - grid.layout.content_rect.y - 121.0).abs() < 0.01,
                                "{minimum}/{maximum}/{height}/implicit={implicit}/viewport={viewport}: {:?} {:?}",
                                grid.layout.content_rect, marker.layout.border_rect);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn grid_intrinsic_row_minimum_streamed_updates_and_resize_match_cold() {
        for minimum in ["min-content", "max-content"] {
            let track = format!("minmax({minimum},40px)");
            let html = source(&track, false, "", 100.0);
            let mut frame = crate::frame::EngineFrame::empty(320.0, 300.0);
            frame.start_streaming("https://grid.test/");
            frame.feed_html_chunk(html.as_bytes());
            frame.update_frame();
            let sample_id = frame.doc.get_element_by_id("sample").unwrap();
            let marker_id = frame.doc.get_element_by_id("marker").unwrap();
            for (viewport, height) in [(320.0, 160.0), (640.0, 80.0), (320.0, 120.0)] {
                frame.feed_html_chunk(format!("<style>#sample{{height:{height}px}}</style>").as_bytes());
                frame.resize(viewport, 300.0);
                frame.update_frame();
                assert_eq!(frame.doc.get_element_by_id("sample"), Some(sample_id));
                assert_eq!(frame.doc.get_element_by_id("marker"), Some(marker_id));
                let cold = crate::tests::harness::parse_and_layout(&source(&track, false, "", height), viewport);
                for selector in ["#grid", "#sample", "#marker"] {
                    let actual = crate::dom::query_selector(&frame.doc.root, selector).unwrap();
                    let expected = crate::dom::query_selector(&cold.root, selector).unwrap();
                    assert_eq!(actual.layout.border_rect, expected.layout.border_rect,
                        "{minimum} {selector} viewport={viewport} height={height}");
                }
                let grid = crate::dom::query_selector(&frame.doc.root, "#grid").unwrap();
                let marker = frame.doc.get_node(marker_id).unwrap();
                assert!((marker.layout.border_rect.y - grid.layout.content_rect.y - height - 21.0).abs() < 0.01);
            }
        }
    }

    #[test]
    fn grid_cyclic_rows_preserve_subgrid_growth_limit_contributions() {
        for track in ["minmax(0px,max-content)", "fit-content(150px)"] {
            for percentage in [0.0f32, 25.0, 50.0] {
                let html = format!("<style>body{{margin:0}}#grid{{display:grid;grid-template-columns:100px;grid-template-rows:{track} {percentage}%;align-content:start}}#sub{{display:grid;grid-template-rows:subgrid;grid-row:1}}#item{{height:100px}}#marker{{grid-row:2;height:10px;align-self:start}}</style><div id=grid><div id=sub><div id=item></div></div><div id=marker></div></div>");
                // Grid 12.6 grows the zero base only into remaining space,
                // capped at its 100px growth limit. Fit-content keeps its
                // automatic 100px minimum even when the used rows overflow.
                let used = if track.starts_with("minmax") {
                    (110.0 - percentage * 1.1).min(100.0)
                } else { 100.0 };
                for viewport in [320.0, 640.0] {
                    let doc = crate::tests::harness::parse_and_layout(&html, viewport);
                    let grid = crate::dom::query_selector(&doc.root, "#grid").unwrap();
                    let sub = crate::dom::query_selector(&doc.root, "#sub").unwrap();
                    let marker = crate::dom::query_selector(&doc.root, "#marker").unwrap();
                    assert!((grid.layout.content_rect.h - 110.0).abs() < 0.01, "intrinsic {track}: {:?}", grid.layout.content_rect);
                    assert!((sub.layout.border_rect.h - used).abs() < 0.01,
                        "used {track}/{percentage}%: {:?}, expected {used}", sub.layout.border_rect);
                    assert!((marker.layout.border_rect.y - grid.layout.content_rect.y - used).abs() < 0.01,
                        "cyclic used allocation {track}/{percentage}%: {:?}, expected {used}", marker.layout.border_rect);
                    let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
                    assert!((item.layout.border_rect.h - 100.0).abs() < 0.01,
                        "the specified-height grandchild must retain its contribution");
                }
            }
        }
    }
}

#[cfg(test)]
mod row_content_input_reuse_tests {
    use super::*;

    fn reference<R>(repeat: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { GRID_REPEAT_ROW_CONTENT_INPUTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(GRID_REPEAT_ROW_CONTENT_INPUTS.with(|flag| flag.replace(repeat)));
        run()
    }

    #[test]
    fn grid_row_content_inputs_prepare_once_for_both_cyclic_bases() {
        let mut repeats = Vec::new();
        let tracks = crate::css::parse_track_list(
            "minmax(min-content,40px) fit-content(80px) 25% auto", &mut repeats);
        let maxima = [(0, 1, 100.0), (1, 2, 60.0), (2, 3, 20.0),
            (0, 2, 200.0), (1, 4, 260.0), (0, 4, 300.0)];
        let auto = GridTrackSize::auto();
        let lengths = GridTrackLengthContext {
            query: QueryContainerSizes::default(), viewport_w: 800.0, viewport_h: 600.0,
        };
        let run = |repeat: bool| {
            GRID_ROW_CONTENT_INPUT_WORK.with(|work| work.set([0; 4]));
            let mut prepared = (!repeat).then(|| RowContentInputs::new(4, &tracks, &auto, &maxima));
            let mut scratch = TrackGrowthScratch::default();
            let mut result = Vec::new();
            let mut allocation = None;
            for basis in [None, Some(320.0)] {
                let mut sizes = [100.0, 60.0, 20.0, 0.0];
                let mut spans = maxima[3..].to_vec();
                resolve_row_content_sizes(&mut sizes, &mut spans, &tracks, &auto,
                    basis, 8.0, 16.0, 16.0, lengths, &maxima, &mut scratch, prepared.as_mut());
                if let Some(inputs) = &prepared {
                    let current = (inputs.single_maxima.as_ptr(), inputs.spanning_maxima.as_ptr());
                    if let Some(previous) = allocation { assert_eq!(current, previous); }
                    allocation = Some(current);
                }
                result.push(sizes.map(f32::to_bits));
            }
            (result, GRID_ROW_CONTENT_INPUT_WORK.with(|work| work.get()))
        };
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, [1, 6, 4, 3]);
        assert_eq!(expected.1, [2, 12, 8, 6]);
    }

    #[test]
    fn grid_row_content_inputs_rebuild_for_new_tracks_fonts_and_contributions() {
        for (track_source, font_px, root_px, count) in [
            ("fit-content(3em) minmax(max-content,20px) calc(10px + 25%) auto", 16.0, 16.0, 4),
            ("fit-content(3em) minmax(max-content,20px) calc(10px + 25%) auto", 24.0, 20.0, 4),
            ("minmax(0px,max-content) fit-content(20%) 0.5fr", 20.0, 18.0, 5),
        ] {
            let mut repeats = Vec::new();
            let tracks = crate::css::parse_track_list(track_source, &mut repeats);
            let auto = GridTrackSize::auto();
            let lengths = GridTrackLengthContext {
                query: QueryContainerSizes::default(), viewport_w: 600.0, viewport_h: 400.0,
            };
            for contribution in [80.0, 160.0, 40.0] {
                let maxima = [(0, 1, contribution), (1, 2, 60.0), (0, count, contribution * 3.0)];
                let mut inputs = RowContentInputs::new(count, &tracks, &auto, &maxima);
                let mut scratch = TrackGrowthScratch::default();
                for basis in [None, Some(200.0), Some(400.0)] {
                    let mut actual = vec![20.0; count];
                    let mut expected = actual.clone();
                    let mut spans = vec![maxima[2]];
                    resolve_row_content_sizes(&mut actual, &mut spans, &tracks, &auto,
                        basis, 3.0, font_px, root_px, lengths, &maxima, &mut scratch, Some(&mut inputs));
                    resolve_row_content_sizes(&mut expected, &mut vec![maxima[2]], &tracks, &auto,
                        basis, 3.0, font_px, root_px, lengths, &maxima, &mut TrackGrowthScratch::default(), None);
                    assert_eq!(actual.iter().map(|size| size.to_bits()).collect::<Vec<_>>(),
                        expected.iter().map(|size| size.to_bits()).collect::<Vec<_>>(),
                        "{track_source} font={font_px} contribution={contribution} basis={basis:?}");
                }
            }
        }
    }

    fn geometry(root: &WebCore) -> Vec<([u32; 4], [u32; 4], u32)> {
        let mut result = Vec::new();
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            let bits = |rect: Rect| [rect.x.to_bits(), rect.y.to_bits(), rect.w.to_bits(), rect.h.to_bits()];
            result.push((bits(node.layout.border_rect), bits(node.layout.content_rect), node.layout.baseline.to_bits()));
            pending.extend(node.effective_children().iter().rev());
        }
        result
    }

    #[test]
    fn grid_row_content_inputs_cold_warm_resize_style_font_and_pixel_parity() {
        let source = "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#grid{display:grid;grid-template-columns:100px 1fr;grid-template-rows:minmax(min-content,40px) fit-content(calc(3em + 5%)) 25%;gap:3px;align-content:start}#sub{display:grid;grid-template-rows:subgrid;grid-row:1/3}#span{grid-column:2;grid-row:1/3;min-height:0}#tail{grid-column:1/3;grid-row:3}</style><div id=grid><section id=sub><div id=text>office ffi wrapping words</div><div>second row</div></section><div id=span>spanning content with more wrapping words</div><div id=tail>tail</div></div>";
        for scale in [1.0, 2.0] {
            let run = |repeat: bool| reference(repeat, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(source), 420.0, 400.0);
                frame.engine.font_system = Some(&mut renderer.font_system);
                frame.engine.scale = scale;
                let mut snapshots = Vec::new();
                for (pass, width) in [420.0, 420.0, 180.0, 640.0, 320.0].into_iter().enumerate() {
                    if pass >= 2 {
                        frame.resize(width, 400.0);
                        let grid = frame.doc.get_element_by_id("grid").unwrap();
                        frame.doc.set_style_property(grid, "grid-template-rows", match pass {
                            2 => "minmax(max-content,30px) fit-content(4em) calc(10px + 20%)",
                            3 => "fit-content(50px) minmax(min-content,20px) 25%",
                            _ => "minmax(0px,max-content) fit-content(30%) 25%",
                        });
                        let text = frame.doc.get_element_by_id("text").unwrap();
                        frame.set_text_content(text, "changed office ffi wrapping words");
                        frame.doc.set_style_property(text, "font-size", if pass == 2 { "21px" } else { "16px" });
                        if pass == 4 {
                            let extra = crate::layout::inline_layout::cache_test_font_system(true);
                            renderer.font_system.db_mut().push_face_info(extra.db().faces().next().unwrap().clone());
                            frame.mark_layout_dirty();
                        }
                    }
                    GRID_ROW_CONTENT_INPUT_WORK.with(|work| work.set([0; 4]));
                    frame.update_frame();
                    let layout = geometry(&frame.doc.root);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut frame.doc, &mut pixels, scale);
                    snapshots.push((layout, pixels.data().to_vec(), GRID_ROW_CONTENT_INPUT_WORK.with(|work| work.get())));
                }
                snapshots
            });
            let actual = run(false);
            let expected = run(true);
            let mut reduced = false;
            for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(actual.0, expected.0, "geometry DPR={scale} pass={pass}");
                assert_eq!(actual.1, expected.1, "pixels DPR={scale} pass={pass}");
                for index in 0..4 { assert!(actual.2[index] <= expected.2[index], "work DPR={scale} pass={pass}"); }
                reduced |= actual.2[0] < expected.2[0] && actual.2[1] < expected.2[1];
            }
            assert!(reduced, "fixture must exercise cyclic row input reuse");
        }
    }
}

#[cfg(test)]
mod percentage_padding_row_tests {
    #[test]
    fn grid_subgrid_inherits_parent_named_lines_with_local_indices() {
        let doc = crate::tests::harness::parse_and_layout(r#"
            <style>body{margin:0}#grid{display:grid;width:600px;
            grid-template-columns:50px [main-content-start] 200px 300px [main-content-end] 50px}
            #sub{display:grid;grid-template-columns:subgrid;grid-column:2/4}
            #item{grid-column:main-content;height:40px;display:flex}
            </style><div id=grid><section id=sub><div id=item></div></section></div>"#,800.0);
        let item = crate::dom::query_selector(&doc.root,"#item").unwrap();
        assert!((item.layout.border_rect.x-50.0).abs()<0.01,"{:?}",item.layout.border_rect);
        assert!((item.layout.border_rect.w-500.0).abs()<0.01,"{:?}",item.layout.border_rect);
    }

    #[test]
    fn grid_absolute_static_position_recomputes_after_block_to_grid_cascade() {
        let mut doc = crate::parse_html(r#"
            <style>body{margin:8px}#grid{width:400px;height:120px}
            #absolute{position:absolute;width:100px;height:40px}
            body.ready{margin:0}body.ready #grid{display:grid;justify-items:center;align-items:center}
            </style><div id=grid><div id=absolute></div></div>"#);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc,800.0);
        let initial = crate::dom::query_selector(&doc.root,"#absolute").unwrap();
        assert!((initial.layout.border_rect.x-8.0).abs()<0.01,"{:?}",initial.layout.border_rect);
        let body = doc.get_elements_by_tag_name("body")[0];
        doc.set_attribute(body,"class","ready");
        doc.style_dirty = true;
        engine.layout(&mut doc,800.0);
        let item = crate::dom::query_selector(&doc.root,"#absolute").unwrap();
        assert!((item.layout.border_rect.x-150.0).abs()<0.01,"{:?}",item.layout.border_rect);
        assert!((item.layout.border_rect.y-40.0).abs()<0.01,"{:?}",item.layout.border_rect);
        let cold = crate::tests::harness::parse_and_layout(r#"
            <style>body{margin:0}#grid{width:400px;height:120px;display:grid;
            justify-items:center;align-items:center}#absolute{position:absolute;width:100px;height:40px}</style>
            <div id=grid><div id=absolute></div></div>"#,800.0);
        let cold_item = crate::dom::query_selector(&cold.root,"#absolute").unwrap();
        assert_eq!(item.layout.border_rect,cold_item.layout.border_rect);
    }

    #[test]
    fn grid_absolute_named_area_keeps_explicit_inset_containing_block() {
        let doc = crate::tests::harness::parse_and_layout(r#"
            <style>body{margin:0}#grid{display:grid;position:relative;width:400px;
            grid-template-columns:100px 300px;grid-template-rows:120px;
            grid-template-areas:"side main"}#absolute{position:absolute;grid-area:main;
            left:10px;top:20px;width:50px;height:40px}</style>
            <div id=grid><div id=absolute></div></div>"#,800.0);
        let item = crate::dom::query_selector(&doc.root,"#absolute").unwrap();
        assert!((item.layout.border_rect.x-110.0).abs()<0.01,"{:?}",item.layout.border_rect);
        assert!((item.layout.border_rect.y-20.0).abs()<0.01,"{:?}",item.layout.border_rect);
    }

    #[test]
    fn grid_absolute_named_area_supplies_auto_inset_static_rectangle() {
        for (alignment, x, y) in [("start",100.0,0.0),("center",225.0,40.0)] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}#grid{{display:grid;position:relative;width:400px;
                grid-template-columns:100px 300px;grid-template-rows:120px;
                grid-template-areas:"side main"}}#absolute{{position:absolute;grid-area:main;
                justify-self:{alignment};align-self:{alignment};width:50px;height:40px}}</style>
                <div id=grid><div id=absolute></div></div>"#),800.0);
            let item = crate::dom::query_selector(&doc.root,"#absolute").unwrap();
            assert!((item.layout.border_rect.x-x).abs()<0.01,"{alignment}: {:?}",item.layout.border_rect);
            assert!((item.layout.border_rect.y-y).abs()<0.01,"{alignment}: {:?}",item.layout.border_rect);
        }
    }

    #[test]
    fn grid_auto_columns_include_border_box_math_width_outer_edges() {
        for (width, sizing, expected) in [
            ("309px", "border-box", 309.0),
            ("min(309px,calc(100vw - 3rem))", "border-box", 309.0),
            ("min(309px,calc(100vw - 3rem))", "content-box", 379.0),
        ] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}#grid{{display:grid;grid-auto-flow:column;
                width:1600px;gap:24px;justify-content:start}}
                .item{{width:{width};box-sizing:{sizing};padding:32px;border:3px solid;height:100px}}
                </style><div id=grid><div class=item></div><div class=item></div>
                <div class=item></div><div class=item></div></div>"#),1800.0);
            let grid = crate::dom::query_selector(&doc.root,"#grid").unwrap();
            for (index, item) in grid.children.iter().filter(|n|n.tag=="div").enumerate() {
                assert!((item.layout.border_rect.w-expected).abs()<0.01,
                    "{width}/{sizing}: {:?}",item.layout.border_rect);
                assert!((item.layout.border_rect.x-index as f32*(expected+24.0)).abs()<0.01,
                    "{width}/{sizing}/{index}: {:?}",item.layout.border_rect);
            }
        }
    }

    #[test]
    fn grid_column_flow_max_content_uses_all_implicit_columns() {
        for (rows, expected) in [("none",1340.0),("100px 100px",674.0)] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}#grid{{display:grid;grid-auto-flow:column;
                grid-template-rows:{rows};width:max-content;padding-right:32px;gap:24px}}
                .item{{width:min(309px,calc(100vw - 3rem));box-sizing:border-box;
                padding:32px;display:flex;flex-wrap:wrap;height:100px}}
                </style><div id=grid><div class=item></div><div class=item></div>
                <div class=item></div><div class=item></div></div>"#),1280.0);
            let grid = crate::dom::query_selector(&doc.root,"#grid").unwrap();
            assert!((grid.layout.border_rect.w-expected).abs()<0.01,
                "{rows}: {:?}",grid.layout.border_rect);
        }
    }

    #[test]
    fn grid_adjacent_variable_tracks_keep_token_boundaries_and_stretch() {
        let doc = crate::tests::harness::parse_and_layout(r#"
            <style>body{margin:0}#grid{--first:120px;--second:59px;display:grid;
            height:120px;grid-template-rows:var(--first)var(--second)}
            #item{display:flex;align-items:center}#child{height:40px;width:100px}</style>
            <div id=grid><div id=item><div id=child></div></div></div>"#,1280.0);
        let item = crate::dom::query_selector(&doc.root,"#item").unwrap();
        let child = crate::dom::query_selector(&doc.root,"#child").unwrap();
        assert!((item.layout.border_rect.h-120.0).abs()<0.01,"{:?}",item.layout.border_rect);
        assert!((child.layout.border_rect.y-40.0).abs()<0.01,"{:?}",child.layout.border_rect);
    }

    #[test]
    fn grid_definite_row_spans_supply_height_to_auto_column_image_measurement() {
        for (rows,container,item,span,width) in [
            ("100px","","",1,200.0),
            ("40px 60px","","",2,220.0),
            ("calc(30px + 20px) 50px","","",2,220.0),
            ("minmax(100px,100px)","","",1,200.0),
            ("none","grid-auto-rows:50px","",2,220.0),
            ("25% 25%","height:200px","",2,220.0),
            ("50px 70px","height:300px;align-content:space-between","",2,600.0),
            ("100px","","padding:10px;border:2px solid",1,176.0),
        ] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}
                #grid{{display:grid;width:800px;grid-template-columns:auto 1fr;
                    grid-template-rows:{rows};row-gap:10px;{container}}}
                #item{{grid-column:1;grid-row:1/span {span};box-sizing:border-box;{item}}}
                .wrapper{{height:100%}}
                img{{display:block;height:100%;width:auto}}
                #other{{grid-column:2;grid-row:1}}
                </style><div id=grid><div id=item><div class=wrapper>
                <img width=800 height=400></div></div><div id=other></div></div>"#),1000.0);
            let node = crate::dom::query_selector(&doc.root,"#item").unwrap();
            assert!((node.layout.border_rect.w-width).abs()<0.01,
                "{rows}/{container}/{item}: {:?}",node.layout.border_rect);
        }
    }

    #[test]
    fn grid_indefinite_or_unstretched_rows_do_not_invent_image_height_bases() {
        for (rows,item) in [("50%",""),("auto",""),("100px","align-self:start"),
            ("100px","margin-top:auto")] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}
                #grid{{display:grid;width:1000px;grid-template-columns:auto 1fr;grid-template-rows:{rows}}}
                #item{{{item}}}.wrapper{{height:100%}}img{{display:block;height:100%;width:auto}}
                </style><div id=grid><div id=item><div class=wrapper><img width=800 height=400>
                </div></div><div></div></div>"#),1200.0);
            let node = crate::dom::query_selector(&doc.root,"#item").unwrap();
            assert_eq!(node.layout.border_rect.w,800.0,"{rows}/{item}");
        }
    }

    #[test]
    fn grid_flexible_spans_keep_fixed_percentage_and_mixed_outer_floors() {
        for (rows,plain,mixed) in [("0fr 0fr",160.0,193.0),("1fr 1fr",160.0,193.0),("1fr 2fr",240.0,240.0)] {
            for (edges,wanted) in [
                ("padding-bottom:160px",plain),
                ("padding-bottom:80%",plain),
                ("padding-bottom:calc(80% + 10px);border-bottom:5px solid;margin-top:7px;margin-bottom:11px",mixed),
            ] {
                for sizing in ["border-box","content-box"] {
                    let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                        <style>body{{margin:0}}
                        #grid{{display:grid;width:400px;grid-template-columns:200px 200px;grid-template-rows:{rows}}}
                        #span{{grid-column:1;grid-row:1/3;overflow:hidden;position:relative;box-sizing:{sizing};{edges}}}
                        #overlay{{position:absolute;height:100%;width:100%}}
                        #first{{grid-column:2;grid-row:1;height:80px}}
                        #second{{grid-column:2;grid-row:2;height:20px}}
                        </style><div id=grid><div id=span><div id=overlay></div></div>
                        <div id=first></div><div id=second></div></div>"#),800.0);
                    let node = crate::dom::query_selector(&doc.root,"#grid").unwrap();
                    assert!((node.layout.border_rect.h-wanted).abs()<0.01,
                        "{rows}/{edges}/{sizing}: {:?}",node.layout.border_rect);
                }
            }
        }
    }

    #[test]
    fn grid_zero_fraction_spans_preserve_fixed_outer_minimum_edges() {
        for extra in ["", "box-sizing:border-box", "box-sizing:content-box"] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}
                #grid{{display:grid;width:200px;grid-template-columns:1fr;grid-template-rows:0fr 0fr}}
                #span{{grid-column:1;grid-row:1/3;overflow:hidden;position:relative;
                    padding-top:20px;padding-bottom:10px;border-top:3px solid;border-bottom:5px solid;
                    margin-top:7px;margin-bottom:11px;{extra}}}
                #overlay{{position:absolute;height:1000px}}
                #first{{grid-column:1;grid-row:1}}
                #second{{grid-column:1;grid-row:2}}
                </style><div id=grid><div id=span><div id=overlay></div></div>
                <div id=first></div><div id=second></div></div>"#),800.0);
            for (id,height) in [("grid",56.0),("span",38.0),("first",28.0),("second",28.0)] {
                let node = crate::dom::query_selector(&doc.root,&format!("#{id}")).unwrap();
                assert_eq!(node.layout.border_rect.h,height,"{extra}/{id}");
            }
        }
    }

    #[test]
    fn grid_percentage_padding_with_only_absolute_children_sizes_fractional_rows() {
        let doc = crate::tests::harness::parse_and_layout(r#"
            <style>
            body { margin:0 }
            * { box-sizing:border-box }
            #grid { display:grid;width:1160px;gap:3px;grid-template-columns:2fr 1fr 1fr;
                grid-template-rows:1fr 1fr;grid-template-areas:'main wide wide' 'main a b' }
            .card { position:relative;overflow:hidden;padding-bottom:40%;font:15px/1.5 sans-serif }
            #main { grid-area:main;padding-bottom:80% }
            #wide { grid-area:wide }
            #a { grid-area:a }
            #b { grid-area:b }
            .image,.caption { position:absolute;width:100%;height:100%;top:0;left:0 }
            .wrapper { position:relative;height:100%;overflow:hidden }
            .caption { display:flex;align-items:end;padding:20px }
            </style>
            <div id=grid>
              <div id=main class=card>
                <div class=image><div class=wrapper><div class=image></div></div></div>
                <div class=caption><h3>Absolute caption with multiple words</h3></div>
              </div>
              <div id=wide class=card>
                <div class=image><div class=wrapper><div class=image></div></div></div>
                <div class=caption><h3>Another absolute caption</h3></div>
              </div>
              <div id=a class=card><div class=image></div></div>
              <div id=b class=card><div class=image></div></div>
            </div>"#, 1280.0);
        for (id, expected) in [("grid",467.0),("main",467.0),("wide",232.0),("a",232.0),("b",232.0)] {
            let node = crate::dom::query_selector(&doc.root,&format!("#{id}")).unwrap();
            assert!((node.layout.border_rect.h-expected).abs()<0.1,
                "{id}: expected {expected}, got {:?}",node.layout.border_rect);
        }
    }

    #[test]
    fn grid_flexible_span_keeps_fixed_neighbors_and_max_content_contributions() {
        let doc = crate::tests::harness::parse_and_layout(r#"
            <style>
            body { margin:0 }
            #grid { display:grid;width:400px;grid-template-columns:1fr 1fr;
                grid-template-rows:100px 1fr 1fr }
            #span { grid-column:1;grid-row:1/4;position:relative;overflow:hidden;
                box-sizing:border-box;padding-bottom:160% }
            #overlay { position:absolute;height:1000px;width:100% }
            #single { grid-column:2;grid-row:2;height:120px }
            </style>
            <div id=grid><div id=span><div id=overlay></div></div><div id=single></div></div>
            "#, 800.0);
        let grid = crate::dom::query_selector(&doc.root,"#grid").unwrap();
        let span = crate::dom::query_selector(&doc.root,"#span").unwrap();
        assert_eq!(grid.layout.border_rect.h,340.0);
        assert_eq!(span.layout.border_rect.h,340.0);
    }
}

/// Document-independent compatibility API using the typed parser and shared
/// sizing algorithm. Intrinsic contributions and viewport units need an owner.
pub fn parse_track_sizes(
    template: &str,
    container: f32,
    font_px: f32,
    root_font_px: f32,
) -> Vec<f32> {
    let mut auto_repeat = Vec::new();
    let tracks = crate::css::parse_track_list(template, &mut auto_repeat);
    let lengths = GridTrackLengthContext {
        query: QueryContainerSizes::default(),
        viewport_w: 0.0,
        viewport_h: 0.0,
    };
    let tracks = resolve_track_sizes(
        &tracks,
        &auto_repeat,
        container,
        font_px,
        root_font_px,
        lengths,
    );
    resolve_to_pixels(
        &tracks,
        &GridTrackSize::auto(),
        container,
        0.0,
        tracks.len(),
        font_px,
        root_font_px,
        &[],
        &[],
        lengths,
        false,
    )
}
