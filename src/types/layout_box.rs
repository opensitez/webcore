//! `LayoutBox` — geometry computed by the layout pass.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── Layout Box (geometry computed by the layout pass) ───────────────────────

#[derive(Clone, Debug, Default)]
pub struct CollapsedBorderSegment {
    pub rect: Rect,
    pub width: f32,
    pub color: Color,
    pub style: BorderStyle,
    /// 0 = horizontal, 1 = vertical.
    pub axis: u8,
    /// Dashed/dotted edges: the span along `axis` over which the pattern is
    /// laid out, when it differs from `rect`'s (Chrome extends an edge into a
    /// junction it wins against its collinear neighbor, whatever the crossing
    /// edges; the painted part stays `rect`).
    pub pattern: Option<(f32, f32)>,
}

/// Column fragmentainers in one row, relative to the owner's content origin.
/// Physical progression is retained rather than inferred from descendant boxes.
#[derive(Clone, Debug, PartialEq)]
pub struct MulticolRow {
    pub first_column: Rect,
    pub column_advance: [f32; 2],
    /// Physical column progression axis: 0 = x, 1 = y.
    pub column_axis: u8,
    pub column_count: usize,
    /// The preceding row is in the same wrap segment and paint fragment.
    pub row_gap_before: bool,
    /// How far positioned fragments fill this nested row for column rules.
    pub positioned_rule_height: f32,
    pub occupied_columns: Box<[std::ops::Range<usize>]>,
    /// Logical line ownership, indexed by generated column; atomic rows have none.
    pub line_ranges: Option<Box<[std::ops::Range<usize>]>>,
}

impl MulticolRow {
    pub fn column_rect(&self, index: usize) -> Option<Rect> {
        (index < self.column_count).then(|| Rect::new(
            self.first_column.x + index as f32 * self.column_advance[0],
            self.first_column.y + index as f32 * self.column_advance[1],
            self.first_column.w, self.first_column.h))
    }

    /// Only neighboring content-bearing columns generate a rule. Empty slots
    /// remain represented by their indices, without allocating nominal columns.
    pub fn rule_rects(&self, width: f32) -> impl Iterator<Item = Rect> + '_ {
        self.indexed_rule_rects(width).map(|(_, rect)| rect)
    }

    pub(crate) fn indexed_rule_rects(&self, width: f32) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.occupied_columns.iter().flat_map(|range|
            range.start..range.end.saturating_sub(1)).filter_map(move |index| {
            if !width.is_finite() || width <= 0.0 { return None; }
            let a = self.column_rect(index)?;
            let b = self.column_rect(index + 1)?;
            if self.column_axis == 0 {
                let center = if b.x >= a.x { (a.right() + b.x) / 2.0 }
                    else { (b.right() + a.x) / 2.0 };
                let height = a.h.max(self.positioned_rule_height);
                (height > 0.0).then(|| (index, Rect::new(center - width / 2.0, a.y, width, height)))
            } else {
                let center = if b.y >= a.y { (a.bottom() + b.y) / 2.0 }
                    else { (b.bottom() + a.y) / 2.0 };
                (a.w > 0.0).then(|| (index, Rect::new(a.x, center - width / 2.0, a.w, width)))
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MulticolGeometry {
    pub nominal_column_count: u32,
    /// Resolved by layout in the owner's font and ancestor query context.
    /// None/hidden suppression remains a paint decision, not a computed value.
    pub used_rule_width: f32,
    pub used_row_rule_width: f32,
    /// Inline bounds relative to the owner's content origin, including overflow
    /// columns. Atomic rows publish content bounds through their children.
    pub inline_bounds: Option<Rect>,
    /// Spanners separate rows; their occupied block space is the gap between
    /// row rectangles. Empty rows are retained, including around lone spanners.
    pub rows: Box<[MulticolRow]>,
}

impl MulticolGeometry {
    pub(crate) fn row_rule_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        let width = self.used_row_rule_width;
        self.rows.windows(2).filter_map(move |pair| {
            let [previous, row] = pair else { return None; };
            if !row.row_gap_before || !width.is_finite() || width <= 0.0 { return None; }
            let first = row.first_column;
            let advance = self.nominal_column_count.saturating_sub(1) as f32 * row.column_advance[0];
            let extent = first.w + advance.abs();
            let center = (previous.first_column.bottom() + first.y) * 0.5;
            (extent > 0.0).then(|| Rect::new(first.x + advance.min(0.0), center - width * 0.5, extent, width))
        })
    }
}

#[cfg(test)]
mod multicol_geometry_tests {
    use super::*;

    #[test]
    fn retained_multicol_rule_geometry_handles_sparse_slots_and_physical_axes() {
        let mut row = MulticolRow { first_column: Rect::new(0.0, 5.0, 100.0, 40.0),
            column_advance: [120.0, 0.0], column_axis: 0, column_count: 6, row_gap_before: false,
            positioned_rule_height: 0.0,
            occupied_columns: vec![0..2, 3..5].into_boxed_slice(), line_ranges: None };
        assert_eq!(row.rule_rects(3.0).collect::<Vec<_>>(),
            vec![Rect::new(108.5, 5.0, 3.0, 40.0), Rect::new(468.5, 5.0, 3.0, 40.0)]);
        row.column_advance = [-120.0, 0.0];
        assert_eq!(row.rule_rects(3.0).next(), Some(Rect::new(-11.5, 5.0, 3.0, 40.0)));
        row.first_column = Rect::new(5.0, 100.0, 40.0, 100.0);
        row.column_axis = 1;
        row.column_advance = [0.0, -120.0];
        assert_eq!(row.rule_rects(3.0).next(), Some(Rect::new(5.0, 88.5, 40.0, 3.0)));
        assert_eq!(row.column_rect(6), None);
        assert_eq!(row.rule_rects(f32::NAN).count(), 0);
        row.column_axis = 0;
        row.column_advance = [0.0, 0.0];
        row.first_column = Rect::new(0.0, 0.0, 0.0, 40.0);
        assert_eq!(row.rule_rects(3.0).next(), Some(Rect::new(-1.5, 0.0, 3.0, 40.0)));
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ControlLengthContext {
    pub viewport: [f32; 2],
    pub query: QueryContainerSizes,
}

impl PartialEq for ControlLengthContext {
    fn eq(&self, other: &Self) -> bool {
        self.viewport == other.viewport && self.query.width == other.query.width
            && self.query.height == other.query.height && self.query.inline == other.query.inline
            && self.query.block == other.query.block
            && self.query.fallback_vertical == other.query.fallback_vertical
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CollapsedMarginGroup {
    pub positive: f32,
    pub negative: f32,
}

impl CollapsedMarginGroup {
    pub fn from_margin(value: f32) -> Self {
        Self { positive: value.max(0.0), negative: value.min(0.0) }
    }

    pub fn adjoining(self, other: Self) -> Self {
        Self { positive: self.positive.max(other.positive), negative: self.negative.min(other.negative) }
    }

    pub fn value(self) -> f32 { self.positive + self.negative }

    fn mixed(self) -> bool { self.positive > 0.0 && self.negative < 0.0 }
}

/// Logical CSSOM box order, independent of the visual ordering of the shared
/// inline fragments and without copying their retained rectangles.
#[derive(Clone, Debug)]
pub(crate) enum ClientRectSource {
    InlineFragment { index: usize, left_edge: bool, right_edge: bool },
    DescendantBox { path: Box<[usize]>, expected_node_id: u32 },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InlineClientRectPublication {
    pub sources: Option<Box<[ClientRectSource]>>,
    pub edge_owners: Option<(usize, usize)>,
    pub flow_geometry: Option<InlineFlowGeometry>,
}

/// Retained lines use inline/block coordinates; box rectangles use physical
/// coordinates. The physical origin is supplied by the caller so ordinary
/// subtree translations do not invalidate this mapping.
#[derive(Clone, Copy, Debug)]
pub struct InlineFlowGeometry {
    pub writing_mode: WritingMode,
    pub logical_content: Rect,
    /// Every glyph stands upright in its own cell (East Asian text in a
    /// vertical mode) instead of turning with the line.
    pub upright: bool,
}

impl InlineFlowGeometry {
    pub fn physical_rect(&self, content: Rect, rect: Rect) -> Rect {
        let inline = rect.x - self.logical_content.x;
        let block = rect.y - self.logical_content.y;
        match self.writing_mode {
            WritingMode::VerticalRL | WritingMode::SidewaysRL =>
                Rect::new(content.right() - block - rect.h, content.y + inline, rect.h, rect.w),
            WritingMode::VerticalLR =>
                Rect::new(content.x + block, content.y + inline, rect.h, rect.w),
            WritingMode::SidewaysLR =>
                Rect::new(content.x + block, content.bottom() - inline - rect.w, rect.h, rect.w),
            WritingMode::HorizontalTB => rect,
        }
    }

    /// CSS affine order [a, b, c, d, e, f]. Vertical-lr needs a per-line
    /// clockwise rotation: its columns progress opposite to vertical-rl.
    pub fn line_paint_transform(&self, content: Rect, line: Rect) -> [f32; 6] {
        if self.writing_mode == WritingMode::HorizontalTB { return [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]; }
        let physical = self.physical_rect(content, line);
        if self.writing_mode == WritingMode::SidewaysLR {
            [0.0, -1.0, 1.0, 0.0, physical.x - line.y, physical.bottom() + line.x]
        } else {
            [0.0, 1.0, -1.0, 0.0, physical.right() + line.y, physical.y - line.x]
        }
    }

    pub fn logical_point_in_line(&self, content: Rect, line: Rect, x: f32, y: f32) -> (f32, f32) {
        if self.writing_mode == WritingMode::HorizontalTB { return (x, y); }
        let [_, _, _, _, tx, ty] = self.line_paint_transform(content, line);
        if self.writing_mode == WritingMode::SidewaysLR { (ty - y, x - tx) }
        else { (y - ty, tx - x) }
    }

    pub fn physical_point_in_line(&self, content: Rect, line: Rect, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.line_paint_transform(content, line);
        (a * x + c * y + e, b * x + d * y + f)
    }
}

/// Physical inner limits of the nearest scrollport for orthogonal sizing.
/// Each finite value is a length. Positive infinity represents no cap.
/// Two scalars preserve the size of the old height-only option in Constraints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrthogonalScrollportLimits {
    width: f32,
    height: f32,
}

impl OrthogonalScrollportLimits {
    pub(crate) fn new(width: Option<f32>, height: Option<f32>) -> Self {
        let finite = |cap: Option<f32>| cap.filter(|cap| cap.is_finite()).unwrap_or(f32::INFINITY);
        Self { width: finite(width), height: finite(height) }
    }

    pub(crate) fn width(self) -> Option<f32> {
        self.width.is_finite().then_some(self.width)
    }

    pub(crate) fn height(self) -> Option<f32> {
        self.height.is_finite().then_some(self.height)
    }
}

impl Default for OrthogonalScrollportLimits {
    fn default() -> Self {
        Self { width: f32::INFINITY, height: f32::INFINITY }
    }
}

const _: () = assert!(std::mem::size_of::<OrthogonalScrollportLimits>() == 8);

/// A cell a table part's background shows through (`RareGeometry::
/// table_background_cells`): its border box relative to the part, and its
/// `border-shape`, if any, whose background area clips the part's
/// background there (css-borders-4 §7.5; WPT css-backgrounds
/// `clip-border-shape-table-part-background`).
#[derive(Clone, Debug, Default)]
pub(crate) struct TableBackgroundCell {
    pub(crate) rect: Rect,
    pub(crate) shape: Option<Box<TableCellShape>>,
}

/// A shaped cell's `border-shape` and the boxes it resolves against, all
/// relative to the table part's border box.
#[derive(Clone, Debug)]
pub(crate) struct TableCellShape {
    pub(crate) shape: std::sync::Arc<crate::css::border_shape::BorderShape>,
    pub(crate) margin: Rect,
    pub(crate) padding: Rect,
    pub(crate) content: Rect,
    pub(crate) font_px: f32,
}

/// Rarely present layout results (see `LayoutBox::rare_geometry`).
#[derive(Clone, Debug, Default)]
pub(crate) struct RareGeometry {
    /// A fieldset's block-start space, max(border, rendered legend): paint
    /// centres the top border in it.
    pub(crate) fieldset_legend_space: f32,
    /// An SVG `<text>`'s box in its user space (x, baseline − ascent, advance,
    /// ascent + descent), for `getBoundingClientRect`.
    pub(crate) svg_text_box: Option<Rect>,
    /// A table caption's relative offset: the table wrapper's client rect
    /// keeps the caption at its unshifted position.
    pub(crate) caption_relative_offset: (f32, f32),
    /// A failed `<img>` showing its alt text lays out with an adjusted style
    /// (see `adjust_alt_text_image_style`): (cascaded, adjusted).
    pub(crate) alt_text_styles: Option<(std::sync::Arc<crate::types::ComputedStyle>,
        std::sync::Arc<crate::types::ComputedStyle>)>,
    /// An `offset-path` box's containing block boxes, relative to its own
    /// border box, and that block's style (motion-1 §offset-path reference
    /// box; a `<coord-box>` path follows its radii and corner shapes).
    pub(crate) offset_reference: Option<Box<crate::types::motion::OffsetReference>>,
    /// The `inline_runs` entry laid out with the `::first-letter` style.
    pub(crate) first_letter_run: Option<usize>,
    /// Flat offsets where atomic boxes or expanded word separators interrupt
    /// whitespace collapsing, and where a retained run cannot rejoin in paint.
    pub(crate) collapse_barriers: Vec<usize>,
    /// css-overflow-4 §5.1: for a block whose `text-overflow` has a marker,
    /// the end edge (right in `ltr`, left in `rtl`) of each line box that a
    /// float shortened, from the content box's left edge (so it moves with
    /// the box): (line index, edge). Layout
    /// writes the band it broke the line in; paint marks that end.
    pub(crate) line_end_edges: Vec<(u32, f32)>,
    /// A `::first-letter` style an ancestor block handed to this block's
    /// first letter (css-pseudo-4 §2.4), for paint.
    pub(crate) propagated_first_letter: Option<std::sync::Arc<crate::types::ComputedStyle>>,
    /// A `::first-line` style an ancestor block handed to this block's first
    /// line (css-pseudo-4 §3.1), for paint.
    pub(crate) propagated_first_line: Option<std::sync::Arc<crate::types::ComputedStyle>>,
    /// The `::first-line` background color and its font's ascent and
    /// descent: the content area it paints around the first line.
    pub(crate) first_line_background: Option<(crate::types::Color, f32, f32)>,
    /// Used per-side clip-margin lengths (top, right, bottom, left) when the
    /// `overflow-clip-margin-*` sides differ; the uniform case uses
    /// `LayoutBox::resolved_overflow_clip_margin`.
    pub(crate) overflow_clip_margin_sides: Option<[f32; 4]>,
    /// A table cell spanning a collapsed row or column: its contents, laid
    /// out at the visible-track size, are clipped to its border box
    /// (css-tables-3 §visibility-collapse-cell-rendering).
    pub(crate) collapsed_track_clip: bool,
    /// Paged table section copies paint again above a continuous row spill.
    pub(crate) table_repeats_above_spill: bool,
    /// Measured flex row for each direct child in paged horizontal layout.
    page_flex_rows: Box<[Option<PageFlexRow>]>,
    /// An ancestor's `text-box-trim` edited this box's lines or height after
    /// its layout (`layout::text_box_trim`). Its next layout clears it and
    /// skips the resolved-geometry reuse once, so removing the trim restores
    /// the untrimmed geometry. Rare, so it stays off the hot struct.
    pub(crate) lines_trimmed: bool,
    /// `Constraints::orthogonal_inline_limit` of the last layout. Only
    /// orthogonal-flow boxes carry one, so it stays off the hot struct.
    pub(crate) last_orthogonal_inline_limit: Option<f32>,
    /// Incoming physical scrollport caps used by the most recent layout.
    pub(crate) last_orthogonal_scrollport_limits: OrthogonalScrollportLimits,
    /// An inline box laid out as a wrapper around block-level boxes: the
    /// `direction` of its nearest block container ancestor, which is the
    /// containing block of those blocks (CSS 2.1 §10.1, §10.3.3; WPT CSS2
    /// `block-in-inline-margins-001b/002b`). The same byte also tracks
    /// physical column overflow for this inline wrapper.
    inline_wrapper_flags: u8,
    /// A table row, row group, column or column group: the border boxes of
    /// the cells its background shows through, relative to its own border
    /// box origin (css-tables-3 §drawing-backgrounds; it paints in those
    /// cells only, not in the border spacing between them).
    pub(crate) table_background_cells: Vec<TableBackgroundCell>,
    /// A 2D-transformed box split by a column flow whose out-of-flow
    /// descendants reach columns it has no fragment in: its fragments
    /// (`box_fragments`, or its border box when whole), then one per such
    /// column spanning the descendants' part there, whose reference box is
    /// empty at its top (css-break-3 §5; `renderer::fragment_transform`).
    /// Paint and hit testing read it; client rects do not (Chrome 157).
    pub(crate) transform_fragments: Vec<Rect>,
    /// A grid container's used tracks (columns, rows) for the resolved
    /// value of `grid-template-columns`/`-rows` (css-grid-1 §7.2.6).
    pub(crate) grid_tracks: Option<Box<[GridResolvedAxis; 2]>>,
    /// A horizontal grid container's first and last baselines (css-grid-1
    /// §10.10, css-align-3 §9.1), relative to its border-box top so moving
    /// the box keeps them (`layout::grid::grid_container_baseline`); `None`
    /// for one that is only synthesized.
    pub(crate) grid_baselines: Option<[Option<f32>; 2]>,
    /// A grid container's grid area: the bounds of its tracks, relative to
    /// its border-box origin so moving the box keeps it. Part of its
    /// scrollable overflow (css-overflow-3 §2.2, css-grid-2 §6.2: an empty
    /// `overflow: auto` grid with a 150px row in a 100px box scrolls; WPT
    /// `grid-lanes-overflowing-container-007…010`).
    pub(crate) grid_area: Option<Rect>,
    /// Painted grid or flex gutters relative to the content origin, in column/row order.
    pub(crate) gap_rules: Option<Box<GapRuleGeometry>>,
    /// css-ruby-1 §3.4.2: an annotation whose pair breaks across lines paints
    /// one slice per piece: [start, end) of its box from its margin-box left,
    /// and the (dx, dy) that slice is painted offset by.
    pub(crate) ruby_slices: Vec<[f32; 4]>,
    /// A flex item's used `auto` margins (top, right, bottom, left) after
    /// flex alignment distributed free space into them (css-flexbox-1 §8.1),
    /// for `getComputedStyle`; layout keeps them out of `resolved_margin_*`.
    pub(crate) flex_auto_margins: Option<[f32; 4]>,
    /// A float inside a `line-clamp` container is clipped below that
    /// container's block-end content edge (css-overflow-4 §5.4.1): the clip
    /// edge's offset from this float's margin-box top, so it survives shifts.
    pub(crate) clamp_float_clip: Option<f32>,
    /// This box's `line-clamp` flagged a block descendant's line for the
    /// clamp ellipsis; the flag is cleared before the next clamp pass.
    pub(crate) clamped_descendant_line: bool,
    /// This box set `clamp_float_clip` on its floats; cleared with them.
    pub(crate) clamp_float_clip_owner: bool,
    /// How much an ancestor's clamp point shortened this box (css-overflow-4
    /// §5.4.1: its automatic height ignores content after the point), and the
    /// border-box height it was left with: restored before the ancestor lays
    /// out again unless this box was laid out since.
    pub(crate) clamp_shrink: Option<(f32, f32)>,
    /// The content-box size held through an element transition's update callback.
    pub(crate) scoped_view_transition_intrinsic_size: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageFlexRow {
    pub(crate) index: usize,
    pub(crate) top: f32,
    pub(crate) bottom: f32,
}

/// One axis of a laid-out grid container, as `getComputedStyle` reports it
/// (css-grid-1 §7.2.6, css-grid-2 §7.2.6): every track, implicit ones and
/// collapsed `auto-fit` ones (0px) included, with the names of each line.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GridResolvedAxis {
    /// A subgridded axis serializes `subgrid` and one name list per line.
    pub(crate) subgrid: bool,
    /// Used track sizes in px; empty for an axis without tracks (`none`).
    pub(crate) sizes: Vec<f32>,
    /// The names of each line (`sizes.len() + 1` lists for tracks).
    pub(crate) names: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GapRuleGeometry {
    pub(crate) rects: [Vec<GapRuleSegment>; 2],
    pub(crate) counts: [usize; 2],
    pub(crate) widths: [f32; 2],
    pub(crate) columns_horizontal: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GapRuleSegment {
    pub(crate) rect: Rect,
    /// All visible segments of one gutter share this index in placement order.
    pub(crate) index: usize,
}

const INLINE_WRAPPER_CB_HAS_DIRECTION: u8 = 1;
const INLINE_WRAPPER_CB_IS_RTL: u8 = 2;
const INLINE_WRAPPER_CB_DIRECTION: u8 = INLINE_WRAPPER_CB_HAS_DIRECTION | INLINE_WRAPPER_CB_IS_RTL;
const INLINE_WRAPPER_COLUMN_FRAGMENTS: u8 = 4;

impl LayoutBox {
    /// Mark lines an ancestor's `text-box-trim` edited (see `RareGeometry::lines_trimmed`).
    pub(crate) fn mark_lines_trimmed(&mut self) {
        self.rare_geometry.get_or_insert_with(Default::default).lines_trimmed = true;
    }

    /// Read and clear `RareGeometry::lines_trimmed`.
    pub(crate) fn take_lines_trimmed(&mut self) -> bool {
        self.rare_geometry.as_mut().is_some_and(|rare| std::mem::take(&mut rare.lines_trimmed))
    }

    pub(crate) fn ruby_slices(&self) -> &[[f32; 4]] {
        self.rare_geometry.as_ref().map_or(&[], |rare| rare.ruby_slices.as_slice())
    }

    pub(crate) fn push_ruby_slice(&mut self, slice: [f32; 4]) {
        self.rare_geometry.get_or_insert_with(Default::default).ruby_slices.push(slice);
    }

    pub(crate) fn clear_ruby_slices(&mut self) {
        if let Some(rare) = self.rare_geometry.as_mut() { rare.ruby_slices.clear(); }
    }

    pub(crate) fn flex_auto_margins(&self) -> Option<[f32; 4]> {
        self.rare_geometry.as_ref().and_then(|rare| rare.flex_auto_margins)
    }

    pub(crate) fn set_flex_auto_margins(&mut self, margins: Option<[f32; 4]>) {
        if margins.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).flex_auto_margins = margins;
        }
    }

    pub(crate) fn page_flex_rows(&self) -> &[Option<PageFlexRow>] {
        self.rare_geometry.as_ref().map_or(&[], |rare| rare.page_flex_rows.as_ref())
    }

    pub(crate) fn set_page_flex_rows(&mut self, rows: Vec<Option<PageFlexRow>>) {
        if !rows.is_empty() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).page_flex_rows = rows.into_boxed_slice();
        }
    }

    pub(crate) fn transform_fragments(&self) -> &[Rect] {
        self.rare_geometry.as_ref().map_or(&[], |rare| rare.transform_fragments.as_slice())
    }

    pub(crate) fn set_transform_fragments(&mut self, fragments: Vec<Rect>) {
        if !fragments.is_empty() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).transform_fragments = fragments;
        }
    }

    pub(crate) fn clear_transform_fragments(&mut self) {
        if let Some(rare) = self.rare_geometry.as_mut() { rare.transform_fragments.clear(); }
    }

    #[inline]
    pub(crate) fn shift_transform_fragments(&mut self, dx: f32, dy: f32) {
        if let Some(rare) = self.rare_geometry.as_mut() {
            for rect in &mut rare.transform_fragments { rect.x += dx; rect.y += dy; }
        }
    }

    pub(crate) fn table_background_cells(&self) -> &[TableBackgroundCell] {
        self.rare_geometry.as_ref().map_or(&[], |rare| rare.table_background_cells.as_slice())
    }

    pub(crate) fn set_table_background_cells(&mut self, cells: Vec<TableBackgroundCell>) {
        if !cells.is_empty() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).table_background_cells = cells;
        }
    }

    pub(crate) fn collapsed_track_clip(&self) -> bool {
        self.rare_geometry.as_ref().is_some_and(|rare| rare.collapsed_track_clip)
    }

    pub(crate) fn set_collapsed_track_clip(&mut self, clip: bool) {
        if clip || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).collapsed_track_clip = clip;
        }
    }

    pub(crate) fn fieldset_legend_space(&self) -> f32 {
        self.rare_geometry.as_ref().map_or(0.0, |rare| rare.fieldset_legend_space)
    }

    pub(crate) fn set_fieldset_legend_space(&mut self, space: f32) {
        if space != 0.0 || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).fieldset_legend_space = space;
        }
    }

    pub(crate) fn svg_text_box(&self) -> Option<Rect> {
        self.rare_geometry.as_ref().and_then(|rare| rare.svg_text_box)
    }

    pub(crate) fn caption_relative_offset(&self) -> (f32, f32) {
        self.rare_geometry.as_ref().map_or((0.0, 0.0), |rare| rare.caption_relative_offset)
    }

    pub(crate) fn set_caption_relative_offset(&mut self, offset: (f32, f32)) {
        if offset != (0.0, 0.0) || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).caption_relative_offset = offset;
        }
    }

    pub(crate) fn first_letter_run(&self) -> Option<usize> {
        self.rare_geometry.as_ref().and_then(|rare| rare.first_letter_run)
    }

    pub(crate) fn propagated_first_line(&self) -> Option<&std::sync::Arc<crate::types::ComputedStyle>> {
        self.rare_geometry.as_ref().and_then(|rare| rare.propagated_first_line.as_ref())
    }

    pub(crate) fn set_propagated_first_line(&mut self, style: Option<std::sync::Arc<crate::types::ComputedStyle>>) {
        if style.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).propagated_first_line = style;
        }
    }

    pub(crate) fn first_line_background(&self) -> Option<(crate::types::Color, f32, f32)> {
        self.rare_geometry.as_ref().and_then(|rare| rare.first_line_background)
    }

    pub(crate) fn set_first_line_background(&mut self, background: Option<(crate::types::Color, f32, f32)>) {
        if background.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).first_line_background = background;
        }
    }

    pub(crate) fn collapse_barriers(&self) -> &[usize] {
        self.rare_geometry.as_ref().map_or(&[], |rare| rare.collapse_barriers.as_slice())
    }

    pub(crate) fn line_end_edge(&self, line: usize) -> Option<f32> {
        let edges = self.rare_geometry.as_ref()?.line_end_edges.as_slice();
        edges.binary_search_by_key(&(line as u32), |&(index, _)| index).ok().map(|at| edges[at].1)
    }

    pub(crate) fn set_line_end_edges(&mut self, edges: Vec<(u32, f32)>) {
        if !edges.is_empty() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).line_end_edges = edges;
        }
    }

    pub(crate) fn set_collapse_barriers(&mut self, barriers: Vec<usize>) {
        if !barriers.is_empty() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).collapse_barriers = barriers;
        }
    }

    pub(crate) fn set_first_letter_run(&mut self, run: Option<usize>) {
        if run.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).first_letter_run = run;
        }
    }

    pub(crate) fn propagated_first_letter(&self) -> Option<&std::sync::Arc<crate::types::ComputedStyle>> {
        self.rare_geometry.as_ref().and_then(|rare| rare.propagated_first_letter.as_ref())
    }

    pub(crate) fn set_propagated_first_letter(&mut self, style: Option<std::sync::Arc<crate::types::ComputedStyle>>) {
        if style.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).propagated_first_letter = style;
        }
    }

    pub(crate) fn overflow_clip_margin_sides(&self) -> Option<[f32; 4]> {
        self.rare_geometry.as_ref().and_then(|rare| rare.overflow_clip_margin_sides)
    }

    pub(crate) fn set_overflow_clip_margin_sides(&mut self, sides: Option<[f32; 4]>) {
        if sides.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).overflow_clip_margin_sides = sides;
        }
    }

    pub(crate) fn last_orthogonal_inline_limit(&self) -> Option<f32> {
        self.rare_geometry.as_ref().and_then(|rare| rare.last_orthogonal_inline_limit)
    }

    pub(crate) fn last_orthogonal_scrollport_limits(&self) -> OrthogonalScrollportLimits {
        self.rare_geometry.as_ref().map_or_else(OrthogonalScrollportLimits::default,
            |rare| rare.last_orthogonal_scrollport_limits)
    }

    pub(crate) fn table_repeats_above_spill(&self) -> bool {
        self.rare_geometry.as_ref().is_some_and(|rare| rare.table_repeats_above_spill)
    }

    pub(crate) fn set_table_repeats_above_spill(&mut self, repeats: bool) {
        if repeats || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).table_repeats_above_spill = repeats;
        }
    }

    /// See `RareGeometry::clamped_descendant_line`.
    pub(crate) fn clamped_descendant_line(&self) -> bool {
        self.rare_geometry.as_ref().is_some_and(|rare| rare.clamped_descendant_line)
    }

    pub(crate) fn set_clamped_descendant_line(&mut self, flagged: bool) {
        if flagged || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).clamped_descendant_line = flagged;
        }
    }

    /// See `RareGeometry::clamp_float_clip`.
    pub(crate) fn clamp_float_clip(&self) -> Option<f32> {
        self.rare_geometry.as_ref().and_then(|rare| rare.clamp_float_clip)
    }

    pub(crate) fn set_clamp_float_clip(&mut self, clip: Option<f32>) {
        if clip.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).clamp_float_clip = clip;
        }
    }

    /// See `RareGeometry::clamp_float_clip_owner`.
    pub(crate) fn clamp_float_clip_owner(&self) -> bool {
        self.rare_geometry.as_ref().is_some_and(|rare| rare.clamp_float_clip_owner)
    }

    pub(crate) fn set_clamp_float_clip_owner(&mut self, owner: bool) {
        if owner || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).clamp_float_clip_owner = owner;
        }
    }

    /// See `RareGeometry::clamp_shrink`.
    pub(crate) fn clamp_shrink(&self) -> Option<(f32, f32)> {
        self.rare_geometry.as_ref().and_then(|rare| rare.clamp_shrink)
    }

    pub(crate) fn set_clamp_shrink(&mut self, shrink: Option<(f32, f32)>) {
        if shrink.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).clamp_shrink = shrink;
        }
    }

    pub(crate) fn wrapper_cb_rtl(&self) -> Option<bool> {
        let flags = self.rare_geometry.as_ref()?.inline_wrapper_flags;
        (flags & INLINE_WRAPPER_CB_HAS_DIRECTION != 0).then_some(flags & INLINE_WRAPPER_CB_IS_RTL != 0)
    }

    /// Records the wrapper's containing-block direction and reports whether it changed.
    pub(crate) fn set_wrapper_cb_rtl(&mut self, rtl: Option<bool>) -> bool {
        if self.wrapper_cb_rtl() == rtl { return false; }
        let flags = &mut self.rare_geometry.get_or_insert_with(Default::default).inline_wrapper_flags;
        let direction = match rtl {
            None => 0,
            Some(false) => INLINE_WRAPPER_CB_HAS_DIRECTION,
            Some(true) => INLINE_WRAPPER_CB_DIRECTION,
        };
        *flags = (*flags & !INLINE_WRAPPER_CB_DIRECTION) | direction;
        true
    }

    pub(crate) fn inline_wrapper_has_column_fragments(&self) -> bool {
        self.rare_geometry.as_ref().is_some_and(|rare| rare.inline_wrapper_flags & INLINE_WRAPPER_COLUMN_FRAGMENTS != 0)
    }

    pub(crate) fn publish_inline_wrapper_column_height(&mut self, height: f32) {
        self.rare_geometry.get_or_insert_with(Default::default).inline_wrapper_flags |= INLINE_WRAPPER_COLUMN_FRAGMENTS;
        self.scroll_height = height;
    }

    pub(crate) fn clear_inline_wrapper_column_fragments(&mut self) {
        if let Some(rare) = self.rare_geometry.as_mut() {
            rare.inline_wrapper_flags &= !INLINE_WRAPPER_COLUMN_FRAGMENTS;
        }
    }

    pub(crate) fn set_last_orthogonal_inline_limit(&mut self, limit: Option<f32>) {
        if limit.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).last_orthogonal_inline_limit = limit;
        }
    }

    pub(crate) fn set_last_orthogonal_scrollport_limits(&mut self, limits: OrthogonalScrollportLimits) {
        if limits != OrthogonalScrollportLimits::default() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).last_orthogonal_scrollport_limits = limits;
        }
    }

    pub(crate) fn set_svg_text_box(&mut self, text_box: Option<Rect>) {
        if text_box.is_some() || self.rare_geometry.is_some() {
            self.rare_geometry.get_or_insert_with(Default::default).svg_text_box = text_box;
        }
    }
}

impl LayoutBox {
    const HTML_IMAGE_ALT_FLOW: u8 = 1;
    const REPLACED_COMPONENT: u8 = 2;

    /// HTML rendering-mode decision, prepared before intrinsic/inline layout.
    pub(crate) fn html_image_alt_flow(&self) -> bool { self.replaced_flags & Self::HTML_IMAGE_ALT_FLOW != 0 }

    pub(crate) fn set_html_image_alt_flow(&mut self, on: bool) { self.set_replaced_flag(Self::HTML_IMAGE_ALT_FLOW, on) }

    /// The tag names a registered component, which `layout_box` sizes as a
    /// replaced element: a `display:inline` one is an atomic inline. Copied
    /// from the engine's registry by the layout-entry walk, like the image
    /// rendering mode, so engine-free readers (flat text, caret, vertical
    /// flows) agree with layout. Valid only after a layout; before the first
    /// one every reader sees `false`.
    pub(crate) fn replaced_component(&self) -> bool { self.replaced_flags & Self::REPLACED_COMPONENT != 0 }

    pub(crate) fn set_replaced_component(&mut self, on: bool) { self.set_replaced_flag(Self::REPLACED_COMPONENT, on) }

    fn set_replaced_flag(&mut self, flag: u8, on: bool) {
        if on { self.replaced_flags |= flag } else { self.replaced_flags &= !flag }
    }
}

/// Layout-only data for a box. Separated from DOM data so that each pipeline
/// stage owns its own data and can retain multiple layout views from one DOM.
#[derive(Clone, Debug)]
pub struct LayoutBox {
    /// View-owned document-element identity, not an HTML tag-name heuristic.
    pub(crate) is_document_element: bool,
    /// The body whose `overflow` propagates to the viewport (CSS 2.1 §11.1.1,
    /// css-overflow-3 §3.3): its used overflow is `visible`, so the value
    /// creates no formatting context or scroll container on the body.
    pub(crate) overflow_to_viewport: bool,
    /// Replaced-element decisions the layout-entry walk (`propagate_dirty_in`)
    /// prepares before intrinsic/inline layout, packed in one byte (the
    /// `LayoutBox` size is pinned): the HTML image rendering mode
    /// (`html_image_alt_flow`) and whether the tag names a registered
    /// component (`replaced_component`). Read through the accessors below.
    pub(crate) replaced_flags: u8,
    /// An inline box in a vertical flow: its inline-start/end edges are its
    /// physical top/bottom, so fragments slice there instead of left/right.
    pub(crate) vertical_inline_edges: bool,
    /// With `vertical_inline_edges`: the line's logical left is the physical
    /// bottom (`sideways-lr`), so fragments slice the other way round.
    pub(crate) vertical_inline_edges_flipped: bool,
    /// Set by image classification for an `<img>` in a standards-mode document.
    pub(crate) image_in_standards_mode: bool,
    /// Fixed positioning is local to a transform/filter/containment ancestor.
    pub(crate) fixed_captured: bool,
    /// Geometry only a few boxes carry, kept behind one pointer.
    pub(crate) rare_geometry: Option<Box<RareGeometry>>,
    // Box model geometry (set by layout pass)
    pub content_rect: Rect,
    pub padding_rect: Rect,
    pub border_rect: Rect,
    pub margin_rect: Rect,
    pub baseline: f32,
    /// Shared used-length bases for native text paint, extents and input geometry.
    pub(crate) control_length_context: Option<Box<ControlLengthContext>>,
    pub multicol: Option<Box<MulticolGeometry>>,

    // Cached line breaks for inline content
    pub line_cache: Vec<LayoutLine>,
    /// In-flow content after an ancestor's `line-clamp` clamp point
    /// (css-overflow-4 `continue: collapse`): laid out but not painted.
    /// Set and cleared with the ancestor's descendant clamp flags.
    pub(crate) clamp_hidden: bool,
    /// css-ruby-1 §2.5 autohide: an annotation whose text equals its paired
    /// base's takes no space and is not painted, but still pairs.
    pub(crate) ruby_autohidden: bool,
    pub(crate) inline_input_key: u64,
    /// Generated box fragments: inline content fragments or a table grid's
    /// border box, distinct from its anonymous wrapper and caption children.
    ///
    /// `inline_fragment_border_rect` adds each fragment's physical edge
    /// padding/borders for paint and CSSOM. Inline layout
    /// records inline boundaries here; table layout records its grid directly.
    /// Ordinary unfragmented boxes leave this storage empty.
    pub box_fragments: Vec<Rect>,
    pub(crate) client_rect_publication: Option<Box<InlineClientRectPublication>>,

    // Derived inline runs, or unmeasured editing/Markdown seeds before layout.
    pub inline_runs: Vec<InlineRun>,
    /// Authored input must not be confused with retained, measured CSS output.
    pub(crate) authored_inline_runs: Option<std::sync::Arc<[InlineRun]>>,

    // Collapsed margin pass-through (set by block layout)
    pub collapsed_margin_top: f32,
    pub collapsed_margin_bottom: f32,
    /// Signed extrema are needed only when a group contains both signs.
    /// The public scalar margins remain projections, not regrouping inputs.
    collapsed_margin_groups: Option<Box<[CollapsedMarginGroup; 2]>>,

    // Scroll extent (set by layout)
    pub scroll_height: f32,
    pub scroll_width: f32,
    pub scroll_top: f32,
    pub scroll_left: f32,

    /// Static x position for absolutely positioned elements (set during parent layout).
    pub abs_static_x: Option<f32>,
    /// Inline RTL cursors store the right margin edge, not a physical left edge.
    pub(crate) abs_static_x_is_right_edge: bool,
    /// Static y position for absolutely positioned elements (set during parent layout).
    pub abs_static_y: Option<f32>,

    // Dirty flags for incremental layout
    pub layout_dirty: bool,
    /// Intrinsic sizes need recomputation (propagates up to auto-width parents).
    pub intrinsic_dirty: bool,
    /// Paint-only change (color/background) — skip layout, just repaint.
    pub paint_dirty: bool,
    /// `shift_rects` moved this box while an absolutely positioned or fixed
    /// descendant kept its place, so its retained scroll extents (relative
    /// to its own origin) are stale; the root pass rebuilds them.
    pub(crate) extents_stale: bool,
    /// This box belongs to skipped native disclosure content, not the summary.
    /// Kept outside ComputedStyle so author CSSOM values are not overwritten.
    pub(crate) disclosure_content_skipped: bool,
    /// The box parent (through `display: contents`) has used `transform-style:
    /// preserve-3d`, so this box participates in its 3D rendering context
    /// (css-transforms-2 §4.1.2). Set by `prepare_disclosure_content`.
    pub(crate) participates_in_3d_context: bool,
    /// This anonymous block is the `::details-content` slot box of its
    /// `details` parent (css-pseudo-4 §6), built by `prepare_disclosure_content`.
    pub(crate) details_content_box: bool,
    /// A `content-visibility:auto` box is relevant to the user, so its
    /// contents are laid out and painted. Starts false: unchecked auto
    /// boxes skip until layout determines their relevance.
    pub(crate) content_visibility_relevant: bool,
    /// Some layout of this box resolved a length against the viewport. A
    /// resize relays out such boxes; the others follow their constraints.
    pub(crate) viewport_read: bool,
    /// The last block layout of this box ran beside floats of its parent's
    /// formatting context, so its lines may be shortened: it cannot be reused
    /// as clean once those floats are gone (WPT `display-change-001`).
    /// `layout::text_box_trim` also sets it, with `mark_lines_trimmed`, on the
    /// descendants an ancestor's trim edited, so their parent lays them out
    /// again instead of reusing them.
    pub(crate) laid_out_beside_floats: bool,
    /// The last block layout gave this box clearance (CSS 2.1 §9.5.2): its
    /// border edge was moved below a float it clears. Clearance, not `clear`
    /// itself, keeps its margins from collapsing through (§8.3.1).
    pub(crate) has_clearance: bool,
    pub last_containing_width: f32,
    pub last_containing_height: Option<f32>,
    pub(crate) last_forced_width: Option<f32>,
    pub(crate) last_forced_height: Option<f32>,
    pub(crate) last_forced_height_indefinite: bool,
    pub(crate) last_independent_formatting_context: bool,
    pub(crate) last_table_cell_measurement: bool,
    pub(crate) last_width_was_auto: bool,
    pub(crate) last_height_was_auto: bool,
    /// Last content-box size measured without size containment, for `contain-intrinsic-size: auto`.
    pub last_uncontained_content_size: Option<Box<(f32, f32)>>,
    /// Floats contributed to an ancestor formatting context by this block.
    /// `u32` (not `usize`) keeps `LayoutBox` at its measured size.
    /// Floats of this non-BFC box recorded in its parent's float context
    /// (saturating; a `u16` keeps `has_clearance` inside the 392 bytes).
    pub escaping_float_count: u16,

    // Resolved box-model cache (set by layout, read by parent layout)
    pub resolved_margin_top: f32,
    pub resolved_margin_right: f32,
    pub resolved_margin_bottom: f32,
    pub resolved_margin_left: f32,
    pub resolved_border_top: f32,
    pub resolved_border_right: f32,
    pub resolved_border_bottom: f32,
    pub resolved_border_left: f32,
    pub resolved_pad_top: f32,
    pub resolved_pad_right: f32,
    pub resolved_pad_bottom: f32,
    pub resolved_pad_left: f32,
    pub resolved_content_width: f32,
    /// Used clip-margin length in the layout viewport/query context; NaN before layout.
    pub(crate) resolved_overflow_clip_margin: f32,

    /// Per-segment winners for `border-collapse: collapse`.
    ///
    /// A row- or column-spanning cell can have different winning collapsed
    /// borders along one physical side, so this cannot be represented by the
    /// ordinary four `border-*-style` longhands.
    pub collapsed_border_segments: Vec<CollapsedBorderSegment>,

    /// Cached intrinsic (max-content) width — `NAN` means not yet computed.
    pub cached_intrinsic_w: std::cell::Cell<f32>,
}

impl LayoutBox {
    pub fn inline_flow_geometry(&self) -> Option<&InlineFlowGeometry> {
        self.client_rect_publication.as_deref().and_then(|publication| publication.flow_geometry.as_ref())
    }

    pub(crate) fn set_inline_flow_geometry(&mut self, geometry: Option<InlineFlowGeometry>) {
        if let Some(geometry) = geometry {
            self.client_rect_publication.get_or_insert_with(Default::default).flow_geometry = Some(geometry);
        } else if let Some(publication) = self.client_rect_publication.as_deref_mut() {
            publication.flow_geometry = None;
            if publication.sources.is_none() && publication.edge_owners.is_none() {
                self.client_rect_publication = None;
            }
        }
    }

    pub fn physical_line_rect(&self, line: &LayoutLine) -> Rect {
        let rect = Rect::new(line.x, line.y, line.width, line.height);
        self.inline_flow_geometry().map_or(rect,
            |geometry| geometry.physical_rect(self.content_rect, rect))
    }

    pub fn caret_segment(&self, line: &LayoutLine, inline_x: f32, extent: f32) -> [(f32, f32); 2] {
        let points = [(inline_x, line.y), (inline_x, line.y + extent)];
        self.inline_flow_geometry().map_or(points, |geometry| {
            let rect = Rect::new(line.x, line.y, line.width, line.height);
            points.map(|(x, y)| geometry.physical_point_in_line(self.content_rect, rect, x, y))
        })
    }

    pub(crate) fn collapsed_margin_top_group(&self) -> CollapsedMarginGroup {
        self.collapsed_margin_groups.as_ref().map_or_else(
            || CollapsedMarginGroup::from_margin(self.collapsed_margin_top), |groups| groups[0])
    }

    pub(crate) fn collapsed_margin_bottom_group(&self) -> CollapsedMarginGroup {
        self.collapsed_margin_groups.as_ref().map_or_else(
            || CollapsedMarginGroup::from_margin(self.collapsed_margin_bottom), |groups| groups[1])
    }

    pub(crate) fn set_collapsed_margin_groups(&mut self, top: CollapsedMarginGroup, bottom: CollapsedMarginGroup) {
        self.collapsed_margin_top = top.value();
        self.collapsed_margin_bottom = bottom.value();
        if let Some(groups) = &mut self.collapsed_margin_groups {
            **groups = [top, bottom];
        } else if top.mixed() || bottom.mixed() {
            self.collapsed_margin_groups = Some(Box::new([top, bottom]));
        }
    }

    pub(crate) fn set_collapsed_margins(&mut self, top: f32, bottom: f32) {
        self.set_collapsed_margin_groups(CollapsedMarginGroup::from_margin(top),
            CollapsedMarginGroup::from_margin(bottom));
    }

    pub(crate) fn collapsed_margin_groups_are_empty(&self) -> bool {
        self.collapsed_margin_top_group() == CollapsedMarginGroup::default()
            && self.collapsed_margin_bottom_group() == CollapsedMarginGroup::default()
    }

    /// Content, padding and border boxes of the generated principal box.
    /// Captioned tables retain their wrapper separately for normal flow.
    pub(crate) fn principal_box_rects(&self, display: Display) -> (Rect, Rect, Rect) {
        let Some(&border) = self.box_fragments.first().filter(|_| matches!(display, Display::Table | Display::InlineTable)) else {
            return (self.content_rect, self.padding_rect, self.border_rect);
        };
        let inset = |rect: Rect, top: f32, right: f32, bottom: f32, left: f32| {
            Rect::new(rect.x + left, rect.y + top,
                (rect.w - left - right).max(0.0), (rect.h - top - bottom).max(0.0))
        };
        let padding = inset(border, self.resolved_border_top, self.resolved_border_right,
            self.resolved_border_bottom, self.resolved_border_left);
        let content = inset(padding, self.resolved_pad_top, self.resolved_pad_right,
            self.resolved_pad_bottom, self.resolved_pad_left);
        (content, padding, border)
    }

    pub(crate) fn inline_fragment_edges(&self, index: usize, rtl: bool) -> (bool, bool) {
        if let Some((left, right)) = self.client_rect_publication.as_ref().and_then(|publication| publication.edge_owners) {
            return (index == left, index == right);
        }
        if rtl {
            (index + 1 == self.box_fragments.len(), index == 0)
        } else {
            (index == 0, index + 1 == self.box_fragments.len())
        }
    }

    pub(crate) fn inline_fragment_border_rect(
        &self,
        fragment: Rect,
        index: usize,
        rtl: bool,
    ) -> Rect {
        let (left_edge, right_edge) = self.inline_fragment_edges(index, rtl);
        self.inline_fragment_border_rect_with_edges(fragment, left_edge, right_edge)
    }

    /// A vertical inline fragment's (top, bottom) edge flags from its
    /// logical (left, right) ones: the line's logical left is the top,
    /// except in `sideways-lr` where it is the bottom
    /// (`vertical_inline_edges_flipped`; WPT css-writing-modes
    /// `border-slice-001`).
    pub(crate) fn vertical_fragment_edges(&self, left_edge: bool, right_edge: bool) -> (bool, bool) {
        if self.vertical_inline_edges_flipped { (right_edge, left_edge) } else { (left_edge, right_edge) }
    }

    /// The margin, border, padding and content boxes of an inline's first
    /// box fragment (`box_fragments[0]`), each side present only where the
    /// fragment has that edge (`box-decoration-break: slice`), or `None`
    /// when the box is not split.
    pub(crate) fn first_inline_fragment_boxes(&self, rtl: bool) -> Option<[Rect; 4]> {
        let content = *self.box_fragments.first()?;
        let (left_edge, right_edge) = self.inline_fragment_edges(0, rtl);
        let (left_on, right_on, top_on, bottom_on) = if self.vertical_inline_edges {
            let (top, bottom) = self.vertical_fragment_edges(left_edge, right_edge);
            (true, true, top, bottom)
        } else { (left_edge, right_edge, true, true) };
        let grow = |rect: Rect, [left, right, top, bottom]: [f32; 4]| {
            let (left, right) = (if left_on { left } else { 0.0 }, if right_on { right } else { 0.0 });
            let (top, bottom) = (if top_on { top } else { 0.0 }, if bottom_on { bottom } else { 0.0 });
            Rect::new(rect.x - left, rect.y - top, rect.w + left + right, rect.h + top + bottom)
        };
        let padding = grow(content, [self.resolved_pad_left, self.resolved_pad_right,
            self.resolved_pad_top, self.resolved_pad_bottom]);
        let border = grow(padding, [self.resolved_border_left, self.resolved_border_right,
            self.resolved_border_top, self.resolved_border_bottom]);
        let margin = grow(border, [self.resolved_margin_left, self.resolved_margin_right,
            self.resolved_margin_top, self.resolved_margin_bottom]);
        Some([margin, border, padding, content])
    }

    pub(crate) fn inline_fragment_border_rect_with_edges(
        &self, fragment: Rect, left_edge: bool, right_edge: bool,
    ) -> Rect {
        // `left_edge`/`right_edge` are the inline-start/end edges.
        let (left_on, right_on, top_on, bottom_on) = if self.vertical_inline_edges {
            let (top, bottom) = self.vertical_fragment_edges(left_edge, right_edge);
            (true, true, top, bottom)
        } else { (left_edge, right_edge, true, true) };
        let left = if left_on {
            self.resolved_pad_left + self.resolved_border_left
        } else {
            0.0
        };
        let right = if right_on {
            self.resolved_pad_right + self.resolved_border_right
        } else {
            0.0
        };
        let top = if top_on { self.resolved_pad_top + self.resolved_border_top } else { 0.0 };
        let bottom = if bottom_on { self.resolved_pad_bottom + self.resolved_border_bottom } else { 0.0 };
        Rect::new(
            fragment.x - left,
            fragment.y - top,
            fragment.w + left + right,
            fragment.h + top + bottom,
        )
    }
}

impl Default for LayoutBox {
    fn default() -> Self {
        Self {
            is_document_element: false,
            overflow_to_viewport: false,
            replaced_flags: 0,
            vertical_inline_edges: false,
            vertical_inline_edges_flipped: false,
            image_in_standards_mode: false,
            fixed_captured: false,
            rare_geometry: None,
            content_rect: Rect::default(),
            padding_rect: Rect::default(),
            border_rect: Rect::default(),
            margin_rect: Rect::default(),
            baseline: 0.0,
            line_cache: Vec::new(),
            clamp_hidden: false,
            ruby_autohidden: false,
            inline_input_key: 0,
            box_fragments: Vec::new(),
            client_rect_publication: None,
            inline_runs: Vec::new(),
            authored_inline_runs: None,
            collapsed_margin_top: 0.0,
            collapsed_margin_bottom: 0.0,
            collapsed_margin_groups: None,
            control_length_context: None,
            multicol: None,
            scroll_height: 0.0,
            scroll_width: 0.0,
            scroll_top: 0.0,
            scroll_left: 0.0,
            abs_static_x: None,
            abs_static_x_is_right_edge: false,
            abs_static_y: None,
            layout_dirty: false,
            disclosure_content_skipped: false,
            participates_in_3d_context: false,
            details_content_box: false,
            content_visibility_relevant: false,
            viewport_read: false,
            laid_out_beside_floats: false,
            has_clearance: false,
            intrinsic_dirty: false,
            paint_dirty: false,
            extents_stale: false,
            last_containing_width: 0.0,
            last_containing_height: None,
            last_forced_width: None,
            last_forced_height: None,
            last_forced_height_indefinite: false,
            last_independent_formatting_context: false,
            last_table_cell_measurement: false,
            last_width_was_auto: true,
            last_height_was_auto: true,
            last_uncontained_content_size: None,
            escaping_float_count: 0,
            resolved_margin_top: 0.0,
            resolved_margin_right: 0.0,
            resolved_margin_bottom: 0.0,
            resolved_margin_left: 0.0,
            resolved_border_top: 0.0,
            resolved_border_right: 0.0,
            resolved_border_bottom: 0.0,
            resolved_border_left: 0.0,
            resolved_pad_top: 0.0,
            resolved_pad_right: 0.0,
            resolved_pad_bottom: 0.0,
            resolved_pad_left: 0.0,
            resolved_content_width: 0.0,
            resolved_overflow_clip_margin: f32::NAN,
            collapsed_border_segments: Vec::new(),
            cached_intrinsic_w: std::cell::Cell::new(f32::NAN),
        }
    }
}
