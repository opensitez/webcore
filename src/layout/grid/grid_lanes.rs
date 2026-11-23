//! css-grid-3 grid lanes ("masonry") layout: `display: grid-lanes` and
//! `inline-grid-lanes` (a `Display::Grid`/`InlineGrid` with
//! `BoxGroup::grid_lanes`).
//!
//! The grid axis has real tracks (the lanes); items stack one after another
//! in the other, the stacking axis (css-grid-3 §2). The work splits in four:
//!
//! 1. **Lanes** (§3): the grid-axis template, line names, areas and implicit
//!    tracks resolve as in grid. Explicitly placed items count for their own
//!    tracks; an auto-placed item counts for every track it could start at
//!    (§3.4: "treated as existing at every possible start line"). The
//!    contributions feed grid's span growth and `resolve_to_pixels`.
//! 2. **Placement** (§4.4): each item takes the start line whose spanned
//!    tracks have the smallest running position. Lines within
//!    `flow-tolerance` of it tie; the first tied line at or after the
//!    auto-placement cursor wins (or the first one), and the cursor moves past
//!    the item. Running positions grow by the item's outer size (floored at
//!    zero) plus the stacking gap. `grid-lanes-pack: dense` backfills an
//!    earlier hole as wide as the item's normal placement.
//! 3. **Final layout**: grid itself lays the items out. The container's style
//!    is replaced for the pass: the lanes become fixed tracks, every item gets
//!    its own stacking track (`max-content` rows for column lanes,
//!    `fit-content(100%)` columns for row lanes) and an explicit placement,
//!    and the stacking gap and content alignment are zeroed. So grid-axis
//!    self-alignment, stretching, margins, writing modes and replaced items
//!    all behave as in grid. Column lanes measure the items' block sizes in
//!    that pass; it repeats until the placement it gives is the one it used.
//!    Row lanes take the items' inline sizes and lane contributions from one
//!    measuring pass with each item in its own rows and column.
//! 4. **Stacking** (§6): every item moves along the stacking axis to its
//!    running position, with `fill-reverse`, stacking-axis content alignment
//!    (`align-content` / `justify-content`, distributed values falling back)
//!    and self-alignment of items next to a gap. An auto stacking size is the
//!    stacking range (§5), fed back to the pass as a definite size.
//!
//! `grid-lanes-direction` (`row`/`column`, `fill-reverse`, `track-reverse`)
//! and `grid-lanes-pack` are the WPT/Chrome spellings; the draft leaves the
//! orientation property open and folds `dense` into `grid-auto-flow`, which
//! is honoured too. `flow-tolerance` is the draft's `fit-tolerance`.
//! Not done: subgrids, baselines, fragmentation, stacking-axis abspos lines.

use super::*;

/// Passes of the column-lanes measuring loop before the placement is kept.
const MAX_PASSES: usize = 4;

/// Whether the lanes are columns (items stack in the block axis). css-grid-3
/// §2.3: `normal` makes them rows only when `grid-template-columns` is
/// `none` and `grid-template-rows` is not.
pub(crate) fn lane_columns(style: &ComputedStyle) -> bool {
    let rare = style.rare();
    match rare.grid_lanes_direction.axis {
        1 => false,
        2 => true,
        _ => {
            let none = |tracks: &[GridTrackSize], repeat: &[GridTrackSize], subgrid: bool|
                tracks.is_empty() && repeat.is_empty() && !subgrid;
            !(none(&rare.grid_template_columns, &rare.auto_repeat_columns, style.layout.subgrid_columns)
                && !none(&rare.grid_template_rows, &rare.auto_repeat_rows, style.layout.subgrid_rows))
        }
    }
}

/// One in-flow item: its path, its explicit lanes (track range in the
/// implicit grid) or its span when auto-placed.
#[derive(Clone, Debug)]
struct LaneItem {
    path: Vec<usize>,
    explicit: Option<(usize, usize)>,
    span: usize,
}

/// The grid axis after placement resolution: every track of the implicit
/// grid, the items, and the explicit grid's offset in it.
struct Lanes {
    columns: bool,
    tracks: Vec<GridTrackSize>,
    items: Vec<LaneItem>,
    origin: usize,
    /// `auto-fit` tracks removed by §3.3.1, as indices before removal.
    collapsed: Vec<usize>,
    /// The lane axis's line names (with area names), in explicit-grid lines.
    names: std::collections::HashMap<String, Vec<usize>>,
    /// Explicit tracks in the lane axis (before `auto-fit` collapse).
    explicit: usize,
}

impl Lanes {
    fn n(&self) -> usize { self.tracks.len() }

    /// The line names in the lanes' own lines (past the implicit leading
    /// tracks, without collapsed tracks), for the grid passes: subgrids and
    /// abspos items resolve them there.
    fn pass_names(&self) -> std::collections::HashMap<String, Vec<usize>> {
        self.names.iter().map(|(name, lines)| {
            let mut lines: Vec<usize> = lines.iter().map(|line| {
                let line = line + self.origin;
                line - self.collapsed.iter().filter(|track| **track < line).count()
            }).collect();
            lines.dedup();
            (name.clone(), lines)
        }).collect()
    }

    fn auto_track(&self) -> GridTrackSize { GridTrackSize::default() }

    /// A numeric line of the lane axis (1-based, negative from the explicit
    /// end) as a line of the passes, whose tracks start at the implicit
    /// grid's first track and drop collapsed ones; 0 (`auto`) before it.
    fn pass_line(&self, line: i32) -> i32 {
        let index = if line > 0 { line as i64 - 1 } else { self.explicit as i64 + 1 + line as i64 } + self.origin as i64;
        if index < 0 { return 0; }
        let index = index - self.collapsed.iter().filter(|&&track| (track as i64) < index).count() as i64;
        (index + 1).min(i32::MAX as i64) as i32
    }

    /// The track ranges an item may occupy: its explicit one, or every start.
    fn candidates(&self, item: &LaneItem) -> Vec<(usize, usize)> {
        match item.explicit {
            Some(range) => vec![range],
            None => (0..=self.n().saturating_sub(item.span)).map(|start| (start, start + item.span)).collect(),
        }
    }
}

fn resolve_lanes(node: &WebCore, style: &ComputedStyle) -> Lanes {
    let columns = lane_columns(style);
    let rare = style.rare();
    let template: Vec<GridTrackSize> = if columns { &rare.grid_template_columns } else { &rare.grid_template_rows }
        .iter().filter(|track| !is_auto_repeat_marker(track)).cloned().collect();
    let area_map = build_area_map(&rare.grid_template_areas);
    let (col_names, row_names) = placement_line_names(style, &area_map);
    let names = if columns { &col_names } else { &row_names };
    let areas = &rare.grid_template_areas;
    let area_tracks = if columns { areas.iter().map(Vec::len).max().unwrap_or(0) } else { areas.len() };
    let auto = |offset: isize| if columns { style.grid_auto_column_track(offset) } else { style.grid_auto_row_track(offset) }.clone();
    let mut explicit_tracks = template;
    for index in 0..area_tracks.saturating_sub(explicit_tracks.len()) { explicit_tracks.push(auto(index as isize)); }
    let explicit = explicit_tracks.len();
    let mut placed = Vec::new();
    for path in collect_ordered_grid_items(node) {
        let child = grid_child_ref(node, &path);
        let axis = style_axis(&child.style, columns, explicit, names);
        placed.push((path, axis));
    }
    let origin = placed.iter().filter(|(_, axis)| axis.definite).map(|(_, axis)| (-axis.start).max(0) as usize)
        .max().unwrap_or(0);
    let mut n = explicit + origin;
    for (_, axis) in &placed {
        if axis.definite { n = n.max((axis.end + origin as isize).max(0) as usize); } else { n = n.max(axis.span()); }
    }
    let tracks = (0..n).map(|index| {
        let offset = index as isize - origin as isize;
        if offset < 0 { auto(offset) }
        else if (offset as usize) < explicit { explicit_tracks[offset as usize].clone() }
        else { auto(offset - explicit as isize) }
    }).collect();
    let items = placed.into_iter().map(|(path, axis)| {
        let span = axis.span();
        let explicit = axis.definite.then(|| {
            let start = (axis.start + origin as isize).max(0) as usize;
            (start, ((axis.end + origin as isize).max(0) as usize).max(start + 1).min(n))
        });
        LaneItem { path, explicit, span: span.min(n.max(1)) }
    }).collect();
    let names = names.clone();
    let mut lanes = Lanes { columns, tracks, items, origin, collapsed: Vec::new(), names, explicit };
    let fit = rare.auto_fit_ranges[if columns { 0 } else { 1 }];
    if let Some((start, end)) = fit { collapse_auto_fit(&mut lanes, start as usize + origin, end as usize + origin); }
    lanes
}

/// css-grid-3 §3.3.1: of the repeated `auto-fit` tracks `start..end`,
/// collapse those that are unoccupied: not under an explicitly placed item
/// and not among the first N tracks, N the sum of the auto-placed items'
/// spans. The tracks are removed from the lanes.
fn collapse_auto_fit(lanes: &mut Lanes, start: usize, end: usize) {
    let n = lanes.n();
    let mut occupied = vec![false; n];
    for (from, to) in lanes.items.iter().filter_map(|item| item.explicit) {
        for slot in &mut occupied[from.min(n)..to.min(n)] { *slot = true; }
    }
    // The first N tracks count as occupied (Chrome 155 and WPT
    // `auto-repeat/column-auto-repeat-021`: with N = 7 the unoccupied
    // eighth track collapses although only five tracks were unoccupied).
    let budget: usize = lanes.items.iter().filter(|item| item.explicit.is_none()).map(|item| item.span).sum();
    let mut keep = vec![true; n];
    for track in 0..n {
        if occupied[track] || track < budget { continue; }
        if (start..end).contains(&track) { keep[track] = false; }
    }
    if !keep.iter().any(|kept| *kept) { if let Some(first) = keep.first_mut() { *first = true; } }
    if keep.iter().all(|kept| *kept) { return; }
    let before = |line: usize| keep[..line.min(n)].iter().filter(|kept| **kept).count();
    for item in &mut lanes.items {
        item.explicit = item.explicit.map(|(from, to)| (before(from), before(to).max(before(from) + 1)));
    }
    lanes.collapsed = (0..n).filter(|track| !keep[*track]).collect();
    let mut index = 0;
    lanes.tracks.retain(|_| { index += 1; keep[index - 1] });
    let remaining = lanes.tracks.len();
    for item in &mut lanes.items { item.span = item.span.min(remaining.max(1)); }
}

/// The lane axis's auto-repeat pattern when it holds an intrinsic size
/// (css-grid-3 §3.1.1); fixed patterns repeat as in grid.
fn intrinsic_lane_pattern(style: &ComputedStyle, columns: bool) -> Option<Vec<GridTrackSize>> {
    let rare = style.rare();
    let pattern = if columns { &rare.auto_repeat_columns } else { &rare.auto_repeat_rows };
    (!pattern.is_empty() && !pattern.iter().all(crate::css::grid_parse::fixed_size)).then(|| pattern.clone())
}

/// Replace the lane axis's auto-repeat by `count` repetitions.
fn expand_lane_repeat(style: &mut ComputedStyle, columns: bool, count: usize) {
    let axis = if columns { 0 } else { 1 };
    let rare = style.rare();
    let pattern = if columns { rare.auto_repeat_columns.clone() } else { rare.auto_repeat_rows.clone() };
    let auto_fit = if columns { rare.auto_fit_columns } else { rare.auto_fit_rows };
    let repeat_names = rare.auto_repeat_line_names.clone();
    let mut tracks = if columns { rare.grid_template_columns.clone() } else { rare.grid_template_rows.clone() };
    let names = if columns { &mut style.layout.grid_col_line_names } else { &mut style.layout.grid_row_line_names };
    let range = expand_auto_repeat_axis(&mut tracks, names, &pattern, repeat_names.as_ref().map(|names| &names[axis]),
        count);
    let rare = style.rare_mut();
    if columns {
        rare.grid_template_columns = tracks;
        rare.auto_repeat_columns = Vec::new();
    } else {
        rare.grid_template_rows = tracks;
        rare.auto_repeat_rows = Vec::new();
    }
    rare.auto_fit_ranges[axis] = range.filter(|_| auto_fit);
    if rare.auto_repeat_columns.is_empty() && rare.auto_repeat_rows.is_empty() { rare.auto_repeat_line_names = None; }
}

/// css-grid-3 §3.1.1: the number of repetitions of an intrinsic lane
/// pattern. The listing is repeated `floor(2 + (largest span - 2) / pattern
/// length)` times (at least once) and sized as in §3.4 with every item
/// auto-placed and no space limit; each pattern track takes the largest size
/// at its index, and those fixed sizes count the repetitions that fit.
/// `contributions` gives the items' `(start, end, minimum, min-content,
/// max-content)` contributions at every start of a hypothetical lanes.
#[allow(clippy::too_many_arguments)]
fn intrinsic_repeat_count(engine: &LayoutEngine, node: &WebCore, style: &ComputedStyle, columns: bool,
    pattern: &[GridTrackSize], space: RepeatSpace, font_px: f32, root_font_px: f32,
    contributions: &dyn Fn(&Lanes, f32) -> Vec<(usize, usize, f32, f32, f32)>) -> usize {
    let lengths = GridTrackLengthContext::from_engine(engine);
    let template = if columns { &style.rare().grid_template_columns } else { &style.rare().grid_template_rows };
    let at = template.iter().position(is_auto_repeat_marker).unwrap_or(0);
    let gap_len = if columns { &style.layout.column_gap } else { &style.layout.row_gap };
    let basis = match space { RepeatSpace::Fit(size) | RepeatSpace::Reach(size) => size, RepeatSpace::Once => 0.0 };
    let gap = if gap_len.is_auto() { 0.0 } else { engine.res_len(gap_len, font_px, basis, root_font_px).max(0.0) };
    let mut probe = resolve_lanes(node, &{
        let mut once = style.clone();
        expand_lane_repeat(&mut once, columns, 1);
        once.rare_mut().auto_fit_ranges = [None; 2];
        once
    });
    let largest = probe.items.iter().map(|item| item.explicit.map_or(item.span, |(from, to)| to - from)).max().unwrap_or(1);
    let len = pattern.len().max(1);
    let repetitions = ((2.0 + (largest as f32 - 2.0) / len as f32).floor() as usize).max(1);
    let mut hypothetical = style.clone();
    expand_lane_repeat(&mut hypothetical, columns, repetitions);
    let listing = if columns { &hypothetical.rare().grid_template_columns } else { &hypothetical.rare().grid_template_rows };
    let mut tracks: Vec<GridTrackSize> = listing.clone();
    let auto = |offset: isize| if columns { style.grid_auto_column_track(offset) } else { style.grid_auto_row_track(offset) }.clone();
    let explicit = tracks.len();
    for offset in 0..largest.saturating_sub(explicit) { tracks.push(auto(offset as isize)); }
    if !matches!(space, RepeatSpace::Fit(_) | RepeatSpace::Reach(_)) { percentages_as_auto(&mut tracks); }
    probe.tracks = tracks;
    probe.origin = 0;
    probe.collapsed.clear();
    let n = probe.n();
    for item in &mut probe.items {
        item.span = item.explicit.map_or(item.span, |(from, to)| to - from).clamp(1, n.max(1));
        item.explicit = None;
    }
    let spans = contributions(&probe, gap);
    let spanning = spans.clone();
    let (mins, maxes) = grow_lane_tracks(&probe.tracks, &probe.auto_track(), spans, basis, gap, font_px, root_font_px,
        lengths);
    let sizes = used_lane_sizes(&probe, &mins, &maxes, None, gap, font_px, root_font_px, lengths, false, &spanning);
    let fixed: Vec<GridTrackSize> = (0..pattern.len()).map(|index| {
        let size = (0..repetitions).filter_map(|repetition| sizes.get(at + repetition * len + index).copied())
            .fold(0.0, f32::max);
        px_track(size)
    }).collect();
    auto_repeat_repetitions(template, &fixed, space, gap, font_px, root_font_px, lengths)
}

/// css-grid-1 §12.5 for the grid axis: grow the tracks for the items'
/// `(start, end, automatic minimum, min-content, max-content)` contributions.
/// Returns the base sizes and growth limits. (The span stages follow
/// `layout_grid_tracks`.)
#[allow(clippy::too_many_arguments)]
fn grow_lane_tracks(
    col_tracks: &[GridTrackSize],
    auto_track: &GridTrackSize,
    mut col_spans: Vec<(usize, usize, f32, f32, f32)>,
    content_w: f32,
    col_gap: f32,
    font_px: f32,
    root_font_px: f32,
    track_lengths: GridTrackLengthContext,
) -> (Vec<f32>, Vec<f32>) {
    let n_measured_cols = col_tracks.len();
    let mut col_content_widths = vec![0.0f32; n_measured_cols];
    let mut col_min_widths = vec![0.0f32; n_measured_cols];
    let sizing_kinds: Vec<_> = (0..n_measured_cols).map(|index| {
        let track = col_tracks.get(index).unwrap_or(auto_track);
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
        let track = col_tracks.get(index).unwrap_or(auto_track);
        let (min_kind, min_value, min_calc, max_kind, max_value, max_calc) = if track.kind == GridTrackKind::MinMax {
            (track.min_kind, track.min_value, track.min_calc_length.as_ref(),
                track.max_kind, track.max_value, track.max_calc_length.as_ref())
        } else {
            (track.kind, track.value, track.calc_length.as_ref(), track.kind, track.value, track.calc_length.as_ref())
        };
        for (kind, value, calc, sizes, eligible) in [
            (min_kind, min_value, min_calc, &mut col_min_widths, &mut min_eligible),
            (max_kind, max_value, max_calc, &mut col_content_widths, &mut max_eligible),
        ] {
            if matches!(kind, GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Calc) {
                sizes[index] = resolve_track_component_px(kind, value, value, calc, content_w, font_px,
                    root_font_px, 0.0, 0.0, track_lengths).max(0.0);
                eligible[index] = false;
            }
        }
        col_content_widths[index] = col_content_widths[index].max(col_min_widths[index]);
    }
    let fit_limits = (0..n_measured_cols).any(|index| {
        col_tracks.get(index).unwrap_or(auto_track).kind == GridTrackKind::FitContent
    }).then(|| {
        (0..n_measured_cols).map(|index| {
            let track = col_tracks.get(index).unwrap_or(auto_track);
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
    let column_group = |start, end| span_growth_group(Some((col_tracks, auto_track)), start, end);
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
                let (sizes, eligible, limits, purpose) = if matches!(phase, IntrinsicGrowthPhase::Minimum
                    | IntrinsicGrowthPhase::MinContentMinimum | IntrinsicGrowthPhase::MaxContentMinimum)
                {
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
                    Some((col_tracks, auto_track)), Some(eligible), limits, purpose, Some(group), &mut scratch);
            }
        }
        first = end;
    }
    for c in 0..n_measured_cols {
        if col_min_widths[c] > col_content_widths[c] { col_content_widths[c] = col_min_widths[c]; }
    }
    (col_min_widths, col_content_widths)
}

/// The used lane sizes from base sizes and growth limits: against a definite
/// size through grid's maximize / flex / stretch steps, else at their growth
/// limits with flexible tracks sharing the largest fraction they need
/// (css-grid-1 §12.6-12.8).
#[allow(clippy::too_many_arguments)]
fn used_lane_sizes(lanes: &Lanes, base: &[f32], limits: &[f32], space: Option<f32>, gap: f32,
    font_px: f32, root_font_px: f32, lengths: GridTrackLengthContext, stretch: bool,
    spanning: &[(usize, usize, f32, f32, f32)]) -> Vec<f32> {
    if let Some(space) = space {
        return resolve_to_pixels(&lanes.tracks, &lanes.auto_track(), space, gap, lanes.n(), font_px,
            root_font_px, limits, base, lengths, stretch);
    }
    let factor = |track: &GridTrackSize| match track.kind {
        GridTrackKind::Fractional => track.value,
        GridTrackKind::MinMax if track.max_kind == GridTrackKind::Fractional => track.max_value,
        _ => 0.0,
    };
    // css-grid-2 §12.7.1: the flex fraction is the largest of each flexible
    // track's base size over its factor (not its growth limit, which took
    // the spanning items' max-content unevenly) and of the size of an fr
    // each item crossing a flexible track needs for its max-content
    // contribution over the tracks it spans (a spanning item's automatic
    // minimum is 0 there, §6.6; WPT `intrinsic-sizing/grid-lanes-intrinsic-
    // sizing-rows-001-fr`: a 4ch item over `2fr 1fr`).
    let mut fraction = lanes.tracks.iter().enumerate().filter(|(_, track)| factor(track) > 0.0)
        .map(|(index, track)| base[index] / factor(track).max(1.0)).fold(0.0, f32::max);
    for &(start, end, _, _, max_content) in spanning {
        let end = end.min(lanes.n());
        if start >= end || !lanes.tracks[start..end].iter().any(|track| factor(track) > 0.0) { continue; }
        let mut leftover = max_content - gap * (end - start - 1) as f32;
        let mut factors = 0.0;
        for index in start..end {
            let flex = factor(&lanes.tracks[index]);
            if flex > 0.0 { factors += flex } else { leftover -= base[index] }
        }
        if leftover > 0.0 { fraction = fraction.max(leftover / factors.max(1.0)); }
    }
    lanes.tracks.iter().enumerate().map(|(index, track)| {
        let size = limits[index].max(base[index]);
        // css-grid-2 §12.7.1: a flexible lane is the flex fraction times its
        // factor, floored by its base size, not its growth limit (WPT
        // `track-sizing/grid-lanes-fr-rows-indefinite-001`: a 100px item
        // makes `minmax(0, 0.4fr)` lanes 40px, not 100px).
        if factor(track) > 0.0 { (fraction * factor(track)).max(base[index]) } else { size }
    }).collect()
}

/// Percentages of an indefinite grid-axis size behave as `auto` (css-grid-1
/// §7.2.1).
fn percentages_as_auto(tracks: &mut [GridTrackSize]) {
    let has = |kind: GridTrackKind, calc: &Option<CssLength>|
        kind == GridTrackKind::Percent || kind == GridTrackKind::Calc && calc.as_ref().is_some_and(CssLength::has_percentage);
    for track in tracks {
        if track.kind == GridTrackKind::MinMax {
            if has(track.min_kind, &track.min_calc_length) { (track.min_kind, track.min_value, track.min_calc_length) = (GridTrackKind::Auto, 0.0, None); }
            if has(track.max_kind, &track.max_calc_length) { (track.max_kind, track.max_value, track.max_calc_length) = (GridTrackKind::Auto, 0.0, None); }
        } else if track.kind == GridTrackKind::FitContent {
            if has(track.max_kind, &track.max_calc_length) { *track = GridTrackSize::default(); }
        } else if has(track.kind, &track.calc_length) {
            *track = GridTrackSize::default();
        }
    }
}

/// Column contributions of every item at every start it may take
/// (css-grid-3 §3.4). `content_w` is the definite grid-axis size, if any.
fn column_contributions(engine: &LayoutEngine, node: &WebCore, lanes: &Lanes, content_w: Option<f32>,
    gap: f32, font_px: f32, root_font_px: f32, lengths: GridTrackLengthContext) -> Vec<(usize, usize, f32, f32, f32)> {
    // css-grid-2 §9: a subgrid's axes match its parent's physically, so a
    // vertical subgrid's `grid-template-rows: subgrid` shares the lanes'
    // columns. Its contributions are measured on a copy whose vertical
    // subgrids are transposed, as grid's intrinsic sizing does (WPT
    // `subgrid/grid-subgridded-to-grid-lanes/column-subgrid-orthogonal-
    // writing-mode-001`).
    if node.style.text.writing_mode == WritingMode::HorizontalTB && has_vertical_subgrid(node) {
        let mut physical = node.clone();
        let mut saved = Vec::new();
        physicalize_subgrids(&mut physical, &mut Vec::new(), false, &mut saved);
        let spans = physical_column_contributions(engine, &physical, lanes, content_w, gap, font_px, root_font_px,
            lengths);
        restore_subgrids(&mut physical, saved);
        return spans;
    }
    physical_column_contributions(engine, node, lanes, content_w, gap, font_px, root_font_px, lengths)
}

#[allow(clippy::too_many_arguments)]
fn physical_column_contributions(engine: &LayoutEngine, node: &WebCore, lanes: &Lanes, content_w: Option<f32>,
    gap: f32, font_px: f32, root_font_px: f32, lengths: GridTrackLengthContext) -> Vec<(usize, usize, f32, f32, f32)> {
    let auto = lanes.auto_track();
    let mut spans = Vec::new();
    for item in &lanes.items {
        let child = grid_child_ref(node, &item.path);
        if is_column_subgrid(child) {
            subgrid_column_contributions(engine, node, lanes, item, content_w, gap, font_px, root_font_px, lengths,
                &mut spans);
            continue;
        }
        let child_font = child.style.font_size_px(font_px, root_font_px);
        let mut measured: Vec<(Option<u32>, IntrinsicSizes, ResolvedBox)> = Vec::new();
        for (start, end) in lanes.candidates(item) {
            if !column_span_needs_intrinsic_measurement(&lanes.tracks, &auto, start, end) { continue; }
            let width_basis = content_w.and_then(|content_w| (start..end).try_fold(0.0, |width, column| {
                definite_row_track_size(&lanes.tracks[column], Some(content_w), font_px, root_font_px, lengths)
                    .map(|track| width + track)
            })).map(|width| width + gap * end.saturating_sub(start + 1) as f32);
            let key = width_basis.map(f32::to_bits);
            let (sizes, outer) = match measured.iter().find(|(k, _, _)| *k == key) {
                Some((_, sizes, outer)) => (*sizes, *outer),
                None => {
                    let (sizes, outer) = measure_grid_item_column_contribution(engine, child, font_px, root_font_px,
                        content_w.unwrap_or(0.0), width_basis, None, ColumnContentDemand::Both);
                    measured.push((key, sizes, outer));
                    (sizes, outer)
                }
            };
            let minimum = grid_item_minimum_column_contribution(engine, child, child_font, root_font_px,
                width_basis, &outer, sizes, &lanes.tracks, &auto, start, end, gap);
            spans.push((start, end, minimum, sizes.min_content, sizes.max_content));
        }
    }
    spans
}

/// css-grid-3 §3.4.1: a column subgrid in column lanes contributes through
/// its items, as in grid (css-grid-2 §9, `column_subgrid_items`, with the
/// extra margins of its edges and gutters), not as one item. An explicitly
/// placed subgrid's items count in their own lanes; an auto-placed one is
/// taken at every start it may take, and does not inherit line names
/// (css-grid-3 §3.2).
#[allow(clippy::too_many_arguments)]
fn subgrid_column_contributions(engine: &LayoutEngine, node: &WebCore, lanes: &Lanes, item: &LaneItem,
    content_w: Option<f32>, gap: f32, font_px: f32, root_font_px: f32, lengths: GridTrackLengthContext,
    spans: &mut Vec<(usize, usize, f32, f32, f32)>) {
    let auto = lanes.auto_track();
    let child = grid_child_ref(node, &item.path);
    let empty = std::collections::HashMap::new();
    let names = if item.explicit.is_some() { &lanes.names } else { &empty };
    let rtl = node.style.text.direction == Direction::RTL;
    let n = lanes.n();
    // csswg-drafts#10926: every subgrid of an auto-placed chain accommodates
    // its items' contributions (with their extra margins) at every column
    // they could land in, so an auto-placed subgrid's items, laid out once
    // from its first start, count at every start of their own span (WPT
    // `track-sizing/column-subgrid-extra-margin-002`: an empty span-2
    // subgrid's 50px start padding sizes all four columns).
    let floating = item.explicit.is_none();
    let candidates = if floating { lanes.candidates(item).into_iter().take(1).collect() } else { lanes.candidates(item) };
    for (start, end) in candidates {
        let mut items = Vec::new();
        column_subgrid_items(engine, child, &item.path, (start, end), (0, 1), [names, &empty],
            [lanes.origin, 0], gap, font_px, root_font_px, content_w.unwrap_or(0.0), None, rtl, &mut items);
        let positions = |from: usize, to: usize| if floating {
            (0..=n.saturating_sub(to - from)).map(|start| (start, start + to - from)).collect::<Vec<_>>()
        } else { vec![(from, to)] };
        for sub in items {
            let (sub_from, sub_to) = (sub.start.min(n), sub.end.min(n));
            if sub_to <= sub_from { continue; }
            for (from, to) in positions(sub_from, sub_to) {
                if !column_span_needs_intrinsic_measurement(&lanes.tracks, &auto, from, to) { continue; }
                if !sub.leaf {
                    let edge = sub.extra.max(0.0);
                    spans.push((from, to, edge, edge, edge));
                    continue;
                }
                let leaf = grid_child_ref(node, &sub.path);
                let width_basis = content_w.and_then(|content_w| (from..to).try_fold(0.0, |width, column| {
                    definite_row_track_size(&lanes.tracks[column], Some(content_w), sub.font_px, root_font_px, lengths)
                        .map(|track| width + track)
                })).map(|width| width + gap * to.saturating_sub(from + 1) as f32);
                let (sizes, outer) = measure_grid_item_column_contribution(engine, leaf, sub.font_px, root_font_px,
                    content_w.unwrap_or(0.0), width_basis, sub.stretched, ColumnContentDemand::Both);
                let minimum = grid_item_minimum_column_contribution(engine, leaf,
                    leaf.style.font_size_px(sub.font_px, root_font_px), root_font_px, width_basis, &outer, sizes,
                    &lanes.tracks, &auto, from, to, gap);
                spans.push((from, to, (minimum + sub.extra).max(0.0), (sizes.min_content + sub.extra).max(0.0),
                    (sizes.max_content + sub.extra).max(0.0)));
            }
        }
    }
}

/// Tolerance of a placement tie in px (`None`: `infinite`). css-grid-3 §4.2:
/// `normal` is 1em; percentages refer to the grid-axis content size.
fn tolerance(engine: &LayoutEngine, style: &ComputedStyle, grid_axis_size: f32, font_px: f32, root_font_px: f32)
    -> Option<f32> {
    match &style.rare().flow_tolerance {
        FlowTolerance::Normal => Some(font_px),
        FlowTolerance::Infinite => None,
        FlowTolerance::Length(length) => Some(engine.res_len(length, font_px, grid_axis_size, root_font_px).max(0.0)),
    }
}

/// `grid-lanes-pack: dense`, or `dense` in `grid-auto-flow`.
fn dense(style: &ComputedStyle) -> bool {
    style.rare().grid_lanes_pack_dense
        || matches!(style.layout.grid_auto_flow, GridAutoFlow::RowDense | GridAutoFlow::ColumnDense)
}

/// The placement of one item: its track range and stacking position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LanePlacement {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) position: f32,
}

/// The inputs `place_items` needs per item.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacementInput {
    pub(crate) explicit: Option<(usize, usize)>,
    pub(crate) span: usize,
    pub(crate) outer: f32,
}

/// css-grid-3 §4.4 item placement over `n` tracks. `sizes` (the used track
/// sizes) lets dense packing compare a hole's width with the normal
/// placement's; without them only equal spans compare.
pub(crate) fn place_items(items: &[PlacementInput], n: usize, gap: f32, tolerance: Option<f32>, dense: bool,
    track_reverse: bool, sizes: Option<&[f32]>) -> Vec<LanePlacement> {
    let n = n.max(1);
    let mirror = |(start, end): (usize, usize)| if track_reverse { (n - end, n - start) } else { (start, end) };
    let width = |(start, end): (usize, usize)| sizes.map(|sizes| {
        let (start, end) = mirror((start, end));
        sizes[start.min(sizes.len())..end.min(sizes.len())].iter().sum::<f32>()
    });
    let mut running = vec![0.0f32; n];
    // Free intervals `[from, to]` an item may occupy (dense packing): `to` is
    // the last stacking position its end may reach.
    let mut holes: Vec<Vec<(f32, f32)>> = vec![Vec::new(); n];
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let outer = item.outer.max(0.0);
        let (start, end) = match item.explicit {
            Some(range) => mirror((range.0.min(n - 1), range.1.min(n).max(range.0.min(n - 1) + 1))),
            None => {
                let span = item.span.clamp(1, n);
                let max_pos = |start: usize| running[start..start + span].iter().copied().fold(f32::MIN, f32::max);
                let best = (0..=n - span).map(max_pos).fold(f32::INFINITY, f32::min);
                let threshold = tolerance.map_or(f32::INFINITY, |tolerance| best + tolerance + 0.01);
                let tied: Vec<usize> = (0..=n - span).filter(|&start| max_pos(start) <= threshold).collect();
                let start = tied.iter().copied().find(|&start| start >= cursor).unwrap_or(tied[0]);
                (start, start + span)
            }
        };
        let position = running[start..end].iter().copied().fold(f32::MIN, f32::max);
        // Dense packing backfills explicitly placed items too, in their own
        // tracks (Chrome 155: `dense-packing/column-dense-packing-001`).
        let starts = if item.explicit.is_some() { start..start + 1 } else { 0..n + 1 - (end - start) };
        if dense
            && let Some((hole_start, at)) = dense_hole(&holes, &running, starts, end - start, outer, position,
                width((start, end)), &width, tolerance)
        {
            let hole_end = hole_start + (end - start);
            for (track, holes) in holes.iter_mut().enumerate().take(hole_end).skip(hole_start) {
                // In a track's open end: it advances, leaving a hole above.
                if at >= running[track] - 0.01 {
                    if at - gap - running[track] > 0.01 { holes.push((running[track], at - gap)); }
                    running[track] = at + outer + gap;
                    continue;
                }
                // Split every hole the item covers.
                let mut kept = Vec::new();
                for &(from, to) in holes.iter() {
                    if to < at || from > at + outer { kept.push((from, to)); continue; }
                    if at - gap - from > 0.01 { kept.push((from, at - gap)); }
                    if to - (at + outer + gap) > 0.01 { kept.push((at + outer + gap, to)); }
                }
                *holes = kept;
            }
            let (start, end) = mirror((hole_start, hole_end));
            out.push(LanePlacement { start, end, position: at });
            continue;
        }
        if dense {
            for track in start..end {
                if position - gap - running[track] > 0.01 { holes[track].push((running[track], position - gap)); }
            }
        }
        for track in &mut running[start..end] { *track = position + outer + gap; }
        if item.explicit.is_none() { cursor = end; }
        let (start, end) = mirror((start, end));
        out.push(LanePlacement { start, end, position });
    }
    out
}

/// The earliest hole spanning `span` tracks that holds `outer` before
/// `limit`, with the same used width as the normal placement. Holes within
/// `tolerance` of the earliest one tie, and the first start among them wins
/// (css-grid-3 §4.4; WPT `dense-packing/column-dense-packing-flow-
/// tolerance-002`: a hole 5px down in lanes 1-2 beats one at 0 in lanes 4-5
/// under `flow-tolerance: 5px`).
#[allow(clippy::too_many_arguments)]
fn dense_hole(holes: &[Vec<(f32, f32)>], running: &[f32], starts: std::ops::Range<usize>, span: usize, outer: f32,
    limit: f32, width: Option<f32>, width_of: &impl Fn((usize, usize)) -> Option<f32>, tolerance: Option<f32>)
    -> Option<(usize, f32)> {
    // A track is free in its holes and from its running position on, so a
    // spanner can take a hole of one track beside the open end of another
    // (WPT `dense-packing/column-dense-packing-multi-span-010`: item 4 fills
    // lanes 2-3 from the top, under lane 3's 40px hole).
    let free_in = |track: usize| holes[track].iter().copied().chain([(running[track], f32::INFINITY)]);
    let mut fits: Vec<(usize, f32)> = Vec::new();
    for start in starts.filter(|start| start + span <= holes.len()) {
        if let (Some(width), Some(other)) = (width, width_of((start, start + span)))
            && (width - other).abs() > 0.01 { continue; }
        // Intersect the tracks' free intervals.
        let mut free: Vec<(f32, f32)> = free_in(start).collect();
        for track in start + 1..start + span {
            let mut next = Vec::new();
            for &(a, b) in &free {
                for (c, d) in free_in(track) {
                    let (from, to) = (a.max(c), b.min(d));
                    if to >= from { next.push((from, to)); }
                }
            }
            free = next;
        }
        // The earliest fitting hole at this start.
        // Only a real hole counts: in at least one track, above its running
        // position (open ends alone are the normal placement's choice).
        if let Some(from) = free.iter().filter(|&&(from, to)| to - from + 0.01 >= outer && from < limit - 0.01
                && (start..start + span).any(|track| from < running[track] - 0.01))
            .map(|&(from, _)| from).reduce(f32::min) { fits.push((start, from)); }
    }
    let earliest = fits.iter().map(|&(_, from)| from).reduce(f32::min)?;
    let threshold = earliest + tolerance.unwrap_or(f32::INFINITY) + 0.01;
    fits.into_iter().find(|&(_, from)| from <= threshold)
}

/// The physical stacking axis: whether it is x, and whether it runs toward
/// smaller coordinates.
fn stacking_axis(style: &ComputedStyle, columns: bool) -> (bool, bool) {
    let horizontal = style.text.writing_mode == WritingMode::HorizontalTB;
    if columns {
        // The block axis.
        match style.text.writing_mode {
            WritingMode::HorizontalTB => (false, false),
            WritingMode::VerticalRL | WritingMode::SidewaysRL => (true, true),
            WritingMode::VerticalLR | WritingMode::SidewaysLR => (true, false),
        }
    } else if horizontal {
        (true, style.text.direction == Direction::RTL)
    } else {
        (false, inline_axis_runs_upward(style))
    }
}

fn margin_extent(rect: &Rect, x: bool) -> (f32, f32) {
    if x { (rect.x, rect.x + rect.w) } else { (rect.y, rect.y + rect.h) }
}

/// Set an item's grid lines (0-based track ranges).
fn set_lines(style: &mut ComputedStyle, columns: (usize, usize), rows: (usize, usize)) {
    if style.rare().grid_placement.is_some() { style.rare_mut().grid_placement = None; }
    let layout = &mut style.layout;
    layout.grid_column_start = columns.0 as i32 + 1;
    layout.grid_column_end = columns.1 as i32 + 1;
    layout.grid_row_start = rows.0 as i32 + 1;
    layout.grid_row_end = rows.1 as i32 + 1;
    layout.grid_column_start_name.clear();
    layout.grid_column_end_name.clear();
    layout.grid_row_start_name.clear();
    layout.grid_row_end_name.clear();
    layout.grid_area.clear();
}

fn px_track(size: f32) -> GridTrackSize { grid_track_component(GridTrackKind::Fixed, size.max(0.0), None) }

/// The track every item gets in the stacking axis of a pass.
fn stacking_track(columns: bool) -> GridTrackSize {
    if columns { grid_track_component(GridTrackKind::MaxContent, 0.0, None) } else {
        GridTrackSize { kind: GridTrackKind::FitContent, value: 100.0, max_kind: GridTrackKind::Percent,
            max_value: 100.0, ..Default::default() }
    }
}

/// The container style of a pass: fixed lanes (or `lane_tracks` as given)
/// and one stacking track per entry of `stack`, with no stacking gap or
/// stacking content alignment.
fn pass_style(base: &ComputedStyle, columns: bool, lane_tracks: Vec<GridTrackSize>, stacking: Vec<GridTrackSize>,
    lane_names: Option<&std::collections::HashMap<String, Vec<usize>>>) -> ComputedStyle {
    // With no in-flow items there is no stacking track, and a grid without
    // tracks in an axis places abspos items in neither: one empty track
    // keeps their lane-axis lines (WPT `alignment/column-grid-lanes-
    // alignment-positioned-items-001`).
    let stacking = if stacking.is_empty() { vec![px_track(0.0)] } else { stacking };
    let mut style = base.clone();
    style.box_.grid_lanes = false;
    let rare = style.rare_mut();
    rare.grid_template_areas.clear();
    rare.auto_repeat_columns.clear();
    rare.auto_repeat_rows.clear();
    rare.auto_fit_columns = false;
    rare.auto_fit_rows = false;
    rare.auto_fit_ranges = [None; 2];
    rare.auto_repeat_line_names = None;
    rare.grid_auto_columns_tail.clear();
    rare.grid_auto_rows_tail.clear();
    if columns {
        rare.grid_template_columns = lane_tracks;
        rare.grid_template_rows = stacking;
    } else {
        rare.grid_template_rows = lane_tracks;
        rare.grid_template_columns = stacking;
    }
    style.layout.grid_col_line_names.clear();
    style.layout.grid_row_line_names.clear();
    if let Some(names) = lane_names {
        if columns { style.layout.grid_col_line_names = names.clone() } else { style.layout.grid_row_line_names = names.clone() }
    }
    style.layout.subgrid_columns = false;
    style.layout.subgrid_rows = false;
    style.layout.grid_auto_flow = GridAutoFlow::Row;
    if columns {
        style.layout.row_gap = CssLength::Px(0.0);
        style.layout.align_content = AlignContent::FlexStart;
    } else {
        style.layout.column_gap = CssLength::Px(0.0);
        style.layout.justify_content = JustifyContent::FlexStart;
    }
    style
}

/// Lay `node` out as a grid with `style` and the items at `placements`
/// (grid-axis range, stacking range), restoring every style afterwards.
/// `stack_basis` is the container's definite stacking-axis content size
/// (physical x?, size): items resolve stacking-axis percentage sizes against
/// it (css-grid-3 §6.1, Chrome 155), not against their own stacking track.
#[allow(clippy::too_many_arguments)]
fn run_pass(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    style: ComputedStyle, items: &[LaneItem], columns: bool, placements: &[((usize, usize), (usize, usize))],
    stack_basis: Option<(bool, f32)>) -> f32 {
    let container_inline_x = inline_axis_is_horizontal(style.text.writing_mode);
    let saved_node = std::mem::replace(&mut node.style, std::sync::Arc::new(style));
    let mut saved = Vec::with_capacity(items.len());
    for (item, &(lane, stack)) in items.iter().zip(placements) {
        let child = grid_child_mut(node, &item.path);
        saved.push(child.style.clone());
        let child_font = child.style.font_size_px(c.parent_font_px, c.root_font_px);
        let style = std::sync::Arc::make_mut(&mut child.style);
        if columns { set_lines(style, lane, stack) } else { set_lines(style, stack, lane) }
        // css-grid-3 §3.4.1: a subgrid shares only the grid axis; in the
        // stacking axis, where the passes give each item its own track, it
        // has its own `none` template (WPT `subgrid/grid-subgridded-to-grid-
        // lanes/column/grid-lanes-subgrid-001a`: `grid: subgrid / subgrid`
        // stacks its items in implicit rows).
        // An orthogonal subgrid's own axes are the other way round.
        let own_rows = columns == (inline_axis_is_horizontal(style.text.writing_mode) == container_inline_x);
        let layout = &mut style.layout;
        if own_rows && layout.subgrid_rows {
            layout.subgrid_rows = false;
            layout.grid_row_line_names.clear();
        } else if !own_rows && layout.subgrid_columns {
            layout.subgrid_columns = false;
            layout.grid_col_line_names.clear();
        }
        let percentage = |length: &CssLength| !length.is_auto() && length.has_percentage();
        let stack_basis = stack_basis.filter(|&(x, _)| {
            let group = &style.box_;
            if x { [&group.width, &group.min_width, &group.max_width].into_iter().any(percentage) }
            else { [&group.height, &group.min_height, &group.max_height].into_iter().any(percentage) }
        });
        if let Some((x, basis)) = stack_basis {
            // One `DerefMut` of the group, so the fields borrow disjointly.
            let group: &mut BoxGroup = &mut style.box_;
            let lengths = if x { [&mut group.width, &mut group.min_width, &mut group.max_width] }
                else { [&mut group.height, &mut group.min_height, &mut group.max_height] };
            for length in lengths {
                if percentage(&*length) {
                    *length = CssLength::Px(engine.res_len(length, child_font, basis, c.root_font_px));
                }
            }
        }
    }
    let height = layout_grid(engine, node, rbox, c);
    for (item, style) in items.iter().zip(saved) { grid_child_mut(node, &item.path).style = style; }
    node.style = saved_node;
    height
}

/// Outer stacking-axis size of each item after a pass.
/// Negative margins count (css-grid-3 §4.4 floors the outer size at 0
/// later): the margin box never ends before the border box, so the outer
/// size comes from the border box and the used margins.
fn stacking_sizes(node: &WebCore, items: &[LaneItem], x: bool) -> Vec<f32> {
    items.iter().map(|item| {
        let layout = &grid_child_ref(node, &item.path).layout;
        if x { layout.border_rect.w + layout.resolved_margin_left + layout.resolved_margin_right }
        else { layout.border_rect.h + layout.resolved_margin_top + layout.resolved_margin_bottom }
    }).collect()
}

/// css-align-3 alignment, as a share of the free space measured in the
/// placement direction (0 flow-start, 1 flow-end). `reverse`: `fill-reverse`.
fn content_share(value: StackAlign, reverse: bool) -> f32 {
    match value {
        StackAlign::FlowStart | StackAlign::Stretch => 0.0,
        StackAlign::Start => if reverse { 1.0 } else { 0.0 },
        StackAlign::End => if reverse { 0.0 } else { 1.0 },
        StackAlign::Center => 0.5,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum StackAlign { FlowStart, Start, End, Center, Stretch }

fn content_alignment(style: &ComputedStyle, columns: bool) -> (StackAlign, bool) {
    use crate::css::property_defs::{SAFETY_ALIGN_CONTENT, SAFETY_JUSTIFY_CONTENT};
    if columns {
        let safe = style.layout.align_safety & SAFETY_ALIGN_CONTENT != 0;
        (match style.layout.align_content {
            AlignContent::Stretch => StackAlign::FlowStart,
            AlignContent::FlexStart | AlignContent::SpaceBetween => StackAlign::Start,
            AlignContent::FlexEnd => StackAlign::End,
            AlignContent::Center | AlignContent::SpaceAround | AlignContent::SpaceEvenly => StackAlign::Center,
        }, safe || matches!(style.layout.align_content, AlignContent::SpaceBetween | AlignContent::SpaceAround
            | AlignContent::SpaceEvenly))
    } else {
        let safe = style.layout.align_safety & SAFETY_JUSTIFY_CONTENT != 0;
        let rtl = style.text.direction == Direction::RTL;
        (match style.layout.justify_content {
            JustifyContent::Normal => StackAlign::FlowStart,
            JustifyContent::FlexStart | JustifyContent::SpaceBetween => StackAlign::Start,
            JustifyContent::FlexEnd => StackAlign::End,
            JustifyContent::Left => if rtl { StackAlign::End } else { StackAlign::Start },
            JustifyContent::Right => if rtl { StackAlign::Start } else { StackAlign::End },
            JustifyContent::Center | JustifyContent::SpaceAround | JustifyContent::SpaceEvenly => StackAlign::Center,
        }, safe || matches!(style.layout.justify_content, JustifyContent::SpaceBetween | JustifyContent::SpaceAround
            | JustifyContent::SpaceEvenly))
    }
}

/// The stacking-axis self-alignment of `child`. `normal` does not stretch
/// (Chrome 155: an auto-height item before a taller neighbour's spanner keeps
/// its height; `align-items: stretch` grows it). `vertical_size`: the
/// stacking size is the item's height.
fn self_alignment(node: &WebCore, child: &WebCore, columns: bool, vertical_size: bool) -> StackAlign {
    use crate::css::box_alignment::{AlignmentProperty, is_normal};
    let (value, normal) = if columns {
        (effective_align_self_grid(child, node.style.layout.align_items),
            if child.style.layout.align_self == AlignSelf::Auto { is_normal(&node.style, AlignmentProperty::AlignItems) }
            else { is_normal(&child.style, AlignmentProperty::AlignSelf) })
    } else {
        (effective_justify_self(child, node.style.layout.justify_items),
            if child.style.layout.justify_self == AlignSelf::Auto { is_normal(&node.style, AlignmentProperty::JustifyItems) }
            else { is_normal(&child.style, AlignmentProperty::JustifySelf) })
    };
    let (size, margins) = if vertical_size {
        (&child.style.box_.height, child.style.spacing.margin_top.is_auto() || child.style.spacing.margin_bottom.is_auto())
    } else {
        (&child.style.box_.width, child.style.spacing.margin_left.is_auto() || child.style.spacing.margin_right.is_auto())
    };
    match value {
        AlignItems::Stretch if !normal && size.is_auto() && !margins => StackAlign::Stretch,
        AlignItems::Stretch => StackAlign::FlowStart,
        AlignItems::FlexStart | AlignItems::Baseline => StackAlign::Start,
        AlignItems::FlexEnd | AlignItems::LastBaseline => StackAlign::End,
        AlignItems::Center => StackAlign::Center,
    }
}

/// The row-lanes measuring pass: every item in its own lane-axis tracks
/// (`max-content`) and its own stacking track.
fn measuring_pass(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    style: &ComputedStyle, items: &[LaneItem], columns: bool, stack_basis: Option<(bool, f32)>,
    stacking: Option<Vec<GridTrackSize>>) -> Vec<usize> {
    let mut placements = Vec::with_capacity(items.len());
    let mut next = 0usize;
    for (index, item) in items.iter().enumerate() {
        let span = item.explicit.map_or(item.span, |(start, end)| end - start).max(1);
        placements.push(((next, next + span), (index, index + 1)));
        next += span;
    }
    let stacking = stacking.unwrap_or_else(|| vec![stacking_track(columns); items.len()]);
    let pass = pass_style(style, columns, vec![stacking_track(true); next], stacking, None);
    run_pass(engine, node, rbox, c, pass, items, columns, &placements, stack_basis);
    placements.iter().map(|((start, _), _)| *start).collect()
}

/// css-grid-3 §3.4.1 for row lanes: a row subgrid contributes through its
/// items. Its measuring-pass rows (`starts`: its first one) were sized by
/// grid from its items, with the extra margins of its edges and gutters
/// (css-grid-2 §9), so each of its lanes takes its own row's size instead
/// of a share of the subgrid's whole outer size.
fn subgrid_row_contributions(node: &WebCore, lanes: &Lanes, starts: &[usize],
    spans: Vec<(usize, usize, f32, f32, f32)>) -> Vec<(usize, usize, f32, f32, f32)> {
    let Some(rows) = node.layout.rare_geometry.as_ref().and_then(|rare| rare.grid_tracks.as_ref())
        .map(|axes| axes[1].sizes.clone()) else { return spans };
    let mut out = Vec::with_capacity(spans.len());
    let mut at = 0;
    for (index, item) in lanes.items.iter().enumerate() {
        let candidates = lanes.candidates(item);
        let child = grid_child_ref(node, &item.path);
        let subgrid = subgrids_physical_rows(node, child);
        for (start, end) in candidates {
            if subgrid && end - start > 1 && starts[index] + (end - start) <= rows.len() {
                if item.explicit.is_none() {
                    // csswg-drafts#10926 (as for column subgrids): an
                    // auto-placed subgrid's rows count in every lane they
                    // could land in (WPT `track-sizing/row-subgrid-extra-
                    // margin-002`). Every start is a candidate, so its
                    // largest row reaches every lane.
                    let size = rows[starts[index]..starts[index] + (end - start)].iter().copied().fold(0.0, f32::max);
                    for track in 0..end - start {
                        out.push((start + track, start + track + 1, size, size, size));
                    }
                } else {
                    for track in 0..end - start {
                        let size = rows[starts[index] + track];
                        out.push((start + track, start + track + 1, size, size, size));
                    }
                }
            } else {
                out.push(spans[at]);
            }
            at += 1;
        }
    }
    out
}

/// Whether `child` subgrids `node`'s physical rows: its own rows, or its
/// columns when it is orthogonal (css-grid-2 §9: a subgrid's axes match its
/// parent's physically; WPT `subgrid/grid-subgridded-to-grid-lanes/gap/
/// row-subgrid-grid-gap-007`: a `vertical-rl` column subgrid of row lanes).
fn subgrids_physical_rows(node: &WebCore, child: &WebCore) -> bool {
    let orthogonal = inline_axis_is_horizontal(child.style.text.writing_mode)
        != inline_axis_is_horizontal(node.style.text.writing_mode);
    child.used_display() == Display::Grid
        && if orthogonal { child.style.layout.subgrid_columns } else { child.style.layout.subgrid_rows }
}

/// Lane-axis contributions from measured outer sizes: each item at every
/// start it may take.
fn row_contributions(engine: &LayoutEngine, node: &WebCore, lanes: &Lanes, sizes: &[f32], gap: f32, font_px: f32,
    root_font_px: f32) -> Vec<(usize, usize, f32, f32, f32)> {
    // css-grid-2 §6.6: an item spanning several tracks, one of them
    // flexible, has no automatic minimum, so its minimum contribution is
    // not its content (WPT `items/row-flex-and-intrinsic-sizes`: a 500px
    // item over eight of twelve `1fr` lanes of a 100px box leaves them
    // 100/12px tall).
    let flexible = |track: &GridTrackSize| track.kind == GridTrackKind::Fractional
        || track.kind == GridTrackKind::MinMax && track.max_kind == GridTrackKind::Fractional;
    // css-align-3 §9.3 (as for grid rows): baseline-aligned items share a
    // group per lane they may start in (first baseline) or end in (last
    // baseline), and each contributes its size plus its shim to that lane:
    // an auto-placed item joins the group of every lane it could land in
    // (WPT `intrinsic-sizing/grid-lanes-baseline-alignment-affects-
    // intrinsic-size-006`: a 40px shim makes a 20px item need 60px; `-009`:
    // auto-placed items shimmed by a two-lane item's 57px baseline).
    let horizontal = node.style.text.writing_mode == WritingMode::HorizontalTB;
    let baselines: Vec<Option<GridBaseline>> = lanes.items.iter().map(|item| {
        if !horizontal { return None; }
        let child = grid_child_ref(node, &item.path);
        let align = effective_align_self_grid(child, node.style.layout.align_items);
        if !matches!(align, AlignItems::Baseline | AlignItems::LastBaseline) || grid_has_auto_block_margin(child)
            || child.style.box_.height.has_percentage() || subgrids_physical_rows(node, child)
            || child.layout.border_rect.h <= 0.0 && child.layout.line_cache.is_empty()
        {
            return None;
        }
        let layout = &child.layout;
        Some(grid_item_y_baseline(child, layout.resolved_margin_top, layout.resolved_margin_bottom,
            align == AlignItems::LastBaseline))
    }).collect();
    let n = lanes.n();
    let group_lane = |b: &GridBaseline, start: usize, end: usize|
        if b.end { end.min(n).saturating_sub(1).max(start) } else { start };
    let mut groups: Vec<[Option<(f32, f32)>; 2]> = vec![[None; 2]; n];
    for (item, b) in lanes.items.iter().zip(&baselines) {
        let Some(b) = b else { continue };
        for (start, end) in lanes.candidates(item) {
            let Some(slot) = groups.get_mut(group_lane(b, start, end)) else { continue };
            let slot = &mut slot[b.end as usize];
            *slot = Some(slot.map_or((b.before, b.after), |(before, after): (f32, f32)|
                (before.max(b.before), after.max(b.after))));
        }
    }
    lanes.items.iter().zip(sizes).enumerate().flat_map(|(index, (item, &size))| {
        let size = size.max(0.0);
        let baseline = baselines[index].as_ref();
        let groups = &groups;
        let shim = move |start: usize, end: usize| baseline.and_then(|b| {
            let (before, after) = groups.get(group_lane(b, start, end))?[b.end as usize]?;
            Some(if b.end { after - b.after } else { before - b.before })
        }).unwrap_or(0.0).max(0.0);
        // css-grid-2 §6.6: an `auto` block size's content-based minimum is
        // clamped to lanes whose maximums are all fixed, keeping its edges
        // (WPT `items/row-minimum-size-grid-items-002`: 100px of vertical
        // text needs none of a `minmax(auto, 0px)` lane, 5px margins 10px).
        let child = grid_child_ref(node, &item.path);
        let auto_minimum = child.style.box_.height.is_auto() && child.style.box_.min_height.is_auto()
            && matches!(child.style.box_.overflow_y, Overflow::Visible | Overflow::Clip);
        let layout = &child.layout;
        let edges = layout.resolved_margin_top + layout.resolved_margin_bottom + layout.resolved_pad_top
            + layout.resolved_pad_bottom + layout.resolved_border_top + layout.resolved_border_bottom;
        // css-grid-1 §12.5: an orthogonal item's minimum contribution is its
        // min-content inline size; its measured height (max-content) is
        // only the growth limit, so a definite lanes height wraps it (WPT
        // `grid-placement/row-explicit-placement-006`: vertical text in
        // auto lanes of a 200px box wraps as in a plain grid; Chrome 154).
        let orthogonal_minimum = (horizontal && !inline_axis_is_horizontal(child.style.text.writing_mode)
            && auto_minimum)
            .then(|| crate::layout::inline_layout::vertical_intrinsic_inline_sizes(engine, child, font_px, root_font_px))
            .flatten().map(|(min, _)| min + edges);
        lanes.candidates(item).into_iter().map(move |(start, end)| {
            let tracks = &lanes.tracks[start..end.min(lanes.n())];
            let shim = shim(start, end);
            let size = size + shim;
            // The edges and the baseline shim stay outside the clamp (WPT
            // `items/row-minimum-contribution-baseline-shim`: a 25px-padded
            // item shimmed by 50px needs 75px of a `minmax(auto, 0px)` lane).
            let minimum = if end - start > 1 && tracks.iter().any(flexible) { 0.0 }
                else if auto_minimum && let Some(limit) = fixed_span_maximum(tracks, tracks.len(), gap) {
                    size.min(limit.max(edges + shim))
                } else { size };
            let minimum = orthogonal_minimum.map_or(minimum, |content| minimum.min(content + shim));
            (start, end, minimum, size, size)
        })
    }).collect()
}

/// The items' lane-axis outer sizes from a measuring pass, for counting
/// intrinsic repetitions of row lanes.
fn measured_lane_sizes(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    style: &ComputedStyle, columns: bool) -> Vec<f32> {
    let mut once = style.clone();
    expand_lane_repeat(&mut once, columns, 1);
    once.rare_mut().auto_fit_ranges = [None; 2];
    let lanes = resolve_lanes(node, &once);
    let (stack_x, _) = stacking_axis(&once, columns);
    let starts = measuring_pass(engine, node, rbox, c, &once, &lanes.items, columns, None, None);
    let measured = stacking_sizes(node, &lanes.items, !stack_x);
    if columns || once.text.writing_mode != WritingMode::HorizontalTB { return measured; }
    let gap = if once.layout.row_gap.is_auto() { 0.0 }
        else { engine.res_len(&once.layout.row_gap, c.parent_font_px, 0.0, c.root_font_px).max(0.0) };
    pass_row_sizes(node, &lanes.items, &starts, gap).unwrap_or(measured)
}

/// Each item's lane-axis contribution from a row-lanes measuring pass: the
/// `max-content` rows grid sized for it (from `starts`, over its span, with
/// the gaps between). Unlike its laid-out height, this is the contribution
/// before a percentage height resolves against those rows (WPT
/// `intrinsic-auto-repeat/row-auto-repeat-auto-002`: a `height: 25%` item
/// of 30px content makes 30px lanes, not 7.5px ones).
fn pass_row_sizes(node: &WebCore, items: &[LaneItem], starts: &[usize], gap: f32) -> Option<Vec<f32>> {
    let rows = &node.layout.rare_geometry.as_ref()?.grid_tracks.as_ref()?[1].sizes;
    items.iter().zip(starts).map(|(item, &start)| {
        let span = item.explicit.map_or(item.span, |(from, to)| to - from).max(1);
        let tracks = rows.get(start..start + span)?;
        Some(tracks.iter().sum::<f32>() + gap * (span - 1) as f32)
    }).collect()
}

/// Every item has a known lane before sizing, so the first regular-grid
/// pass sees the same column baseline groups as the actual lanes. A lane
/// that auto-placement can choose later needs contributions from every
/// possible start and stays on the ordinary lane sizing path.
fn known_column_baseline_groups(node: &WebCore, lanes: &Lanes, justify_items: AlignItems) -> bool {
    let single_lane = lanes.n() == 1;
    if lanes.items.len() < 2 || lanes.items.iter().any(|item| {
        item.span != 1 || !single_lane && item.explicit.is_none()
            || is_subgrid_container(grid_child_ref(node, &item.path))
    }) {
        return false;
    }
    let mut members = std::collections::HashSet::new();
    lanes.items.iter().any(|item| {
        let child = grid_child_ref(node, &item.path);
        let mode = child.style.text.writing_mode;
        let justify = effective_justify_self(child, justify_items);
        if inline_axis_is_horizontal(mode) || child.style.box_.width.has_percentage()
            || child.style.spacing.margin_left.is_auto() || child.style.spacing.margin_right.is_auto()
            || !matches!(justify, AlignItems::Baseline | AlignItems::LastBaseline)
        {
            return false;
        }
        let lane = item.explicit.map_or(0, |(start, _)| start);
        if !lanes.tracks.get(lane).is_some_and(|track| track.kind != GridTrackKind::Fixed) {
            return false;
        }
        // Use the same first/last preference as `grid_item_x_baseline`.
        let end = (block_start_side(mode) == PhysicalSide::Right) != (justify == AlignItems::LastBaseline);
        !members.insert((lane, end))
    })
}

/// Lay out a grid lanes container (`layout_grid` for `BoxGroup::grid_lanes`).
pub(super) fn layout(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints) -> f32 {
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let lengths = GridTrackLengthContext::from_engine(engine);
    unwrap_anonymous_children(node);
    refine_metric_placements(engine, node);
    for path in collect_ordered_grid_items(node) {
        let child = grid_child_mut(node, &path);
        blockify_grid_item(child);
        if is_column_subgrid(child) || child.style.layout.subgrid_rows && child.used_display() == Display::Grid {
            blockify_subgrid_items(child);
        }
    }
    let base = node.style.clone();
    let (content_box, height_limits) = grid_content_box(engine, node, rbox, c);
    let mut expanded = (*base).clone();
    let spaces = layout_repeat_spaces(&expanded, &content_box, height_limits);
    let lane_columns_axis = lane_columns(&expanded);
    if let Some(pattern) = intrinsic_lane_pattern(&expanded, lane_columns_axis) {
        let space = spaces[if lane_columns_axis { 0 } else { 1 }];
        let horizontal = expanded.text.writing_mode == WritingMode::HorizontalTB;
        let count = if lane_columns_axis == horizontal {
            let grid_space = if horizontal { content_box.content_width } else { content_box.content_height };
            let node: &WebCore = node;
            intrinsic_repeat_count(engine, node, &expanded, lane_columns_axis, &pattern, space, font_px, root_font_px,
                &|lanes, gap| column_contributions(engine, node, lanes, grid_space, gap, font_px, root_font_px, lengths))
        } else {
            let heights = measured_lane_sizes(engine, node, rbox, c, &expanded, lane_columns_axis);
            let node: &WebCore = node;
            intrinsic_repeat_count(engine, node, &expanded, lane_columns_axis, &pattern, space, font_px, root_font_px,
                &|lanes, gap| row_contributions(engine, node, lanes, &heights, gap, font_px, root_font_px))
        };
        expand_lane_repeat(&mut expanded, lane_columns_axis, count);
    }
    if !expanded.rare().auto_repeat_columns.is_empty() || !expanded.rare().auto_repeat_rows.is_empty() {
        expand_auto_repeats(engine, &mut expanded, spaces, font_px, root_font_px);
    }
    let mut lanes = resolve_lanes(node, &expanded);
    let columns = lanes.columns;
    let content_w = content_box.content_width.unwrap_or(0.0);
    let content_h = content_box.content_height;
    // The passes are regular grids: an intrinsic `width` keyword would size
    // them from their own px tracks (every item's stacking track, for row
    // lanes), so they take the lanes container's resolved width (WPT
    // `intrinsic-sizing/row-intrinsic-inline-container-size`).
    let fixed_rbox;
    let rbox = if base.box_.width.intrinsic().is_some() && rbox.content_width.is_none() {
        fixed_rbox = ResolvedBox { content_width: content_box.content_width, ..*rbox };
        &fixed_rbox
    } else { rbox };
    let horizontal = expanded.text.writing_mode == WritingMode::HorizontalTB;
    let (stack_x, stack_reversed) = stacking_axis(&expanded, columns);
    let lane_gap_len = if columns { &expanded.layout.column_gap } else { &expanded.layout.row_gap };
    let stack_gap_len = if columns { &expanded.layout.row_gap } else { &expanded.layout.column_gap };
    // The grid axis is inline for column lanes (unless the box is vertical).
    let grid_space = if columns == horizontal { Some(content_w) } else { content_h };
    let stack_space = if columns == horizontal { content_h } else { Some(content_w) };
    let lane_gap = if lane_gap_len.is_auto() { 0.0 }
        else { engine.res_len(lane_gap_len, font_px, grid_space.unwrap_or(0.0), root_font_px).max(0.0) };
    let stack_gap = if stack_gap_len.is_auto() { 0.0 }
        else { engine.res_len(stack_gap_len, font_px, stack_space.unwrap_or(0.0), root_font_px).max(0.0) };
    let tolerance = tolerance(engine, &expanded, grid_space.unwrap_or(0.0), font_px, root_font_px);
    let dense = dense(&expanded);
    let direction = expanded.rare().grid_lanes_direction;
    let n_items = lanes.items.len();
    let stack_rows: Vec<(usize, usize)> = (0..n_items).map(|k| (k, k + 1)).collect();

    // Lane sizes, and the outer stacking sizes the placement uses.
    let (mut sizes, mut outer, mut placements): (Vec<f32>, Vec<f32>, Vec<LanePlacement>);
    // The last pass's item placements and box, for a stretching rerun.
    let last: (Vec<((usize, usize), (usize, usize))>, ResolvedBox);
    // Row lanes in a horizontal box: each item's stacking (inline) size is
    // its own fit-content size against the container's width (css-grid-3
    // §6.1; WPT `grid-placement/row-explicit-placement-005`: two 200px
    // items share a lane of a 200px wide container), not a share of one
    // grid row of `fit-content(100%)` columns.
    let item_tracks: Vec<GridTrackSize> = if !columns && horizontal {
        lanes.items.iter().map(|item| {
            let child = grid_child_ref(node, &item.path);
            // An orthogonal item's width follows its lane's height, which
            // the pass grid resolves (WPT `grid-placement/row-explicit-
            // placement-008`: vertical text wraps in a 90px lane).
            if child.style.text.writing_mode != expanded.text.writing_mode { return stacking_track(columns); }
            let (sizes, _) = measure_grid_item_column_contribution(engine, child, font_px, root_font_px, content_w,
                Some(content_w), None, ColumnContentDemand::Both);
            px_track(sizes.max_content.min(content_w).max(sizes.min_content))
        }).collect()
    } else { vec![stacking_track(columns); n_items] };
    let stacking_tracks = || item_tracks.clone();
    let lane_tracks = |sizes: &[f32]| sizes.iter().copied().map(px_track).collect::<Vec<_>>();
    let inputs = |lanes: &Lanes, outer: &[f32]| lanes.items.iter().zip(outer)
        .map(|(item, &outer)| PlacementInput { explicit: item.explicit, span: item.span, outer }).collect::<Vec<_>>();
    let stretch = if columns == horizontal { expanded.layout.justify_content == JustifyContent::Normal }
        else { expanded.layout.align_content == AlignContent::Stretch };
    let stack_definite = stack_space.is_some();
    let stack_basis = stack_space.map(|size| (stack_x, size));
    // A size-contained block axis sizes as if empty (css-contain-2 §3.2):
    // the stacking range does not become the block size.
    let block_contained = if horizontal { node.has_height_containment() } else { node.has_width_containment() };
    // The stacking axis is physical: y for a horizontal box's column lanes
    // and a vertical box's row lanes (WPT `baseline/row-grid-lanes-item-
    // baseline-005`: a vertical-rl box of two 60px row lanes is as tall as
    // its longest lane, not as the pass grid's seven stacking rows).
    let block_override = |rbox: &ResolvedBox, size: Option<f32>| {
        let mut rbox = *rbox;
        if let Some(size) = size.filter(|_| !stack_definite && !block_contained) {
            if stack_x { rbox.content_width = Some(size) } else { rbox.content_height = Some(size) }
        }
        rbox
    };
    // Percentage lanes against an indefinite size: `auto` while sizing,
    // kept to resolve against the resulting size of row lanes.
    let has_percentage = |track: &GridTrackSize| track.kind == GridTrackKind::Percent
        || track.min_kind == GridTrackKind::Percent || track.max_kind == GridTrackKind::Percent
        || [&track.calc_length, &track.min_calc_length, &track.max_calc_length].into_iter()
            .any(|calc| calc.as_ref().is_some_and(CssLength::has_percentage));
    let percentage_lanes = (grid_space.is_none() && lanes.tracks.iter().any(has_percentage))
        .then(|| lanes.tracks.clone());
    if grid_space.is_none() { percentages_as_auto(&mut lanes.tracks); }
    // The passes place in-flow items by number (`set_lines`), so they need
    // the lane names only for explicitly placed subgrids and abspos items.
    // An auto-placed subgrid inherits no line names (css-grid-3 §3.2; WPT
    // `subgrid/grid-subgridded-to-grid-lanes/line-names/column-line-names-
    // 016`), which it would from the passes' explicit lanes.
    let names_needed = lanes.items.iter().any(|item| item.explicit.is_some()
            && is_subgrid_container(grid_child_ref(node, &item.path)))
        || !collect_grid_children_matching(node, |child|
            matches!(child.style.box_.position, Position::Absolute | Position::Fixed)).is_empty();
    let pass_names = if names_needed { lanes.pass_names() } else { Default::default() };
    let abspos_styles = remap_abspos_lines(node, &lanes);
    if columns == horizontal {
        // Column lanes (in a horizontal box): sized from intrinsic widths,
        // then measured block sizes in the final passes.
        let size_lanes = |node: &WebCore| {
            let spans = column_contributions(engine, node, &lanes, grid_space, lane_gap, font_px, root_font_px, lengths);
            let spanning = spans.clone();
            let (mins, maxes) = grow_lane_tracks(&lanes.tracks, &lanes.auto_track(), spans, grid_space.unwrap_or(0.0),
                lane_gap, font_px, root_font_px, lengths);
            used_lane_sizes(&lanes, &mins, &maxes, grid_space, lane_gap, font_px, root_font_px, lengths, stretch,
                &spanning)
        };
        let mut size_in_first_pass = horizontal && known_column_baseline_groups(node, &lanes, expanded.layout.justify_items);
        sizes = if size_in_first_pass { Vec::new() } else { size_lanes(node) };
        let mut current: Vec<(usize, usize)> = lanes.items.iter()
            .map(|item| item.explicit.unwrap_or((0, item.span.min(lanes.n())))).collect();
        let mut extent: Option<f32> = None;
        let mut pass = 0;
        loop {
            let pass_placements: Vec<_> = current.iter().copied().zip(stack_rows.iter().copied()).collect();
            // Keep the authored tracks for the existing first pass so the
            // ordinary grid sizing includes the baseline shims in its widths.
            let tracks = if size_in_first_pass { lanes.tracks.clone() } else { lane_tracks(&sizes) };
            let style = pass_style(&expanded, columns, tracks, stacking_tracks(), Some(&pass_names));
            let pass_box = block_override(rbox, extent);
            run_pass(engine, node, &pass_box, c, style, &lanes.items, columns, &pass_placements, stack_basis);
            if size_in_first_pass {
                size_in_first_pass = false;
                if let Some(columns) = node.layout.rare_geometry.as_ref().and_then(|rare| rare.grid_tracks.as_ref())
                    .map(|tracks| &tracks[0].sizes).filter(|sizes| sizes.len() == lanes.n())
                {
                    sizes = columns.clone();
                } else {
                    sizes = size_lanes(node);
                    continue;
                }
            }
            outer = stacking_sizes(node, &lanes.items, stack_x);
            placements = place_items(&inputs(&lanes, &outer), lanes.n(), stack_gap, tolerance, dense,
                direction.track_reverse, Some(&sizes));
            let next: Vec<(usize, usize)> = placements.iter().map(|p| (p.start, p.end)).collect();
            let range = stacking_range(&placements, &outer);
            // css-sizing-4 §5.1: an auto block size follows `aspect-ratio`,
            // floored by the content.
            let natural = if horizontal { range.max(ratio_content_height(&expanded, &content_box, content_w).unwrap_or(0.0)) }
                else { range };
            let new_extent = (!stack_definite).then(|| natural.clamp(height_limits.0, height_limits.1.max(height_limits.0)));
            pass += 1;
            let settled = next == current && extent.zip(new_extent).is_none_or(|(a, b)| (a - b).abs() < 0.01)
                && (extent.is_some() || stack_definite);
            if settled || pass >= MAX_PASSES + 1 {
                last = (pass_placements, pass_box);
                break;
            }
            current = next;
            extent = new_extent;
        }
    } else {
        // Row lanes (in a horizontal box): one measuring pass with every item
        // in its own rows and column gives the stacking sizes and the lane
        // contributions; the lanes are then sized and the items placed.
        let starts = measuring_pass(engine, node, rbox, c, &expanded, &lanes.items, columns, stack_basis,
            Some(stacking_tracks()));
        outer = stacking_sizes(node, &lanes.items, stack_x);
        let mut lane_outer: Vec<f32> = stacking_sizes(node, &lanes.items, !stack_x);
        if horizontal && let Some(sizes) = pass_row_sizes(node, &lanes.items, &starts, lane_gap) { lane_outer = sizes; }
        let mut spans = row_contributions(engine, node, &lanes, &lane_outer, lane_gap, font_px, root_font_px);
        if horizontal { spans = subgrid_row_contributions(node, &lanes, &starts, spans); }
        let spanning = spans.clone();
        let (mins, maxes) = grow_lane_tracks(&lanes.tracks, &lanes.auto_track(), spans, grid_space.unwrap_or(0.0),
            lane_gap, font_px, root_font_px, lengths);
        let mut used = used_lane_sizes(&lanes, &mins, &maxes, grid_space, lane_gap, font_px, root_font_px, lengths,
            stretch, &spanning);
        // css-grid-1 §7.2.1 (as for grid rows): the auto height sized with
        // percentages as `auto` is kept, and the percentages then resolve
        // against it (WPT `track-sizing/grid-lanes-percentage-rows-
        // indefinite-height-001`: a `60%` lane of a 25px tall container is
        // 15px).
        let mut kept_height = None;
        // css-grid-2 §12.7.1 and §12.8: lanes sized against an indefinite
        // height that fall short of a definite `min-height` are sized again
        // against that minimum, which the auto lanes stretch into (WPT
        // `track-sizing/auto-repeat/intrinsic-auto-repeat/row-auto-repeat-
        // auto-009`: four `auto` lanes of a `min-height: 200px` box holding
        // one 50px item are 37.5px, 37.5px, 37.5px and 87.5px).
        if horizontal && grid_space.is_none() && !block_contained && stretch && percentage_lanes.is_none()
            && height_limits.0 > 0.0
        {
            let total = used.iter().sum::<f32>() + lane_gap * used.len().saturating_sub(1) as f32;
            if total + 0.01 < height_limits.0 {
                used = used_lane_sizes(&lanes, &mins, &maxes, Some(height_limits.0), lane_gap, font_px, root_font_px,
                    lengths, stretch, &spanning);
                kept_height = Some(height_limits.0);
            }
        }
        if horizontal && let Some(original) = &percentage_lanes {
            let total = (used.iter().sum::<f32>() + lane_gap * used.len().saturating_sub(1) as f32)
                .clamp(height_limits.0, height_limits.1.max(height_limits.0));
            lanes.tracks = original.clone();
            let spans = subgrid_row_contributions(node, &lanes, &starts, row_contributions(engine, node, &lanes, &lane_outer, lane_gap, font_px, root_font_px));
            let (mins, maxes) = grow_lane_tracks(&lanes.tracks, &lanes.auto_track(), spans, total, lane_gap, font_px,
                root_font_px, lengths);
            used = used_lane_sizes(&lanes, &mins, &maxes, Some(total), lane_gap, font_px, root_font_px, lengths, false, &[]);
            kept_height = Some(total);
        }
        // css-grid-2 §12.7.1 (as for grid rows): flexible lanes sized against
        // an indefinite height are sized again against the height they make
        // (WPT `track-sizing/grid-lanes-fr-rows-indefinite-001`: two
        // `minmax(0, 0.4fr)` lanes of a 100px item are 40px, then 32px).
        let flexible = |track: &GridTrackSize| track.kind == GridTrackKind::Fractional
            || track.kind == GridTrackKind::MinMax && track.max_kind == GridTrackKind::Fractional;
        // A size-contained height is not the lanes' (css-contain-2 §3.2), so
        // they keep their empty sizes, as a regular grid's rows do (WPT
        // `intrinsic-sizing/grid-lanes-contain-intrinsic-size-row-002`:
        // `1fr 2fr` stay 0 in a 90px `contain-intrinsic-size` box).
        if horizontal && kept_height.is_none() && grid_space.is_none() && !block_contained
            && lanes.tracks.iter().any(flexible)
        {
            let total = (used.iter().sum::<f32>() + lane_gap * used.len().saturating_sub(1) as f32)
                .clamp(height_limits.0, height_limits.1.max(height_limits.0));
            let spans = subgrid_row_contributions(node, &lanes, &starts, row_contributions(engine, node, &lanes, &lane_outer, lane_gap, font_px, root_font_px));
            let (mins, maxes) = grow_lane_tracks(&lanes.tracks, &lanes.auto_track(), spans, total, lane_gap, font_px,
                root_font_px, lengths);
            used = used_lane_sizes(&lanes, &mins, &maxes, Some(total), lane_gap, font_px, root_font_px, lengths, false, &[]);
            kept_height = Some(total);
        }
        sizes = used;
        placements = place_items(&inputs(&lanes, &outer), lanes.n(), stack_gap, tolerance, dense,
            direction.track_reverse, Some(&sizes));
        let final_placements: Vec<_> = placements.iter().map(|p| (p.start, p.end)).zip(stack_rows.iter().copied()).collect();
        let range = stacking_range(&placements, &outer);
        let extent = (!stack_definite).then_some(range);
        let style = pass_style(&expanded, columns, lane_tracks(&sizes), stacking_tracks(), Some(&pass_names));
        let mut pass_box = block_override(rbox, extent);
        if kept_height.is_some() { pass_box.content_height = kept_height; }
        run_pass(engine, node, &pass_box, c, style, &lanes.items, columns, &final_placements, stack_basis);
        let mut final_placements = final_placements;
        for _ in 0..MAX_PASSES {
            let sized = stacking_sizes(node, &lanes.items, stack_x);
            // An item whose stacking size follows its lane (an image of
            // `height: 100%` in a 100px row lane is narrower than at its
            // natural height) was placed at its measured size: place it
            // again at the size the lanes gave it (WPT `track-sizing/auto-
            // repeat/row-auto-repeat-025`: 94px wide images stack 10px
            // apart, not 113px).
            if sized.iter().zip(&outer).all(|(a, b)| (a - b).abs() < 0.01) { break; }
            outer = sized;
            placements = place_items(&inputs(&lanes, &outer), lanes.n(), stack_gap, tolerance, dense,
                direction.track_reverse, Some(&sizes));
            let next: Vec<_> = placements.iter().map(|p| (p.start, p.end)).zip(stack_rows.iter().copied()).collect();
            let range = stacking_range(&placements, &outer);
            if !stack_definite && kept_height.is_none() { pass_box = block_override(rbox, Some(range)); }
            if next == final_placements && stack_definite { break; }
            final_placements = next;
            let style = pass_style(&expanded, columns, lane_tracks(&sizes), stacking_tracks(), Some(&pass_names));
            run_pass(engine, node, &pass_box, c, style, &lanes.items, columns, &final_placements, stack_basis);
        }
        outer = stacking_sizes(node, &lanes.items, stack_x);
        last = (final_placements, pass_box);
    }

    // Stacking: move every item to its position along the stacking axis.
    let content = node.layout.content_rect;
    let (content_start, content_end) = margin_extent(&content, stack_x);
    let container = content_end - content_start;
    let range = stacking_range(&placements, &outer);
    let (align, safe) = content_alignment(&expanded, columns);
    let mut free = container - range;
    if safe { free = free.max(0.0); }
    let offset = free * content_share(align, direction.fill_reverse);
    // Self-alignment of an item next to a gap (css-grid-3 §6.4): the room up
    // to the next item in any of its tracks, or to the container's end.
    let mut rooms = Vec::with_capacity(n_items);
    let mut aligns = Vec::with_capacity(n_items);
    for (index, item) in lanes.items.iter().enumerate() {
        let placement = placements[index];
        let next = placements.iter().enumerate()
            .filter(|&(other, p)| other != index && p.start < placement.end && p.end > placement.start
                && p.position > placement.position + 0.01)
            .map(|(_, p)| p.position - stack_gap).fold(f32::INFINITY, f32::min);
        let space_end = if next.is_finite() { next } else { (container - offset).max(range) };
        rooms.push((space_end - placement.position - outer[index].max(0.0)).max(0.0));
        aligns.push(self_alignment(node, grid_child_ref(node, &item.path), columns, !stack_x));
    }
    // `stretch` grows an auto-sized item into its room: one more pass with
    // that item's stacking track fixed at the stretched size.
    let stretched: Vec<bool> = aligns.iter().zip(&rooms).map(|(align, room)| *align == StackAlign::Stretch && *room > 0.01)
        .collect();
    if stretched.iter().any(|s| *s) {
        let tracks = (0..n_items).map(|index| if stretched[index] { px_track(outer[index].max(0.0) + rooms[index]) }
            else { item_tracks[index].clone() }).collect();
        let style = pass_style(&expanded, columns, lane_tracks(&sizes), tracks, Some(&pass_names));
        run_pass(engine, node, &last.1, c, style, &lanes.items, columns, &last.0, stack_basis);
        outer = stacking_sizes(node, &lanes.items, stack_x);
        for (room, stretched) in rooms.iter_mut().zip(&stretched) { if *stretched { *room = 0.0; } }
    }
    let content = node.layout.content_rect;
    let (content_start, content_end) = margin_extent(&content, stack_x);
    for (index, item) in lanes.items.iter().enumerate() {
        let size = outer[index];
        let shift = rooms[index] * content_share(aligns[index], direction.fill_reverse);
        let along = offset + placements[index].position + shift;
        // Logical position of the margin box start from the content start.
        let desired = if direction.fill_reverse { container - along - size.max(0.0) } else { along };
        let (margin_start, margin_end) = margin_extent(&grid_child_ref(node, &item.path).layout.margin_rect, stack_x);
        let actual = if stack_reversed { content_end - margin_end } else { margin_start - content_start };
        let delta = desired - actual;
        if delta.abs() > 0.001 {
            let physical = if stack_reversed { -delta } else { delta };
            let child = grid_child_mut(node, &item.path);
            if stack_x { shift_rects(child, physical, 0.0) } else { shift_rects(child, 0.0, physical) }
        }
    }
    // `track-reverse` lanes that overflow the grid axis end at its end edge
    // and overflow towards its start, where the scroll origin then is
    // (`WebCore::scroll_origin_reversed`); lanes that fit are only
    // reversed, not shifted (WPT `overflow/grid-lanes-overflow-reverse-002`).
    // A box that does not clip the grid axis keeps its lanes at the start
    // (WPT tentative `column-reverse-dense-packing-multi-span-004`).
    let grid_overflow = if stack_x { node.style.box_.overflow_y } else { node.style.box_.overflow_x };
    if direction.track_reverse && grid_overflow != Overflow::Visible {
        let (grid_start, grid_end) = margin_extent(&content, !stack_x);
        let lanes_extent = sizes.iter().sum::<f32>() + lane_gap * sizes.len().saturating_sub(1) as f32;
        let overflow = lanes_extent - (grid_end - grid_start);
        if overflow > 0.01 {
            let grid_reversed = match (stack_x, expanded.text.writing_mode) {
                (false, WritingMode::HorizontalTB) => expanded.text.direction == Direction::RTL,
                (false, WritingMode::VerticalRL | WritingMode::SidewaysRL) => true,
                (false, _) => false,
                (true, WritingMode::HorizontalTB) => false,
                (true, _) => inline_axis_runs_upward(&expanded),
            };
            let physical = if grid_reversed { overflow } else { -overflow };
            for item in &lanes.items {
                let child = grid_child_mut(node, &item.path);
                if stack_x { shift_rects(child, 0.0, physical) } else { shift_rects(child, physical, 0.0) }
            }
        }
    }
    // The first baseline (css-grid-3 §6.5, as grid's css-grid-1 §10.10):
    // the first items of the lanes form the "first row", and the one in the
    // lowest lane gives the baseline (the first lane only for row lanes;
    // WPT `baseline/column-grid-lanes-container-baseline-001a`: item 1, not
    // the larger item 3 or the higher item 2). When none of them has a
    // baseline, the next items in their lanes are taken, and so on.
    // Lanes come first: when the first lane's first item has no baseline,
    // the next item of that lane gives it before another lane's first item
    // does (WPT `baseline/column-grid-lanes-container-baseline-002a`: the
    // empty item 1 leaves item 3, under it, not item 2).
    if horizontal && !direction.fill_reverse {
        let rank = |index: usize| {
            let p = placements[index];
            placements.iter().filter(|q| q.start == p.start && q.position < p.position - 0.01).count()
        };
        let baseline = lanes.items.iter().enumerate()
            .filter(|&(index, _)| columns || placements[index].start == 0)
            .filter_map(|(index, item)| {
                let child = grid_child_ref(node, &item.path);
                // An orthogonal item has no baseline in this axis (css-align-3
                // §9.1; WPT `subgrid/.../gap/column-subgrid-grid-gap-008`: a
                // vertical-lr subgrid of horizontal spans).
                inline_axis_is_horizontal(child.style.text.writing_mode).then_some(())?;
                crate::layout::flex::first_baseline_offset(child)
                    .map(|offset| ((placements[index].start, rank(index)), offset + child.layout.margin_rect.y))
            })
            .min_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, baseline)) = baseline { node.layout.baseline = baseline; } else if let Some(first) =
            (0..n_items).filter(|&index| columns || placements[index].start == 0)
                .min_by_key(|&index| (rank(index), placements[index].start))
        {
            // None has one: synthesized from the first item's border-box
            // bottom, in grid order (css-align-3 §9.1, as a grid does). The
            // pass grid's own value is stale after the stacking shift.
            let border = grid_child_ref(node, &lanes.items[first].path).layout.border_rect;
            node.layout.baseline = border.y + border.h;
        }
        // The last baseline: the items with a baseline that no other such
        // item follows in any of their lanes, the one starting in the
        // highest lane winning (the last lane only for row lanes). WPT
        // `baseline/column-grid-lanes-container-baseline-001a` (the `last
        // baseline` container: item 5, ending lane 3, not the lower item 6),
        // `-001b` (spanning item 5 over lanes 2-3), `-003a` (an empty last
        // item leaves the one before it), `-007a` (a spanner above two items
        // of lane 1 is not last).
        let last_lane = placements.iter().map(|p| p.start).max().unwrap_or(0);
        let last_baselines: Vec<Option<f32>> = lanes.items.iter().enumerate().map(|(index, item)| {
            let child = grid_child_ref(node, &item.path);
            (columns || placements[index].start == last_lane).then_some(())?;
            inline_axis_is_horizontal(child.style.text.writing_mode)
                .then(|| crate::layout::block::find_last_in_flow_baseline(child)).flatten()
        }).collect();
        let last = last_baselines.iter().enumerate()
            .filter_map(|(index, y)| y.map(|y| (index, y)))
            .map(|(index, y)| {
                let p = placements[index];
                let followed = placements.iter().zip(&last_baselines)
                    .filter(|(q, other)| other.is_some() && q.start < p.end && p.start < q.end
                        && q.position > p.position + 0.01)
                    .count();
                ((followed, std::cmp::Reverse(p.start)), y)
            })
            .min_by(|a, b| a.0.cmp(&b.0)).map(|(_, y)| y);
        // The pass grid recorded baselines of its own stacking rows, which
        // the shift above made stale.
        let top = node.layout.border_rect.y;
        node.layout.rare_geometry.get_or_insert_with(Default::default).grid_baselines =
            Some([baseline.map(|(_, y)| y - top), last.map(|y| y - top)]);
    } else if let Some(rare) = node.layout.rare_geometry.as_mut() {
        rare.grid_baselines = None;
    }
    for (path, style) in abspos_styles { grid_child_mut(node, &path).style = style; }
    // The pass grid's area spans one stacking track per item; the stacked
    // items give that axis's overflow themselves, so only the lanes remain.
    // Shifted `track-reverse` lanes leave it to their items too.
    if let Some(rare) = node.layout.rare_geometry.as_mut() {
        if direction.track_reverse { rare.grid_area = None; }
        if let Some(area) = rare.grid_area.as_mut() { if stack_x { area.w = 0.0 } else { area.h = 0.0 } }
    }
    settle_lanes_scroll_extents(engine, node);
    record_lane_tracks(node, &expanded, &lanes, &sizes);
    node.layout.margin_rect.h
}

/// The scroll extents once the items are stacked, measured against the
/// scrollport the passes laid out in: the content box less the scrollbar
/// gutters (`layout_grid_in_gutters` hands them back to the content box).
/// An `overflow: auto` vertical bar counts when the stacked items overflow
/// the block axis, as for a grid (WPT `overflow/grid-lanes-overflowing-
/// container-006`: a 100px box with 150px of stacked 50px items shows only
/// the vertical bar; measured against the full content width, the items
/// beside the bar made a horizontal one too).
fn settle_lanes_scroll_extents(engine: &LayoutEngine, node: &mut WebCore) {
    let settle = |node: &mut WebCore, [left, right, bottom]: [f32; 3]| {
        let content = node.layout.content_rect;
        crate::layout::update_scroll_extents_from_children(engine, node, content.x + left, content.y,
            (content.w - left - right).max(0.0), (content.h - bottom).max(0.0));
    };
    settle(node, scrollbar_gutters(engine, node, false));
    if crate::layout::needs_auto_scrollbar_measurement(engine, node)
        && node.style.text.writing_mode == WritingMode::HorizontalTB
        && node.layout.scroll_height > node.vertical_overflow_threshold() + 0.5
    {
        settle(node, scrollbar_gutters(engine, node, true));
    }
}

/// css-grid-3 §8: absolutely positioned children resolve lane-axis lines
/// against the lanes' implicit grid as in grid, but the passes see every
/// lane as an explicit track from the implicit grid's first one. Numeric
/// lane-axis lines are rewritten into pass lines (named lines use
/// `Lanes::pass_names`). Returns the styles to restore.
fn remap_abspos_lines(node: &mut WebCore, lanes: &Lanes) -> Vec<(Vec<usize>, std::sync::Arc<ComputedStyle>)> {
    let paths = collect_grid_children_matching(node, |child|
        matches!(child.style.box_.position, Position::Absolute | Position::Fixed));
    let mut saved = Vec::new();
    if lanes.origin == 0 && lanes.collapsed.is_empty() { return saved; }
    for path in paths {
        let child = grid_child_mut(node, &path);
        if child.style.rare().grid_placement.is_some() { continue; }
        let layout = &child.style.layout;
        let (start, end, start_name, end_name) = if lanes.columns {
            (layout.grid_column_start, layout.grid_column_end, &layout.grid_column_start_name, &layout.grid_column_end_name)
        } else {
            (layout.grid_row_start, layout.grid_row_end, &layout.grid_row_start_name, &layout.grid_row_end_name)
        };
        let numeric = |raw: i32, name: &String| raw != 0 && raw > -10000 && name.is_empty();
        let (remap_start, remap_end) = (numeric(start, start_name), numeric(end, end_name));
        if !remap_start && !remap_end { continue; }
        saved.push((path.clone(), child.style.clone()));
        let style = std::sync::Arc::make_mut(&mut child.style);
        // One `DerefMut` of the group, so the fields borrow disjointly.
        let layout: &mut LayoutGroup = &mut style.layout;
        let (start, end) = if lanes.columns { (&mut layout.grid_column_start, &mut layout.grid_column_end) }
            else { (&mut layout.grid_row_start, &mut layout.grid_row_end) };
        if remap_start { *start = lanes.pass_line(*start); }
        if remap_end { *end = lanes.pass_line(*end); }
    }
    saved
}

/// A grid lanes container that subgrids its parent's columns (css-grid-3
/// §3.2): its lanes are the parent's columns over its span, with its own gap
/// (half the difference on each side of a gutter) and its margin, border and
/// padding taken off the edge lanes (`subgrid_axis_tracks`, as for a grid
/// subgrid). It is then laid out as lanes with those fixed tracks. `None`
/// leaves other cases (row subgrids, right-to-left or vertical boxes) to the
/// grid subgrid path.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_subgrid(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, ctx: &SubgridContext,
    x: f32, y: f32, font_px: f32, root_font_px: f32) -> Option<f32> {
    let style = &node.style;
    if !style.layout.subgrid_columns || style.layout.subgrid_rows || ctx.parent_rtl
        || style.text.direction == Direction::RTL || style.text.writing_mode != WritingMode::HorizontalTB
        || !lane_columns(style)
    {
        return None;
    }
    let parent = ctx.inherited_col_px().to_vec();
    if parent.is_empty() { return None; }
    let span = parent.iter().sum::<f32>() + ctx.col_gap * parent.len().saturating_sub(1) as f32;
    let gap = if style.layout.column_gap.is_auto() { ctx.col_gap } else {
        engine.res_len(&style.layout.column_gap, font_px, span, root_font_px).max(0.0)
    };
    let start_edge = rbox.margin_left + rbox.border_left + rbox.padding_left;
    let end_edge = rbox.margin_right + rbox.border_right + rbox.padding_right;
    let (widths, _) = subgrid_axis_tracks(&parent, &ctx.local_col_x(), ctx.col_gap, gap, start_edge, end_edge);
    let mut lanes_style = (**style).clone();
    lanes_style.layout.subgrid_columns = false;
    lanes_style.layout.column_gap = CssLength::Px(gap);
    let rare = lanes_style.rare_mut();
    rare.grid_template_columns = widths.iter().copied().map(px_track).collect();
    rare.auto_repeat_columns.clear();
    rare.auto_fit_columns = false;
    rare.auto_fit_ranges[0] = None;
    let total = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
    let mut lanes_box = *rbox;
    lanes_box.content_width = Some(total);
    let c = Constraints::new(span, x, y, font_px, root_font_px);
    let saved = std::mem::replace(&mut node.style, std::sync::Arc::new(lanes_style));
    let height = layout(engine, node, &lanes_box, &c);
    node.style = saved;
    Some(height)
}

/// css-grid-3 §3.4.1 for a grid lanes subgrid's contributions to its
/// parent's columns: an item auto-placed in its lanes is taken at every
/// start it may take within the subgrid's `tracks`; explicitly placed items
/// keep their placement.
pub(super) fn subgrid_contribution_placements(subgrid: &WebCore, items: Vec<Vec<usize>>,
    placements: Vec<(usize, usize, usize, usize)>, tracks: usize)
    -> (Vec<Vec<usize>>, Vec<(usize, usize, usize, usize)>) {
    if !lane_columns(&subgrid.style) { return (items, placements); }
    let mut out_items = Vec::with_capacity(items.len());
    let mut out = Vec::with_capacity(placements.len());
    for (item, (cs, ce, rs, re)) in items.into_iter().zip(placements) {
        let style = &grid_child_ref(subgrid, &item).style;
        let definite = |index: usize| {
            let line = crate::css::grid_parse::grid_placement_line(style, index);
            !line.span && (line.number.is_some() || !line.name.is_empty())
        };
        let auto = !definite(1) && !definite(3);
        let width = ce.saturating_sub(cs).max(1).min(tracks.max(1));
        if !auto {
            out_items.push(item);
            out.push((cs, ce, rs, re));
            continue;
        }
        for from in 0..=tracks.saturating_sub(width) {
            out_items.push(item.clone());
            out.push((from, from + width, rs, re));
        }
    }
    (out_items, out)
}

/// The stacking range's size: from the start to the furthest outer end.
fn stacking_range(placements: &[LanePlacement], outer: &[f32]) -> f32 {
    placements.iter().zip(outer).map(|(p, &size)| p.position + size.max(0.0)).fold(0.0, f32::max)
}

/// `getComputedStyle` reports the lanes in the grid axis and `none` in the
/// stacking axis.
fn record_lane_tracks(node: &mut WebCore, style: &ComputedStyle, lanes: &Lanes, sizes: &[f32]) {
    let mut all = sizes.to_vec();
    for &track in &lanes.collapsed { all.insert(track.min(all.len()), 0.0); }
    let sizes = &all[..];
    let declared = if lanes.columns { &style.layout.grid_col_line_names } else { &style.layout.grid_row_line_names };
    let mut names = vec![Vec::new(); sizes.len() + 1];
    for (name, positions) in declared {
        for &line in positions {
            if let Some(slot) = names.get_mut(line + lanes.origin) { slot.push(name.clone()); }
        }
    }
    for line in &mut names { line.sort_unstable(); line.dedup(); }
    let lane_axis = GridResolvedAxis { subgrid: false, sizes: sizes.to_vec(), names };
    let axes = if lanes.columns { [lane_axis, GridResolvedAxis::default()] } else { [GridResolvedAxis::default(), lane_axis] };
    node.layout.rare_geometry.get_or_insert_with(Default::default).grid_tracks = Some(Box::new(axes));
}

/// The intrinsic inline sizes of column lanes (or of a grid's columns
/// with every item at a known column range): the tracks sized under a
/// min-content and a max-content constraint (css-grid-1 §12.4).
#[allow(clippy::too_many_arguments)]
fn column_lanes_intrinsic(engine: &LayoutEngine, node: &WebCore, lanes: &mut Lanes, gap: f32, font_px: f32,
    root_font_px: f32, lengths: GridTrackLengthContext) -> IntrinsicSizes {
    percentages_as_auto(&mut lanes.tracks);
    let lanes = &*lanes;
    let spans = column_contributions(engine, node, &lanes, None, gap, font_px, root_font_px, lengths);
    // css-grid-1 §12.4: under a min-/max-content constraint, `auto`
    // minimums take the items' min-/max-content contributions.
    // The contributions are "limited": capped by fixed maximum track
    // sizing functions and floored by the minimum contribution (WPT
    // `items/column-intrinsic-track-sizes-min-size`: `minmax(auto, 0)`
    // keeps a 100px wide item's lanes at its 100px minimum).
    let fixed_max = |track: &GridTrackSize| match track.kind {
        GridTrackKind::Fixed => Some(track.value),
        GridTrackKind::MinMax if track.max_kind == GridTrackKind::Fixed => Some(track.max_value),
        _ => None,
    };
    let limit = |start: usize, end: usize| (start..end)
        .try_fold(0.0, |sum, index| lanes.tracks.get(index).and_then(fixed_max).map(|max| sum + max))
        .map(|sum| sum + gap * end.saturating_sub(start + 1) as f32);
    // Under a min-content constraint an item spanning several tracks, one
    // of them flexible, keeps its minimum contribution (zero with `min-width:
    // auto`, css-grid-2 §6.6) instead of its min-content one, so the
    // flexible track stays at its base size (WPT `grid-flex-spanning-items-
    // 001`: a 300px item over `1fr 30px` leaves a `min-content` grid 30px
    // wide; Chrome 154 and Firefox agree, where §12.5.1's "limited
    // min-content contribution" would read 300px).
    let flexible = |track: &GridTrackSize| track.kind == GridTrackKind::Fractional
        || track.kind == GridTrackKind::MinMax && track.max_kind == GridTrackKind::Fractional;
    let crosses_flexible = |start: usize, end: usize| end > start + 1
        && (start..end).any(|index| lanes.tracks.get(index).is_some_and(flexible));
    let under = |max: bool| spans.iter().map(|&(start, end, minimum, mn, mx)| {
        let contribution = if max { mx } else { mn };
        let limited = if !max && crosses_flexible(start, end) { minimum } else {
            limit(start, end).map_or(contribution, |limit| contribution.min(limit).max(minimum))
        };
        (start, end, limited, mn, mx)
    }).collect::<Vec<_>>();
    let (mins, _) = grow_lane_tracks(&lanes.tracks, &lanes.auto_track(), under(false), 0.0, gap, font_px,
        root_font_px, lengths);
    let spanning = under(true);
    let (bases, maxes) = grow_lane_tracks(&lanes.tracks, &lanes.auto_track(), spanning.clone(), 0.0, gap, font_px,
        root_font_px, lengths);
    let gaps = gap * lanes.n().saturating_sub(1) as f32;
    let max_sizes = used_lane_sizes(&lanes, &bases, &maxes, None, gap, font_px, root_font_px, lengths, false,
        &spanning);
    IntrinsicSizes {
        min_content: mins.iter().sum::<f32>() + gaps,
        max_content: max_sizes.iter().sum::<f32>().max(mins.iter().sum::<f32>()) + gaps,
    }
}

/// Intrinsic inline sizes of a horizontal row-flow grid whose items the
/// fast path in `intrinsic_column_sizes_physical` declines (an item
/// spanning `fr` or content-sized tracks; WPT `grid-lanes/intrinsic-sizing/
/// grid-lanes-intrinsic-sizing-cols-*` references). Items are placed as in a
/// subgrid (`place_subgrid_items`, row flow) and the columns sized with the
/// lanes' track sizing, every item in its own columns.
pub(super) fn grid_intrinsic_fallback(engine: &LayoutEngine, node: &WebCore, font_px: f32, root_font_px: f32)
    -> Option<IntrinsicSizes> {
    let style = &node.style;
    let rare = style.rare();
    if style.box_.grid_lanes || style.text.writing_mode != WritingMode::HorizontalTB
        || style.layout.grid_auto_flow != GridAutoFlow::Row || style.layout.subgrid_columns
        || style.layout.subgrid_rows || !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
        || !rare.auto_repeat_columns.is_empty() || !rare.auto_repeat_rows.is_empty()
    {
        return None;
    }
    let items = collect_ordered_grid_items(node);
    // Subgrids, and items whose heights can shape their widths, keep the
    // caller's fallback.
    if items.is_empty() || items.iter().any(|path| {
        let child = grid_child_ref(node, path);
        is_column_subgrid(child) || child.style.layout.subgrid_rows
            || percentage_heights_shape_width(engine, node, child)
    }) {
        return None;
    }
    let area_map = build_area_map(&rare.grid_template_areas);
    let (col_names, row_names) = placement_line_names(style, &area_map);
    let template = &rare.grid_template_columns;
    let explicit = template.len().max(rare.grid_template_areas.iter().map(Vec::len).max().unwrap_or(0));
    let (placements, _) = place_subgrid_items(node, &items, explicit, rare.grid_template_rows.len(), &col_names,
        &row_names);
    let n = placements.iter().map(|placement| placement.1).max().unwrap_or(0).max(explicit).max(1);
    let tracks = (0..n).map(|index| template.get(index).cloned()
        .unwrap_or_else(|| style.grid_auto_column_track(index as isize - template.len() as isize).clone())).collect();
    let lane_items = items.into_iter().zip(&placements).map(|(path, &(start, end, _, _))| {
        let end = end.max(start + 1).min(n);
        LaneItem { path, explicit: Some((start.min(n - 1), end)), span: end - start.min(n - 1) }
    }).collect();
    let mut lanes = Lanes { columns: true, tracks, items: lane_items, origin: 0, collapsed: Vec::new(),
        names: std::collections::HashMap::new(), explicit };
    let gap = if style.layout.column_gap.is_auto() { 0.0 }
        else { engine.res_len(&style.layout.column_gap, font_px, 0.0, root_font_px).max(0.0) };
    Some(column_lanes_intrinsic(engine, node, &mut lanes, gap, font_px, root_font_px,
        GridTrackLengthContext::from_engine(engine)))
}

/// Intrinsic widths of a grid lanes container (css-grid-3 §5), by the
/// physical axis of its lanes: the lanes' total when they run along x
/// (column lanes of a horizontal box, row lanes of a vertical one); the
/// stacking range with min-content or max-content items when they run
/// along y (row lanes of a horizontal box; column lanes of a vertical one,
/// WPT `baseline/column-grid-lanes-container-baseline-004a`: a vertical-rl
/// box of two 60px lanes holding 40px items is 80px wide, two items deep).
pub(super) fn intrinsic_sizes(engine: &LayoutEngine, node: &WebCore, font_px: f32, root_font_px: f32)
    -> Option<IntrinsicSizes> {
    let horizontal = node.style.text.writing_mode == WritingMode::HorizontalTB;
    let mut style = (*node.style).clone();
    if !style.rare().auto_repeat_columns.is_empty() || !style.rare().auto_repeat_rows.is_empty() {
        let spaces = intrinsic_repeat_spaces(engine, node, font_px, root_font_px);
        let lengths = GridTrackLengthContext::from_engine(engine);
        if let Some(pattern) = intrinsic_lane_pattern(&style, true).filter(|_| lane_columns(&style)) {
            let count = intrinsic_repeat_count(engine, node, &style, true, &pattern, spaces[0], font_px, root_font_px,
                &|lanes, gap| column_contributions(engine, node, lanes, None, gap, font_px, root_font_px, lengths));
            expand_lane_repeat(&mut style, true, count);
        }
        expand_auto_repeats(engine, &mut style, spaces, font_px, root_font_px);
    }
    let mut lanes = resolve_lanes(node, &style);
    // A row-lanes subgrid measured on its own has its span's lanes, not one
    // (WPT `subgrid/grid-lanes-subgridded-to-grid/row/grid-lanes-subgrid-
    // 001a`: items 4a and 4b take a lane each of the two rows it subgrids).
    if !lanes.columns && style.layout.subgrid_rows {
        let span = style_axis(&node.style, false, 0, &std::collections::HashMap::new()).span();
        while lanes.tracks.len() < span { lanes.tracks.push(lanes.auto_track()); }
    }
    let lengths = GridTrackLengthContext::from_engine(engine);
    let gap_len = |length: &CssLength| if length.is_auto() { 0.0 }
        else { engine.res_len(length, font_px, 0.0, root_font_px).max(0.0) };
    // The gap between lanes, and the one along the stacking axis.
    let (lane_gap, stack_gap) = if lanes.columns { (&style.layout.column_gap, &style.layout.row_gap) }
        else { (&style.layout.row_gap, &style.layout.column_gap) };
    if lanes.columns == horizontal {
        let gap = gap_len(lane_gap);
        return Some(column_lanes_intrinsic(engine, node, &mut lanes, gap, font_px, root_font_px, lengths));
    }
    let gap = gap_len(stack_gap);
    let tolerance = tolerance(engine, &style, 0.0, font_px, root_font_px);
    let dense = dense(&style);
    let reverse = style.rare().grid_lanes_direction.track_reverse;
    let mut extents = [0.0f32; 2];
    let contributions: Vec<IntrinsicSizes> = lanes.items.iter().map(|item| {
        let child = grid_child_ref(node, &item.path);
        measure_grid_item_column_contribution(engine, child, font_px, root_font_px, 0.0, None, None,
            ColumnContentDemand::Both).0
    }).collect();
    for (slot, max) in [(0, false), (1, true)] {
        let inputs: Vec<PlacementInput> = lanes.items.iter().zip(&contributions).map(|(item, sizes)| PlacementInput {
            explicit: item.explicit, span: item.span,
            outer: if max { sizes.max_content } else { sizes.min_content },
        }).collect();
        let placements = place_items(&inputs, lanes.n(), gap, tolerance, dense, reverse, None);
        let outer: Vec<f32> = inputs.iter().map(|input| input.outer).collect();
        extents[slot] = stacking_range(&placements, &outer);
    }
    Some(IntrinsicSizes { min_content: extents[0], max_content: extents[1] })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto(span: usize, outer: f32) -> PlacementInput { PlacementInput { explicit: None, span, outer } }

    #[test]
    fn items_take_the_shortest_lane_after_the_cursor_within_the_tolerance() {
        // WPT `alignment/column-align-items-008` (second container, before
        // reversing): spans 2, 1, 3, then 1, 1, 2, 1 over three 80px lanes.
        let items = [auto(2, 40.0), auto(1, 60.0), auto(3, 50.0), auto(1, 30.0), auto(1, 60.0), auto(2, 40.0),
            auto(1, 50.0)];
        let placed = place_items(&items, 3, 5.0, Some(16.0), false, true, None);
        let got: Vec<(usize, usize, f32)> = placed.iter().map(|p| (p.start, p.end, p.position)).collect();
        assert_eq!(got, vec![(1, 3, 0.0), (0, 1, 0.0), (0, 3, 65.0), (2, 3, 120.0), (1, 2, 120.0),
            (1, 3, 185.0), (0, 1, 120.0)]);
        // `flow-tolerance: 0` takes the strictly shortest lane; `infinite`
        // fills the lanes in order.
        let items = [auto(1, 100.0), auto(1, 50.0), auto(1, 50.0), auto(1, 100.0)];
        let starts = |tolerance| place_items(&items, 2, 10.0, tolerance, false, false, None).iter()
            .map(|p| p.start).collect::<Vec<_>>();
        assert_eq!(starts(Some(0.0)), vec![0, 1, 1, 0]);
        assert_eq!(starts(None), vec![0, 1, 0, 1]);
    }

    #[test]
    fn explicit_items_keep_their_lane_and_negative_outer_sizes_do_not_rewind() {
        let items = [auto(1, 50.0), PlacementInput { explicit: Some((0, 1)), span: 1, outer: 30.0 },
            auto(1, -20.0), auto(1, 10.0)];
        let placed = place_items(&items, 2, 0.0, Some(0.0), false, false, None);
        assert_eq!(placed.iter().map(|p| (p.start, p.position)).collect::<Vec<_>>(),
            vec![(0, 0.0), (0, 50.0), (1, 0.0), (1, 0.0)]);
    }

    #[test]
    fn column_flow_intrinsic_pass_places_column_locked_items() {
        // A column-flow grid whose items lock their columns keeps its fixed
        // tracks' intrinsic width (regression: 10px, the item's width).
        let doc = crate::tests::harness::parse_and_layout("<!doctype html><body style=margin:0>\
            <div id=g style='display:inline-grid;grid-auto-flow:column;grid-template-columns:100px 150px;\
            grid-template-rows:150px 100px'><div style='grid-column:1;width:10px;height:10px'></div>\
            <div style='grid-row:2;grid-column:1/3;width:10px;height:10px'></div></div>", 800.0);
        let grid = crate::dom::query_selector(&doc.root, "#g").unwrap();
        let items = collect_ordered_grid_items(grid);
        assert_eq!(column_flow_intrinsic_columns(grid, &items), Some(vec![(0, 1), (0, 2)]));
        assert_eq!(grid.layout.border_rect.w, 250.0);
    }

    #[test]
    fn dense_spanners_take_a_hole_beside_an_open_lane_end() {
        // WPT `dense-packing/column-dense-packing-multi-span-010`: lane 3 has
        // a 40px hole above item 3 and lane 2 is empty, so items 4 and 5
        // (span 2) fill lanes 2-3 from the top; item 6 no longer fits there.
        let explicit = |from, to, outer| PlacementInput { explicit: Some((from, to)), span: to - from, outer };
        let items = [auto(1, 80.0), explicit(3, 4, 40.0), explicit(2, 4, 20.0), auto(2, 15.0), auto(2, 15.0),
            auto(2, 25.0), auto(1, 40.0)];
        let placed = place_items(&items, 4, 0.0, Some(0.0), true, false, None);
        let got: Vec<(usize, usize, f32)> = placed.iter().map(|p| (p.start, p.end, p.position)).collect();
        assert_eq!(got, vec![(0, 1, 0.0), (3, 4, 0.0), (2, 4, 40.0), (1, 3, 0.0), (1, 3, 15.0), (1, 3, 60.0),
            (3, 4, 60.0)]);
    }

    #[test]
    fn dense_packing_ties_holes_within_the_flow_tolerance() {
        // WPT `dense-packing/column-dense-packing-flow-tolerance-002`: holes
        // at 5px (lanes 0-1) and 0px (lanes 3-4); a 5px tolerance takes the
        // first, a zero one the strictly earliest.
        let explicit = |from, to, outer| PlacementInput { explicit: Some((from, to)), span: to - from, outer };
        let items = [explicit(0, 2, 5.0), explicit(2, 3, 60.0), explicit(5, 6, 60.0), auto(6, 20.0), auto(2, 20.0)];
        let last = |tolerance| *place_items(&items, 6, 0.0, tolerance, true, false, Some(&[50.0; 6])).last().unwrap();
        assert_eq!(last(Some(5.0)), LanePlacement { start: 0, end: 2, position: 5.0 });
        assert_eq!(last(Some(0.0)), LanePlacement { start: 3, end: 5, position: 0.0 });
    }

    #[test]
    fn dense_packing_backfills_a_hole_left_by_a_spanning_item() {
        // WPT `item-placement/dense-packing/column-dense-packing-001`, first
        // five items: the span-2 item at 60 leaves lane 1 free from 20 to 60,
        // which the 40px item 5 fills.
        // Explicitly placed items backfill too, in their own lane (Chrome 155:
        // items 9 and 10 fill lane 2 between 75 and 105).
        let explicit = |outer| PlacementInput { explicit: Some((1, 2)), span: 1, outer };
        let items = [auto(1, 20.0), auto(1, 60.0), auto(1, 60.0), auto(2, 15.0), auto(1, 40.0), auto(1, 45.0),
            auto(1, 40.0), auto(2, 60.0), explicit(15.0), explicit(15.0)];
        let placed = place_items(&items, 3, 0.0, Some(0.0), true, false, Some(&[50.0, 50.0, 50.0]));
        assert_eq!(placed.iter().map(|p| (p.start, p.end, p.position)).collect::<Vec<_>>(),
            vec![(0, 1, 0.0), (1, 2, 0.0), (2, 3, 0.0), (0, 2, 60.0), (0, 1, 20.0), (2, 3, 60.0),
                (0, 1, 75.0), (1, 3, 105.0), (1, 2, 75.0), (1, 2, 90.0)]);
    }
}
