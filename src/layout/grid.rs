use super::{Constraints, IntrinsicSizes};
#[allow(unused_imports)]
use crate::css::parse_single_track;
use crate::css::property_defs::{
    SAFETY_ALIGN_ITEMS, SAFETY_ALIGN_SELF, SAFETY_JUSTIFY_ITEMS, SAFETY_JUSTIFY_SELF,
};
use crate::layout::block::{apply_relative_offset_in, unwrap_anonymous_children};
use crate::layout::{LayoutEngine, ResolvedBox, layout_positioned, shift_rects};
use crate::types::*;
use crate::stack_frames::own_frame;

/// css-grid-3 `display: grid-lanes` (masonry) layout.
pub(crate) mod grid_lanes;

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
    /// Row sizes of the first pass when columns are re-resolved
    /// (`layout_grid_physical`, css-grid-1 §12.1 step 3).
    sized_rows: Option<std::rc::Rc<Vec<f32>>>,
}

#[derive(Default)]
struct RowRerun {
    /// Grids whose next pass reports its row sizes.
    capture: std::collections::HashMap<u32, Option<Vec<f32>>>,
    /// Grids re-resolving their columns against these row sizes.
    sized: std::collections::HashMap<u32, std::rc::Rc<Vec<f32>>>,
    /// The re-resolved columns' total size (tracks and gutters).
    columns: std::collections::HashMap<u32, f32>,
}

thread_local! {
    static ROW_RERUN: std::cell::RefCell<RowRerun> = Default::default();
    /// Subgrids being laid out as grids with fixed tracks in their
    /// subgridded axes: the track count per axis (columns, rows), which
    /// placement may not exceed (css-grid-2 §9: no implicit tracks there).
    static SUBGRID_AXES: std::cell::RefCell<std::collections::HashMap<u32, [Option<usize>; 2]>> =
        Default::default();
    /// css-grid-2 §9: baseline-aligned items of a row subgrid share the
    /// parent's baseline groups. While a parent measures its row subgrids
    /// they report (parent row, baseline) here, edges included.
    static SUBGRID_BASELINE_MEMBERS: std::cell::RefCell<Option<Vec<(usize, GridBaseline)>>> =
        const { std::cell::RefCell::new(None) };
    /// The parent's baseline groups over a row subgrid's rows, in the
    /// subgrid's own coordinates, keyed by the subgrid's node id; the
    /// subgrid aligns its items to them.
    static SUBGRID_ROW_BASELINES: std::cell::RefCell<std::collections::HashMap<u32, Vec<[Option<(f32, f32)>; 2]>>> =
        Default::default();
    /// The parent's row-axis baseline groups over a column subgrid's
    /// columns, in the subgrid's own order, keyed by the subgrid's node id
    /// while its fixed-track pass runs (`column_baseline_groups`). The
    /// parent inserts the entry around that one call and restores what was
    /// there, so nested grids and intrinsic passes see only their own.
    /// (Follow-up: carry this and `SUBGRID_ROW_BASELINES` in the pass
    /// context instead of thread-locals.)
    static SUBGRID_COL_BASELINES: std::cell::RefCell<std::collections::HashMap<u32, Vec<[Option<(f32, f32)>; 2]>>> =
        Default::default();
    /// A column subgrid's row-axis baseline members, in its own columns,
    /// while its fixed-track pass runs inside its parent's measurement or
    /// placement (keyed by its node id; inserted and restored around that
    /// one call by `layout_subgrid_with_fixed_tracks`).
    static SUBGRID_X_MEMBERS_OUT: std::cell::RefCell<std::collections::HashMap<u32, Vec<(usize, usize, GridBaseline)>>> =
        Default::default();
    /// While `column_baseline_shims` lays out a probe copy of a grid (by node
    /// id): the total width of its columns once grown for baseline shims
    /// (0 when they did not grow).
    static COLUMN_SHIM_PROBE: std::cell::Cell<Option<(u32, f32)>> = const { std::cell::Cell::new(None) };
    /// While `column_rerun_width` lays out a probe copy of a grid (by node
    /// id): the total of its columns re-resolved against its rows (§12.1
    /// step 3; 0 when they were not).
    static COLUMN_RERUN_PROBE: std::cell::Cell<Option<(u32, f32)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Keeps every subgrid on the simplified path (its own instrumentation
    /// tests measure that path's reuse).
    static SUBGRID_SIMPLIFIED_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While alive, subgrids take the simplified path (tests only).
#[cfg(test)]
pub(crate) struct SimplifiedSubgrids(bool);

#[cfg(test)]
impl SimplifiedSubgrids {
    pub(crate) fn new() -> Self { Self(SUBGRID_SIMPLIFIED_ONLY.with(|flag| flag.replace(true))) }
}

#[cfg(test)]
impl Drop for SimplifiedSubgrids {
    fn drop(&mut self) { SUBGRID_SIMPLIFIED_ONLY.with(|flag| flag.set(self.0)); }
}

fn sized_rows_for(node: &WebCore) -> Option<std::rc::Rc<Vec<f32>>> {
    ROW_RERUN.with(|rerun| rerun.borrow().sized.get(&node.node_id).cloned())
}

impl RowTrackMeasurements {
    fn new(rows: usize) -> Self {
        // Placement already uses this bound; out-of-range rows retain the
        // uncached resolver rather than expanding per-pass state indefinitely.
        Self { inline: [None; 4], overflow: Vec::new(), rows: rows.min(MAX_GRID_SPAN), sized_rows: None }
    }

    fn get(&mut self, row: usize, resolve: impl FnOnce() -> Option<f32>) -> Option<f32> {
        if let Some(size) = self.sized_rows.as_ref().and_then(|rows| rows.get(row)) { return Some(*size); }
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
    retained: &mut Option<Box<SubgridContext>>, col_span: (usize, usize), row_span: (usize, usize),
    span_names: Option<[std::collections::HashMap<String, Vec<usize>>; 2]>,
    build: impl FnOnce() -> SubgridContext, apply: impl FnOnce(&SubgridContext) -> R,
) -> R {
    // Span-specific line names (a parent with collapsed `auto-fit` tracks,
    // `subgrid_span_line_names`) replace the shared ones.
    let build = || {
        let mut context = build();
        if let Some([columns, rows]) = span_names.clone() {
            context.col_line_names = columns;
            context.row_line_names = rows;
        }
        context
    };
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
    // Boxed: the retained context lives in the recursive frame of
    // `layout_grid_tracks` (`crate::stack_frames`).
    let context = retained.get_or_insert_with(|| Box::new(build()));
    context.col_span = col_span;
    context.row_span = row_span;
    if let Some([columns, rows]) = span_names {
        context.col_line_names = columns;
        context.row_line_names = rows;
    }
    apply(&**context)
}

#[derive(Clone, Copy)]
enum ColumnContentDemand { Both, Minimum, Maximum }

fn column_content_demand(
    tracks: &[GridTrackSize], implicit: &GridTrackSize, start: usize, end: usize,
    minimum_for_baseline: bool,
) -> ColumnContentDemand {
    #[cfg(test)]
    if GRID_FORCE_PAIRED_CONTENT_QUERIES.with(|flag| flag.get()) { return ColumnContentDemand::Both; }
    // An orthogonal baseline-aligned item can use its min-content width
    // for both contributions, even in a max-content track.
    if minimum_for_baseline { return ColumnContentDemand::Minimum; }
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
    // css-sizing-3 §5.1: a `min-content` or `max-content` preferred width
    // is the item's size for both contributions (WPT
    // `subgrid/standalone-axis-size-005`: a `width: min-content` item
    // contributes its min-content width to a max-content column).
    let (demand, keyword) = match child.style.box_.width {
        CssLength::MinContent => (ColumnContentDemand::Minimum, true),
        CssLength::MaxContent => (ColumnContentDemand::Maximum, true),
        _ => (demand, false),
    };
    let sizes = measure_column_content_unclamped(engine, child, font_px, root_font_px, width_basis,
        stretched_height, demand);
    if !keyword { return sizes; }
    // The keyword's size is then clamped by `min-width`/`max-width` like any
    // preferred size (css-sizing-3 §5.2; WPT `subgrid/standalone-axis-size-006`:
    // `width: max-content; max-width: 100px` contributes 100px).
    let child_font = child.style.font_size_px(font_px, root_font_px);
    let extra = if child.style.box_.box_sizing == BoxSizing::BorderBox {
        engine.res_box(&child.style, child_font, width_basis.unwrap_or(0.0), root_font_px).inner_h_space()
    } else { 0.0 };
    let limit = |length: &CssLength| (!length.is_auto() && !matches!(length, CssLength::None)
        && length.intrinsic().is_none() && (!length.has_percentage() || width_basis.is_some()))
        .then(|| (engine.res_len(length, child_font, width_basis.unwrap_or(0.0), root_font_px) - extra).max(0.0));
    let maximum = limit(&child.style.box_.max_width).unwrap_or(f32::INFINITY);
    let minimum = limit(&child.style.box_.min_width).unwrap_or(0.0);
    let clamp = |value: f32| value.min(maximum).max(minimum);
    IntrinsicSizes { min_content: clamp(sizes.min_content), max_content: clamp(sizes.max_content) }
}

fn measure_column_content_unclamped(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
    width_basis: Option<f32>, stretched_height: Option<f32>, demand: ColumnContentDemand,
) -> IntrinsicSizes {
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

/// The content height an item measures its column contribution at, when its
/// rows are definite (`area_h`): the stretched area minus its margins and
/// edges, or a percentage `height` resolved against the area (css-grid-1
/// §6.6: the grid area is the item's containing block; WPT
/// `grid-items/grid-item-inline-contribution-*`: a `height: 100%` item in a
/// 50px row holds a 2:1 `height: 100%` canvas 100px wide, Chrome 154).
fn item_measuring_content_height(engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
    content_w: f32, area_h: f32, stretched: bool) -> Option<f32> {
    let child_font = child.style.font_size_px(font_px, root_font_px);
    let rb = engine.res_box(&child.style, child_font, content_w, root_font_px);
    if stretched {
        return Some((area_h - rb.inner_v_space() - rb.margin_top - rb.margin_bottom).max(0.0));
    }
    let height = &child.style.box_.height;
    if !height.has_percentage() || height.intrinsic().is_some() { return None; }
    let used = engine.res_len(height, child_font, area_h, root_font_px);
    Some(if child.style.box_.box_sizing == BoxSizing::BorderBox { (used - rb.inner_v_space()).max(0.0) } else { used.max(0.0) })
}

fn measure_grid_item_column_contribution(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
    content_w: f32, width_basis: Option<f32>, stretched_height: Option<f32>, demand: ColumnContentDemand,
) -> (IntrinsicSizes, ResolvedBox) {
    let clamp = !matches!(child.style.box_.min_width, CssLength::Auto | CssLength::Zero | CssLength::Px(0.0))
        && !child.style.box_.min_width.has_percentage();
    let repeated_constraints = child.style.box_.min_width.intrinsic().is_some()
        || child.style.box_.max_width.intrinsic().is_some();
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
    if width_basis.is_some() || !child.style.box_.max_width.has_percentage() {
        engine.clamp_resolved_content_width(rbox, child, width_basis.unwrap_or(available),
            font_px, root_font_px);
        return;
    }
    // Sizing 3 5.2.1: a cyclic percentage maximum is `none` for a
    // non-replaced contribution. This caller only clamps non-percentage minima.
    // Compressible replaced minima have already been zero-resolved by the
    // intrinsic measurement helper; do not impose the maximum a second time.
    let extra = if child.style.box_.box_sizing == BoxSizing::BorderBox {
        rbox.inner_h_space()
    } else { 0.0 };
    let minimum = engine.res_len_sizing(&child.style.box_.min_width, child,
        (available - rbox.h_space()).max(0.0), font_px, available, root_font_px)
        .unwrap_or_else(|| (engine.res_len_for_style(&child.style, &child.style.box_.min_width,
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
    tracks: &[GridTrackSize], implicit: &GridTrackSize, start: usize, end: usize, column_gap: f32,
) -> f32 {
    if !child.style.box_.width.is_auto() && !child.style.box_.width.has_percentage() {
        return sizes.min_content;
    }
    let edges = outer.h_space();
    match child.style.box_.min_width {
        CssLength::Auto => {
            let content_based = matches!(child.style.box_.overflow_x, Overflow::Visible | Overflow::Clip)
                && (start..end).any(|index| {
                    let track = tracks.get(index).unwrap_or(implicit);
                    track.kind == GridTrackKind::Auto || track.kind == GridTrackKind::FitContent
                        || track.kind == GridTrackKind::Fractional
                        || track.kind == GridTrackKind::MinMax && track.min_kind == GridTrackKind::Auto
                })
                && (end.saturating_sub(start) <= 1
                    || !matches!(span_growth_group(Some((tracks, implicit)), start, end), SpanGrowthGroup::Flexible));
            if !content_based { return edges; }
            // css-grid-1 §6.6: an item in a single track with a fixed
            // maximum has its content-based minimum clamped to that maximum
            // (stretch fit into the area's maximum size; WPT
            // `subgrid/standalone-axis-size-004`: a `width: 100%` item holding a
            // 200px child keeps its `minmax(auto, 100px)` column at 100px).
            // Only a preferred size that behaves as `auto` (WPT
            // `grid-items/grid-item-min-contribution-fit-content-001`:
            // `fit-content` keeps its min-content contribution).
            // A span over tracks whose maximums are all fixed is clamped to
            // their sum with the gutters (WPT `grid-minimum-size-grid-items-
            // 024`: a 100px line over two `minmax(auto, 0px)` columns needs
            // none of them, over two `minmax(auto, 20px)` ones 40px).
            if !matches!(child.style.box_.width,
                CssLength::MinContent | CssLength::MaxContent | CssLength::FitContent | CssLength::FitContentArg(_))
                && let Some(limit) = fixed_span_maximum(&(start..end).map(|index|
                    tracks.get(index).unwrap_or(implicit).clone()).collect::<Vec<_>>(), end - start, column_gap)
            {
                return sizes.min_content.min(limit.max(edges));
            }
            sizes.min_content
        }
        CssLength::MinContent => sizes.min_content,
        CssLength::MaxContent => sizes.max_content,
        _ => {
            // Grid 12.5: an auto/dependent preferred width contributes its
            // used minimum, not its min-content size. Cyclic minima resolve
            // their percentage against zero (Sizing 3, section 5.2.2).
            let basis = if child.style.box_.min_width.has_percentage() { 0.0 }
                else { width_basis.unwrap_or(0.0) };
            let content = engine.res_len_sizing(&child.style.box_.min_width, child,
                (basis - edges).max(0.0), font_px, basis, root_font_px)
                .unwrap_or_else(|| {
                    let value = engine.res_len_for_style(&child.style, &child.style.box_.min_width,
                        font_px, basis, root_font_px);
                    let extra = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                        outer.inner_h_space()
                    } else { 0.0 };
                    (value - extra).max(0.0)
                });
            content + edges
        }
    }
}

/// css-grid-2 §6.6: the sum of `span` tracks' fixed maximums and the
/// gutters between them, when every track's maximum is a fixed length
/// (`<length>` or `minmax(_, <length>)`); `None` when any is not.
fn fixed_span_maximum(tracks: &[GridTrackSize], span: usize, gap: f32) -> Option<f32> {
    if span == 0 || tracks.len() < span { return None; }
    let total = tracks[..span].iter().try_fold(0.0f32, |sum, track| match track.kind {
        GridTrackKind::Fixed if track.calc_length.is_none() => Some(sum + track.value),
        GridTrackKind::MinMax if track.max_kind == GridTrackKind::Fixed && track.max_calc_length.is_none() =>
            Some(sum + track.max_value),
        _ => None,
    })?;
    Some((total + gap * (span - 1) as f32).max(0.0))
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
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        && !(child.is_text_node() && child.text.chars().all(|ch| ch.is_ascii_whitespace()))
}

fn collect_ordered_grid_items(node: &WebCore) -> Vec<Vec<usize>> {
    let mut previous_order = i32::MIN;
    let mut ordered = true;
    let mut items = collect_grid_children_matching(node, |child| {
        if !is_in_flow_grid_item(child) { return false; }
        ordered &= child.style.layout.order >= previous_order;
        previous_order = child.style.layout.order;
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
            grid_child_ref(node, path).style.layout.order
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

/// Whether `node`'s items, or its subgrids' items, hold font-metric placement math.
fn has_metric_placements(node: &WebCore) -> bool {
    let mut found = false;
    collect_grid_children_matching(node, |child| {
        found = found || crate::css::grid_parse::has_metric_grid_lines(&child.style)
            || (child.style.layout.subgrid_columns || child.style.layout.subgrid_rows) && has_metric_placements(child);
        false
    });
    found
}

/// Placement math reading `ex`/`ch`/`ic`/`cap`/`lh` (`grid-column: calc(10ex / 9px)`)
/// was finalized in the cascade with default font ratios, as the cascade has
/// no font system. Redo it with measured metrics before items are placed,
/// so a quotient near an integer rounds as Chrome's does.
/// Subgrid items are refined with their subgrid's own children, since the
/// parent places them while sizing its tracks.
fn refine_metric_placements(engine: &LayoutEngine, node: &mut WebCore) {
    let is_subgrid = |child: &WebCore| child.style.layout.subgrid_columns || child.style.layout.subgrid_rows;
    let paths = collect_grid_children_matching(node,
        |child| crate::css::grid_parse::has_metric_grid_lines(&child.style) || is_subgrid(child));
    for path in paths {
        let child = grid_child_mut(node, &path);
        if is_subgrid(child) { refine_metric_placements(engine, child); }
        if !crate::css::grid_parse::has_metric_grid_lines(&child.style) { continue; }
        let metrics = engine.length_font_metrics(&child.style);
        let font = child.style.font_size_px(engine.root_font_px, engine.root_font_px);
        let axes = crate::types::length::ViewportAxes::from(child.style.text.writing_mode);
        let mut query = engine.query_container_sizes.get();
        query.fallback_vertical = child.style.text.writing_mode != WritingMode::HorizontalTB;
        let (vw, vh, root) = (engine.viewport_w, engine.viewport_h, engine.root_font_px);
        let resolve = |calc: &crate::types::length::CalcNode|
            calc.resolve_font_query_vp_wide_in(font, 0.0, root, vw, vh, query, &metrics, axes);
        let mut style = (*child.style).clone();
        if crate::css::grid_parse::refine_metric_grid_lines(&mut style, &resolve) {
            child.style = std::sync::Arc::new(style);
            child.layout.layout_dirty = true;
        }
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
    // The recursive path (`intrinsic_column_sizes_physical` measuring the
    // items) runs in this frame; the copies and the other branches have
    // frames of their own (`crate::stack_frames`).
    if node.style.box_.grid_lanes {
        return own_frame(|| grid_lanes::intrinsic_sizes(engine, node, font_px, root_font_px));
    }
    // Shrink-to-fit sizing can read placements before the grid's first
    // layout refined their font-metric math; size a refined copy instead.
    if has_metric_placements(node) {
        return own_frame(|| {
            let mut copy = node.clone();
            refine_metric_placements(engine, &mut copy);
            intrinsic_column_sizes_of(engine, &copy, font_px, root_font_px)
        });
    }
    intrinsic_column_sizes_of(engine, node, font_px, root_font_px)
}

fn intrinsic_column_sizes_of(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> Option<IntrinsicSizes> {
    let transposes = transposes_axes(node);
    if !transposes && !needs_physical_subgrids(node, transposes) {
        let sizes = intrinsic_column_sizes_physical(engine, node, font_px, root_font_px)
            .or_else(|| own_frame(|| grid_lanes::grid_intrinsic_fallback(engine, node, font_px, root_font_px)));
        return sizes.map(|sizes| column_baseline_shims(engine, node, sizes, font_px, root_font_px))
            .map(|sizes| column_rerun_width(engine, node, sizes, font_px, root_font_px));
    }
    own_frame(|| intrinsic_column_sizes_transposed(engine, node, transposes, font_px, root_font_px))
}

/// `intrinsic_column_sizes` of a vertical grid, or of one whose subgrids
/// are made physical first, on a copy.
fn intrinsic_column_sizes_transposed(
    engine: &LayoutEngine,
    node: &WebCore,
    transposes: bool,
    font_px: f32,
    root_font_px: f32,
) -> Option<IntrinsicSizes> {
    let mut transposed = node.clone();
    let mut saved = Vec::new();
    physicalize_subgrids(&mut transposed, &mut Vec::new(), transposes && inline_axis_runs_upward(&node.style),
        &mut saved);
    let sizes = if !transposes { intrinsic_column_sizes_physical(engine, &transposed, font_px, root_font_px) } else {
        // The physical width of a vertical grid is its block size, the total
        // of its block-axis tracks, for min-content and max-content alike
        // (css-sizing-3 §5.1: block-axis intrinsic sizes are the content size).
        // Baseline shims of its block-axis tracks widen it too (WPT
        // `grid-self-baseline-vertical-lr-001`: a floated vertical grid of
        // baseline-aligned items).
        transpose_axes(&mut transposed);
        intrinsic_column_sizes_physical(engine, &transposed, font_px, root_font_px)
            .map(|sizes| column_baseline_shims(engine, &transposed,
                IntrinsicSizes { min_content: sizes.max_content, ..sizes }, font_px, root_font_px))
    };
    restore_subgrids(&mut transposed, saved);
    sizes
}

/// css-grid-2 §12.5 / css-align-3 §9.3: baseline shims add to the
/// contributions of content-sized columns, so a shrink-to-fit grid with
/// `justify-self: baseline` items is wider by them (WPT
/// `grid-self-baseline-changes-grid-area-size-010`..`-012`). The shims come
/// from laid-out items, so a copy of the grid lays out at its max-content
/// width and reports its grown columns' total (`COLUMN_SHIM_PROBE`).
#[inline(never)] // stack: its style/node copies stay out of the recursive frames
fn column_baseline_shims(engine: &LayoutEngine, node: &WebCore, sizes: IntrinsicSizes, font_px: f32,
    root_font_px: f32) -> IntrinsicSizes
{
    let justify_items = node.style.layout.justify_items;
    // So do the shims of vertical items content-aligned by baseline in x
    // (WPT `grid-item-content-baseline-001`: a floated grid holds its
    // `vertical-rl` items grown by their shims).
    let has_baseline = collect_ordered_grid_items(node).iter().any(|path| {
        let child = grid_child_ref(node, path);
        matches!(effective_justify_self(child, justify_items), AlignItems::Baseline | AlignItems::LastBaseline)
            || !inline_axis_is_horizontal(child.style.text.writing_mode) && grid_content_baseline(&child.style).is_some()
    });
    if !has_baseline || COLUMN_SHIM_PROBE.with(|probe| probe.get().is_some()) { return sizes; }
    let mut probe = node.clone();
    {
        let style = std::sync::Arc::make_mut(&mut probe.style);
        style.box_.width = CssLength::Px(sizes.max_content);
        style.box_.box_sizing = BoxSizing::ContentBox;
        style.box_.min_width = CssLength::Auto;
        style.box_.max_width = CssLength::None;
    }
    COLUMN_SHIM_PROBE.with(|slot| slot.set(Some((node.node_id, 0.0))));
    engine.layout_box(&mut probe, &Constraints::new(sizes.max_content + 1.0e5, 0.0, 0.0, font_px, root_font_px));
    let growth = COLUMN_SHIM_PROBE.with(|slot| slot.take())
        .map_or(0.0, |(_, total)| (total - sizes.max_content).max(0.0));
    IntrinsicSizes { min_content: sizes.min_content + growth, max_content: sizes.max_content + growth }
}

/// css-grid-1 §12.1 step 3 in a shrink-to-fit width: orthogonal items wrap
/// in the rows step 2 sizes, so the columns they re-resolve can be wider
/// than their unwrapped contributions (WPT `layout-algorithm/grid-intrinsic-
/// size-with-orthogonal-items`: a 150px-tall inline grid holding a vertical
/// `XXX XX X XXX XX X` item is 75px wide, three 150px lines, not one 25px
/// line; Chrome 154). A copy of the grid lays out at its max-content width
/// and reports the re-resolved columns' total (`COLUMN_RERUN_PROBE`).
#[inline(never)] // stack: its style/node copies stay out of the recursive frames
fn column_rerun_width(engine: &LayoutEngine, node: &WebCore, sizes: IntrinsicSizes, font_px: f32,
    root_font_px: f32) -> IntrinsicSizes
{
    if !inline_axis_is_horizontal(node.style.text.writing_mode)
        || COLUMN_RERUN_PROBE.with(|probe| probe.get().is_some())
        || COLUMN_SHIM_PROBE.with(|probe| probe.get().is_some())
        || !collect_ordered_grid_items(node).iter().any(|path|
            !inline_axis_is_horizontal(grid_child_ref(node, path).style.text.writing_mode))
        || !columns_depend_on_rows(engine, node)
    {
        return sizes;
    }
    let mut probe = node.clone();
    {
        let style = std::sync::Arc::make_mut(&mut probe.style);
        style.box_.width = CssLength::Px(sizes.max_content);
        style.box_.box_sizing = BoxSizing::ContentBox;
        style.box_.min_width = CssLength::Auto;
        style.box_.max_width = CssLength::None;
    }
    COLUMN_RERUN_PROBE.with(|slot| slot.set(Some((node.node_id, 0.0))));
    engine.layout_box(&mut probe, &Constraints::new(sizes.max_content + 1.0e5, 0.0, 0.0, font_px, root_font_px));
    let columns = COLUMN_RERUN_PROBE.with(|slot| slot.take()).map_or(0.0, |(_, total)| total);
    if columns <= sizes.max_content + 0.01 { return sizes; }
    IntrinsicSizes { min_content: sizes.min_content, max_content: columns }
}

/// A percentage block size that a definite row could resolve and transfer
/// into an inline size: through a replaced element or a preferred aspect
/// ratio, an orthogonal flow, or a flex or grid container whose lines depend
/// on its height. Other boxes keep their widths whatever their heights are
/// (WPT `grid-items/grid-item-overflow-auto-max-height-percentage`: an
/// `overflow: auto` item with `max-height: 100%` leaves a 100px column).
/// Whether `item`'s subtree has such a percentage, or has any percentage
/// block size together with an orthogonal box, whose inline size it may set.
fn percentage_heights_shape_width(engine: &LayoutEngine, grid: &WebCore, item: &WebCore) -> bool {
    let (mut percentage, mut orthogonal) = (false, false);
    let mut descendants = vec![item];
    while let Some(child) = descendants.pop() {
        if percentage_height_can_shape_width(engine, grid, child) { return true; }
        let style = &child.style.box_;
        percentage |= style.height.has_percentage() || style.min_height.has_percentage()
            || style.max_height.has_percentage();
        orthogonal |= orthogonal_with_free_width(grid, child);
        if percentage && orthogonal { return true; }
        descendants.extend(child.effective_children());
    }
    false
}

/// An orthogonal box whose physical width (its block size) can follow its
/// content: a vertical box with a fixed `width` keeps it whatever its
/// percentage `height` (inline size) resolves to (WPT `grid-self-baseline-
/// not-applied-if-sizing-cyclic-dependency-001`: a `width: 25px; height:
/// 100%` vertical item still widens an inline grid's implicit column).
fn orthogonal_with_free_width(grid: &WebCore, child: &WebCore) -> bool {
    if child.style.text.writing_mode == grid.style.text.writing_mode { return false; }
    let style = &child.style.box_;
    let fixed = |length: &CssLength| !length.is_auto() && !length.has_percentage()
        && length.intrinsic().is_none() && !matches!(length, CssLength::None);
    !(fixed(&style.width) && !style.min_width.has_percentage() && !style.max_width.has_percentage())
}

fn percentage_height_can_shape_width(engine: &LayoutEngine, grid: &WebCore, child: &WebCore) -> bool {
    let style = &child.style.box_;
    if !(style.height.has_percentage() || style.min_height.has_percentage() || style.max_height.has_percentage()) {
        return false;
    }
    engine.intrinsic_dimensions(child).is_some()
        || matches!(child.tag.as_str(), "iframe" | "embed" | "object" | "img" | "video" | "canvas" | "svg")
        || style.aspect_ratio.is_some_and(|ratio| ratio > 0.0)
        || orthogonal_with_free_width(grid, child)
        || matches!(child.used_display(), Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)
}

/// Tracks whose spanning items the intrinsic fast path distributes: fixed,
/// `auto` and `minmax(auto, <length>)`.
fn span_fast_path_track(track: &GridTrackSize) -> bool {
    matches!(track.kind, GridTrackKind::Fixed | GridTrackKind::Auto)
        || track.kind == GridTrackKind::MinMax && track.min_kind == GridTrackKind::Auto
            && track.max_kind == GridTrackKind::Fixed
        || fixed_minimum_auto_maximum(track)
}

/// `minmax(<length>, auto)`: a fixed base with an `auto` growth limit.
fn fixed_minimum_auto_maximum(track: &GridTrackSize) -> bool {
    track.kind == GridTrackKind::MinMax && track.min_kind == GridTrackKind::Fixed
        && track.max_kind == GridTrackKind::Auto
}

/// css-grid-1 §8.5 under `grid-auto-flow: column` for the intrinsic fast
/// path, with numeric lines only: fully placed items first, then items
/// locked to columns (each column's own cursor), then the rest, a row-locked
/// item setting the cursor's row (the next column when that is before the
/// cursor) and an auto item taking the first free run of its span. Returns
/// each item's column range; `None`: named lines or lines before the
/// explicit grid (WPT `grid-lanes/intrinsic-sizing/*` references).
/// The explicit row count a grid's intrinsic width sees: its template's, or
/// for a row subgrid the rows it spans (css-grid-2 §9), from its own
/// placement (`subgridded_row_count`).
fn intrinsic_explicit_rows(node: &WebCore) -> usize {
    if node.style.layout.subgrid_rows && let Some(rows) = subgridded_row_count(node) { return rows; }
    node.style.rare().grid_template_rows.len()
}

/// How many of its parent's rows a row subgrid spans, read from its own
/// numeric `grid-row` placement; `None` for named or negative lines, which
/// need the parent's grid. A transposed vertical subgrid sizes its width
/// this way: its column flow wraps at these rows and opens a column per
/// wrap (WPT `subgrid/subgrid-baseline-002`: a second item wraps into a
/// 20px column, so the subgrid is 276px wide, not 256px).
fn subgridded_row_count(node: &WebCore) -> Option<usize> {
    let layout = &node.style.layout;
    if !layout.grid_row_start_name.is_empty() || !layout.grid_row_end_name.is_empty()
        || node.style.rare().grid_placement.is_some() || !layout.grid_area.is_empty()
    {
        return None;
    }
    let (start_span, start) = decode_grid_line(layout.grid_row_start);
    let (end_span, end) = decode_grid_line(layout.grid_row_end);
    if start < 0 || end < 0 { return None; }
    let count = match (start_span, start, end_span, end) {
        (true, n, _, _) if n > 0 => n,
        (false, s, true, n) if s > 0 && n > 0 => n,
        (false, 0, true, n) if n > 0 => n,
        (false, s, false, e) if s > 0 && e > s => e - s,
        (false, s, false, 0) if s > 0 => 1,
        (false, 0, false, 0) => 1,
        _ => return None,
    };
    Some(count as usize)
}

fn column_flow_intrinsic_columns(node: &WebCore, items: &[Vec<usize>]) -> Option<Vec<(usize, usize)>> {
    let explicit_rows = intrinsic_explicit_rows(node);
    let explicit_columns = node.style.rare().grid_template_columns.len();
    let names = std::collections::HashMap::new();
    // Definite lines of one axis, or the span of an automatic one.
    let axis = |start: i32, end: i32, explicit: usize| -> Option<Result<(usize, usize), usize>> {
        let (start_span, start_line) = decode_grid_line(start);
        let (end_span, end_line) = decode_grid_line(end);
        let start_auto = start_span || start_line == 0;
        let end_auto = end_span || end_line == 0;
        if start_auto && end_auto {
            let span = if start_span { start_line } else if end_span { end_line } else { 1 };
            return (1..=MAX_GRID_SPAN as i32).contains(&span).then_some(Err(span as usize));
        }
        let (from, to) = resolve_axis_lines(start, end, "", "", explicit, &names);
        (from >= 0 && to > from && to as usize <= MAX_GRID_SPAN).then_some(Ok((from as usize, to as usize)))
    };
    let mut placed = Vec::with_capacity(items.len());
    for path in items {
        let layout = &grid_child_ref(node, path).style.layout;
        placed.push((axis(layout.grid_column_start, layout.grid_column_end, explicit_columns)?,
            axis(layout.grid_row_start, layout.grid_row_end, explicit_rows)?));
    }
    let n_rows = placed.iter().map(|(_, rows)| match rows { Ok((_, end)) => *end, Err(span) => *span }).max()
        .unwrap_or(0).max(explicit_rows).max(1);
    let mut occupancy: Vec<Vec<bool>> = Vec::new();
    let mut columns = vec![(0, 1); items.len()];
    let fits = |occupancy: &mut Vec<Vec<bool>>, column: usize, width: usize, rows: (usize, usize)| {
        while occupancy.len() < column + width { occupancy.push(vec![false; n_rows]); }
        (column..column + width).all(|c| !occupancy[c][rows.0..rows.1].iter().any(|cell| *cell))
    };
    let occupy = |occupancy: &mut Vec<Vec<bool>>, (cs, ce): (usize, usize), (rs, re): (usize, usize)| {
        for column in &mut occupancy[cs..ce] { for cell in &mut column[rs..re] { *cell = true; } }
    };
    // Step 1: fully placed items.
    for (index, (cols, rows)) in placed.iter().enumerate() {
        if let (Ok(cols), Ok(rows)) = (cols, rows) {
            fits(&mut occupancy, cols.0, cols.1 - cols.0, *rows);
            occupy(&mut occupancy, *cols, *rows);
            columns[index] = *cols;
        }
    }
    // Step 2: items locked to columns, each column range with its cursor.
    let mut cursors: std::collections::HashMap<(usize, usize), usize> = std::collections::HashMap::new();
    for (index, (cols, rows)) in placed.iter().enumerate() {
        let (Ok(cols), Err(span)) = (cols, rows) else { continue };
        if *span > n_rows { return None; }
        let cursor = cursors.entry(*cols).or_insert(0);
        loop {
            if *cursor + span > n_rows { return None; }
            if fits(&mut occupancy, cols.0, cols.1 - cols.0, (*cursor, *cursor + span)) { break; }
            *cursor += 1;
        }
        occupy(&mut occupancy, *cols, (*cursor, *cursor + span));
        columns[index] = *cols;
    }
    // Step 4: the rest, in order.
    let (mut column, mut row) = (0usize, 0usize);
    for (index, (cols, rows)) in placed.iter().enumerate() {
        let Err(width) = cols else { continue };
        let width = *width;
        let rows = match rows {
            Ok((rs, re)) => {
                if *rs < row { column += 1; }
                loop {
                    if column >= MAX_GRID_SPAN { return None; }
                    if fits(&mut occupancy, column, width, (*rs, *re)) { break; }
                    column += 1;
                }
                (*rs, *re)
            }
            Err(span) => {
                if *span > n_rows { return None; }
                loop {
                    if row + span > n_rows { row = 0; column += 1; }
                    if column >= MAX_GRID_SPAN { return None; }
                    if fits(&mut occupancy, column, width, (row, row + span)) { break; }
                    row += 1;
                }
                (row, row + span)
            }
        };
        occupy(&mut occupancy, (column, column + width), rows);
        row = rows.0;
        columns[index] = (column, column + width);
    }
    Some(columns)
}

/// `intrinsic_column_sizes_physical` of a rewritten copy of `node`: auto
/// repetitions expanded, percentage or relative-length columns resolved.
/// `None`: no rewrite applies. Never inlined, so the copies stay out of the
/// recursive frame (`crate::stack_frames`).
#[inline(never)]
fn intrinsic_column_sizes_rewritten(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> Option<Option<IntrinsicSizes>> {
    let rare = node.style.rare();
    if !rare.auto_repeat_columns.is_empty() || !rare.auto_repeat_rows.is_empty() {
        // css-grid-1 §7.2.3.2: without a containing block, repetitions
        // count against the box's own definite sizes and limits.
        let mut expanded = node.clone();
        let spaces = intrinsic_repeat_spaces(engine, node, font_px, root_font_px);
        expand_auto_repeats(engine, std::sync::Arc::make_mut(&mut expanded.style), spaces, font_px, root_font_px);
        return Some(intrinsic_column_sizes_physical(engine, &expanded, font_px, root_font_px));
    }
    if rare.grid_template_columns.iter().any(track_contains_percentage) {
        // css-grid-1 §7.2.1: while the container's size depends on its
        // tracks, a percentage counts as `auto` (WPT `layout-algorithm/
        // grid-percent-cols-filled-shrinkwrap-001`; Chrome 154).
        let mut auto_percentages = node.clone();
        let columns = &mut std::sync::Arc::make_mut(&mut auto_percentages.style).rare_mut().grid_template_columns;
        for track in columns.iter_mut().filter(|track| track_contains_percentage(track)) {
            let has_percentage = |kind: GridTrackKind, calc: &Option<CssLength>|
                kind == GridTrackKind::Percent || kind == GridTrackKind::Calc && calc.as_ref().is_some_and(CssLength::has_percentage);
            if track.kind == GridTrackKind::MinMax {
                if has_percentage(track.min_kind, &track.min_calc_length) {
                    (track.min_kind, track.min_value, track.min_calc_length) = (GridTrackKind::Auto, 0.0, None);
                }
                if has_percentage(track.max_kind, &track.max_calc_length) {
                    (track.max_kind, track.max_value, track.max_calc_length) = (GridTrackKind::Auto, 0.0, None);
                }
            } else if has_percentage(track.kind, &track.calc_length) {
                *track = GridTrackSize::default();
            }
        }
        if !auto_percentages.style.rare().grid_template_columns.iter().any(track_contains_percentage) {
            return Some(intrinsic_column_sizes_physical(engine, &auto_percentages, font_px, root_font_px));
        }
        return Some(None);
    }
    // Relative lengths (`1em`, `calc(10px + 1rem)`) are stored as `calc`
    // breadths. Without percentages they are definite here too, so they
    // size like fixed tracks (WPT `subgrid/grid-gap-004-ref`: a nested
    // `100px 1em` grid is 100px + 1em + gap wide, not its widest item).
    let is_absolute_calc = |kind: GridTrackKind, calc: &Option<CssLength>|
        kind == GridTrackKind::Calc && calc.as_ref().is_some_and(|len| !len.has_percentage());
    if rare.grid_template_columns.iter().any(|track| is_absolute_calc(track.kind, &track.calc_length)
        || is_absolute_calc(track.min_kind, &track.min_calc_length)
        || is_absolute_calc(track.max_kind, &track.max_calc_length))
    {
        let lengths = GridTrackLengthContext::from_engine(engine);
        let resolve = |len: &Option<CssLength>| len.as_ref()
            .map_or(0.0, |len| lengths.resolve(len, font_px, 0.0, root_font_px));
        let mut fixed = node.clone();
        for track in std::sync::Arc::make_mut(&mut fixed.style).rare_mut().grid_template_columns.iter_mut() {
            if is_absolute_calc(track.kind, &track.calc_length) {
                *track = grid_track_component(GridTrackKind::Fixed, resolve(&track.calc_length), None);
                continue;
            }
            if is_absolute_calc(track.min_kind, &track.min_calc_length) {
                (track.min_kind, track.min_value, track.min_calc_length) =
                    (GridTrackKind::Fixed, resolve(&track.min_calc_length), None);
            }
            if is_absolute_calc(track.max_kind, &track.max_calc_length) {
                (track.max_kind, track.max_value, track.max_calc_length) =
                    (GridTrackKind::Fixed, resolve(&track.max_calc_length), None);
            }
        }
        return Some(intrinsic_column_sizes_physical(engine, &fixed, font_px, root_font_px));
    }
    None
}

fn intrinsic_column_sizes_physical(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> Option<IntrinsicSizes> {
    if let Some(sizes) = intrinsic_column_sizes_rewritten(engine, node, font_px, root_font_px) {
        return sizes;
    }
    // Placement and track selection in a frame of their own: only the
    // item measurements below recurse (row 55: the nested-grid intrinsic
    // chain carried this phase's locals at every level).
    struct ColumnHead<'a> {
        items: Vec<Vec<usize>>,
        column_flow: bool,
        numeric_columns: Option<Vec<(usize, usize)>>,
        rows: usize,
        tracks: std::borrow::Cow<'a, [GridTrackSize]>,
    }
    let ColumnHead { items, column_flow, numeric_columns, rows, tracks } = match own_frame(|| {
        if !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
            || !matches!(node.style.layout.grid_auto_flow, GridAutoFlow::Row | GridAutoFlow::Column)
            || node.style.layout.subgrid_columns
            || (node.style.layout.grid_auto_flow == GridAutoFlow::Column && node.style.layout.subgrid_rows
                && subgridded_row_count(node).is_none())
        {
            return Err(None);
        }
        let has_areas = !node.style.rare().grid_template_areas.is_empty();
        let column_flow = node.style.layout.grid_auto_flow == GridAutoFlow::Column;
        let explicit_tracks = &node.style.rare().grid_template_columns;
        let intrinsic_kind = |kind| matches!(kind,
            GridTrackKind::Fixed | GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent);
        let supported_track = |track: &GridTrackSize| match track.kind {
            GridTrackKind::Fractional => track.value >= 0.0,
            GridTrackKind::MinMax => intrinsic_kind(track.min_kind)
                && (intrinsic_kind(track.max_kind)
                    || (track.max_kind == GridTrackKind::Fractional && track.max_value >= 0.0)),
            kind => intrinsic_kind(kind),
        };
        if !explicit_tracks.iter().all(supported_track) {
            return Err(None);
        }
        let items = collect_ordered_grid_items(node);
        // Areas only name lines: with every item auto-placed they size the grid
        // like plain tracks (WPT `placement/grid-template-areas-must-keep-named-
        // columns-order-001`: an inline grid of four 50px columns and `"A . . ."`
        // is 200px wide, not its items' 0px content).
        let area_width = node.style.rare().grid_template_areas.iter().map(Vec::len).max().unwrap_or(0);
        if has_areas && (column_flow || explicit_tracks.len() < area_width) { return Err(None); }
        let has_areas = has_areas && items.iter().any(|path| {
            let style = &grid_child_ref(node, path).style;
            style.layout.grid_column_start != 0 || style.layout.grid_column_end != 0
                || style.layout.grid_row_start != 0 || style.layout.grid_row_end != 0
                || !style.layout.grid_column_start_name.is_empty() || !style.layout.grid_column_end_name.is_empty()
                || !style.layout.grid_row_start_name.is_empty() || !style.layout.grid_row_end_name.is_empty()
                || !style.layout.grid_area.is_empty() || style.rare().grid_placement.is_some()
        });
        let has_placement = items.iter().any(|path| {
            let style = &grid_child_ref(node, path).style;
            style.layout.grid_column_start != 0 || style.layout.grid_column_end != 0
                || style.layout.grid_row_start != 0 || style.layout.grid_row_end != 0
        });
        // Named areas: every item must sit in a definite explicit cell, which
        // then sizes the tracks like a numeric placement (space.com's header
        // actions: `grid-template-areas:"kiosq feed search"` with `auto` columns).
        // Row-flow numeric placements share this pass, which also places
        // column-locked items with an auto row (WPT `layout-algorithm/grid-
        // percent-cols-filled-shrinkwrap-001`).
        let area_columns = if has_areas || has_placement && !column_flow {
            let area_map = build_area_map(&node.style.rare().grid_template_areas);
            let (column_names, row_names) = placement_line_names(&node.style, &area_map);
            let area_width = node.style.rare().grid_template_areas.iter().map(Vec::len).max().unwrap_or(0);
            if column_flow || explicit_tracks.len() < area_width || explicit_tracks.len() > MAX_GRID_SPAN {
                return Err(None);
            }
            // Definite rows can transfer percentage heights into intrinsic
            // widths. This pass has no stretched-height basis to supply.
            if items.iter().any(|path| percentage_heights_shape_width(engine, node, grid_child_ref(node, path))) {
                return Err(None);
            }
            // css-grid-1 §8.5 step 1 (with §7.5): definite column positions past
            // the explicit grid add implicit columns before auto-placement, so
            // the cursor wraps at the implicit column count (WPT `grid-model/
            // grid-gutters-as-percentage-001`: four items at columns 1 and 2 of a
            // grid without `grid-template-columns`), and so do auto items'
            // spans.
            let explicit_n = explicit_tracks.len();
            let mut n = explicit_n;
            if !has_areas {
                for path in &items {
                    let column = style_axis(&grid_child_ref(node, path).style, true, explicit_n, &column_names);
                    if column.definite && column.start >= 0 && column.end > column.start {
                        n = n.max(column.end as usize);
                    } else if !column.definite {
                        // An auto item's span widens the implicit grid too.
                        n = n.max(column.span());
                    }
                }
                if n > MAX_GRID_SPAN || (explicit_n..n).any(|index|
                    !supported_track(node.style.grid_auto_column_track((index - explicit_n) as isize)))
                {
                    return Err(None);
                }
            }
            let mut columns = vec![(0usize, 0usize); items.len()];
            let mut occupancy = Vec::new();
            // Items with an auto row, placed in step 4 of css-grid-1 §8.5 (sparse
            // row flow): column-locked ones at their column, others at the cursor.
            let mut cursor_items = Vec::new();
            let mut row_locked = Vec::new();
            for (index, path) in items.iter().enumerate() {
                let child = grid_child_ref(node, path);
                if child.style.box_.min_width.has_percentage() { return Err(None); }
                let column = style_axis(&child.style, true, explicit_n, &column_names);
                let row = style_axis(&child.style, false, node.style.rare().grid_template_rows.len(), &row_names);
                if column.definite && (column.start < 0 || column.end <= column.start || column.end as usize > n)
                    || !column.definite && column.span() > n
                {
                    return Err(None);
                }
                let locked = column.definite.then_some((column.start as usize, column.end as usize));
                let width = column.span();
                if !row.definite {
                    if row.span() > MAX_GRID_SPAN { return Err(None); }
                    cursor_items.push((index, locked, width, row.span()));
                    continue;
                }
                // A row-locked item spanning several auto columns needs the full pass.
                if locked.is_none() && width != 1 { return Err(None); }
                if row.start < 0 || row.end as usize > MAX_GRID_SPAN { return Err(None); }
                // Row-locked items with an auto column are placed in step 2,
                // after every fully definite item (css-grid-1 §8.5).
                let Some((cs, ce)) = locked else {
                    row_locked.push((index, row.start as usize, row.end as usize));
                    continue;
                };
                for r in row.start as usize..row.end as usize {
                    ensure_row(&mut occupancy, r, n);
                    for c in cs..ce { occupancy[r][c] = true; }
                }
                columns[index] = (cs, ce);
            }
            // Step 2: each row-locked item takes the earliest free column past
            // the earlier items of its row; one past the explicit columns would
            // add an implicit column, which needs the full pass.
            let mut row_cursors: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
            for (index, rs, re) in row_locked {
                let mut column = row_cursors.get(&rs).copied().unwrap_or(0);
                loop {
                    if column >= n { return Err(None); }
                    let free = (rs..re).all(|r| {
                        ensure_row(&mut occupancy, r, n);
                        !occupancy[r][column]
                    });
                    if free { break; }
                    column += 1;
                }
                for r in rs..re { occupancy[r][column] = true; }
                columns[index] = (column, column + 1);
                row_cursors.insert(rs, column + 1);
            }
            let (mut row, mut column) = (0usize, 0usize);
            // css-grid-1 §8.5 step 4: an auto item spanning `width` columns
            // takes the first position where its whole area is free.
            for (index, locked, width, span) in cursor_items {
                let free = |occupancy: &mut Vec<Vec<bool>>, row: usize, cs: usize, ce: usize| (row..row + span).all(|r| {
                    ensure_row(occupancy, r, n);
                    !occupancy[r][cs..ce].iter().any(|cell| *cell)
                });
                let (cs, ce) = match locked {
                    Some((cs, ce)) => {
                        if cs < column { row += 1; }
                        loop {
                            if row >= MAX_GRID_SPAN { return Err(None); }
                            if free(&mut occupancy, row, cs, ce) { break; }
                            row += 1;
                        }
                        (cs, ce)
                    }
                    None => {
                        loop {
                            if column + width > n { row += 1; column = 0; }
                            if row >= MAX_GRID_SPAN { return Err(None); }
                            if free(&mut occupancy, row, column, column + width) { break; }
                            column += 1;
                        }
                        (column, column + width)
                    }
                };
                for r in row..row + span { for c in cs..ce { occupancy[r][c] = true; } }
                columns[index] = (cs, ce);
                column = cs;
            }
            // A column subgrid's own span is not distributed: its items are,
            // each checked below (WPT `subgrid/contribution-size-flex-tracks-001`).
            if columns.iter().zip(&items).any(|(&(start, end), path)| end - start > 1
                    && !is_column_subgrid(grid_child_ref(node, path)))
                && (!explicit_tracks.iter().all(span_fast_path_track) || (explicit_n..n).any(|index|
                    !span_fast_path_track(node.style.grid_auto_column_track((index - explicit_n) as isize))))
            {
                return Err(None);
            }
            Some(columns)
        } else { None };
        for path in &items {
            if has_areas { break; }
            let child = grid_child_ref(node, path);
            if !child.style.layout.grid_column_start_name.is_empty()
                || !child.style.layout.grid_column_end_name.is_empty()
                || !child.style.layout.grid_row_start_name.is_empty()
                || !child.style.layout.grid_row_end_name.is_empty()
                || !child.style.layout.grid_area.is_empty()
                || child.style.box_.min_width.has_percentage()
            {
                return Err(None);
            }
        }
        let numeric_columns = if area_columns.is_some() {
            area_columns
        } else if has_placement && column_flow
            && !items.iter().any(|path| percentage_heights_shape_width(engine, node, grid_child_ref(node, path)))
            && let Some(columns) = column_flow_intrinsic_columns(node, &items)
            && (columns.iter().all(|&(start, end)| end - start <= 1) || explicit_tracks.iter().all(span_fast_path_track))
        {
            // Anything this pass declines keeps the bounded pass below.
            Some(columns)
        } else if has_placement {
            if explicit_tracks.len() > MAX_GRID_SPAN { return Err(None); }
            // Definite rows can transfer percentage heights into intrinsic
            // widths. This pass has no stretched-height basis to supply.
            if items.iter().any(|path| percentage_heights_shape_width(engine, node, grid_child_ref(node, path))) {
                return Err(None);
            }
            let names = std::collections::HashMap::new();
            let mut columns = Vec::with_capacity(items.len());
            let mut occupied = Vec::new();
            let mut automatic = Vec::new();
            for path in &items {
                let child = grid_child_ref(node, path);
                let (start_span, start) = decode_grid_line(child.style.layout.grid_column_start);
                if start_span || start == 0 {
                    // Only ordinary 1x1 automatic items share this bounded pass.
                    // Full placement locks currently recognize definite starts,
                    // not end-only or start-span/end-line forms.
                    if column_flow || explicit_tracks.is_empty()
                        || child.style.layout.grid_column_start != 0 || child.style.layout.grid_column_end != 0
                        || child.style.layout.grid_row_start != 0 || child.style.layout.grid_row_end != 0
                    { return Err(None); }
                    automatic.push(columns.len());
                    columns.push((0, 0));
                    continue;
                }
                let (start, end) = resolve_axis_lines(
                    child.style.layout.grid_column_start, child.style.layout.grid_column_end,
                    "", "", explicit_tracks.len(), &names,
                );
                if start < 0 || end <= start || end as usize > explicit_tracks.len() {
                    return Err(None);
                }
                columns.push((start as usize, end as usize));
                let (row_start_span, row_start) = decode_grid_line(child.style.layout.grid_row_start);
                if (row_start_span || row_start == 0) && child.style.layout.grid_row_end != 0 {
                    return Err(None);
                }
                if !row_start_span && row_start != 0 {
                    let (rs, re) = resolve_axis_lines(
                        child.style.layout.grid_row_start, child.style.layout.grid_row_end, "", "",
                        node.style.rare().grid_template_rows.len(), &names,
                    );
                    if rs < 0 || re <= rs || re as usize > MAX_GRID_SPAN { return Err(None); }
                    occupied.push((start as usize, end as usize, rs as usize, re as usize));
                }
            }
            if !automatic.is_empty() {
                // Fully definite items reserve their cells before sparse row-flow
                // auto placement. Partially definite items need the full pass.
                if occupied.len() + automatic.len() != items.len() { return Err(None); }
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
                        if row >= MAX_GRID_SPAN { return Err(None); }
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
                && !explicit_tracks.iter().all(span_fast_path_track)
            {
                return Err(None);
            }
            Some(columns)
        } else { None };
        // With no definite placements or spans, column flow fills the explicit
        // row count before creating the next implicit column (Grid §8.5); a row
        // subgrid's rows are the ones it spans.
        let rows = intrinsic_explicit_rows(node).max(1);
        // Row flow without explicit columns puts every auto-placed item in one
        // implicit column (Grid §8.5); placed items took the full pass above.
        let implicit_columns = if column_flow && numeric_columns.is_none() {
            items.len().div_ceil(rows)
        } else if explicit_tracks.is_empty() && numeric_columns.is_none() {
            usize::from(!items.is_empty())
        } else {
            // Placements past the explicit grid occupy implicit columns.
            numeric_columns.as_ref().map_or(0, |columns| columns.iter().map(|&(_, end)| end).max().unwrap_or(0))
        };
        if implicit_columns > explicit_tracks.len()
            && (0..implicit_columns - explicit_tracks.len()).any(|index|
                !supported_track(node.style.grid_auto_column_track(index as isize)))
        {
            return Err(None);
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
            return Err(Some(IntrinsicSizes { min_content: 0.0, max_content: 0.0 }));
        }
        Ok(ColumnHead { items, column_flow, numeric_columns, rows, tracks })
    }) {
        Ok(head) => head,
        Err(sizes) => return sizes,
    };
    let mut minimum = vec![0.0_f32; tracks.len()];
    let mut min_content = minimum.clone();
    let mut max_content = minimum.clone();
    let mut minimum_spans = Vec::new();
    let mut min_content_spans = Vec::new();
    let column_gap = engine.res_len(&node.style.layout.column_gap, font_px, 0.0, root_font_px);
    let mut max_content_spans = Vec::new();
    let subgrid_names = items.iter().any(|path| is_column_subgrid(grid_child_ref(node, path)))
        .then(|| placement_line_names(&node.style, &build_area_map(&node.style.rare().grid_template_areas)));
    for (index, path) in items.iter().enumerate() {
        let child = grid_child_ref(node, path);
        let (column, end) = if let Some(columns) = &numeric_columns {
            columns[index]
        } else {
            let column = if column_flow { index / rows } else { index % tracks.len() };
            (column, column + 1)
        };
        if let Some((column_names, row_names)) = subgrid_names.as_ref().filter(|_| is_column_subgrid(child)) {
            // Column subgrids are rare: their locals stay out of the frame.
            if own_frame(|| {
                // css-grid-2 §9: the subgrid's items size these columns, with
                // the extra margins of its edges and gutters.
                let parent_gap = engine.res_len(&node.style.layout.column_gap, font_px, 0.0, root_font_px);
                let mut sub_items = Vec::new();
                column_subgrid_items(engine, child, &[], (column, end), (0, rows), [column_names, row_names], [0; 2],
                    parent_gap, font_px, root_font_px, 0.0, None, node.style.text.direction == Direction::RTL,
                    &mut sub_items);
                for item in sub_items {
                    let (start, stop) = (item.start.min(tracks.len()), item.end.min(tracks.len()));
                    if stop <= start || !column_span_needs_intrinsic_measurement(&tracks,
                        &node.style.layout.grid_auto_columns, start, stop) { continue; }
                    if stop - start > 1 && !tracks.iter().all(span_fast_path_track) { return None; }
                    if !item.leaf {
                        let edge = item.extra.max(0.0);
                        minimum[start] = minimum[start].max(edge);
                        min_content[start] = min_content[start].max(edge);
                        max_content[start] = max_content[start].max(edge);
                        continue;
                    }
                    let leaf = grid_child_ref(child, &item.path);
                    let minimum_for_baseline = orthogonal_x_baseline_item(leaf, child.style.layout.justify_items);
                    let mut sizes = measure_column_content(engine, leaf, item.font_px, root_font_px, None, item.stretched,
                        column_content_demand(&tracks, &node.style.layout.grid_auto_columns, start, stop, minimum_for_baseline));
                    if minimum_for_baseline {
                        sizes.max_content = sizes.min_content;
                    }
                    let leaf_font = leaf.style.font_size_px(item.font_px, root_font_px);
                    let rb = engine.res_box(&leaf.style, leaf_font, 0.0, root_font_px);
                    let edges = rb.h_space() + item.extra;
                    let outer = IntrinsicSizes { min_content: (sizes.min_content + edges).max(0.0),
                        max_content: (sizes.max_content + edges).max(0.0) };
                    let content_minimum = grid_item_minimum_column_contribution(engine, leaf, leaf_font, root_font_px,
                        None, &rb, outer, &tracks, &node.style.layout.grid_auto_columns, start, stop, column_gap);
                    if stop - start > 1 {
                        minimum_spans.push((start, stop, content_minimum));
                        min_content_spans.push((start, stop, outer.min_content));
                        max_content_spans.push((start, stop, outer.max_content));
                    } else {
                        minimum[start] = minimum[start].max(content_minimum);
                        min_content[start] = min_content[start].max(outer.min_content);
                        max_content[start] = max_content[start].max(outer.max_content);
                    }
                }
                Some(())
            }).is_none() { return None; }
            continue;
        }
        if !column_span_needs_intrinsic_measurement(&tracks, &node.style.layout.grid_auto_columns, column, end) {
            continue;
        }
        // An orthogonal item stretched over a definite row lays its lines
        // out in that height, as the full track solver measures it (WPT
        // `grid-items/grid-size-with-orthogonal-child-002`: two 100px-tall
        // vertical spans in a 100px row wrap into a 100px-wide column).
        // So does an item with a percentage height, resolved against it.
        let stretched_height = own_frame(|| {
            let stretches = child.style.text.writing_mode != node.style.text.writing_mode
                && child.style.box_.height.is_auto()
                && !child.style.spacing.margin_top.is_auto() && !child.style.spacing.margin_bottom.is_auto()
                && grid_item_normal_alignment(engine, child, AlignItems::FlexStart,
                    effective_align_self_grid(child, node.style.layout.align_items), (false, {
                        use crate::css::box_alignment::{AlignmentProperty, is_normal};
                        is_normal(&node.style, AlignmentProperty::AlignItems)
                    })).1 == AlignItems::Stretch;
            let stretched_height = (numeric_columns.is_none() && (stretches || child.style.box_.height.has_percentage()))
                .then(|| {
                    let row = if column_flow { index % rows } else { index / tracks.len() };
                    definite_row_track_size(node.style.rare().grid_template_rows.get(row)
                        .unwrap_or(&node.style.layout.grid_auto_rows), None, font_px, root_font_px,
                        GridTrackLengthContext::from_engine(engine))
                }).flatten()
                .and_then(|height| item_measuring_content_height(engine, child, font_px, root_font_px, 0.0, height, stretches));
            stretched_height
        });
        let minimum_for_baseline = orthogonal_x_baseline_item(child, node.style.layout.justify_items);
        let mut sizes = measure_column_content(engine, child, font_px, root_font_px, None, stretched_height,
            column_content_demand(&tracks, &node.style.layout.grid_auto_columns, column, end, minimum_for_baseline));
        if minimum_for_baseline {
            sizes.max_content = sizes.min_content;
        }
        // The item's contribution in a frame of its own (row 55).
        own_frame(|| {
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let mut rb = engine.res_box(&child.style, child_font, 0.0, root_font_px);
            // css-box-4 §3: in a vertical grid (laid out transposed) percentage
            // margins and padding refer to the area's inline size, the physical
            // height of its row, when that row is definite (WPT
            // `grid-items/grid-items-percentage-{margins,paddings}-vertical-rl-*`:
            // the grid's auto width must include them).
            if child.style.box_parent_writing_mode != WritingMode::HorizontalTB && column_flow
                && numeric_columns.is_none()
                && let Some(height) = definite_row_track_size(node.style.rare().grid_template_rows.get(index % rows)
                    .unwrap_or(&node.style.layout.grid_auto_rows), None, font_px, root_font_px,
                    GridTrackLengthContext::from_engine(engine))
            {
                engine.resolve_percentage_edges_against(child, &mut rb, child_font, root_font_px, height);
            }
            let edges = rb.h_space();
            let content_minimum = grid_item_minimum_column_contribution(engine, child,
                child_font, root_font_px, None, &rb,
                IntrinsicSizes { min_content: sizes.min_content + edges, max_content: sizes.max_content + edges },
                &tracks, &node.style.layout.grid_auto_columns, column, end, column_gap);
            if end - column > 1 {
                minimum_spans.push((column, end, content_minimum));
                min_content_spans.push((column, end, sizes.min_content + edges));
                max_content_spans.push((column, end, sizes.max_content + edges));
                return;
            }
            minimum[column] = minimum[column].max(content_minimum);
            min_content[column] = min_content[column].max(sizes.min_content + edges);
            max_content[column] = max_content[column].max(sizes.max_content + edges);
        });
    }
    // Span growth and the sums, after the recursion, in their own frame.
    own_frame(|| {
        if !minimum_spans.is_empty() {
            // css-grid-1 §12.5: spans grow the base sizes of tracks with an
            // intrinsic minimum (`auto` and `minmax(auto, <length>)`), and the
            // content maxima of `auto` tracks; a fixed maximum stays fixed (WPT
            // `layout-algorithm/grid-intrinsic-track-sizes-min-size-001`).
            let auto_minimum: Vec<_> = tracks.iter().map(|track| track.kind == GridTrackKind::Auto
                || track.kind == GridTrackKind::MinMax && track.min_kind == GridTrackKind::Auto).collect();
            // `minmax(<length>, auto)` keeps its fixed base, while spans grow its
            // `auto` growth limit from that base (css-grid-1 §12.5.1; WPT
            // `grid-definition/grid-auto-repeat-intrinsic-001`: a 100px span over
            // `10px minmax(60px, auto)` is 70px at min-content, 100px at max-content).
            let eligible: Vec<_> = tracks.iter().map(|track| track.kind == GridTrackKind::Auto
                || fixed_minimum_auto_maximum(track)).collect();
            for (column, track) in tracks.iter().enumerate() {
                if track.kind == GridTrackKind::Fixed {
                    minimum[column] = track.value.max(0.0);
                    min_content[column] = minimum[column];
                    max_content[column] = minimum[column];
                } else if fixed_minimum_auto_maximum(track) {
                    let base = track.min_value.max(0.0);
                    min_content[column] = min_content[column].max(base);
                    max_content[column] = max_content[column].max(base);
                }
            }
            let track_context = Some((tracks.as_ref(), &node.style.layout.grid_auto_columns));
            let mut scratch = TrackGrowthScratch::default();
            for (sizes, spans, eligible) in [(&mut minimum, &mut minimum_spans, &auto_minimum),
                (&mut min_content, &mut min_content_spans, &eligible), (&mut max_content, &mut max_content_spans, &eligible)]
            {
                grow_spanning_contributions_with_scratch(sizes, spans, column_gap,
                    track_context, Some(eligible), None, SpanGrowthPurpose::GrowthLimits, &mut scratch);
            }
        }
        let mut bases = minimum.clone();
        let mut maxima = minimum.clone();
        let mut factors = vec![0.0; tracks.len()];
        let mut flex_contributions = vec![0.0_f32; tracks.len()];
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
                // Others grow from their base to their share of the fraction.
                if max_value > 0.0 { flex_contributions[column] = max_content[column].max(bases[column]); }
                bases[column]
            } else {
                let limit = if max_kind == GridTrackKind::Auto { max_content[column] }
                    else { component(max_kind, max_value, column) };
                limit.max(bases[column])
            };
        }
        // css-grid-2 §12.7.1: a flex factor sum below one counts as one, so an
        // item in a `.5fr` track sets the fraction to its whole contribution and
        // the track takes half of it (WPT `layout-algorithm/flex-sizing-rows-
        // indefinite-height`: a 200px item in `minmax(0, .5fr)` gives 100px).
        let fraction = flex_contributions.iter().zip(&factors).filter_map(|(contribution, factor)|
            (*factor > 0.0).then(|| contribution / factor.max(1.0))
        ).fold(0.0_f32, f32::max);
        expand_fr_tracks(&mut maxima, &factors, fraction);
        let gap = column_gap * tracks.len().saturating_sub(1) as f32;
        Some(IntrinsicSizes {
            min_content: bases.iter().sum::<f32>() + gap,
            max_content: maxima.iter().sum::<f32>() + gap,
        })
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
    /// The parent collapsed empty `auto-fit` tracks, whose line names moved
    /// onto kept lines; such subgrids keep the simplified path.
    pub parent_collapsed: bool,
    /// The parent's columns run right to left (its `direction: rtl`).
    pub parent_rtl: bool,
    /// css-grid-2 §9 in the row (x) axis: while the parent measures a
    /// column subgrid, the subgrid reports its `justify-self: [last]
    /// baseline` items here as (parent column start, end, baseline), its
    /// edges and half its gap difference included, as row subgrids do
    /// through `SUBGRID_BASELINE_MEMBERS`; the parent drains it after each
    /// subgrid (`record_subgrid_x_member`).
    x_baselines: std::cell::RefCell<Vec<(usize, usize, GridBaseline)>>,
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
    // Before the fixed-track fast path, which places items too.
    refine_metric_placements(engine, node);
    // A scroll container subgrid whose physical x axis is its own (not
    // subgridded) keeps its items clear of its vertical scrollbar gutters,
    // as a standalone grid does (`layout_grid_in_gutters`; WPT
    // `subgrid/scrollbar-gutter-001`/`-002`: a vertical-rl subgrid's item
    // starts at the right, beside the bar). A subgridded x axis keeps the
    // parent's columns.
    let [left, right, _] = scrollbar_gutters(engine, node, false);
    // A transposed (vertical) subgrid's style reads `direction: rtl` for
    // vertical-rl, which would put the bar on the left; a vertical block
    // scroller keeps it on the right, and a `stable` gutter there is on the
    // inline axis (`needs_auto_scrollbar_measurement`).
    let (left, right) = if !node.style.box_.transposed_grid { (left, right) }
        else if (left > 0.0 || right > 0.0) && node.used_overflow().1 == Overflow::Scroll {
            (0.0, node.style.scrollbar_width_px())
        } else { (0.0, 0.0) };
    if node.style.layout.subgrid_columns || (left == 0.0 && right == 0.0) {
        return layout_grid_subgrid_inner(engine, node, rbox, ctx, x, y, font_px, root_font_px, None);
    }
    let mut inner = *rbox;
    inner.padding_left += left;
    inner.padding_right += right;
    inner.content_width = inner.content_width.map(|w| (w - left - right).max(0.0));
    let height = layout_grid_subgrid_inner(engine, node, &inner, ctx, x, y, font_px, root_font_px, None);
    let content = &mut node.layout.content_rect;
    content.x -= left;
    content.w += left + right;
    node.layout.resolved_pad_left -= left;
    node.layout.resolved_pad_right -= right;
    node.layout.resolved_content_width += left + right;
    height
}

// Only ordinary block/inline flow can discard an unchanged temporary grid size.
// Positioning, dependent sizing and nested formatters keep canonical settlement.
fn subgrid_child_translation_supported(node: &WebCore, root: bool) -> bool {
    let style = &node.style;
    if (root && node.used_display() != Display::Block)
        || (!root && !node.is_text_node() && node.used_display() != Display::Inline)
        || (!root && (node.layout.baseline != 0.0 || !node.layout.line_cache.is_empty()))
        || style.box_.position != Position::Static || style.box_.float != Float::None
        || style.text.writing_mode != WritingMode::HorizontalTB
        || style.layout.subgrid_columns || style.layout.subgrid_rows || style.box_.aspect_ratio.is_some()
        || crate::layout::block::establishes_column_context(style)
        || style.container_type != ContainerType::Normal
        || node.has_width_containment() || node.has_height_containment() || node.skips_contents()
        || style.box_.content_visibility != ContentVisibility::Visible
        || node.shadow_root.is_some() || node.is_image_element()
        || matches!(node.tag.as_str(), "html" | "body" | "input" | "button" | "select"
            | "textarea" | "meter" | "progress" | "svg" | "math" | "canvas"
            | "video" | "audio" | "iframe" | "frame" | "frameset" | "object" | "embed")
        || !matches!(style.box_.overflow_x, Overflow::Visible | Overflow::Clip)
        || !matches!(style.box_.overflow_y, Overflow::Visible | Overflow::Clip)
        || super::establishes_positioned_containing_block(node)
        || super::establishes_fixed_positioned_containing_block(node)
        || [&style.box_.width, &style.box_.height, &style.box_.min_width, &style.box_.max_width,
            &style.box_.min_height, &style.box_.max_height, &style.spacing.margin_left, &style.spacing.margin_right,
            &style.spacing.margin_top, &style.spacing.margin_bottom, &style.spacing.padding_left, &style.spacing.padding_right,
            &style.spacing.padding_top, &style.spacing.padding_bottom].iter().any(|length| length.has_percentage())
    { return false; }
    if root && (!(style.box_.min_width.is_auto() || style.box_.min_width == CssLength::Zero
            || style.box_.min_width == CssLength::Px(0.0))
        || !(style.box_.max_width.is_auto() || style.box_.max_width.is_none())
        || !(style.box_.min_height.is_auto() || style.box_.min_height == CssLength::Zero
            || style.box_.min_height == CssLength::Px(0.0))
        || !(style.box_.max_height.is_auto() || style.box_.max_height.is_none())
        || style.box_.width.intrinsic().is_some() || style.box_.height.intrinsic().is_some())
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

/// Placement inside a subgrid (or a standalone grid laid out by the subgrid
/// path): definite items first, then auto placement in the grid's flow.
/// Returns the placements and the hypothetical row count.
///
/// Column flow (css-grid-1 §8.5 with the axes swapped) runs the row-flow
/// algorithm on the transposed grid: the cursor runs down the rows, which
/// bound it as the columns bound row flow, and opens a new column (WPT
/// `subgrid/subgrid-baseline-002`: a transposed `vertical-rl` subgrid's
/// second item wraps into its own row, 20px left of the first).
fn place_subgrid_items(
    node: &WebCore, item_indices: &[Vec<usize>], n_cols: usize, n_sub_rows: usize,
    sub_col_names: &std::collections::HashMap<String, Vec<usize>>,
    sub_row_names: &std::collections::HashMap<String, Vec<usize>>,
) -> (Vec<(usize, usize, usize, usize)>, usize) {
    let column_flow = matches!(node.style.layout.grid_auto_flow, GridAutoFlow::Column | GridAutoFlow::ColumnDense)
        && !node.style.box_.grid_lanes;
    // In column flow every name below is its transposed counterpart:
    // "columns" are the rows, which bound the cursor.
    let (n_cols, n_sub_rows, sub_col_names, sub_row_names) = if column_flow {
        (n_sub_rows.max(1), n_cols, sub_row_names, sub_col_names)
    } else {
        (n_cols, n_sub_rows, sub_col_names, sub_row_names)
    };
    let n_items = item_indices.len();
    let mut placements: Vec<(usize, usize, usize, usize)> = vec![(0, 1, 0, 1); n_items];
    let rare = node.style.rare();
    let mut max_row = if column_flow {
        rare.grid_template_columns.len().max(rare.grid_template_areas.iter().map(Vec::len).max().unwrap_or(0))
    } else {
        rare.grid_template_rows.len().max(rare.grid_template_areas.len())
    };
    let mut max_col = n_cols;
    let mut axis_placements = Vec::with_capacity(n_items);
    for (ii, path) in item_indices.iter().enumerate() {
        let child = grid_child_ref(node, path);
        let axes = [style_axis(&child.style, !column_flow, n_cols, sub_col_names),
            style_axis(&child.style, column_flow, n_sub_rows, sub_row_names)];
        let (cs, ce, rs, re) = placement_from_axes(axes, [0; 2]);
        axis_placements.push(axes);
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
    for (ii, axes) in axis_placements.iter().enumerate() {
        if axes[0].definite && axes[1].definite {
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
    // css-grid-1 §8.5 step 2: items locked to a row keep it and take the
    // earliest free column past earlier items of that row (WPT
    // `subgrid/overflow-hidden-does-not-prohibit-subgrid`: a row subgrid's
    // `grid-row: 2` item contributes to its second row).
    let mut row_cursors: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for (ii, axes) in axis_placements.iter().enumerate() {
        if axes[0].definite || !axes[1].definite { continue; }
        let (_, _, rs, re) = placements[ii];
        let span_col = axes[0].span().min(max_col.max(1));
        let mut col = row_cursors.get(&rs).copied().unwrap_or(0);
        loop {
            if col + span_col > max_col { max_col = col + span_col; }
            let free = (rs..re).all(|r| {
                ensure_row(&mut occ, r, max_col);
                (col..col + span_col).all(|c| !occ[r].get(c).copied().unwrap_or(false))
            });
            if free { break; }
            col += 1;
        }
        placements[ii] = (col, col + span_col, rs, re);
        for r in rs..re {
            ensure_row(&mut occ, r, max_col);
            for c in col..col + span_col { if c < occ[r].len() { occ[r][c] = true; } }
        }
        row_cursors.insert(rs, col + span_col);
    }
    let column_axis_is_subgridded = if column_flow {
        node.style.layout.subgrid_rows
    } else {
        node.style.layout.subgrid_columns
    };
    // The standalone axis can gain implicit tracks from an auto-placed
    // item's span. Use the expanded track count before running the cursor.
    let auto_column_capacity = if column_axis_is_subgridded { n_cols } else { max_col };
    let mut auto_row = 0usize;
    let mut auto_col = 0usize;
    for (ii, axes) in axis_placements.iter().enumerate() {
        if axes[1].definite {
            continue;
        }

        // If column is definite but row is auto, preserve the resolved column
        // placement and only auto-place the row.
        let (pcs, pce, _, _) = placements[ii];
        let col_is_definite = axes[0].definite;

        let (use_cs, use_ce, span_col) = if col_is_definite {
            // Column already resolved — keep it
            (pcs, pce, (pce - pcs).max(1))
        } else {
            let sc = axes[0].span().min(auto_column_capacity);
            (auto_col, auto_col + sc, sc)
        };
        let span_row = axes[1].span();

        // Auto-place the row
        if col_is_definite {
            auto_col = use_cs;
        }
        'outer: loop {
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
    if column_flow {
        for placement in &mut placements {
            let (cs, ce, rs, re) = *placement;
            *placement = (rs, re, cs, ce);
        }
        let rows = placements.iter().map(|placement| placement.3).max().unwrap_or(0);
        return (placements, rows.max(rare.grid_template_rows.len()));
    }
    (placements, max_row)
}

/// Whether `child` is a grid item that subgrids its parent's columns.
fn is_column_subgrid(child: &WebCore) -> bool {
    child.style.layout.subgrid_columns && matches!(child.used_display(), Display::Grid | Display::InlineGrid)
}

/// css-grid-1 §5.4: a grid item is blockified. css-grid-2 §9.1: a grid
/// item forced to establish an independent formatting context (layout or
/// paint containment, a query container) uses `none` for a `subgrid`
/// template and is no subgrid.
fn blockify_grid_item(child: &mut WebCore) {
    let display = match child.used_display() {
        Display::Inline => Some(Display::Block),
        Display::InlineFlex => Some(Display::Flex),
        Display::InlineGrid => Some(Display::Grid),
        _ => None,
    };
    if let Some(display) = display { std::sync::Arc::make_mut(&mut child.style).box_.display = display; }
    if (child.style.layout.subgrid_columns || child.style.layout.subgrid_rows)
        && (child.has_layout_containment() || child.has_paint_containment()
            || child.style.container_type != ContainerType::Normal)
    {
        let layout = &mut std::sync::Arc::make_mut(&mut child.style).layout;
        // `none` names no lines either.
        if layout.subgrid_columns { layout.grid_col_line_names.clear(); }
        if layout.subgrid_rows { layout.grid_row_line_names.clear(); }
        layout.subgrid_columns = false;
        layout.subgrid_rows = false;
    }
}

/// A subgrid's items need blockifying before the parent measures them.
fn blockify_subgrid_items(subgrid: &mut WebCore) {
    for path in collect_ordered_grid_items(subgrid) {
        let child = grid_child_mut(subgrid, &path);
        blockify_grid_item(child);
        if (child.style.layout.subgrid_columns || child.style.layout.subgrid_rows)
            && child.used_display() == Display::Grid { blockify_subgrid_items(child); }
    }
}

/// One subgrid item's share in its ancestor's column sizing: its path from
/// the ancestor's item, its span in the ancestor's columns, the font size of
/// its own grid container, and the extra margin it carries.
/// `leaf` is false for the empty item standing for a subgrid edge.
/// `stretched` is the content height an orthogonal leaf measures at: its
/// inline size, from definite subgrid rows (`subgrid_definite_rows`).
struct SubgridColumnItem {
    path: Vec<usize>, start: usize, end: usize, font_px: f32, extra: f32, leaf: bool, stretched: Option<f32>,
}

/// Definite sizes of a subgrid's own rows, for its orthogonal items' inline
/// sizes while the parent sizes its columns (css-grid-1 §12.1 step 1 uses
/// the rows' definite sizes; WPT `subgrid/standalone-axis-size-010…013`: a
/// `vertical-lr` item in a `repeat(4, 1fr)` row of a 100px subgrid wraps at
/// 25px). Rows are the parent's (`parent_rows`, over the span) when
/// subgridded; otherwise fixed and `fr` tracks of a definite height, or of
/// the parent rows it stretches over.
fn subgrid_definite_rows(
    engine: &LayoutEngine, subgrid: &WebCore, parent_rows: Option<&[f32]>, parent_gap: f32,
    font_px: f32, root_font_px: f32, basis: f32,
) -> Option<(Vec<f32>, f32)> {
    let style = &subgrid.style;
    if style.layout.subgrid_rows { return parent_rows.map(|rows| (rows.to_vec(), parent_gap)); }
    let rb = engine.res_box(style, font_px, basis, root_font_px);
    let height = &style.box_.height;
    let content_h = (if height.is_auto() {
        parent_rows.map(|rows| rows.iter().sum::<f32>() + parent_gap * rows.len().saturating_sub(1) as f32
            - rb.margin_top - rb.margin_bottom - rb.inner_v_space())
    } else if !height.has_percentage() && height.intrinsic().is_none() {
        let used = engine.res_len(height, font_px, 0.0, root_font_px);
        Some(if style.box_.box_sizing == BoxSizing::BorderBox { used - rb.inner_v_space() } else { used })
    } else { None }).map(|height: f32| height.max(0.0));
    let tracks = &style.rare().grid_template_rows;
    if tracks.is_empty() || !style.rare().auto_repeat_rows.is_empty() { return None; }
    let gap = if style.layout.row_gap.is_auto() { 0.0 } else {
        engine.res_len(&style.layout.row_gap, font_px, content_h.unwrap_or(0.0), root_font_px).max(0.0)
    };
    let lengths = GridTrackLengthContext::from_engine(engine);
    let mut sizes = Vec::with_capacity(tracks.len());
    let mut flex = 0.0f32;
    for track in tracks {
        if track.kind == GridTrackKind::Fractional { flex += track.value.max(0.0); sizes.push(None); continue; }
        sizes.push(Some(definite_row_track_size(track, content_h, font_px, root_font_px, lengths)?));
    }
    let fixed: f32 = sizes.iter().flatten().sum::<f32>() + gap * tracks.len().saturating_sub(1) as f32;
    let free = if flex > 0.0 { (content_h? - fixed).max(0.0) } else { 0.0 };
    let rows = sizes.iter().zip(tracks).map(|(size, track)|
        size.unwrap_or_else(|| free * track.value.max(0.0) / flex.max(1.0))).collect();
    Some((rows, gap))
}

/// css-grid-2 §9: a column subgrid's items take part in sizing the parent's
/// columns, and the subgrid itself contributes nothing of its own. The
/// subgrid's margin, border and padding at each edge are an extra layer of
/// margin on the items at that edge, and half the difference between its
/// column gap and the parent's is one on items beside an inner gutter.
/// Nested column subgrids pass their items up the same way.
#[allow(clippy::too_many_arguments)]
fn column_subgrid_items(
    engine: &LayoutEngine, subgrid: &WebCore, path: &[usize], col_span: (usize, usize), row_span: (usize, usize),
    parent_names: [&std::collections::HashMap<String, Vec<usize>>; 2], origins: [usize; 2], parent_gap: f32,
    font_px: f32, root_font_px: f32, basis: f32, parent_rows: Option<(&[f32], f32)>, parent_rtl: bool,
    out: &mut Vec<SubgridColumnItem>,
) {
    let style = &subgrid.style;
    let tracks = col_span.1.saturating_sub(col_span.0).max(1);
    let row_sub = style.layout.subgrid_rows;
    let rows = row_span.1.saturating_sub(row_span.0).max(1);
    // css-grid-2 §9: a subgrid whose direction differs from its parent's
    // takes the parent's columns in reverse order (as in
    // `layout_subgrid_with_fixed_tracks`; WPT `subgrid/grid-gap-007`).
    let rtl = style.text.direction == Direction::RTL;
    let reversed = rtl != parent_rtl;
    let area_map = build_area_map(&style.rare().grid_template_areas);
    let (mut col_names, mut row_names) = subgrid_placement_line_names(style, &area_map,
        [Some(tracks), row_sub.then_some(rows)]);
    if reversed {
        let mut inherited = std::collections::HashMap::new();
        inherit_subgrid_line_names(&mut inherited, parent_names[0], col_span, origins[0]);
        for (name, indices) in inherited {
            let entries: &mut Vec<usize> = col_names.entry(name).or_default();
            entries.extend(indices.into_iter().map(|line| tracks - line.min(tracks)));
            entries.sort_unstable();
            entries.dedup();
        }
    } else {
        inherit_subgrid_line_names(&mut col_names, parent_names[0], col_span, origins[0]);
    }
    if row_sub { inherit_subgrid_line_names(&mut row_names, parent_names[1], row_span, origins[1]); }
    let items = collect_ordered_grid_items(subgrid);
    let n_sub_rows = if row_sub { rows } else { style.rare().grid_template_rows.len() };
    let (placements, _) = place_subgrid_items(subgrid, &items, tracks, n_sub_rows, &col_names, &row_names);
    // A grid lanes subgrid's auto-placed items count at every start.
    let (items, placements) = if style.box_.grid_lanes {
        grid_lanes::subgrid_contribution_placements(subgrid, items, placements, tracks)
    } else { (items, placements) };
    let own_font = style.font_size_px(font_px, root_font_px);
    let own_rows = subgrid_definite_rows(engine, subgrid, parent_rows.map(|(rows, _)| rows),
        parent_rows.map_or(0.0, |(_, gap)| gap), own_font, root_font_px, basis);
    // The definite rows a span covers, and their total with its gutters.
    let span_rows = |rs: usize, re: usize| own_rows.as_ref()
        .filter(|(rows, _)| rs < re && re <= rows.len())
        .map(|(rows, gap)| (&rows[rs..re], *gap));
    let span_total = |rows: &[f32], gap: f32| rows.iter().sum::<f32>() + gap * rows.len().saturating_sub(1) as f32;
    let rb = engine.res_box(style, own_font, basis, root_font_px);
    let gap = if style.layout.column_gap.is_auto() { parent_gap } else {
        engine.res_len(&style.layout.column_gap, font_px, basis, root_font_px).max(0.0)
    };
    let inner = (gap - parent_gap) * 0.5;
    // Edges on the parent's start and end sides, which its tracks run from.
    let left_edge = rb.margin_left + rb.border_left + rb.padding_left;
    let right_edge = rb.margin_right + rb.border_right + rb.padding_right;
    let (start_edge, end_edge) = if parent_rtl { (right_edge, left_edge) } else { (left_edge, right_edge) };
    let mut local = Vec::new();
    for (item, &(cs, ce, rs, re)) in items.iter().zip(&placements) {
        let cs = cs.min(tracks - 1);
        let ce = ce.min(tracks).max(cs + 1);
        let mut full = path.to_vec();
        full.extend_from_slice(item);
        let child = grid_child_ref(subgrid, item);
        if is_column_subgrid(child) {
            let rs = rs.min(n_sub_rows.max(1) - 1);
            let re = re.min(n_sub_rows.max(1)).max(rs + 1);
            column_subgrid_items(engine, child, &full, (cs, ce), (rs, re),
                [&col_names, &row_names], [0; 2], gap, own_font, root_font_px, basis, span_rows(rs, re), rtl,
                &mut local);
        } else {
            // An orthogonal item's inline size is its definite rows' span.
            let stretched = (child.style.text.writing_mode != style.text.writing_mode
                && child.style.box_.height.is_auto()
                && !child.style.spacing.margin_top.is_auto() && !child.style.spacing.margin_bottom.is_auto())
                .then(|| span_rows(rs, re)).flatten().map(|(rows, row_gap)| {
                    let child_font = child.style.font_size_px(own_font, root_font_px);
                    let rb = engine.res_box(&child.style, child_font, basis, root_font_px);
                    (span_total(rows, row_gap) - rb.margin_top - rb.margin_bottom - rb.inner_v_space()).max(0.0)
                });
            local.push(SubgridColumnItem { path: full, start: cs, end: ce, font_px: own_font, extra: 0.0, leaf: true,
                stretched });
        }
    }
    // The subgrid's edges count even without items there: an empty item
    // in each edge track carries them (a subgrid with no items still sizes
    // its parent's edge tracks by its margin, border and padding; WPT
    // `subgrid/subgrid-no-items-on-edges-*`, Chrome 154).
    // css-grid-2 §9.5: each hypothetical edge item is the margin, border and
    // padding at its own edge only; the subgrid's gap does not apply to it
    // (WPT `subgrid/grid-gap-010`: an empty `auto` edge track stays 0).
    // A single track is at both edges, so its one item carries both (WPT
    // `subgrid/subgrid-no-items-on-edges-002`).
    let edges = if tracks == 1 { vec![(0, 1, start_edge + end_edge)] }
        else { vec![(0, 1, start_edge), (tracks - 1, tracks, end_edge)] };
    for (start, end, edge) in edges {
        out.push(SubgridColumnItem { path: path.to_vec(), start: start + col_span.0, end: end + col_span.0,
            font_px: own_font, extra: edge, leaf: false, stretched: None });
    }
    for mut item in local {
        if reversed { (item.start, item.end) = (tracks - item.end.min(tracks), tracks - item.start.min(tracks)); }
        item.extra += if item.start == 0 { start_edge } else { inner };
        item.extra += if item.end == tracks { end_edge } else { inner };
        item.start += col_span.0;
        item.end += col_span.0;
        out.push(item);
    }
}

/// css-align-3 §8.3: a percentage row gap refers to the content height. A
/// row subgrid's is its span's rows and gutters less its margin, border and
/// padding; while the parent sizes those rows they are still 0, and so is
/// the percentage (WPT `subgrid/grid-gap-003`: `20%` of a 30px subgrid is
/// 6px, not 20% of its width).
fn subgrid_row_gap_basis(ctx: &SubgridContext, rbox: &ResolvedBox) -> f32 {
    let rows = ctx.inherited_row_heights();
    let span = rows.iter().sum::<f32>() + ctx.row_gap * rows.len().saturating_sub(1) as f32;
    (span - rbox.margin_top - rbox.margin_bottom - rbox.inner_v_space()).max(0.0)
}

/// A subgridded axis's own tracks from the parent's over its span
/// (css-grid-2 §9): the subgrid's gap replaces the parent's, each gutter
/// stays centred on the parent's (half the difference goes to the tracks on
/// both sides), and the first and last tracks lose the subgrid's margin,
/// border and padding at that edge. Returns the sizes and their offsets
/// from the subgrid's content edge.
fn subgrid_axis_tracks(parent_sizes: &[f32], parent_offsets: &[f32], parent_gap: f32, gap: f32,
    start_edge: f32, end_edge: f32) -> (Vec<f32>, Vec<f32>) {
    let n = parent_sizes.len();
    let deltas: Vec<f32> = (0..n.saturating_sub(1)).map(|i| {
        let gutter = match (parent_offsets.get(i), parent_offsets.get(i + 1)) {
            (Some(&a), Some(&b)) if b >= a => b - a - parent_sizes[i],
            // Right-to-left parent: track i + 1 lies left of track i.
            (Some(&a), Some(&b)) => a - b - parent_sizes[i + 1],
            _ => parent_gap,
        };
        (gutter - gap) * 0.5
    }).collect();
    let mut sizes = Vec::with_capacity(n);
    let mut offsets = Vec::with_capacity(n);
    for i in 0..n {
        let before = if i == 0 { -start_edge } else { deltas[i - 1] };
        let after = if i + 1 == n { -end_edge } else { deltas[i] };
        offsets.push(if i == 0 { 0.0 } else { parent_offsets.get(i).copied().unwrap_or(0.0) - start_edge - before });
        sizes.push(parent_sizes[i] + before + after);
    }
    (sizes, offsets)
}

/// Final layout of a subgrid as a grid whose subgridded axes have fixed
/// tracks: the parent's over the span, adjusted by `subgrid_axis_tracks`,
/// with the merged line names. The other axis then sizes with the whole
/// grid algorithm (css-grid-2 §9: a standalone axis behaves as in any grid),
/// and alignment, baselines and nested subgrids follow. `None` keeps the
/// simplified path: orthogonal or right-to-left subgrids.
fn layout_subgrid_with_fixed_tracks(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, ctx: &SubgridContext,
    x: f32, y: f32, font_px: f32, root_font_px: f32,
) -> Option<f32> {
    #[cfg(test)]
    if SUBGRID_SIMPLIFIED_ONLY.with(|flag| flag.get()) { return None; }
    let col_is_sub = node.style.layout.subgrid_columns;
    let row_is_sub = node.style.layout.subgrid_rows;
    let descending = |offsets: &[f32]| offsets.windows(2).any(|pair| pair[1] < pair[0]);
    // Vertical subgrids reach here transposed (`physicalize_subgrids`).
    if node.style.text.writing_mode != WritingMode::HorizontalTB
        || (col_is_sub && ctx.inherited_col_px().is_empty())
        || (row_is_sub && ctx.inherited_row_heights().len() != ctx.row_span.1.saturating_sub(ctx.row_span.0))
    { return None; }
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (mut col_names, mut row_names) = subgrid_placement_line_names(&node.style, &area_map,
        [col_is_sub.then(|| ctx.col_span.1.saturating_sub(ctx.col_span.0)),
            row_is_sub.then(|| ctx.row_span.1.saturating_sub(ctx.row_span.0))]);
    // css-grid-2 §9: a subgrid whose direction differs from its parent's
    // takes the parent's columns in reverse order. The parent's arrays are
    // physical (`col_x` descends when it runs right to left); a single
    // track says nothing, so the parent's direction decides.
    let parent_offsets = ctx.local_col_x();
    let parent_rtl = if parent_offsets.len() >= 2 { descending(&parent_offsets) } else { ctx.parent_rtl };
    let reversed = col_is_sub && parent_rtl != (node.style.text.direction == Direction::RTL);
    if col_is_sub {
        if reversed {
            let lines = ctx.col_span.1.saturating_sub(ctx.col_span.0);
            let mut inherited = std::collections::HashMap::new();
            inherit_subgrid_line_names(&mut inherited, &ctx.col_line_names, ctx.col_span, ctx.line_origins[0]);
            for (name, indices) in inherited {
                let entries: &mut Vec<usize> = col_names.entry(name).or_default();
                entries.extend(indices.into_iter().map(|line| lines - line.min(lines)));
                entries.sort_unstable();
                entries.dedup();
            }
        } else {
            inherit_subgrid_line_names(&mut col_names, &ctx.col_line_names, ctx.col_span, ctx.line_origins[0]);
        }
    }
    // A transposed subgrid whose inline axis runs bottom to top lays out
    // its rows top to bottom and is mirrored afterwards, so it takes the
    // parent's rows in reverse order.
    let row_directions = subgrid_row_directions(node.node_id);
    let upward = row_directions.reversed;
    let (row_start_edge, row_end_edge) = row_directions.edges_in_parent(rbox);
    if row_is_sub {
        if upward {
            let lines = ctx.row_span.1.saturating_sub(ctx.row_span.0);
            let mut inherited = std::collections::HashMap::new();
            inherit_subgrid_line_names(&mut inherited, &ctx.row_line_names, ctx.row_span, ctx.line_origins[1]);
            for (name, indices) in inherited {
                let entries: &mut Vec<usize> = row_names.entry(name).or_default();
                entries.extend(indices.into_iter().map(|line| lines - line.min(lines)));
                entries.sort_unstable();
                entries.dedup();
            }
        } else {
            inherit_subgrid_line_names(&mut row_names, &ctx.row_line_names, ctx.row_span, ctx.line_origins[1]);
        }
    }
    // Area names are merged again by the grid pass.
    for (name, &(cs, ce, rs, re)) in &area_map {
        for (suffix, column, row) in [("-start", cs, rs), ("-end", ce, re)] {
            let line = format!("{name}{suffix}");
            for (names, index) in [(&mut col_names, column), (&mut row_names, row)] {
                if let Some(lines) = names.get_mut(&line) {
                    lines.retain(|&value| value != index);
                    if lines.is_empty() { names.remove(&line); }
                }
            }
        }
    }
    // Fixed tracks cannot be negative: a subgrid gap or edge larger than its
    // track keeps the simplified path, which places tracks at the parent's
    // offsets (WPT `subgrid/grid-gap-010`).
    let columns = col_is_sub.then(|| {
        let gap = if node.style.layout.column_gap.is_auto() { ctx.col_gap } else {
            engine.res_len(&node.style.layout.column_gap, font_px, ctx.inherited_col_px().iter().sum::<f32>(),
                root_font_px).max(0.0)
        };
        let left = rbox.margin_left + rbox.border_left + rbox.padding_left;
        let right = rbox.margin_right + rbox.border_right + rbox.padding_right;
        // Sized in the parent's order, whose start edge is its own.
        let (start, end) = if parent_rtl { (right, left) } else { (left, right) };
        let mut sizes = subgrid_axis_tracks(ctx.inherited_col_px(), &parent_offsets, ctx.col_gap, gap, start, end).0;
        if reversed { sizes.reverse(); }
        (sizes, gap)
    });
    let rows = row_is_sub.then(|| {
        let gap = if node.style.layout.row_gap.is_auto() { ctx.row_gap } else {
            engine.res_len(&node.style.layout.row_gap, font_px, subgrid_row_gap_basis(ctx, rbox),
                root_font_px).max(0.0)
        };
        // Sized in the parent's (top to bottom) order, then reversed for an
        // upward subgrid.
        let mut sizes = subgrid_axis_tracks(ctx.inherited_row_heights(), &ctx.local_row_y(), ctx.row_gap, gap,
            row_start_edge, row_end_edge).0;
        if upward { sizes.reverse(); }
        (sizes, gap)
    });
    if columns.iter().chain(&rows).any(|(sizes, _)| sizes.iter().any(|&size| size < -0.01)) { return None; }
    let row_gap_used = rows.as_ref().map(|(_, gap)| *gap);
    let column_gap_used = columns.as_ref().map(|(_, gap)| *gap);
    let saved = node.style.clone();
    let mut counts = [None; 2];
    // The subgrid fills its span in each subgridded axis, whatever its own
    // sizes and limits there say.
    let mut used = *rbox;
    {
        let style = std::sync::Arc::make_mut(&mut node.style);
        if let Some((sizes, gap)) = columns {
            let sizes: Vec<f32> = sizes.into_iter().map(|size| size.max(0.0)).collect();
            style.box_.min_width = CssLength::Auto;
            style.box_.max_width = CssLength::None;
            counts[0] = Some(sizes.len());
            used.content_width = Some(sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32);
            style.rare_mut().grid_template_columns = sizes.into_iter().map(GridTrackSize::fixed).collect();
            style.rare_mut().auto_repeat_columns = Vec::new();
            style.layout.column_gap = CssLength::Px(gap);
            style.layout.justify_content = JustifyContent::FlexStart;
            style.layout.subgrid_columns = false;
            style.layout.grid_col_line_names = col_names;
        }
        if let Some((sizes, gap)) = rows {
            let sizes: Vec<f32> = sizes.into_iter().map(|size| size.max(0.0)).collect();
            style.box_.min_height = CssLength::Auto;
            style.box_.max_height = CssLength::None;
            counts[1] = Some(sizes.len());
            used.content_height = Some(sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32);
            style.rare_mut().grid_template_rows = sizes.into_iter().map(GridTrackSize::fixed).collect();
            style.rare_mut().auto_repeat_rows = Vec::new();
            style.layout.row_gap = CssLength::Px(gap);
            style.layout.align_content = AlignContent::FlexStart;
            style.layout.subgrid_rows = false;
            style.layout.grid_row_line_names = row_names;
        }
    }
    let id = node.node_id;
    // The parent's baseline groups over the subgridded rows lose this
    // subgrid's edges and half the gap difference, as its items gained them.
    if let Some(gap) = row_gap_used {
        let gap_delta = (gap - ctx.row_gap) * 0.5;
        let (top, bottom) = (row_start_edge, row_end_edge);
        SUBGRID_ROW_BASELINES.with(|groups| {
            if let Some(rows) = groups.borrow_mut().get_mut(&id) {
                let n = rows.len();
                for (i, row) in rows.iter_mut().enumerate() {
                    let before = if i == 0 { top } else { gap_delta };
                    let after = if i + 1 == n { bottom } else { gap_delta };
                    for group in row.iter_mut().flatten() { group.0 -= before; group.1 -= after; }
                }
            }
        });
    }
    // The parent's row-axis groups over the subgridded columns lose this
    // subgrid's edges and half the gap difference, as its members gained
    // them (`push_subgrid_x_member`), and follow its own column order.
    if let Some(gap) = column_gap_used {
        let gap_delta = (gap - ctx.col_gap) * 0.5;
        let left = rbox.margin_left + rbox.border_left + rbox.padding_left;
        let right = rbox.margin_right + rbox.border_right + rbox.padding_right;
        let (start_edge, end_edge) = if parent_rtl { (right, left) } else { (left, right) };
        SUBGRID_COL_BASELINES.with(|groups| {
            if let Some(columns) = groups.borrow_mut().get_mut(&id) {
                let n = columns.len();
                for (i, column) in columns.iter_mut().enumerate() {
                    let start = if i == 0 { start_edge } else { gap_delta };
                    let end = if i + 1 == n { end_edge } else { gap_delta };
                    let (before, after) = if parent_rtl { (end, start) } else { (start, end) };
                    for group in column.iter_mut().flatten() { group.0 -= before; group.1 -= after; }
                }
                if reversed { columns.reverse(); }
            }
        });
    }
    let previous = SUBGRID_AXES.with(|axes| axes.borrow_mut().insert(id, counts));
    let available = used.content_width.unwrap_or(0.0) + used.h_space();
    let constraints = Constraints::new(available, x, y, font_px, root_font_px)
        .with_independent_formatting_context();
    // Its row-axis baseline items report to the parent's column groups
    // (`export_subgrid_x_members`).
    let previous_x = column_gap_used.map(|_| SUBGRID_X_MEMBERS_OUT.with(|out| out.borrow_mut().insert(id, Vec::new())));
    let height = layout_grid(engine, node, &used, &constraints);
    if let (Some(previous), Some(gap), Some(n)) = (previous_x, column_gap_used, counts[0]) {
        report_subgrid_x_members(ctx, rbox, id, previous, gap, n, reversed);
    }
    if upward { mirror_inline_axis(node); }
    SUBGRID_AXES.with(|axes| {
        let mut axes = axes.borrow_mut();
        match previous { Some(previous) => { axes.insert(id, previous); } None => { axes.remove(&id); } }
    });
    node.style = saved;
    record_subgrid_axes(node, counts);
    Some(height)
}

/// The standalone (non-subgridded) column count of a subgrid on the
/// simplified path: its explicit columns and the implicit ones its items
/// are placed in (css-grid-1 §7.5; a column-flow subgrid, such as a
/// transposed vertical one, opens a column per wrap: WPT `subgrid/
/// subgrid-baseline-002`).
#[inline(never)]
fn standalone_column_count(node: &mut WebCore, ctx: &SubgridContext, explicit: usize) -> usize {
    let items = collect_ordered_grid_items(node);
    if items.is_empty() { return explicit; }
    for path in &items { blockify_grid_item(grid_child_mut(node, path)); }
    let row_sub = node.style.layout.subgrid_rows;
    let rows = if row_sub { ctx.row_span.1.saturating_sub(ctx.row_span.0).max(1) }
        else { node.style.rare().grid_template_rows.len() };
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (col_names, mut row_names) = subgrid_placement_line_names(&node.style, &area_map,
        [None, row_sub.then_some(rows)]);
    if row_sub {
        inherit_subgrid_line_names(&mut row_names, &ctx.row_line_names, ctx.row_span, ctx.line_origins[1]);
    }
    let (placements, _) = place_subgrid_items(node, &items, explicit, rows, &col_names, &row_names);
    placements.iter().map(|placement| placement.1).max().unwrap_or(0).max(explicit)
}

/// css-grid-1 §12.4, §12.5: the standalone (non-subgridded) columns of a
/// row subgrid on the simplified path size from their items' max-content
/// and min-content contributions, single-column items only (WPT
/// `subgrid/auto-track-sizing-001`: a lone `auto` column takes its text's
/// min-content width, so the text the parent's rows are measured against
/// wraps as in a plain grid). Columns that are all fixed or percentages
/// need no measurement.
fn standalone_column_contents(
    engine: &LayoutEngine, node: &mut WebCore, ctx: &SubgridContext, tracks: &[GridTrackSize], n: usize,
    font_px: f32, root_font_px: f32,
) -> (Vec<f32>, Vec<f32>) {
    let mut maxima = vec![0.0f32; n];
    let mut minima = vec![0.0f32; n];
    let intrinsic = |track: &GridTrackSize| !matches!(track.kind, GridTrackKind::Fixed | GridTrackKind::Percent);
    if !node.style.layout.subgrid_rows
        || !(0..n).any(|i| intrinsic(tracks.get(i).unwrap_or(&node.style.layout.grid_auto_columns)))
    {
        return (maxima, minima);
    }
    let items = collect_ordered_grid_items(node);
    for path in &items { blockify_grid_item(grid_child_mut(node, path)); }
    let rows = ctx.row_span.1.saturating_sub(ctx.row_span.0).max(1);
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (col_names, mut row_names) = subgrid_placement_line_names(&node.style, &area_map, [None, Some(rows)]);
    inherit_subgrid_line_names(&mut row_names, &ctx.row_line_names, ctx.row_span, ctx.line_origins[1]);
    let (placements, _) = place_subgrid_items(node, &items, n, rows, &col_names, &row_names);
    for (path, &(cs, ce, _, _)) in items.iter().zip(&placements) {
        if ce != cs + 1 || cs >= n { continue; }
        let child = grid_child_ref(node, path);
        if child.used_display() == Display::None { continue; }
        let sizes = engine.intrinsic_sizes(child, font_px, root_font_px);
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let edges = engine.res_box(&child.style, child_font, 0.0, root_font_px).h_space();
        maxima[cs] = maxima[cs].max(sizes.max_content + edges);
        minima[cs] = minima[cs].max(sizes.min_content + edges);
    }
    (maxima, minima)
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
    if let Some(rare) = node.layout.rare_geometry.as_mut() { rare.gap_rules = None; }
    if node.style.box_.grid_lanes && row_contributions.is_none()
        && let Some(height) = grid_lanes::layout_subgrid(engine, node, rbox, ctx, x, y, font_px, root_font_px)
    {
        return height;
    }
    if row_contributions.is_none()
        && let Some(height) = layout_subgrid_with_fixed_tracks(engine, node, rbox, ctx, x, y, font_px, root_font_px)
    {
        return height;
    }
    let _profile = crate::profile::span(crate::profile::Phase::LayoutGrid);
    let _hot = crate::layout::perf::node_span("layout-grid", node.node_id);
    let track_lengths = GridTrackLengthContext::from_engine(engine);
    refine_metric_placements(engine, node);
    let content_x = x + rbox.margin_left + rbox.border_left + rbox.padding_left;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;
    let rule_widths = engine.used_gap_rule_widths(&node.style, font_px, root_font_px);

    let col_is_sub = node.style.layout.subgrid_columns;
    let row_is_sub = node.style.layout.subgrid_rows;

    // --- Column axis ---
    let (col_px, col_x_local, col_gap) = if col_is_sub {
        // css-grid-2 §9: the subgrid's own `column-gap` (`normal` keeps the
        // parent's) replaces the parent's inside it. Each gutter stays
        // centred on the parent's, so half the difference goes to the tracks
        // on both sides, and the first and last tracks lose the subgrid's
        // margin, border and padding at that edge.
        let gap = if node.style.layout.column_gap.is_auto() { ctx.col_gap } else {
            engine.res_len(&node.style.layout.column_gap, font_px,
                ctx.inherited_col_px().iter().sum::<f32>(), root_font_px).max(0.0)
        };
        let mut widths = ctx.inherited_col_px().to_vec();
        let parent_x = ctx.local_col_x();
        let n = widths.len();
        let start_edge = rbox.margin_left + rbox.border_left + rbox.padding_left;
        let end_edge = rbox.margin_right + rbox.border_right + rbox.padding_right;
        // Half the difference at each gutter, from the parent's used
        // positions so distributed `justify-content` space counts too.
        let deltas: Vec<f32> = (0..n.saturating_sub(1)).map(|i| {
            let gutter = match (parent_x.get(i), parent_x.get(i + 1)) {
                (Some(&a), Some(&b)) if b >= a => b - a - widths[i],
                _ => ctx.col_gap,
            };
            (gutter - gap) * 0.5
        }).collect();
        let mut xs = Vec::with_capacity(n);
        for i in 0..n {
            let before = if i == 0 { start_edge } else { deltas[i - 1] };
            let after = if i + 1 == n { end_edge } else { deltas[i] };
            xs.push(if i == 0 { 0.0 } else { parent_x.get(i).copied().unwrap_or(0.0) - start_edge - before });
            widths[i] = (widths[i] - if i == 0 { before } else { -before } - if i + 1 == n { after } else { -after })
                .max(0.0);
        }
        (widths, xs, gap)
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
        let gap = engine.res_len(&node.style.layout.column_gap, font_px, cw, root_font_px);
        let n = standalone_column_count(node, ctx, tracks.len().max(1));
        let (content_widths, min_widths) = standalone_column_contents(engine, node, ctx, &tracks, n,
            font_px, root_font_px);
        let px = resolve_to_pixels(
            &tracks,
            &node.style.layout.grid_auto_columns,
            cw,
            gap,
            n,
            font_px,
            root_font_px,
            &content_widths,
            &min_widths,
            track_lengths,
            node.style.layout.justify_content == JustifyContent::Normal,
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

    let packed_w = col_px.iter().sum::<f32>() + col_gap * col_px.len().saturating_sub(1) as f32;
    // A column subgrid spans its parent's tracks: the last track's end, not
    // the sum of tracks clamped at 0 plus gaps (WPT `subgrid/grid-gap-010`,
    // where a gap wider than an empty track would widen the subgrid).
    // An edge larger than its track makes that track negative, clamped to
    // 0 above; the subgrid still ends at its span's end less the edges
    // (WPT `subgrid/abs-pos-002`: a 36px end edge over a 30px column).
    let content_w: f32 = if col_is_sub && col_x_local.windows(2).all(|pair| pair[1] >= pair[0]) {
        let span = ctx.local_col_x().iter().zip(ctx.inherited_col_px()).map(|(x, w)| x + w).fold(0.0, f32::max);
        let edges = rbox.margin_left + rbox.border_left + rbox.padding_left
            + rbox.margin_right + rbox.border_right + rbox.padding_right;
        let packed_end = col_x_local.iter().zip(&col_px).map(|(x, w)| x + w).fold(0.0, f32::max);
        if ctx.inherited_col_px().is_empty() { packed_end } else { (span - edges).max(0.0) }
    } else if !col_is_sub {
        // Standalone columns may overflow the subgrid's own width (WPT
        // `subgrid/grid-gap-003`: 20px + 8px + 20px in a 40px subgrid).
        rbox.content_width.unwrap_or(packed_w)
    } else {
        packed_w
    };
    let _query_container_scope =
        engine.enter_query_container(node, content_w, rbox.content_height, font_px, root_font_px);
    let n_cols = col_px.len().max(1);
    // --- Collect visible items ---
    let item_indices = collect_ordered_grid_items(node);
    let n_items = item_indices.len();

    // CSS Grid §5.4: blockify grid items — inline items become block-level.
    for path in &item_indices {
        blockify_grid_item(grid_child_mut(node, path));
    }

    // --- Placement ---
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (mut sub_col_names, mut sub_row_names) = subgrid_placement_line_names(&node.style, &area_map,
        [col_is_sub.then(|| ctx.col_span.1.saturating_sub(ctx.col_span.0)),
            row_is_sub.then(|| ctx.row_span.1.saturating_sub(ctx.row_span.0))]);
    if col_is_sub {
        inherit_subgrid_line_names(&mut sub_col_names, &ctx.col_line_names, ctx.col_span, ctx.line_origins[0]);
    }
    if row_is_sub {
        inherit_subgrid_line_names(&mut sub_row_names, &ctx.row_line_names, ctx.row_span, ctx.line_origins[1]);
    }
    let n_sub_rows = if row_is_sub { ctx.inherited_row_heights().len() }
        else { node.style.rare().grid_template_rows.len() };
    let (placements, max_row) = place_subgrid_items(node, &item_indices, n_cols, n_sub_rows,
        &sub_col_names, &sub_row_names);
    // CSS Grid 2: a subgridded axis has no implicit tracks. Resolve the
    // hypothetical placement, then clamp it to the inherited explicit grid.
    let n_rows = if row_is_sub {
        ctx.inherited_row_heights().len().max(1)
    } else {
        max_row.max(node.style.rare().grid_template_rows.len()).max(1)
    };

    // The contribution pass uses the subgrid's own placements. Map spans
    // to the parent's physical order before assigning the parent's edges.
    let row_directions = subgrid_row_directions(node.node_id);
    let rows_upward = row_contributions.is_some() && row_directions.reversed;
    let (row_start_edge, row_end_edge) = row_directions.edges_in_parent(rbox);
    let parent_row_span = |start: usize, end: usize| {
        let start = start.min(n_rows - 1);
        let end = end.min(n_rows).max(start + 1);
        if rows_upward { (n_rows - end, n_rows - start) } else { (start, end) }
    };

    // --- Row axis ---
    let sub_row_gap = if node.style.layout.row_gap.is_auto() {
        ctx.row_gap
    } else if row_is_sub {
        engine.res_len(&node.style.layout.row_gap, font_px, subgrid_row_gap_basis(ctx, rbox), root_font_px).max(0.0)
    } else {
        engine.res_len(&node.style.layout.row_gap, font_px, content_w, root_font_px)
    };
    let retain_measurements = engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty() && n_items <= MAX_GRID_SPAN
        && engine.progressive_cutoff.get() == 0.0 && !row_is_sub && row_contributions.is_none();
    #[cfg(test)]
    let retain_measurements = retain_measurements
        && !SUBGRID_REPEAT_CHILD_PLACEMENT.with(|flag| flag.get());
    let mut measured_children = Vec::new();
    let (row_heights, row_y_local, row_gap) = if row_is_sub && row_contributions.is_none() {
        let mut rows = ctx.inherited_row_heights().to_vec();
        rows.resize(n_rows, 0.0);
        let gap_delta = (ctx.row_gap - sub_row_gap) * 0.5;
        for (i, row) in rows.iter_mut().enumerate() {
            *row += if i == 0 { -row_start_edge } else { gap_delta };
            *row += if i + 1 == n_rows { -row_end_edge } else { gap_delta };
            *row = row.max(0.0);
        }
        let mut ys = ctx.local_row_y();
        ys.resize(n_rows, 0.0);
        for y in ys.iter_mut().skip(1) {
            *y -= row_start_edge + gap_delta;
        }
        (rows, ys, sub_row_gap)
    } else {
        let rgap = if row_is_sub { sub_row_gap } else {
            engine.res_len(&node.style.layout.row_gap, font_px, content_w, root_font_px)
        };
        let mut heights = vec![0.0f32; n_rows];
        if retain_measurements { measured_children.resize(n_items, None); }
        let sub_align_items = node.style.layout.align_items;
        let sub_justify_items = node.style.layout.justify_items;
        let sub_rtl = node.style.text.direction == Direction::RTL;
        // First pass: measure children
        for (ii, path) in item_indices.iter().enumerate() {
            let (cs, ce, rs, re) = placements[ii];
            let cs = cs.min(n_cols.saturating_sub(1));
            let ce = ce.min(n_cols).max(cs + 1);
            let sw = span_width(&col_px, &col_x_local, cs, ce, col_gap, content_w);
            let child = grid_child_mut(node, path);
            let fresh = retain_measurements && child.layout.layout_dirty;
            let cf = child.style.font_size_px(font_px, root_font_px);
            // A nested subgrid shares this subgrid's tracks (css-grid-2 §9);
            // a row-subgridded one contributes its own items' row spans.
            let nested = (child.style.layout.subgrid_columns || child.style.layout.subgrid_rows)
                && matches!(child.used_display(), Display::Grid | Display::InlineGrid);
            let mut nested_rows = Vec::new();
            if nested {
                let cr = engine.res_box(&child.style, cf, sw, root_font_px);
                let nested_ctx = SubgridContext {
                    col_line_names: sub_col_names.clone(),
                    row_line_names: sub_row_names.clone(),
                    line_origins: [0; 2],
                    col_px: col_px.clone(),
                    col_x: col_x_local.clone(),
                    col_gap,
                    row_heights: vec![0.0; n_rows],
                    row_y: vec![0.0; n_rows],
                    row_gap: rgap,
                    col_span: (cs, ce),
                    row_span: (rs, re.min(n_rows).max(rs + 1)),
                    parent_collapsed: ctx.parent_collapsed,
                    parent_rtl: ctx.parent_rtl,
                    x_baselines: Default::default(),
                };
                let row_nested = child.style.layout.subgrid_rows;
                let members_before = SUBGRID_BASELINE_MEMBERS.with(|members|
                    members.borrow().as_ref().map_or(0, |members| members.len()));
                layout_grid_subgrid_inner(engine, child, &cr, &nested_ctx, content_x, 0.0, font_px, root_font_px,
                    row_nested.then_some(&mut nested_rows));
                // Its row-axis baseline items too, in this subgrid's columns.
                if col_is_sub && child.style.layout.subgrid_columns {
                    for (ncs, nce, b) in nested_ctx.x_baselines.take() {
                        push_subgrid_x_member(ctx, rbox, (ncs, nce), n_cols, col_gap, b);
                    }
                }
                // The nested subgrid reported its baseline-aligned items in
                // this subgrid's rows; they gain this subgrid's edges and
                // half its gap difference too, like `nested_rows` below
                // (WPT `subgrid/subgrid-baseline-005…009`).
                if row_nested {
                    let gap_delta = (rgap - ctx.row_gap) * 0.5;
                    let (top, bottom) = (row_start_edge, row_end_edge);
                    SUBGRID_BASELINE_MEMBERS.with(|members| {
                        if let Some(members) = members.borrow_mut().as_mut() {
                            for (row, b) in members.iter_mut().skip(members_before) {
                                let local = parent_row_span(*row, row.saturating_add(1)).0;
                                b.before += if local == 0 { top } else { gap_delta };
                                b.after += if local + 1 == n_rows { bottom } else { gap_delta };
                                *row = ctx.row_span.0 + local;
                            }
                        }
                    });
                }
                if !row_nested {
                    nested_rows.push((rs, re, child.layout.border_rect.h + cr.margin_top + cr.margin_bottom));
                }
            } else {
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
                let cr = engine.res_box(&child.style, cf, sw, root_font_px);
                nested_rows.push((rs, re, child.layout.border_rect.h + cr.margin_top + cr.margin_bottom));
                if col_is_sub {
                    record_subgrid_x_member(child, &cr, ctx, rbox, (cs, ce), n_cols, col_gap,
                        sub_justify_items, sub_rtl);
                }
                let align = effective_align_self_grid(child, sub_align_items);
                if row_is_sub && row_contributions.is_some() && re.min(n_rows) == rs + 1
                    && matches!(align, AlignItems::Baseline | AlignItems::LastBaseline)
                    && !grid_has_auto_block_margin(child)
                {
                    let mut b = grid_item_y_baseline(child, cr.margin_top, cr.margin_bottom,
                        align == AlignItems::LastBaseline);
                    let (start, end) = parent_row_span(rs, re);
                    let gap_delta = (rgap - ctx.row_gap) * 0.5;
                    b.before += if start == 0 { row_start_edge } else { gap_delta };
                    b.after += if end == n_rows { row_end_edge } else { gap_delta };
                    let row = ctx.row_span.0 + if b.end { end - 1 } else { start };
                    SUBGRID_BASELINE_MEMBERS.with(|members| {
                        if let Some(members) = members.borrow_mut().as_mut() { members.push((row, b)); }
                    });
                }
            }
            for (rs, re, h) in nested_rows {
            if let Some(contributions) = row_contributions.as_deref_mut() {
                let (start, end) = parent_row_span(rs, re);
                let gap_delta = (rgap - ctx.row_gap) * 0.5;
                let before = if start == 0 { row_start_edge } else { gap_delta };
                let after = if end == n_rows { row_end_edge } else { gap_delta };
                contributions.push((ctx.row_span.0 + start, ctx.row_span.0 + end,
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
        }
        if let Some(contributions) = row_contributions.as_deref_mut() {
            // The subgrid's block-axis edges count without items there too,
            // as an empty item in each edge row carrying only that edge's
            // margin, border and padding (see `column_subgrid_items`).
            let edges = if n_rows == 1 { vec![(0, row_start_edge + row_end_edge)] }
                else { vec![(0, row_start_edge), (n_rows - 1, row_end_edge)] };
            for (row, extra) in edges {
                contributions.push((ctx.row_span.0 + row, ctx.row_span.0 + row + 1, extra.max(0.0)));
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
            heights = resolve_to_pixels(&tracks, &node.style.layout.grid_auto_rows, height, rgap,
                n_rows, font_px, root_font_px, &heights, &heights, track_lengths,
                node.style.layout.align_content == AlignContent::Stretch);
            let total = heights.iter().sum::<f32>() + rgap * heights.len().saturating_sub(1) as f32;
            let (start, extra_gap) = compute_align_content(node.style.layout.align_content,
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
    let node_align_items = node.style.layout.align_items;
    let node_justify_items = node.style.layout.justify_items;
    let node_align_safe = node.style.layout.align_safety & SAFETY_ALIGN_ITEMS != 0;
    let node_justify_safe = node.style.layout.align_safety & SAFETY_JUSTIFY_ITEMS != 0;
    for (ii, path) in item_indices.iter().enumerate() {
        let (cs, ce, rs, re) = placements[ii];
        let cs = cs.min(n_cols.saturating_sub(1));
        let ce = ce.min(n_cols).max(cs + 1);
        let rs = rs.min(n_rows.saturating_sub(1));
        let re = re.min(n_rows).max(rs + 1);

        let measured = measured_children.get(ii).and_then(Option::as_ref);
        let sw = measured.map_or_else(
            || span_width(&col_px, &col_x_local, cs, ce, col_gap, content_w),
            |(width, _)| retained_span_width(*width, ||
                span_width(&col_px, &col_x_local, cs, ce, col_gap, content_w)),
        );
        let cell_h =
            row_heights[rs..re].iter().sum::<f32>() + row_gap * (re - rs).saturating_sub(1) as f32;
        let ix = content_x + col_x_local.get(cs).copied().unwrap_or(0.0);
        let iy = content_y + row_y_local.get(rs).copied().unwrap_or(0.0);

        let child = grid_child_mut(node, path);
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
        if (child.style.layout.subgrid_columns || child.style.layout.subgrid_rows)
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid)
        {
            // A nested subgrid takes this subgrid's tracks over its span.
            let cr = engine.res_box(&child.style, cf, sw, root_font_px);
            let used_box = allocated_subgrid_item_box(engine, child, &cr, sw, cell_h,
                node_justify_items, node_align_items, cf, root_font_px);
            let nested_ctx = SubgridContext {
                col_line_names: sub_col_names.clone(),
                row_line_names: sub_row_names.clone(),
                line_origins: [0; 2],
                col_px: col_px.clone(),
                col_x: col_x_local.clone(),
                col_gap,
                row_heights: row_heights.clone(),
                row_y: row_y_local.clone(),
                row_gap,
                col_span: (cs, ce),
                row_span: (rs, re),
                parent_collapsed: ctx.parent_collapsed,
                parent_rtl: ctx.parent_rtl,
                x_baselines: Default::default(),
            };
            layout_grid_subgrid(engine, child, &used_box, &nested_ctx, ix, iy, font_px, root_font_px);
            let dx_align = if child.style.layout.subgrid_columns { 0.0 } else {
                grid_inline_alignment_offset(child, eff_justify, sw, used_box.margin_left,
                    used_box.margin_right, node_justify_safe, false)
            };
            let dy_align = if child.style.layout.subgrid_rows { 0.0 } else {
                grid_block_alignment_offset(child, eff_align, cell_h, used_box.margin_top,
                    used_box.margin_bottom, node_align_safe)
            };
            let dx = ix + used_box.margin_left + dx_align - child.layout.border_rect.x;
            let dy = iy + used_box.margin_top + dy_align - child.layout.border_rect.y;
            if dx.abs() > 0.01 || dy.abs() > 0.01 { shift_rects(child, dx, dy); }
            if matches!(child.style.box_.position, Position::Relative | Position::Sticky) {
                let rtl = child.style.text.direction == Direction::RTL;
                apply_relative_offset_in(engine, child, cf, sw, Some(cell_h), rtl, root_font_px);
            }
            continue;
        }
        let saved_w = if child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none() {
            let cr = engine.res_box(&child.style, cf, sw, root_font_px);
            let css_w = if eff_justify == AlignItems::Stretch {
                stretched_grid_item_content_width(sw, &cr, child.style.box_.box_sizing)
            } else {
                fitted_grid_item_css_width(engine, child, &cr, sw, font_px, root_font_px)
            };
            let css_w = if let CssLength::CalcSize(_) = &child.style.box_.width {
                grid_item_calc_size_css(engine, child, &child.style.box_.width, css_w, cr.inner_h_space(), sw,
                    font_px, root_font_px)
            } else { css_w };
            let saved = child.style.box_.width.clone();
            std::sync::Arc::make_mut(&mut child.style).box_.width = CssLength::Px(css_w);
            child.layout.layout_dirty = true;
            Some(saved)
        } else {
            None
        };
        if eff_align == AlignItems::Stretch
            && child.style.box_.height.is_auto()
            && child.style.box_.height.intrinsic().is_none()
            && !child.style.spacing.margin_top.is_auto() && !child.style.spacing.margin_bottom.is_auto()
        {
            let cr = engine.res_box(&child.style, cf, sw, root_font_px);
            let css_h = if child.style.box_.box_sizing == BoxSizing::BorderBox {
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
            let css_h = if let CssLength::CalcSize(_) = &child.style.box_.height {
                grid_item_calc_size_css(engine, child, &child.style.box_.height, css_h, cr.inner_v_space(), cell_h,
                    font_px, root_font_px)
            } else { css_h };
            let saved = child.style.box_.height.clone();
            std::sync::Arc::make_mut(&mut child.style).box_.height = CssLength::Px(css_h);
            subgrid_place_measured_child(engine, child, sw, ix, iy, font_px, root_font_px, fresh_geometry);
            std::sync::Arc::make_mut(&mut child.style).box_.height = saved;
        } else {
            subgrid_place_measured_child(engine, child, sw, ix, iy, font_px, root_font_px, fresh_geometry);
        }
        if let Some(saved) = saved_w {
            std::sync::Arc::make_mut(&mut child.style).box_.width = saved;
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
            false,
        );
        let dy_align = grid_block_alignment_offset(child, eff_align, cell_h,
            cr.margin_top, cr.margin_bottom, node_align_safe);
        let target_x = ix + cr.margin_left + dx_align;
        let target_y = iy + cr.margin_top + dy_align;
        let dx = target_x - child.layout.border_rect.x;
        let dy = target_y - child.layout.border_rect.y;
        shift_rects(child, dx, dy);

        if matches!(child.style.box_.position, Position::Relative | Position::Sticky) {
            let rtl = child.style.text.direction == Direction::RTL;
            apply_relative_offset_in(engine, child, cf, sw, Some(cell_h), rtl, root_font_px);
        }
    }

    let total_h =
        row_y_local.last().copied().unwrap_or(0.0) + row_heights.last().copied().unwrap_or(0.0);
    let ch = rbox.content_height.unwrap_or(total_h);

    node.layout.layout_dirty = false;
    // The grid's own boxes first: its absolutely positioned children take
    // their static positions and areas from them (WPT `subgrid/abs-pos-002`,
    // `line-names-007`).
    let height = finish_grid(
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
        None,
    );
    // Absolutely positioned children of a right-to-left subgrid count its
    // lines from the right (WPT `subgrid/abs-pos-002`, `.hr`): this path
    // keeps its columns in physical order, so hand them over reversed.
    let reverse_abs = node.style.text.direction == Direction::RTL
        && col_x_local.windows(2).all(|pair| pair[1] >= pair[0]);
    let (mut abs_col_x, mut abs_col_w): (Vec<f32>, Vec<f32>) = if reverse_abs {
        (col_x_local.iter().rev().copied().collect(), col_px.iter().rev().copied().collect())
    } else { (col_x_local.clone(), col_px.clone()) };
    // An edge track narrower than the subgrid's padding and border there
    // ends at the content edge, so its lines do too (WPT `subgrid/abs-pos-002`:
    // with `padding-right: 33px` over a 30px track, `grid-column: 3 / -1`
    // ends at the content box's right edge, not at the track's start).
    if col_is_sub {
        for (x, w) in abs_col_x.iter_mut().zip(abs_col_w.iter_mut()) {
            let end = (*x + *w).clamp(0.0, content_w);
            *x = x.clamp(0.0, content_w);
            *w = (end - *x).max(0.0);
        }
    }
    layout_abs_children(
        engine,
        node,
        font_px,
        root_font_px,
        Some(AbsGridAreas {
            x: content_x,
            y: content_y,
            col_x: &abs_col_x,
            col_w: &abs_col_w,
            row_y: &row_y_local,
            row_h: &row_heights,
            explicit: [n_cols, n_rows],
            origins: [0; 2],
            collapsed: [&[], &[]],
        }),
    );
    record_resolved_tracks(node, [col_px.as_slice(), row_heights.as_slice()], [0; 2], [&[], &[]], [false; 2]);
    record_subgrid_axes(node, [col_is_sub.then_some(n_cols), row_is_sub.then_some(n_rows)]);
    record_grid_gap_rules(node, rule_widths, [(&col_x_local, &col_px), (&row_y_local, &row_heights)], &placements);
    height
}

/// Whether a child of `node` resolves a block-axis percentage against it, so
/// a definite (stretched) height for `node` changes its layout even when the
/// stretch leaves the height unchanged (css-grid-1 §11 note; css-sizing-3
/// §5.2.1: a stretched item's size is definite): a relatively positioned
/// child's `top`/`bottom` (WPT css-grid `relative-grandchild`), or an
/// in-flow child's `height`, `min-height` or `max-height` (css-flexbox
/// `dynamic-grid-flex-abspos`). Only direct children count: an auto-height
/// descendant between them shields deeper percentages, so nested auto grids
/// relayout only the box whose child needs it. A grid container's items
/// resolve against their grid areas, which its own final pass makes definite.
fn children_use_percentage_block_size(node: &WebCore) -> bool {
    let grid = matches!(node.style.box_.display, Display::Grid | Display::InlineGrid);
    node.children.iter().any(|child| {
        let b = &child.style.box_;
        (matches!(b.position, Position::Relative)
            && (b.top.has_percentage() || b.bottom.has_percentage()))
            || (!grid && !matches!(b.position, Position::Absolute | Position::Fixed)
                && !matches!(child.used_display(), Display::None | Display::Inline)
                && !child.is_text_node()
                && (b.height.has_percentage() || b.min_height.has_percentage()
                    || b.max_height.has_percentage()))
    })
}

/// CSS Grid layout.
/// Returns total outer height.
/// Mirrors C++ LayoutGrid.
fn subtree_uses_percentage_block_size(root: &WebCore) -> bool {
    if matches!(
        root.style.box_.display,
        Display::Block | Display::Grid | Display::Flex
    ) && !root.style.layout.subgrid_columns
        && !root.style.layout.subgrid_rows
    {
        // These formatting contexts pass their resolved height to descendants,
        // not the incoming grid-area height. Stretch changes are handled by the
        // caller, so only the item's own sizing can require this second pass.
        return root.style.box_.height.has_percentage()
            || root.style.box_.min_height.has_percentage()
            || root.style.box_.max_height.has_percentage();
    }
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.used_display() == Display::None {
            continue;
        }
        if node.style.box_.height.has_percentage()
            || node.style.box_.min_height.has_percentage()
            || node.style.box_.max_height.has_percentage()
        {
            return true;
        }
        // An unchanged explicit block size shields its descendants from the
        // grid area's newly definite height; their percentage basis is local.
        if matches!(node.style.box_.height, CssLength::Px(height) if height.is_finite()) {
            // Out-of-flow descendants may use a containing block outside this
            // fixed-size box. Keep the conservative dependency check for them.
            let mut descendants: Vec<_> = node.children.iter().collect();
            let mut escapes_block = false;
            while let Some(descendant) = descendants.pop() {
                if descendant.used_display() == Display::None {
                    continue;
                }
                if matches!(
                    descendant.style.box_.position,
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

/// css-grid-1 §3, css-writing-modes-4 §6: a grid container's columns run in
/// its inline axis. This module sizes and places a physical grid (columns
/// along x), so a vertical container lays out as the transposed horizontal
/// grid: templates, gaps, placements, auto flow and `justify-*`/`align-*`
/// trade axes, and `vertical-rl` (block axis right to left) becomes
/// `direction: rtl`. Lines that run bottom to top (`direction: rtl`, or
/// `sideways-lr`) lay out top to bottom and are mirrored afterwards
/// (`mirror_inline_axis`). Physical sizes, edges and offsets need no mapping.
/// Subgrid descendants are transposed with it (`physicalize_subgrids`).
/// The transposed style is marked `transposed_grid`, so inline-size
/// containment keeps containing the physical height and `height:
/// min-content` sizes the physical rows under a min-content constraint
/// (`rows_under_min_content`).
fn transposes_axes(node: &WebCore) -> bool {
    node.style.text.writing_mode != WritingMode::HorizontalTB
        && matches!(node.used_display(), Display::Grid | Display::InlineGrid)
}

/// css-sizing-3 §3.2, css-grid-1 §12.5/§12.7.1: `height: min-content` on a
/// vertical grid is a min-content constraint on its inline axis, the rows of
/// the transposed layout: no track grows past its base size (free space is
/// zero) and flexible rows take a zero flex fraction. On a horizontal grid
/// it is a block size and behaves as `auto`.
fn rows_under_min_content(node: &WebCore, rbox: &ResolvedBox) -> bool {
    node.style.box_.transposed_grid && rbox.content_height.is_none()
        && matches!(node.style.box_.height, CssLength::MinContent)
}

/// Whether a vertical container's inline axis runs bottom to top.
fn inline_axis_runs_upward(style: &ComputedStyle) -> bool {
    (style.text.direction == Direction::RTL) != (style.text.writing_mode == WritingMode::SidewaysLR)
}

/// Mirror the laid-out grid items of a transposed container top to bottom
/// within its content box, for an inline axis that runs upward.
fn mirror_inline_axis(node: &mut WebCore) {
    let content = node.layout.content_rect;
    let border = node.layout.border_rect;
    if let Some(area) = node.layout.rare_geometry.as_mut().and_then(|rare| rare.grid_area.as_mut()) {
        area.y = 2.0 * content.y + content.h - (border.y + area.y) - area.h - border.y;
    }
    if let Some(rules) = node.layout.rare_geometry.as_mut().and_then(|rare| rare.gap_rules.as_mut()) {
        for segment in rules.rects.iter_mut().flatten() {
            segment.rect.y = content.h - segment.rect.bottom();
        }
    }
    for path in collect_grid_children(node) {
        let child = grid_child_mut(node, &path);
        if child.used_display() == Display::None { continue; }
        // Mirror the border box: `transpose_axes` swapped the item's
        // top/bottom margins for the downward layout, so each margin lands
        // back on its own physical side (the margin box follows).
        let border = child.layout.border_rect;
        let margin = child.layout.margin_rect;
        let top = 2.0 * content.y + content.h - border.y - border.h;
        shift_rects(child, 0.0, top - border.y);
        let laid_out_bottom = (margin.y + margin.h) - (border.y + border.h);
        child.layout.margin_rect.y = top - laid_out_bottom;
        // The items of a subgrid in these rows flip with them.
        if child.style.layout.subgrid_rows && is_subgrid_container(child) { mirror_inline_axis(child); }
    }
}

fn transpose_container_style(style: &mut ComputedStyle) {
    // `left` is line-left: the top of vertical lines, whose start a mirrored
    // grid lays out at the top before flipping.
    let left_is_end = style.text.direction == Direction::RTL;
    let rare = style.rare_mut();
    std::mem::swap(&mut rare.grid_template_columns, &mut rare.grid_template_rows);
    std::mem::swap(&mut rare.grid_auto_columns_tail, &mut rare.grid_auto_rows_tail);
    std::mem::swap(&mut rare.auto_repeat_columns, &mut rare.auto_repeat_rows);
    std::mem::swap(&mut rare.auto_fit_columns, &mut rare.auto_fit_rows);
    if let Some(names) = rare.auto_repeat_line_names.as_mut() { names.swap(0, 1); }
    rare.subgrid_auto_fill.swap(0, 1);
    let areas = &rare.grid_template_areas;
    if !areas.is_empty() {
        let width = areas.iter().map(Vec::len).max().unwrap_or(0);
        let transposed = (0..width).map(|column| areas.iter()
            .map(|row| row.get(column).cloned().unwrap_or_else(|| ".".to_owned())).collect()).collect();
        rare.grid_template_areas = transposed;
    }
    let layout = &mut *style.layout;
    std::mem::swap(&mut layout.column_gap, &mut layout.row_gap);
    std::mem::swap(&mut layout.grid_auto_columns, &mut layout.grid_auto_rows);
    std::mem::swap(&mut layout.grid_col_line_names, &mut layout.grid_row_line_names);
    std::mem::swap(&mut layout.subgrid_columns, &mut layout.subgrid_rows);
    layout.grid_auto_flow = match layout.grid_auto_flow {
        GridAutoFlow::Row => GridAutoFlow::Column, GridAutoFlow::Column => GridAutoFlow::Row,
        GridAutoFlow::RowDense => GridAutoFlow::ColumnDense, GridAutoFlow::ColumnDense => GridAutoFlow::RowDense,
    };
    // The transposed box's width is the physical height.
    if let Some(ratio) = style.box_.aspect_ratio.filter(|ratio| *ratio > 0.0) {
        style.box_.aspect_ratio = Some(1.0 / ratio);
    }
    let rtl = matches!(style.text.writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    style.box_.transposed_grid = true;
    let text = &mut *style.text;
    text.writing_mode = WritingMode::HorizontalTB;
    text.direction = if rtl { Direction::RTL } else { Direction::LTR };
    // The container's own self alignment belongs to its parent's axes.
    crate::css::box_alignment::transpose_axes_of(style, left_is_end, true, false);
}

fn transpose_item_style(style: &mut ComputedStyle, left_is_end: bool) {
    if let Some(slots) = style.rare_mut().grid_placement.as_mut() {
        slots.swap(0, 1);
        slots.swap(2, 3);
    }
    let layout = &mut *style.layout;
    std::mem::swap(&mut layout.grid_row_start, &mut layout.grid_column_start);
    std::mem::swap(&mut layout.grid_row_end, &mut layout.grid_column_end);
    std::mem::swap(&mut layout.grid_row_start_name, &mut layout.grid_column_start_name);
    std::mem::swap(&mut layout.grid_row_end_name, &mut layout.grid_column_end_name);
    // An item's own `*-content` and `*-items` follow its own axes.
    crate::css::box_alignment::transpose_axes_of(style, left_is_end, false, true);
}

type SavedAxes = (std::sync::Arc<ComputedStyle>, Vec<(Vec<usize>, std::sync::Arc<ComputedStyle>)>);

/// Transpose `node` and its grid items in place; the returned styles restore
/// them (`restore_axes`).
fn transpose_axes(node: &mut WebCore) -> SavedAxes {
    let saved = node.style.clone();
    let left_is_end = node.style.text.direction == Direction::RTL;
    // An upward inline axis is laid out top to bottom, then mirrored
    // (`mirror_inline_axis`), which would carry each item's physical
    // top/bottom margins and insets to the opposite side: swap them first
    // (WPT `alignment/grid-item-auto-margins-alignment-vertical-lr`: with
    // `direction: rtl`, `margin-top: auto` keeps the item at the bottom;
    // an abspos item's `top`/`bottom` insets likewise).
    let upward = inline_axis_runs_upward(&node.style);
    transpose_container_style(std::sync::Arc::make_mut(&mut node.style));
    let items = collect_grid_children(node).into_iter().map(|path| {
        let child = grid_child_mut(node, &path);
        let style = child.style.clone();
        if !child.is_text_node() {
            let own = std::sync::Arc::make_mut(&mut child.style);
            transpose_item_style(own, left_is_end);
            if upward { swap_block_edges(own); }
        }
        (path, style)
    }).collect();
    (saved, items)
}

/// Swap an item's top/bottom margins (and an abspos item's insets) for a
/// layout that is mirrored top to bottom afterwards.
fn swap_block_edges(style: &mut ComputedStyle) {
    let spacing = &mut *style.spacing;
    std::mem::swap(&mut spacing.margin_top, &mut spacing.margin_bottom);
    if matches!(style.box_.position, Position::Absolute | Position::Fixed) {
        let box_ = &mut *style.box_;
        std::mem::swap(&mut box_.top, &mut box_.bottom);
    }
}

fn restore_axes(node: &mut WebCore, (style, items): SavedAxes) {
    node.style = style;
    for (path, style) in items { grid_child_mut(node, &path).style = style; }
}

#[derive(Clone, Copy, Default)]
struct SubgridRowDirections {
    /// The child and the row axis it subgrids have opposite directions.
    reversed: bool,
    /// The parent's row order is bottom to top in physical coordinates.
    parent_upward: bool,
}

impl SubgridRowDirections {
    fn edges_in_parent(self, rbox: &ResolvedBox) -> (f32, f32) {
        // Borders and padding stay physical when the parent's layout is
        // mirrored. Margins keep the existing `swap_block_edges` handling.
        let (start_border, end_border, start_padding, end_padding) = if self.parent_upward {
            (rbox.border_bottom, rbox.border_top, rbox.padding_bottom, rbox.padding_top)
        } else { (rbox.border_top, rbox.border_bottom, rbox.padding_top, rbox.padding_bottom) };
        (rbox.margin_top + start_border + start_padding, rbox.margin_bottom + end_border + end_padding)
    }
}

thread_local! {
    static SUBGRID_ROW_DIRECTIONS: std::cell::RefCell<std::collections::HashMap<u32, SubgridRowDirections>> = Default::default();
}

fn subgrid_row_directions(id: u32) -> SubgridRowDirections {
    SUBGRID_ROW_DIRECTIONS.with(|directions| directions.borrow().get(&id).copied().unwrap_or_default())
}

fn is_subgrid_container(node: &WebCore) -> bool {
    (node.style.layout.subgrid_columns || node.style.layout.subgrid_rows)
        && matches!(node.used_display(), Display::Grid | Display::InlineGrid)
}

/// Whether `node`'s subgrids need `physicalize_subgrids`: one is vertical,
/// or `node` mirrors its rows (`transposes`, upward inline axis).
fn needs_physical_subgrids(node: &WebCore, transposes: bool) -> bool {
    if transposes && inline_axis_runs_upward(&node.style) {
        collect_grid_children(node).iter().any(|path| is_subgrid_container(grid_child_ref(node, path)))
    } else { has_vertical_subgrid(node) }
}

/// Whether a subgrid among `node`'s grid items, or theirs, is vertical.
fn has_vertical_subgrid(node: &WebCore) -> bool {
    collect_grid_children(node).iter().any(|path| {
        let child = grid_child_ref(node, path);
        !child.is_text_node() && is_subgrid_container(child)
            && (child.style.text.writing_mode != WritingMode::HorizontalTB || has_vertical_subgrid(child))
    })
}

/// css-grid-2 §9: a subgrid's axes match its parent's physically, so an
/// orthogonal subgrid's columns adopt the parent's rows. Grids lay out on
/// physical axes (a vertical root by `transpose_axes`), so every vertical
/// subgrid below `node` is transposed the same way: its template, gaps,
/// line names and `subgrid` axes, and its items' placements and self
/// alignment. Its own self alignment stays in its parent's axes. A
/// `vertical-rl` subgrid's columns then run right to left. Rows whose
/// final direction is bottom to top (a vertical inline axis running upward)
/// are laid out top to bottom and mirrored: a grid mirrors the items of
/// its row subgrids with its own (`mirror_inline_axis`), so a subgrid
/// mirrors itself only when its rows' direction differs
/// from that of the rows it subgrids, or of its parent's frame when they
/// are its own. `parent_upward` is whether `node`'s rows end up bottom to
/// top. The replaced styles are pushed to `saved`, keyed by their path
/// from the outermost `node` (`restore_subgrids`, which also unmarks them).
fn physicalize_subgrids(node: &mut WebCore, prefix: &mut Vec<usize>, parent_upward: bool,
    saved: &mut Vec<(Vec<usize>, std::sync::Arc<ComputedStyle>)>) {
    for path in collect_grid_children(node) {
        let child = grid_child_mut(node, &path);
        if child.is_text_node() || !is_subgrid_container(child) { continue; }
        let depth = prefix.len();
        prefix.extend_from_slice(&path);
        saved.push((prefix.clone(), child.style.clone()));
        let vertical = child.style.text.writing_mode != WritingMode::HorizontalTB;
        let upward = vertical && inline_axis_runs_upward(&child.style);
        if vertical {
            transpose_container_style(std::sync::Arc::make_mut(&mut child.style));
        }
        let subgrids_upward_rows = child.style.layout.subgrid_rows && parent_upward;
        let mirrored = upward != subgrids_upward_rows;
        let id = child.node_id;
        SUBGRID_ROW_DIRECTIONS.with(|directions| {
            let mut directions = directions.borrow_mut();
            if mirrored || subgrids_upward_rows {
                directions.insert(id, SubgridRowDirections { reversed: mirrored, parent_upward: subgrids_upward_rows });
            } else {
                directions.remove(&id);
            }
        });
        if vertical || mirrored {
            let left_is_end = saved.last().is_some_and(|(_, style)| style.text.direction == Direction::RTL);
            for item in collect_grid_children(child) {
                let grandchild = grid_child_mut(child, &item);
                if grandchild.is_text_node() { continue; }
                let mut full = prefix.clone();
                full.extend_from_slice(&item);
                saved.push((full, grandchild.style.clone()));
                let own = std::sync::Arc::make_mut(&mut grandchild.style);
                if vertical { transpose_item_style(own, left_is_end); }
                // `mirror_inline_axis` flips the border box (see `transpose_axes`).
                if mirrored { swap_block_edges(own); }
            }
        }
        physicalize_subgrids(child, prefix, upward, saved);
        prefix.truncate(depth);
    }
}

fn restore_subgrids(node: &mut WebCore, saved: Vec<(Vec<usize>, std::sync::Arc<ComputedStyle>)>) {
    SUBGRID_ROW_DIRECTIONS.with(|directions| {
        let mut directions = directions.borrow_mut();
        for (path, _) in &saved { directions.remove(&grid_child_ref(node, path).node_id); }
    });
    for (path, style) in saved.into_iter().rev() { grid_child_mut(node, &path).style = style; }
}

/// Whether `style`'s start side in the physical x (`x`) or y axis is the
/// right or bottom edge.
fn start_side_is_far(style: &ComputedStyle, x: bool) -> bool {
    let rtl = style.text.direction == Direction::RTL;
    match style.text.writing_mode {
        WritingMode::HorizontalTB => x && rtl,
        WritingMode::VerticalLR => !x && rtl,
        WritingMode::VerticalRL | WritingMode::SidewaysRL => x || rtl,
        WritingMode::SidewaysLR => !x && !rtl,
    }
}

/// css-align-3 §5.1: `self-start`/`self-end` name the item's own start and
/// end sides. Resolve them to the container's `start`/`end` in each axis
/// (opposite when the item's start side is the container's end side) before
/// layout; the returned styles restore the items.
#[inline(never)] // stack: its style/node copies stay out of the recursive frames
fn resolve_self_edges(node: &mut WebCore) -> Vec<(Vec<usize>, std::sync::Arc<ComputedStyle>)> {
    use crate::css::box_alignment::{AlignmentProperty, is_self_edge, resolve_self_edge};
    let container = node.style.clone();
    let horizontal = container.text.writing_mode == WritingMode::HorizontalTB;
    // The physical axis of the container's inline (justify) and block axis.
    let axes = [(AlignmentProperty::JustifySelf, horizontal), (AlignmentProperty::AlignSelf, !horizontal)];
    let mut saved = Vec::new();
    let container_edges = is_self_edge(&container, AlignmentProperty::JustifyItems)
        || is_self_edge(&container, AlignmentProperty::AlignItems);
    for path in collect_grid_children(node) {
        let child = grid_child_mut(node, &path);
        if child.is_text_node() || !container_edges && !is_self_edge(&child.style, AlignmentProperty::JustifySelf)
            && !is_self_edge(&child.style, AlignmentProperty::AlignSelf) { continue; }
        let original = child.style.clone();
        let mut changed = false;
        for (property, x) in axes {
            let flip = start_side_is_far(&original, x) != start_side_is_far(&container, x);
            let mut probe = (*child.style).clone();
            if resolve_self_edge(&mut probe, &container, property, flip) {
                child.style = std::sync::Arc::new(probe);
                changed = true;
            }
        }
        if changed { saved.push((path, original)); }
    }
    saved
}

pub fn layout_grid(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    if node.style.box_.grid_lanes { return grid_lanes::layout(engine, node, rbox, c); }
    let self_edges = resolve_self_edges(node);
    let mut gutters = scrollbar_gutters(engine, node, false);
    let mut height = layout_grid_in_gutters(engine, node, rbox, c, gutters);
    // A definite-height `overflow-x: auto` grid that overflows horizontally
    // lays its rows out above the bar, which takes its space from the
    // content box (css-overflow-3 §3; WPT `grid-model/grid-areas-
    // overflowing-grid-container-005`: a `100%` row stays clear of the bar,
    // so the grid area adds no vertical overflow; Chrome 154).
    if node.used_overflow().0 == Overflow::Auto && gutters[2] == 0.0 && rbox.content_height.is_some()
        && node.style.text.writing_mode == WritingMode::HorizontalTB
    {
        let bar = crate::layout::horizontal_scrollbar_reservation(engine, node, node.layout.scroll_width,
            node.layout.content_rect.w - gutters[0] - gutters[1]);
        if bar > 0.0 {
            gutters[2] = bar;
            height = layout_grid_in_gutters(engine, node, rbox, c, gutters);
        }
    }
    // An `overflow-y: auto` grid whose tracks overflow is laid out again
    // beside its vertical bar, as `block::layout_block_with_fc` and
    // `flex::layout_flex` do.
    if crate::layout::needs_auto_scrollbar_measurement(engine, node)
        && node.style.text.writing_mode == WritingMode::HorizontalTB
        && node.layout.scroll_height > node.vertical_overflow_threshold() + 0.5
    {
        let [left, right, _] = scrollbar_gutters(engine, node, true);
        height = layout_grid_in_gutters(engine, node, rbox, c, [left, right, gutters[2]]);
    }
    for (path, style) in self_edges { grid_child_mut(node, &path).style = style; }
    height
}

fn layout_grid_in_gutters(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    gutters: [f32; 3],
) -> f32 {
    if gutters == [0.0; 3] { layout_grid_axes(engine, node, rbox, c) } else {
        // css-overflow-3 §3, css-overflow-4 §scrollbar-gutter: an
        // always-present scrollbar (and a `stable` gutter) sits between the
        // border and the padding edge, so the grid lays its tracks out in
        // the space that remains (WPT `subgrid/scrollbar-gutter-001`: an
        // `overflow: scroll` grid item's 75px box keeps its 50px item clear
        // of the bars). Laid out as extra padding, then handed back to the
        // content box, as a block's gutter is.
        let [left, right, bottom] = gutters;
        let mut inner = *rbox;
        inner.padding_left += left;
        inner.padding_right += right;
        inner.padding_bottom += bottom;
        inner.content_width = inner.content_width.map(|w| (w - left - right).max(0.0));
        inner.content_height = inner.content_height.map(|h| (h - bottom).max(0.0));
        let height = layout_grid_axes(engine, node, &inner, c);
        let content = &mut node.layout.content_rect;
        content.x -= left;
        content.w += left + right;
        content.h += bottom;
        node.layout.resolved_pad_left -= left;
        node.layout.resolved_pad_right -= right;
        node.layout.resolved_pad_bottom -= bottom;
        node.layout.resolved_content_width += left + right;
        height
    }
}

/// The scrollbar gutters of a grid scroll container: left and right
/// (`overflow-y: scroll`, `scrollbar-gutter: stable`, or an `auto` bar
/// known to show) and the bottom bar of `overflow-x: scroll`. An `auto`
/// horizontal bar is not reserved.
fn scrollbar_gutters(engine: &LayoutEngine, node: &WebCore, auto_present: bool) -> [f32; 3] {
    if !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
        || matches!(node.used_overflow().0, Overflow::Visible | Overflow::Clip)
            && matches!(node.used_overflow().1, Overflow::Visible | Overflow::Clip)
    {
        return [0.0; 3];
    }
    let (left, right) = crate::layout::vertical_scrollbar_gutters(engine, node, auto_present);
    let bottom = crate::layout::horizontal_scrollbar_reservation(engine, node, 0.0, 0.0);
    [left, right, bottom]
}

#[inline]
fn layout_grid_axes(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    let transposes = transposes_axes(node);
    if !needs_physical_subgrids(node, transposes) { return layout_grid_transposed(engine, node, rbox, c); }
    layout_grid_physical_subgrids(engine, node, rbox, c, transposes)
}

/// `layout_grid_axes` with its subgrids made physical first, in a frame of
/// its own (`crate::stack_frames`).
#[inline(never)]
fn layout_grid_physical_subgrids(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    transposes: bool,
) -> f32 {
    let mut saved = Vec::new();
    physicalize_subgrids(node, &mut Vec::new(), transposes && inline_axis_runs_upward(&node.style), &mut saved);
    let height = layout_grid_transposed(engine, node, rbox, c);
    restore_subgrids(node, saved);
    height
}

#[inline]
fn layout_grid_transposed(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    if !transposes_axes(node) { return layout_grid_physical(engine, node, rbox, c).0; }
    layout_grid_vertical(engine, node, rbox, c)
}

/// `layout_grid_transposed` of a vertical grid, laid out transposed. Its
/// own frame keeps the horizontal path's recursion lean (`crate::stack_frames`).
#[inline(never)]
fn layout_grid_vertical(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    let upward = inline_axis_runs_upward(&node.style);
    let saved = transpose_axes(node);
    // An auto physical width is the vertical grid's block size: its content,
    // not the containing block's width (css-writing-modes-4 §7.3).
    let mut rbox = *rbox;
    let mut derived_width = None;
    let auto_width = rbox.content_width.is_none() && node.style.box_.width.is_auto();
    if auto_width
        && let Some(sizes) = intrinsic_column_sizes_physical(engine, node, c.parent_font_px, c.root_font_px)
            .map(|sizes| column_baseline_shims(engine, node, sizes, c.parent_font_px, c.root_font_px))
    {
        rbox.content_width = Some(sizes.max_content);
        derived_width = rbox.content_width;
    }
    let (mut height, columns) = layout_grid_physical(engine, node, &rbox, c);
    // Without an intrinsic size (an item's percentage block size defers to
    // the final layout), the block size is still the tracks' total, not the
    // containing block's width the pass above filled (WPT `grid-row-axis-
    // self-baseline-synthesized-003`: a vertical-rl `100px 200px` grid
    // holding a `height: 50%` item is 300px wide, its rows at the right).
    if auto_width && derived_width.is_none()
        && let Some(tracks) = node.layout.rare_geometry.as_ref().and_then(|rare| rare.grid_tracks.as_ref())
    {
        let sizes = &tracks[1].sizes;
        let gap = engine.res_len(&node.style.layout.column_gap, c.parent_font_px, 0.0, c.root_font_px).max(0.0);
        let total = sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32;
        let used = (c.available_width - rbox.h_space()).max(0.0);
        if !sizes.is_empty() && (total - used).abs() > 0.01 {
            rbox.content_width = Some(total);
            height = layout_grid_physical(engine, node, &rbox, c).0;
        }
    }
    // The intrinsic block size above could not see the rows' sizes; when
    // the re-resolved columns need more, the block size is their total
    // (`grid-items-percentage-{margins,paddings}-vertical-rl-002`).
    if let (Some(width), Some(columns)) = (derived_width, columns)
        && columns > width + 0.01
    {
        rbox.content_width = Some(columns);
        height = layout_grid_physical(engine, node, &rbox, c).0;
    }
    if upward { mirror_inline_axis(node); }
    restore_axes(node, saved);
    retarget_descendant_grid_areas(node, upward);
    height
}

/// The grid container's content box before auto margins: the used content
/// width (intrinsic keywords and `min/max-width` applied) and the content
/// height clamped by its limits, which are returned too.
fn grid_content_box(
    engine: &LayoutEngine,
    node: &WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> (ResolvedBox, (f32, f32)) {
    let containing_w = c.available_width;
    let (font_px, root_font_px) = (c.parent_font_px, c.root_font_px);
    let mut content_w = match rbox.content_width {
        Some(w) => w,
        None => (containing_w - rbox.h_space()).max(0.0),
    };
    if let Some(kind) = node.style.box_.width.intrinsic().filter(|_| rbox.content_width.is_none()) {
        content_w = engine.intrinsic_width(&kind, node, content_w, font_px, root_font_px, containing_w);
    }
    // css-values-5 §6.2: an `auto`/`stretch` basis is the fill width above.
    if rbox.content_width.is_none() && let CssLength::CalcSize(value) = &node.style.box_.width
        && value.intrinsic_basis().is_none() {
        content_w = super::calc_size_through(engine, &node.style.box_.width, &node.style, content_w,
            rbox.inner_h_space(), containing_w, font_px, root_font_px);
    }
    let mut resolved_box = *rbox;
    let height_limits = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px);
    if let Some(height) = resolved_box.content_height {
        resolved_box.content_height = Some(height.clamp(height_limits.0, height_limits.1));
    }
    resolved_box.content_width = Some(content_w);
    engine.clamp_resolved_content_width(&mut resolved_box, node, containing_w, font_px, root_font_px);
    (resolved_box, height_limits)
}

/// Space an `auto-fill`/`auto-fit` repetition count is computed against
/// (css-grid-1 §7.2.3.2).
#[derive(Clone, Copy, Debug, PartialEq)]
enum RepeatSpace {
    /// A definite size, or else a definite maximum (floored by the minimum):
    /// the most repetitions that do not overflow it.
    Fit(f32),
    /// Only a definite minimum: the fewest repetitions that reach it.
    Reach(f32),
    /// Neither: the pattern repeats once.
    Once,
}

/// A track's size for counting repetitions: its maximum sizing function if
/// that is definite, else its minimum, floored by a definite minimum
/// (css-grid-1 §7.2.3.2; css-grid-2 floors `minmax(30px, 13px)` to 30px).
/// Intrinsic and flexible functions count as zero.
fn repeat_track_px(track: &GridTrackSize, basis: Option<f32>, font_px: f32, root_font_px: f32,
    lengths: GridTrackLengthContext) -> f32 {
    let breadth = |kind: GridTrackKind, value: f32, calc: Option<CssLength>| -> Option<f32> {
        match kind {
            GridTrackKind::Fixed => Some(value),
            GridTrackKind::Percent => basis.map(|basis| value / 100.0 * basis),
            GridTrackKind::Calc => calc.filter(|len| basis.is_some() || !len.has_percentage())
                .map(|len| lengths.resolve(&len, font_px, basis.unwrap_or(0.0), root_font_px)),
            _ => None,
        }
    };
    let px = if track.kind == GridTrackKind::MinMax {
        let min = breadth(track.min_kind, track.min_value, track.min_calc_length.clone());
        let max = breadth(track.max_kind, track.max_value, track.max_calc_length.clone());
        match (min, max) {
            (Some(min), Some(max)) => min.max(max),
            (min, max) => max.or(min).unwrap_or(0.0),
        }
    } else {
        breadth(track.kind, track.value, track.calc_length.clone()).unwrap_or(0.0)
    };
    px.max(0.0)
}

/// How many times an auto-repeat `pattern` repeats beside the axis's other
/// `tracks` (the placeholder among them is skipped), with `gap` between
/// tracks (css-grid-1 §7.2.3.2).
fn auto_repeat_repetitions(tracks: &[GridTrackSize], pattern: &[GridTrackSize], space: RepeatSpace,
    gap: f32, font_px: f32, root_font_px: f32, lengths: GridTrackLengthContext) -> usize {
    #[cfg(test)]
    GRID_REPEAT_COUNT_RESOLUTIONS.with(|calls| calls.set(calls.get() + 1));
    // css-grid-3 §3.1.1 intrinsic repetitions are defined for grid lanes
    // (`grid_lanes` counts them itself); a grid repeats them once
    // (csswg-drafts#10915).
    if !pattern.iter().all(crate::css::grid_parse::fixed_size) { return 1; }
    let basis = match space { RepeatSpace::Fit(size) | RepeatSpace::Reach(size) => Some(size),
        RepeatSpace::Once => None };
    let size = |track| repeat_track_px(track, basis, font_px, root_font_px, lengths);
    let others: Vec<&GridTrackSize> = tracks.iter().filter(|track| !is_auto_repeat_marker(track)).collect();
    let fixed = others.iter().map(|track| size(track)).sum::<f32>()
        + gap * others.len().saturating_sub(1) as f32;
    // Each repetition adds its tracks and as many gutters; at least 1px, so
    // zero-sized patterns stay bounded.
    let step = (pattern.iter().map(size).sum::<f32>() + gap * pattern.len() as f32).max(1.0);
    // The first repetition's tracks follow `others.len()` tracks: with no
    // other track there is one gutter fewer.
    let first_gutter = if others.is_empty() { -gap } else { 0.0 };
    let count = match space {
        RepeatSpace::Fit(size) => ((size - fixed - first_gutter) / step + 1e-3).floor(),
        RepeatSpace::Reach(size) => ((size - fixed - first_gutter) / step - 1e-3).ceil(),
        RepeatSpace::Once => 1.0,
    };
    // A UA may cap repetitions (css-grid-1 §7.2.3.2); keep 1000 tracks.
    let cap = (1000 / pattern.len().max(1)).max(1) as f32;
    count.clamp(1.0, cap) as usize
}

fn is_auto_repeat_marker(track: &GridTrackSize) -> bool {
    track.kind == GridTrackKind::Auto && track.value == -1.0
}

/// Replace one axis's auto-repeat placeholder by `count` repetitions of
/// `pattern`, shifting the line names after it and numbering the pattern's
/// own names in every repetition. Returns the repeated tracks' range.
fn expand_auto_repeat_axis(
    tracks: &mut Vec<GridTrackSize>,
    names: &mut std::collections::HashMap<String, Vec<usize>>,
    pattern: &[GridTrackSize],
    pattern_names: Option<&std::collections::HashMap<String, Vec<usize>>>,
    count: usize,
) -> Option<(u32, u32)> {
    let at = tracks.iter().position(is_auto_repeat_marker).unwrap_or(tracks.len());
    let len = pattern.len();
    let added = count * len;
    tracks.splice(at..(at + 1).min(tracks.len()),
        std::iter::repeat_n(pattern, count).flatten().cloned());
    for positions in names.values_mut() {
        for position in positions.iter_mut() {
            if *position > at { *position = *position + added - 1; }
        }
    }
    if let Some(pattern_names) = pattern_names {
        for (name, positions) in pattern_names {
            let output = names.entry(name.clone()).or_default();
            for repetition in 0..count {
                output.extend(positions.iter().map(|position| at + repetition * len + position));
            }
        }
    }
    for positions in names.values_mut() {
        positions.sort_unstable();
        positions.dedup();
    }
    Some((at as u32, (at + added) as u32))
}

/// Expand both axes' `auto-fill`/`auto-fit` repeats of `style` into
/// explicit tracks, counting columns against `spaces[0]` and rows against
/// `spaces[1]` (css-grid-1 §7.2.3.2).
fn expand_auto_repeats(
    engine: &LayoutEngine,
    style: &mut ComputedStyle,
    spaces: [RepeatSpace; 2],
    font_px: f32,
    root_font_px: f32,
) {
    let lengths = GridTrackLengthContext::from_engine(engine);
    let repeat_names = style.rare().auto_repeat_line_names.clone();
    for (axis, space) in spaces.into_iter().enumerate() {
        let rare = style.rare();
        let pattern = if axis == 0 { &rare.auto_repeat_columns } else { &rare.auto_repeat_rows };
        if pattern.is_empty() { continue; }
        let pattern = pattern.clone();
        let auto_fit = if axis == 0 { rare.auto_fit_columns } else { rare.auto_fit_rows };
        let gap_len = if axis == 0 { &style.layout.column_gap } else { &style.layout.row_gap };
        let gap = match space {
            RepeatSpace::Fit(size) | RepeatSpace::Reach(size) => engine.res_len(gap_len, font_px, size, root_font_px),
            RepeatSpace::Once => engine.res_len(gap_len, font_px, 0.0, root_font_px),
        }.max(0.0);
        let tracks = if axis == 0 { &rare.grid_template_columns } else { &rare.grid_template_rows };
        let count = auto_repeat_repetitions(tracks, &pattern, space, gap, font_px, root_font_px, lengths);
        let mut tracks = tracks.clone();
        let names = if axis == 0 { &mut style.layout.grid_col_line_names } else { &mut style.layout.grid_row_line_names };
        let range = expand_auto_repeat_axis(&mut tracks, names, &pattern,
            repeat_names.as_ref().map(|names| &names[axis]), count);
        let rare = style.rare_mut();
        if axis == 0 {
            rare.grid_template_columns = tracks;
            rare.auto_repeat_columns = Vec::new();
        } else {
            rare.grid_template_rows = tracks;
            rare.auto_repeat_rows = Vec::new();
        }
        rare.auto_fit_ranges[axis] = range.filter(|_| auto_fit);
    }
    style.rare_mut().auto_repeat_line_names = None;
}

/// Repetition spaces while laying out: columns count against the used
/// content width; rows against a definite height, else the height
/// `aspect-ratio` transfers from the used width (clamped by the limits;
/// css-sizing-4 §5.1), else `max-height` (floored by `min-height`), else
/// `min-height`. (WPT grid-lanes `track-sizing/auto-repeat/row-auto-repeat-
/// 003`: a 1/1 box 60px wide from its `min-height: 60px` holds one 50px
/// row, not the two that would reach the minimum; Chrome 154.)
fn layout_repeat_spaces(style: &ComputedStyle, content_box: &ResolvedBox, height_limits: (f32, f32))
    -> [RepeatSpace; 2]
{
    let content_w = content_box.content_width.unwrap_or(0.0);
    let transferred = (style.box_.height.is_auto() && content_box.content_width.is_some())
        .then(|| ratio_content_height(style, content_box, content_w)).flatten();
    let rows = match (content_box.content_height, transferred) {
        (Some(height), _) => RepeatSpace::Fit(height),
        (None, Some(height)) => RepeatSpace::Fit(height.clamp(height_limits.0, height_limits.1.max(height_limits.0))),
        (None, None) if height_limits.1.is_finite() => RepeatSpace::Fit(height_limits.1.max(height_limits.0)),
        (None, None) if height_limits.0 > 0.0 => RepeatSpace::Reach(height_limits.0),
        (None, None) => RepeatSpace::Once,
    };
    [RepeatSpace::Fit(content_w), rows]
}

thread_local! {
    /// The containing-block width of the grid whose own intrinsic width is
    /// being measured (`width: min-content` and friends), by node id, so its
    /// percentage `min-width`/`max-width` can bound auto repetitions.
    static REPEAT_PERCENTAGE_BASIS: std::cell::Cell<Option<(u32, f32)>> = const { std::cell::Cell::new(None) };
}

/// Restores the previous basis when an intrinsic measurement ends.
pub(crate) struct RepeatPercentageBasis(Option<(u32, f32)>);

impl Drop for RepeatPercentageBasis {
    fn drop(&mut self) { REPEAT_PERCENTAGE_BASIS.with(|basis| basis.set(self.0)); }
}

/// css-grid-1 §7.2.3.2 counts repetitions against a definite size or maximum.
/// A percentage `max-width` is definite while the grid's own intrinsic width
/// is measured against a known containing block (WPT `grid-definition/
/// grid-auto-repeat-max-size-002`: `width: min-content; max-width: 50%` of
/// 600px gives three 100px columns; Chrome 154 agrees).
/// Whether a percentage repeat basis is set: an input of grid intrinsic sizes
/// the per-pass intrinsic memo does not key, so it stands aside meanwhile.
pub(crate) fn repeat_percentage_basis_active() -> bool {
    REPEAT_PERCENTAGE_BASIS.with(|basis| basis.get().is_some())
}

pub(crate) fn enter_repeat_percentage_basis(node: &WebCore, containing_w: f32) -> Option<RepeatPercentageBasis> {
    let b = &node.style.box_;
    (matches!(node.used_display(), Display::Grid | Display::InlineGrid) && node.node_id != 0
        && containing_w.is_finite() && containing_w > 0.0
        && !node.style.rare().auto_repeat_columns.is_empty()
        && (b.min_width.has_percentage() || b.max_width.has_percentage()))
        .then(|| RepeatPercentageBasis(REPEAT_PERCENTAGE_BASIS.with(|basis|
            basis.replace(Some((node.node_id, containing_w))))))
}

/// Repetition spaces while measuring intrinsic sizes, when no containing
/// block is known: a definite length `width`/`height` (clamped by its
/// min/max), else a definite maximum floored by the minimum, else a definite
/// minimum to reach, else one repetition. Percentages count as indefinite.
fn intrinsic_repeat_spaces(engine: &LayoutEngine, node: &WebCore, font_px: f32, root_font_px: f32)
    -> [RepeatSpace; 2]
{
    let style = &node.style;
    let edges = engine.res_box(style, font_px, 0.0, root_font_px);
    let border_box = style.box_.box_sizing == BoxSizing::BorderBox;
    let width_basis = REPEAT_PERCENTAGE_BASIS.with(|basis| basis.get())
        .filter(|(id, _)| *id == node.node_id).map(|(_, width)| width);
    let length_in = |len: &CssLength, edges: f32, basis: Option<f32>|
        (!len.is_auto() && !len.is_none() && (!len.has_percentage() || basis.is_some())
        && len.intrinsic().is_none() && !matches!(len, CssLength::Stretch | CssLength::Content))
        .then(|| (engine.res_len(len, font_px, basis.unwrap_or(0.0), root_font_px)
            - if border_box { edges } else { 0.0 }).max(0.0));
    let length = |len: &CssLength, edges: f32| length_in(len, edges, None);
    let space = |size: &CssLength, min: &CssLength, max: &CssLength, edges: f32| {
        let (min, max) = (length(min, edges), length(max, edges));
        if let Some(size) = length(size, edges) {
            RepeatSpace::Fit(size.min(max.unwrap_or(f32::INFINITY)).max(min.unwrap_or(0.0)))
        } else if let Some(max) = max {
            RepeatSpace::Fit(max.max(min.unwrap_or(0.0)))
        } else if let Some(min) = min.filter(|min| *min > 0.0) {
            RepeatSpace::Reach(min)
        } else {
            RepeatSpace::Once
        }
    };
    let b = &style.box_;
    let columns = if width_basis.is_some() && length(&b.width, edges.inner_h_space()).is_none() {
        let (min, max) = (length_in(&b.min_width, edges.inner_h_space(), width_basis),
            length_in(&b.max_width, edges.inner_h_space(), width_basis));
        match (max, min) {
            (Some(max), min) => RepeatSpace::Fit(max.max(min.unwrap_or(0.0))),
            (None, Some(min)) if min > 0.0 => RepeatSpace::Reach(min),
            _ => RepeatSpace::Once,
        }
    } else { space(&b.width, &b.min_width, &b.max_width, edges.inner_h_space()) };
    let rows = space(&b.height, &b.min_height, &b.max_height, edges.inner_v_space());
    // css-sizing-4 §5.1: with an auto width, `aspect-ratio` transfers the
    // block-axis size and limits to the inline axis (WPT `grid-definition/
    // grid-auto-repeat-aspect-ratio-001`: `min-height: 60px` at 1/1 makes
    // two 50px columns).
    let columns = match (columns, b.aspect_ratio.filter(|ratio| *ratio > 0.0 && b.width.is_auto())) {
        (RepeatSpace::Once, Some(ratio)) => {
            let border_box = style.box_.box_sizing == BoxSizing::BorderBox;
            // The ratio applies to the content box unless `box-sizing` says otherwise.
            let (h_edges, v_edges) = (edges.inner_h_space(), edges.inner_v_space());
            let transfer = |size: f32| if border_box {
                ((size + v_edges) * ratio - h_edges).max(0.0)
            } else { size * ratio };
            match rows {
                RepeatSpace::Fit(size) => RepeatSpace::Fit(transfer(size)),
                RepeatSpace::Reach(size) => RepeatSpace::Reach(transfer(size)),
                RepeatSpace::Once => RepeatSpace::Once,
            }
        }
        (columns, _) => columns,
    };
    [columns, rows]
}

/// Whether an item's column contribution depends on the row sizes: an
/// orthogonal item (its lines wrap in the row's height), a percentage
/// height, percentage margins and padding of a vertical grid's items (they
/// refer to the physical row, the area's inline size), or a stretched
/// `auto`-height item holding a percentage-height box that shapes its width
/// (WPT `grid-item-inline-contribution-003/005`: a `height: 100%` canvas in
/// a stretched item of a 100px auto row widens its auto column to 100px).
fn columns_depend_on_rows(engine: &LayoutEngine, node: &WebCore) -> bool {
    let style = &node.style;
    if style.layout.subgrid_columns || style.layout.subgrid_rows { return false; }
    let mut items = Vec::new();
    for path in collect_grid_children(node) {
        let child = grid_child_ref(node, &path);
        if child.is_text_node() || matches!(child.style.box_.position, Position::Absolute | Position::Fixed) { continue; }
        let s = &child.style;
        if s.layout.subgrid_columns || s.layout.subgrid_rows { return false; }
        let spacing = &s.spacing;
        if s.text.writing_mode != style.text.writing_mode
            || s.box_.height.has_percentage()
            || s.box_parent_writing_mode != WritingMode::HorizontalTB
                && [&spacing.margin_left, &spacing.margin_right, &spacing.margin_top, &spacing.margin_bottom,
                    &spacing.padding_left, &spacing.padding_right, &spacing.padding_top, &spacing.padding_bottom]
                    .iter().any(|length| length.has_percentage())
        {
            return true;
        }
        if s.box_.height.is_auto() && !s.spacing.margin_top.is_auto() && !s.spacing.margin_bottom.is_auto()
            && effective_align_self_grid(child, style.layout.align_items) == AlignItems::Stretch
        {
            items.push(child);
        }
    }
    items.into_iter().any(|child| percentage_heights_shape_width(engine, node, child))
}

/// css-grid-1 §12.1 step 3: when column contributions depend on the row
/// sizes, the columns are re-resolved once with the rows of the first pass
/// as definite sizes (WPT `grid-items/grid-item-inline-contribution-*`,
/// `grid-items-percentage-{margins,paddings}-vertical-*-002`; Chrome 154).
/// Returns the height and, after a re-resolution, the columns' total size.
#[inline]
fn layout_grid_physical(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> (f32, Option<f32>) {
    if !columns_depend_on_rows(engine, node) || sized_rows_for(node).is_some() {
        return (layout_grid_physical_pass(engine, node, rbox, c), None);
    }
    layout_grid_physical_rerun(engine, node, rbox, c)
}

/// `layout_grid_physical` with the columns re-resolved against the first
/// pass's rows, in a frame of its own (`crate::stack_frames`).
#[inline(never)]
fn layout_grid_physical_rerun(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> (f32, Option<f32>) {
    let id = node.node_id;
    ROW_RERUN.with(|rerun| rerun.borrow_mut().capture.insert(id, None));
    let height = layout_grid_physical_pass(engine, node, rbox, c);
    let rows = ROW_RERUN.with(|rerun| rerun.borrow_mut().capture.remove(&id).flatten());
    let Some(rows) = rows else { return (height, None) };
    ROW_RERUN.with(|rerun| rerun.borrow_mut().sized.insert(id, std::rc::Rc::new(rows)));
    let height = layout_grid_physical_pass(engine, node, rbox, c);
    let columns = ROW_RERUN.with(|rerun| {
        let mut rerun = rerun.borrow_mut();
        rerun.sized.remove(&id);
        rerun.columns.remove(&id)
    });
    COLUMN_RERUN_PROBE.with(|probe| if let (Some((probe_id, _)), Some(total)) = (probe.get(), columns)
        && probe_id == id
    {
        probe.set(Some((id, total)));
    });
    (height, columns)
}

fn layout_grid_physical_pass(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    let rare = node.style.rare();
    if rare.auto_repeat_columns.is_empty() && rare.auto_repeat_rows.is_empty() {
        return layout_grid_tracks(engine, node, rbox, c);
    }
    let (content_box, height_limits) = grid_content_box(engine, node, rbox, c);
    let saved = node.style.clone();
    let spaces = layout_repeat_spaces(&node.style, &content_box, height_limits);
    expand_auto_repeats(engine, std::sync::Arc::make_mut(&mut node.style), spaces, c.parent_font_px, c.root_font_px);
    let height = layout_grid_tracks(engine, node, rbox, c);
    node.style = saved;
    height
}

/// css-sizing-4 §5.1: the content height an auto-height container takes
/// from `aspect-ratio` and its used content width.
fn ratio_content_height(style: &ComputedStyle, content_box: &ResolvedBox, content_w: f32) -> Option<f32> {
    style.box_.aspect_ratio.filter(|ratio| *ratio > 0.0).map(|ratio|
        if style.box_.box_sizing == BoxSizing::BorderBox {
            ((content_w + content_box.inner_h_space()) / ratio - content_box.inner_v_space()).max(0.0)
        } else { content_w / ratio })
}

fn layout_grid_tracks(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    let _profile = crate::profile::span(crate::profile::Phase::LayoutGrid);
    let _hot = crate::layout::perf::node_span("layout-grid", node.node_id);
    let track_lengths = GridTrackLengthContext::from_engine(engine);
    let sized_rows = sized_rows_for(node);
    unwrap_anonymous_children(node);
    refine_metric_placements(engine, node);
    // A streamed style can replace an earlier block/inline formatting context.
    // Grid items now own the text; the container's old lines must not paint too.
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.inline_input_key = 0;
    if let Some(rare) = node.layout.rare_geometry.as_mut() {
        rare.grid_baselines = None;
        rare.gap_rules = None;
    }

    let containing_w = c.available_width;
    let x = c.x;
    let y = c.y;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let rule_widths = engine.used_gap_rule_widths(&node.style, font_px, root_font_px);
    // The head's temporaries in a frame of their own (row 55).
    struct GridTrackHead {
        resolved_box: ResolvedBox,
        height_limits: (f32, f32),
        col_gap: f32,
        late_row_gap: bool,
        row_gap: f32,
        col_tracks: Vec<GridTrackSize>,
        row_tracks: Vec<GridTrackSize>,
    }
    let GridTrackHead { resolved_box, height_limits, col_gap, late_row_gap, row_gap, mut col_tracks, mut row_tracks }
        = own_frame(|| {
        let (mut resolved_box, height_limits) = grid_content_box(engine, node, rbox, c);
        let content_w = resolved_box.content_width.unwrap();
        if node.used_display() == Display::Grid
            && matches!(node.style.box_.float, Float::None)
            && !c.force_independent_formatting_context
            && c.forced_width.is_none()
        {
            let left_auto = node.style.spacing.margin_left.is_auto();
            let right_auto = node.style.spacing.margin_right.is_auto();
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
        let col_gap = engine.res_len(&node.style.layout.column_gap, font_px, content_w, root_font_px);
        // css-align-3 §8.1: a percentage gap resolves against the content box
        // in its own axis. With an indefinite height a percentage row gap is 0
        // while the rows are sized, then resolves against the resulting height
        // (`late_row_gap`), which it does not change (WPT
        // `grid-model/grid-gutters-as-percentage-001`).
        let late_row_gap = node.style.layout.row_gap.has_percentage() && rbox.content_height.is_none();
        let row_gap = engine.res_len(&node.style.layout.row_gap, font_px,
            rbox.content_height.unwrap_or(0.0), root_font_px).max(0.0);

        // Resolve column track sizes (pass gap for auto-fill/fit count)
        let col_gap_for_count =
            engine.res_len(&node.style.layout.column_gap, font_px, content_w, root_font_px);
        let col_tracks = resolve_track_sizes_with_gap(
            &node.style.rare().grid_template_columns,
            &node.style.rare().auto_repeat_columns,
            content_w,
            font_px,
            root_font_px,
            col_gap_for_count,
            track_lengths,
        );
        let row_tracks = node.style.rare().grid_template_rows.clone();
        GridTrackHead { resolved_box, height_limits, col_gap, late_row_gap, row_gap, col_tracks, row_tracks }
    });
    let content_w = resolved_box.content_width.unwrap();
    let rbox = &resolved_box;
    let content_x = x + rbox.margin_left + rbox.border_left + rbox.padding_left;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;

    let _query_container_scope =
        engine.enter_query_container(node, content_w, rbox.content_height, font_px, root_font_px);

    // Placement and column sizing, in a frame of its own (`crate::stack_frames`).
    // Its results live on the heap: the recursive frame keeps references.
    struct TrackPlan {
        item_indices: Vec<Vec<usize>>,
        n_items: usize,
        col_line_names: std::collections::HashMap<String, Vec<usize>>,
        row_line_names: std::collections::HashMap<String, Vec<usize>>,
        n_explicit_cols: usize,
        n_explicit_rows: usize,
        origins: [usize; 2],
        placements: Vec<(usize, usize, usize, usize)>,
        max_col: usize,
        collapsed: [Vec<usize>; 2],
        n_rows: usize,
        col_content_widths: Vec<f32>,
        col_min_widths: Vec<f32>,
        col_px: Vec<f32>,
        n_cols_actual: usize,
        is_rtl: bool,
        justify_content: JustifyContent,
        grid_offset_x: f32,
        extra_gap_col: f32,
        col_x: Vec<f32>,
    }
    let plan: Box<TrackPlan> = match own_frame(|| {
    // Collect visible items (non-abs-positioned)
    // CSS Grid §4: whitespace-only anonymous grid items are not rendered
    // display:contents wrappers are flattened so their children become grid items
    let item_indices = collect_ordered_grid_items(node);
    // Sort by order property (CSS order: default 0)

    // CSS Grid §5.4: blockify grid items — inline items become block-level.
    for path in &item_indices {
        blockify_grid_item(grid_child_mut(node, path));
    }

    let n_items = item_indices.len();
    if n_items == 0 && row_tracks.is_empty() && node.style.rare().grid_template_areas.is_empty() {
        let ch = rbox.content_height.unwrap_or_else(|| ratio_content_height(&node.style, &resolved_box, content_w)
            .unwrap_or(0.0).min(height_limits.1).max(height_limits.0));
        node.layout.layout_dirty = false;
        // Explicit columns still make a grid area, zero rows tall, that the
        // scrollable overflow includes (Chrome 154: an empty `overflow: auto`
        // grid with one 150px column in a 100px box scrolls 150px wide).
        let grid_area = (!col_tracks.is_empty()).then(|| {
            let zeros = vec![0.0; col_tracks.len()];
            let sizes = resolve_to_pixels(&col_tracks, &node.style.layout.grid_auto_columns, content_w, col_gap,
                col_tracks.len(), font_px, root_font_px, &zeros, &zeros, track_lengths, false);
            let total = sizes.iter().sum::<f32>() + col_gap * sizes.len().saturating_sub(1) as f32;
            let x = if node.style.text.direction == Direction::RTL { content_x + content_w - total } else { content_x };
            Rect::new(x, content_y, total.max(0.0), 0.0)
        });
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
            grid_area,
        );
        // No items and no rows: an axis without explicit tracks has none
        // (a `subgrid` axis without a parent grid included); explicit
        // columns are left unsized here and keep their computed value.
        if col_tracks.is_empty() { store_resolved_tracks(node, Default::default()); }
        else { clear_resolved_tracks(node); }
        // A grid without tracks keeps its single line in each axis, at the
        // content box's start (WPT `abspos/positioned-grid-items-022`).
        let empty = col_tracks.is_empty().then_some(AbsGridAreas {
            x: content_x, y: content_y, col_x: &[], col_w: &[], row_y: &[], row_h: &[],
            explicit: [0, 0], origins: [0, 0], collapsed: [&[], &[]],
        });
        layout_abs_children(engine, node, font_px, root_font_px, empty);
        return Err(result);
    }

    // ── Grid placement algorithm ─────────────────────────────────────────────

    // Named area lookup
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (mut col_line_names, mut row_line_names) = placement_line_names(&node.style, &area_map);
    clamp_subgrid_line_names(node.node_id, [&mut col_line_names, &mut row_line_names]);

    // css-grid-1 §7.1: `grid-template-areas` extends the explicit grid; its
    // extra tracks are sized by `grid-auto-columns`/`grid-auto-rows`, and
    // negative lines count from its end (WPT `subgrid/abs-pos-001`: with 10
    // columns and an 11-cell area row, line -1 is line 12).
    let areas = &node.style.rare().grid_template_areas;
    let (area_width, area_height) = (areas.iter().map(Vec::len).max().unwrap_or(0), areas.len());
    for index in 0..area_width.saturating_sub(col_tracks.len()) {
        col_tracks.push(node.style.grid_auto_column_track(index as isize).clone());
    }
    for index in 0..area_height.saturating_sub(row_tracks.len()) {
        row_tracks.push(node.style.grid_auto_row_track(index as isize).clone());
    }
    let n_explicit_cols = col_tracks.len();
    let n_explicit_rows = row_tracks.len();

    // Negative line numbers refer to the explicit grid, including its single
    // line when it has no tracks. Preserve preceding implicit tracks until all
    // placements have been resolved, then translate them to storage indices.
    let mut origins = [0usize; 2];
    let mut axis_placements = Vec::with_capacity(n_items);
    // css-grid-2 §9: a subgridded axis has no implicit tracks. Definite
    // lines outside its explicit grid clamp into it before auto-placement,
    // so auto-placed items see the clamped items' cells as occupied (WPT
    // `subgrid/repeat-auto-fill-001`: `y -1` past the last track lands in
    // it, and a later column-locked item must not overlap it).
    let subgrid_counts = SUBGRID_AXES.with(|axes| axes.borrow().get(&node.node_id).copied());
    for path in &item_indices {
        let child = grid_child_ref(node, path);
        let mut axes = [
            style_axis(&child.style, true, n_explicit_cols, &col_line_names),
            style_axis(&child.style, false, n_explicit_rows, &row_line_names),
        ];
        for (axis, count) in subgrid_counts.unwrap_or_default().into_iter().enumerate() {
            let Some(count) = count.filter(|&count| count > 0).map(|count| count as isize) else { continue };
            let placement = &mut axes[axis];
            if placement.definite {
                let start = placement.start.clamp(0, count - 1);
                placement.end = placement.end.clamp(start + 1, count);
                placement.start = start;
            } else {
                placement.end = placement.start + (placement.end - placement.start).clamp(1, count);
            }
        }
        for (axis, placement) in axes.into_iter().enumerate() {
            origins[axis] = origins[axis].max((-placement.start).max(0) as usize);
        }
        axis_placements.push(axes);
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

    for (ii, axes) in axis_placements.iter().enumerate() {
        let (cs, ce, rs, re) = placement_from_axes(*axes, origins);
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
        node.style.layout.grid_auto_flow,
        GridAutoFlow::Column | GridAutoFlow::ColumnDense
    );
    let dense = matches!(
        node.style.layout.grid_auto_flow,
        GridAutoFlow::RowDense | GridAutoFlow::ColumnDense
    );

    let mut occ: Vec<Vec<bool>> = vec![vec![false; max_col.max(1)]; (max_row + n_items + 1).max(1)];

    // Mark explicitly placed items
    for (ii, axes) in axis_placements.iter().enumerate() {
        if axes[0].definite && axes[1].definite {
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
    // The column cursor advances independently per row-start key. In column
    // flow the locked axis is the column (below); row-locked items there
    // follow the auto-placement cursor in step 4.
    if !col_flow {
        let mut row_cursors: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();
        for (ii, axes) in axis_placements.iter().enumerate() {
            if axes[0].definite && axes[1].definite {
                continue;
            }
            if !axes[1].definite {
                continue;
            } // not row-locked

            let span_col = axes[0].span();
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
        for (ii, axes) in axis_placements.iter().enumerate() {
            if axes[0].definite && axes[1].definite {
                continue;
            }
            // Row-locked items follow the cursor in step 4.
            if axes[1].definite {
                continue;
            }
            // Check if column IS explicitly set (via number or named line)
            if !axes[0].definite {
                continue;
            } // not column-locked

            // Use columns from pass 1 placement
            let (cs, ce, _rs, _re) = placements[ii];
            let span_row = axes[1].span();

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
    // css-grid-1 §8.5 step 3, column flow: the implicit grid holds the
    // largest row span among the items without a definite row.
    let largest_auto_row_span = axis_placements.iter()
        .filter(|axes| !axes[1].definite)
        .map(|axes| axes[1].span())
        .max()
        .unwrap_or(1);

    for (ii, axes) in axis_placements.iter().enumerate() {
        if axes[0].definite && axes[1].definite {
            continue;
        }
        // Skip row-locked items (handled in step 2 of row flow)
        let row_locked = axes[1].definite;
        if row_locked && !col_flow {
            continue;
        }
        // In column flow, column-locked items were placed in the preceding pass.
        let column_locked = axes[0].definite;
        if col_flow && column_locked {
            continue;
        }

        let span_col = if column_locked && !col_flow {
            placements[ii].1.saturating_sub(placements[ii].0).max(1)
        } else {
            axes[0].span()
        };
        let span_row = axes[1].span();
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
                if fits {
                    break;
                }
                auto_row += 1;
            }
        } else if col_flow && row_locked {
            // css-grid-1 §8.5 step 4, column flow: a row-locked item moves the
            // cursor to the next column when its row starts before it.
            let (_, _, row, end) = placements[ii];
            if row < auto_row {
                auto_col += 1;
            }
            auto_row = row;
            loop {
                max_col = max_col.max(auto_col + span_col);
                ensure_row(&mut occ, end, max_col);
                let fits = (row..end).all(|r| (auto_col..auto_col + span_col)
                    .all(|c| c >= occ[r].len() || !occ[r][c]));
                if fits {
                    break;
                }
                auto_col += 1;
            }
            auto_row = row;
        } else if col_flow {
            // Column flow (css-grid-1 §8.5 step 4): fill down each column of
            // the implicit grid, then move to the next column. The implicit
            // grid's rows come from the explicit tracks, the items placed in
            // steps 1 and 2 (`max_row`) and the largest row span among the
            // auto-placed items (step 3). Counting the explicit tracks alone
            // made every auto item of a vertical grid without a template open
            // a new logical row (WPT `grid-self-baseline-two-dimensional`).
            let col_row_limit = n_rows_from_template(&row_tracks).max(max_row).max(largest_auto_row_span)
                .max(span_row);
            // auto_col = current column, auto_row = current row within column
            'outer_col: loop {
                max_col = max_col.max(auto_col + span_col);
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
        for r in auto_row..auto_row + span_row {
            ensure_row(&mut occ, r, max_col);
            for c in auto_col..auto_col + span_col {
                if c < occ[r].len() {
                    occ[r][c] = true;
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

    // css-grid-1 §7.2.3.2: empty `auto-fit` repetitions collapse. A
    // collapsed track is sized 0 and the gutters on either side collapse, so
    // it is dropped from track sizing; its lines survive on the next kept
    // line (`collapsed_line`), where abspos items still find them.
    let mut collapsed: [Vec<usize>; 2] = Default::default();
    let fit_ranges = node.style.rare().auto_fit_ranges;
    for axis in 0..2 {
        let Some((start, end)) = fit_ranges[axis] else { continue };
        let (start, end) = (start as usize + origins[axis], end as usize + origins[axis]);
        let mut used = vec![false; end.saturating_sub(start)];
        for &(cs, ce, rs, re) in &placements {
            let (a, b) = if axis == 0 { (cs, ce) } else { (rs, re) };
            for track in a.max(start)..b.min(end) { used[track - start] = true; }
        }
        collapsed[axis] = (start..end).filter(|track| !used[track - start]).collect();
    }
    if !collapsed[0].is_empty() || !collapsed[1].is_empty() {
        for placement in &mut placements {
            placement.0 = collapsed_line(&collapsed[0], placement.0);
            placement.1 = collapsed_line(&collapsed[0], placement.1);
            placement.2 = collapsed_line(&collapsed[1], placement.2);
            placement.3 = collapsed_line(&collapsed[1], placement.3);
        }
        for (axis, tracks) in [(0, &mut col_tracks), (1, &mut row_tracks)] {
            let mut index = 0;
            tracks.retain(|_| { index += 1; collapsed[axis].binary_search(&(index - 1)).is_err() });
        }
        max_col = max_col.saturating_sub(collapsed[0].len()).max(1);
        max_row = max_row.saturating_sub(collapsed[1].len());
    }
    // css-grid-2 §9: a subgridded axis (laid out with fixed tracks by
    // `layout_subgrid_with_fixed_tracks`) has no implicit tracks: placements
    // clamp to its span.
    if let Some(counts) = SUBGRID_AXES.with(|axes| axes.borrow().get(&node.node_id).copied()) {
        for (axis, count) in counts.into_iter().enumerate() {
            let Some(count) = count.filter(|&count| count > 0) else { continue };
            let origin = origins[axis];
            for placement in &mut placements {
                let (start, end) = if axis == 0 { (&mut placement.0, &mut placement.1) }
                    else { (&mut placement.2, &mut placement.3) };
                let clamped = start.saturating_sub(origin).min(count - 1);
                *end = end.saturating_sub(origin).min(count).max(clamped + 1);
                *start = clamped;
            }
            origins[axis] = 0;
            let tracks = if axis == 0 { &mut col_tracks } else { &mut row_tracks };
            tracks.drain(0..origin.min(tracks.len()));
            tracks.truncate(count);
            if axis == 0 { max_col = count; } else { max_row = count; }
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
            None,
        );
        clear_resolved_tracks(node);
        layout_abs_children(engine, node, font_px, root_font_px, None);
        return Err(result);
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
    row_track_measurements.sized_rows = sized_rows.clone();
    let estimated_row_gap = rbox.content_height.and_then(|height| {
        let total = (0..max_row).try_fold(0.0, |sum, row| {
            row_track_measurements.get(row, || definite_row_track_size(
                row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows),
                rbox.content_height, font_px, root_font_px, track_lengths)).map(|size| sum + size)
        })? + row_gap * max_row.saturating_sub(1) as f32;
        Some(row_gap + compute_align_content(node.style.layout.align_content,
            (height - total).max(0.0), max_row).1)
    }).unwrap_or(row_gap);
    let mut col_content_widths = vec![0.0f32; n_measured_cols];
    let mut col_min_widths = vec![0.0f32; n_measured_cols];
    // (start, end, automatic minimum, min-content, max-content) per item.
    let mut col_spans: Vec<(usize, usize, f32, f32, f32)> = Vec::with_capacity(item_indices.len());
    for path in &item_indices {
        let child = grid_child_mut(node, path);
        if is_column_subgrid(child) { blockify_subgrid_items(child); }
    }
    for (ii, path) in item_indices.iter().enumerate() {
        let (cs, ce, rs, re) = placements[ii];
        let child = grid_child_ref(node, path);
        if is_column_subgrid(child) {
            // css-grid-2 §9: the subgrid's items size these columns instead.
            let mut items = Vec::new();
            let span = (cs.min(n_measured_cols), ce.min(n_measured_cols));
            column_subgrid_items(engine, child, path, span, (rs, re.max(rs + 1)),
                [&col_line_names, &row_line_names], origins, col_gap, font_px, root_font_px, content_w,
                None, node.style.text.direction == Direction::RTL, &mut items);
            for item in items {
                let (start, end) = (item.start.min(n_measured_cols), item.end.min(n_measured_cols));
                if !column_span_needs_intrinsic_measurement(&col_tracks, &node.style.layout.grid_auto_columns,
                    start, end) { continue; }
                if !item.leaf {
                    let edge = item.extra.max(0.0);
                    col_spans.push((start, end, edge, edge, edge));
                    continue;
                }
                let leaf = grid_child_ref(node, &item.path);
                let width_basis = (start..end).try_fold(0.0, |width, column| {
                    definite_row_track_size(col_tracks.get(column).unwrap_or(&node.style.layout.grid_auto_columns),
                        Some(content_w), item.font_px, root_font_px, track_lengths)
                        .map(|track| width + track)
                }).map(|width| width + col_gap * end.saturating_sub(start + 1) as f32);
                let (sz, outer_box) = measure_grid_item_column_contribution(engine, leaf, item.font_px,
                    root_font_px, content_w, width_basis, item.stretched,
                    column_content_demand(&col_tracks, &node.style.layout.grid_auto_columns, start, end, false));
                let minimum = grid_item_minimum_column_contribution(engine, leaf,
                    leaf.style.font_size_px(item.font_px, root_font_px), root_font_px, width_basis, &outer_box, sz,
                    &col_tracks, &node.style.layout.grid_auto_columns, start, end, col_gap);
                col_spans.push((start, end, (minimum + item.extra).max(0.0), (sz.min_content + item.extra).max(0.0),
                    (sz.max_content + item.extra).max(0.0)));
            }
            continue;
        }
        if !column_span_needs_intrinsic_measurement(&col_tracks, &node.style.layout.grid_auto_columns,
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
            definite_row_track_size(col_tracks.get(column).unwrap_or(&node.style.layout.grid_auto_columns),
                Some(content_w), font_px, root_font_px, track_lengths)
                .map(|track| width + track)
        }).map(|width| width + col_gap * ce.saturating_sub(cs + 1) as f32);
        // Definite row spans, or a sole zero-minimum auto track stretched to
        // the container height, give percentage descendants a height basis
        // before column sizing. Intrinsic auto-height rows cannot supply it.
        // css-grid-2 §6.2: `normal` does not stretch replaced or ratio items.
        let can_stretch = grid_item_normal_alignment(engine, child, AlignItems::FlexStart,
            effective_align_self_grid(child, node.style.layout.align_items), (false, {
                use crate::css::box_alignment::{AlignmentProperty, is_normal};
                is_normal(&node.style, AlignmentProperty::AlignItems)
            })).1 == AlignItems::Stretch
            && child.style.box_.height.is_auto()
            && !child.style.spacing.margin_top.is_auto() && !child.style.spacing.margin_bottom.is_auto();
        let stretched_height = can_stretch.then(|| {
            (rs..re).try_fold(0.0, |sum, row| {
                row_track_measurements.get(row, || definite_row_track_size(
                    row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows),
                    rbox.content_height, font_px, root_font_px, track_lengths)).map(|size| sum + size)
            }).map(|height| height + estimated_row_gap * re.saturating_sub(rs + 1) as f32)
        }).flatten().or_else(|| rbox.content_height.filter(|_| {
            can_stretch && max_row == 1 && rs == 0 && re == 1 && row_tracks.len() == 1
                && row_tracks[0].kind == GridTrackKind::MinMax
                && row_tracks[0].min_kind == GridTrackKind::Fixed
                && row_tracks[0].min_value == 0.0
                && row_tracks[0].max_kind == GridTrackKind::Auto
                && node.style.layout.align_content == AlignContent::Stretch
        }));
        let stretched_content_height = if let Some(height) = stretched_height {
            item_measuring_content_height(engine, child, font_px, root_font_px, content_w, height, true)
        } else if child.style.box_.height.has_percentage() {
            (rs..re).try_fold(0.0, |sum, row| {
                row_track_measurements.get(row, || definite_row_track_size(
                    row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows),
                    rbox.content_height, font_px, root_font_px, track_lengths)).map(|size| sum + size)
            }).map(|height| height + estimated_row_gap * re.saturating_sub(rs + 1) as f32)
                .and_then(|height| item_measuring_content_height(engine, child, font_px, root_font_px,
                    content_w, height, false))
        } else { None };
        let minimum_for_baseline = orthogonal_x_baseline_item(child, node.style.layout.justify_items);
        let (mut sz, mut outer_box) = measure_grid_item_column_contribution(engine, child, font_px, root_font_px,
            content_w, width_basis,
            stretched_content_height,
            column_content_demand(&col_tracks, &node.style.layout.grid_auto_columns,
                cs.min(n_measured_cols), ce.min(n_measured_cols), minimum_for_baseline));
        if minimum_for_baseline {
            sz.max_content = sz.min_content;
        }
        // In a vertical grid (laid out transposed) percentage margins and
        // padding refer to the area's inline size, its definite row span.
        if child.style.box_parent_writing_mode != WritingMode::HorizontalTB
            && let Some(height) = (rs..re).try_fold(0.0, |sum, row| {
                row_track_measurements.get(row, || definite_row_track_size(
                    row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows),
                    rbox.content_height, font_px, root_font_px, track_lengths)).map(|size| sum + size)
            }).map(|height| height + row_gap * re.saturating_sub(rs + 1) as f32)
        {
            let before = outer_box.h_space();
            engine.resolve_percentage_edges_against(child, &mut outer_box,
                child.style.font_size_px(font_px, root_font_px), root_font_px, height);
            let delta = outer_box.h_space() - before;
            sz.min_content += delta;
            sz.max_content += delta;
        }
        col_spans.push((
            cs.min(n_measured_cols),
            ce.min(n_measured_cols),
            grid_item_minimum_column_contribution(engine, child, child.style.font_size_px(font_px, root_font_px),
                root_font_px, width_basis, &outer_box, sz, &col_tracks,
                &node.style.layout.grid_auto_columns, cs.min(n_measured_cols), ce.min(n_measured_cols), col_gap),
            sz.min_content,
            sz.max_content,
        ));
    }
    drop(row_track_measurements);
    // Initialize single-track contributions before the spanning stages (Grid
    // section 12.5). Spans contribute excess over existing sizes, not a floor
    // obtained by dividing the item's whole size by its span.
    let sizing_kinds: Vec<_> = (0..n_measured_cols).map(|index| {
        let track = col_tracks.get(index).unwrap_or(&node.style.layout.grid_auto_columns);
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
            .unwrap_or(&node.style.layout.grid_auto_columns);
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
        col_tracks.get(index).unwrap_or(&node.style.layout.grid_auto_columns).kind == GridTrackKind::FitContent
    }).then(|| {
        (0..n_measured_cols).map(|index| {
            let track = col_tracks.get(index).unwrap_or(&node.style.layout.grid_auto_columns);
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
    let column_group = |start, end| span_growth_group(Some((&col_tracks, &node.style.layout.grid_auto_columns)), start, end);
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
                    Some((&col_tracks, &node.style.layout.grid_auto_columns)), Some(eligible), limits, purpose,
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
        &node.style.layout.grid_auto_columns,
        content_w,
        col_gap,
        n_explicit_cols.max(max_col),
        font_px,
        root_font_px,
        &col_content_widths,
        &col_min_widths,
        track_lengths,
        node.style.layout.justify_content == JustifyContent::Normal,
    );
    let n_cols_actual = col_px.len();
    // justify-content: compute extra horizontal space distribution
    let grid_total_w: f32 =
        col_px.iter().sum::<f32>() + col_gap * n_cols_actual.saturating_sub(1) as f32;
    if sized_rows.is_some() {
        ROW_RERUN.with(|rerun| rerun.borrow_mut().columns.insert(node.node_id, grid_total_w));
    }
    let extra_x = (content_w - grid_total_w).max(0.0);
    let is_rtl = node.style.text.direction == crate::types::Direction::RTL;
    // The offset is measured from the inline-start edge; physical `left` and
    // `right` swap roles in RTL so they keep their sides.
    let justify_content = match node.style.layout.justify_content {
        JustifyContent::Left if is_rtl => JustifyContent::Right,
        JustifyContent::Right if is_rtl => JustifyContent::Left,
        other => other,
    };
    let (grid_offset_x, extra_gap_col) =
        compute_justify_content(justify_content, extra_x, n_cols_actual);

    // Column X positions (including justify-content offset)
    let col_x: Vec<f32> = {
        let mut xs = vec![0.0f32; n_cols_actual];
        if is_rtl {
            // RTL: column 0 is at the RIGHT, column N-1 at the LEFT
            // col_x values are relative to content_x (added later at positioning)
            // The start edge is the content box's right edge: `normal`/
            // `start` packing puts the tracks there, and the offset that
            // justify-content computes from the start edge is measured
            // leftwards (WPT `grid-align-content-distribution` RTL cases;
            // Chrome 154: two 20px auto columns in a 200px grid sit at
            // x=180 and 160). Overflowing tracks extend past the left edge.
            let total_gaps = col_gap * n_cols_actual.saturating_sub(1) as f32
                + extra_gap_col * n_cols_actual.saturating_sub(1) as f32;
            let total_cols: f32 = col_px.iter().sum::<f32>();
            let start_edge = if content_w.is_finite() && content_w > 0.0 { content_w }
                else { total_cols + total_gaps };
            let mut cx = start_edge - grid_offset_x;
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

    Ok(Box::new(TrackPlan { item_indices, n_items, col_line_names, row_line_names, n_explicit_cols, n_explicit_rows, origins, placements, max_col, collapsed, n_rows, col_content_widths, col_min_widths, col_px, n_cols_actual, is_rtl, justify_content, grid_offset_x, extra_gap_col, col_x }))
    }) {
        Ok(plan) => plan,
        Err(height) => return height,
    };
    let TrackPlan { ref item_indices, n_items, ref col_line_names, ref row_line_names, n_explicit_cols,
        n_explicit_rows, origins, ref placements, max_col, ref collapsed, n_rows, ref col_content_widths,
        ref col_min_widths, ref col_px, n_cols_actual, is_rtl, justify_content, grid_offset_x, extra_gap_col,
        ref col_x } = *plan;

    // ── First pass: layout all items to get row heights ──────────────────────

    // The per-item measurement records live on the heap: the recursive
    // frame keeps references (`crate::stack_frames`).
    struct MeasureState {
        row_heights: Vec<f32>,
        row_spans: Vec<(usize, usize, f32)>,
        subgrid_row_spans: Vec<(usize, usize, f32)>,
        subgrid_baselines: Vec<(usize, GridBaseline)>,
        /// Row-axis baseline members of column subgrids (`push_subgrid_x_member`).
        subgrid_x_baselines: Vec<(usize, usize, GridBaseline)>,
        item_ascent: Vec<Option<GridBaseline>>,
        item_content_baseline: Vec<bool>,
        item_x_baseline: Vec<Option<GridBaseline>>,
        item_x_content_baseline: Vec<bool>,
        item_x_fit_range: std::collections::HashMap<usize, (f32, f32, f32, bool, bool)>,
        estimated_orthogonal: Vec<usize>,
        item_span_widths: Vec<f32>,
        deferred_items: Vec<bool>,
        fixed_rows: Vec<bool>,
        fixed_cols: Vec<bool>,
    }
    let node_align_items = node.style.layout.align_items;
    let measure_justify_items = node.style.layout.justify_items;
    let measure_rtl = node.style.text.direction == Direction::RTL;
    let node_align_items_measure = node.style.layout.align_items;
    let mut column_subgrid_measurement = None;
    let mut row_subgrid_measurement = None;
    // Viewport-first: an eligible grid fills auto rows in order with
    // single-row items, laid out at the grid's top before moving to their
    // rows. A row's offset is the sum of the rows above it. A row starting
    // below the cutoff waits for a later pass; items of earlier rows lay out
    // their own content against the cutoff moved into their coordinates.
    let row_cutoff = (engine.progressive_cutoff.get() > 0.0
        && engine.progressive_eligible.borrow().contains(&node.node_id))
        .then(|| engine.progressive_cutoff.get());
    // A shrink-to-fit width (an inline grid, a float, an abspos box, or the
    // block size of a transposed vertical grid) leaves the columns'
    // percentage and `fr` sizes content-based too (WPT
    // `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-001`: a
    // `width: 200%` item in an inline grid's `1fr` column does not align).
    // The shrink-to-fit probe of `column_baseline_shims` stands for the
    // grid's shrink-to-fit width although its own width is set.
    let in_shim_probe = COLUMN_SHIM_PROBE.with(|probe| probe.get().is_some_and(|(id, _)| id == node.node_id));
    let cols_definite = !in_shim_probe && {
        let (box_, width) = (&node.style.box_, &node.style.box_.width);
        width.intrinsic().is_none() && (!width.is_auto() || !(node.used_display() == Display::InlineGrid
            || box_.transposed_grid || box_.float != Float::None
            || matches!(box_.position, Position::Absolute | Position::Fixed)))
    };
    /// Built out of line: the struct and its temporaries stay off the
    /// recursive frame (row 55: about 1.5 KB a grid level in debug builds).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn new_measure_state(n_rows: usize, n_cols_actual: usize, n_items: usize, progressive: bool,
        row_tracks: &[GridTrackSize], auto_row: &GridTrackSize, rows_definite: bool,
        col_tracks: &[GridTrackSize], auto_col: &GridTrackSize, cols_definite: bool) -> Box<MeasureState> {
        Box::new(MeasureState {
            row_heights: vec![0.0; n_rows],
            // (row_start, row_end, outer height) per item — applied in two phases below.
            row_spans: Vec::new(),
            subgrid_row_spans: Vec::new(),
            // Baseline-aligned items of row subgrids, by parent row (css-grid-2 §9).
            subgrid_baselines: Vec::new(),
            subgrid_x_baselines: Vec::new(),
            // Distance from an item's margin edge to its first baseline, per item, for
            // the items that take part in baseline alignment (Box Alignment §9).
            item_ascent: Vec::with_capacity(n_items),
            // Items in `item_ascent` through `align-content: [last] baseline`
            // (content baseline alignment, css-align-3 §9.2) rather than `align-self`.
            item_content_baseline: Vec::with_capacity(n_items),
            // The same in the row axis (`justify-self: baseline`), against columns.
            item_x_baseline: Vec::with_capacity(n_items),
            // Items in `item_x_baseline` through `align-content: [last] baseline`:
            // a vertical item's block axis is x (css-align-3 §9.2).
            item_x_content_baseline: Vec::with_capacity(n_items),
            // A fitted horizontal item's min-content and max-content margin-box
            // widths beside the fitted one its x baseline was taken at, by item: the
            // column shims add to its contributions, not to its laid-out width.
            // (fitted, min, max, width on the baseline's before side, orthogonal)
            item_x_fit_range: std::collections::HashMap::new(),
            // Orthogonal self-baseline items in intrinsic rows, measured at their
            // min-content inline size; they lay out in their rows once those are
            // sized, and their rows' baselines are taken again.
            estimated_orthogonal: Vec::new(),
            // Columns and their distributed gutters are immutable through both row
            // passes. Retain exact sums rather than changing floating-point grouping.
            item_span_widths: Vec::with_capacity(n_items),
            deferred_items: vec![false; if progressive { n_items } else { 0 }],
            // css-grid-2 §11.5 / §12.1: an item whose size in an alignment axis
            // depends on a track it spans that is sized by its contents (a
            // percentage height in an `auto` row) has a cyclic baseline; it does not
            // take part in baseline alignment and uses its fallback alignment (WPT
            // `grid-align-baseline-005`,
            // `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-*`).
            fixed_rows: (0..n_rows).map(|r| grid_track_is_fixed(
                row_tracks.get(r).unwrap_or(auto_row), rows_definite)).collect(),
            fixed_cols: (0..n_cols_actual).map(|c| grid_track_is_fixed(
                col_tracks.get(c).unwrap_or(auto_col), cols_definite)).collect(),
        })
    }
    let mut measure_state = new_measure_state(n_rows, n_cols_actual, item_indices.len(), row_cutoff.is_some(),
        &row_tracks, &node.style.layout.grid_auto_rows, rbox.content_height.is_some(),
        &col_tracks, &node.style.layout.grid_auto_columns, cols_definite);
    let MeasureState { ref mut row_heights, ref mut row_spans, ref mut subgrid_row_spans, ref mut subgrid_baselines,
        ref mut subgrid_x_baselines,
        ref mut item_ascent, ref mut item_content_baseline, ref mut item_x_baseline, ref mut item_x_content_baseline,
        ref mut item_x_fit_range, ref mut estimated_orthogonal, ref mut item_span_widths, ref mut deferred_items,
        ref fixed_rows, ref fixed_cols } = *measure_state;
    let cyclic_span = |fixed: &[bool], start: usize, end: usize, depends: bool| depends
        && !fixed.get(start..end.min(fixed.len())).is_some_and(|tracks| tracks.iter().all(|&fixed| fixed));
    let (mut open_row, mut open_row_top, mut open_row_height) = (0usize, 0.0f32, 0.0f32);

    for (ii, path) in item_indices.iter().enumerate() {
        // Per-item measuring work in frames of its own; only `layout_box`
        // recurses from this frame (`crate::stack_frames`).
        let Some((cs, ce, rs, re, span_w, in_open_row, _progressive_scope, span_h, crbox, child_is_col_subgrid, child_is_row_subgrid)) = own_frame(|| {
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

        let mut in_open_row = false;
        let mut _progressive_scope = None;
        if let Some(cutoff) = row_cutoff {
            while open_row < rs {
                open_row_top += open_row_height + row_gap;
                open_row_height = 0.0;
                open_row += 1;
            }
            // An item placed above the open row leaves the offsets unknown;
            // it keeps the caller's cutoff, which defers no less safely.
            in_open_row = rs == open_row && re == rs + 1;
            if in_open_row && content_y + open_row_top > cutoff {
                engine.defer_progressive_child(grid_child_mut(node, path),
                    content_x + col_x.get(cs).copied().unwrap_or(0.0), content_y + open_row_top, span_w);
                deferred_items[ii] = true;
                row_spans.push((rs, re.min(n_rows), 0.0));
                item_ascent.push(None);
                item_content_baseline.push(false);
                item_x_baseline.push(None);
                item_x_content_baseline.push(false);
                return None;
            }
            if in_open_row {
                _progressive_scope = Some(engine.scope_progressive_cutoff(cutoff - content_y - open_row_top));
            }
        }

        // css-box-4 §3: in a vertical grid (laid out transposed) an item's
        // percentage margins and padding refer to its area's inline size,
        // the physical height of its rows, when they are definite (WPT
        // `grid-items/grid-items-percentage-{margins,paddings}-vertical-*`).
        // An orthogonal (vertical) item of a horizontal grid wraps its lines
        // in the definite rows it spans, as it will when placed: measured
        // without them, its baseline and size come from one unwrapped line
        // (WPT `grid-column-axis-self-baseline-synthesized-001`: a 200px
        // row's vertical item synthesizes its baseline 200px down, not 240px).
        let item_style = &grid_child_ref(node, path).style;
        let parent_vertical = item_style.box_parent_writing_mode != WritingMode::HorizontalTB;
        let orthogonal = !parent_vertical && !inline_axis_is_horizontal(item_style.text.writing_mode);
        // So does a percentage height (WPT
        // `grid-column-axis-self-baseline-synthesized-003`: `height: 50%` in a
        // 200px row synthesizes its baseline 100px down).
        let percentage_height = [&item_style.box_.height, &item_style.box_.min_height, &item_style.box_.max_height]
            .iter().any(|length| length.has_percentage());
        let span_h = (parent_vertical || orthogonal || percentage_height)
            .then(|| (rs..re.min(n_rows)).try_fold(0.0f32, |sum, row| sized_rows.as_ref()
                // Orthogonal items and percentage heights see only fixed
                // rows: an intrinsic row is indefinite while rows are sized
                // (WPT `grid-item-percentage-sizes-003`: `height: calc(2px +
                // 100%)` on a vertical item in an auto row behaves as auto).
                .filter(|_| parent_vertical)
                .and_then(|rows| rows.get(row).copied()).or_else(|| definite_row_track_size(
                row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows), rbox.content_height,
                font_px, root_font_px, track_lengths)).map(|size| sum + size)))
            .flatten()
            .map(|height| height + row_gap * (re.min(n_rows).saturating_sub(rs)).saturating_sub(1) as f32);
        let child = grid_child_mut(node, path);
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let mut crbox = engine.res_box(&child.style, child_font, span_w, root_font_px);
        let vertical_span_h = span_h.filter(|_| parent_vertical);
        // A column-axis self-baseline orthogonal item in intrinsic rows: its
        // size (and the baseline synthesized from it) follows the row it
        // wraps in, so its row contributions and its baseline while the
        // rows are sized come from its min-content inline size; once the
        // rows are sized it lays out in them and its group aligns again
        // (WPT `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-
        // 002`: a `vertical-lr` item 60px at min-content makes a
        // `max-content` row 95px with a 20px-shimmed neighbour and is 95px
        // tall in it; in an auto row of a 200px grid, stretched to 135px, it
        // is 135px; Chrome 154).
        let span_h = if orthogonal && span_h.is_none() && child.style.box_.height.is_auto()
            && child.style.box_.min_height.is_auto()
            && matches!(effective_align_self_grid(child, node_align_items_measure),
                AlignItems::Baseline | AlignItems::LastBaseline)
            && !grid_has_auto_block_margin(child)
            && grid_content_baseline(&child.style).is_none()
            && let Some((min, _)) = crate::layout::inline_layout::vertical_intrinsic_inline_sizes(
                engine, child, font_px, root_font_px)
        {
            estimated_orthogonal.push(ii);
            child.layout.layout_dirty = true;
            Some(min + crbox.inner_v_space() + crbox.margin_top + crbox.margin_bottom)
        } else {
            span_h
        };
        if let Some(height) = vertical_span_h {
            engine.resolve_percentage_edges_against(child, &mut crbox, child_font, root_font_px, height);
        }

        // Subgrid descendants contribute to parent tracks. Measure using the
        // same placement pass that will later position them in those tracks.
        let child_is_col_subgrid = child.style.layout.subgrid_columns
            && !child.style.layout.subgrid_rows
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid);

        let child_is_row_subgrid = child.style.layout.subgrid_rows
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid);
        Some((cs, ce, rs, re, span_w, in_open_row, _progressive_scope, span_h, crbox, child_is_col_subgrid, child_is_row_subgrid))
        }) else { continue };
        let child = grid_child_mut(node, path);
        if child_is_col_subgrid || child_is_row_subgrid {
            own_frame(|| {
            let previous_members = child_is_row_subgrid.then(||
                SUBGRID_BASELINE_MEMBERS.with(|members| members.borrow_mut().replace(Vec::new())));
            let retained = if child_is_row_subgrid { &mut row_subgrid_measurement }
                else { &mut column_subgrid_measurement };
            with_pass_subgrid_context(retained, (cs, ce), (rs, re),
                (!collapsed[0].is_empty() || !collapsed[1].is_empty()).then(|| [
                    subgrid_span_line_names(&col_line_names, &collapsed[0], (cs, ce), origins[0]),
                    subgrid_span_line_names(&row_line_names, &collapsed[1], (rs, re), origins[1])]),
                || SubgridContext {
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
                parent_collapsed: !collapsed[0].is_empty() || !collapsed[1].is_empty(),
                parent_rtl: is_rtl,
                x_baselines: Default::default(),
            }, |sctx| {
                let height = layout_grid_subgrid_inner(engine, child, &crbox, sctx, content_x, 0.0, font_px,
                    root_font_px, child_is_row_subgrid.then_some(&mut *subgrid_row_spans));
                // Its row-axis baseline items join this grid's column groups.
                subgrid_x_baselines.extend(sctx.x_baselines.take());
                height
            });
            if let Some(previous) = previous_members {
                let members = SUBGRID_BASELINE_MEMBERS.with(|members| std::mem::replace(&mut *members.borrow_mut(), previous));
                subgrid_baselines.extend(members.unwrap_or_default());
            }
            });
        } else {
            #[cfg(test)]
            own_frame(|| crate::frame::inset_animation_work_tests::table_trace("grid-natural", child, None,
                || serde_json::json!({"span_width": span_w})));
            let constraints = match span_h {
                Some(height) => Constraints::with_height(span_w, height, content_x, 0.0, font_px, root_font_px),
                None => Constraints::new(span_w, content_x, 0.0, font_px, root_font_px),
            };
            // A content-baseline-aligned item measures afresh: its retained
            // box carries the last layout's shim and growth, which would
            // count again (WPT `grid-item-content-baseline-001`: a
            // `vertical-rl` item shimmed 8px at its right once, not 16px).
            if grid_content_baseline(&child.style).is_some() { child.layout.layout_dirty = true; }
            engine.layout_box(child, &constraints.with_independent_formatting_context());
        }

        own_frame(|| {
        // css-grid-2 §9: a row subgrid does not contribute to the rows it
        // subgrids as one item; its items and edges do (`subgrid_row_spans`).
        // Its own measured height would add an excess over the spanned rows
        // (WPT `subgrid/grid-gap-002`).
        let h = if child_is_row_subgrid { 0.0 }
            else { child.layout.border_rect.h + crbox.margin_top + crbox.margin_bottom };
        if in_open_row { open_row_height = open_row_height.max(h); }
        row_spans.push((rs, re.min(n_rows), h));
        // A baseline-aligned item is never stretched, so the height and
        // baseline it has here are the ones it keeps.
        let align = effective_align_self_grid(child, node_align_items);
        // A subgrid is stretched in its subgridded rows; its items align.
        let self_baseline = matches!(align, AlignItems::Baseline | AlignItems::LastBaseline)
            && !grid_has_auto_block_margin(child);
        // `align-content` acts in the item's own block axis: y for a
        // horizontal item. (Vertical items, whose block axis is x, are not
        // content-aligned yet.)
        let content_last = (!self_baseline && !child_is_row_subgrid
            && inline_axis_is_horizontal(child.style.text.writing_mode))
            .then(|| grid_content_baseline(&child.style)).flatten();
        item_content_baseline.push(content_last.is_some());
        item_ascent.push((!child_is_row_subgrid && (self_baseline || content_last.is_some())
            && !cyclic_span(&fixed_rows[..], rs, re, child.style.box_.height.has_percentage()
                && !(self_baseline && grid_item_has_natural_y_baseline(child, align == AlignItems::LastBaseline))))
            .then(|| grid_item_y_baseline(child, crbox.margin_top, crbox.margin_bottom,
                if self_baseline { align == AlignItems::LastBaseline } else { content_last == Some(true) })));
        let justify = effective_justify_self(child, measure_justify_items);
        let x_self_baseline = matches!(justify, AlignItems::Baseline | AlignItems::LastBaseline);
        // A vertical item's `align-content: [last] baseline` acts in x, its
        // block axis: it joins its column's baseline-sharing group, as a
        // horizontal item's joins its row's (css-align-3 §9.2; WPT
        // `grid-item-content-baseline-001`: `vertical-lr` items of a
        // horizontal grid are shimmed from the left, `vertical-rl` ones
        // from the right).
        let content_last_x = (!x_self_baseline && !child_is_row_subgrid
            && !inline_axis_is_horizontal(child.style.text.writing_mode))
            .then(|| grid_content_baseline(&child.style)).flatten();
        item_x_content_baseline.push(content_last_x.is_some());
        // Grid 2 §11.3: a cyclic preferred width uses the baseline fallback.
        // Even a natural baseline can make the intrinsic column grow if its
        // shim contribution counts the percentage-resolved outer width.
        item_x_baseline.push(((x_self_baseline || content_last_x.is_some())
            && !child.style.spacing.margin_left.is_auto() && !child.style.spacing.margin_right.is_auto()
            && !cyclic_span(&fixed_cols[..], cs, ce, child.style.box_.width.has_percentage()))
            .then(|| {
                // A baseline-aligned horizontal item is fitted, not
                // stretched, when placed; its measured box filled the column
                // (WPT `grid-self-baseline-horiz-005`: a 48px item beside a
                // 64px vertical one would ask for a 127px column, not 111px).
                let fits = inline_axis_is_horizontal(child.style.text.writing_mode)
                    && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
                    && engine.intrinsic_dimensions(child).is_none();
                let edges = if child.style.box_.box_sizing == BoxSizing::BorderBox { 0.0 } else {
                    crbox.padding_left + crbox.padding_right + crbox.border_left + crbox.border_right };
                let fitted = fits.then(|| fitted_grid_item_css_width(engine, child, &crbox, span_w, font_px, root_font_px)
                    + edges);
                if let Some(now) = fitted {
                    let min = fitted_grid_item_css_width(engine, child, &crbox, 0.0, font_px, root_font_px) + edges;
                    let max = fitted_grid_item_css_width(engine, child, &crbox, f32::INFINITY, font_px, root_font_px)
                        + edges;
                    // `grid_item_x_baseline`: a horizontal item of a
                    // horizontal RTL grid synthesizes at its right edge.
                    let in_before = measure_rtl && child.style.box_parent_writing_mode == WritingMode::HorizontalTB;
                    // A horizontal item of a vertical grid (laid out
                    // transposed) is orthogonal to it.
                    let orthogonal = matches!(child.style.box_parent_writing_mode,
                        WritingMode::VerticalRL | WritingMode::SidewaysRL);
                    item_x_fit_range.insert(ii, (now, min, max, in_before, orthogonal));
                }
                grid_item_x_baseline(child, crbox.margin_left, crbox.margin_right, measure_rtl,
                    if x_self_baseline { justify == AlignItems::LastBaseline } else { content_last_x == Some(true) },
                    fitted)
            }));
        });
    }

    // Row sizing, in frames of their own (`crate::stack_frames`): the
    // single-span contributions, baselines and column shims first, then the
    // row track sizes. The first one's results stay in the outer one.
    let (mut row_baseline, col_baseline, col_px, col_x, extra_gap_col, intrinsic_grid_height, extra_gap_row, late_height, row_gap, row_y) = own_frame(|| {
    let (row_factors, row_has_flex, row_base_spans, row_baseline, shimmed_row_spans, col_baseline, col_px, col_x, extra_gap_col) = own_frame(|| {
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
            let track = row_tracks.get(r).unwrap_or(&node.style.layout.grid_auto_rows);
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
            let track = row_tracks.get(r).unwrap_or(&node.style.layout.grid_auto_rows);
            track.kind == GridTrackKind::Fractional
                || track.kind == GridTrackKind::MinMax
                    && track.max_kind == GridTrackKind::Fractional
        })
        .collect();
    let mut row_base_spans = row_spans.clone();
    for (ii, (rs, re, h)) in row_base_spans.iter_mut().enumerate() {
        let has_auto_minimum = (*rs..*re).any(|row| {
            let track = row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows);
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
        let track = row_tracks.get(*rs).unwrap_or(&node.style.layout.grid_auto_rows);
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
            && matches!(child.style.box_.overflow_y, Overflow::Visible | Overflow::Clip);
        if child.style.box_.min_height.is_auto() && content_min {
            // css-grid-1 §12.5: an orthogonal item's minimum contribution to
            // a row is its min-content inline size; the laid-out height (its
            // max-content when the rows are indefinite) is only the growth
            // limit, so a definite grid height can hold the row below it
            // (WPT `grid-intrinsic-size-with-orthogonal-items`: a vertical
            // `XXX XX X XXX XX X` item makes the auto row of a 150px grid
            // 150px, not 425px).
            if child.style.box_parent_writing_mode == WritingMode::HorizontalTB
                && !inline_axis_is_horizontal(child.style.text.writing_mode)
                && child.style.box_.height.is_auto()
                && let Some((min, _)) = crate::layout::inline_layout::vertical_intrinsic_inline_sizes(
                    engine, child, font_px, root_font_px)
            {
                *h = h.min(min + crbox.inner_v_space() + crbox.margin_top + crbox.margin_bottom);
            }
            // css-grid-2 §6.6: in tracks whose maximums are all fixed, the
            // content-based minimum's content is clamped to those maximums
            // (the stretch fit into the area), while margins, padding and
            // border stay (WPT `grid-minimum-size-grid-items-023`: an empty
            // item with 5px margins needs 10px of a `minmax(auto, 0px)` row,
            // a 10px line of text needs none; Chrome 154).
            if let Some(limit) = fixed_span_maximum(row_tracks.get(*rs..(*re).min(row_tracks.len()))
                .unwrap_or(&[]), *re - *rs, row_gap)
            {
                let edges = crbox.inner_v_space() + crbox.margin_top + crbox.margin_bottom;
                *h = h.min(limit.max(edges));
            }
            continue;
        }
        // css-grid-1 §6.6: a grid item's percentages refer to its grid area,
        // which spans an auto or flexible row here and so is indefinite while
        // rows are sized: a percentage `min-height` counts as 0, not as a
        // share of the container (WPT `grid-items/grid-item-percentage-sizes-*`:
        // `min-height:100%` in a `1px auto 2px` row template of a 10px grid
        // leaves the auto row 7px, Chrome 154).
        let minimum = engine.res_len(&child.style.box_.min_height, child_font, 0.0, root_font_px);
        let inner = if child.style.box_.box_sizing == BoxSizing::BorderBox {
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
    // css-align-3 §9.3: first-baseline items share a group with the others
    // whose row START is that row, last-baseline items with those whose row
    // END is. Spanning items align too; single-row ones also size their row.
    let row_baseline = baseline_groups(n_rows, item_ascent.iter().zip(row_spans.iter())
        .map(|(baseline, &(rs, re, _))| baseline.map(|b| (if b.end { re.saturating_sub(1).max(rs) } else { rs }, b)))
        .chain(subgrid_baselines.iter().map(|&member| Some(member))));
    let mut row_baseline = row_baseline;
    // A row subgrid's items align to the parent's groups over its rows.
    if SUBGRID_AXES.with(|axes| axes.borrow().get(&node.node_id).is_some_and(|counts| counts[1].is_some())) {
        SUBGRID_ROW_BASELINES.with(|groups| if let Some(outer) = groups.borrow().get(&node.node_id) {
            for (row, outer) in row_baseline.iter_mut().zip(outer) {
                for (group, outer) in row.iter_mut().zip(outer) {
                    if let Some((before, after)) = *outer {
                        *group = Some(group.map_or((before, after), |(b, a)| (b.max(before), a.max(after))));
                    }
                }
            }
        });
    }
    let subgrid_baseline_rows: Vec<(Option<GridBaseline>, (usize, usize, f32))> = subgrid_baselines.iter()
        .map(|&(row, b)| (Some(b), (row, row + 1, b.before + b.after))).collect();
    // css-grid-2 §12.5: the shim is part of the item's contributions, so it
    // also raises the growth limit of a row whose minimum is fixed (WPT
    // `grid-lanes-baseline-alignment-affects-intrinsic-size-002-ref`: a
    // `minmax(0px, auto)` row holds its shifted items; Chrome 154).
    let mut shimmed_row_spans = row_spans.clone();
    for (ii, (baseline, &(rs, re, h))) in item_ascent.iter().zip(row_spans.iter())
        .chain(subgrid_baseline_rows.iter().map(|(b, span)| (b, span))).enumerate()
    {
        let Some(b) = baseline else { continue };
        if rs >= n_rows { continue; }
        if re != rs + 1 {
            // A spanning item's shim counts in its contribution to the
            // tracks it spans (css-grid-2 §12.5; WPT `grid-lanes-baseline-
            // alignment-affects-intrinsic-size-004-ref`: two spanning items
            // with 36px and 24px ascents need 42px, Chrome 154 41px with its
            // Ahem rounding).
            let group = if b.end { re.min(n_rows).saturating_sub(1).max(rs) } else { rs };
            if let Some(shift) = baseline_shift(*b, row_baseline[group][b.end as usize], 0.0, h) {
                let need = if b.end { -shift } else { shift + h };
                if let Some(span) = shimmed_row_spans.get_mut(ii) { span.2 = span.2.max(need); }
            }
            continue;
        }
        if let Some(shift) = baseline_shift(*b, row_baseline[rs][b.end as usize], 0.0, h) {
            // Shifted from its own edge, the item must still fit the row.
            let mut need = if b.end { -shift } else { shift + h };
            // css-grid-2 §6.6 with a shim: a `minmax(auto, <length>)` row
            // clamps the automatic minimum's content to what fits with the
            // edges and the shim, which stay (WPT `grid-minimum-contribution-
            // baseline-shim`: a 25px-padded item shimmed by 50px needs 75px
            // of a `minmax(auto, 0px)` row and 88px of a `minmax(auto, 88px)`
            // one; Chrome 154).
            if ii < item_ascent.len() && let Some(path) = item_indices.get(ii) {
                let child = grid_child_ref(node, path);
                let style = &child.style.box_;
                if style.height.is_auto() && style.min_height.is_auto()
                    && matches!(style.overflow_y, Overflow::Visible | Overflow::Clip)
                    && let Some(limit) = fixed_span_maximum(row_tracks.get(rs..rs + 1).unwrap_or(&[]), 1, row_gap)
                {
                    need = need.min(limit.max(0.0)).max(need - child.layout.content_rect.h.max(0.0));
                }
            }
            row_heights[rs] = row_heights[rs].max(need);
            if let Some(span) = shimmed_row_spans.get_mut(ii) { span.2 = span.2.max(need); }
        }
    }
    let mut col_baseline = column_baseline_groups(n_cols_actual, item_x_baseline, &placements[..],
        subgrid_x_baselines, is_rtl, node.node_id);
    // The baselines with fitted items at their min-content (`lo`) and
    // max-content (`hi`) widths, and their groups: the shimmed
    // contributions of css-grid-2 §12.5. An orthogonal fitted item's
    // max-content contribution is its min-content one, as in the rows
    // (`estimated_orthogonal`).
    let fitted_baselines = |high: bool| -> Vec<Option<GridBaseline>> {
        item_x_baseline.iter().enumerate().map(|(ii, baseline)| baseline.map(|mut b| {
            if let Some(&(now, min, max, in_before, orthogonal)) = item_x_fit_range.get(&ii) {
                let width = if high && !orthogonal { max } else { min };
                if in_before { b.before += width - now } else { b.after += width - now }
            }
            b
        })).collect()
    };
    let group_of = |baselines: &[Option<GridBaseline>]| column_baseline_groups(n_cols_actual, baselines,
        &placements[..], subgrid_x_baselines, is_rtl, node.node_id);
    let (x_lo, x_hi) = if item_x_fit_range.is_empty() { (Vec::new(), Vec::new()) }
        else { (fitted_baselines(false), fitted_baselines(true)) };
    let (group_lo, group_hi) = if item_x_fit_range.is_empty() { (Vec::new(), Vec::new()) }
        else { (group_of(&x_lo), group_of(&x_hi)) };
    // css-grid-2 §12.5 / css-align-3 §9.3: a baseline-aligned item's shim
    // counts toward the content-sized column it is in; the column must hold
    // the shifted group (max before + max after). Columns are resolved before
    // items lay out, so a short content-sized column grows here and the
    // tracks after it move (WPT `grid-self-baseline-changes-grid-area-size-007`..`-009`).
    //
    // The shims are part of the contributions, so they size the columns
    // before §12.7 stretches `auto` tracks: they grow the unstretched sizes
    // and the free space left after them is stretched again. Growing the
    // stretched columns spent a shrink-to-fit grid's shim growth twice, once
    // as free space spread over every auto column (WPT `grid-self-baseline-
    // two-dimensional`: columns 2px apart from Chrome 154's).
    let stretches = node.style.layout.justify_content == JustifyContent::Normal
        && item_x_baseline.iter().any(Option::is_some);
    let unstretched_cols = if stretches {
        resolve_to_pixels(&col_tracks, &node.style.layout.grid_auto_columns, content_w, col_gap,
            n_explicit_cols.max(max_col), font_px, root_font_px, &col_content_widths, &col_min_widths,
            track_lengths, false)
    } else {
        col_px.clone()
    };
    let unstretched_cols = if unstretched_cols.len() == col_px.len() { unstretched_cols } else { col_px.clone() };
    let mut grown_cols = unstretched_cols.clone();
    // A fitted item's shimmed max-content contribution, per column: the
    // limit a column with an `auto`/`max-content` maximum may grow to in
    // the free space (§12.6 with the shims in the contributions).
    let mut shim_limits = vec![0.0f32; grown_cols.len()];
    let shim_probe = COLUMN_SHIM_PROBE.with(|probe| probe.get().is_some_and(|(id, _)| id == node.node_id));
    for (ii, baseline) in item_x_baseline.iter().enumerate() {
        let Some(b) = baseline else { continue };
        let (cs, ce, _, _) = placements[ii];
        if ce != cs + 1 || cs >= n_cols_actual { continue; }
        let track = col_tracks.get(cs).unwrap_or(&node.style.layout.grid_auto_columns);
        let (max_kind, max_value) = if track.kind == GridTrackKind::MinMax { (track.max_kind, track.max_value) }
            else { (track.kind, track.value) };
        let fixed_max = (max_kind == GridTrackKind::Fixed && track.kind == GridTrackKind::MinMax
            && track.min_kind == GridTrackKind::Auto).then_some(max_value);
        // A flexible maximum is content-sized in a shrink-to-fit width
        // (css-grid-1 §12.7.1 with an indefinite free space; WPT `grid-self-
        // baseline-not-applied-if-sizing-cyclic-dependency-002`: a `1fr`
        // column of an inline grid holds its 35px-shimmed item at 425px).
        // An item whose width is a percentage of that column would size it
        // from itself (WPT `column-grid-lanes-item-baseline-cyclic-
        // dependency-002-ref`: a `width: 200%` item with a line box).
        let indefinite_flex = max_kind == GridTrackKind::Fractional && !cols_definite
            && !grid_child_ref(node, &item_indices[ii]).style.box_.width.has_percentage();
        if fixed_max.is_none() && !indefinite_flex
            && !matches!(max_kind, GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent)
        {
            continue;
        }
        if let Some(shift) = baseline_shift(*b, col_baseline[cs][b.end as usize], 0.0, b.before + b.after) {
            let mut need = if b.end { -shift } else { shift + b.before + b.after };
            // css-grid-2 §12.5.1: a `minmax(auto, <length>)` column clamps
            // the automatic minimum's content to what fits its margin box
            // in the length; the edges and the shim stay (WPT `grid-
            // minimum-contribution-baseline-shim-vertical-lr`: a 25px-padded
            // item shimmed by 50px needs 75px of a `minmax(auto, 0px)`
            // column, and 100px of a `minmax(auto, 150px)` one).
            if let Some(max) = fixed_max {
                let content = grid_child_ref(node, &item_indices[ii]).layout.content_rect.w;
                need = need.min(max.max(0.0)).max(need - content.max(0.0));
            } else if !item_x_fit_range.is_empty()
                && let (Some(lo), Some(hi)) = (x_lo[ii], x_hi[ii])
            {
                // The shim adds to the contributions: with the fitted items
                // at their min-content widths the shifted group is the
                // column's floor, at their max-content widths a limit for
                // free space. A fitted item's width then follows the column
                // and may overflow it after the shift (WPT `grid-self-
                // baseline-not-applied-if-sizing-cyclic-dependency-002`: a
                // wrapped text item shimmed 35px in a 175px auto column is
                // 175px wide; Chrome 154).
                let need_of = |b: GridBaseline, group: Option<(f32, f32)>| baseline_shift(b, group, 0.0, b.before + b.after)
                    .map(|shift| if b.end { -shift } else { shift + b.before + b.after });
                let need_lo = need_of(lo, group_lo[cs][lo.end as usize]).unwrap_or(need);
                let need_hi = need_of(hi, group_hi[cs][hi.end as usize]).unwrap_or(need).max(need_lo);
                if matches!(max_kind, GridTrackKind::Auto | GridTrackKind::MaxContent) {
                    shim_limits[cs] = shim_limits[cs].max(need_hi);
                }
                // Even the grid's max-content probe uses the shimmed
                // minimum for a min-content track. A minmax track's
                // max-content minimum still floors its maximum.
                let minimum_contribution = max_kind == GridTrackKind::MinContent
                    && (track.kind != GridTrackKind::MinMax || track.min_kind != GridTrackKind::MaxContent);
                need = if shim_probe && !minimum_contribution { need_hi } else { need_lo };
            }
            if need > grown_cols[cs] + 0.01 { grown_cols[cs] = need; }
        }
    }
    if !subgrid_x_baselines.is_empty() {
        subgrid_member_column_shims(&mut grown_cols, subgrid_x_baselines, &col_baseline, &col_tracks[..],
            &node.style.layout.grid_auto_columns);
    }
    // §12.6 Maximize Tracks with the shimmed limits, in equal shares.
    loop {
        let open: Vec<usize> = (0..grown_cols.len()).filter(|&c| shim_limits[c] > grown_cols[c] + 0.01).collect();
        let free = content_w - grown_cols.iter().sum::<f32>() - col_gap * n_cols_actual.saturating_sub(1) as f32;
        if open.is_empty() || free <= 0.01 { break; }
        let share = free / open.len() as f32;
        for c in open { grown_cols[c] = (grown_cols[c] + share).min(shim_limits[c]); }
    }
    if grown_cols == unstretched_cols {
        grown_cols = col_px.clone();
    } else if stretches {
        // §12.7 on what the shims left: equal shares to the tracks that
        // stretched before.
        let stretched: Vec<usize> = (0..grown_cols.len())
            .filter(|&c| col_px[c] > unstretched_cols[c] + 0.01).collect();
        let leftover = content_w - grown_cols.iter().sum::<f32>() - col_gap * n_cols_actual.saturating_sub(1) as f32;
        if leftover > 0.01 && !stretched.is_empty() {
            let share = leftover / stretched.len() as f32;
            for c in stretched { grown_cols[c] += share; }
        }
    }
    COLUMN_SHIM_PROBE.with(|probe| if let Some((id, _)) = probe.get() && id == node.node_id {
        // The grown columns' total: the probe's own columns need not be the
        // max-content ones (WPT `grid-self-baseline-horiz-005`).
        let grown = grown_cols != *col_px;
        probe.set(Some((id, if grown { grown_cols.iter().sum::<f32>()
            + col_gap * n_cols_actual.saturating_sub(1) as f32 } else { 0.0 })));
    });
    let (col_px, col_x, grid_offset_x, extra_gap_col) = if grown_cols == *col_px {
        (col_px.clone(), col_x.clone(), grid_offset_x, extra_gap_col)
    } else {
        let total = grown_cols.iter().sum::<f32>() + col_gap * n_cols_actual.saturating_sub(1) as f32;
        let (offset, extra_gap) = compute_justify_content(justify_content, (content_w - total).max(0.0), n_cols_actual);
        let xs = grid_column_positions(&grown_cols, col_gap + extra_gap, offset, is_rtl, content_w);
        for (ii, width) in item_span_widths.iter_mut().enumerate() {
            let (cs, ce, _, _) = placements[ii];
            let cs = cs.min(n_cols_actual.saturating_sub(1));
            let ce = ce.min(n_cols_actual).max(cs + 1);
            *width = span_width(&grown_cols, &xs, cs, ce, col_gap + extra_gap, content_w);
        }
        (grown_cols, xs, offset, extra_gap)
    };
    // Fitted items lay out at their final areas' widths; their baselines
    // and the groups follow (an item aligned from the end shifts by the
    // final widths; WPT `grid-self-baseline-not-applied-if-sizing-cyclic-
    // dependency-002`, vertical-rl grids).
    if !item_x_fit_range.is_empty() {
        let mut changed = false;
        for (&ii, &(now, min, max, in_before, _))  in item_x_fit_range.iter() {
            let Some(b) = item_x_baseline[ii].as_mut() else { continue };
            let margins = (b.before + b.after - now).max(0.0);
            let fit = max.min(item_span_widths[ii] - margins).max(min);
            if (fit - now).abs() > 0.01 {
                if in_before { b.before += fit - now } else { b.after += fit - now }
                changed = true;
            }
        }
        if changed { col_baseline = group_of(&item_x_baseline); }
    }
    if item_x_baseline.iter().any(Option::is_some) || !subgrid_x_baselines.is_empty() {
        export_subgrid_x_members(node.node_id, item_x_baseline, &placements[..], subgrid_x_baselines);
    }

    (row_factors, row_has_flex, row_base_spans, row_baseline, shimmed_row_spans, col_baseline, col_px, col_x, extra_gap_col)
    });
    let cyclic_row_bases = (rbox.content_height.is_none()
        && (0..n_rows).any(|row| {
            track_contains_percentage(row_tracks.get(row).unwrap_or(&node.style.layout.grid_auto_rows))
        }))
    .then(|| row_heights.clone());
    let mut spanning: Vec<(usize, usize, f32)> = row_base_spans
        .iter()
        .copied()
        .filter(|(rs, re, _)| re.saturating_sub(*rs) > 1)
        .collect();
    let mut row_growth_scratch = TrackGrowthScratch::default();
    let combined_row_maxima = (!subgrid_row_spans.is_empty()).then(|| {
        shimmed_row_spans.iter().chain(subgrid_row_spans.iter()).copied().collect::<Vec<_>>()
    });
    let row_maxima = combined_row_maxima.as_deref().unwrap_or(&shimmed_row_spans);
    #[cfg(not(test))]
    let retain_row_inputs = true;
    #[cfg(test)]
    let retain_row_inputs = !GRID_REPEAT_ROW_CONTENT_INPUTS.with(|flag| flag.get());
    let mut row_inputs = retain_row_inputs.then(|| RowContentInputs::new(
        n_rows, &row_tracks, &node.style.layout.grid_auto_rows, row_maxima,
    ));
    let min_content_rows = rows_under_min_content(node, rbox);
    resolve_row_content_sizes_constrained(
        &mut *row_heights,
        &mut spanning,
        &row_tracks,
        &node.style.layout.grid_auto_rows,
        rbox.content_height,
        row_gap,
        font_px,
        root_font_px,
        track_lengths,
        row_maxima,
        &mut row_growth_scratch,
        row_inputs.as_mut(),
        min_content_rows,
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
        expand_fr_tracks(&mut *row_heights, &row_factors, fraction);
    } else if row_has_flex.iter().any(|flex| *flex) && !min_content_rows {
        // Grid §12.7: indefinite space uses the largest fraction required by
        // a flexible base or an item's max-content contribution, not equal rows.
        let mut fraction = row_heights
            .iter()
            .zip(&row_factors)
            .filter(|(_, factor)| **factor > 0.0)
            .map(|(base, factor)| base / factor.max(1.0))
            .fold(0.0_f32, f32::max);
        // The contributions include the baseline shims (css-grid-2 §12.5;
        // WPT `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-003`:
        // an 80px ascent plus a 6px descent make a `minmax(0px, 1fr)` row of
        // an inline grid 86px).
        for &(rs, re, height) in shimmed_row_spans.iter().chain(subgrid_row_spans.iter()) {
            if row_has_flex[rs..re].iter().any(|flex| *flex) {
                let space = height - row_gap * (re - rs).saturating_sub(1) as f32;
                fraction = fraction.max(find_fr_size(
                    &row_heights[rs..re],
                    &row_factors[rs..re],
                    space,
                ));
            }
        }
        expand_fr_tracks(&mut *row_heights, &row_factors, fraction);
    }

    // CSS Grid §11.1 steps 2-3: the grid container's size is found first, with
    // cyclic percentages treated as `auto`; the tracks are then sized again
    // with the percentages resolved against that size. The container keeps the
    // size step 2 gave it, so a percentage row may overflow it — that is what
    // Chrome does with `grid-template-rows: 50% auto` in an auto-height grid.
    let intrinsic_grid_height = if rbox.content_height.is_none() {
        let natural = if node.has_height_containment() {
            contained_track_total(engine, node, false, font_px, root_font_px)
                .unwrap_or_else(|| engine.contained_intrinsic_height_for_node(node, font_px, root_font_px))
        } else {
            let content = row_heights.iter().sum::<f32>() + row_gap * n_rows.saturating_sub(1) as f32;
            // css-sizing-4 §5.1: an auto height follows `aspect-ratio` from
            // the used width, floored by the content (its automatic minimum).
            content.max(ratio_content_height(&node.style, &resolved_box, content_w).unwrap_or(0.0))
        };
        // css-values-5 §6.2: that auto height is a `calc-size()` basis' size.
        let natural = if let CssLength::CalcSize(_) = &node.style.box_.height {
            super::calc_size_through(engine, &node.style.box_.height, &node.style, natural,
                resolved_box.inner_v_space(), c.available_height.unwrap_or(0.0), font_px, root_font_px)
        } else { natural };
        Some(natural.clamp(height_limits.0, height_limits.1))
    } else {
        None
    };
    // §12.1 step 3 re-resolves the columns against the rows that sized the
    // container, percentages still `auto` (Chrome 154: a `50%` row of an
    // auto-height grid lays out at half the 400px its image item gives the
    // grid, but the item's `auto` column keeps the 800px it had at 400px).
    let intrinsic_pass_rows = cyclic_row_bases.as_ref().map(|_| row_heights[..n_rows].to_vec());
    if let Some(basis) = intrinsic_grid_height {
        if let Some(bases) = &cyclic_row_bases {
            row_heights.copy_from_slice(bases);
            resolve_row_content_sizes(
                &mut *row_heights,
                &mut spanning,
                &row_tracks,
                &node.style.layout.grid_auto_rows,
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
            *row_heights = bases;
        } else if cyclic_row_bases.is_some() && row_has_flex.iter().any(|flex| *flex) {
            let fraction = find_fr_size(
                &row_heights,
                &row_factors,
                basis - row_gap * n_rows.saturating_sub(1) as f32,
            );
            expand_fr_tracks(&mut *row_heights, &row_factors, fraction);
        }
    }

    drop(row_growth_scratch);
    // ── §12.7 Stretch auto Tracks, block axis ────────────────────────────────
    // With `align-content: normal | stretch` the leftover definite free space
    // is divided EQUALLY among the rows whose MAX sizing function is `auto`.
    // `stretch` is the initial value, so this is what every grid does by
    // default: without it a `height:400px` grid with two auto rows left them at
    // content height and wasted the rest of the box.
    if node.style.layout.align_content == AlignContent::Stretch {
        if let Some(container_h) = rbox.content_height.or(intrinsic_grid_height) {
            let n_explicit_rows = row_tracks.len();
            let auto_rows: Vec<usize> = (0..n_rows)
                .filter(|&r| {
                    let t = if r < n_explicit_rows {
                        &row_tracks[r]
                    } else {
                        &node.style.layout.grid_auto_rows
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
        compute_align_content(node.style.layout.align_content, extra_y, n_rows);
    let late_height = late_row_gap.then_some(container_h);
    let row_gap = if late_row_gap {
        engine.res_len(&node.style.layout.row_gap, font_px, container_h, root_font_px).max(0.0)
    } else { row_gap };

    ROW_RERUN.with(|rerun| if let Some(slot) = rerun.borrow_mut().capture.get_mut(&node.node_id) {
        *slot = Some(intrinsic_pass_rows.clone().unwrap_or_else(|| row_heights[..n_rows].to_vec()));
    });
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

    // The estimated orthogonal items lay out in their sized rows, and the
    // rows' baseline-sharing groups are taken again with their baselines.
    (row_baseline, col_baseline, col_px, col_x, extra_gap_col, intrinsic_grid_height, extra_gap_row, late_height, row_gap, row_y)
    });

    // Rare; its own frame keeps the row-sizing locals off the recursion.
    if !estimated_orthogonal.is_empty() { own_frame(|| {
        for &ii  in estimated_orthogonal.iter() {
            let (cs, ce, rs, re) = placements[ii];
            let cs = cs.min(n_cols_actual.saturating_sub(1));
            let ce = ce.min(n_cols_actual).max(cs + 1);
            let rs = rs.min(n_rows.saturating_sub(1));
            let re = re.min(n_rows).max(rs + 1);
            let span_w = retained_span_width(item_span_widths[ii], ||
                span_width(&col_px, &col_x, cs, ce, col_gap + extra_gap_col, content_w));
            let cell_h = row_heights[rs..re].iter().sum::<f32>()
                + (row_gap + extra_gap_row) * (re - rs).saturating_sub(1) as f32;
            let child = grid_child_mut(node, &item_indices[ii]);
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let crbox = engine.res_box(&child.style, child_font, span_w, root_font_px);
            child.layout.layout_dirty = true;
            engine.layout_box(child, &Constraints::with_height(span_w, cell_h, content_x, 0.0, font_px, root_font_px)
                .with_independent_formatting_context());
            if item_ascent[ii].is_some() {
                let last = effective_align_self_grid(child, node_align_items_measure) == AlignItems::LastBaseline;
                item_ascent[ii] = Some(grid_item_y_baseline(child, crbox.margin_top, crbox.margin_bottom, last));
            }
        }
        let regrouped = baseline_groups(n_rows, item_ascent.iter().zip(row_spans.iter())
            .map(|(baseline, &(rs, re, _))| baseline.map(|b| (if b.end { re.saturating_sub(1).max(rs) } else { rs }, b)))
            .chain(subgrid_baselines.iter().map(|&member| Some(member))));
        for (row, regrouped) in row_baseline.iter_mut().zip(regrouped) {
            for (group, regrouped) in row.iter_mut().zip(regrouped) {
                if let Some((before, after)) = regrouped {
                    *group = Some(group.map_or((before, after), |(b, a)| (b.max(before), a.max(after))));
                }
            }
        }
    }) }

    // ── Second pass: position items ─────────────────────────────────────────

    let node_align_items = node.style.layout.align_items;
    let node_justify_items = node.style.layout.justify_items;
    let normal_items = {
        use crate::css::box_alignment::{AlignmentProperty, is_normal};
        (is_normal(&node.style, AlignmentProperty::JustifyItems), is_normal(&node.style, AlignmentProperty::AlignItems))
    };
    let node_align_safe = node.style.layout.align_safety & SAFETY_ALIGN_ITEMS != 0;
    let node_justify_safe = node.style.layout.align_safety & SAFETY_JUSTIFY_ITEMS != 0;
    let node_justify_physical = crate::css::box_alignment::is_left_or_right(&node.style,
        crate::css::box_alignment::AlignmentProperty::JustifyItems);
    let mut positioned_subgrid_context = None;
    for (ii, path) in item_indices.iter().enumerate() {
        if deferred_items.get(ii).copied().unwrap_or(false) { continue; }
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
        let vertical_item = child.style.box_parent_writing_mode != WritingMode::HorizontalTB;
        let item_box = |child: &WebCore| {
            let mut crbox = engine.res_box(&child.style, child_font, span_w, root_font_px);
            if vertical_item {
                engine.resolve_percentage_edges_against(child, &mut crbox, child_font, root_font_px, cell_h);
            }
            crbox
        };
        let crbox = item_box(child);

        // Check for subgrid child
        let child_is_subgrid = (child.style.layout.subgrid_columns || child.style.layout.subgrid_rows)
            && matches!(child.used_display(), Display::Grid | Display::InlineGrid);

        if child_is_subgrid {
            own_frame(|| {
            let used_box = allocated_subgrid_item_box(engine, child, &crbox, span_w, cell_h,
                node_justify_items, node_align_items, child_font, root_font_px);
            with_pass_subgrid_context(&mut positioned_subgrid_context, (cs, ce), (rs, re),
                (!collapsed[0].is_empty() || !collapsed[1].is_empty()).then(|| [
                    subgrid_span_line_names(&col_line_names, &collapsed[0], (cs, ce), origins[0]),
                    subgrid_span_line_names(&row_line_names, &collapsed[1], (rs, re), origins[1])]),
                || SubgridContext {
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
                parent_collapsed: !collapsed[0].is_empty() || !collapsed[1].is_empty(),
                parent_rtl: is_rtl,
                x_baselines: Default::default(),
            }, |sctx| {
                let id = child.node_id;
                let stored = child.style.layout.subgrid_rows && rs < re && re <= row_baseline.len();
                if stored {
                    SUBGRID_ROW_BASELINES.with(|groups| groups.borrow_mut().insert(id, row_baseline[rs..re].to_vec()));
                }
                let previous_cols = child.style.layout.subgrid_columns
                    .then(|| store_subgrid_col_baselines(id, &col_baseline, (cs, ce)));
                let height = layout_grid_subgrid(engine, child, &used_box, sctx, ix, iy, font_px, root_font_px);
                if stored { SUBGRID_ROW_BASELINES.with(|groups| groups.borrow_mut().remove(&id)); }
                if let Some(previous) = previous_cols { restore_subgrid_col_baselines(id, previous); }
                height
            });
            // Align subgrid box within its cell
            let dx_align = if child.style.layout.subgrid_columns { 0.0 } else {
                grid_inline_alignment_offset(child, effective_justify_self(child, node_justify_items),
                    span_w, used_box.margin_left, used_box.margin_right, node_justify_safe,
                    grid_justify_rtl(child, is_rtl, node_justify_physical))
            };
            let dy_align = if child.style.layout.subgrid_rows { 0.0 } else {
                match effective_align_self_grid(child, node_align_items) {
                    AlignItems::Baseline | AlignItems::LastBaseline if !grid_has_auto_block_margin(child) =>
                        item_ascent.get(ii).copied().flatten().and_then(|b| baseline_shift(b,
                            row_baseline.get(if b.end { re - 1 } else { rs })?[b.end as usize], cell_h,
                            child.layout.border_rect.h + used_box.margin_top + used_box.margin_bottom))
                            .unwrap_or(0.0),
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
            if matches!(child.style.box_.position, Position::Relative | Position::Sticky) {
                let rtl = child.style.text.direction == Direction::RTL;
                apply_relative_offset_in(engine, child, child_font, span_w, Some(cell_h), rtl, root_font_px);
            }
            });
            continue;
        }

        let (eff_justify, eff_align, saved_w, stretch_height, reuse_measurement) = own_frame(|| {
        // Handle justify-self / align-self
        let (eff_justify, eff_align, block_level_width) = grid_item_normal_alignment(engine, child,
            effective_justify_self(child, node_justify_items), effective_align_self_grid(child, node_align_items),
            normal_items);
        let saved_w = if !block_level_width && child.style.box_.width.is_auto()
            && child.style.box_.width.intrinsic().is_none() {
            let measured_w = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                child.layout.border_rect.w
            } else {
                child.layout.content_rect.w
            };
            // A vertical item's width is its block size: laid out in its
            // area's height it is already content-sized; its horizontal
            // min/max-content widths would size one unwrapped line (WPT
            // `grid-column-axis-self-baseline-synthesized-001`: a vertical
            // grid's two-line item is 125px wide, not 75px).
            let css_w = if eff_justify == AlignItems::Stretch {
                stretched_grid_item_content_width(span_w, &crbox, child.style.box_.box_sizing)
            } else if !inline_axis_is_horizontal(child.style.text.writing_mode) {
                measured_w
            } else {
                fitted_grid_item_css_width(engine, child, &crbox, span_w, font_px, root_font_px)
            };
            let css_w = if let CssLength::CalcSize(_) = &child.style.box_.width {
                grid_item_calc_size_css(engine, child, &child.style.box_.width, css_w, crbox.inner_h_space(), span_w,
                    font_px, root_font_px)
            } else { css_w };
            // An unstretched item whose area changed width since it was
            // measured (a column grown by baseline shims) keeps its fitted
            // width: laid out again at the new width with `width: auto` it
            // would fill the area (WPT `grid-self-baseline-not-applied-if-
            // sizing-cyclic-dependency-002`: a 390px max-content item in a
            // column grown to 425px by its 35px shim stays 390px).
            let area_changed = eff_justify != AlignItems::Stretch
                && (child.layout.last_containing_width - span_w).abs() >= 0.01;
            if (css_w - measured_w).abs() <= 0.01 && !area_changed {
                None
            } else {
                let saved = child.style.box_.width.clone();
                std::sync::Arc::make_mut(&mut child.style).box_.width = CssLength::Px(css_w);
                child.layout.layout_dirty = true;
                Some(saved)
            }
        } else {
            None
        };

        // Stretch align-self: set explicit height and re-layout
        let stretch_height = if eff_align == AlignItems::Stretch
            && child.style.box_.height.is_auto()
            && child.style.box_.height.intrinsic().is_none()
        {
            // Compute the height value to assign to child.style.height.
            // resolve_box will later interpret this through box-sizing:
            //   border-box → subtracts padding+border from the assigned value
            //   content-box → uses the assigned value as-is
            // So for border-box we pass (cell_h - margins) and let resolve_box
            // subtract padding+border. For content-box we subtract them ourselves.
            let css_h = if child.style.box_.box_sizing == BoxSizing::BorderBox {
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
            let css_h = if let CssLength::CalcSize(_) = &child.style.box_.height {
                grid_item_calc_size_css(engine, child, &child.style.box_.height, css_h, crbox.inner_v_space(), cell_h,
                    font_px, root_font_px)
            } else { css_h };
            let measured_h = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                child.layout.border_rect.h
            } else {
                child.layout.content_rect.h
            };
            // css-grid-1 §11 note: a stretched item's size is definite, so a
            // percentage block size inside it resolves against it even when
            // the stretch does not change the measured height (WPT
            // css-flexbox `dynamic-grid-flex-abspos`).
            ((css_h - measured_h).abs() > 0.01 || children_use_percentage_block_size(child)).then_some(css_h)
        } else {
            None
        };
        let reuse_measurement = saved_w.is_none()
            && stretch_height.is_none()
            && !child.layout.layout_dirty
            && !child.has_dirty_layout_descendant
            && (child.layout.last_containing_width - span_w).abs() < 0.01
            && matches!(child.style.box_.position, Position::Static | Position::Relative)
            && !subtree_uses_percentage_block_size(child);
        (eff_justify, eff_align, saved_w, stretch_height, reuse_measurement)
        });
        if let Some(css_h) = stretch_height {
            #[cfg(test)]
            own_frame(|| crate::frame::inset_animation_work_tests::table_trace("grid-stretch", child, None,
                || serde_json::json!({"span_width": span_w, "cell_height": cell_h,
                    "assigned_css_height": css_h})));
            let saved_h = child.style.box_.height.clone();
            std::sync::Arc::make_mut(&mut child.style).box_.height = CssLength::Px(css_h);
            child.layout.layout_dirty = true;
            engine.layout_box(
                child,
                &Constraints::with_height(span_w, cell_h, ix, iy, font_px, root_font_px)
                    .with_independent_formatting_context(),
            );
            std::sync::Arc::make_mut(&mut child.style).box_.height = saved_h;
        } else if !reuse_measurement {
            #[cfg(test)]
            own_frame(|| crate::frame::inset_animation_work_tests::table_trace("grid-final-no-reuse", child, None,
                || serde_json::json!({"span_width": span_w, "cell_height": cell_h,
                    "saved_width": saved_w.is_some(),
                    "percentage_block_size": subtree_uses_percentage_block_size(child)})));
            engine.layout_box(
                child,
                &Constraints::with_height(span_w, cell_h, ix, iy, font_px, root_font_px)
                    .with_independent_formatting_context(),
            );
        }
        if let Some(saved) = saved_w {
            std::sync::Arc::make_mut(&mut child.style).box_.width = saved;
        }

        own_frame(|| {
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
            item_box(child)
        };
        if eff_justify == AlignItems::Stretch
            && child.style.box_.width.is_auto()
            && child.style.box_.width.intrinsic().is_none()
        {
            let mut stretched_box = crbox;
            stretched_box.content_width = Some((span_w - crbox.h_space()).max(0.0));
            if let CssLength::CalcSize(_) = &child.style.box_.width { stretched_box.content_width = stretched_box.content_width.map(|w| super::calc_size_through(engine, &child.style.box_.width, &child.style, w, crbox.inner_h_space(), span_w, child_font, root_font_px)); }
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

        // css-align-3 §9.2 in x: a vertical item with `align-content: [last]
        // baseline` keeps its self-aligned box; its content moves right by
        // its group shim (an item aligned from the right keeps its content
        // at the left and grows at the right), and the box grows to hold it
        // (WPT `grid-item-content-baseline-001`: `vertical-lr` items of a
        // horizontal grid, and of a vertical one).
        if !matches!(eff_justify, AlignItems::Baseline | AlignItems::LastBaseline)
            && item_x_content_baseline.get(ii).copied().unwrap_or(false)
            && let Some(b) = item_x_baseline.get(ii).copied().flatten()
            && let Some((before, after)) = col_baseline.get(baseline_column(b, cs, ce, n_cols_actual, is_rtl))
                .and_then(|groups| groups[b.end as usize])
        {
            let natural = b.before + b.after;
            let outer = child.layout.border_rect.w + crbox.margin_left + crbox.margin_right;
            let (left, right, grow) = if b.end {
                let shim = (after - b.after).max(0.0);
                let room = outer - natural - shim;
                (room.max(0.0), shim, (-room).max(0.0))
            } else {
                let shim = (before - b.before).max(0.0);
                (shim, 0.0, (natural + shim - outer).max(0.0))
            };
            shift_grid_item_content_x(child, left, right, grow);
        }
        let x_baseline = matches!(eff_justify, AlignItems::Baseline | AlignItems::LastBaseline)
            .then(|| item_x_baseline.get(ii).copied().flatten()).flatten()
            .and_then(|b| baseline_shift(b, col_baseline.get(baseline_column(b, cs, ce, n_cols_actual, is_rtl))?
                [b.end as usize], cell_w,
                child.layout.border_rect.w + crbox.margin_left + crbox.margin_right));
        let dx_align = x_baseline.unwrap_or_else(|| grid_inline_alignment_offset(
            child,
            eff_justify,
            cell_w,
            crbox.margin_left,
            crbox.margin_right,
            node_justify_safe,
            grid_justify_rtl(child, is_rtl, node_justify_physical),
        ));
        // css-align-3 §9.2: an item with `align-content: [last] baseline`
        // keeps its self-aligned box; its content moves by its group shim,
        // and the box grows to hold it (WPT `grid-item-content-baseline-*`).
        if !matches!(eff_align, AlignItems::Baseline | AlignItems::LastBaseline)
            && item_content_baseline.get(ii).copied().unwrap_or(false)
            && let Some(b) = item_ascent.get(ii).copied().flatten()
            && let Some((before, after)) = row_baseline.get(if b.end { re - 1 } else { rs })
                .and_then(|groups| groups[b.end as usize])
        {
            let natural = row_spans.get(ii).map_or(0.0, |span| span.2);
            let outer = child.layout.border_rect.h + crbox.margin_top + crbox.margin_bottom;
            let (shift, grow) = if b.end {
                let room = outer - natural - (after - b.after);
                (room.max(0.0), (-room).max(0.0))
            } else {
                let shim = (before - b.before).max(0.0);
                (shim, (natural + shim - outer).max(0.0))
            };
            shift_grid_item_content(child, shift, grow);
        }
        let dy_align = match eff_align {
            // Box Alignment §9: a first-baseline item moves down by its
            // group's largest ascent minus its own; a last-baseline item sits
            // at the end of its area, raised by its group's largest descent
            // minus its own.
            AlignItems::Baseline | AlignItems::LastBaseline if !grid_has_auto_block_margin(child) => {
                let outer = child.layout.border_rect.h + crbox.margin_top + crbox.margin_bottom;
                // A non-participating item (cyclic size) takes the fallback:
                // `safe start` for `baseline`, `safe end` for `last baseline`
                // (css-align-3 §4.2).
                item_ascent.get(ii).copied().flatten().and_then(|b| baseline_shift(b,
                    row_baseline.get(if b.end { re - 1 } else { rs })?[b.end as usize], cell_h, outer))
                    .unwrap_or_else(|| if eff_align == AlignItems::LastBaseline {
                        (cell_h - outer).max(0.0) } else { 0.0 })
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
        if matches!(child.style.box_.position, Position::Relative | Position::Sticky) {
            // css-grid-2 §9: the grid area is the containing block, and its
            // height is definite, so a percentage `top` resolves against it.
            let rtl = child.style.text.direction == Direction::RTL;
            apply_relative_offset_in(engine, child, child_font, span_w, Some(cell_h), rtl, root_font_px);
        }
        });
    }

    // Finish in a frame of its own: abspos children lay out from here.
    own_frame(|| {
    let total_h = row_y.last().copied().unwrap_or(0.0) + row_heights.last().copied().unwrap_or(0.0);

    let ch = rbox
        .content_height
        .unwrap_or(late_height.or(intrinsic_grid_height).unwrap_or(total_h));

    // Collapsed margins: no pass-through
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
    node.layout.layout_dirty = false;
    let no_tracks = |template: &[GridTrackSize]| n_items == 0 && template.is_empty()
        && node.style.rare().grid_template_areas.is_empty();
    let empty = [no_tracks(&node.style.rare().grid_template_columns), no_tracks(&node.style.rare().grid_template_rows)];
    record_resolved_tracks(node, [col_px.as_slice(), row_heights.as_slice()], origins,
        [collapsed[0].as_slice(), collapsed[1].as_slice()], empty);
    record_grid_gap_rules(node, rule_widths, [(&col_x, &col_px), (&row_y, &row_heights)], &placements);

    // The grid area: from the first track's start edge to the last one's
    // end edge in each axis, gaps and distributed space included.
    let span = |starts: &[f32], sizes: &[f32]| starts.iter().zip(sizes)
        .fold(None, |bounds: Option<(f32, f32)>, (&start, &size)| {
            let (low, high) = bounds.unwrap_or((start, start + size));
            Some((low.min(start), high.max(start + size)))
        });
    let grid_area = span(&col_x, &col_px).zip(span(&row_y, &row_heights)).map(|((left, right), (top, bottom))|
        Rect::new(content_x + left, content_y + top, (right - left).max(0.0), (bottom - top).max(0.0)));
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
        grid_area,
    );
    export_grid_container_baselines(node, &item_indices, &placements, &deferred_items, node_align_items);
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
            explicit: [n_explicit_cols.saturating_sub(origins[0]) + collapsed[0].len(), n_explicit_rows],
            origins,
            collapsed: [&collapsed[0], &collapsed[1]],
        }),
    );
    result
    })
}

/// One item's baseline in one axis of a physical grid: the distances from
/// its start margin edge and to its end margin edge. `end` items align from
/// the end edge: last-baseline items in the block axis, and items whose
/// block-start side is the right in the row axis (css-align-3 §9.3).
#[derive(Clone, Copy, Debug, PartialEq)]
struct GridBaseline {
    before: f32,
    after: f32,
    end: bool,
}

/// A column subgrid's `justify-self: [last] baseline` item joins its
/// parent's row-axis baseline-sharing group (css-grid-2 §9; WPT `subgrid/
/// subgrid-baseline-006/008/009`). Measured while the parent sizes its
/// columns, it reports through `SubgridContext::x_baselines`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn record_subgrid_x_member(child: &WebCore, cr: &ResolvedBox, ctx: &SubgridContext, rbox: &ResolvedBox,
    span: (usize, usize), n_cols: usize, sub_gap: f32, justify_items: AlignItems, rtl: bool)
{
    let justify = effective_justify_self(child, justify_items);
    if !matches!(justify, AlignItems::Baseline | AlignItems::LastBaseline)
        || child.style.spacing.margin_left.is_auto() || child.style.spacing.margin_right.is_auto()
    {
        return;
    }
    let b = grid_item_x_baseline(child, cr.margin_left, cr.margin_right, rtl, justify == AlignItems::LastBaseline,
        None);
    push_subgrid_x_member(ctx, rbox, span, n_cols, sub_gap, b);
}

/// Reports a row-axis baseline member of a column subgrid (local columns
/// `cs..ce` of `n`) in its parent's columns: in the subgrid's first and last
/// columns it gains the subgrid's margin, border and padding at that edge,
/// elsewhere half the gap difference, as a row subgrid's items do in the
/// block axis (`SUBGRID_BASELINE_MEMBERS`).
fn push_subgrid_x_member(ctx: &SubgridContext, rbox: &ResolvedBox, (cs, ce): (usize, usize), n: usize,
    sub_gap: f32, mut b: GridBaseline)
{
    let gap_delta = (sub_gap - ctx.col_gap) * 0.5;
    let left = rbox.margin_left + rbox.border_left + rbox.padding_left;
    let right = rbox.margin_right + rbox.border_right + rbox.padding_right;
    let ce = ce.min(n).max(cs + 1);
    // The parent's columns run from its start edge: the right one in RTL.
    let (start_edge, end_edge) = if ctx.parent_rtl { (right, left) } else { (left, right) };
    let start = if cs == 0 { start_edge } else { gap_delta };
    let end = if ce >= n { end_edge } else { gap_delta };
    if ctx.parent_rtl { b.after += start; b.before += end; } else { b.before += start; b.after += end; }
    ctx.x_baselines.borrow_mut().push((ctx.col_span.0 + cs, ctx.col_span.0 + ce, b));
}

/// A grid's row-axis baseline-sharing groups per column: its items', its
/// column subgrids' reported members (`subgrid_members`, in its columns),
/// and, for a column subgrid on the fixed-track path, its parent's groups
/// over its columns (`SUBGRID_COL_BASELINES`), which its items share.
#[inline(never)]
fn column_baseline_groups(n: usize, baselines: &[Option<GridBaseline>],
    placements: &[(usize, usize, usize, usize)], subgrid_members: &[(usize, usize, GridBaseline)], rtl: bool,
    id: u32) -> Vec<[Option<(f32, f32)>; 2]>
{
    let mut groups = baseline_groups(n, baselines.iter().zip(placements.iter())
        .map(|(baseline, &(cs, ce, _, _))| baseline.map(|b| (baseline_column(b, cs, ce, n, rtl), b)))
        .chain(subgrid_members.iter().map(|&(cs, ce, b)| Some((baseline_column(b, cs, ce, n, rtl), b)))));
    if baselines.iter().any(Option::is_some) {
        SUBGRID_COL_BASELINES.with(|outer| if let Some(outer) = outer.borrow().get(&id) {
            for (column, outer) in groups.iter_mut().zip(outer) {
                for (group, outer) in column.iter_mut().zip(outer) {
                    if let Some((before, after)) = *outer {
                        *group = Some(group.map_or((before, after), |(b, a)| (b.max(before), a.max(after))));
                    }
                }
            }
        });
    }
    groups
}

/// A column subgrid on the fixed-track path exports its row-axis baseline
/// items (and its own column subgrids' members) in its own columns, once its
/// groups are final, when its parent asked for them (`SUBGRID_X_MEMBERS_OUT`).
#[inline(never)]
fn export_subgrid_x_members(id: u32, baselines: &[Option<GridBaseline>],
    placements: &[(usize, usize, usize, usize)], subgrid_members: &[(usize, usize, GridBaseline)])
{
    SUBGRID_X_MEMBERS_OUT.with(|out| if let Some(out) = out.borrow_mut().get_mut(&id) {
        out.clear();
        out.extend(baselines.iter().zip(placements).filter_map(|(b, &(cs, ce, _, _))| b.map(|b| (cs, ce, b))));
        out.extend_from_slice(subgrid_members);
    });
}

/// Takes what `export_subgrid_x_members` left for subgrid `id` (restoring
/// the entry's previous value) and reports it in the parent's columns.
#[inline(never)]
fn report_subgrid_x_members(ctx: &SubgridContext, rbox: &ResolvedBox, id: u32,
    previous: Option<Vec<(usize, usize, GridBaseline)>>, gap: f32, n: usize, reversed: bool)
{
    let members = SUBGRID_X_MEMBERS_OUT.with(|out| {
        let mut out = out.borrow_mut();
        match previous { Some(previous) => out.insert(id, previous), None => out.remove(&id) }
    }).unwrap_or_default();
    for (cs, ce, b) in members {
        let (cs, ce) = (cs.min(n.saturating_sub(1)), ce.min(n).max(cs + 1));
        let span = if reversed { (n - ce, n - cs) } else { (cs, ce) };
        push_subgrid_x_member(ctx, rbox, span, n, gap, b);
    }
}

/// Hands a column subgrid the parent's row-axis groups over its columns
/// `cs..ce` (`SUBGRID_COL_BASELINES`); returns what the entry held.
#[inline(never)]
fn store_subgrid_col_baselines(id: u32, groups: &[[Option<(f32, f32)>; 2]], (cs, ce): (usize, usize))
    -> Option<Vec<[Option<(f32, f32)>; 2]>>
{
    let span = groups.get(cs..ce.min(groups.len()))?;
    if span.iter().all(|group| group.iter().all(Option::is_none)) {
        return SUBGRID_COL_BASELINES.with(|map| map.borrow_mut().remove(&id));
    }
    SUBGRID_COL_BASELINES.with(|map| map.borrow_mut().insert(id, span.to_vec()))
}

fn restore_subgrid_col_baselines(id: u32, previous: Option<Vec<[Option<(f32, f32)>; 2]>>) {
    SUBGRID_COL_BASELINES.with(|map| {
        let mut map = map.borrow_mut();
        match previous { Some(previous) => { map.insert(id, previous); } None => { map.remove(&id); } }
    });
}

/// css-grid-2 §12.5 for the row-axis baseline members of column subgrids:
/// a member's shim counts in its single content-sized column, like an
/// item's (`column_baseline_groups`).
#[inline(never)]
fn subgrid_member_column_shims(grown: &mut [f32], members: &[(usize, usize, GridBaseline)],
    groups: &[[Option<(f32, f32)>; 2]], tracks: &[GridTrackSize], auto: &GridTrackSize)
{
    for &(cs, ce, b) in members {
        if ce != cs + 1 || cs >= grown.len() { continue; }
        let track = tracks.get(cs).unwrap_or(auto);
        let max_kind = if track.kind == GridTrackKind::MinMax { track.max_kind } else { track.kind };
        if !matches!(max_kind, GridTrackKind::Auto | GridTrackKind::MinContent | GridTrackKind::MaxContent) {
            continue;
        }
        let Some(group) = groups.get(cs) else { continue };
        if let Some(shift) = baseline_shift(b, group[b.end as usize], 0.0, b.before + b.after) {
            let need = if b.end { -shift } else { shift + b.before + b.after };
            if need > grown[cs] + 0.01 { grown[cs] = need; }
        }
    }
}

/// The largest `before` and `after` of every baseline-sharing group, per
/// track, as `[start-aligned, end-aligned]` groups.
fn baseline_groups(tracks: usize, members: impl Iterator<Item = Option<(usize, GridBaseline)>>)
    -> Vec<[Option<(f32, f32)>; 2]>
{
    let mut groups = vec![[None; 2]; tracks];
    for (track, b) in members.flatten() {
        let Some(slot) = groups.get_mut(track) else { continue };
        let slot = &mut slot[b.end as usize];
        *slot = Some(slot.map_or((b.before, b.after), |(before, after): (f32, f32)|
            (before.max(b.before), after.max(b.after))));
    }
    groups
}

/// The offset of an item's margin box from the start of its area that puts
/// its baseline on its group's: from the start edge, or for `end` items from
/// the end edge of an area `cell` long, for an item `outer` long.
fn baseline_shift(b: GridBaseline, group: Option<(f32, f32)>, cell: f32, outer: f32) -> Option<f32> {
    let (before, after) = group?;
    Some(if b.end { cell - outer - (after - b.after) } else { before - b.before })
}

/// Column x offsets from the content box's left edge: from the left in an
/// LTR grid, from the right (start) edge leftwards in an RTL one, with
/// `step_gap` (gap plus distributed space) between tracks.
fn grid_column_positions(col_px: &[f32], step_gap: f32, offset: f32, rtl: bool, content_w: f32) -> Vec<f32> {
    let mut xs = vec![0.0f32; col_px.len()];
    if rtl {
        let total = col_px.iter().sum::<f32>() + step_gap * col_px.len().saturating_sub(1) as f32;
        let start_edge = if content_w.is_finite() && content_w > 0.0 { content_w } else { total };
        let mut cx = start_edge - offset;
        for (x, w) in xs.iter_mut().zip(col_px) {
            cx -= w;
            *x = cx;
            cx -= step_gap;
        }
    } else {
        let mut cx = offset;
        for (x, w) in xs.iter_mut().zip(col_px) {
            *x = cx;
            cx += w + step_gap;
        }
    }
    xs
}

/// An item's `align-content` baseline keyword: `Some(false)` for
/// `[first] baseline`, `Some(true)` for `last baseline`.
fn grid_content_baseline(style: &ComputedStyle) -> Option<bool> {
    use crate::css::box_alignment::{AlignmentKeyword, AlignmentProperty};
    let value = style.rare().box_alignment.as_ref()?[AlignmentProperty::AlignContent.index()]?;
    match value.keyword {
        AlignmentKeyword::Baseline => Some(false),
        AlignmentKeyword::LastBaseline => Some(true),
        _ => None,
    }
}

/// Moves an item's content down by `shift` inside its box (as extra
/// block-start padding would) and grows the box by `grow` at its end.
fn shift_grid_item_content(child: &mut WebCore, shift: f32, grow: f32) {
    if shift > 0.0 {
        shift_rects(child, 0.0, shift);
        let layout = &mut child.layout;
        for rect in [&mut layout.padding_rect, &mut layout.border_rect, &mut layout.margin_rect] {
            rect.y -= shift;
        }
        layout.content_rect.h = (layout.content_rect.h - shift).max(0.0);
        for rect in &mut layout.box_fragments { rect.y -= shift; }
    }
    if grow > 0.0 {
        let layout = &mut child.layout;
        for rect in [&mut layout.content_rect, &mut layout.padding_rect, &mut layout.border_rect,
            &mut layout.margin_rect] {
            rect.h += grow;
        }
    }
}

/// `shift_grid_item_content` in x: the item's content box loses `left`
/// at its left and `right` at its right (shim padding), and the box grows
/// by `grow` at its right. Lines of a `vertical-rl` or `sideways-rl` box
/// hang from its content box's right edge (`InlineFlowGeometry`), so its
/// content follows that edge; other content follows the left one.
fn shift_grid_item_content_x(child: &mut WebCore, left: f32, right: f32, grow: f32) {
    if left <= 0.0 && right <= 0.0 && grow <= 0.0 { return; }
    let right_anchored = matches!(child.style.text.writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL);
    let moved = if right_anchored { grow - right } else { left };
    if moved != 0.0 {
        shift_rects(child, moved, 0.0);
        let layout = &mut child.layout;
        for rect in [&mut layout.content_rect, &mut layout.padding_rect, &mut layout.border_rect,
            &mut layout.margin_rect] {
            rect.x -= moved;
        }
    }
    let layout = &mut child.layout;
    layout.content_rect.x += left;
    layout.content_rect.w = (layout.content_rect.w + grow - left - right).max(0.0);
    for rect in [&mut layout.padding_rect, &mut layout.border_rect, &mut layout.margin_rect] {
        rect.w += grow;
    }
}

/// A track whose size does not depend on its items: fixed lengths, and
/// percentages of a definite container size.
fn grid_track_is_fixed(track: &GridTrackSize, definite: bool) -> bool {
    // css-grid-2 §11.6: flexible tracks count as content-sized when the
    // container is indefinite in that axis.
    let fixed = |kind: GridTrackKind| matches!(kind, GridTrackKind::Fixed | GridTrackKind::Calc)
        || matches!(kind, GridTrackKind::Percent | GridTrackKind::Fractional) && definite;
    match track.kind {
        GridTrackKind::MinMax => fixed(track.min_kind) && fixed(track.max_kind),
        kind => fixed(kind),
    }
}

/// css-grid-1 §10.10 Grid Container Baselines, for a horizontal grid: the
/// first baseline comes from the items whose areas intersect the first
/// occupied row. If any of them takes part in first-baseline alignment it is
/// their shared baseline; otherwise it is the first such item's in grid order
/// (row-major), synthesized from its border-box bottom when it has none
/// (css-align-3 §9.1). The last baseline mirrors this with the last row,
/// `last baseline` items and the last item in grid order. They become the
/// box's `layout.baseline` (first) and `rare_geometry.grid_baselines`
/// (`grid_container_baseline`), which nested baseline searches read instead
/// of walking the items in document order.
fn export_grid_container_baselines(node: &mut WebCore, items: &[Vec<usize>],
    placements: &[(usize, usize, usize, usize)], deferred: &[bool], align_items: AlignItems)
{
    let horizontal = node.style.text.writing_mode == WritingMode::HorizontalTB && !node.style.box_.transposed_grid;
    if !horizontal && node.style.box_.transposed_grid {
        // A vertical grid's baselines run in x, from its border-box left.
        let baselines = grid_container_x_baselines(node, items, placements, deferred);
        if baselines.is_some() || node.layout.rare_geometry.is_some() {
            node.layout.rare_geometry.get_or_insert_with(Default::default).grid_baselines =
                baselines.map(|lines| lines.map(Some));
        }
        return;
    }
    let baselines = if horizontal { grid_container_baselines(node, items, placements, deferred, align_items) }
        else { None };
    if let Some(baselines) = baselines {
        node.layout.baseline = node.layout.border_rect.y + baselines[0];
        // A baseline synthesized from an item's border box is the grid's
        // baseline all the same (css-grid-1 §10.10, css-align-3 §9.1), so
        // nested searches (an inline-block's last baseline, a flex or table
        // baseline) see it too: an inline-block holding a grid of one empty
        // item sits on that item's bottom edge, as with a flex container
        // (WPT `grid-baseline-002`, `-003`; Chrome 154).
        node.layout.rare_geometry.get_or_insert_with(Default::default).grid_baselines =
            Some(baselines.map(Some));
    } else if let Some(rare) = node.layout.rare_geometry.as_mut() {
        rare.grid_baselines = None;
    }
}

fn grid_container_baselines(node: &WebCore, items: &[Vec<usize>],
    placements: &[(usize, usize, usize, usize)], deferred: &[bool], align_items: AlignItems) -> Option<[f32; 2]>
{
    let in_flow: Vec<usize> = (0..items.len().min(placements.len()))
        .filter(|&i| !deferred.get(i).copied().unwrap_or(false)).collect();
    let first_row = in_flow.iter().map(|&i| placements[i].2).min()?;
    let last_row = in_flow.iter().map(|&i| placements[i].3.max(placements[i].2 + 1)).max()?;
    let baseline = |last: bool| {
        let mut members: Vec<usize> = in_flow.iter().copied().filter(|&i| {
            let (_, _, rs, re) = placements[i];
            if last { re.max(rs + 1) == last_row } else { rs == first_row }
        }).collect();
        // Grid order: row-major, then order-modified document order (stable).
        members.sort_by_key(|&i| (placements[i].2, placements[i].0));
        // css-grid-2 §10.10: the row's baseline-sharing group, whichever
        // kind it is, gives the container's baseline; the group of the
        // same kind wins when the row has both (WPT `grid-align-baseline-
        // grid-001`: a `first baseline` grid's last baseline is its last
        // row's shared line, which Chrome 154 also gives). An item shares
        // the group of its start row (first baseline) or end row (last
        // baseline), so a spanning `last baseline` item is not in the
        // first row's group (WPT `grid-baseline-004`: the first row's
        // baseline then falls to the first item in grid order).
        let participant_of = |wanted: AlignItems| members.iter().copied().find(|&i| {
            let child = grid_child_ref(node, &items[i]);
            let (_, _, rs, re) = placements[i];
            let group_row = if wanted == AlignItems::LastBaseline { re.max(rs + 1) - 1 } else { rs };
            group_row == if last { last_row - 1 } else { first_row }
                && effective_align_self_grid(child, align_items) == wanted && !grid_has_auto_block_margin(child)
        });
        let participant = participant_of(if last { AlignItems::LastBaseline } else { AlignItems::Baseline })
            .map(|i| (i, last))
            .or_else(|| participant_of(if last { AlignItems::Baseline } else { AlignItems::LastBaseline })
                .map(|i| (i, !last)));
        let (pick, last) = participant
            .or((if last { members.last().copied() } else { members.first().copied() }).map(|i| (i, last)))?;
        let child = grid_child_ref(node, &items[pick]);
        let item = grid_item_y_baseline(child, 0.0, 0.0, last);
        Some(child.layout.border_rect.y + item.before - node.layout.border_rect.y)
    };
    Some([baseline(false)?, baseline(true)?])
}

/// css-grid-1 §10.10 for a vertical grid, laid out transposed: its rows
/// are the physical columns, so its first (last) baseline comes from the
/// items in the first (last) occupied column, a `justify-self` baseline
/// participant first, else the first (last) in grid order; synthesized ones
/// count too, as they place an inline grid on its line (WPT
/// `grid-container-baseline-001`: a vertical-rl inline grid sits on its
/// baseline-aligned empty item's left edge). Offsets from the border-box
/// left edge.
fn grid_container_x_baselines(node: &WebCore, items: &[Vec<usize>],
    placements: &[(usize, usize, usize, usize)], deferred: &[bool]) -> Option<[f32; 2]>
{
    let in_flow: Vec<usize> = (0..items.len().min(placements.len()))
        .filter(|&i| !deferred.get(i).copied().unwrap_or(false)).collect();
    let first_col = in_flow.iter().map(|&i| placements[i].0).min()?;
    let last_col = in_flow.iter().map(|&i| placements[i].1.max(placements[i].0 + 1)).max()?;
    let rtl = node.style.text.direction == Direction::RTL;
    let baseline = |last: bool| {
        let mut members: Vec<usize> = in_flow.iter().copied().filter(|&i| {
            let (cs, ce, _, _) = placements[i];
            if last { ce.max(cs + 1) == last_col } else { cs == first_col }
        }).collect();
        members.sort_by_key(|&i| (placements[i].0, placements[i].2));
        // The column's baseline-sharing group of either kind, as
        // `grid_container_baselines` (WPT `grid-align-baseline-grid-002`),
        // an item sharing its start (first) or end (last) column's group.
        let participant_of = |wanted: AlignItems| members.iter().copied().find(|&i| {
            let child = grid_child_ref(node, &items[i]);
            let (cs, ce, _, _) = placements[i];
            let group_col = if wanted == AlignItems::LastBaseline { ce.max(cs + 1) - 1 } else { cs };
            group_col == if last { last_col - 1 } else { first_col }
                && effective_justify_self(child, node.style.layout.justify_items) == wanted
                && !child.style.spacing.margin_left.is_auto() && !child.style.spacing.margin_right.is_auto()
        });
        let participant = participant_of(if last { AlignItems::LastBaseline } else { AlignItems::Baseline })
            .map(|i| (i, last))
            .or_else(|| participant_of(if last { AlignItems::Baseline } else { AlignItems::LastBaseline })
                .map(|i| (i, !last)));
        let (pick, last) = participant
            .or((if last { members.last().copied() } else { members.first().copied() }).map(|i| (i, last)))?;
        let child = grid_child_ref(node, &items[pick]);
        let item = grid_item_x_baseline(child, 0.0, 0.0, rtl, last, None);
        Some(child.layout.border_rect.x + item.before - node.layout.border_rect.x)
    };
    Some([baseline(false)?, baseline(true)?])
}

/// A vertical grid's exported first or last baseline in document x
/// (`grid_container_x_baselines`); `None` for other boxes.
pub(crate) fn grid_container_baseline_x(node: &WebCore, last: bool) -> Option<f32> {
    if !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
        || inline_axis_is_horizontal(node.style.text.writing_mode) && !node.style.box_.transposed_grid { return None; }
    let baselines = node.layout.rare_geometry.as_ref()?.grid_baselines?;
    baselines[last as usize].map(|x| node.layout.border_rect.x + x)
}

/// A grid container's exported first or last baseline in document y
/// (`export_grid_container_baselines`): `None` when it exported none (not a
/// laid-out horizontal grid with items); the inner `Option` is kept for the
/// callers' `Some(None)` protocol, and is always `Some` for a grid.
pub(crate) fn grid_container_baseline(node: &WebCore, last: bool) -> Option<Option<f32>> {
    if !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
        || !inline_axis_is_horizontal(node.style.text.writing_mode) { return None; }
    // A vertical grid laid out transposed (a subgrid read mid-layout) holds
    // x baselines (WPT `subgrid/repeat-auto-fill-006`, `grid-gap-008`).
    if node.style.box_.transposed_grid { return None; }
    let baselines = node.layout.rare_geometry.as_ref()?.grid_baselines?;
    Some(baselines[last as usize].map(|y| node.layout.border_rect.y + y))
}

/// Whether a horizontal item has a first (last) line box to align by, so its
/// baseline does not depend on its size. Only an item whose baseline is
/// synthesized from a size that depends on a content-sized track is cyclic
/// (css-grid-1 §10.6 / css-align-3 §9.3; WPT `grid-self-baseline-not-applied-
/// if-sizing-cyclic-dependency-003`: a `height: 50%` item with text in a
/// `minmax(0px, 1fr)` row of an inline grid still aligns, at 56px; `-001`:
/// empty `height: 200%` items do not; Chrome 154). Self-alignment only:
/// a content-baseline (`align-content: baseline`) item with a percentage
/// height keeps its fallback (WPT `grid-baseline-align-cycles-001`).
fn grid_item_has_natural_y_baseline(child: &WebCore, last: bool) -> bool {
    inline_axis_is_horizontal(child.style.text.writing_mode) && if last {
        crate::layout::block::find_last_in_flow_baseline(child).is_some()
    } else {
        crate::layout::flex::first_baseline_offset(child).is_some()
    }
}

/// A grid item's baseline in the block (y) axis. A horizontal item uses its
/// first or last line box; an item without one, or orthogonal to the grid,
/// synthesizes it from its border-box bottom (css-align-3 §9.1).
fn grid_item_y_baseline(child: &WebCore, margin_top: f32, margin_bottom: f32, last: bool) -> GridBaseline {
    let border = child.layout.border_rect;
    let top = border.y - margin_top;
    let outer = border.h + margin_top + margin_bottom;
    // css-align-3 §9.1: a scroll container's baseline is its content's in
    // the initial scroll position, clamped to its border box (WPT
    // `grid-align-baseline-overflow-001`: content pushed 200px down or up
    // by a margin puts the baseline at the border-box bottom or top;
    // Chrome 154).
    let scroll = {
        let (x, y) = child.used_overflow();
        !matches!(x, Overflow::Visible | Overflow::Clip) || !matches!(y, Overflow::Visible | Overflow::Clip)
    };
    let y = inline_axis_is_horizontal(child.style.text.writing_mode).then(|| if last && scroll {
        crate::layout::block::find_last_in_flow_baseline_unscrolled(child)
    } else if last {
        crate::layout::block::find_last_in_flow_baseline(child)
    } else {
        crate::layout::flex::first_baseline_offset(child).map(|offset| offset + child.layout.margin_rect.y)
    }).flatten().map(|y| if scroll { y.clamp(border.y, border.bottom()) } else { y }).unwrap_or_else(|| {
        // A vertical grid (laid out transposed, this being its inline axis)
        // aligns on central baselines, so a box without one here is
        // synthesized at its centre; a horizontal or sideways grid uses the
        // border-box bottom (WPT `grid-justify-baseline-003`/`-004`: a
        // vertical-lr item of a vertical-lr grid centres on the `last
        // baseline` group; Chrome 154).
        let parent = child.style.box_parent_writing_mode;
        let central = matches!(parent, WritingMode::VerticalRL | WritingMode::VerticalLR)
            && child.style.text.text_orientation != TextOrientation::Sideways;
        if central { border.y + border.h / 2.0 } else { border.bottom() }
    });
    GridBaseline { before: y - top, after: top + outer - y, end: last }
}

/// A grid item's baseline in the row (x) axis: a vertical item's first line
/// baseline, with items whose block-start side is the right aligning from
/// the right edge; a horizontal item synthesizes it from its border-box left
/// edge (Chrome 154, as in vertical flex lines).
fn grid_item_x_baseline(child: &WebCore, margin_left: f32, margin_right: f32, rtl: bool, last: bool,
    border_w: Option<f32>) -> GridBaseline
{
    let mut border = child.layout.border_rect;
    if let Some(width) = border_w { border.w = width; }
    let left = border.x - margin_left;
    let outer = border.w + margin_left + margin_right;
    let mode = child.style.text.writing_mode;
    let vertical = !inline_axis_is_horizontal(mode);
    // A horizontal item in a horizontal RTL grid synthesizes at its start
    // (right) edge and aligns from there (Chrome 154: a lone 50px item in a
    // 200px RTL column sits at the right). Transposed vertical-rl grids
    // reach here as RTL too; their horizontal items keep the left edge but
    // align from the right, the grid's block-start side (WPT
    // `grid-self-baseline-vertical-rl-003`: the widest item ends at the
    // row's right edge, the others share its left edge).
    let right_start = !vertical && rtl && child.style.box_parent_writing_mode == WritingMode::HorizontalTB;
    // css-align-3 §9.1: a scroll container's baseline is its content's in the
    // initial scroll position, clamped to its border box (WPT
    // `grid-align-baseline-overflow-002`: content pushed out by a -200px
    // block-start margin puts the baseline at the border-box edge).
    let scroll = {
        let (ox, oy) = child.used_overflow();
        !matches!(ox, Overflow::Visible | Overflow::Clip) || !matches!(oy, Overflow::Visible | Overflow::Clip)
    };
    // A vertical item without a line box synthesizes its baseline: in a
    // vertical grid (laid out transposed, x being its block axis), whose
    // baselines are central, at its centre, as `grid_item_y_baseline` does in
    // the other axis (WPT `subgrid/subgrid-baseline-006`/`-008`: an empty
    // 30px `vertical-rl` item centres on its group's baseline; Chrome 154);
    // elsewhere at its left edge (`-009`).
    let synthesized = || if vertical
        && matches!(child.style.box_parent_writing_mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
        && child.style.text.text_orientation != TextOrientation::Sideways
    { border.x + border.w / 2.0 } else { border.x };
    let x = if right_start { border.right() } else {
        vertical.then(|| vertical_baseline_x(child, last)).flatten()
            .map(|x| if scroll { x.clamp(border.x, border.right()) } else { x }).unwrap_or_else(synthesized)
    };
    // css-align-3 §9.1: a box whose block flow opposes another's has the
    // opposite baseline-alignment preference, so a vertical-rl item's first
    // baseline shares a group with a vertical-lr item's last one: both align
    // from the right (WPT `grid-justify-baseline-002`).
    GridBaseline { before: x - left, after: left + outer - x,
        end: if vertical { (block_start_side(mode) == PhysicalSide::Right) != last } else { rtl } }
}

/// The column whose baseline-sharing group a column-axis item joins: its
/// start column, or for an item aligned from the right its rightmost one
/// (css-align-3 §9.3; WPT `grid-justify-baseline-005`: a spanning vertical-rl
/// item shares the group of the item in its last column).
fn baseline_column(b: GridBaseline, cs: usize, ce: usize, cols: usize, rtl: bool) -> usize {
    let cs = cs.min(cols.saturating_sub(1));
    let last = ce.min(cols).max(cs + 1) - 1;
    if b.end != rtl { last } else { cs }
}

/// A vertical box's first or last baseline x (css-align-3 §9.1): its first
/// or last line box's; a vertical flex container's comes from the item at
/// the start or end of its first or last flex line (`vertical_flex_baseline_x`);
/// other boxes take their first or last in-flow child's that has one.
/// The descendant whose line took its ancestor's line clamp.
fn flagged_clamp_line_owner(node: &WebCore) -> Option<&WebCore> {
    node.children.iter().find_map(|child| {
        if child.layout.line_cache.iter().any(|line| line.has_clamped_continuation) { return Some(child); }
        flagged_clamp_line_owner(child)
    })
}

pub(crate) fn vertical_baseline_x(node: &WebCore, last: bool) -> Option<f32> {
    // A laid-out vertical flex container exported its own (css-flexbox-1 §8.5).
    if let Some(x) = crate::layout::flex::flex_container_baseline_x(node, last) { return Some(x); }
    // So did a vertical grid (css-grid-2 §10.10): its baseline-sharing
    // group's, not its first item's (WPT `grid-align-baseline-grid-002`: a
    // `start`-aligned first item does not supply the nested grid's baseline).
    if let Some(x) = grid_container_baseline_x(node, last) { return Some(x); }
    // A vertical multicol container's is taken over all its columns
    // (`vertical::multicol_baseline_x`, as `block::multicol_baseline`).
    if let Some(x) = crate::layout::inline_layout::vertical::multicol_baseline_x(node, !last) { return x; }
    // A line clamp's last baseline is its clamped line's (`block::last_visible_line`;
    // WPT `grid-align-baseline-line-clamp-002`/`-003`, last baseline).
    // A clamp container keeps only its kept lines, and its last one is its
    // last baseline even when the clamp point lies in a block inside its
    // inline flow (the `Block within inline` case). A block it clamps keeps
    // every line, and its clamped line supplies the baseline.
    // When the clamp point lies in a block inside its inline flow, that
    // block's flagged line is the last visible one (a vertical flow's
    // block-in-inline, `vertical::prepare_split_blocks`; Chrome 157 puts the
    // `Block within inline` item at offset-x 25, the third column).
    if last && node.layout.clamped_descendant_line()
        && let Some(owner) = flagged_clamp_line_owner(node)
        && let Some(x) = vertical_baseline_x(owner, true)
    {
        return Some(x);
    }
    let line = if !last { node.layout.line_cache.first() }
        else if node.style.clamp_lines().is_some() { node.layout.line_cache.last() }
        else { crate::layout::block::last_visible_line(node).or(node.layout.line_cache.last()) };
    if let (Some(geometry), Some(line)) = (node.layout.inline_flow_geometry(), line)
        && line.height > 0.0
    {
        let physical = geometry.physical_rect(node.layout.content_rect,
            Rect::new(line.x, line.y, line.width, line.height));
        let ascent = line.ascent;
        return Some(match geometry.writing_mode {
            WritingMode::SidewaysLR => physical.x + ascent,
            WritingMode::SidewaysRL => physical.right() - ascent,
            _ if node.style.text.text_orientation == TextOrientation::Sideways => physical.right() - ascent,
            // The central baseline is the middle of the strut's box (the
            // block's font, with its half-leading), measured from the
            // line-over (right) edge: a line that an atomic aligned to its
            // `top` or `bottom` made thicker keeps the strut at that edge
            // (WPT `grid-minimum-contribution-baseline-shim-vertical-lr`: with
            // `font-size: 0`, a `top` inline-block puts the baseline at the
            // line's right edge and a `bottom` one at its left; Chrome 154).
            _ => match line.strut {
                Some(strut) => physical.right() - (ascent - strut.ascent + strut.height / 2.0),
                None => physical.x + physical.w / 2.0,
            },
        });
    }
    if matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        && !inline_axis_is_horizontal(node.style.text.writing_mode)
    {
        return vertical_flex_baseline_x(node, last);
    }
    // A fieldset's rendered legend (its first in-flow `legend`, HTML
    // §15.3.13) sits in the border, not in the content whose lines give the
    // baselines (WPT `grid-align-baseline-fieldset-002`); a table's captions
    // are outside its rows (WPT `grid-align-baseline-table-002`).
    let legend = (node.tag == "fieldset").then(|| node.children.iter().position(|child| child.tag == "legend"
        && child.style.box_.float == Float::None
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed))).flatten();
    let in_flow = |(index, child): &(usize, &WebCore)| {
        !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && Some(*index) != legend && child.used_display() != Display::TableCaption
            && !child.layout.clamp_hidden
    };
    // CSS 2.1 §17.5.3: a row's baseline is its cells' first baseline, which
    // baseline-aligned cells share, so a table's last baseline is its last
    // row's first one (WPT `grid-align-baseline-table-002`: the `last
    // baseline` group sits on the last row's first line, Chrome 154).
    let row = node.used_display() == Display::TableRow;
    if last {
        node.children.iter().enumerate().rev().filter(in_flow).find_map(|(_, child)| vertical_baseline_x(child, !row))
    } else {
        node.children.iter().enumerate().filter(in_flow).find_map(|(_, child)| vertical_baseline_x(child, false))
    }
}

/// css-flexbox-1 §8.5 for a vertical flex container, in x: the flex line
/// holding its first (last) item; on it, an item taking part in first
/// (last) baseline alignment, else the startmost (endmost) item in the
/// container's own writing mode: the top (bottom) one in a row, the
/// block-start (block-end) one in a column (WPT
/// `grid-align-baseline-flex-002`: a vertical-rl `row-reverse` container's
/// first baseline is its top item's).
fn vertical_flex_baseline_x(node: &WebCore, last: bool) -> Option<f32> {
    let items: Vec<&WebCore> = node.children.iter().filter(|child| !child.is_text_node()
        && child.used_display() != Display::None
        && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)).collect();
    let anchor = (if last { items.last() } else { items.first() })?.layout.margin_rect;
    let row = matches!(node.style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse);
    let line: Vec<&WebCore> = items.iter().copied().filter(|item| {
        let rect = item.layout.margin_rect;
        if row { rect.x < anchor.right() && anchor.x < rect.right() }
        else { rect.y < anchor.bottom() && anchor.y < rect.bottom() }
    }).collect();
    let wanted = if last { AlignItems::LastBaseline } else { AlignItems::Baseline };
    let participant = line.iter().copied()
        .find(|item| effective_align_self_grid(item, node.style.layout.align_items) == wanted);
    let block_start_right = block_start_side(node.style.text.writing_mode) == PhysicalSide::Right;
    // Distance from the line's start, along its inline (row) or block
    // (column) direction.
    let from_start = |item: &&WebCore| {
        let rect = item.layout.border_rect;
        if row { rect.y } else if block_start_right { -rect.right() } else { rect.x }
    };
    let pick = participant.or_else(|| if last {
        line.iter().copied().max_by(|a, b| from_start(a).total_cmp(&from_start(b)))
    } else {
        line.iter().copied().min_by(|a, b| from_start(a).total_cmp(&from_start(b)))
    })?;
    vertical_baseline_x(pick, last)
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

/// css-grid-2 §9: in a subgridded axis (laid out by
/// `layout_subgrid_with_fixed_tracks`), lines that the subgrid's own
/// `grid-template-areas` names past its span clamp to its last line (WPT
/// `subgrid/line-names-008`: `a-end` of a five-column area in a two-column
/// subgrid is its line 3).
fn clamp_subgrid_line_names(id: u32, names: [&mut std::collections::HashMap<String, Vec<usize>>; 2]) {
    let Some(counts) = SUBGRID_AXES.with(|axes| axes.borrow().get(&id).copied()) else { return };
    for (count, names) in counts.into_iter().zip(names) {
        let Some(count) = count else { continue };
        for lines in names.values_mut() {
            for line in lines.iter_mut() { *line = (*line).min(count); }
            lines.dedup();
        }
    }
}

fn placement_line_names(
    style: &ComputedStyle,
    areas: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
) -> (
    std::collections::HashMap<String, Vec<usize>>,
    std::collections::HashMap<String, Vec<usize>>,
) {
    subgrid_placement_line_names(style, areas, [None; 2])
}

/// A subgridded axis's own line names (css-grid-2 §9): its
/// `repeat(auto-fill, ...)` repeats as often as the fixed name sets leave
/// room for in the span's `tracks + 1` lines, and names past the last line
/// are ignored.
fn subgrid_axis_line_names(style: &ComputedStyle, axis: usize, tracks: usize)
    -> std::collections::HashMap<String, Vec<usize>> {
    let names = if axis == 0 { &style.layout.grid_col_line_names } else { &style.layout.grid_row_line_names };
    let lines = tracks + 1;
    let mut result: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    let mut add = |name: &String, line: usize| if line < lines { result.entry(name.clone()).or_default().push(line); };
    match style.rare().subgrid_auto_fill[axis] {
        None => for (name, positions) in names { for &line in positions { add(name, line); } },
        Some((at, count, fixed)) => {
            let repetitions = if count == 0 { 0 } else { lines.saturating_sub(fixed) / count };
            for (name, positions) in names {
                for &line in positions { add(name, if line < at { line } else { line + repetitions * count }); }
            }
            if let Some(pattern) = style.rare().auto_repeat_line_names.as_ref().map(|names| &names[axis]) {
                for repetition in 0..repetitions {
                    for (name, positions) in pattern {
                        for &index in positions { add(name, at + repetition * count + index); }
                    }
                }
            }
        }
    }
    for positions in result.values_mut() { positions.sort_unstable(); positions.dedup(); }
    result
}

#[cfg(test)]
pub(crate) fn subgrid_axis_line_names_for_test(style: &ComputedStyle, axis: usize, tracks: usize)
    -> std::collections::HashMap<String, Vec<usize>> {
    subgrid_axis_line_names(style, axis, tracks)
}

/// `placement_line_names` with the subgridded axes' names limited to their
/// spans (`sub_tracks`, columns then rows).
fn subgrid_placement_line_names(
    style: &ComputedStyle,
    areas: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
    sub_tracks: [Option<usize>; 2],
) -> (
    std::collections::HashMap<String, Vec<usize>>,
    std::collections::HashMap<String, Vec<usize>>,
) {
    // A `subgrid` axis laid out as a standalone grid (no parent grid) uses
    // `none` (css-grid-2 §9): its `<line-name-list>` names no line (WPT
    // `subgrid/line-names-011`).
    let mut columns = match sub_tracks[0] {
        Some(tracks) => subgrid_axis_line_names(style, 0, tracks),
        None if style.layout.subgrid_columns => Default::default(),
        None => style.layout.grid_col_line_names.clone(),
    };
    let mut rows = match sub_tracks[1] {
        Some(tracks) => subgrid_axis_line_names(style, 1, tracks),
        None if style.layout.subgrid_rows => Default::default(),
        None => style.layout.grid_row_line_names.clone(),
    };
    for (name, &(cs, ce, rs, re)) in areas {
        for (suffix, col, row) in [("-start", cs, rs), ("-end", ce, re)] {
            let line_name = format!("{name}{suffix}");
            for (names, index) in [(&mut columns, col), (&mut rows, row)] {
                let indices = names.entry(line_name.clone()).or_default();
                indices.push(index);
            }
        }
    }
    for indices in columns.values_mut().chain(rows.values_mut()) {
        indices.sort_unstable();
        indices.dedup();
    }
    (columns, rows)
}

/// css-grid-2 §9.3: a named area that only partly overlaps a subgrid gives
/// it the area's implicit names at the subgrid's first and/or last line, so
/// the area exists within the subgrid (WPT `subgrid/line-names-005`: area
/// `a` over all ten parent columns, a subgrid over columns 6-10, and
/// `grid-column: a` spans the whole subgrid).
fn clamp_partial_area_line_names(
    local: &mut std::collections::HashMap<String, Vec<usize>>,
    parent: &std::collections::HashMap<String, Vec<usize>>,
    (start, end): (usize, usize),
    origin: usize,
) {
    if end <= start { return; }
    for (name, starts) in parent {
        let Some(base) = name.strip_suffix("-start") else { continue };
        let end_name = format!("{base}-end");
        let Some(ends) = parent.get(&end_name) else { continue };
        let overlaps = |s: usize, e: usize| s < e && s < end && e > start;
        let pairs = || starts.iter().flat_map(|&s| ends.iter().map(move |&e| (s + origin, e + origin)))
            .filter(|&(s, e)| overlaps(s, e));
        if pairs().any(|(s, _)| s < start) {
            let lines = local.entry(name.clone()).or_default();
            if !lines.contains(&0) { lines.push(0); lines.sort_unstable(); }
        }
        if pairs().any(|(_, e)| e > end) {
            let lines = local.entry(end_name).or_default();
            if !lines.contains(&(end - start)) { lines.push(end - start); lines.sort_unstable(); }
        }
    }
}

fn inherit_subgrid_line_names(
    local: &mut std::collections::HashMap<String, Vec<usize>>,
    parent: &std::collections::HashMap<String, Vec<usize>>,
    (start, end): (usize, usize),
    origin: usize,
) {
    clamp_partial_area_line_names(local, parent, (start, end), origin);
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
#[cfg(test)]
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

#[cfg(test)]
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

/// Resolve placement to (col_start, col_end, row_start, row_end), all 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AxisPlacement {
    start: isize,
    end: isize,
    definite: bool,
}

impl AxisPlacement {
    fn span(self) -> usize { (self.end - self.start).max(1).min(MAX_GRID_SPAN as isize) as usize }
}

type PlacementLine<'a> = crate::css::grid_parse::GridPlacementLine<'a>;

fn numbered_named_line(name: &str, occurrence: i32, explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>) -> i64 {
    let matches = names.get(name).map_or(&[][..], Vec::as_slice);
    let count = i64::from(occurrence).abs();
    if count <= matches.len() as i64 {
        return if occurrence > 0 { matches[count as usize - 1] as i64 }
            else { matches[matches.len() - count as usize] as i64 };
    }
    let remaining = count - matches.len() as i64;
    if occurrence > 0 { explicit as i64 + remaining } else { -remaining }
}

fn definite_grid_line(line: PlacementLine<'_>, is_end: bool, explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>) -> Option<i64> {
    if line.span || line.number == Some(0) { return None; }
    if !line.name.is_empty() {
        if line.number.is_none() {
            let suffix = if is_end { "-end" } else { "-start" };
            if let Some(position) = names.get(&format!("{}{suffix}", line.name)).and_then(|positions| positions.first()) {
                return Some(*position as i64);
            }
        }
        return Some(numbered_named_line(line.name, line.number.unwrap_or(1), explicit, names));
    }
    line.number.map(|number| if number > 0 { i64::from(number) - 1 }
        else { explicit as i64 + 1 + i64::from(number) })
}

fn named_span_line(anchor: i64, line: PlacementLine<'_>, forward: bool, explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>) -> i64 {
    let count = i64::from(line.number.unwrap_or(1).max(1));
    if line.name.is_empty() { return anchor + if forward { count } else { -count }; }
    let matches = names.get(line.name).map_or(&[][..], Vec::as_slice);
    if forward {
        let start = matches.partition_point(|position| *position as i64 <= anchor);
        let available = matches.len() - start;
        if count <= available as i64 { return matches[start + count as usize - 1] as i64; }
        // Only implicit lines on the endward side are assumed to carry the name.
        anchor.max(explicit as i64) + count - available as i64
    } else {
        let end = matches.partition_point(|position| (*position as i64) < anchor);
        if count <= end as i64 { return matches[end - count as usize] as i64; }
        // Do not count endward implicit lines during a startward search.
        anchor.min(0) - (count - end as i64)
    }
}

fn resolve_grid_axis(start: PlacementLine<'_>, mut end: PlacementLine<'_>, explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>) -> AxisPlacement {
    if start.span && end.span { end = Default::default(); }
    let mut a = definite_grid_line(start, false, explicit, names);
    let mut b = definite_grid_line(end, true, explicit, names);
    if let (Some(left), Some(right)) = (a, b) {
        if left > right { a = Some(right); b = Some(left); }
        else if left == right { b = None; end = Default::default(); }
    }
    let definite = a.is_some() || b.is_some();
    let (left, right) = match (a, b) {
        (Some(left), Some(right)) => (left, right),
        (Some(left), None) => (left, if end.span { named_span_line(left, end, true, explicit, names) } else { left + 1 }),
        (None, Some(right)) => (if start.span { named_span_line(right, start, false, explicit, names) } else { right - 1 }, right),
        (None, None) => {
            let span = if start.span { start } else { end };
            // An unanchored named span cannot search from an auto-placement
            // cursor. Grid 1 conflict handling replaces it with span one.
            (0, if span.name.is_empty() { i64::from(span.number.unwrap_or(1).max(1)) } else { 1 })
        }
    };
    let limit = (explicit.min(isize::MAX as usize / 2) as i64).max(MAX_GRID_SPAN as i64);
    let left = left.clamp(-(MAX_GRID_SPAN as i64), limit - 1);
    let right = right.clamp(left + 1, limit);
    AxisPlacement { start: left as isize, end: right as isize, definite }
}

fn style_axis(style: &ComputedStyle, column: bool, explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>) -> AxisPlacement {
    use crate::css::grid_parse::grid_placement_line;
    let (start, end) = if column { (1, 3) } else { (0, 2) };
    resolve_grid_axis(grid_placement_line(style, start), grid_placement_line(style, end), explicit, names)
}

/// An absolutely positioned item's start and end lines in one axis, as track
/// indices into the implicit grid; `None` is the padding edge (css-grid-1
/// §9.1). A span-only placement has two auto lines; a span beside one
/// definite line resolves against it, and a line outside the implicit grid
/// counts as `auto`.
fn abs_axis_lines(style: &ComputedStyle, column: bool, explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>, origin: usize, tracks: usize,
) -> (Option<usize>, Option<usize>) {
    use crate::css::grid_parse::grid_placement_line;
    let (start_index, end_index) = if column { (1, 3) } else { (0, 2) };
    let start = grid_placement_line(style, start_index);
    let end = grid_placement_line(style, end_index);
    let a = definite_grid_line(start, false, explicit, names);
    let b = definite_grid_line(end, true, explicit, names);
    let (a, b) = match (a, b) {
        (Some(left), Some(right)) if left > right => (Some(right), Some(left)),
        (Some(left), Some(right)) if left == right => (Some(left), Some(left + 1)),
        (Some(left), right @ Some(_)) => (Some(left), right),
        (Some(left), None) => (Some(left), end.span.then(|| named_span_line(left, end, true, explicit, names))),
        (None, Some(right)) => (start.span.then(|| named_span_line(right, start, false, explicit, names)), Some(right)),
        (None, None) => (None, None),
    };
    let to_track = |line: Option<i64>| line.and_then(|line| {
        let line = line + origin as i64;
        (0..=tracks as i64).contains(&line).then_some(line as usize)
    });
    (to_track(a), to_track(b))
}

fn placement_from_axes(axes: [AxisPlacement; 2], origins: [usize; 2]) -> (usize, usize, usize, usize) {
    let convert = |axis: AxisPlacement, origin: usize| {
        let start = (axis.start + origin as isize).max(0) as usize;
        let end = (axis.end + origin as isize).max(0) as usize;
        (start, end.max(start + 1))
    };
    let (cs, ce) = convert(axes[0], origins[0]);
    let (rs, re) = convert(axes[1], origins[1]);
    (cs, ce, rs, re)
}

fn resolve_axis_lines(
    start_raw: i32,
    end_raw: i32,
    start_name: &str,
    end_name: &str,
    explicit: usize,
    names: &std::collections::HashMap<String, Vec<usize>>,
) -> (isize, isize) {
    let resolved = resolve_grid_axis(crate::css::grid_parse::grid_placement_line_from_legacy(start_raw, start_name),
        crate::css::grid_parse::grid_placement_line_from_legacy(end_raw, end_name), explicit, names);
    (resolved.start, resolved.end)
}

/// Bound authored spans and implicit line displacements. Auto-placed items can
/// collectively require more tracks; occupancy must cover their full extent.
const MAX_GRID_SPAN: usize = 200;

#[cfg(test)]
mod named_grid_resolver_tests {
    use super::*;

    fn line(span: bool, number: Option<i32>, name: &str) -> PlacementLine<'_> {
        PlacementLine { span, number, name }
    }

    #[test]
    fn grid_named_span_search_is_strict_and_directional() {
        let names = std::collections::HashMap::from([("C".to_owned(), vec![2, 5, 8])]);
        for (start, end, expected) in [
            (line(false,None,"C"), line(true,None,"C"), (2,5,true)),
            (line(true,None,"C"), line(false,Some(-1),"C"), (5,8,true)),
            (line(false,None,"C"), line(true,Some(2),"C"), (2,8,true)),
            (line(true,Some(2),"C"), line(false,Some(-1),"C"), (2,8,true)),
            (line(true,Some(3),"C"), line(false,None,""), (0,1,false)),
            (line(true,None,"C"), line(true,Some(2),"C"), (0,1,false)),
            (line(false,Some(4),"C"), line(false,None,""), (9,10,true)),
            (line(false,Some(-4),"C"), line(false,None,""), (-1,0,true)),
        ] {
            let axis = resolve_grid_axis(start,end,8,&names);
            assert_eq!((axis.start,axis.end,axis.definite),expected);
        }
        let missing = std::collections::HashMap::new();
        let axis = resolve_grid_axis(line(true,None,"Missing"),line(false,Some(4),""),1,&missing);
        assert_eq!((axis.start,axis.end),(-1,3));
    }

    #[test]
    fn grid_named_occurrences_implicit_tails_and_bounded_extremes() {
        let names = std::collections::HashMap::from([
            ("A".to_owned(),vec![0,3,6]),
            ("A-start".to_owned(),vec![2]),
        ]);
        assert_eq!(definite_grid_line(line(false,None,"A"),false,8,&names),Some(2));
        assert_eq!(definite_grid_line(line(false,Some(1),"A"),false,8,&names),Some(0));
        assert_eq!(numbered_named_line("Missing",2,8,&names),10);
        assert_eq!(numbered_named_line("Missing",-2,8,&names),-2);
        for occurrence in [i32::MIN,i32::MAX] {
            let axis = resolve_grid_axis(line(false,Some(occurrence),"A"),Default::default(),8,&names);
            assert!(axis.start >= -(MAX_GRID_SPAN as isize));
            assert!(axis.end <= MAX_GRID_SPAN as isize);
            assert!(axis.end > axis.start);
        }
        let axis = resolve_grid_axis(line(false,Some(5),""),line(false,Some(2),""),8,&names);
        assert_eq!((axis.start,axis.end),(1,4));
        let axis = resolve_grid_axis(line(false,Some(3),""),line(false,Some(3),""),8,&names);
        assert_eq!((axis.start,axis.end),(2,3));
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
    // Placement/search already bounds authored spans and cursor growth. A
    // translated implicit origin or a span crossing the cursor limit can need
    // more storage than either bound alone; never truncate an ensured index.
    let n_cols = n_cols.max(1);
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
    /// The grid container's font metrics for `ch`/`ex`/`ic`/`cap`/`lh`
    /// tracks (css-values-4 §6.1); measured only when its track lists use
    /// font-relative lengths.
    fonts: crate::types::FontRelativeMetrics,
}

impl GridTrackLengthContext {
    fn from_engine(engine: &LayoutEngine) -> Self {
        let fonts = engine.length_style.borrow().as_ref()
            .filter(|style| grid_tracks_use_font_metrics(style))
            .map(|style| engine.length_font_metrics(style)).unwrap_or_default();
        Self {
            query: engine.query_container_sizes.get(),
            viewport_w: engine.viewport_w,
            viewport_h: engine.viewport_h,
            fonts,
        }
    }

    fn resolve(self, length: &CssLength, font_px: f32, container: f32, root_font_px: f32) -> f32 {
        length.resolve_font_query_vp(
            font_px,
            container,
            root_font_px,
            self.viewport_w,
            self.viewport_h,
            self.query,
            &self.fonts,
        )
    }
}

/// Whether a grid's track lists hold a font-relative length.
fn grid_tracks_use_font_metrics(style: &ComputedStyle) -> bool {
    let rare = style.rare();
    let font_relative = |track: &GridTrackSize| [&track.calc_length, &track.min_calc_length, &track.max_calc_length]
        .into_iter().any(|length| length.as_ref().is_some_and(CssLength::has_font_relative));
    [&rare.grid_template_columns, &rare.grid_template_rows, &rare.auto_repeat_columns, &rare.auto_repeat_rows,
        &rare.grid_auto_columns_tail, &rare.grid_auto_rows_tail].into_iter().flatten().any(font_relative)
        || [&style.layout.grid_auto_columns, &style.layout.grid_auto_rows].into_iter().any(font_relative)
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
            fonts: Default::default(),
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

#[allow(clippy::too_many_arguments)]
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
    resolve_row_content_sizes_constrained(sizes, spans, tracks, auto_track, basis, gap, font_px,
        root_font_px, lengths, max_content_spans, scratch, prepared, false);
}

/// `min_content`: the rows are sized under a min-content constraint
/// (`rows_under_min_content`), so indefinite space does not grow them to
/// their growth limits.
fn resolve_row_content_sizes_constrained(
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
    min_content: bool,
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
                        // css-grid-2 §12.3: a growth limit below the base
                        // size is floored to it, so an item's minimum
                        // contribution past a fixed maximum keeps the row
                        // (WPT `grid-minimum-size-grid-items-023`: a
                        // `height: 10px` item makes a `minmax(auto, 0px)` row
                        // 10px; the content-based minimum is clamped to the
                        // maximum before it gets here, css-grid-2 §6.6).
                        limits[index] = maximum.max(minimum.unwrap_or(0.0)).max(*size);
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
        // With one spanning item over auto rows, tracks that have no
        // non-spanning contribution can absorb the entire excess. Occupied
        // tracks already have finite growth limits (Grid 2 §12.5). If none
        // can grow freely, the existing distribution grows beyond those
        // finite limits instead.
        let mut growth_limits = &limits;
        if basis.is_none()
            && let &[(start, end, _)] = inputs.spanning_maxima.as_slice()
            && end <= sizes.len()
            && (start..end).all(|row| tracks.get(row).unwrap_or(auto_track).kind == GridTrackKind::Auto)
        {
            base_limits.copy_from_slice(&limits);
            for &(row, row_end, _) in max_content_spans {
                if (start..end).contains(&row) && row_end == row + 1 {
                    base_limits[row] = growth[row];
                }
            }
            if base_limits[start..end].iter().any(|limit| limit.is_infinite()) {
                growth_limits = &base_limits;
            }
        }
        grow_spanning_contributions_with_scratch(&mut growth, &mut inputs.spanning_maxima, gap,
            Some((tracks, auto_track)), Some(content_maximum), Some(growth_limits),
            SpanGrowthPurpose::GrowthLimits, scratch);
        for (index, maximum) in content_maximum.iter().enumerate() {
            if *maximum { limits[index] = growth[index].max(sizes[index]); }
        }
    }
    // In indefinite space, maximizing a non-flexible track uses its finite
    // growth limit, after spanning contributions have established base sizes.
    // Under a min-content constraint the free space is zero instead.
    if min_content {
    } else if basis.is_none() {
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

#[cfg(test)]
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
                        style.font.font_family = "Later Grid Factor, Rune Cache Fixture".into();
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
    if child.style.layout.subgrid_columns {
        used.content_width = Some((area_w - used.h_space()).max(0.0));
    } else {
        if child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none() {
            let stretch = effective_justify_self(child, justify_items) == AlignItems::Stretch
                && !child.style.spacing.margin_left.is_auto() && !child.style.spacing.margin_right.is_auto();
            let css_width = if stretch {
                stretched_grid_item_content_width(area_w, &used, child.style.box_.box_sizing)
            } else { fitted_grid_item_css_width(engine, child, &used, area_w, font_px, root_font_px) };
            let css_width = if let CssLength::CalcSize(_) = &child.style.box_.width {
                grid_item_calc_size_css(engine, child, &child.style.box_.width, css_width, used.inner_h_space(),
                    area_w, font_px, root_font_px)
            } else { css_width };
            let extra = if child.style.box_.box_sizing == BoxSizing::BorderBox { used.inner_h_space() } else { 0.0 };
            used.content_width = Some((css_width - extra).max(0.0));
        }
        engine.clamp_resolved_content_width(&mut used, child, area_w, font_px, root_font_px);
        let free = (area_w - used.content_width.unwrap_or(0.0) - used.h_space()).max(0.0);
        let auto_left = child.style.spacing.margin_left.is_auto();
        let auto_right = child.style.spacing.margin_right.is_auto();
        if auto_left { used.margin_left = free / if auto_right { 2.0 } else { 1.0 }; }
        if auto_right { used.margin_right = free / if auto_left { 2.0 } else { 1.0 }; }
    }
    if child.style.layout.subgrid_rows {
        used.content_height = Some((area_h - used.margin_top - used.margin_bottom - used.inner_v_space()).max(0.0));
    } else {
        if child.style.box_.height.has_percentage() && !child.style.box_.height.is_auto() {
            let extra = if child.style.box_.box_sizing == BoxSizing::BorderBox { used.inner_v_space() } else { 0.0 };
            used.content_height = Some((engine.res_len_for_style(&child.style, &child.style.box_.height,
                font_px, area_h, root_font_px) - extra).max(0.0));
        } else if child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none()
            && effective_align_self_grid(child, align_items) == AlignItems::Stretch
            && !child.style.spacing.margin_top.is_auto() && !child.style.spacing.margin_bottom.is_auto()
        {
            let stretched = (area_h - used.margin_top - used.margin_bottom - used.inner_v_space()).max(0.0);
            used.content_height = Some(if let CssLength::CalcSize(_) = &child.style.box_.height {
                super::calc_size_through(engine, &child.style.box_.height, &child.style, stretched,
                    used.inner_v_space(), area_h, font_px, root_font_px)
            } else { stretched });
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
        let auto_top = child.style.spacing.margin_top.is_auto();
        let auto_bottom = child.style.spacing.margin_bottom.is_auto();
        if auto_top { used.margin_top = free / if auto_bottom { 2.0 } else { 1.0 }; }
        if auto_bottom { used.margin_bottom = free / if auto_top { 2.0 } else { 1.0 }; }
    }
    used
}

/// css-grid-2 §12.5 for a horizontal item of a vertical grid (laid out
/// transposed, the item orthogonal to it) that self-aligns by baseline in x,
/// the grid's block axis: its width (and the baseline synthesized from it)
/// follows the track it wraps in, so its max-content contribution is its
/// min-content one, as `estimated_orthogonal` does for vertical items in
/// rows (WPT `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-
/// 002`, vertical-rl grids: a 60px min-content item makes a 95px row with a
/// 35px-shimmed neighbour; Chrome 154). Only a right-to-left block flow:
/// in a vertical-lr grid the same item contributes its max-content width
/// (the test's vertical-lr sections: a 175px row in a 200px grid, a 390px
/// `max-content` row; Chrome 154 and WPT).
fn orthogonal_x_baseline_item(child: &WebCore, justify_items: AlignItems) -> bool {
    matches!(child.style.box_parent_writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL)
        && inline_axis_is_horizontal(child.style.text.writing_mode)
        && child.style.box_.width.is_auto() && child.style.box_.min_width.is_auto()
        && !child.style.spacing.margin_left.is_auto() && !child.style.spacing.margin_right.is_auto()
        && matches!(effective_justify_self(child, justify_items), AlignItems::Baseline | AlignItems::LastBaseline)
}

fn effective_justify_self(child: &WebCore, parent: AlignItems) -> AlignItems {
    match child.style.layout.justify_self {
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
    match child.style.layout.align_self {
        AlignSelf::Auto => parent,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::Baseline => AlignItems::Baseline,
        AlignSelf::LastBaseline => AlignItems::LastBaseline,
    }
}

/// css-grid-2 §6.2: `normal` self-alignment stretches a grid item only when
/// it has no preferred aspect ratio and, if it is replaced, no natural size
/// in that axis; otherwise the item is sized as a block-level box and aligned
/// to the start. Returns the inline and block alignment and whether the
/// inline size is the block-level one (`layout_box` resolves it: a replaced
/// item's natural or ratio-derived width, a ratio item's width transferred
/// from its definite or stretched height) instead of fit-content.
/// Chrome 154: a 30x10 canvas stays 30x10 in a 300x200 area, and stretched
/// only in the block axis it is 600x200; an `aspect-ratio: 2/1` div fills
/// the 300px width and is 150 tall (WPT `grid-items/replaced-element-*`,
/// `grid-items-sizing-alignment-001`, `alignment/grid-item-aspect-ratio-stretch-*`).
fn grid_item_normal_alignment(engine: &LayoutEngine, child: &WebCore, justify: AlignItems, align: AlignItems,
    (justify_items_normal, align_items_normal): (bool, bool)) -> (AlignItems, AlignItems, bool) {
    use crate::css::box_alignment::{AlignmentProperty, is_normal};
    if justify != AlignItems::Stretch && align != AlignItems::Stretch { return (justify, align, false); }
    let spacing = &child.style.spacing;
    let inline_auto = spacing.margin_left.is_auto() || spacing.margin_right.is_auto();
    let block_auto = spacing.margin_top.is_auto() || spacing.margin_bottom.is_auto();
    let normal = |own: AlignSelf, property, items_normal| if own == AlignSelf::Auto { items_normal }
        else { is_normal(&child.style, property) };
    let justify_normal = justify == AlignItems::Stretch
        && normal(child.style.layout.justify_self, AlignmentProperty::JustifySelf, justify_items_normal);
    let align_normal = align == AlignItems::Stretch
        && normal(child.style.layout.align_self, AlignmentProperty::AlignSelf, align_items_normal);
    if !justify_normal && !align_normal && !(justify == AlignItems::Stretch && inline_auto)
        && !(align == AlignItems::Stretch && block_auto) { return (justify, align, false); }
    let replaced = engine.intrinsic_dimensions(child).is_some()
        || matches!(child.tag.as_str(), "iframe" | "embed" | "object");
    let ratio = child.style.box_.aspect_ratio.is_some_and(|ratio| ratio > 0.0);
    let sized_as_block = replaced || ratio;
    // css-align-3 §6.1: `stretch` leaves a box with an auto margin in that
    // axis unstretched; the margin takes the free space (Chrome 154: a
    // `margin-left: auto` item is fit-content at the end of its area).
    let align = if align == AlignItems::Stretch && (block_auto || align_normal && sized_as_block) {
        AlignItems::FlexStart
    } else { align };
    // A ratio item without natural width fills the area unless its height
    // is definite or stretched, which then sets its width through the ratio.
    let block_level = justify == AlignItems::Stretch && (replaced && (justify_normal || inline_auto)
        || justify_normal && ratio && (!child.style.box_.height.is_auto() || align == AlignItems::Stretch));
    let justify = if block_level || justify == AlignItems::Stretch && inline_auto { AlignItems::FlexStart } else { justify };
    (justify, align, block_level)
}

/// css-values-5 §6.2: a grid item's `calc-size(auto, …)` width or height
/// (`len`) from the auto size `css` the area gave it (stretched or fitted,
/// in `box-sizing` terms; `inner` is the axis' padding and border): the
/// calculation with `size` substituted, in the same terms.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn grid_item_calc_size_css(engine: &LayoutEngine, child: &WebCore, len: &CssLength, css: f32, inner: f32,
    basis: f32, font_px: f32, root_font_px: f32) -> f32 {
    let border_box = child.style.box_.box_sizing == BoxSizing::BorderBox;
    let content = if border_box { (css - inner).max(0.0) } else { css };
    let used = super::calc_size_through(engine, len, &child.style, content, inner, basis, font_px, root_font_px);
    if border_box { used + inner } else { used }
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
    if child.style.box_.box_sizing == BoxSizing::BorderBox {
        content + rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
    } else {
        content
    }
}

/// Whether an in-flow item's inline self-alignment runs right to left: in
/// an RTL grid `start` is the right edge (css-align-3 §4.1), but the
/// physical `left`/`right` (on the item, or inherited from `justify-items`
/// through `auto`) keep their sides.
fn grid_justify_rtl(child: &WebCore, rtl: bool, items_physical: bool) -> bool {
    use crate::css::box_alignment::{AlignmentProperty, is_left_or_right};
    rtl && if child.style.layout.justify_self == AlignSelf::Auto { !items_physical }
        else { !is_left_or_right(&child.style, AlignmentProperty::JustifySelf) }
}

fn grid_inline_alignment_offset(
    child: &WebCore,
    justify: AlignItems,
    cell_w: f32,
    margin_left: f32,
    margin_right: f32,
    parent_safe: bool,
    rtl: bool,
) -> f32 {
    let free = cell_w - child.layout.border_rect.w - margin_left - margin_right;
    let left_auto = child.style.spacing.margin_left.is_auto();
    let right_auto = child.style.spacing.margin_right.is_auto();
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
        return if rtl { free } else { 0.0 };
    }
    match justify {
        AlignItems::FlexEnd => if rtl { 0.0 } else { free },
        AlignItems::Center => free / 2.0,
        _ => if rtl { free } else { 0.0 },
    }
}

fn grid_self_alignment_is_safe(child: &WebCore, inline: bool, parent_safe: bool) -> bool {
    let (alignment, bit) = if inline {
        (child.style.layout.justify_self, SAFETY_JUSTIFY_SELF)
    } else {
        (child.style.layout.align_self, SAFETY_ALIGN_SELF)
    };
    if alignment == AlignSelf::Auto { parent_safe }
    else { child.style.layout.align_safety & bit != 0 }
}

fn grid_has_auto_block_margin(child: &WebCore) -> bool {
    child.style.spacing.margin_top.is_auto() || child.style.spacing.margin_bottom.is_auto()
}

fn grid_block_alignment_offset(
    child: &WebCore, alignment: AlignItems, area_height: f32,
    margin_top: f32, margin_bottom: f32, parent_safe: bool,
) -> f32 {
    let free = area_height - child.layout.border_rect.h - margin_top - margin_bottom;
    let top_auto = child.style.spacing.margin_top.is_auto();
    let bottom_auto = child.style.spacing.margin_bottom.is_auto();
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

/// css-contain-2 §3.2, css-sizing-4 §5: a size-contained grid container
/// sizes a contained axis as if it were empty, so its explicit tracks are
/// still sized (WPT css-contain `contain-size-grid-002/003`: `grid: 50px /
/// 100px` is 100x50). A `contain-intrinsic-*` size replaces that (`None`),
/// as does a remembered `auto` one. `physical_x` names the axis; a vertical
/// grid's physical x tracks are its rows.
pub(crate) fn contained_track_total(engine: &LayoutEngine, node: &WebCore, physical_x: bool,
    font_px: f32, root_font_px: f32) -> Option<f32> {
    if !matches!(node.used_display(), Display::Grid | Display::InlineGrid) { return None; }
    let style = &node.style;
    let rare = style.rare();
    let (intrinsic, remembered) = if physical_x {
        (&style.box_.contain_intrinsic_width, rare.contain_intrinsic_width_auto)
    } else {
        (&style.box_.contain_intrinsic_height, rare.contain_intrinsic_height_auto)
    };
    if !(intrinsic.is_none() || intrinsic.is_auto())
        || (remembered && node.layout.last_uncontained_content_size.is_some())
        || node.has_scoped_view_transition_intrinsic_hold()
    {
        return None;
    }
    let rows = physical_x == (style.text.writing_mode != WritingMode::HorizontalTB);
    let (template, repeat, auto, gap) = if rows {
        (&rare.grid_template_rows, &rare.auto_repeat_rows, &style.layout.grid_auto_rows, &style.layout.row_gap)
    } else {
        (&rare.grid_template_columns, &rare.auto_repeat_columns, &style.layout.grid_auto_columns, &style.layout.column_gap)
    };
    let mut tracks: Vec<GridTrackSize> = template.iter().filter(|track| !is_auto_repeat_marker(track)).cloned().collect();
    if template.iter().any(is_auto_repeat_marker) { tracks.extend(repeat.iter().cloned()); }
    if tracks.is_empty() { return Some(0.0); }
    let gap = if gap.is_auto() { 0.0 } else { engine.res_len(gap, font_px, 0.0, root_font_px).max(0.0) };
    let mut sizes = vec![0.0; tracks.len()];
    resolve_row_content_sizes(&mut sizes, &mut [], &tracks, auto, None, gap, font_px, root_font_px,
        GridTrackLengthContext::from_engine(engine), &[], &mut TrackGrowthScratch::default(), None);
    Some(sizes.iter().sum::<f32>() + gap * (tracks.len() - 1) as f32)
}

/// Record the used tracks for `getComputedStyle` (css-grid-1 §7.2.6): every
/// track of each axis (`kept`: the sized tracks without the `collapsed`
/// `auto-fit` ones, which report 0px), with the explicit line names shifted
/// past the `origins` leading implicit tracks. An axis with neither explicit
/// tracks nor items has none. A transposed (vertical) grid's axes swap back.
fn record_resolved_tracks(node: &mut WebCore, kept: [&[f32]; 2], origins: [usize; 2], collapsed: [&[usize]; 2],
    empty: [bool; 2]) {
    let axes = [0, 1].map(|axis| {
        if empty[axis] { return GridResolvedAxis::default(); }
        let total = kept[axis].len() + collapsed[axis].len();
        let mut sizes_left = kept[axis].iter();
        let sizes = (0..total).map(|track| if collapsed[axis].binary_search(&track).is_ok() { 0.0 }
            else { sizes_left.next().copied().unwrap_or(0.0) }).collect();
        let declared = if axis == 0 { &node.style.layout.grid_col_line_names } else { &node.style.layout.grid_row_line_names };
        let mut names = vec![Vec::new(); total + 1];
        for (name, positions) in declared {
            for &line in positions {
                if let Some(slot) = names.get_mut(line + origins[axis]) { slot.push(name.clone()); }
            }
        }
        GridResolvedAxis { subgrid: false, sizes, names }
    });
    store_resolved_tracks(node, axes);
}

/// CSS Gaps §3.1.3. Join adjacent tracks for the default rule unless a
/// placed item spans that gap. Placement indices already omit auto-fit
/// tracks whose adjacent gutters collapsed.
#[inline(never)]
fn record_grid_gap_rules(node: &mut WebCore, widths: [f32; 2], axes: [(&[f32], &[f32]); 2],
    placements: &[(usize, usize, usize, usize)])
{
    if widths == [0.0; 2] { return; }
    let columns_horizontal = node.style.box_.transposed_grid;
    let rects = [0, 1].map(|logical| {
        let physical = logical ^ usize::from(columns_horizontal);
        grid_gap_rule_rects(axes[physical], axes[1 - physical], placements, widths[logical], physical == 1)
    });
    if rects.iter().any(|rects| !rects.is_empty()) {
        let counts = [0, 1].map(|logical| {
            let (starts, sizes) = axes[logical ^ usize::from(columns_horizontal)];
            starts.len().min(sizes.len()).saturating_sub(1)
        });
        node.layout.rare_geometry.get_or_insert_with(Default::default).gap_rules =
            Some(Box::new(GapRuleGeometry { rects, counts, widths, columns_horizontal }));
    }
}

fn grid_gap_rule_rects((across_positions, across_sizes): (&[f32], &[f32]),
    (along_positions, along_sizes): (&[f32], &[f32]), placements: &[(usize, usize, usize, usize)],
    width: f32, horizontal: bool) -> Vec<GapRuleSegment>
{
    let along_count = along_positions.len().min(along_sizes.len());
    if !width.is_finite() || width <= 0.0 || along_count == 0 { return Vec::new(); }
    let mut spans: Vec<_> = placements.iter().filter_map(|&(cs, ce, rs, re)| {
        let (a, b, start, end) = if horizontal { (rs, re, cs, ce) } else { (cs, ce, rs, re) };
        (b.saturating_sub(a) > 1 && start < end && start < along_count)
            .then_some((start, end.min(along_count), a, b))
    }).collect();
    spans.sort_unstable();

    let along_end = |track: usize| along_positions[track] + along_sizes[track];
    let mut rules = Vec::new();
    for gap in 1..across_positions.len().min(across_sizes.len()) {
        let left = across_positions[gap - 1];
        let right = across_positions[gap];
        let center = if left <= right { (left + across_sizes[gap - 1] + right) * 0.5 }
            else { (right + across_sizes[gap] + left) * 0.5 };
        if !center.is_finite() { continue; }
        let across = center - width * 0.5;
        let mut emit = |start: usize, end: usize| {
            if start >= end { return; }
            let a = along_positions[start].min(along_positions[end - 1]);
            let b = along_end(start).max(along_end(end - 1));
            if b > a {
                let rect = if horizontal { Rect::new(a, across, b - a, width) }
                    else { Rect::new(across, a, width, b - a) };
                rules.push(GapRuleSegment { rect, index: gap - 1 });
            }
        };
        let mut start = 0;
        for &(blocked_start, blocked_end, a, b) in &spans {
            if a < gap && gap < b {
                emit(start, blocked_start);
                start = start.max(blocked_end);
            }
        }
        emit(start, along_count);
    }
    rules
}

fn store_resolved_tracks(node: &mut WebCore, mut axes: [GridResolvedAxis; 2]) {
    for axis in &mut axes { for names in &mut axis.names { names.sort_unstable(); names.dedup(); } }
    if node.style.box_.transposed_grid { axes.swap(0, 1); }
    node.layout.rare_geometry.get_or_insert_with(Default::default).grid_tracks = Some(Box::new(axes));
}

fn clear_resolved_tracks(node: &mut WebCore) {
    if let Some(rare) = node.layout.rare_geometry.as_mut() { rare.grid_tracks = None; }
}

/// A subgrid's subgridded axes (`counts`: the tracks of its span, in the
/// frame it was laid out in) report `subgrid` and their own line names
/// (css-grid-2 §7.2.6): one list per line of the span.
fn record_subgrid_axes(node: &mut WebCore, counts: [Option<usize>; 2]) {
    let swap = node.style.box_.transposed_grid;
    let mut axes = node.layout.rare_geometry.as_ref().and_then(|rare| rare.grid_tracks.as_deref().cloned())
        .unwrap_or_default();
    if swap { axes.swap(0, 1); }
    for (axis, count) in counts.into_iter().enumerate() {
        let Some(count) = count else { continue };
        let mut names = vec![Vec::new(); count + 1];
        for (name, lines) in subgrid_axis_line_names(&node.style, axis, count) {
            for line in lines { if let Some(slot) = names.get_mut(line) { slot.push(name.clone()); } }
        }
        axes[axis] = GridResolvedAxis { subgrid: true, sizes: vec![0.0; count], names };
    }
    store_resolved_tracks(node, axes);
}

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
    grid_area: Option<Rect>,
) -> f32 {
    let ch = rbox.content_height.unwrap_or_else(|| {
        if node.has_height_containment() {
            contained_track_total(engine, node, false, font_px, root_font_px)
                .unwrap_or_else(|| engine.contained_intrinsic_height_for_node(node, font_px, root_font_px))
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
    // The tracks' bounds, relative to the border box, join the children in
    // the scrollable overflow (`RareGeometry::grid_area`).
    let border = node.layout.border_rect;
    let relative = grid_area.map(|area| Rect::new(area.x - border.x, area.y - border.y, area.w, area.h));
    if relative.is_some() || node.layout.rare_geometry.as_ref().is_some_and(|rare| rare.grid_area.is_some()) {
        node.layout.rare_geometry.get_or_insert_with(Default::default).grid_area = relative;
    }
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
    /// Collapsed `auto-fit` tracks (columns, rows), as sorted indices into
    /// the uncollapsed grid (css-grid-1 §7.2.3.2). Their lines still exist
    /// and sit on the next kept line.
    collapsed: [&'a [usize]; 2],
}

/// Map a line of the uncollapsed grid to the grid without its `collapsed`
/// tracks (sorted indices).
fn collapsed_line(collapsed: &[usize], line: usize) -> usize {
    line - collapsed.partition_point(|&track| track < line)
}

/// The track of the uncollapsed grid that is kept `track` of the grid
/// without its `collapsed` tracks (sorted indices).
fn uncollapsed_track(collapsed: &[usize], track: usize) -> usize {
    let mut original = track;
    for &dropped in collapsed {
        if dropped <= original { original += 1; } else { break; }
    }
    original
}

/// Line names for a subgrid occupying the kept tracks `span` of a parent
/// whose empty `auto-fit` tracks collapsed. A subgrid's own tracks are never
/// collapsed (it occupies them), so only its edges can touch collapsed
/// tracks: their lines keep their own names and do not take those of the
/// collapsed lines folded onto the same kept line (css-grid-1 §7.2.3.2,
/// css-grid-2 §9; WPT `subgrid/parent-repeat-auto-fit-002`, where
/// `[x] 2px [x] repeat(auto-fit, [y] 10px)` keeps `x` off a subgrid that
/// starts after a collapsed `[x y]` line). Lines are returned the way
/// `inherit_subgrid_line_names` reads them: kept-grid lines minus `origin`.
fn subgrid_span_line_names(
    names: &std::collections::HashMap<String, Vec<usize>>,
    collapsed: &[usize],
    (start, end): (usize, usize),
    origin: usize,
) -> std::collections::HashMap<String, Vec<usize>> {
    if collapsed.is_empty() || end <= start { return names.clone(); }
    let first = uncollapsed_track(collapsed, start);
    let last = uncollapsed_track(collapsed, end - 1) + 1;
    let mut result = std::collections::HashMap::new();
    for (name, lines) in names {
        let kept: Vec<usize> = lines.iter().filter_map(|&line| {
            let shifted = line + origin;
            (first..=last).contains(&shifted).then(|| (shifted - first + start).checked_sub(origin)).flatten()
        }).collect();
        if !kept.is_empty() { result.insert(name.clone(), kept); }
    }
    result
}

/// The area of an absolutely positioned box placed in a grid that is its
/// containing block, or `None` when a line falls outside a grid with no
/// tracks in that axis.
fn abs_area_rect(
    tracks: &AbsGridAreas<'_>,
    style: &ComputedStyle,
    (col_line_names, row_line_names): (&std::collections::HashMap<String, Vec<usize>>,
        &std::collections::HashMap<String, Vec<usize>>),
    containing_rect: Rect,
    rtl: bool,
) -> Option<Rect> {
    // css-grid-1 §9.1: each side resolves to a grid line or, when it
    // is `auto` or names a line outside the implicit grid, to the
    // containing block's padding edge (WPT `abspos/grid-positioned-
    // items-gaps-001`: `grid-column: 1 / auto` runs from line 1 to the
    // padding box's end edge).
    // Lines of collapsed auto-fit columns sit on the last kept line
    // (WPT `abspos/grid-positioned-items-and-autofit-tracks-*`).
    let (cs, ce) = abs_axis_lines(style, true, tracks.explicit[0],
        col_line_names, tracks.origins[0], tracks.col_w.len() + tracks.collapsed[0].len());
    let (rs, re) = abs_axis_lines(style, false, tracks.explicit[1], row_line_names,
        tracks.origins[1], tracks.row_h.len() + tracks.collapsed[1].len());
    let fold = |axis: usize, line: Option<usize>| line.map(|line| collapsed_line(tracks.collapsed[axis], line));
    let (cs, ce, rs, re) = (fold(0, cs), fold(0, ce), fold(1, rs), fold(1, re));
    let cb = containing_rect;
    let (cb_left, cb_right) = (cb.x - tracks.x, cb.x + cb.w - tracks.x);
    let (cb_top, cb_bottom) = (cb.y - tracks.y, cb.y + cb.h - tracks.y);
    let col_left = |i: usize| tracks.col_x[i];
    let col_right = |i: usize| tracks.col_x[i] + tracks.col_w[i];
    let n = tracks.col_w.len();
    // Physical x of a column line on its start or end side.
    // css-grid-1 §7.1: a grid without tracks still has its one line, at
    // the content box's start (WPT `abspos/positioned-grid-items-022`).
    let start_x = |line: Option<usize>| match line {
        None => if rtl { cb_right } else { cb_left },
        Some(_) if n == 0 => 0.0,
        Some(l) if l < n => if rtl { col_right(l) } else { col_left(l) },
        Some(_) => if rtl { col_left(n - 1) } else { col_right(n - 1) },
    };
    let end_x = |line: Option<usize>| match line {
        None => if rtl { cb_left } else { cb_right },
        Some(_) if n == 0 => 0.0,
        Some(0) => if rtl { col_right(0) } else { col_left(0) },
        Some(l) => if rtl { col_left(l - 1) } else { col_right(l - 1) },
    };
    let m = tracks.row_h.len();
    let start_y = |line: Option<usize>| match line {
        None => cb_top,
        Some(_) if m == 0 => 0.0,
        Some(l) if l < m => tracks.row_y[l],
        Some(_) => tracks.row_y[m - 1] + tracks.row_h[m - 1],
    };
    let end_y = |line: Option<usize>| match line {
        None => cb_bottom,
        Some(_) if m == 0 => 0.0,
        Some(0) => tracks.row_y[0],
        Some(l) => tracks.row_y[l - 1] + tracks.row_h[l - 1],
    };
    // Without columns the line of an RTL grid sits at the unknown content
    // end; keep the padding box there.
    if rtl && n == 0 && (cs.is_some() || ce.is_some()) {
        return None;
    }
    let (xa, xb) = (start_x(cs), end_x(ce));
    let (ya, yb) = (start_y(rs), end_y(re));
    let (x0, x1) = (xa.min(xb), xa.max(xb));
    let (y0, y1) = (ya.min(yb), ya.max(yb));
    Some(Rect::new(tracks.x + x0, tracks.y + y0, x1 - x0, y1 - y0))
}

/// A positioned grid's tracks, kept after its layout for the absolutely
/// positioned descendants that are not its grid items.
#[derive(Clone)]
struct DescendantGridAreas {
    /// The style the tracks were laid out with (a vertical grid's transposed
    /// one), which also names its lines.
    style: std::sync::Arc<ComputedStyle>,
    /// The grid's own style, which the scope matches.
    owner: std::sync::Arc<ComputedStyle>,
    /// Set for a transposed (vertical) grid: whether its inline axis runs
    /// upward, and its content box (relative to the padding box) to mirror in.
    transposed: Option<(bool, f32, f32)>,
    /// Track origin relative to the padding box.
    offset: (f32, f32),
    col_x: Vec<f32>,
    col_w: Vec<f32>,
    row_y: Vec<f32>,
    row_h: Vec<f32>,
    explicit: [usize; 2],
    origins: [usize; 2],
    collapsed: [Vec<usize>; 2],
}

thread_local! {
    static DESCENDANT_GRID_AREAS: std::cell::RefCell<std::collections::HashMap<u32, std::rc::Rc<DescendantGridAreas>>>
        = Default::default();
    static ACTIVE_DESCENDANT_GRID: std::cell::RefCell<Option<(std::rc::Rc<DescendantGridAreas>, Rect)>>
        = const { std::cell::RefCell::new(None) };
}

fn remember_descendant_grid_areas(node: &WebCore, tracks: &AbsGridAreas<'_>) {
    let padding = node.layout.padding_rect;
    let entry = DescendantGridAreas {
        style: node.style.clone(), owner: node.style.clone(), transposed: None,
        offset: (tracks.x - padding.x, tracks.y - padding.y),
        col_x: tracks.col_x.to_vec(), col_w: tracks.col_w.to_vec(),
        row_y: tracks.row_y.to_vec(), row_h: tracks.row_h.to_vec(),
        explicit: tracks.explicit, origins: tracks.origins,
        collapsed: [tracks.collapsed[0].to_vec(), tracks.collapsed[1].to_vec()],
    };
    DESCENDANT_GRID_AREAS.with(|areas| {
        let mut areas = areas.borrow_mut();
        if areas.len() >= 256 { areas.clear(); }
        areas.insert(node.node_id, std::rc::Rc::new(entry));
    });
}

/// After a vertical grid's transposed layout restored its style: its
/// positioned descendants resolve their placements transposed and, for an
/// upward inline axis, mirrored, as its items were.
fn retarget_descendant_grid_areas(node: &WebCore, upward: bool) {
    DESCENDANT_GRID_AREAS.with(|areas| {
        let mut areas = areas.borrow_mut();
        let Some(entry) = areas.get(&node.node_id).cloned() else { return };
        if std::sync::Arc::ptr_eq(&entry.owner, &node.style) { return; }
        let (padding, content) = (node.layout.padding_rect, node.layout.content_rect);
        let mut retargeted = (*entry).clone();
        retargeted.owner = node.style.clone();
        retargeted.transposed = Some((upward, content.y - padding.y, content.h));
        areas.insert(node.node_id, std::rc::Rc::new(retargeted));
    });
}

/// css-grid-2 §9.1, css-position-3 §2.1: an absolutely positioned box whose
/// containing block is a grid container takes its containing block from its
/// grid-placement properties, also when it is a deeper descendant rather
/// than a grid item (WPT `abspos/positioned-grid-descendant-containing-block-*`;
/// Chrome 154). While the guard lives, `active_descendant_grid_area` answers
/// for `node`'s positioned descendants; other containing blocks clear it.
pub(crate) struct DescendantGridScope(Option<(std::rc::Rc<DescendantGridAreas>, Rect)>);

impl DescendantGridScope {
    pub(crate) fn enter(node: &WebCore) -> Self {
        let grid = matches!(node.used_display(), Display::Grid | Display::InlineGrid)
            .then(|| DESCENDANT_GRID_AREAS.with(|areas| areas.borrow().get(&node.node_id).cloned()))
            .flatten()
            // A vertical grid lays out transposed and restores its style.
            .filter(|areas| std::sync::Arc::ptr_eq(&areas.owner, &node.style))
            .map(|areas| (areas, node.layout.padding_rect));
        Self(ACTIVE_DESCENDANT_GRID.with(|active| active.replace(grid)))
    }
}

impl Drop for DescendantGridScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        ACTIVE_DESCENDANT_GRID.with(|active| *active.borrow_mut() = previous);
    }
}

/// The grid area of an absolutely positioned descendant of the grid in the
/// current `DescendantGridScope`, when its placement is not all `auto`.
pub(crate) fn active_descendant_grid_area(style: &ComputedStyle) -> Option<Rect> {
    let placed = style.layout.grid_column_start != 0 || style.layout.grid_column_end != 0
        || style.layout.grid_row_start != 0 || style.layout.grid_row_end != 0
        || !style.layout.grid_column_start_name.is_empty() || !style.layout.grid_column_end_name.is_empty()
        || !style.layout.grid_row_start_name.is_empty() || !style.layout.grid_row_end_name.is_empty()
        || style.rare().grid_placement.is_some();
    if !placed { return None; }
    ACTIVE_DESCENDANT_GRID.with(|active| {
        let active = active.borrow();
        let (areas, padding) = active.as_ref()?;
        let tracks = AbsGridAreas {
            x: padding.x + areas.offset.0, y: padding.y + areas.offset.1,
            col_x: &areas.col_x, col_w: &areas.col_w, row_y: &areas.row_y, row_h: &areas.row_h,
            explicit: areas.explicit, origins: areas.origins,
            collapsed: [&areas.collapsed[0], &areas.collapsed[1]],
        };
        let area_map = build_area_map(&areas.style.rare().grid_template_areas);
        let (columns, rows) = placement_line_names(&areas.style, &area_map);
        let rtl = areas.style.text.direction == Direction::RTL;
        let Some((upward, content_y, content_h)) = areas.transposed else {
            return abs_area_rect(&tracks, style, (&columns, &rows), *padding, rtl);
        };
        // A vertical grid's tracks were laid out transposed: so is the
        // descendant's placement, and an upward inline axis is mirrored.
        let mut transposed = style.clone();
        transpose_item_style(&mut transposed, areas.owner.text.direction == Direction::RTL);
        let mut rect = abs_area_rect(&tracks, &transposed, (&columns, &rows), *padding, rtl)?;
        if upward {
            let top = padding.y + content_y;
            rect.y = 2.0 * top + content_h - rect.y - rect.h;
        }
        Some(rect)
    })
}

fn layout_abs_children(
    engine: &LayoutEngine,
    node: &mut WebCore,
    font_px: f32,
    root_font_px: f32,
    areas: Option<AbsGridAreas<'_>>,
) {
    let grid_is_containing_block = crate::layout::establishes_positioned_containing_block(node);
    // Always-present scrollbar gutters are outside the containing block
    // (WPT `css-overflow/scrollbar-gutter-abspos-001`).
    let containing_rect = if grid_is_containing_block {
        let (left, right) = if node.style.text.writing_mode == WritingMode::HorizontalTB {
            crate::layout::vertical_scrollbar_gutters(engine, node, false)
        } else {
            (0.0, 0.0)
        };
        crate::layout::positioned_scrollport_rect(engine, node, left, right)
    } else {
        engine.pos_cb.get()
    };
    if grid_is_containing_block && let Some(tracks) = areas.as_ref() {
        remember_descendant_grid_areas(node, tracks);
    }
    let abs_paths = collect_grid_children_matching(node, |child|
        matches!(child.style.box_.position, Position::Absolute | Position::Fixed));
    if abs_paths.is_empty() {
        return;
    }
    let area_map = build_area_map(&node.style.rare().grid_template_areas);
    let (mut col_line_names, mut row_line_names) = placement_line_names(&node.style, &area_map);
    clamp_subgrid_line_names(node.node_id, [&mut col_line_names, &mut row_line_names]);
    let static_rect = node.layout.content_rect;
    let justify_items = node.style.layout.justify_items;
    let align_items = node.style.layout.align_items;
    let justify_safe = node.style.layout.align_safety & SAFETY_JUSTIFY_ITEMS != 0;
    let align_safe = node.style.layout.align_safety & SAFETY_ALIGN_ITEMS != 0;
    let rtl = node.style.text.direction == Direction::RTL;
    let justify_items_physical = crate::css::box_alignment::is_left_or_right(&node.style,
        crate::css::box_alignment::AlignmentProperty::JustifyItems);
    for path in abs_paths {
        let area_rect = areas.as_ref().and_then(|tracks| {
            let child = grid_child_ref(node, &path);
            if !grid_is_containing_block || child.style.box_.position != Position::Absolute {
                return None;
            }
            abs_area_rect(tracks, &child.style, (&col_line_names, &row_line_names), containing_rect, rtl)
        });
        let child = grid_child_mut(node, &path);
        // Position §3.5.2: when the grid establishes the absolute containing
        // block, its specified grid area also supplies the static rectangle.
        // Otherwise use the parent's content edges, never a stale block pass.
        let static_rect = if grid_is_containing_block && child.style.box_.position == Position::Absolute {
            area_rect.unwrap_or(containing_rect)
        } else {
            static_rect
        };
        child.layout.abs_static_x = Some(static_rect.x);
        child.layout.abs_static_x_is_right_edge = false;
        child.layout.abs_static_y = Some(static_rect.y);
        let justify = effective_justify_self(child, justify_items);
        let align = effective_align_self_grid(child, align_items);
        // css-position-3 §3.5.2: with both insets set, an auto size fills
        // the inset-modified containing block only under `normal` or
        // `stretch` self-alignment. Otherwise the box is fit-content sized
        // and aligned in it, `baseline` as `start` and `last baseline` as
        // `end` (the `grid-baseline-align-001` reference; Chrome 154: a
        // `top: 24px; bottom: 0; align-self: baseline` item keeps its
        // 40px height). Laid out with the end inset `auto`, then moved.
        // css-align-3 §6.2: `auto` self-alignment behaves as `normal` on an
        // absolutely positioned box, whatever the grid's `*-items` say (the
        // `.area` of WPT `grid-minimum-contribution-baseline-shim` stays
        // stretched under `align-items: baseline`).
        let cb = area_rect.unwrap_or(containing_rect);
        let own_fit = |alignment: AlignSelf| !matches!(alignment, AlignSelf::Auto | AlignSelf::Stretch);
        let fit_inline = own_fit(child.style.layout.justify_self) && child.style.box_.width.is_auto()
            && !child.style.box_.left.is_auto() && !child.style.box_.right.is_auto();
        let fit_block = own_fit(child.style.layout.align_self) && child.style.box_.height.is_auto()
            && !child.style.box_.top.is_auto() && !child.style.box_.bottom.is_auto();
        let fitted = (fit_inline || fit_block).then(|| child.style.clone());
        if fitted.is_some() {
            let style = std::sync::Arc::make_mut(&mut child.style);
            if fit_inline {
                if rtl { style.box_.left = CssLength::Auto; } else { style.box_.right = CssLength::Auto; }
            }
            if fit_block { style.box_.bottom = CssLength::Auto; }
        }
        layout_positioned(engine, child, cb, font_px, root_font_px);
        if let Some(saved) = fitted {
            child.style = saved;
            let child_font_px = child.style.font_size_px(font_px, root_font_px);
            let inset = |length: &CssLength, base: f32| engine.res_len(length, child_font_px, base, root_font_px);
            let margin = child.layout.margin_rect;
            let dx = if fit_inline {
                let free = cb.w - inset(&child.style.box_.left, cb.w) - inset(&child.style.box_.right, cb.w) - margin.w;
                let safe = free < 0.0 && grid_self_alignment_is_safe(child, true, justify_safe);
                let end = if safe { 0.0 } else { free };
                let towards_end = match justify {
                    AlignItems::Center => free / 2.0,
                    AlignItems::FlexEnd | AlignItems::LastBaseline => end,
                    _ => 0.0,
                };
                if rtl { -towards_end } else { towards_end }
            } else { 0.0 };
            let dy = if fit_block {
                let free = cb.h - inset(&child.style.box_.top, cb.h) - inset(&child.style.box_.bottom, cb.h) - margin.h;
                let safe = free < 0.0 && grid_self_alignment_is_safe(child, false, align_safe);
                match align {
                    AlignItems::Center if !safe => free / 2.0,
                    AlignItems::FlexEnd | AlignItems::LastBaseline if !safe => free,
                    _ => 0.0,
                }
            } else { 0.0 };
            shift_rects(child, dx, dy);
        }
        let rtl = grid_justify_rtl(child, rtl, justify_items_physical);
        let inline_free = static_rect.w - child.layout.margin_rect.w;
        let block_free = static_rect.h - child.layout.margin_rect.h;
        // css-align-3 §4.2, §6.1: an absolutely positioned box does not
        // participate in baseline alignment, so `last baseline` falls back to
        // `end` (and `baseline` to `start`). css-align-3 makes that fallback
        // `safe`; WPT `abspos/grid-abspos-staticpos-align-self-last-baseline-*`
        // and Chrome 154 overflow the start edge of a too-small area, which
        // is followed here.
        let x = static_rect.x + if inline_free < 0.0
            && grid_self_alignment_is_safe(child, true, justify_safe) {
            if rtl { inline_free } else { 0.0 }
        } else { match justify {
            AlignItems::Center => inline_free / 2.0,
            AlignItems::FlexEnd | AlignItems::LastBaseline => if rtl { 0.0 } else { inline_free },
            _ => if rtl { inline_free } else { 0.0 },
        } };
        let y = static_rect.y + if block_free < 0.0
            && grid_self_alignment_is_safe(child, false, align_safe) {
            0.0
        } else { match align {
            AlignItems::Center => block_free / 2.0,
            AlignItems::FlexEnd | AlignItems::LastBaseline => block_free,
            _ => 0.0,
        } };
        let dx = if child.style.box_.left.is_auto() && child.style.box_.right.is_auto() {
            x - child.layout.margin_rect.x
        } else { 0.0 };
        let dy = if child.style.box_.top.is_auto() && child.style.box_.bottom.is_auto() {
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
        // These measure the simplified subgrid path's reuse.
        let _simplified = super::SimplifiedSubgrids::new();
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
        // Counts the scoped memo's sharing alone; the per-pass layer would
        // share the reference run's repeats too.
        let _pass = crate::layout::intrinsic_measurement::DisableIntrinsicPassMemo::new(true);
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
            std::sync::Arc::make_mut(&mut child.style).layout.order = index / 6 - 2;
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
            std::sync::Arc::make_mut(&mut root.children[23].style).layout.order = -10;
        }
    }

    #[test]
    fn grid_filtered_collection_copies_only_retained_paths_after_mutation() {
        let mut root = WebCore::new("div");
        let mut contents = WebCore::new("div");
        std::sync::Arc::make_mut(&mut contents.style).box_.display = Display::Contents;
        for index in 0..24 {
            let mut child = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut child.style);
            match index % 4 {
                0 => style.box_.display = Display::None,
                1 => style.box_.position = Position::Absolute,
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
            std::sync::Arc::make_mut(&mut root.children[0].children[0].style).box_.display = Display::Block;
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
            fonts: Default::default(),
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
    fn subgrid_retained_measurement_width_skips_reduction_without_extra_storage() {
        // These measure the simplified subgrid path's reuse.
        let _simplified = super::SimplifiedSubgrids::new();
        for width in [280.0, 417.5] {
            for direction in ["ltr", "rtl"] {
                let source = format!("{}<style>#grid{{direction:{direction}}}</style>",
                    subgrid_placement_source(""));
                let run = |repeat| repeated_preparation_reference(repeat, || {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    let mut frame = crate::frame::EngineFrame::new(
                        crate::parse_html(&source), width, 400.0);
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    GRID_SPAN_WIDTH_RESOLUTIONS.with(|count| count.set(0));
                    SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.set(0));
                    frame.update_frame();
                    let calls = GRID_SPAN_WIDTH_RESOLUTIONS.with(|count| count.get());
                    let reuses = SUBGRID_CHILD_PLACEMENT_REUSES.with(|count| count.get());
                    let mut geometry = Vec::new();
                    certified_group_geometry(&frame.doc.root, &mut geometry);
                    (geometry, calls, reuses)
                });
                let actual = run(false);
                let expected = run(true);
                assert_subgrid_placement_geometry(&actual.0, &expected.0,
                    &format!("retained width/{width}/{direction}"));
                assert!(actual.2 >= 4, "fixture must exercise measured subgrid children");
                assert!(expected.1 >= actual.1 + 4,
                    "four retained cell widths must skip reductions: {} vs {}",
                    actual.1, expected.1);
            }
        }
    }

    #[test]
    fn subgrid_fresh_placement_cold_pixels_and_geometry_elide_canonical_visits() {
        // These measure the simplified subgrid path's reuse.
        let _simplified = super::SimplifiedSubgrids::new();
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
            fonts: Default::default(),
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
            col_span: (0, 1), row_span: (0, 1), parent_collapsed: false, parent_rtl: false, x_baselines: Default::default(),
        };
        repeated_preparation_reference(false, || {
            let first = with_pass_subgrid_context(&mut retained, (0, 1), (0, 1), None, build,
                |context| context.col_px.as_ptr());
            let second = with_pass_subgrid_context(&mut retained, (1, 2), (0, 2), None, build, |context| {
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
            // A vertical grid's physical columns are its rows (`transposes_axes`).
            ("grid-template-columns:100px 200px;grid-template-rows:60px 90px;writing-mode:vertical-rl",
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
        // Content-based sizes hold the 1100px strip plus the 10px classic
        // `overflow: scroll` bar (css-overflow-4 §classic-scrollbars).
        for (minimum, track, expected) in [
            ("auto", "auto", 300.0), ("600px", "auto", 600.0),
            ("min-content", "auto", 1110.0), ("auto", "min-content", 1110.0),
            ("auto", "max-content", 1110.0),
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
            fonts: Default::default(),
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
            fonts: Default::default(),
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
                fonts: Default::default(),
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
    fn grid_template_area_items_contribute_every_column_to_max_content() {
        // space.com's header: an `auto` outer column holds a flex pill whose
        // grid places Sign in / Feed / Search by `grid-template-areas`. Its
        // max-content was the widest item (only Sign in fit under
        // `overflow:hidden`); Chrome 154 sums the three columns.
        for areas in ["k f s", "f s k"] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}#outer{{display:grid;grid-template-areas:"logo actions";
                grid-template-columns:minmax(25%,1fr) auto;width:600px}}
                #pill{{grid-area:actions;display:flex;padding:0 12px}}
                #grid{{display:grid;grid-template-columns:auto auto auto;grid-template-areas:"{areas}";
                height:20px;overflow:hidden}}#k{{width:80px}}#f{{width:70px}}#s{{width:84px}}</style>
                <div id=outer><div style="grid-area:logo"></div><div id=pill><div id=grid>
                <div id=k style="grid-area:k"></div><div id=f style="grid-area:f"></div>
                <div id=s style="grid-area:s"></div></div></div></div>"#), 1280.0);
            let rect = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
            assert!((rect("pill").w - 258.0).abs() < 0.01, "{areas}: {:?}", rect("pill"));
            let first = if areas == "k f s" { "k" } else { "f" };
            assert!((rect(first).x - rect("grid").x).abs() < 0.01, "{areas}: {first} leads");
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
        fonts: Default::default(),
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
