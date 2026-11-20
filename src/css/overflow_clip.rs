use super::properties::PropertyId;
use crate::types::{ComputedStyle, CssLength, LayoutBox, LogicalBorderSlot, LogicalDeclaration, Overflow,
    PhysicalSide, Rect, WebCore};

pub(crate) fn legacy_clip_rect(node: &WebCore, sx: f32, sy: f32) -> Option<Rect> {
    if !matches!(node.style.box_.position, crate::types::Position::Absolute | crate::types::Position::Fixed) {
        return None;
    }
    let edges = node.style.box_.clip_rect?;
    let border = node.layout.border_rect;
    let edge = |index: usize, auto: f32| {
        if edges[index] == f32::MAX { auto } else { edges[index] }
    };
    let top = edge(0, 0.0);
    let right = edge(1, border.w);
    let bottom = edge(2, border.h);
    let left = edge(3, 0.0);
    Some(Rect::new(
        border.x - sx + left,
        border.y - sy + top,
        (right - left).max(0.0),
        (bottom - top).max(0.0),
    ))
}

pub(crate) fn finalize_overflow_axes(style: &mut ComputedStyle) {
    let scrollable = |value| matches!(value, Overflow::Hidden | Overflow::Scroll | Overflow::Auto);
    if style.box_.overflow_x == Overflow::Visible && scrollable(style.box_.overflow_y) {
        style.box_.overflow_x = Overflow::Auto;
    }
    if style.box_.overflow_y == Overflow::Visible && scrollable(style.box_.overflow_x) {
        style.box_.overflow_y = Overflow::Auto;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverflowClipBox {
    Content,
    Padding,
    Border,
}

pub(crate) fn parse_overflow_clip_margin(value: &str) -> Option<(OverflowClipBox, CssLength)> {
    let mut box_edge = None;
    let mut offset = None;
    for part in super::value_parse::split_css_values(value) {
        let edge = match part.as_str() {
            "content-box" => Some(OverflowClipBox::Content),
            "padding-box" => Some(OverflowClipBox::Padding),
            "border-box" => Some(OverflowClipBox::Border),
            _ => None,
        };
        if let Some(edge) = edge {
            if box_edge.replace(edge).is_some() {
                return None;
            }
        } else {
            if offset.is_some() || part.parse::<f32>().is_ok_and(|n| n != 0.0) {
                return None;
            }
            let length = super::parse_length_checked(&part)?;
            if length.has_percentage()
                || matches!(
                    length,
                    CssLength::Auto
                        | CssLength::None
                        | CssLength::Content
                        | CssLength::MinContent
                        | CssLength::MaxContent
                        | CssLength::FitContent
                        | CssLength::Stretch
                        | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
                )
            {
                return None;
            }
            offset = Some(length);
        }
    }
    if box_edge.is_none() && offset.is_none() {
        return None;
    }
    Some((
        box_edge.unwrap_or(OverflowClipBox::Padding),
        offset.unwrap_or(CssLength::Zero),
    ))
}

pub(crate) fn overflow_clip_rect(
    style: &ComputedStyle,
    layout: &LayoutBox,
    scroll_x: f32,
    scroll_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> Rect {
    overflow_clip_rect_with_axes(
        style,
        layout,
        scroll_x,
        scroll_y,
        font_px,
        root_font_px,
        style.box_.overflow_x == Overflow::Clip,
        style.box_.overflow_y == Overflow::Clip,
        (style.box_.overflow_x, style.box_.overflow_y),
    )
}

pub(crate) fn overflow_clip_rect_for_node(
    node: &WebCore,
    scroll_x: f32,
    scroll_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> Rect {
    let overflow = node.used_overflow();
    if !node.has_paint_containment()
        && overflow == (node.style.box_.overflow_x, node.style.box_.overflow_y)
    {
        return overflow_clip_rect(
            &node.style, &node.layout, scroll_x, scroll_y, font_px, root_font_px,
        );
    }
    overflow_clip_rect_with_axes(
        &node.style,
        &node.layout,
        scroll_x,
        scroll_y,
        font_px,
        root_font_px,
        overflow.0 == Overflow::Clip || node.has_paint_containment(),
        overflow.1 == Overflow::Clip || node.has_paint_containment(),
        overflow,
    )
}

/// Bound the visible axis by paint support already mapped into local space.
pub(crate) fn overflow_clip_rect_for_node_in_paint_bounds(
    node: &WebCore,
    scroll_x: f32,
    scroll_y: f32,
    font_px: f32,
    root_font_px: f32,
    paint_bounds: Rect,
) -> Rect {
    // The clip snaps to whole pixels like the box's own backgrounds
    // (`pixel_snapped_decoration_rect`; Blink's `ToSnappedClipRect`): at a
    // fractional offset an unsnapped clip edge let the scroller's snapped
    // background show through an antialiased seam under a child that
    // covers it (WPT `position-sticky-top-002`, `-bottom-002`).
    let mut rect = crate::renderer::display_list_builder::pixel_snapped_decoration_rect(
        overflow_clip_rect_for_node(node, scroll_x, scroll_y, font_px, root_font_px));
    if !node.has_paint_containment() {
        if node.style.box_.overflow_x == Overflow::Visible {
            rect.x = paint_bounds.x;
            rect.w = paint_bounds.w;
        }
        if node.style.box_.overflow_y == Overflow::Visible {
            rect.y = paint_bounds.y;
            rect.h = paint_bounds.h;
        }
    }
    rect
}

fn overflow_clip_rect_with_axes(
    style: &ComputedStyle,
    layout: &LayoutBox,
    scroll_x: f32,
    scroll_y: f32,
    font_px: f32,
    root_font_px: f32,
    clip_x: bool,
    clip_y: bool,
    overflow: (Overflow, Overflow),
) -> Rect {
    let padding = layout.padding_rect;
    let scroll_x_axis = matches!(
        overflow.0,
        Overflow::Hidden | Overflow::Auto | Overflow::Scroll
    );
    let scroll_y_axis = matches!(
        overflow.1,
        Overflow::Hidden | Overflow::Auto | Overflow::Scroll
    );
    let scroll_container = scroll_x_axis || scroll_y_axis;
    let clip_x = clip_x || scroll_x_axis;
    let clip_y = clip_y || scroll_y_axis;
    if (!clip_x && !clip_y) || overflow_clip_margin_is_initial(style) {
        return Rect::new(
            padding.x - scroll_x,
            padding.y - scroll_y,
            padding.w,
            padding.h,
        );
    }
    if let Some(sides) = style.rare().overflow_clip_margin_sides.as_deref() {
        return per_side_clip_rect(sides, layout, (scroll_x, scroll_y), font_px, root_font_px,
            (clip_x, clip_y), scroll_container);
    }
    let (edge, length) = parse_overflow_clip_margin(&style.overflow_clip_margin)
        .unwrap_or((OverflowClipBox::Padding, CssLength::Zero));
    if scroll_container && edge == OverflowClipBox::Border {
        return Rect::new(
            padding.x - scroll_x,
            padding.y - scroll_y,
            padding.w,
            padding.h,
        );
    }
    let selected = match edge {
        OverflowClipBox::Content => layout.content_rect,
        OverflowClipBox::Padding => padding,
        OverflowClipBox::Border => layout.border_rect,
    };
    let offset = if layout.resolved_overflow_clip_margin.is_nan() {
        length.resolve(font_px, padding.w, root_font_px)
    } else {
        layout.resolved_overflow_clip_margin
    };
    let horizontal = if clip_x { selected } else { padding };
    let vertical = if clip_y { selected } else { padding };
    let dx = if clip_x { offset } else { 0.0 };
    let dy = if clip_y { offset } else { 0.0 };
    let mut left = horizontal.x - dx;
    let mut top = vertical.y - dy;
    let mut right = horizontal.right() + dx;
    let mut bottom = vertical.bottom() + dy;
    // Scroll containers may shrink their clip edge, but never paint past padding.
    if scroll_container {
        left = left.max(padding.x);
        top = top.max(padding.y);
        right = right.min(padding.right());
        bottom = bottom.min(padding.bottom());
    }
    Rect::new(
        left - scroll_x,
        top - scroll_y,
        (right - left).max(0.0),
        (bottom - top).max(0.0),
    )
}

/// css-overflow-4 §3.2: each side's overflow clip edge starts from that
/// side's own `<visual-box>` edge, offset outward by its own length. The
/// scroll-container rules of the uniform path apply per side.
fn per_side_clip_rect(
    sides: &[String; 4],
    layout: &LayoutBox,
    scroll: (f32, f32),
    font_px: f32,
    root_font_px: f32,
    clip: (bool, bool),
    scroll_container: bool,
) -> Rect {
    let padding = layout.padding_rect;
    let resolved = layout.overflow_clip_margin_sides();
    let edge_of = |rect: Rect, side: usize| [rect.y, rect.right(), rect.bottom(), rect.x][side];
    let edges: [f32; 4] = std::array::from_fn(|side| {
        let padding_edge = edge_of(padding, side);
        let clips = if side % 2 == 1 { clip.0 } else { clip.1 };
        if !clips {
            return padding_edge;
        }
        let (edge, length) = parse_overflow_clip_margin(&sides[side])
            .unwrap_or((OverflowClipBox::Padding, CssLength::Zero));
        if scroll_container && edge == OverflowClipBox::Border {
            return padding_edge;
        }
        let selected = match edge {
            OverflowClipBox::Content => layout.content_rect,
            OverflowClipBox::Padding => padding,
            OverflowClipBox::Border => layout.border_rect,
        };
        let offset = resolved.map(|values| values[side]).filter(|value| !value.is_nan())
            .unwrap_or_else(|| length.resolve(font_px, padding.w, root_font_px));
        // Top and left grow toward negative coordinates.
        let outward = if matches!(side, 0 | 3) { -1.0 } else { 1.0 };
        let value = edge_of(selected, side) + outward * offset;
        match (scroll_container, matches!(side, 0 | 3)) {
            (true, true) => value.max(padding_edge),
            (true, false) => value.min(padding_edge),
            _ => value,
        }
    });
    let [top, right, bottom, left] = edges;
    Rect::new(left - scroll.0, top - scroll.1, (right - left).max(0.0), (bottom - top).max(0.0))
}

fn side_index(side: PhysicalSide) -> usize {
    match side {
        PhysicalSide::Top => 0,
        PhysicalSide::Right => 1,
        PhysicalSide::Bottom => 2,
        PhysicalSide::Left => 3,
    }
}

/// Every side has the initial `0px` (the common fast path).
pub(crate) fn overflow_clip_margin_is_initial(style: &ComputedStyle) -> bool {
    style.rare().overflow_clip_margin_sides.is_none()
        && style.overflow_clip_margin == ComputedStyle::INITIAL_OVERFLOW_CLIP_MARGIN
}

/// The checked source value of one physical side.
pub(crate) fn clip_margin_side(style: &ComputedStyle, side: PhysicalSide) -> &str {
    match style.rare().overflow_clip_margin_sides.as_deref() {
        Some(sides) => &sides[side_index(side)],
        None => &style.overflow_clip_margin,
    }
}

/// Sides with equal source collapse back into the uniform field.
pub(crate) fn set_clip_margin_side(style: &mut ComputedStyle, side: PhysicalSide, value: &str) {
    let value = value.trim();
    if clip_margin_side(style, side) == value {
        return;
    }
    let mut sides = style.rare().overflow_clip_margin_sides.as_deref().cloned()
        .unwrap_or_else(|| std::array::from_fn(|_| style.overflow_clip_margin.clone()));
    sides[side_index(side)] = value.to_owned();
    if sides.iter().all(|other| *other == sides[0]) {
        let [first, ..] = sides;
        style.overflow_clip_margin = first;
        style.rare_mut().overflow_clip_margin_sides = None;
    } else {
        style.rare_mut().overflow_clip_margin_sides = Some(Box::new(sides));
    }
}

/// `overflow-clip-margin` sets all four sides to one value.
pub(crate) fn set_uniform_clip_margin(style: &mut ComputedStyle, value: &str) {
    style.overflow_clip_margin = value.trim().to_owned();
    if style.rare().overflow_clip_margin_sides.is_some() {
        style.rare_mut().overflow_clip_margin_sides = None;
    }
}

pub(crate) fn copy_clip_margin_side(style: &mut ComputedStyle, from: &ComputedStyle, side: PhysicalSide) {
    let value = clip_margin_side(from, side).to_owned();
    set_clip_margin_side(style, side, &value);
}

/// The physical side of an `overflow-clip-margin-{top,right,bottom,left}` id.
pub(crate) fn physical_clip_margin_side(id: PropertyId) -> Option<PhysicalSide> {
    Some(match id {
        PropertyId::OverflowClipMarginTop => PhysicalSide::Top,
        PropertyId::OverflowClipMarginRight => PhysicalSide::Right,
        PropertyId::OverflowClipMarginBottom => PhysicalSide::Bottom,
        PropertyId::OverflowClipMarginLeft => PhysicalSide::Left,
        _ => return None,
    })
}

/// The flow-relative slot of an `overflow-clip-margin-{block,inline}-*` id.
pub(crate) fn logical_clip_margin_slot(id: PropertyId) -> Option<LogicalBorderSlot> {
    Some(match id {
        PropertyId::OverflowClipMarginBlockStart => LogicalBorderSlot::BlockStart,
        PropertyId::OverflowClipMarginBlockEnd => LogicalBorderSlot::BlockEnd,
        PropertyId::OverflowClipMarginInlineStart => LogicalBorderSlot::InlineStart,
        PropertyId::OverflowClipMarginInlineEnd => LogicalBorderSlot::InlineEnd,
        _ => return None,
    })
}

/// Cascade-time application of every clip-margin property. `Some(true)` when
/// a physical side changed and must be ordered against deferred logical
/// writes; `Some(false)` for rejected or deferred (logical) declarations;
/// `None` for unrelated properties. Logical sides map after the cascade with
/// the final writing mode (css-logical-1 §4), like the other box sides.
pub(crate) fn apply_clip_margin_declaration(style: &mut ComputedStyle, id: PropertyId, source: &str)
    -> Option<bool> {
    let valid = || parse_overflow_clip_margin(source.trim()).is_some();
    if id == PropertyId::OverflowClipMargin {
        if !valid() { return Some(false); }
        set_uniform_clip_margin(style, source);
        return Some(true);
    }
    if let Some(side) = physical_clip_margin_side(id) {
        if !valid() { return Some(false); }
        set_clip_margin_side(style, side, source);
        return Some(true);
    }
    let slots: &[LogicalBorderSlot] = match id {
        PropertyId::OverflowClipMarginInline => &[LogicalBorderSlot::InlineStart, LogicalBorderSlot::InlineEnd],
        PropertyId::OverflowClipMarginBlock => &[LogicalBorderSlot::BlockStart, LogicalBorderSlot::BlockEnd],
        _ => match logical_clip_margin_slot(id) {
            Some(LogicalBorderSlot::BlockStart) => &[LogicalBorderSlot::BlockStart],
            Some(LogicalBorderSlot::BlockEnd) => &[LogicalBorderSlot::BlockEnd],
            Some(LogicalBorderSlot::InlineStart) => &[LogicalBorderSlot::InlineStart],
            Some(LogicalBorderSlot::InlineEnd) => &[LogicalBorderSlot::InlineEnd],
            _ => return None,
        },
    };
    if valid() {
        let declarations = &mut style.rare_mut().logical_declarations;
        for &slot in slots {
            declarations.push(LogicalDeclaration::OverflowClipMargin(slot, source.trim().to_owned()));
        }
    }
    Some(false)
}

/// css-overflow-4 shorthands serialize only when their sides agree.
pub(crate) fn clip_margin_shorthand_sides(id: PropertyId) -> Option<&'static [PropertyId]> {
    use PropertyId::*;
    Some(match id {
        OverflowClipMargin => &[OverflowClipMarginTop, OverflowClipMarginRight,
            OverflowClipMarginBottom, OverflowClipMarginLeft],
        OverflowClipMarginInline => &[OverflowClipMarginInlineStart, OverflowClipMarginInlineEnd],
        OverflowClipMarginBlock => &[OverflowClipMarginBlockStart, OverflowClipMarginBlockEnd],
        _ => return None,
    })
}

/// The source value a (physical or logical) longhand resolves to.
pub(crate) fn clip_margin_longhand_value(style: &ComputedStyle, id: PropertyId) -> Option<&str> {
    let (mode, direction) = style.logical_property_axes();
    let id = super::properties::physical_longhand(id, mode, direction);
    physical_clip_margin_side(id).map(|side| clip_margin_side(style, side))
}

pub(crate) fn overflow_clip_radii_for_node(
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> ([f32; 4], [f32; 4]) {
    // CSS Overflow 3: a Visible/Clip region is not rounded. Containment
    // supplies both clip edges independently of the overflow properties.
    if !node.has_paint_containment()
        && matches!((node.style.box_.overflow_x, node.style.box_.overflow_y),
            (Overflow::Visible, Overflow::Clip) | (Overflow::Clip, Overflow::Visible))
    {
        return ([0.0; 4], [0.0; 4]);
    }
    let rect = overflow_clip_rect_for_node(node, 0.0, 0.0, font_px, root_font_px);
    crate::types::overflow_clip_box_radii(&node.style, &node.layout, rect, root_font_px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_axis_overflow_clip_uses_paint_support_and_does_not_round() {
        let bounds = Rect::new(-25.0, -15.0, 250.0, 180.0);
        let mut node = WebCore::new("div");
        node.layout.padding_rect = Rect::new(40.0, 30.0, 0.0, 40.0);
        node.layout.border_rect = node.layout.padding_rect;
        node.layout.content_rect = node.layout.padding_rect;
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_x = Overflow::Visible;
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_y = Overflow::Clip;
        assert_eq!(overflow_clip_rect_for_node_in_paint_bounds(&node,
            3.0, 5.0, 16.0, 16.0, bounds), Rect::new(-25.0, 25.0, 250.0, 40.0));
        assert_eq!(overflow_clip_radii_for_node(&node, 16.0, 16.0), ([0.0; 4], [0.0; 4]));
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_x = Overflow::Clip;
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_y = Overflow::Visible;
        node.layout.padding_rect = Rect::new(40.0, 30.0, 40.0, 0.0);
        assert_eq!(overflow_clip_rect_for_node_in_paint_bounds(&node,
            3.0, 5.0, 16.0, 16.0, bounds), Rect::new(37.0, -15.0, 40.0, 180.0));
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_x = Overflow::Hidden;
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_y = Overflow::Auto;
        assert_eq!(overflow_clip_rect_for_node_in_paint_bounds(&node,
            3.0, 5.0, 16.0, 16.0, bounds), Rect::new(37.0, 25.0, 40.0, 0.0));
        node.layout.padding_rect = Rect::new(40.0, 30.0, 80.0, 80.0);
        node.layout.border_rect = node.layout.padding_rect;
        node.layout.content_rect = node.layout.padding_rect;
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "border-radius", "30px");
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_x = Overflow::Visible;
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_y = Overflow::Clip;
        assert_eq!(overflow_clip_radii_for_node(&node, 16.0, 16.0), ([0.0; 4], [0.0; 4]));
        std::sync::Arc::make_mut(&mut node.style).box_.overflow_x = Overflow::Clip;
        let (rx, ry) = overflow_clip_radii_for_node(&node, 16.0, 16.0);
        assert!(rx.iter().chain(&ry).any(|radius| *radius > 0.0));
    }

    #[test]
    fn overflow_clip_margin_radii_grow_from_the_padding_edge() {
        // WPT overflow-clip-margin-visual-box-and-value-with-border-radius:
        // 10px border and padding, radii 0 15 25 35; the references draw
        // the clipped corners with these radii.
        let mut node = WebCore::new("div");
        node.layout.border_rect = Rect::new(0.0, 0.0, 140.0, 140.0);
        node.layout.padding_rect = Rect::new(10.0, 10.0, 120.0, 120.0);
        node.layout.content_rect = Rect::new(20.0, 20.0, 100.0, 100.0);
        let style = std::sync::Arc::make_mut(&mut node.style);
        crate::css::apply_property(style, "border-radius", "0px 15px 25px 35px");
        style.box_.overflow_x = Overflow::Clip;
        style.box_.overflow_y = Overflow::Clip;
        for (margin, expected) in [("border-box 5px", [0.0, 15.556, 30.0, 40.0]),
            ("padding-box 5px", [0.0, 10.0, 20.0, 30.0]), ("content-box 5px", [0.0, 0.0, 10.0, 20.0]),
            ("content-box 0px", [0.0, 0.0, 5.0, 15.0]), ("padding-box 0px", [0.0, 5.0, 15.0, 25.0])] {
            crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "overflow-clip-margin", margin);
            let (rx, ry) = overflow_clip_radii_for_node(&node, 16.0, 16.0);
            for corner in 0..4 {
                assert!((rx[corner] - expected[corner]).abs() < 0.01 && (ry[corner] - expected[corner]).abs() < 0.01,
                    "{margin}: {rx:?} {ry:?}");
            }
        }
    }

    #[test]
    fn overflow_clip_margin_uses_visual_box_and_one_length() {
        for value in [
            "10px",
            "-10px",
            "content-box",
            "content-box 10px",
            "10px content-box",
            "border-box -10px",
            "padding-box calc(100px - 50px)",
        ] {
            assert!(parse_overflow_clip_margin(value).is_some(), "{value}");
        }
        for value in [
            "margin-box",
            "inset(10px)",
            "50px 50px",
            "content-box border-box",
            "calc(100% - 50px)",
            "border-box calc(0.5em - 100%)",
            "10",
        ] {
            assert!(parse_overflow_clip_margin(value).is_none(), "{value}");
        }
    }

    #[test]
    fn initial_clip_margin_fast_path_matches_resolved_zero_at_scroll_offsets() {
        let mut layout = LayoutBox::default();
        layout.border_rect = Rect::new(30.0, 40.0, 140.0, 140.0);
        layout.padding_rect = Rect::new(40.0, 50.0, 120.0, 120.0);
        layout.content_rect = Rect::new(50.0, 60.0, 100.0, 100.0);
        let mut style = ComputedStyle::default();
        for overflow in [
            Overflow::Visible,
            Overflow::Clip,
            Overflow::Hidden,
            Overflow::Auto,
            Overflow::Scroll,
        ] {
            style.box_.overflow_x = overflow;
            style.box_.overflow_y = overflow;
            style.overflow_clip_margin = ComputedStyle::INITIAL_OVERFLOW_CLIP_MARGIN.into();
            let initial = overflow_clip_rect(&style, &layout, 5.5, 7.25, 20.0, 18.0);
            style.overflow_clip_margin = "padding-box calc(0px)".into();
            assert_eq!(
                initial,
                overflow_clip_rect(&style, &layout, 5.5, 7.25, 20.0, 18.0)
            );
            assert_eq!(initial, Rect::new(34.5, 42.75, 120.0, 120.0));
        }
    }

    #[test]
    fn scroll_container_clip_margin_can_shrink_but_cannot_expand_padding_edge() {
        let mut layout = LayoutBox::default();
        layout.border_rect = Rect::new(0.0, 0.0, 140.0, 140.0);
        layout.padding_rect = Rect::new(10.0, 10.0, 120.0, 120.0);
        layout.content_rect = Rect::new(20.0, 20.0, 100.0, 100.0);
        let mut style = ComputedStyle::default();
        for overflow in [Overflow::Hidden, Overflow::Auto, Overflow::Scroll] {
            style.box_.overflow_x = overflow;
            style.box_.overflow_y = overflow;
            for (value, expected) in [
                ("content-box", layout.content_rect),
                ("content-box 5px", Rect::new(15.0, 15.0, 110.0, 110.0)),
                ("content-box 30px", layout.padding_rect),
                ("padding-box -5px", Rect::new(15.0, 15.0, 110.0, 110.0)),
                ("padding-box 5px", layout.padding_rect),
                ("border-box -50px", layout.padding_rect),
                ("border-box 5px", layout.padding_rect),
            ] {
                style.overflow_clip_margin = value.into();
                assert_eq!(
                    overflow_clip_rect(&style, &layout, 0.0, 0.0, 16.0, 16.0),
                    expected,
                    "{overflow:?}/{value}"
                );
                assert_eq!(
                    overflow_clip_rect(&style, &layout, 5.5, 7.25, 16.0, 16.0),
                    Rect::new(expected.x - 5.5, expected.y - 7.25, expected.w, expected.h),
                    "translated {overflow:?}/{value}"
                );
            }
        }
    }

    #[test]
    fn overflow_clip_edge_follows_selected_box_and_negative_offset() {
        let mut layout = LayoutBox::default();
        layout.border_rect = Rect::new(0.0, 0.0, 140.0, 140.0);
        layout.padding_rect = Rect::new(10.0, 10.0, 120.0, 120.0);
        layout.content_rect = Rect::new(20.0, 20.0, 100.0, 100.0);
        let mut style = ComputedStyle::default();
        style.box_.overflow_x = Overflow::Clip;
        style.box_.overflow_y = Overflow::Clip;

        style.overflow_clip_margin = "content-box 5px".into();
        assert_eq!(
            overflow_clip_rect(&style, &layout, 0.0, 0.0, 16.0, 16.0),
            Rect::new(15.0, 15.0, 110.0, 110.0)
        );
        style.overflow_clip_margin = "border-box -10px".into();
        assert_eq!(
            overflow_clip_rect(&style, &layout, 0.0, 0.0, 16.0, 16.0),
            Rect::new(10.0, 10.0, 120.0, 120.0)
        );

        style.box_.overflow_x = Overflow::Hidden;
        style.box_.overflow_y = Overflow::Hidden;
        style.overflow_clip_margin = "border-box 5px".into();
        assert_eq!(
            overflow_clip_rect(&style, &layout, 0.0, 0.0, 16.0, 16.0),
            layout.padding_rect
        );
    }
}
