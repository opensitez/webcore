//! Logical-axis adapter for sideways text. Line breaking and shaping remain
//! owned by the ordinary inline formatter; only sizing and publication differ.

use super::*;

pub(super) fn supports(node: &WebCore) -> bool {
    if node.style.writing_mode == WritingMode::HorizontalTB { return false; }
    let sideways_mode = matches!(node.style.writing_mode, WritingMode::SidewaysRL | WritingMode::SidewaysLR);
    if node.is_text_node() || node.is_pseudo_element() || node.is_atomic_inline_replaced()
        || !matches!(node.used_display(), Display::Block | Display::InlineBlock | Display::FlowRoot)
        || (!sideways_mode && node.style.text_orientation == TextOrientation::Upright)
        || crate::layout::block::establishes_column_context(&node.style)
        || node.style.aspect_ratio.is_some() || node.has_width_containment() || node.has_height_containment()
        || node.style.container_type != ContainerType::Normal
        || node.style.float != Float::None
        || !matches!(node.style.overflow_x, Overflow::Visible)
        || !matches!(node.style.overflow_y, Overflow::Visible)
        || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
        || node.layout.authored_inline_runs.is_some()
        || [ &node.style.width, &node.style.height, &node.style.min_width,
            &node.style.max_width, &node.style.min_height, &node.style.max_height ]
            .iter().any(|length| length.intrinsic().is_some())
    {
        return false;
    }
    let sideways = sideways_mode || node.style.text_orientation == TextOrientation::Sideways;
    if !sideways && !node.text.is_ascii() { return false; }
    // Upright characters and atomic boxes need their own orientation runs.
    // Do not rotate them merely because the containing paragraph is vertical.
    node.effective_children().iter().all(|child| {
        child.used_display() == Display::None
            || ((child.is_text_node() || child.tag == "br")
                && child.style.position == Position::Static && child.style.float == Float::None
                && child.effective_children().is_empty()
                && (sideways || child.text.is_ascii()))
    })
}

fn items(engine: &LayoutEngine, node: &WebCore, font: f32, root_font: f32) -> Vec<InlineItem> {
    let mut items = Vec::new();
    let mut runs = Vec::new();
    let mut offset = 0;
    let mut previous_space = false;
    if !node.text.is_empty() {
        let mut text = WebCore::new("#text");
        text.text = node.text.clone();
        text.style = node.style.clone();
        collect_items_inner_impl::<false>(engine, &text, font, root_font,
            &mut items, &mut runs, &mut offset, None, false, &[], None, &mut previous_space);
    }
    for (index, child) in node.effective_children().iter().enumerate() {
        crate::layout::inline_layout::collect_intrinsic_items_continuing(engine, child, font, root_font,
            &mut items, &mut offset, index, true, &[], &mut previous_space);
    }
    items
}

fn inline_size(engine: &LayoutEngine, node: &WebCore, items: &[InlineItem],
    font: f32, root_font: f32, available: f32, definite: Option<f32>) -> f32
{
    if let Some(size) = definite { return size; }
    let indent = engine.res_len(&node.style.text_indent, font, available, root_font);
    let max = (crate::layout::inline_items_max_content_advance(items, indent) + indent).max(0.0);
    let min = if matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap) { max }
        else { crate::layout::inline_items_min_content_advance(items) };
    max.min(available.max(min))
}

pub(in crate::layout) fn intrinsic_physical_width(engine: &LayoutEngine, node: &WebCore,
    font: f32, root_font: f32, height: Option<f32>, height_basis: Option<f32>) -> Option<f32>
{
    if !supports(node) { return None; }
    let items = items(engine, node, font, root_font);
    if items.is_empty() {
        let (ascent, descent) = if is_empty_editing_host(node) {
            strut_metrics(engine, node, font, root_font)
        } else { (0.0, 0.0) };
        return Some((ascent + descent).max(0.0));
    }
    let rb = engine.res_box(&node.style, font, 0.0, root_font);
    let available = height.unwrap_or((height_basis.unwrap_or(engine.viewport_h) - rb.v_space()).max(0.0));
    let (minimum, maximum) = engine.resolved_content_height_limits(
        &node.style, &rb, height_basis, font, root_font);
    let width = inline_size(engine, node, &items, font, root_font, available, height)
        .clamp(minimum, maximum);
    let nowrap = matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap);
    let (strut_ascent, strut_descent) = strut_metrics(engine, node, font, root_font);
    let mut extent = 0.0;
    let mut next = 0;
    while next < items.len() {
        engine.check_geometry_cancellation();
        let indent = if next == 0 {
            engine.res_len(&node.style.text_indent, font, width, root_font)
        } else { 0.0 };
        let available = if nowrap { f32::MAX } else { (width - indent).max(0.0) };
        let (start, end, after, forced) =
            break_one_line_at_origin(&items, next, available, indent, None, true);
        if after <= next { break; }
        if start < end || forced {
            let ascent = items[start..end].iter().map(|item| item.ascent).fold(strut_ascent, f32::max);
            let descent = items[start..end].iter().map(|item| item.descent).fold(strut_descent, f32::max);
            extent += ascent + descent;
        }
        next = after;
    }
    Some(extent)
}

fn logical_edges(mode: WritingMode, physical: [f32; 4]) -> [f32; 4] {
    let [top, right, bottom, left] = physical;
    match mode {
        WritingMode::VerticalRL | WritingMode::SidewaysRL => [right, bottom, left, top],
        WritingMode::VerticalLR => [left, bottom, right, top],
        WritingMode::SidewaysLR => [left, top, right, bottom],
        WritingMode::HorizontalTB => physical,
    }
}

pub(super) fn layout(engine: &LayoutEngine, node: &mut WebCore, physical: &ResolvedBox, c: &Constraints) -> f32 {
    node.layout.set_inline_flow_geometry(None);
    let mode = node.style.writing_mode;
    let font = c.parent_font_px;
    let root_font = c.root_font_px;
    let items = items(engine, node, font, root_font);
    let available_inline = (c.available_height.unwrap_or(engine.viewport_h) - physical.v_space()).max(0.0);
    let natural_inline = inline_size(engine, node, &items, font, root_font,
        available_inline, physical.content_height);
    let (minimum, maximum) = engine.resolved_content_height_limits(
        &node.style, physical, c.available_height, font, root_font);
    let used_inline = natural_inline.clamp(minimum, maximum);
    let [mt, mr, mb, ml] = logical_edges(mode,
        [physical.margin_top, physical.margin_right, physical.margin_bottom, physical.margin_left]);
    let [pt, pr, pb, pl] = logical_edges(mode,
        [physical.padding_top, physical.padding_right, physical.padding_bottom, physical.padding_left]);
    let [bt, br, bb, bl] = logical_edges(mode,
        [physical.border_top, physical.border_right, physical.border_bottom, physical.border_left]);
    let logical = ResolvedBox {
        margin_top: mt, margin_right: mr, margin_bottom: mb, margin_left: ml,
        padding_top: pt, padding_right: pr, padding_bottom: pb, padding_left: pl,
        border_top: bt, border_right: br, border_bottom: bb, border_left: bl,
        content_width: Some(used_inline), content_height: physical.content_width,
        minimum_content_height: 0.0,
    };
    // Only box sizing is projected. Typography, viewport units and computed
    // CSS stay in the original writing-mode context throughout shaping.
    let mut sizing = node.style.as_ref().clone();
    std::mem::swap(&mut sizing.width, &mut sizing.height);
    std::mem::swap(&mut sizing.min_width, &mut sizing.min_height);
    std::mem::swap(&mut sizing.max_width, &mut sizing.max_height);
    // Percentage inline constraints were resolved above against the actual
    // physical height basis, not the orthogonal-flow fallback.
    sizing.min_width = CssLength::Px(0.0);
    sizing.max_width = CssLength::None;
    let border_box_extra = if node.style.box_sizing == BoxSizing::BorderBox {
        physical.inner_h_space()
    } else { 0.0 };
    let physical_limit = |length: &CssLength| {
        (engine.res_len(length, font, c.available_width, root_font) - border_box_extra).max(0.0)
    };
    // The horizontal formatter resolves height constraints without a width
    // percentage basis. Resolve physical-width constraints before projection.
    sizing.min_height = CssLength::Px(physical_limit(&node.style.min_width));
    sizing.max_height = if node.style.max_width.is_none() || node.style.max_width.is_auto() {
        CssLength::None
    } else { CssLength::Px(physical_limit(&node.style.max_width)) };
    sizing.box_sizing = BoxSizing::ContentBox;
    let margins = [&node.style.margin_top, &node.style.margin_right,
        &node.style.margin_bottom, &node.style.margin_left];
    let indices = if mode == WritingMode::SidewaysLR { [3, 0, 1, 2] }
        else if mode == WritingMode::VerticalLR { [3, 2, 1, 0] } else { [1, 2, 3, 0] };
    sizing.margin_top = margins[indices[0]].clone();
    sizing.margin_right = margins[indices[1]].clone();
    sizing.margin_bottom = margins[indices[2]].clone();
    sizing.margin_left = margins[indices[3]].clone();
    let mut constraints = Constraints::new(available_inline, 0.0, 0.0, font, root_font);
    constraints.available_height = Some(c.available_width);
    constraints.force_independent_formatting_context = true;
    constraints.table_cell_measurement = c.table_cell_measurement;
    layout_inline_pass(engine, node, &logical, &constraints, None, false, false, Some(&sizing));
    let logical_content = node.layout.content_rect;
    let mapping = InlineFlowGeometry { writing_mode: mode, logical_content };
    let scroll_inline = node.layout.scroll_width;
    let scroll_block = node.layout.scroll_height;
    crate::layout::block::build_box_rects(node, physical,
        c.x + physical.margin_left + physical.border_left + physical.padding_left,
        c.y + physical.margin_top + physical.border_top + physical.padding_top,
        logical_content.h, logical_content.w, physical.margin_left, physical.margin_right);
    let content = node.layout.content_rect;
    for fragment in &mut node.layout.box_fragments { *fragment = mapping.physical_rect(content, *fragment); }
    for child in node.effective_children_mut() {
        if child.used_display() == Display::None { continue; }
        let layout = &mut child.layout;
        layout.content_rect = mapping.physical_rect(content, layout.content_rect);
        layout.padding_rect = mapping.physical_rect(content, layout.padding_rect);
        layout.border_rect = mapping.physical_rect(content, layout.border_rect);
        layout.margin_rect = mapping.physical_rect(content, layout.margin_rect);
        for fragment in &mut layout.box_fragments { *fragment = mapping.physical_rect(content, *fragment); }
    }
    node.layout.scroll_width = scroll_block;
    node.layout.scroll_height = scroll_inline;
    node.layout.baseline = node.layout.border_rect.bottom();
    node.layout.resolved_content_width = content.w;
    node.layout.last_containing_width = c.available_width;
    node.layout.last_containing_height = c.available_height;
    node.layout.set_collapsed_margins(physical.margin_top, physical.margin_bottom);
    node.layout.set_inline_flow_geometry(Some(mapping));
    node.layout.margin_rect.h
}
