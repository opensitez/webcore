use crate::types::{ComputedStyle, CssLength, LayoutBox, Overflow, Rect, WebCore};

pub(crate) fn legacy_clip_rect(node: &WebCore, sx: f32, sy: f32) -> Option<Rect> {
    if !matches!(node.style.position, crate::types::Position::Absolute | crate::types::Position::Fixed) {
        return None;
    }
    let edges = node.style.clip_rect?;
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
    if style.overflow_x == Overflow::Visible && scrollable(style.overflow_y) {
        style.overflow_x = Overflow::Auto;
    }
    if style.overflow_y == Overflow::Visible && scrollable(style.overflow_x) {
        style.overflow_y = Overflow::Auto;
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
                        | CssLength::FitContentArg(_)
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
        style.overflow_x == Overflow::Clip,
        style.overflow_y == Overflow::Clip,
        (style.overflow_x, style.overflow_y),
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
        && overflow == (node.style.overflow_x, node.style.overflow_y)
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
    let mut rect = overflow_clip_rect_for_node(node, scroll_x, scroll_y, font_px, root_font_px);
    if !node.has_paint_containment() {
        if node.style.overflow_x == Overflow::Visible {
            rect.x = paint_bounds.x;
            rect.w = paint_bounds.w;
        }
        if node.style.overflow_y == Overflow::Visible {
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
    if (!clip_x && !clip_y)
        || style.overflow_clip_margin == ComputedStyle::INITIAL_OVERFLOW_CLIP_MARGIN
    {
        return Rect::new(
            padding.x - scroll_x,
            padding.y - scroll_y,
            padding.w,
            padding.h,
        );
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

pub(crate) fn overflow_clip_radii_for_node(
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> ([f32; 4], [f32; 4]) {
    // CSS Overflow 3: a Visible/Clip region is not rounded. Containment
    // supplies both clip edges independently of the overflow properties.
    if !node.has_paint_containment()
        && matches!((node.style.overflow_x, node.style.overflow_y),
            (Overflow::Visible, Overflow::Clip) | (Overflow::Clip, Overflow::Visible))
    {
        return ([0.0; 4], [0.0; 4]);
    }
    let rect = overflow_clip_rect_for_node(node, 0.0, 0.0, font_px, root_font_px);
    crate::types::shape_box_radii(&node.style, &node.layout, rect, root_font_px)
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
        std::sync::Arc::make_mut(&mut node.style).overflow_x = Overflow::Visible;
        std::sync::Arc::make_mut(&mut node.style).overflow_y = Overflow::Clip;
        assert_eq!(overflow_clip_rect_for_node_in_paint_bounds(&node,
            3.0, 5.0, 16.0, 16.0, bounds), Rect::new(-25.0, 25.0, 250.0, 40.0));
        assert_eq!(overflow_clip_radii_for_node(&node, 16.0, 16.0), ([0.0; 4], [0.0; 4]));
        std::sync::Arc::make_mut(&mut node.style).overflow_x = Overflow::Clip;
        std::sync::Arc::make_mut(&mut node.style).overflow_y = Overflow::Visible;
        node.layout.padding_rect = Rect::new(40.0, 30.0, 40.0, 0.0);
        assert_eq!(overflow_clip_rect_for_node_in_paint_bounds(&node,
            3.0, 5.0, 16.0, 16.0, bounds), Rect::new(37.0, -15.0, 40.0, 180.0));
        std::sync::Arc::make_mut(&mut node.style).overflow_x = Overflow::Hidden;
        std::sync::Arc::make_mut(&mut node.style).overflow_y = Overflow::Auto;
        assert_eq!(overflow_clip_rect_for_node_in_paint_bounds(&node,
            3.0, 5.0, 16.0, 16.0, bounds), Rect::new(37.0, 25.0, 40.0, 0.0));
        node.layout.padding_rect = Rect::new(40.0, 30.0, 80.0, 80.0);
        node.layout.border_rect = node.layout.padding_rect;
        node.layout.content_rect = node.layout.padding_rect;
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "border-radius", "30px");
        std::sync::Arc::make_mut(&mut node.style).overflow_x = Overflow::Visible;
        std::sync::Arc::make_mut(&mut node.style).overflow_y = Overflow::Clip;
        assert_eq!(overflow_clip_radii_for_node(&node, 16.0, 16.0), ([0.0; 4], [0.0; 4]));
        std::sync::Arc::make_mut(&mut node.style).overflow_x = Overflow::Clip;
        let (rx, ry) = overflow_clip_radii_for_node(&node, 16.0, 16.0);
        assert!(rx.iter().chain(&ry).any(|radius| *radius > 0.0));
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
            style.overflow_x = overflow;
            style.overflow_y = overflow;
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
            style.overflow_x = overflow;
            style.overflow_y = overflow;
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
        style.overflow_x = Overflow::Clip;
        style.overflow_y = Overflow::Clip;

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

        style.overflow_x = Overflow::Hidden;
        style.overflow_y = Overflow::Hidden;
        style.overflow_clip_margin = "border-box 5px".into();
        assert_eq!(
            overflow_clip_rect(&style, &layout, 0.0, 0.0, 16.0, 16.0),
            layout.padding_rect
        );
    }
}
