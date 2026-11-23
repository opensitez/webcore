//! SVG 2 §11.4.2 (`inline-size`): an SVG `<text>` with an inline size wraps
//! its content in a content area that wide. The lines are CSS line boxes
//! (css-text-3 line breaking, `line-height`, mixed font sizes): the text is
//! laid out as a block of that width through the ordinary inline engine and
//! the resulting lines are kept, keyed by the `<text>`'s node id, in the
//! root's `SvgDocument::text_lines` side table, which the painter, getBBox
//! and client rects read (`svg_text_box`).
//!
//! Vertical text is laid out horizontally and turned by the painter, as
//! unwrapped vertical text is. A `<text>` without an inline size whose
//! preserved line breaks start new lines (pre-formatted text) takes the
//! same path. Wrapped content can include `<tspan>` and `<a>` elements.
//! In auto-wrapped text only the initial x/y affect absolute position.

use super::*;
use crate::svg::tree::{SvgTextLine, SvgTextLines};

/// Attributes that position characters or adjust lengths, which a wrapped
/// line does not lay out.
const POSITIONING: [&str; 6] = ["x", "y", "dx", "dy", "rotate", "textLength"];

/// The line length pre-formatted text lays out in: no automatic wrap.
const PREFORMATTED_WIDTH: f32 = 1.0e6;

fn has_newline(node: &WebCore) -> bool {
    node.children.iter().any(|child| if child.is_text_node() { child.text.contains('\n') } else { has_newline(child) })
}

fn single_valued(node: &WebCore, name: &str) -> bool {
    node.attributes.get(name).is_none_or(|value| {
        let substituted;
        let value = if crate::css::apply::contains_var_function(value) {
            substituted = crate::css::apply::resolve_var_references(value, &node.style.custom_props);
            substituted.as_str()
        } else {
            value.as_str()
        };
        let groups = crate::css::split_top_level_commas(value);
        groups.len() == 1 && crate::css::syntax::split_component_values(groups[0]).len() <= 1
    })
}

/// Auto-wrapped text ignores relative position, rotation and length
/// adjustment (SVG 2 §§11.2.1–11.2.2).
fn wrappable_content(node: &WebCore, preformatted: bool) -> bool {
    node.children.iter().all(|child| child.is_text_node()
        || (matches!(child.tag.as_str(), "tspan" | "a")
            && (!preformatted || POSITIONING.iter().all(|name| !child.attributes.contains_key(name)))
            && wrappable_content(child, preformatted)))
}

/// Run that supplies the first visible character at the line's inline start.
/// The visual segments are stored left-to-right even for an RTL line.
fn initial_wrapped_run<'a>(line: &LayoutLine, flat: &str, runs: &'a [InlineRun],
    rtl: bool) -> Option<&'a InlineRun> {
    let text = flat.get(line.text_start..line.text_start + line.text_length)?;
    let leading = text.trim_start_matches([' ', '\n']);
    let visible = leading.trim_end_matches([' ', '\n']);
    if visible.is_empty() { return None; }
    let start = line.text_start + text.len() - leading.len();
    let end = start + visible.len();
    let segment_start = |segment: &VisualSegment| {
        let a = start.max(segment.logical_start);
        let b = end.min(segment.logical_start + segment.length);
        if a >= b { return None; }
        let segment_rtl = segment.level & 1 != 0;
        Some(if rtl == segment_rtl { a } else { b - 1 })
    };
    let offset = if rtl { line.visual_segments.iter().rev().find_map(segment_start) }
        else { line.visual_segments.iter().find_map(segment_start) }
        .unwrap_or(start);
    runs.iter().find(|run| run.text_offset <= offset && offset < run.text_offset + run.length)
}

/// The clone laid out as the content area: no ids (the engine's id-keyed
/// state must not see it), inline children, and no SVG-only geometry.
fn detach(node: &mut WebCore) {
    node.node_id = 0;
    // Laid out as HTML: SVG-projected elements have no CSS boxes
    // (`is_projected_svg_descendant`, `is_svg_foreign_content_tag`).
    node.svg_tree_path = None;
    if !node.is_text_node() { node.tag = if node.tag == "text" { "div" } else { "span" }.into(); }
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.box_.position = Position::Static;
    style.box_.float = Float::None;
    style.text.writing_mode = WritingMode::HorizontalTB;
    for child in &mut node.children {
        if !child.is_text_node() {
            let style = std::sync::Arc::make_mut(&mut child.style);
            style.box_.display = Display::Inline;
        }
        detach(child);
    }
}

/// The DOM node id of the element owning the flat-text run at `path` under
/// `text` (the deepest element on it; the `<text>` itself for direct text).
fn run_owner(text: &WebCore, path: &[usize]) -> u32 {
    let mut owner = text.node_id;
    let mut node = text;
    for &index in path {
        let Some(child) = node.children.get(index) else { break };
        if child.is_text_node() { break; }
        owner = child.node_id;
        node = child;
    }
    owner
}

impl LayoutEngine {
    /// The nearest SVG viewport in user units, as used by the painter.
    /// Without a viewBox, nested SVGs use XML width and height
    /// against the parent viewport (SVG 2 §§7.8, 8.8–8.9).
    #[inline(never)]
    pub(super) fn svg_nested_text_viewport(&self, node: &WebCore, font_px: f32, outer: (f32, f32))
        -> (f32, f32) {
        if let Some(view_box) = crate::svg::geometry::parse_view_box(
            node.attributes.get("viewBox").map(String::as_str))
        {
            return (view_box.width, view_box.height);
        }
        let width = self.svg_text_attribute_length(node, "width", font_px, outer.0);
        let height = self.svg_text_attribute_length(node, "height", font_px, outer.1);
        (width.unwrap_or(outer.0).max(0.0), height.unwrap_or(outer.1).max(0.0))
    }

    fn svg_text_attribute_length(&self, node: &WebCore, name: &str, font_px: f32, basis: f32)
        -> Option<f32> {
        let value = node.attributes.get(name)?;
        let style = &node.style;
        if crate::svg::geometry::unitless_svg_var_coordinate(
            value, &style.custom_props, self.svg_quirks.get())
        {
            return None;
        }
        crate::svg::geometry::resolve_svg_user_length(
            value, &style.custom_props, font_px, self.root_font_px, basis.max(1.0),
            (self.viewport_w, self.viewport_h), || self.length_font_metrics(style))
    }

    fn svg_wrapped_absolute_position(&self, node: &WebCore, name: &str, font_px: f32,
        basis: f32, preformatted: bool) -> Option<f32> {
        self.svg_text_attribute_length(node, name, font_px, basis).or_else(|| {
            if preformatted { return None; }
            let value = node.attributes.get(name)?;
            let style = &node.style;
            let positions = crate::svg::geometry::resolve_svg_text_position_list(
                value, &style.custom_props, |token| crate::svg::geometry::resolve_svg_user_length(
                    token, &style.custom_props, font_px, self.root_font_px, basis.max(1.0),
                    (self.viewport_w, self.viewport_h), || self.length_font_metrics(style)));
            (positions.len() > 1).then(|| positions[0])
        })
    }

    /// Resolves the missing root axes from the first visible character's
    /// tspan chain. Use the matched tspan's own font and keep its native
    /// path so paint can resolve the current SVG tree's attributes.
    fn svg_wrapped_span_position(&self, mut node: &WebCore, run: &InlineRun, mut font_px: f32,
        axes: [(&str, f32); 2], position: &mut [Option<f32>; 2]) -> Option<Vec<usize>> {
        let root_path = node.svg_tree_path.as_deref()?;
        let mut child_positions = [None; 2];
        let mut span_path = None;
        for &index in &run.path {
            let Some(child) = node.children.get(index).filter(|child| !child.is_text_node()) else { break };
            node = child;
            font_px = node.style.font_size_px(font_px, self.root_font_px);
            if node.tag != "tspan" { continue; }
            let Some(path) = node.svg_tree_path.as_deref().and_then(|path| path.strip_prefix(root_path))
                else { continue };
            for (axis, (name, basis)) in axes.into_iter().enumerate() {
                if position[axis].is_none()
                    && let Some(value) = self.svg_wrapped_absolute_position(node, name, font_px, basis, false)
                {
                    child_positions[axis] = Some(value);
                    span_path = Some(path);
                }
            }
        }
        for (axis, child_value) in position.iter_mut().zip(child_positions) {
            *axis = axis.or(child_value);
        }
        span_path.map(<[_]>::to_vec)
    }

    /// The wrapped lines of the SVG `<text>` `node` and its box (anchored
    /// as the painter anchors each line, with the first baseline at `y`),
    /// or `None` when it neither wraps (no positive `inline-size`) nor
    /// holds a preserved line break, or holds content this path does not
    /// lay out. `viewport` resolves a percentage `inline-size`.
    #[inline(never)]
    pub(super) fn svg_text_lines(&self, node: &WebCore, parent_font_px: f32, viewport: (f32, f32))
        -> Option<(SvgTextLines, Option<Rect>)> {
        let style = &node.style;
        // SVG 2 §11.7.2: a vertical line is laid out as a horizontal one
        // turned about its start (`svg::paint::vertical_turn_for`); its
        // inline size is the cascaded `height`.
        let turn = crate::svg::paint::vertical_turn_for(style.text.writing_mode);
        let (inline_size, basis) = if turn.is_some() { (&style.box_.height, viewport.1) }
            else { (&style.box_.width, viewport.0) };
        // SVG 2 §11.4.1: without an inline size the text is pre-formatted;
        // only preserved line breaks start new lines.
        let preformatted = inline_size.is_auto();
        if preformatted {
            let preserves_breaks = matches!(style.text.white_space.collapse, WhiteSpaceCollapse::Preserve
                | WhiteSpaceCollapse::PreserveBreaks | WhiteSpaceCollapse::BreakSpaces);
            if !preserves_breaks || !has_newline(node)
                || !single_valued(node, "x") || !single_valued(node, "y")
                || POSITIONING[2..].iter().any(|name| node.attributes.contains_key(*name))
            {
                return None;
            }
        }
        if !wrappable_content(node, preformatted) { return None; }
        let root_font_px = self.root_font_px;
        let font_px = style.font_size_px(parent_font_px, root_font_px);
        let width = if preformatted { PREFORMATTED_WIDTH }
            else { inline_size.resolve_vp(font_px, basis, root_font_px, self.viewport_w, self.viewport_h) };
        if !(width.is_finite() && width > 0.0) { return None; }
        let mut block = node.clone();
        detach(&mut block);
        {
            let style = std::sync::Arc::make_mut(&mut block.style);
            style.box_.display = Display::Block;
            style.box_.height = CssLength::Auto;
            style.text.text_align = TextAlign::Left;
        }
        let mut constraints = Constraints::new(width, 0.0, 0.0, parent_font_px, root_font_px);
        constraints.forced_width = Some(width);
        constraints.force_independent_formatting_context = true;
        self.layout_box(&mut block, &constraints);
        let flat = inline_layout::collect_flat_text(&block);
        let runs = &block.layout.inline_runs;
        let letter_run = if style.first_letter_style.as_deref().is_some_and(|style| {
            crate::svg::paint::svg_first_letter_declares_font_size(style)
                || crate::svg::paint::svg_first_letter_declares_font_family(style)
        })
        {
            block.layout.first_letter_run()
        } else { None };
        let first = block.layout.line_cache.first()?;
        let first_baseline = first.y + first.ascent;
        // A clockwise turn takes positive baseline offsets left. Reverse
        // them for vertical-lr's rightward block flow (CSS Writing Modes 4).
        // Sideways-lr already turns counterclockwise.
        let baseline_sign = if style.text.writing_mode == WritingMode::VerticalLR { -1.0 } else { 1.0 };
        let mut lines = Vec::with_capacity(block.layout.line_cache.len());
        for line in &block.layout.line_cache {
            let (start, end) = (line.text_start, line.text_start + line.text_length);
            let mut segments: Vec<(u32, String)> = Vec::new();
            let mut first_letter_segment = None;
            for (run_index, run) in runs.iter().enumerate() {
                let (a, b) = (run.text_offset.max(start), (run.text_offset + run.length).min(end));
                if a >= b { continue; }
                let Some(mut text) = flat.get(a..b) else { continue };
                if segments.is_empty() {
                    let preserves_spaces = run.style.text.white_space.preserves_spaces();
                    text = text.trim_start_matches(|ch| ch == '\n' || (!preserves_spaces && ch == ' '));
                    if text.is_empty() { continue; }
                }
                let owner = run_owner(node, &run.path);
                let is_letter = letter_run == Some(run_index);
                let after_letter = segments.len().checked_sub(1)
                    .is_some_and(|index| first_letter_segment == Some(index));
                if let Some((last, joined)) = segments.last_mut()
                    && *last == owner && !is_letter && !after_letter
                {
                    joined.push_str(text);
                    continue;
                }
                if is_letter { first_letter_segment = Some(segments.len()); }
                segments.push((owner, text.to_owned()));
            }
            // Preserve the existing end measure for hanging spaces and
            // remove the forced break from the painted line.
            if let Some((_, text)) = segments.last_mut() { *text = text.trim_end_matches([' ', '\n']).to_owned(); }
            segments.retain(|(_, text)| !text.is_empty());
            let baseline = (line.y + line.ascent - first_baseline) * baseline_sign;
            let first_letter_segment = first_letter_segment.filter(|&index| index < segments.len());
            lines.push(SvgTextLine { baseline: baseline.to_bits(), segments, first_letter_segment });
        }
        let axes = [("x", viewport.0), ("y", viewport.1)];
        let mut position = axes.map(|(name, basis)|
            self.svg_wrapped_absolute_position(node, name, font_px, basis, preformatted));
        let rtl = style.text.direction == Direction::RTL;
        let initial_span_path = if !preformatted && position.iter().any(Option::is_none) {
            block.layout.line_cache.iter().find_map(|line| initial_wrapped_run(line, &flat, runs, rtl))
                .and_then(|run| self.svg_wrapped_span_position(node, run, font_px, axes, &mut position))
        } else {
            None
        };
        // Each line is anchored about `x` by `text-anchor` (SVG 2 §11.4.2;
        // `start` is the right end of a right-to-left line); the box is
        // the union of the lines' glyph cells, turned with a vertical line.
        let anchor = match (style.rare.as_deref().map_or(0, |rare| rare.svg_text_anchor), rtl) {
            (1, _) => 1,
            (0, false) | (2, true) => 0,
            _ => 2,
        };
        let [x, y] = position.map(|coordinate| coordinate.unwrap_or(0.0));
        let mut area: Option<Rect> = None;
        let mut extend = |cell: Rect| area = Some(area.map_or(cell, |area| {
            let (left, top) = (area.x.min(cell.x), area.y.min(cell.y));
            Rect::new(left, top, (area.x + area.w).max(cell.x + cell.w) - left,
                (area.y + area.h).max(cell.y + cell.h) - top)
        }));
        for (line, wrapped_line) in block.layout.line_cache.iter().zip(&lines) {
            let shift = match anchor { 1 => line.width / 2.0, 2 => line.width, _ => 0.0 };
            let Some(degrees) = turn else {
                extend(Rect::new(x - shift, y + line.y - first_baseline, line.width, line.height));
                continue;
            };
            // Glyph cells centred on the line's (central) baseline, turned
            // about (x, y) as `turned_text_line_box` turns one line.
            let offset = wrapped_line.baseline_offset();
            let (sin, cos) = degrees.to_radians().sin_cos();
            let (mut left, mut top, mut right, mut bottom) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            for (u, v) in [(-shift, offset - line.height / 2.0), (line.width - shift, offset - line.height / 2.0),
                (-shift, offset + line.height / 2.0), (line.width - shift, offset + line.height / 2.0)]
            {
                let (px, py) = (x + u * cos - v * sin, y + u * sin + v * cos);
                left = left.min(px); top = top.min(py); right = right.max(px); bottom = bottom.max(py);
            }
            extend(Rect::new(left, top, right - left, bottom - top));
        }
        Some((SvgTextLines { lines, initial_span_path }, area))
    }
}
