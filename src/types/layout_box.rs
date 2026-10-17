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

/// Layout-only data for a box. Separated from DOM data so that each pipeline
/// stage owns its own data and can retain multiple layout views from one DOM.
#[derive(Clone, Debug)]
pub struct LayoutBox {
    /// View-owned document-element identity, not an HTML tag-name heuristic.
    pub(crate) is_document_element: bool,
    /// HTML rendering-mode decision, prepared before intrinsic/inline layout.
    pub(crate) html_image_alt_flow: bool,
    /// Fixed positioning is local to a transform/filter/containment ancestor.
    pub(crate) fixed_captured: bool,
    // Box model geometry (set by layout pass)
    pub content_rect: Rect,
    pub padding_rect: Rect,
    pub border_rect: Rect,
    pub margin_rect: Rect,
    pub baseline: f32,
    /// Shared used-length bases for native text paint, extents and input geometry.
    pub(crate) control_length_context: Option<Box<ControlLengthContext>>,

    // Cached line breaks for inline content
    pub line_cache: Vec<LayoutLine>,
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
    /// This box belongs to skipped native disclosure content, not the summary.
    /// Kept outside ComputedStyle so author CSSOM values are not overwritten.
    pub(crate) disclosure_content_skipped: bool,
    pub last_containing_width: f32,
    pub last_containing_height: Option<f32>,
    pub(crate) last_forced_width: Option<f32>,
    pub(crate) last_forced_height: Option<f32>,
    pub(crate) last_independent_formatting_context: bool,
    pub(crate) last_table_cell_measurement: bool,
    pub(crate) last_width_was_auto: bool,
    pub(crate) last_height_was_auto: bool,
    /// Last content-box size measured without size containment, for `contain-intrinsic-size: auto`.
    pub last_uncontained_content_size: Option<Box<(f32, f32)>>,
    /// Floats contributed to an ancestor formatting context by this block.
    pub escaping_float_count: usize,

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
        let Some(&border) = self.box_fragments.first().filter(|_| display == Display::Table) else {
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

    pub(crate) fn inline_fragment_border_rect_with_edges(
        &self, fragment: Rect, left_edge: bool, right_edge: bool,
    ) -> Rect {
        let left = if left_edge {
            self.resolved_pad_left + self.resolved_border_left
        } else {
            0.0
        };
        let right = if right_edge {
            self.resolved_pad_right + self.resolved_border_right
        } else {
            0.0
        };
        let top = self.resolved_pad_top + self.resolved_border_top;
        let bottom = self.resolved_pad_bottom + self.resolved_border_bottom;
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
            html_image_alt_flow: false,
            fixed_captured: false,
            content_rect: Rect::default(),
            padding_rect: Rect::default(),
            border_rect: Rect::default(),
            margin_rect: Rect::default(),
            baseline: 0.0,
            line_cache: Vec::new(),
            inline_input_key: 0,
            box_fragments: Vec::new(),
            client_rect_publication: None,
            inline_runs: Vec::new(),
            authored_inline_runs: None,
            collapsed_margin_top: 0.0,
            collapsed_margin_bottom: 0.0,
            collapsed_margin_groups: None,
            control_length_context: None,
            scroll_height: 0.0,
            scroll_width: 0.0,
            scroll_top: 0.0,
            scroll_left: 0.0,
            abs_static_x: None,
            abs_static_x_is_right_edge: false,
            abs_static_y: None,
            layout_dirty: false,
            disclosure_content_skipped: false,
            intrinsic_dirty: false,
            paint_dirty: false,
            last_containing_width: 0.0,
            last_containing_height: None,
            last_forced_width: None,
            last_forced_height: None,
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
