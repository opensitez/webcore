//! Applying a parsed declaration to a `ComputedStyle`.

#![allow(unused_imports)]
use super::value_parse::split_top_level_commas;
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Property Application ─────────────────────────────────────────────────

pub fn apply_property(style: &mut ComputedStyle, prop: &str, value: &str) {
    // HTML attributes that aren't real CSS properties — handle before resolving
    match prop {
        "cellpadding" => {
            let v = value.trim();
            style.cell_padding = parse_length(v);
            return;
        }
        "cellspacing" => {
            let v = value.trim();
            let length = parse_length(v);
            property_defs::set_border_spacing(style, [length.clone(), length]);
            return;
        }
        _ => {}
    }
    // CSS custom properties (--*) are not resolved by PropertyId
    let v = value.trim();
    if prop.starts_with("--") {
        std::sync::Arc::make_mut(&mut style.custom_props).insert(prop.to_string(), v.to_string());
        return;
    }
    let id = properties::resolve(prop);
    apply_property_by_id(style, id, value);
}

/// Apply a pre-parsed CssValue to a computed style. This is the primary cascade
/// path — values are pre-parsed during stylesheet compilation.
pub fn apply_css_value(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    value: &crate::types::CssValue,
) {
    if id == properties::PropertyId::All {
        if let crate::types::CssValue::Raw(value) = value {
            apply_property_by_id_str(style, id, value);
            return;
        }
        for &longhand in property_defs::get(id).longhands {
            apply_css_value(style, longhand, value);
        }
        for legacy in [properties::PropertyId::Fill, properties::PropertyId::Stroke] {
            apply_css_value(style, legacy, value);
        }
        return;
    }
    use crate::types::CssValue;
    if let CssValue::TextDecoration(parsed) = value {
        property_defs::apply_prepared_text_decoration(style, parsed);
        return;
    }
    if let CssValue::BoxAlignment(parsed) = value {
        super::box_alignment::apply(style, *parsed);
        return;
    }
    if let CssValue::PreparedPaint(prepared) = value {
        super::fill_stroke::apply_prepared(style, prepared);
        return;
    }
    if let CssValue::PreparedGridTemplate(prepared) = value {
        property_defs::apply_prepared_grid_template(style, prepared);
        return;
    }
    match value {
        CssValue::Inherit => note_local_inherited_property(style, id, false),
        CssValue::Unset if properties::is_inherited(id) => {
            note_local_inherited_property(style, id, false)
        }
        CssValue::Raw(_) | CssValue::Revert | CssValue::RevertLayer => {}
        _ => note_local_inherited_property(style, id, true),
    }
    match value {
        CssValue::Inherit => {
            super::fill_stroke::mark_explicit(style, id);
            return;
        }
        // `unset` behaves as `inherit` on an inherited property (the style
        // already carries the parent's value, so leaving it alone IS
        // inheriting) and as `initial` on every other. CSS Cascade 5 §7.3.
        CssValue::Unset if properties::is_inherited(id) => {
            super::fill_stroke::mark_explicit(style, id);
            return;
        }
        CssValue::Initial | CssValue::Unset => {
            note_current_color(style, id, "");
            reset_to_initial(style, id);
            super::fill_stroke::mark_explicit(style, id);
            if matches!(id, properties::PropertyId::StrokeDasharray | properties::PropertyId::StrokeDashoffset) {
                note_specified_svg_paint(style, id);
            }
            return;
        }
        // These need cascade origin/layer context; handled by the cascade.
        CssValue::Revert | CssValue::RevertLayer => return,
        _ => note_specified_svg_paint(style, id),
    }
    match value {
        CssValue::Inherit
        | CssValue::Unset
        | CssValue::Initial
        | CssValue::Revert
        | CssValue::RevertLayer => {}
        CssValue::Length(l) => {
            if id == properties::PropertyId::StrokeDashoffset {
                style.rare_mut().svg_stroke_dashoffset = Some(l.clone());
                return;
            }
            if apply_length_value(style, id, l) {
                return;
            }
        }
        CssValue::LengthList(values) => {
            if id == properties::PropertyId::StrokeDasharray {
                property_defs::set_svg_dasharray(style, values.clone());
            }
        }
        CssValue::Color(c) => {
            // A real colour landing on a property that earlier asked for
            // `currentColor` takes it back off the deferred list.
            note_current_color(style, id, "");
            if apply_color_value(style, id, c) {
                return;
            }
        }
        CssValue::TransformOrigin(origin) => {
            if id == properties::PropertyId::TransformOrigin {
                style.rare_mut().transform_origin = Some(origin.clone());
            }
            return;
        }
        CssValue::LengthPair(pair) => {
            match id {
                properties::PropertyId::PerspectiveOrigin => {
                    style.rare_mut().perspective_origin = Some(pair.clone());
                }
                properties::PropertyId::ObjectPosition => {
                    style.object_position_x = pair[0].clone();
                    style.object_position_y = pair[1].clone();
                }
                properties::PropertyId::BorderSpacing => {
                    property_defs::set_border_spacing(style, pair.as_ref().clone());
                }
                _ => {}
            }
            return;
        }
        CssValue::PreparedPaint(_) => unreachable!("prepared paint is applied before generic dispatch"),
        CssValue::PreparedGridTemplate(_) => unreachable!("prepared grid is applied before generic dispatch"),
        CssValue::BoxAlignment(_) => unreachable!("checked alignment is applied before generic dispatch"),
        CssValue::TextDecoration(_) => unreachable!("checked decoration is applied before generic dispatch"),
        CssValue::TextDecorationThicknessFromFont => {
            super::value_parse::set_decoration_thickness(style, CssLength::Auto, true);
            return;
        }
        CssValue::PaintOrder(order) => {
            if id == properties::PropertyId::PaintOrder { super::paint_order::set(style, *order); }
            return;
        }
        CssValue::Shadows(values) => {
            if id == properties::PropertyId::BoxShadow {
                super::shadow::apply_box_shadow_values(style, values.clone());
            } else if id == properties::PropertyId::TextShadow {
                super::shadow::apply_text_shadow_values(style, values.clone());
            }
            return;
        }
        CssValue::Number(n) => {
            if apply_number_value(style, id, *n) {
                return;
            }
        }
        CssValue::Integer(n) => {
            if apply_integer_value(style, id, *n) {
                return;
            }
        }
        CssValue::IntegerCalculation(node) => {
            apply_integer_calculation(style, id, node.clone());
            return;
        }
        CssValue::OpacityCalculation(node, percentage) => {
            if id == properties::PropertyId::Opacity {
                style.rare_mut().calculated_opacity = Some((node.clone(), *percentage));
            }
            return;
        }
        // ── Keyword values — direct assignment, no parsing ──
        CssValue::Display(d) => {
            style.display = *d;
            style.normal_flow_display = None;
            return;
        }
        CssValue::Position(p) => {
            style.position = *p;
            return;
        }
        CssValue::Float(f) => {
            style.float = *f;
            return;
        }
        CssValue::Clear(c) => {
            style.clear = *c;
            return;
        }
        CssValue::BoxSizing(b) => {
            style.box_sizing = *b;
            return;
        }
        CssValue::Overflow(o) => {
            use properties::PropertyId::*;
            match id {
                OverflowX => style.overflow_x = *o,
                OverflowY => style.overflow_y = *o,
                _ => {
                    style.overflow_x = *o;
                    style.overflow_y = *o;
                }
            }
            return;
        }
        CssValue::Visible(v) => {
            style.visibility = *v;
            return;
        }
        CssValue::TextAlign(a) => {
            style.text_align = *a;
            return;
        }
        CssValue::TextTransform(t) => {
            style.text_transform = *t;
            return;
        }
        CssValue::WhiteSpace(w) => {
            style.white_space = *w;
            return;
        }
        CssValue::FontWeight(w) => {
            style.font_weight = *w;
            return;
        }
        CssValue::FontStyle(s) => {
            style.font_style = *s;
            return;
        }
        CssValue::FlexDirection(d) => {
            style.flex_direction = *d;
            return;
        }
        CssValue::FlexWrap(w) => {
            style.flex_wrap = *w;
            return;
        }
        CssValue::AlignItems(a) => {
            style.align_items = *a;
            super::box_alignment::clear_metadata(style, super::box_alignment::AlignmentProperty::AlignItems);
            return;
        }
        CssValue::AlignSelf(a) => {
            style.align_self = *a;
            super::box_alignment::clear_metadata(style, super::box_alignment::AlignmentProperty::AlignSelf);
            return;
        }
        CssValue::AlignContent(a) => {
            style.align_content = *a;
            super::box_alignment::clear_metadata(style, super::box_alignment::AlignmentProperty::AlignContent);
            return;
        }
        CssValue::JustifyContent(j) => {
            style.justify_content = *j;
            super::box_alignment::clear_metadata(style, super::box_alignment::AlignmentProperty::JustifyContent);
            return;
        }
        CssValue::ListStyleType(l) => {
            style.list_style_type = *l;
            style.custom_list_style_type.clear();
            return;
        }
        CssValue::ListStylePosition(l) => {
            style.list_style_position = *l;
            return;
        }
        CssValue::WordBreak(w) => {
            style.word_break = *w;
            return;
        }
        CssValue::BorderStyle(bs) => {
            use crate::types::BorderStyleValue as BSV;
            let s = match bs {
                BSV::None => crate::types::BorderStyle::None,
                BSV::Hidden => crate::types::BorderStyle::Hidden,
                BSV::Solid => crate::types::BorderStyle::Solid,
                BSV::Dashed => crate::types::BorderStyle::Dashed,
                BSV::Dotted => crate::types::BorderStyle::Dotted,
                BSV::Double => crate::types::BorderStyle::Double,
                BSV::Groove => crate::types::BorderStyle::Groove,
                BSV::Ridge => crate::types::BorderStyle::Ridge,
                BSV::Inset => crate::types::BorderStyle::Inset,
                BSV::Outset => crate::types::BorderStyle::Outset,
            };
            use properties::PropertyId::*;
            if let Some((slot, BorderAspect::Style)) = logical_border_property(id) {
                style
                    .rare_mut()
                    .logical_declarations
                    .push(LogicalDeclaration::Border(LogicalBorderValue {
                        slot,
                        width: None,
                        style: Some(s),
                        color: None,
                        current_color: false,
                    }));
                return;
            }
            match id {
                BorderTopStyle => style.border_top_style = s,
                BorderRightStyle => style.border_right_style = s,
                BorderBottomStyle => style.border_bottom_style = s,
                BorderLeftStyle => style.border_left_style = s,
                BorderStyle => {
                    style.border_top_style = s;
                    style.border_right_style = s;
                    style.border_bottom_style = s;
                    style.border_left_style = s;
                }
                _ => {}
            }
            record_physical_box_declaration(style, id);
            return;
        }
        CssValue::VerticalAlign(v) => {
            style.vertical_align = v.clone();
            return;
        }
        CssValue::TextDecorationLine(line) => {
            style.text_decoration = *line;
            return;
        }
        CssValue::TextDecorationStyle(decoration_style) => {
            style.text_decoration_style = *decoration_style;
            return;
        }
        CssValue::CaptionSide(side) => {
            style.caption_side = *side;
            return;
        }
        CssValue::Content(value) => {
            if id == properties::PropertyId::Content {
                style.rare_mut().content = value.source.to_string();
                style.rare_mut().content_value = Some(value.clone());
            }
            return;
        }
        CssValue::Raw(s) => {
            apply_property_by_id_str(style, id, s);
            return;
        }
    }
    // Fallback: typed value wasn't handled — serialize back to string
    let s = match value {
        CssValue::Length(l) => crate::html::serializer::serialize_length(l),
        CssValue::Color(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
        CssValue::Number(n) => format!("{}", n),
        CssValue::Integer(n) => format!("{}", n),
        CssValue::Revert => "revert".to_string(),
        CssValue::RevertLayer => "revert-layer".to_string(),
        _ => return,
    };
    apply_property_by_id_str(style, id, &s);
}

/// Apply a raw string value — used for var() resolution, inline styles,
/// and properties that haven't been converted to typed CssValue yet.
/// Record — never resolve — a declaration that asks for `currentColor`.
///
/// ⛔ DEFERRED. `currentColor` computes to the element's own `color`
/// (css-color-4 §6.2), and `color` may be declared AFTER the property that
/// references it, so reading `style.color` here would take a stale value.
/// `finalize_current_color` applies the mask once the whole cascade is done.
///
/// A later declaration of the same property that is NOT `currentColor` clears
/// the bit, so the cascade's winner is the one that decides.
pub(crate) fn note_current_color(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    value: &str,
) {
    use crate::types::*;
    use properties::PropertyId as P;
    const B_ALL: u16 = CURRENT_COLOR_BORDER_TOP
        | CURRENT_COLOR_BORDER_RIGHT
        | CURRENT_COLOR_BORDER_BOTTOM
        | CURRENT_COLOR_BORDER_LEFT;
    if id == P::BorderColor {
        // Expand currentColor ownership with the same TRBL mapping as the
        // color values. One currentColor component must not overwrite an
        // explicitly transparent (or otherwise colored) neighboring side.
        let components = super::syntax::split_component_tokens(value);
        let indices = match components.len() {
            1 => Some([0, 0, 0, 0]),
            2 => Some([0, 1, 0, 1]),
            3 => Some([0, 1, 2, 1]),
            4 => Some([0, 1, 2, 3]),
            _ => None,
        };
        let mut pending = 0;
        if let Some(indices) = indices {
            for (index, bit) in indices.into_iter().zip([
                CURRENT_COLOR_BORDER_TOP, CURRENT_COLOR_BORDER_RIGHT,
                CURRENT_COLOR_BORDER_BOTTOM, CURRENT_COLOR_BORDER_LEFT,
            ]) {
                if super::syntax::keyword_eq(&components[index], "currentcolor") {
                    pending |= bit;
                }
            }
        }
        let previous = style.rare().current_color_props;
        let next = (previous & !B_ALL) | pending;
        if next != previous { style.rare_mut().current_color_props = next; }
        return;
    }
    let bit = match id {
        P::BorderTopColor | P::BorderTop => CURRENT_COLOR_BORDER_TOP,
        P::BorderRightColor | P::BorderRight => CURRENT_COLOR_BORDER_RIGHT,
        P::BorderBottomColor | P::BorderBottom => CURRENT_COLOR_BORDER_BOTTOM,
        P::BorderLeftColor | P::BorderLeft => CURRENT_COLOR_BORDER_LEFT,
        P::BorderColor | P::Border => B_ALL,
        P::OutlineColor | P::Outline => CURRENT_COLOR_OUTLINE,
        P::BackgroundColor | P::Background => CURRENT_COLOR_BACKGROUND,
        P::TextDecorationColor | P::TextDecoration => CURRENT_COLOR_TEXT_DECOR,
        P::CaretColor => CURRENT_COLOR_CARET,
        P::Fill => CURRENT_COLOR_SVG_FILL,
        P::Stroke => CURRENT_COLOR_SVG_STROKE,
        P::FloodColor => CURRENT_COLOR_SVG_FLOOD,
        _ => return,
    };
    // A shorthand carries the colour as one component among several, so every
    // top-level token is a candidate. A token that merely CONTAINS the keyword
    // (`linear-gradient(currentColor,red)`) is not one: only a whole token is.
    let shorthand = matches!(
        id,
        P::Border | P::BorderTop | P::BorderRight | P::BorderBottom | P::BorderLeft | P::Outline
    );
    let asks = if shorthand {
        let components = if id == P::Outline {
            super::syntax::split_component_values(value)
        } else {
            super::syntax::split_component_tokens(value)
        };
        components
            .iter()
            .any(|t| super::syntax::keyword_eq(t, "currentcolor"))
            || !components.iter().any(|t| super::parse_color(t).is_some())
    } else {
        super::syntax::split_component_values(value).iter()
            .any(|t| super::syntax::keyword_eq(t, "currentcolor"))
    };
    if bit == CURRENT_COLOR_TEXT_DECOR && style.rare().text_decoration_current_color != asks {
        style.rare_mut().text_decoration_current_color = asks;
    }
    if asks {
        style.rare_mut().current_color_props |= bit;
    } else if style.rare().current_color_props & bit != 0 {
        style.rare_mut().current_color_props &= !bit;
    }
}

/// Resolve every flow-relative box declaration onto its physical side, once,
/// after the cascade — css-logical-1 §4, css-writing-modes-4 §6.4.
///
/// The declarations are replayed IN ORDER, so a later one still wins over an
/// earlier one; what changes is that both are mapped with the element's final
/// `direction` and `writing-mode` instead of whatever those held at the moment
/// each was applied.
pub fn finalize_logical(style: &mut ComputedStyle) {
    use crate::types::*;
    finalize_logical_float_clear(style);
    if style.rare().logical_declarations.is_empty() {
        return;
    }
    let decls = std::mem::take(&mut style.rare_mut().logical_declarations);
    let wm = style.writing_mode;
    let dir = style.direction;
    let i_start = inline_start_side(wm, dir);
    let i_end = opposite(i_start);
    let b_start = block_start_side(wm);
    let b_end = opposite(b_start);
    let horizontal_inline = inline_axis_is_horizontal(wm);

    for declaration in decls {
        match declaration {
            LogicalDeclaration::ContainIntrinsicSize(axis, length, auto) => {
                super::property_defs::set_contain_intrinsic_axis(style, axis, length, auto);
            }
            LogicalDeclaration::Corner(slot, x, y) => match physical_corner(slot, wm, dir) {
                LogicalCornerSlot::TopLeft => {
                    style.border_top_left_radius = x;
                    style.border_top_left_radius_y = y;
                    style.border_radius = style.border_top_left_radius.clone();
                }
                LogicalCornerSlot::TopRight => {
                    style.border_top_right_radius = x;
                    style.border_top_right_radius_y = y;
                }
                LogicalCornerSlot::BottomLeft => {
                    style.border_bottom_left_radius = x;
                    style.border_bottom_left_radius_y = y;
                }
                LogicalCornerSlot::BottomRight => {
                    style.border_bottom_right_radius = x;
                    style.border_bottom_right_radius_y = y;
                }
                _ => {}
            },
            LogicalDeclaration::Length(slot, len) => {
                match slot {
                    LogicalSlot::MarginPhysical(side) => set_margin(style, side, len),
                    LogicalSlot::PaddingPhysical(side) => set_padding(style, side, len),
                    LogicalSlot::InsetPhysical(side) => set_inset(style, side, len),
                    LogicalSlot::ScrollPaddingPhysical(side) => super::scroll_spacing::set(style, true, side, len),
                    LogicalSlot::ScrollPaddingBlockStart => super::scroll_spacing::set(style, true, b_start, len),
                    LogicalSlot::ScrollPaddingBlockEnd => super::scroll_spacing::set(style, true, b_end, len),
                    LogicalSlot::ScrollPaddingInlineStart => super::scroll_spacing::set(style, true, i_start, len),
                    LogicalSlot::ScrollPaddingInlineEnd => super::scroll_spacing::set(style, true, i_end, len),
                    LogicalSlot::ScrollMarginPhysical(side) => super::scroll_spacing::set(style, false, side, len),
                    LogicalSlot::ScrollMarginBlockStart => super::scroll_spacing::set(style, false, b_start, len),
                    LogicalSlot::ScrollMarginBlockEnd => super::scroll_spacing::set(style, false, b_end, len),
                    LogicalSlot::ScrollMarginInlineStart => super::scroll_spacing::set(style, false, i_start, len),
                    LogicalSlot::ScrollMarginInlineEnd => super::scroll_spacing::set(style, false, i_end, len),
                    LogicalSlot::WidthPhysical => style.width = len,
                    LogicalSlot::HeightPhysical => style.height = len,
                    LogicalSlot::MinWidthPhysical => style.min_width = len,
                    LogicalSlot::MinHeightPhysical => style.min_height = len,
                    LogicalSlot::MaxWidthPhysical => style.max_width = len,
                    LogicalSlot::MaxHeightPhysical => style.max_height = len,
                    LogicalSlot::MarginInlineStart => set_margin(style, i_start, len),
                    LogicalSlot::MarginInlineEnd => set_margin(style, i_end, len),
                    LogicalSlot::MarginBlockStart => set_margin(style, b_start, len),
                    LogicalSlot::MarginBlockEnd => set_margin(style, b_end, len),
                    LogicalSlot::PaddingInlineStart => set_padding(style, i_start, len),
                    LogicalSlot::PaddingInlineEnd => set_padding(style, i_end, len),
                    LogicalSlot::PaddingBlockStart => set_padding(style, b_start, len),
                    LogicalSlot::PaddingBlockEnd => set_padding(style, b_end, len),
                    LogicalSlot::InsetInlineStart => set_inset(style, i_start, len),
                    LogicalSlot::InsetInlineEnd => set_inset(style, i_end, len),
                    LogicalSlot::InsetBlockStart => set_inset(style, b_start, len),
                    LogicalSlot::InsetBlockEnd => set_inset(style, b_end, len),
                    LogicalSlot::BorderInlineStartWidth => set_border_width(style, i_start, len),
                    LogicalSlot::BorderInlineEndWidth => set_border_width(style, i_end, len),
                    LogicalSlot::BorderBlockStartWidth => set_border_width(style, b_start, len),
                    LogicalSlot::BorderBlockEndWidth => set_border_width(style, b_end, len),
                    // A size on the inline axis is the WIDTH only while that axis is
                    // horizontal; in a vertical writing mode it is the height.
                    LogicalSlot::InlineSize => {
                        if horizontal_inline {
                            style.width = len
                        } else {
                            style.height = len
                        }
                    }
                    LogicalSlot::BlockSize => {
                        if horizontal_inline {
                            style.height = len
                        } else {
                            style.width = len
                        }
                    }
                    LogicalSlot::MinInlineSize => {
                        if horizontal_inline {
                            style.min_width = len
                        } else {
                            style.min_height = len
                        }
                    }
                    LogicalSlot::MinBlockSize => {
                        if horizontal_inline {
                            style.min_height = len
                        } else {
                            style.min_width = len
                        }
                    }
                    LogicalSlot::MaxInlineSize => {
                        if horizontal_inline {
                            style.max_width = len
                        } else {
                            style.max_height = len
                        }
                    }
                    LogicalSlot::MaxBlockSize => {
                        if horizontal_inline {
                            style.max_height = len
                        } else {
                            style.max_width = len
                        }
                    }
                }
            }
            LogicalDeclaration::Border(decl) => {
                let side = match decl.slot {
                    LogicalBorderSlot::Physical(side) => side,
                    LogicalBorderSlot::InlineStart => i_start,
                    LogicalBorderSlot::InlineEnd => i_end,
                    LogicalBorderSlot::BlockStart => b_start,
                    LogicalBorderSlot::BlockEnd => b_end,
                };
                if let Some(width) = decl.width {
                    set_border_width(style, side, width);
                }
                if let Some(border_style) = decl.style {
                    set_border_style(style, side, border_style);
                }
                if decl.current_color {
                    set_border_color(style, side, style.color);
                } else if let Some(color) = decl.color {
                    set_border_color(style, side, color);
                }
            }
        }
    }
}

pub(super) fn logical_border_property(
    id: properties::PropertyId,
) -> Option<(LogicalBorderSlot, BorderAspect)> {
    use properties::PropertyId::*;
    let slot = match id {
        BorderInlineStartWidth | BorderInlineStartStyle | BorderInlineStartColor => {
            LogicalBorderSlot::InlineStart
        }
        BorderInlineEndWidth | BorderInlineEndStyle | BorderInlineEndColor => {
            LogicalBorderSlot::InlineEnd
        }
        BorderBlockStartWidth | BorderBlockStartStyle | BorderBlockStartColor => {
            LogicalBorderSlot::BlockStart
        }
        BorderBlockEndWidth | BorderBlockEndStyle | BorderBlockEndColor => {
            LogicalBorderSlot::BlockEnd
        }
        _ => return None,
    };
    let aspect = match id {
        BorderInlineStartWidth
        | BorderInlineEndWidth
        | BorderBlockStartWidth
        | BorderBlockEndWidth => BorderAspect::Width,
        BorderInlineStartStyle
        | BorderInlineEndStyle
        | BorderBlockStartStyle
        | BorderBlockEndStyle => BorderAspect::Style,
        _ => BorderAspect::Color,
    };
    Some((slot, aspect))
}

pub(super) fn logical_border_from_style(
    style: &ComputedStyle,
    slot: LogicalBorderSlot,
    aspect: BorderAspect,
) -> LogicalBorderValue {
    let side = match slot {
        LogicalBorderSlot::Physical(side) => side,
        LogicalBorderSlot::InlineStart => inline_start_side(style.writing_mode, style.direction),
        LogicalBorderSlot::InlineEnd => {
            opposite(inline_start_side(style.writing_mode, style.direction))
        }
        LogicalBorderSlot::BlockStart => block_start_side(style.writing_mode),
        LogicalBorderSlot::BlockEnd => opposite(block_start_side(style.writing_mode)),
    };
    let (width, border_style, color) = match side {
        PhysicalSide::Top => (
            &style.border_top_width,
            style.border_top_style,
            style.border_top_color,
        ),
        PhysicalSide::Right => (
            &style.border_right_width,
            style.border_right_style,
            style.border_right_color,
        ),
        PhysicalSide::Bottom => (
            &style.border_bottom_width,
            style.border_bottom_style,
            style.border_bottom_color,
        ),
        PhysicalSide::Left => (
            &style.border_left_width,
            style.border_left_style,
            style.border_left_color,
        ),
    };
    LogicalBorderValue {
        slot,
        width: matches!(aspect, BorderAspect::Width).then(|| width.clone()),
        style: matches!(aspect, BorderAspect::Style).then_some(border_style),
        color: matches!(aspect, BorderAspect::Color).then_some(color),
        current_color: false,
    }
}

pub fn finalize_logical_float_clear(style: &mut ComputedStyle) {
    use crate::types::{Clear, Float, PhysicalSide};

    let inline_start = inline_start_side(style.writing_mode, style.direction);
    let inline_end = opposite(inline_start);
    style.float = match (style.float, inline_start, inline_end) {
        (Float::InlineStart, PhysicalSide::Left, _) => Float::Left,
        (Float::InlineStart, PhysicalSide::Right, _) => Float::Right,
        (Float::InlineEnd, _, PhysicalSide::Left) => Float::Left,
        (Float::InlineEnd, _, PhysicalSide::Right) => Float::Right,
        (Float::InlineStart | Float::InlineEnd, _, _) => Float::None,
        (other, _, _) => other,
    };
    style.clear = match (style.clear, inline_start, inline_end) {
        (Clear::InlineStart, PhysicalSide::Left, _) => Clear::Left,
        (Clear::InlineStart, PhysicalSide::Right, _) => Clear::Right,
        (Clear::InlineEnd, _, PhysicalSide::Left) => Clear::Left,
        (Clear::InlineEnd, _, PhysicalSide::Right) => Clear::Right,
        (Clear::InlineStart | Clear::InlineEnd, _, _) => Clear::None,
        (other, _, _) => other,
    };
}

fn set_margin(s: &mut ComputedStyle, side: crate::types::PhysicalSide, l: CssLength) {
    use crate::types::PhysicalSide as P;
    match side {
        P::Top => s.margin_top = l,
        P::Right => s.margin_right = l,
        P::Bottom => s.margin_bottom = l,
        P::Left => s.margin_left = l,
    }
}
fn set_padding(s: &mut ComputedStyle, side: crate::types::PhysicalSide, l: CssLength) {
    use crate::types::PhysicalSide as P;
    match side {
        P::Top => s.padding_top = l,
        P::Right => s.padding_right = l,
        P::Bottom => s.padding_bottom = l,
        P::Left => s.padding_left = l,
    }
}
fn set_inset(s: &mut ComputedStyle, side: crate::types::PhysicalSide, l: CssLength) {
    use crate::types::PhysicalSide as P;
    match side {
        P::Top => s.top = l,
        P::Right => s.right = l,
        P::Bottom => s.bottom = l,
        P::Left => s.left = l,
    }
}
fn set_border_width(s: &mut ComputedStyle, side: crate::types::PhysicalSide, l: CssLength) {
    use crate::types::PhysicalSide as P;
    match side {
        P::Top => s.border_top_width = l,
        P::Right => s.border_right_width = l,
        P::Bottom => s.border_bottom_width = l,
        P::Left => s.border_left_width = l,
    }
}
fn set_border_style(s: &mut ComputedStyle, side: crate::types::PhysicalSide, v: BorderStyle) {
    use crate::types::PhysicalSide as P;
    match side {
        P::Top => s.border_top_style = v,
        P::Right => s.border_right_style = v,
        P::Bottom => s.border_bottom_style = v,
        P::Left => s.border_left_style = v,
    }
}
fn set_border_color(s: &mut ComputedStyle, side: crate::types::PhysicalSide, c: Color) {
    use crate::types::PhysicalSide as P;
    match side {
        P::Top => s.border_top_color = c,
        P::Right => s.border_right_color = c,
        P::Bottom => s.border_bottom_color = c,
        P::Left => s.border_left_color = c,
    }
}

/// Copy the element's computed `color` into every property that asked for
/// `currentColor`. Called once, after the whole cascade.
pub fn finalize_current_color(style: &mut ComputedStyle) {
    use crate::types::*;
    let mask = style.rare().current_color_props;
    let has_gradient_current_color = style
        .rare()
        .gradient_stops
        .iter()
        .any(|stop| stop.current_color)
        || style
            .rare()
            .additional_background_layers
            .iter()
            .any(|layer| layer.gradient_stops.iter().any(|stop| stop.current_color));
    if mask == 0 && !has_gradient_current_color && !style.rare().accent_current_color {
        return;
    }
    let c = style.color;
    let rare = style.rare_mut();
    for stop in &mut rare.gradient_stops {
        if stop.current_color {
            stop.color = c;
            stop.current_color = false;
        }
    }
    for layer in &mut rare.additional_background_layers {
        for stop in &mut layer.gradient_stops {
            if stop.current_color {
                stop.color = c;
                stop.current_color = false;
            }
        }
    }
    if mask & CURRENT_COLOR_BORDER_TOP != 0 {
        style.border_top_color = c;
    }
    if mask & CURRENT_COLOR_BORDER_RIGHT != 0 {
        style.border_right_color = c;
    }
    if mask & CURRENT_COLOR_BORDER_BOTTOM != 0 {
        style.border_bottom_color = c;
    }
    if mask & CURRENT_COLOR_BORDER_LEFT != 0 {
        style.border_left_color = c;
    }
    if mask & CURRENT_COLOR_OUTLINE != 0 {
        style.outline_color = c;
    }
    if mask & CURRENT_COLOR_BACKGROUND != 0 {
        style.background_color = c;
    }
    if mask & CURRENT_COLOR_TEXT_DECOR != 0 {
        style.text_decoration_color = Some(c);
    }
    if mask & CURRENT_COLOR_CARET != 0 {
        style.caret_color = Some(c);
    }
    if mask & CURRENT_COLOR_SVG_FILL != 0 {
        style.svg_fill = Some(c);
    }
    if mask & CURRENT_COLOR_SVG_STROKE != 0 {
        style.svg_stroke = Some(c);
    }
    if mask & CURRENT_COLOR_SVG_FLOOD != 0 {
        style.rare_mut().svg_flood_color = c;
    }
    if style.rare().accent_current_color {
        style.rare_mut().accent_color = Some(c);
    }
    // The mask has done its job. Clearing it keeps it from riding along into a
    // style that inherits from this one.
    style.rare_mut().current_color_props = 0;
}

pub fn apply_property_by_id_str(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    value: &str,
) {
    if id == properties::PropertyId::All {
        if super::rule::css_wide_keyword(value).is_some() {
            for legacy in [properties::PropertyId::Fill, properties::PropertyId::Stroke] {
                apply_property_by_id_str(style, legacy, value);
            }
            for &longhand in property_defs::get(id).longhands {
                apply_property_by_id_str(style, longhand, value);
            }
        }
        return;
    }
    let _color_context = super::value_parse::enter_color_scheme(&style.color_scheme, false);
    let v = super::rule::css_wide_keyword(value).unwrap_or_else(|| value.trim());
    if super::rule::css_wide_keyword(v).is_none() {
        use properties::PropertyId::*;
        let valid = match id {
            TextDecoration => Some(super::value_parse::parse_text_decoration(v).is_some()),
            TextDecorationLine => Some(super::value_parse::parse_decoration_line(v).is_some()),
            TextDecorationStyle => Some(super::value_parse::parse_decoration_style(v).is_some()),
            TextDecorationColor => Some(super::syntax::keyword_eq(v, "currentcolor") || parse_color(v).is_some()),
            TextDecorationThickness => Some(super::value_parse::parse_decoration_thickness(v).is_some()),
            _ => None,
        };
        if valid == Some(false) { return; }
    }
    if id == properties::PropertyId::BorderSpacing && super::rule::css_wide_keyword(v).is_none() {
        if let Some(pair) = super::value_parse::parse_border_spacing(v) {
            property_defs::set_border_spacing(style, pair);
            note_local_inherited_property(style, id, true);
        }
        return;
    }
    let inherited = property_defs::inherited_property_mask(id);
    if inherited != 0 {
        if v.eq_ignore_ascii_case("inherit")
            || v.eq_ignore_ascii_case("unset")
            || (id == properties::PropertyId::Color && super::syntax::keyword_eq(v, "currentcolor"))
        {
            note_local_inherited_property(style, id, false);
        } else if v.eq_ignore_ascii_case("initial")
            || (!matches!(id, properties::PropertyId::StrokeDasharray | properties::PropertyId::StrokeDashoffset)
                && super::supports::declaration_grammar(id, v)) {
            note_local_inherited_property(style, id, true);
        }
    }
    if v.eq_ignore_ascii_case("inherit") {
        super::fill_stroke::mark_explicit(style, id);
        return;
    }
    let css_wide = ["initial", "unset", "revert", "revert-layer"]
        .iter()
        .any(|keyword| v.eq_ignore_ascii_case(keyword));
    if !css_wide && let Some(limit) = super::value_parse::border_width_limit(id) {
        if limit == 1 {
            if let Some(width) = super::value_parse::parse_border_width(v) {
                apply_length_value(style, id, &width);
            }
            return;
        }
        let parts = super::syntax::split_component_tokens(v);
        if !(1..=limit).contains(&parts.len()) {
            return;
        }
        let Some(values) = parts
            .iter()
            .map(|part| super::value_parse::parse_border_width(part))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let indices = match values.len() {
            1 => [0, 0, 0, 0],
            2 => [0, 1, 0, 1],
            3 => [0, 1, 2, 1],
            _ => [0, 1, 2, 3],
        };
        for (side, &longhand) in property_defs::get(id).longhands.iter().enumerate() {
            apply_length_value(style, longhand, &values[indices[side]]);
        }
        return;
    }
    if !css_wide && id == properties::PropertyId::Outline {
        if let Some(components) = super::value_parse::parse_outline_components(v) {
            property_defs::apply_outline_components(style, components);
        }
        return;
    }
    if !css_wide && super::value_parse::border_declaration_valid(id, v) == Some(false) {
        return;
    }
    if !css_wide {
        if super::fill_stroke::apply(style, id, v) { return; }
        match id {
            properties::PropertyId::StrokeDasharray => {
                if let Some(values) = super::svg_stroke::parse_dasharray(v) {
                    property_defs::set_svg_dasharray(style, values);
                    note_local_inherited_property(style, id, true);
                    note_specified_svg_paint(style, id);
                }
                return;
            }
            properties::PropertyId::StrokeDashoffset => {
                if let Some(value) = super::svg_stroke::parse_distance(v, false) {
                    style.rare_mut().svg_stroke_dashoffset = Some(value);
                    note_local_inherited_property(style, id, true);
                    note_specified_svg_paint(style, id);
                }
                return;
            }
            _ => {}
        }
    }
    note_specified_svg_paint(style, id);
    note_current_color(style, id, v);
    // Same rule as the typed path above — see `apply_css_value`.
    if v.eq_ignore_ascii_case("unset") && properties::is_inherited(id) {
        super::fill_stroke::mark_explicit(style, id);
        return;
    }
    if css_wide {
        reset_to_initial(style, id);
        if v.eq_ignore_ascii_case("initial") || v.eq_ignore_ascii_case("unset") {
            super::fill_stroke::mark_explicit(style, id);
        }
        return;
    }
    if let Some(grammar) = super::value_parse::box_length_grammar(id) {
        let longhands = property_defs::get(id).longhands;
        if longhands.is_empty() {
            if let Some(value) = super::value_parse::parse_box_length(v, grammar) {
                apply_length_value(style, id, &value);
            }
        } else {
            let Some(values) = super::value_parse::parse_box_declaration(id, v) else {
                return;
            };
            let indices = match values.len() {
                1 => [0, 0, 0, 0],
                2 => [0, 1, 0, 1],
                3 => [0, 1, 2, 1],
                _ => [0, 1, 2, 3],
            };
            for (side, &longhand) in longhands.iter().enumerate() {
                apply_length_value(style, longhand, &values[indices[side]]);
            }
        }
        return;
    }
    if super::value_parse::is_radius_property(id)
        && !super::value_parse::radius_declaration_valid(id, v)
    {
        return;
    }
    if let Some(applied) = property_defs::apply_contain_intrinsic_declaration(style, id, v) {
        if applied {
            record_physical_box_declaration(style, id);
        }
        return;
    }
    if let Some(applied) = super::scroll_spacing::apply_physical(style, id, v) {
        if applied { record_physical_box_declaration(style, id); }
        return;
    }
    (property_defs::get(id).apply)(style, v);
    record_physical_box_declaration(style, id);
}

/// Keep physical spacing/inset/size writes ordered with deferred logical writes.
/// Mapping either family early would use a potentially unfinished direction.
pub(crate) fn record_physical_box_declaration(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
) {
    use properties::PropertyId::*;
    if style.rare().logical_declarations.is_empty() {
        return;
    }
    let longhands = property_defs::get(id).longhands;
    if !longhands.is_empty() {
        for &longhand in longhands {
            record_physical_box_declaration(style, longhand);
        }
        return;
    }
    let intrinsic_axis = match id {
        ContainIntrinsicWidth => Some(LogicalSizeAxis::Width),
        ContainIntrinsicHeight => Some(LogicalSizeAxis::Height),
        _ => None,
    };
    if let Some(axis) = intrinsic_axis {
        let (length, auto) = super::property_defs::contain_intrinsic_axis(style, axis);
        let declaration = LogicalDeclaration::ContainIntrinsicSize(axis, length.clone(), auto);
        style.rare_mut().logical_declarations.push(declaration);
        return;
    }
    let border_side = match id {
        BorderTopWidth | BorderTopStyle | BorderTopColor => Some(PhysicalSide::Top),
        BorderRightWidth | BorderRightStyle | BorderRightColor => Some(PhysicalSide::Right),
        BorderBottomWidth | BorderBottomStyle | BorderBottomColor => Some(PhysicalSide::Bottom),
        BorderLeftWidth | BorderLeftStyle | BorderLeftColor => Some(PhysicalSide::Left),
        _ => None,
    };
    if let Some(side) = border_side {
        let (width, border_style, color, color_bit) = match side {
            PhysicalSide::Top => (
                &style.border_top_width,
                style.border_top_style,
                style.border_top_color,
                CURRENT_COLOR_BORDER_TOP,
            ),
            PhysicalSide::Right => (
                &style.border_right_width,
                style.border_right_style,
                style.border_right_color,
                CURRENT_COLOR_BORDER_RIGHT,
            ),
            PhysicalSide::Bottom => (
                &style.border_bottom_width,
                style.border_bottom_style,
                style.border_bottom_color,
                CURRENT_COLOR_BORDER_BOTTOM,
            ),
            PhysicalSide::Left => (
                &style.border_left_width,
                style.border_left_style,
                style.border_left_color,
                CURRENT_COLOR_BORDER_LEFT,
            ),
        };
        let is_width = matches!(
            id,
            BorderTopWidth | BorderRightWidth | BorderBottomWidth | BorderLeftWidth
        );
        let is_style = matches!(
            id,
            BorderTopStyle | BorderRightStyle | BorderBottomStyle | BorderLeftStyle
        );
        let is_color = matches!(
            id,
            BorderTopColor | BorderRightColor | BorderBottomColor | BorderLeftColor
        );
        let declaration = LogicalBorderValue {
            slot: LogicalBorderSlot::Physical(side),
            width: is_width.then(|| width.clone()),
            style: is_style.then_some(border_style),
            color: is_color.then_some(color),
            current_color: is_color && style.rare().current_color_props & color_bit != 0,
        };
        style
            .rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::Border(declaration));
        return;
    }
    let corner = match id {
        BorderTopLeftRadius => Some((
            LogicalCornerSlot::TopLeft,
            &style.border_top_left_radius,
            &style.border_top_left_radius_y,
        )),
        BorderTopRightRadius => Some((
            LogicalCornerSlot::TopRight,
            &style.border_top_right_radius,
            &style.border_top_right_radius_y,
        )),
        BorderBottomLeftRadius => Some((
            LogicalCornerSlot::BottomLeft,
            &style.border_bottom_left_radius,
            &style.border_bottom_left_radius_y,
        )),
        BorderBottomRightRadius => Some((
            LogicalCornerSlot::BottomRight,
            &style.border_bottom_right_radius,
            &style.border_bottom_right_radius_y,
        )),
        _ => None,
    };
    if let Some((slot, x, y)) = corner {
        let declaration = LogicalDeclaration::Corner(slot, x.clone(), y.clone());
        style.rare_mut().logical_declarations.push(declaration);
        return;
    }
    let (slot, value) = match id {
        MarginTop => (
            LogicalSlot::MarginPhysical(PhysicalSide::Top),
            style.margin_top.clone(),
        ),
        MarginRight => (
            LogicalSlot::MarginPhysical(PhysicalSide::Right),
            style.margin_right.clone(),
        ),
        MarginBottom => (
            LogicalSlot::MarginPhysical(PhysicalSide::Bottom),
            style.margin_bottom.clone(),
        ),
        MarginLeft => (
            LogicalSlot::MarginPhysical(PhysicalSide::Left),
            style.margin_left.clone(),
        ),
        PaddingTop => (
            LogicalSlot::PaddingPhysical(PhysicalSide::Top),
            style.padding_top.clone(),
        ),
        PaddingRight => (
            LogicalSlot::PaddingPhysical(PhysicalSide::Right),
            style.padding_right.clone(),
        ),
        PaddingBottom => (
            LogicalSlot::PaddingPhysical(PhysicalSide::Bottom),
            style.padding_bottom.clone(),
        ),
        PaddingLeft => (
            LogicalSlot::PaddingPhysical(PhysicalSide::Left),
            style.padding_left.clone(),
        ),
        Top => (
            LogicalSlot::InsetPhysical(PhysicalSide::Top),
            style.top.clone(),
        ),
        Right => (
            LogicalSlot::InsetPhysical(PhysicalSide::Right),
            style.right.clone(),
        ),
        Bottom => (
            LogicalSlot::InsetPhysical(PhysicalSide::Bottom),
            style.bottom.clone(),
        ),
        Left => (
            LogicalSlot::InsetPhysical(PhysicalSide::Left),
            style.left.clone(),
        ),
        ScrollPaddingTop => (LogicalSlot::ScrollPaddingPhysical(PhysicalSide::Top), style.scroll_padding_top.clone()),
        ScrollPaddingRight => (LogicalSlot::ScrollPaddingPhysical(PhysicalSide::Right), style.scroll_padding_right.clone()),
        ScrollPaddingBottom => (LogicalSlot::ScrollPaddingPhysical(PhysicalSide::Bottom), style.scroll_padding_bottom.clone()),
        ScrollPaddingLeft => (LogicalSlot::ScrollPaddingPhysical(PhysicalSide::Left), style.scroll_padding_left.clone()),
        ScrollMarginTop => (LogicalSlot::ScrollMarginPhysical(PhysicalSide::Top), style.scroll_margin_top.clone()),
        ScrollMarginRight => (LogicalSlot::ScrollMarginPhysical(PhysicalSide::Right), style.scroll_margin_right.clone()),
        ScrollMarginBottom => (LogicalSlot::ScrollMarginPhysical(PhysicalSide::Bottom), style.scroll_margin_bottom.clone()),
        ScrollMarginLeft => (LogicalSlot::ScrollMarginPhysical(PhysicalSide::Left), style.scroll_margin_left.clone()),
        Width => (LogicalSlot::WidthPhysical, style.width.clone()),
        Height => (LogicalSlot::HeightPhysical, style.height.clone()),
        MinWidth => (LogicalSlot::MinWidthPhysical, style.min_width.clone()),
        MinHeight => (LogicalSlot::MinHeightPhysical, style.min_height.clone()),
        MaxWidth => (LogicalSlot::MaxWidthPhysical, style.max_width.clone()),
        MaxHeight => (LogicalSlot::MaxHeightPhysical, style.max_height.clone()),
        _ => return,
    };
    style
        .rare_mut()
        .logical_declarations
        .push(LogicalDeclaration::Length(slot, value));
}

thread_local! {
    static CSS_INITIAL_STYLE: ComputedStyle = ComputedStyle::default();
}

pub(crate) fn initial_border_width() -> CssLength {
    CssLength::Px(ComputedStyle::INITIAL_BORDER_WIDTH_PX)
}

/// Reset a property to its initial value, descending into a SHORTHAND's
/// longhands.
///
/// ⛔ A shorthand owns no storage, so its `copy` is a no-op — resetting it
/// through `copy` silently did NOTHING. `flex: initial` left the item's grow,
/// shrink and basis exactly as they were instead of returning them to
/// `0 1 auto`. Only the longhands hold the values, so only they can be reset.
pub(super) fn reset_to_initial(style: &mut ComputedStyle, id: properties::PropertyId) {
    use properties::PropertyId;
    let def = property_defs::get(id);
    if matches!(id, PropertyId::Fill | PropertyId::Stroke) {
        CSS_INITIAL_STYLE.with(|initial| super::fill_stroke::copy_legacy(style, initial, id));
    }
    if !def.longhands.is_empty() {
        for &lh in def.longhands {
            reset_to_initial(style, lh);
        }
        return;
    }
    if let Some((slot, aspect)) = logical_border_property(id) {
        CSS_INITIAL_STYLE.with(|initial| {
            let mut value = logical_border_from_style(initial, slot, aspect);
            value.current_color = matches!(aspect, BorderAspect::Color);
            style
                .rare_mut()
                .logical_declarations
                .push(LogicalDeclaration::Border(value));
        });
        return;
    }
    let size_slot = match id {
        PropertyId::InlineSize => Some((LogicalSlot::InlineSize, PropertyId::Width)),
        PropertyId::BlockSize => Some((LogicalSlot::BlockSize, PropertyId::Height)),
        PropertyId::MinInlineSize => Some((LogicalSlot::MinInlineSize, PropertyId::MinWidth)),
        PropertyId::MinBlockSize => Some((LogicalSlot::MinBlockSize, PropertyId::MinHeight)),
        PropertyId::MaxInlineSize => Some((LogicalSlot::MaxInlineSize, PropertyId::MaxWidth)),
        PropertyId::MaxBlockSize => Some((LogicalSlot::MaxBlockSize, PropertyId::MaxHeight)),
        _ => None,
    };
    if let Some((slot, physical)) = size_slot {
        CSS_INITIAL_STYLE.with(|initial| {
            let value = match physical {
                PropertyId::Width => &initial.width,
                PropertyId::Height => &initial.height,
                PropertyId::MinWidth => &initial.min_width,
                PropertyId::MinHeight => &initial.min_height,
                PropertyId::MaxWidth => &initial.max_width,
                PropertyId::MaxHeight => &initial.max_height,
                _ => unreachable!(),
            };
            style
                .rare_mut()
                .logical_declarations
                .push(LogicalDeclaration::Length(slot, value.clone()));
        });
        return;
    }
    if matches!(
        id,
        PropertyId::MarginBlockStart
            | PropertyId::ScrollMarginBlockStart
            | PropertyId::ScrollMarginBlockEnd
            | PropertyId::ScrollMarginInlineStart
            | PropertyId::ScrollMarginInlineEnd
            | PropertyId::MarginBlockEnd
            | PropertyId::MarginInlineStart
            | PropertyId::MarginInlineEnd
            | PropertyId::PaddingBlockStart
            | PropertyId::PaddingBlockEnd
            | PropertyId::PaddingInlineStart
            | PropertyId::PaddingInlineEnd
            | PropertyId::BorderStartStartRadius
            | PropertyId::BorderStartEndRadius
            | PropertyId::BorderEndStartRadius
            | PropertyId::BorderEndEndRadius
    ) {
        // Logical declarations are applied after cascade, once writing mode is
        // known. Queue the initial value too, so it supersedes an earlier one.
        (def.apply)(style, "0");
        return;
    }
    if matches!(
        id,
        PropertyId::InsetBlockStart
            | PropertyId::ScrollPaddingBlockStart
            | PropertyId::ScrollPaddingBlockEnd
            | PropertyId::ScrollPaddingInlineStart
            | PropertyId::ScrollPaddingInlineEnd
            | PropertyId::InsetBlockEnd
            | PropertyId::InsetInlineStart
            | PropertyId::InsetInlineEnd
    ) {
        (def.apply)(style, "auto");
        return;
    }
    CSS_INITIAL_STYLE.with(|initial| (def.copy)(style, initial));
    if matches!(
        id,
        PropertyId::BorderTopColor
            | PropertyId::BorderRightColor
            | PropertyId::BorderBottomColor
            | PropertyId::BorderLeftColor
    ) {
        note_current_color(style, id, "currentcolor");
    }
    record_physical_box_declaration(style, id);
}

pub(super) fn note_specified_svg_paint(style: &mut ComputedStyle, id: properties::PropertyId) {
    use properties::PropertyId::*;
    match id {
        Fill => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_FILL,
        Stroke => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_STROKE,
        StrokeWidth => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_STROKE_WIDTH,
        StrokeDasharray => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_DASHARRAY,
        StrokeDashoffset => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_DASHOFFSET,
        FloodColor => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_FLOOD_COLOR,
        FloodOpacity => style.rare_mut().specified_svg_paint_props |= SPECIFIED_SVG_FLOOD_OPACITY,
        _ => {}
    }
}

/// Declaration ownership is separate from the value: equal local values still
/// stop inheritance, while rollback restores the earlier owner's metadata.
pub(crate) fn note_local_inherited_property(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    local: bool,
) {
    let mask = property_defs::inherited_property_mask(id);
    if mask == 0 {
        return;
    }
    let current = style.local_inherited_properties;
    let updated = if local {
        current | mask
    } else {
        current & !mask
    };
    if current != updated {
        style.local_inherited_properties = updated;
    }
}

/// Backward-compat wrapper — accepts &str directly.
pub fn apply_property_by_id(style: &mut ComputedStyle, id: properties::PropertyId, value: &str) {
    apply_property_by_id_str(style, id, value);
}

// ── Typed value application (fast paths for pre-parsed values) ────────────

fn apply_length_value(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    l: &crate::types::CssLength,
) -> bool {
    use properties::PropertyId::*;
    if let Some((slot, BorderAspect::Width)) = logical_border_property(id) {
        style
            .rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::Border(LogicalBorderValue {
                slot,
                width: Some(l.clone()),
                style: None,
                color: None,
                current_color: false,
            }));
        return true;
    }
    match id {
        BorderTopLeftRadius => {
            style.border_top_left_radius = l.clone();
            style.border_top_left_radius_y = l.clone();
            style.border_radius = l.clone();
        }
        BorderTopRightRadius => {
            style.border_top_right_radius = l.clone();
            style.border_top_right_radius_y = l.clone();
        }
        BorderBottomLeftRadius => {
            style.border_bottom_left_radius = l.clone();
            style.border_bottom_left_radius_y = l.clone();
        }
        BorderBottomRightRadius => {
            style.border_bottom_right_radius = l.clone();
            style.border_bottom_right_radius_y = l.clone();
        }
        BorderStartStartRadius
        | BorderStartEndRadius
        | BorderEndStartRadius
        | BorderEndEndRadius => {
            let slot = match id {
                BorderStartStartRadius => LogicalCornerSlot::StartStart,
                BorderStartEndRadius => LogicalCornerSlot::StartEnd,
                BorderEndStartRadius => LogicalCornerSlot::EndStart,
                _ => LogicalCornerSlot::EndEnd,
            };
            style
                .rare_mut()
                .logical_declarations
                .push(LogicalDeclaration::Corner(slot, l.clone(), l.clone()));
            return true;
        }
        Width => style.width = l.clone(),
        Height => style.height = l.clone(),
        MinWidth => style.min_width = l.clone(),
        MinHeight => style.min_height = l.clone(),
        MaxWidth => style.max_width = l.clone(),
        MaxHeight => style.max_height = l.clone(),
        MarginTop => style.margin_top = l.clone(),
        MarginRight => style.margin_right = l.clone(),
        MarginBottom => style.margin_bottom = l.clone(),
        MarginLeft => style.margin_left = l.clone(),
        PaddingTop => style.padding_top = l.clone(),
        PaddingRight => style.padding_right = l.clone(),
        PaddingBottom => style.padding_bottom = l.clone(),
        PaddingLeft => style.padding_left = l.clone(),
        BorderTopWidth => style.border_top_width = l.clone(),
        BorderRightWidth => style.border_right_width = l.clone(),
        BorderBottomWidth => style.border_bottom_width = l.clone(),
        BorderLeftWidth => style.border_left_width = l.clone(),
        Top => style.top = l.clone(),
        Right => style.right = l.clone(),
        Bottom => style.bottom = l.clone(),
        Left => style.left = l.clone(),
        MarginBlockStart | MarginBlockEnd | MarginInlineStart | MarginInlineEnd
        | PaddingBlockStart | PaddingBlockEnd | PaddingInlineStart | PaddingInlineEnd
        | InsetBlockStart | InsetBlockEnd | InsetInlineStart | InsetInlineEnd | InlineSize
        | BlockSize | MinInlineSize | MinBlockSize | MaxInlineSize | MaxBlockSize => {
            let slot = match id {
                MarginBlockStart => LogicalSlot::MarginBlockStart,
                MarginBlockEnd => LogicalSlot::MarginBlockEnd,
                MarginInlineStart => LogicalSlot::MarginInlineStart,
                MarginInlineEnd => LogicalSlot::MarginInlineEnd,
                PaddingBlockStart => LogicalSlot::PaddingBlockStart,
                PaddingBlockEnd => LogicalSlot::PaddingBlockEnd,
                PaddingInlineStart => LogicalSlot::PaddingInlineStart,
                PaddingInlineEnd => LogicalSlot::PaddingInlineEnd,
                InsetBlockStart => LogicalSlot::InsetBlockStart,
                InsetBlockEnd => LogicalSlot::InsetBlockEnd,
                InsetInlineStart => LogicalSlot::InsetInlineStart,
                InsetInlineEnd => LogicalSlot::InsetInlineEnd,
                InlineSize => LogicalSlot::InlineSize,
                BlockSize => LogicalSlot::BlockSize,
                MinInlineSize => LogicalSlot::MinInlineSize,
                MinBlockSize => LogicalSlot::MinBlockSize,
                MaxInlineSize => LogicalSlot::MaxInlineSize,
                MaxBlockSize => LogicalSlot::MaxBlockSize,
                _ => unreachable!(),
            };
            style
                .rare_mut()
                .logical_declarations
                .push(LogicalDeclaration::Length(slot, l.clone()));
        }
        FlexBasis => style.flex_basis = l.clone(),
        // Retain symbolic units; cascade finalization resolves against the parent.
        FontSize => style.font_size = l.clone(),
        LineHeight => style.line_height = l.clone(),
        LetterSpacing => style.letter_spacing = l.clone(),
        WordSpacing => style.word_spacing = l.clone(),
        TextIndent => style.text_indent = l.clone(),
        Gap => {
            style.row_gap = l.clone();
            style.column_gap = l.clone();
            style.gap = l.clone();
        }
        RowGap => {
            style.row_gap = l.clone();
            style.gap = l.clone();
        }
        ColumnGap => style.column_gap = l.clone(),
        OutlineWidth => style.outline_width = l.clone(),
        OutlineOffset => style.outline_offset = l.clone(),
        TextDecorationThickness => super::value_parse::set_decoration_thickness(style, l.clone(), false),
        TextUnderlineOffset => style.text_underline_offset = l.clone(),
        _ => return false, // Unhandled — caller falls back to string path
    }
    record_physical_box_declaration(style, id);
    true
}

fn apply_color_value(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    c: &crate::types::Color,
) -> bool {
    use properties::PropertyId::*;
    if let Some((slot, BorderAspect::Color)) = logical_border_property(id) {
        style
            .rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::Border(LogicalBorderValue {
                slot,
                width: None,
                style: None,
                color: Some(*c),
                current_color: false,
            }));
        return true;
    }
    match id {
        Color => style.color = *c,
        Background => property_defs::apply_solid_background_color(style, *c),
        BackgroundColor => style.background_color = *c,
        BorderTopColor => style.border_top_color = *c,
        BorderRightColor => style.border_right_color = *c,
        BorderBottomColor => style.border_bottom_color = *c,
        BorderLeftColor => style.border_left_color = *c,
        OutlineColor => style.outline_color = *c,
        CaretColor => style.caret_color = Some(*c),
        TextDecorationColor => style.text_decoration_color = Some(*c),
        ColumnRuleColor => style.column_rule_color = *c,
        AccentColor => {
            if style.rare().accent_color != Some(*c) || style.rare().accent_current_color {
                let rare = style.rare_mut();
                rare.accent_color = Some(*c);
                rare.accent_current_color = false;
            }
        }
        Fill => {
            style.rare_mut().svg_fill_paint = None;
            style.svg_fill = Some(*c);
        }
        Stroke => {
            style.rare_mut().svg_stroke_paint = None;
            style.svg_stroke = Some(*c);
        }
        FloodColor => style.rare_mut().svg_flood_color = *c,
        _ => return false,
    }
    record_physical_box_declaration(style, id);
    true
}

fn apply_number_value(style: &mut ComputedStyle, id: properties::PropertyId, n: f32) -> bool {
    use properties::PropertyId::*;
    match id {
        Opacity => {
            if style.rare().calculated_opacity.is_some() {
                style.rare_mut().calculated_opacity = None;
            }
            style.opacity = super::calc::calculated_opacity(f64::from(n), false);
        }
        FloodOpacity => style.rare_mut().svg_flood_opacity = n.clamp(0.0, 1.0),
        FlexGrow => style.flex_grow = n,
        FlexShrink => style.flex_shrink = n,
        FontStretch => style.font_stretch = n,
        _ => return false,
    }
    true
}

pub(crate) fn apply_integer_value(style: &mut ComputedStyle, id: properties::PropertyId, n: i32) -> bool {
    use properties::PropertyId::*;
    match id {
        ZIndex => {
            style.z_index = n;
            style.z_index_is_auto = false;
            if style.rare().calculated_z_index.is_some() {
                style.rare_mut().calculated_z_index = None;
            }
        }
        Order => {
            style.order = n;
            if style.rare().calculated_order.is_some() {
                style.rare_mut().calculated_order = None;
            }
        }
        _ => return false,
    }
    true
}

pub(crate) fn apply_integer_calculation(
    style: &mut ComputedStyle, id: properties::PropertyId, node: std::sync::Arc<CalcNode>,
) {
    match id {
        properties::PropertyId::Order => style.rare_mut().calculated_order = Some(node),
        properties::PropertyId::ZIndex => {
            style.rare_mut().calculated_z_index = Some(node);
            style.z_index_is_auto = false;
        }
        _ => {}
    }
}

pub(crate) fn finalize_calculated_scalars(
    style: &mut ComputedStyle, font: f32, root_font: f32, vw: f32, vh: f32,
    query: QueryContainerSizes,
) {
    if style.rare().calculated_order.is_none() && style.rare().calculated_z_index.is_none()
        && style.rare().calculated_opacity.is_none() {
        return;
    }
    let axes = ViewportAxes::from(style.writing_mode);
    let rare = style.rare_mut();
    let order = rare.calculated_order.take();
    let z_index = rare.calculated_z_index.take();
    let opacity = rare.calculated_opacity.take();
    let resolve = |node: &CalcNode| node.resolve_font_query_vp_wide_in(
        font, 0.0, root_font, vw, vh, query, &FontRelativeMetrics::default(), axes);
    if let Some(node) = order { style.order = super::calc::calculated_integer(resolve(&node)); }
    if let Some(node) = z_index {
        style.z_index = super::calc::calculated_integer(resolve(&node));
        style.z_index_is_auto = false;
    }
    if let Some((node, percentage)) = opacity {
        style.opacity = super::calc::calculated_opacity(resolve(&node), percentage);
    }
}

#[cfg(test)]
pub(crate) fn finalize_calculated_integers(
    style: &mut ComputedStyle, font: f32, root_font: f32, vw: f32, vh: f32,
    query: QueryContainerSizes,
) {
    finalize_calculated_scalars(style, font, root_font, vw, vh, query);
}

/// Parse a CSS `filter` value string into `CssFilters`.
pub fn parse_css_filter(v: &str) -> crate::types::CssFilters {
    parse_css_filter_with_current_color(v, crate::types::Color::BLACK)
}

pub fn parse_css_filter_with_current_color(
    v: &str,
    current_color: crate::types::Color,
) -> crate::types::CssFilters {
    parse_css_filter_checked(v, current_color).unwrap_or_default()
}

pub(crate) fn parse_css_filter_checked(
    v: &str,
    current_color: crate::types::Color,
) -> Option<crate::types::CssFilters> {
    let initial_font = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
    parse_css_filter_resolved(v, current_color, &|length| {
        length.resolve_vp(initial_font, 0.0, initial_font, 0.0, 0.0)
    })
}

pub(crate) fn finalize_filter_values(
    style: &mut crate::types::ComputedStyle,
    resolve_length: &impl Fn(&crate::types::CssLength) -> f32,
) {
    let _color_context = super::value_parse::enter_color_scheme(&style.color_scheme, true);
    if !style.rare().filter.is_empty() {
        if let Some(filters) =
            parse_css_filter_resolved(&style.rare().filter, style.color, resolve_length)
        {
            style.rare_mut().filter = filters.to_css();
            style.css_filter = filters;
        }
    }
    if !style.rare().backdrop_filter.is_empty() {
        if let Some(filters) =
            parse_css_filter_resolved(&style.rare().backdrop_filter, style.color, resolve_length)
        {
            style.rare_mut().backdrop_filter = filters.to_css();
        }
    }
}

pub(crate) fn parse_css_filter_resolved(
    v: &str,
    current_color: crate::types::Color,
    resolve_length: &impl Fn(&crate::types::CssLength) -> f32,
) -> Option<crate::types::CssFilters> {
    use crate::types::{CssFilters, FilterOp};
    fn filter_number(arg: &str, default: f32) -> Option<f32> {
        let arg = arg.trim();
        if arg.is_empty() {
            return Some(default);
        }
        let value = if super::is_math_function(arg) {
            super::parse_math_alpha(arg)?
        } else {
            let (number, unit) = super::syntax::number_and_unit(arg)?;
            match unit.as_ref() {
                "" => number,
                "%" => number / 100.0,
                _ => return None,
            }
        };
        (value.is_finite() && (value >= 0.0 || super::is_math_function(arg)))
            .then_some(value.max(0.0))
    }
    fn clamped_unit(arg: &str, default: f32) -> Option<f32> {
        filter_number(arg, default).map(|n| n.min(1.0))
    }
    let filter_length_px = |arg: &str, default: f32| -> Option<f32> {
        let arg = arg.trim();
        if arg.is_empty() {
            return Some(default);
        }
        let length = if super::is_math_function(arg) {
            super::calc::parse_math_length_without_percentage(arg)?
        } else {
            let (number, unit) = super::syntax::number_and_unit(arg)?;
            if !number.is_finite() || (unit.is_empty() && number != 0.0) {
                return None;
            }
            crate::css::value_parse::parse_length_checked(arg)?
        };
        if length.is_auto()
            || length.has_percentage()
            || matches!(
                length,
                crate::types::CssLength::None
                    | crate::types::CssLength::Content
                    | crate::types::CssLength::Stretch
            )
        {
            return None;
        }
        let value = resolve_length(&length);
        value.is_finite().then_some(value)
    };
    fn filter_angle_deg(arg: &str, default: f32) -> Option<f32> {
        let arg = arg.trim();
        if arg.is_empty() {
            return Some(default);
        }
        if super::is_math_function(arg) {
            return super::parse_math_angle_deg(arg);
        }
        let (number, unit) = super::syntax::number_and_unit(arg)?;
        let value = if unit.eq_ignore_ascii_case("turn") { number * 360.0 }
            else if unit.eq_ignore_ascii_case("grad") { number * 0.9 }
            else if unit.eq_ignore_ascii_case("rad") { number.to_degrees() }
            else if unit.eq_ignore_ascii_case("deg") || (unit.is_empty() && number == 0.0) { number }
            else { return None };
        value.is_finite().then_some(value)
    }
    let mut ops = Vec::new();
    if super::syntax::keyword_eq(v.trim(), "none") {
        return Some(CssFilters::default());
    }
    if v.trim().is_empty() {
        return None;
    }
    let mut rest = v.trim();
    while !rest.is_empty() {
        rest = &rest[super::syntax::trivia_prefix(rest).0..];
        if rest.is_empty() {
            break;
        }
        let (func, body_start, true) = super::syntax::name_token(rest)? else { return None };
        let (body, end) = super::syntax::function_body(rest, body_start)?;
        rest = &rest[end..];
        let arguments = super::syntax::split_component_tokens(body);
        let arg_str = if func.eq_ignore_ascii_case("drop-shadow") {
            body
        } else {
            match arguments.as_slice() {
                [] => "",
                [argument] => argument,
                _ => return None,
            }
        };
        let func = func.to_ascii_lowercase();
        match func.as_str() {
            "blur" => {
                let radius = filter_length_px(arg_str, 0.0)?;
                if radius < 0.0 && !super::is_math_function(arg_str.trim()) {
                    return None;
                }
                ops.push(FilterOp::Blur(radius.max(0.0)));
            }
            "brightness" => ops.push(FilterOp::Brightness(filter_number(arg_str, 1.0)?)),
            "contrast" => ops.push(FilterOp::Contrast(filter_number(arg_str, 1.0)?)),
            "grayscale" => ops.push(FilterOp::Grayscale(clamped_unit(arg_str, 1.0)?)),
            "hue-rotate" => ops.push(FilterOp::HueRotate(filter_angle_deg(arg_str, 0.0)?)),
            "invert" => ops.push(FilterOp::Invert(clamped_unit(arg_str, 1.0)?)),
            "opacity" => ops.push(FilterOp::Opacity(clamped_unit(arg_str, 1.0)?)),
            "saturate" => ops.push(FilterOp::Saturate(filter_number(arg_str, 1.0)?)),
            "sepia" => ops.push(FilterOp::Sepia(clamped_unit(arg_str, 1.0)?)),
            "drop-shadow" => {
                let parts = arguments;
                let mut lengths = Vec::new();
                let mut color = None;
                for part in parts {
                    if color.is_none() {
                        if let Some(c) = if super::syntax::keyword_eq(part, "currentcolor") {
                            Some(current_color)
                        } else {
                            parse_color(part)
                        } {
                            color = Some(c);
                            continue;
                        }
                    }
                    let mut length = filter_length_px(part, 0.0)?;
                    if lengths.len() == 2 && length < 0.0 {
                        if !super::is_math_function(part) {
                            return None;
                        }
                        length = 0.0;
                    }
                    lengths.push(length);
                }
                if lengths.len() < 2 || lengths.len() > 3 {
                    return None;
                }
                ops.push(FilterOp::DropShadow {
                    dx: lengths[0],
                    dy: lengths[1],
                    blur: lengths.get(2).copied().unwrap_or(0.0),
                    color: color.unwrap_or(current_color),
                });
            }
            _ => return None,
        }
    }
    (!ops.is_empty()).then_some(CssFilters { ops })
}

/// Resolve `var(--name)` and `var(--name, fallback)` references in a CSS value.
/// Variables in the map are pre-resolved by `pre_resolve_variables`, so one pass suffices.
/// Any still-unresolved var() (unknown custom property with no fallback) is
/// preserved so the caller can discard the whole declaration. Substituting an
/// empty string into a larger value like `calc(100% / var(--n))` corrupts valid
/// CSS into a different invalid value, which then may parse as `auto`/zero.
pub fn resolve_var_references(val: &str, variables: &HashMap<String, String>) -> String {
    if !contains_var_function(val) {
        return val.to_string();
    }
    let mut result = resolve_var_pass(val, variables);
    // Iterate to resolve chained vars (var(--a) → var(--b) → value).
    // Max 10 iterations to prevent infinite loops from circular refs.
    for _ in 0..10 {
        if !contains_var_function(&result) {
            return result;
        }
        let next = resolve_var_pass(&result, variables);
        if next == result {
            break;
        } // no progress — unresolvable
        result = next;
    }
    result
}

pub(crate) fn resolve_var_references_for_color_scheme(
    val: &str,
    variables: &HashMap<String, String>,
    color_scheme: &str,
) -> String {
    let resolved = resolve_var_references(val, variables);
    let resolved = if contains_env_function(&resolved) {
        super::value_parse::resolve_environment_functions(&resolved).unwrap_or_default()
    } else {
        resolved
    };
    resolve_light_dark_functions(&resolved, color_scheme)
}

pub(crate) fn contains_env_function(value: &str) -> bool {
    (value
        .as_bytes()
        .windows(4)
        .any(|part| part.eq_ignore_ascii_case(b"env("))
        || value.contains('\\'))
        && super::syntax::find_function(value, "env").is_some()
}

pub(crate) fn value_needs_substitution(value: &str) -> bool {
    contains_var_function(value)
        || contains_env_function(value)
        || contains_light_dark_function(value)
}

fn contains_light_dark_function(value: &str) -> bool {
    (value
        .as_bytes()
        .windows(b"light-dark(".len())
        .any(|part| part.eq_ignore_ascii_case(b"light-dark("))
        || value.contains('\\'))
        && super::syntax::find_function(value, "light-dark").is_some()
}

pub(crate) fn value_mentions_revert(value: &str) -> bool {
    value
        .as_bytes()
        .windows(b"revert".len())
        .any(|part| part.eq_ignore_ascii_case(b"revert"))
        || value.contains('\\') && super::syntax::contains_identifier(value, &["revert", "revert-layer"])
}

pub(crate) fn resolve_light_dark_functions(val: &str, color_scheme: &str) -> String {
    let dark = super::value_parse::color_scheme_context().unwrap_or_else(|| {
        super::value_parse::used_dark_scheme(color_scheme, crate::css::color_scheme_preference())
    });
    if !contains_light_dark_function(val) {
        return val.to_string();
    }
    resolve_light_dark_components(val, dark, 0)
}

#[cfg(test)]
fn resolve_light_dark_functions_with_preference(
    val: &str,
    color_scheme: &str,
    preference: crate::css::ColorSchemePreference,
) -> String {
    if !contains_light_dark_function(val) {
        return val.to_string();
    }
    let prefer_dark = super::value_parse::used_dark_scheme(color_scheme, preference);
    resolve_light_dark_components(val, prefer_dark, 0)
}

const MAX_COLOR_SCHEME_SUBSTITUTION_DEPTH: usize = 128;

fn resolve_light_dark_components(val: &str, prefer_dark: bool, depth: usize) -> String {
    if depth >= MAX_COLOR_SCHEME_SUBSTITUTION_DEPTH {
        return val.to_string();
    }
    let mut out = super::syntax::ComponentWriter::default();
    let mut rest = val;
    while let Some((start, body_start)) = super::syntax::find_function(rest, "light-dark") {
        out.push(&rest[..start]);
        let Some((inner, end)) = super::syntax::function_body(rest, body_start) else {
            out.push(&rest[start..]);
            return out.finish();
        };
        let mut commas = super::syntax::top_level_delimiters(inner, b',');
        if let Some(comma) = commas.next().filter(|_| commas.next().is_none()) {
            let light =
                resolve_light_dark_components(inner[..comma].trim(), prefer_dark, depth + 1);
            let dark =
                resolve_light_dark_components(inner[comma + 1..].trim(), prefer_dark, depth + 1);
            let colors = parse_color(&light).is_some() && parse_color(&dark).is_some();
            let images = !colors && super::supports::image(&light) && super::supports::image(&dark);
            if colors || images {
                out.push(if prefer_dark { &dark } else { &light });
            } else {
                out.push(&rest[start..end]);
            }
        } else {
            out.push(&rest[start..end]);
        }
        rest = &rest[end..];
    }
    out.push(rest);
    out.finish()
}

#[cfg(test)]
mod light_dark_tests {
    use super::*;
    use crate::css::ColorSchemePreference::{Dark, Light};

    #[test]
    fn light_dark_uses_preference_when_both_schemes_are_supported() {
        assert_eq!(
            resolve_light_dark_functions_with_preference(
                "light-dark(white, black)",
                "light dark",
                Dark
            ),
            "black"
        );
        assert_eq!(
            resolve_light_dark_functions_with_preference(
                "light-dark(white, black)",
                "dark light",
                Light
            ),
            "white"
        );
    }

    #[test]
    fn light_dark_respects_single_scheme_and_normal_fallback() {
        assert_eq!(
            resolve_light_dark_functions_with_preference("light-dark(white, black)", "light", Dark),
            "white"
        );
        assert_eq!(
            resolve_light_dark_functions_with_preference("light-dark(white, black)", "dark", Light),
            "black"
        );
        assert_eq!(
            resolve_light_dark_functions_with_preference(
                "light-dark(white, black)",
                "normal",
                Dark
            ),
            "white"
        );
    }

    #[test]
    fn light_dark_function_name_is_case_insensitive() {
        assert_eq!(
            resolve_light_dark_functions_with_preference("LIGHT-DARK(white, black)", "dark", Light),
            "black"
        );
    }

    #[test]
    fn light_dark_substitution_uses_component_tokens() {
        for (source, expected) in [
            (r"light-\64 ark(white, black)", "black"),
            (
                "light-dark(red, light-dark(blue, rgb(1, 2, 3)))",
                "rgb(1, 2, 3)",
            ),
            (
                r#""light-dark(white, black)""#,
                r#""light-dark(white, black)""#,
            ),
            (
                "url(light-dark(white,black))",
                "url(light-dark(white,black))",
            ),
            ("light-dark(red, nonsense)", "light-dark(red, nonsense)"),
            (
                "light-dark(red, blue, green)",
                "light-dark(red, blue, green)",
            ),
        ] {
            assert_eq!(
                resolve_light_dark_functions_with_preference(source, "dark", Light),
                expected
            );
        }
    }
}

pub(crate) fn split_top_level_comma(s: &str) -> Option<(&str, &str)> {
    let comma = super::syntax::top_level_delimiters(s, b',').next()?;
    Some((&s[..comma], &s[comma + 1..]))
}

pub(crate) fn resolve_var_pass(val: &str, variables: &HashMap<String, String>) -> String {
    resolve_var_pass_with_depth(val, variables, 0)
}

fn resolve_var_pass_with_depth(
    val: &str,
    variables: &HashMap<String, String>,
    depth: usize,
) -> String {
    if !contains_var_function(val) {
        return val.to_string();
    }
    let mut out = super::syntax::ComponentWriter::default();
    let mut rest = val;
    while !rest.is_empty() {
        if let Some((start, body_start, end)) = find_var_function(rest) {
            out.push(&rest[..start]);
            let inner = &rest[body_start..end - 1];
            let original = &rest[start..end];
            rest = &rest[end..];
            // inner = "--name" or "--name, fallback"
            let (name, fallback) = if let Some((name, fallback)) = split_top_level_comma(inner) {
                (name.trim(), Some(fallback.trim()))
            } else {
                (inner.trim(), None)
            };
            let mut resolved_name = name.to_string();
            if depth < 32 {
                for _ in 0..10 {
                    if !contains_var_function(&resolved_name) {
                        break;
                    }
                    let next = resolve_var_pass_with_depth(&resolved_name, variables, depth + 1);
                    if next == resolved_name {
                        break;
                    }
                    resolved_name = next;
                }
            }
            if let Some(resolved) =
                variable_name(&resolved_name).and_then(|name| variables.get(name.as_ref()))
            {
                out.push(resolved);
            } else if let Some(fb) = fallback {
                out.push(fb);
            } else {
                out.push(original);
            }
        } else {
            out.push(rest);
            break;
        }
    }
    out.finish()
}

pub(crate) fn contains_var_function(value: &str) -> bool {
    (value
        .as_bytes()
        .windows(4)
        .any(|part| part.eq_ignore_ascii_case(b"var("))
        || value.contains('\\'))
        && find_var_function(value).is_some()
}

pub(crate) fn find_var_function(value: &str) -> Option<(usize, usize, usize)> {
    let (start, body_start) = super::syntax::find_function(value, "var")?;
    let (_, end) = super::syntax::function_body(value, body_start)?;
    Some((start, body_start, end))
}

pub(super) fn variable_name(source: &str) -> Option<std::borrow::Cow<'_, str>> {
    let (leading, _) = super::syntax::trivia_prefix(source);
    let source = &source[leading..];
    let (name, end, function) = super::syntax::name_token(source)?;
    let (trailing, _) = super::syntax::trivia_prefix(&source[end..]);
    (!function && end + trailing == source.len() && name.starts_with("--") && name.len() > 2)
        .then_some(name)
}

/// Resolve a CSS `content` property value string to a displayable string.
/// Handles string literals, open-quote/close-quote, and discards complex expressions.
/// Process CSS Unicode escapes in a string: `\e001` → U+E001, `\A` → newline, etc.
pub(crate) fn unescape_css_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\0' {
            out.push('\u{fffd}');
        } else if c == '\\' {
            // Collect up to 6 hex digits
            let mut hex = String::new();
            while hex.len() < 6 {
                match chars.peek() {
                    Some(ch) if ch.is_ascii_hexdigit() => {
                        hex.push(*ch);
                        chars.next();
                    }
                    _ => break,
                }
            }
            if !hex.is_empty() {
                // Optional trailing whitespace is consumed after hex escape
                if chars
                    .peek()
                    .is_some_and(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c'))
                {
                    let whitespace = chars.next();
                    if whitespace == Some('\r') && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                }
                if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                    if let Some(uc) = char::from_u32(cp).filter(|ch| *ch != '\0') {
                        out.push(uc);
                        continue;
                    }
                }
                // Invalid code point — output replacement character
                out.push('\u{FFFD}');
            } else if let Some(next) = chars.next() {
                if next == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if matches!(next, '\n' | '\r' | '\x0c') {
                    continue;
                }
                // Escaped literal character (e.g. \\ → \, \" → ")
                out.push(if next == '\0' { '\u{fffd}' } else { next });
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn consume_css_string(source: &str) -> Option<(String, &str)> {
    let quote = source.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let mut escaped = false;
    let mut chars = source[1..].char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if escaped {
            escaped = false;
            if ch.is_ascii_hexdigit() {
                for _ in 1..6 {
                    if chars.peek().is_some_and(|(_, ch)| ch.is_ascii_hexdigit()) {
                        chars.next();
                    } else {
                        break;
                    }
                }
                if chars
                    .peek()
                    .is_some_and(|(_, ch)| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c'))
                {
                    let whitespace = chars.next().map(|(_, ch)| ch);
                    if whitespace == Some('\r') && chars.peek().is_some_and(|(_, ch)| *ch == '\n') {
                        chars.next();
                    }
                }
            } else if ch == '\r' && chars.peek().is_some_and(|(_, ch)| *ch == '\n') {
                chars.next();
            }
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some((
                unescape_css_string(&source[1..index + 1]),
                &source[index + 2..],
            ));
        } else if matches!(ch, '\n' | '\r' | '\x0c') {
            return None;
        }
    }
    None
}

pub fn resolve_content_value(v: &str) -> String {
    resolve_content_value_with_context(v, None, None)
}

#[cfg(test)]
mod marker_content_grammar_tests {
    use super::*;

    #[test]
    fn marker_content_decodes_shared_identifier_tokens() {
        let doc = crate::parse_html(r#"<style>
            li { quotes: "[" "]"; counter-reset: n 7 }
            li::marker { content: OPEN-QUOTE c\6f unter(n) A\54 TR(data-label) CLOSE-QUOTE }
            </style><li id='item' data-label='X'>Item</li>"#);
        let node = doc.get_node(doc.get_element_by_id("item").unwrap()).unwrap();
        assert_eq!(node.style.marker_content, "[7X]");
    }

    #[test]
    fn content_comments_and_alternative_text_keep_token_boundaries() {
        assert_eq!(resolve_content_value(r#""a"/**/"b" / "alternative""#), "ab");
        assert_eq!(resolve_content_value(r#""a/b" / "alternative""#), "a/b");
        assert_eq!(resolve_content_value(r#""a" bogus"#), "");
    }

    #[test]
    fn marker_counters_share_decoded_names_strings_and_zero_initialization() {
        let counters = HashMap::from([("n".to_string(), vec![1, 2])]);
        for (source, expected) in [
            (r#"c\6f unter(\6e , upper-roman)"#, "II"),
            (r#"COUNTERS(n, ",", "*")"#, "*,*"),
            (r#"counters(missing, ".")"#, "0"),
        ] {
            let template = resolve_content_value(source);
            assert_eq!(resolve_counters_in_content_with(&template, &counters, format_counter_value), expected, "{source}");
        }
    }

    #[test]
    fn invalid_marker_content_preserves_prior_declarations() {
        for invalid in [r#""broken" bogus"#, "counter()", "counters(n)", r#""x" /"#] {
            let doc = crate::parse_html(&format!(
                "<style>li::marker {{ content: 'valid' }}\
                 li::marker {{ content: {invalid} }}</style>\
                 <li id='item'>Item</li>"
            ));
            let node = doc.get_node(doc.get_element_by_id("item").unwrap()).unwrap();
            assert_eq!(node.style.marker_content, "valid", "{invalid}");
        }
    }
}

pub(crate) fn resolve_content_value_with_context(
    v: &str,
    attrs: Option<&crate::dom::attrs::AttrMap>,
    quotes: Option<&[String]>,
) -> String {
    render_content_parts(&parse_content_parts(v, attrs), quotes, &mut 0)
}

pub(crate) fn parse_content_parts(
    v: &str,
    attrs: Option<&crate::dom::attrs::AttrMap>,
) -> Vec<crate::types::GeneratedContentPart> {
    parse_content_parts_checked(v, attrs).unwrap_or_default()
}

pub(crate) fn content_value_is_valid(value: &str) -> bool {
    parse_content_parts_checked(value, None).is_some()
}

pub(super) fn parse_content_parts_checked(
    value: &str,
    attrs: Option<&crate::dom::attrs::AttrMap>,
) -> Option<Vec<crate::types::GeneratedContentPart>> {
    let value = value.trim();
    if super::syntax::keyword_token(value)
        .is_some_and(|name| name.eq_ignore_ascii_case("normal") || name.eq_ignore_ascii_case("none"))
    {
        return Some(Vec::new());
    }
    let mut slashes = super::syntax::top_level_delimiters(value, b'/');
    if let Some(slash) = slashes.next() {
        if slashes.next().is_some() {
            return None;
        }
        // Alternative text is validated but is not part of visual content.
        parse_content_list(&value[slash + 1..], None, true)?;
        parse_content_list(&value[..slash], attrs, false)
    } else {
        parse_content_list(value, attrs, false)
    }
}

fn parse_content_list(
    value: &str,
    attrs: Option<&crate::dom::attrs::AttrMap>,
    alternative: bool,
) -> Option<Vec<crate::types::GeneratedContentPart>> {
    use crate::types::GeneratedContentPart::{Image, Quote, Text};
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for token in tokens {
        if let Some((text, end)) = super::syntax::string_token(token) {
            if end != token.len() {
                return None;
            }
            parts.push(Text(text.into_owned()));
            continue;
        }
        if !alternative && let Some((url, end)) = parse_url_function(token) {
            if end != token.len() {
                return None;
            }
            parts.push(Image(url));
            continue;
        }
        let (name, end, function) = super::syntax::name_token(token)?;
        if !function {
            if end != token.len() || alternative {
                return None;
            }
            let (open, emit) = match name.to_ascii_lowercase().as_str() {
                "open-quote" => (true, true),
                "close-quote" => (false, true),
                "no-open-quote" => (true, false),
                "no-close-quote" => (false, false),
                _ => return None,
            };
            parts.push(Quote { open, emit });
            continue;
        }
        let (body, consumed) = super::syntax::function_body(token, end)?;
        if consumed != token.len() {
            return None;
        }
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "counter" | "counters" => {
                let args = split_counter_function_args(body);
                let plural = name == "counters";
                let minimum = if plural { 2 } else { 1 };
                if !(minimum..=minimum + 1).contains(&args.len()) {
                    return None;
                }
                let counter = super::syntax::keyword_token(args[0])?;
                if ["none", "initial", "inherit", "unset", "revert", "revert-layer", "default"]
                    .iter().any(|keyword| counter.eq_ignore_ascii_case(keyword))
                {
                    return None;
                }
                if plural {
                    let (_, end) = super::syntax::string_token(args[1])?;
                    if end != args[1].len() {
                        return None;
                    }
                }
                if let Some(style) = args.get(minimum) {
                    let ident = super::syntax::keyword_token(style);
                    let string = super::syntax::string_token(style)
                        .is_some_and(|(_, end)| end == style.len());
                    if ident.is_none() && !string
                        && super::value_parse::parse_symbols_counter_style(style).is_none() {
                        return None;
                    }
                }
                parts.push(Text(format!("\x01{name}({body})\x01")));
            }
            "attr" => {
                let args = split_counter_function_args(body);
                if !(1..=2).contains(&args.len()) {
                    return None;
                }
                let head = super::syntax::split_component_tokens(args[0]);
                if head.is_empty() || head.len() > 2
                    || super::syntax::keyword_token(head[0]).is_none()
                    || head.get(1).is_some_and(|kind|
                        !super::syntax::keyword_eq(kind, "string")
                            && !super::syntax::keyword_eq(kind, "raw-string"))
                {
                    return None;
                }
                if let Some(fallback) = args.get(1) {
                    let (_, end) = super::syntax::string_token(fallback)?;
                    if end != fallback.len() {
                        return None;
                    }
                }
                if let Some(attrs) = attrs {
                    parts.push(Text(resolve_attr_content(&format!("attr({body})"), attrs)));
                }
            }
            _ => return None,
        }
    }
    Some(parts)
}

pub(crate) fn render_content_parts(
    parts: &[crate::types::GeneratedContentPart],
    quotes: Option<&[String]>,
    depth: &mut usize,
) -> String {
    use crate::types::GeneratedContentPart::{Quote, Text};
    let mut out = String::new();
    for part in parts {
        match part {
            Text(text) => out.push_str(text),
            crate::types::GeneratedContentPart::Image(_) | crate::types::GeneratedContentPart::CounterImage(_) => {},
            Quote { open, emit } => {
                if !open {
                    if *depth == 0 {
                        continue;
                    }
                    *depth -= 1;
                }
                if *emit {
                    out.push_str(quote_string(quotes, *open, *depth));
                }
                if *open {
                    *depth = depth.saturating_add(1);
                }
            }
        }
    }
    out
}

fn quote_string(quotes: Option<&[String]>, open: bool, depth: usize) -> &str {
    let quotes = quotes.unwrap_or_else(|| super::quote_locale::automatic_quotes(None));
    if quotes.is_empty() {
        return "";
    }
    quotes
        .get(depth.min((quotes.len() / 2).saturating_sub(1)) * 2 + usize::from(!open))
        .map_or("", String::as_str)
}

fn resolve_attr_content(tok: &str, attrs: &crate::dom::attrs::AttrMap) -> String {
    let inner = tok
        .strip_prefix("attr(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or("")
        .trim();
    let args = split_counter_function_args(inner);
    let Some(name_arg) = args.first() else {
        return String::new();
    };
    let head = super::syntax::split_component_tokens(name_arg);
    let Some(name) = head.first().and_then(|token| super::syntax::keyword_token(token)) else {
        return String::new();
    };
    if let Some(value) = attrs.get(name.as_ref()) {
        return value.clone();
    }
    args.get(1)
        .map(|fallback| unquote_content_arg(fallback.trim()))
        .unwrap_or_default()
}

/// Resolve counter() and counters() through the caller's shared representation engine.
pub(crate) fn resolve_counters_in_content_with(
    content: &str,
    counters: &HashMap<String, Vec<i32>>,
    mut representation: impl FnMut(i32, &str) -> String,
) -> String {
    resolve_counters_in_content_parts_with(content, counters, |value, style| {
        vec![crate::types::GeneratedContentPart::Text(representation(value, style))]
    }).into_iter().filter_map(|part| match part {
        crate::types::GeneratedContentPart::Text(text) => Some(text),
        _ => None,
    }).collect()
}

pub(crate) fn append_generated_text(out: &mut Vec<crate::types::GeneratedContentPart>, text: &str) {
    if text.is_empty() { return; }
    if let Some(crate::types::GeneratedContentPart::Text(previous)) = out.last_mut() {
        previous.push_str(text);
    } else {
        out.push(crate::types::GeneratedContentPart::Text(text.to_string()));
    }
}

pub(crate) fn append_generated_parts(
    out: &mut Vec<crate::types::GeneratedContentPart>, parts: Vec<crate::types::GeneratedContentPart>,
) {
    for part in parts {
        if let crate::types::GeneratedContentPart::Text(text) = part {
            append_generated_text(out, &text);
        } else { out.push(part); }
    }
}

pub(crate) fn resolve_counters_in_content_parts_with(
    content: &str,
    counters: &HashMap<String, Vec<i32>>,
    mut representation: impl FnMut(i32, &str) -> Vec<crate::types::GeneratedContentPart>,
) -> Vec<crate::types::GeneratedContentPart> {
    if !content.contains('\x01') {
        return vec![crate::types::GeneratedContentPart::Text(content.to_string())];
    }
    // Placeholder \x01counter(name)\x01 was inserted by resolve_content_value
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find('\x01') {
        append_generated_text(&mut out, &rest[..start]);
        rest = &rest[start + 1..];
        if let Some(end) = rest.find('\x01') {
            let func = &rest[..end];
            rest = &rest[end + 1..];
            if let Some(inner) = func
                .strip_prefix("counter(")
                .and_then(|s| s.strip_suffix(')'))
            {
                let parts = split_counter_function_args(inner);
                let name = parts.first().and_then(|name| super::syntax::keyword_token(name));
                let style = parts.get(1).copied().unwrap_or("decimal");
                let val = counters
                    .get(name.as_deref().unwrap_or(""))
                    .and_then(|s| s.last())
                    .copied()
                    .unwrap_or(0);
                append_generated_parts(&mut out, representation(val, style));
            } else if let Some(inner) = func
                .strip_prefix("counters(")
                .and_then(|s| s.strip_suffix(')'))
            {
                let parts = split_counter_function_args(inner);
                let name = parts.first().and_then(|name| super::syntax::keyword_token(name));
                let sep = parts
                    .get(1)
                    .map(|s| unquote_content_arg(s.trim()))
                    .unwrap_or_default();
                let style = parts.get(2).map(|s| s.trim()).unwrap_or("decimal");
                if let Some(stack) = counters.get(name.as_deref().unwrap_or("")) {
                    for (index, value) in stack.iter().enumerate() {
                        if index > 0 { append_generated_text(&mut out, &sep); }
                        append_generated_parts(&mut out, representation(*value, style));
                    }
                } else {
                    append_generated_parts(&mut out, representation(0, style));
                }
            } else {
                append_generated_text(&mut out, func);
            }
        }
    }
    append_generated_text(&mut out, rest);
    out
}

fn split_counter_function_args(inner: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let mut start = 0usize;
    for i in super::syntax::top_level_delimiters(inner, b',') {
        args.push(inner[start..i].trim());
        start = i + 1;
    }
    args.push(inner[start..].trim());
    args
}

fn unquote_content_arg(arg: &str) -> String {
    if ((arg.starts_with('"') && arg.ends_with('"'))
        || (arg.starts_with('\'') && arg.ends_with('\'')))
        && arg.len() >= 2
    {
        unescape_css_string(&arg[1..arg.len() - 1])
    } else {
        arg.to_string()
    }
}

pub(crate) fn format_list_marker(lst: ListStyleType, index: i32) -> String {
    let style = match lst {
        ListStyleType::Decimal => "decimal",
        ListStyleType::DecimalLeadingZero => "decimal-leading-zero",
        ListStyleType::Numeric(name) => name,
        ListStyleType::LowerAlpha | ListStyleType::LowerLatin => "lower-alpha",
        ListStyleType::UpperAlpha | ListStyleType::UpperLatin => "upper-alpha",
        ListStyleType::LowerRoman => "lower-roman",
        ListStyleType::UpperRoman => "upper-roman",
        ListStyleType::LowerGreek => "lower-greek",
        ListStyleType::CjkDecimal => "cjk-decimal",
        ListStyleType::Armenian => "armenian",
        ListStyleType::UpperArmenian => "upper-armenian",
        ListStyleType::LowerArmenian => "lower-armenian",
        ListStyleType::Georgian => "georgian",
        ListStyleType::Hebrew => "hebrew",
        ListStyleType::Hiragana => "hiragana",
        ListStyleType::Katakana => "katakana",
        ListStyleType::HiraganaIroha => "hiragana-iroha",
        ListStyleType::KatakanaIroha => "katakana-iroha",
        _ => return String::new(),
    };
    let suffix = if lst == ListStyleType::CjkDecimal || style == "cjk-decimal" {
        "\u{3001}"
    } else { ". " };
    format!("{}{suffix}", format_counter_value(index, style))
}

pub(crate) fn format_counter_value(value: i32, style: &str) -> String {
    if let Some((string, end)) = super::syntax::string_token(style.trim())
        && end == style.trim().len()
    {
        return string.into_owned();
    }
    let decoded = super::syntax::keyword_token(style);
    let style = decoded.as_deref().unwrap_or(style);
    if let Some((_, zero)) = predefined_numeric_counter(style.trim()) {
        return value
            .to_string()
            .chars()
            .map(|digit| {
                digit
                    .to_digit(10)
                    .and_then(|n| char::from_u32(zero as u32 + n))
                    .unwrap_or(digit)
            })
            .collect();
    }
    match style.trim().to_ascii_lowercase().as_str() {
        "decimal-leading-zero" => {
            if (0..10).contains(&value) {
                format!("0{value}")
            } else if (-9..0).contains(&value) {
                format!("-0{}", value.abs())
            } else {
                value.to_string()
            }
        }
        "lower-alpha" | "lower-latin" => alpha_counter(value, false),
        "upper-alpha" | "upper-latin" => alpha_counter(value, true),
        "lower-roman" => roman_counter(value, false),
        "upper-roman" => roman_counter(value, true),
        "lower-greek" => greek_counter(value),
        "cjk-decimal" => cjk_decimal_counter(value),
        "armenian" | "upper-armenian" => armenian_counter(value),
        "lower-armenian" => armenian_counter(value)
            .chars()
            .flat_map(char::to_lowercase)
            .collect(),
        "georgian" => georgian_counter(value),
        "hebrew" => hebrew_counter(value),
        "hiragana" => kana_counter(value, HIRAGANA_GOJUON),
        "katakana" => kana_counter(value, KATAKANA_GOJUON),
        "hiragana-iroha" => kana_counter(value, HIRAGANA_IROHA),
        "katakana-iroha" => kana_counter(value, KATAKANA_IROHA),
        _ => value.to_string(),
    }
}

pub(crate) fn predefined_numeric_counter(name: &str) -> Option<(&'static str, char)> {
    Some(match name {
        "arabic-indic" => ("arabic-indic", '\u{0660}'),
        "bengali" => ("bengali", '\u{09e6}'),
        "cambodian" => ("cambodian", '\u{17e0}'),
        "khmer" => ("khmer", '\u{17e0}'),
        "devanagari" => ("devanagari", '\u{0966}'),
        "gujarati" => ("gujarati", '\u{0ae6}'),
        "gurmukhi" => ("gurmukhi", '\u{0a66}'),
        "kannada" => ("kannada", '\u{0ce6}'),
        "lao" => ("lao", '\u{0ed0}'),
        "malayalam" => ("malayalam", '\u{0d66}'),
        "mongolian" => ("mongolian", '\u{1810}'),
        "myanmar" => ("myanmar", '\u{1040}'),
        "oriya" => ("oriya", '\u{0b66}'),
        "persian" => ("persian", '\u{06f0}'),
        "tamil" => ("tamil", '\u{0be6}'),
        "telugu" => ("telugu", '\u{0c66}'),
        "thai" => ("thai", '\u{0e50}'),
        "tibetan" => ("tibetan", '\u{0f20}'),
        _ => return None,
    })
}

fn alpha_counter(mut value: i32, uppercase: bool) -> String {
    if value <= 0 {
        return value.to_string();
    }
    let mut out = Vec::new();
    while value > 0 {
        value -= 1;
        let base = if uppercase { b'A' } else { b'a' };
        out.push((base + (value % 26) as u8) as char);
        value /= 26;
    }
    out.iter().rev().collect()
}

fn roman_counter(value: i32, uppercase: bool) -> String {
    if value <= 0 || value >= 4000 {
        return value.to_string();
    }
    let mut n = value;
    let table = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (v, s) in table {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    if uppercase {
        out
    } else {
        out.to_ascii_lowercase()
    }
}

fn additive_counter(value: i32, table: &[(i32, &str)]) -> String {
    if value <= 0 {
        return value.to_string();
    }
    let mut n = value;
    let mut out = String::new();
    for (amount, symbol) in table {
        while n >= *amount {
            out.push_str(symbol);
            n -= *amount;
        }
    }
    if n == 0 { out } else { value.to_string() }
}

fn armenian_counter(value: i32) -> String {
    if !(1..=9999).contains(&value) {
        return value.to_string();
    }
    additive_counter(
        value,
        &[
            (9000, "Ք"),
            (8000, "Փ"),
            (7000, "Ւ"),
            (6000, "Ց"),
            (5000, "Ր"),
            (4000, "Տ"),
            (3000, "Վ"),
            (2000, "Ս"),
            (1000, "Ռ"),
            (900, "Ջ"),
            (800, "Պ"),
            (700, "Չ"),
            (600, "Ո"),
            (500, "Շ"),
            (400, "Ն"),
            (300, "Յ"),
            (200, "Մ"),
            (100, "Ճ"),
            (90, "Ղ"),
            (80, "Ձ"),
            (70, "Հ"),
            (60, "Կ"),
            (50, "Ծ"),
            (40, "Խ"),
            (30, "Լ"),
            (20, "Ի"),
            (10, "Ժ"),
            (9, "Թ"),
            (8, "Ը"),
            (7, "Է"),
            (6, "Զ"),
            (5, "Ե"),
            (4, "Դ"),
            (3, "Գ"),
            (2, "Բ"),
            (1, "Ա"),
        ],
    )
}

fn georgian_counter(value: i32) -> String {
    additive_counter(
        value,
        &[
            (10000, "ჵ"),
            (9000, "ჰ"),
            (8000, "ჯ"),
            (7000, "ჴ"),
            (6000, "ხ"),
            (5000, "ჭ"),
            (4000, "წ"),
            (3000, "ძ"),
            (2000, "ც"),
            (1000, "ჩ"),
            (900, "შ"),
            (800, "ყ"),
            (700, "ღ"),
            (600, "ქ"),
            (500, "ფ"),
            (400, "უ"),
            (300, "ტ"),
            (200, "ს"),
            (100, "რ"),
            (90, "ჟ"),
            (80, "პ"),
            (70, "ო"),
            (60, "ჲ"),
            (50, "ნ"),
            (40, "მ"),
            (30, "ლ"),
            (20, "კ"),
            (10, "ი"),
            (9, "თ"),
            (8, "ჱ"),
            (7, "ზ"),
            (6, "ვ"),
            (5, "ე"),
            (4, "დ"),
            (3, "გ"),
            (2, "ბ"),
            (1, "ა"),
        ],
    )
}

fn hebrew_counter(value: i32) -> String {
    match value {
        15 => "ט״ו".to_string(),
        16 => "ט״ז".to_string(),
        _ => additive_counter(
            value,
            &[
                (400, "ת"),
                (300, "ש"),
                (200, "ר"),
                (100, "ק"),
                (90, "צ"),
                (80, "פ"),
                (70, "ע"),
                (60, "ס"),
                (50, "נ"),
                (40, "מ"),
                (30, "ל"),
                (20, "כ"),
                (10, "י"),
                (9, "ט"),
                (8, "ח"),
                (7, "ז"),
                (6, "ו"),
                (5, "ה"),
                (4, "ד"),
                (3, "ג"),
                (2, "ב"),
                (1, "א"),
            ],
        ),
    }
}

fn kana_counter(value: i32, symbols: &[&str]) -> String {
    if value <= 0 {
        return value.to_string();
    }
    let base = symbols.len() as i32;
    let mut n = value;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(symbols[(n % base) as usize]);
        n /= base;
    }
    out.into_iter().rev().collect()
}

const HIRAGANA_GOJUON: &[&str] = &[
    "あ", "い", "う", "え", "お", "か", "き", "く", "け", "こ", "さ", "し", "す", "せ", "そ", "た",
    "ち", "つ", "て", "と", "な", "に", "ぬ", "ね", "の", "は", "ひ", "ふ", "へ", "ほ", "ま", "み",
    "む", "め", "も", "や", "ゆ", "よ", "ら", "り", "る", "れ", "ろ", "わ", "ゐ", "ゑ", "を", "ん",
];

const KATAKANA_GOJUON: &[&str] = &[
    "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク", "ケ", "コ", "サ", "シ", "ス", "セ", "ソ", "タ",
    "チ", "ツ", "テ", "ト", "ナ", "ニ", "ヌ", "ネ", "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ", "マ", "ミ",
    "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ラ", "リ", "ル", "レ", "ロ", "ワ", "ヰ", "ヱ", "ヲ", "ン",
];

const HIRAGANA_IROHA: &[&str] = &[
    "い", "ろ", "は", "に", "ほ", "へ", "と", "ち", "り", "ぬ", "る", "を", "わ", "か", "よ", "た",
    "れ", "そ", "つ", "ね", "な", "ら", "む", "う", "ゐ", "の", "お", "く", "や", "ま", "け", "ふ",
    "こ", "え", "て", "あ", "さ", "き", "ゆ", "め", "み", "し", "ゑ", "ひ", "も", "せ", "す",
];

const KATAKANA_IROHA: &[&str] = &[
    "イ", "ロ", "ハ", "ニ", "ホ", "ヘ", "ト", "チ", "リ", "ヌ", "ル", "ヲ", "ワ", "カ", "ヨ", "タ",
    "レ", "ソ", "ツ", "ネ", "ナ", "ラ", "ム", "ウ", "ヰ", "ノ", "オ", "ク", "ヤ", "マ", "ケ", "フ",
    "コ", "エ", "テ", "ア", "サ", "キ", "ユ", "メ", "ミ", "シ", "ヱ", "ヒ", "モ", "セ", "ス",
];

/// Parse CSS counter list: "name1 3 name2 name3 -1".
///
/// The default value is property-specific: counter-increment defaults omitted
/// integers to 1, while counter-reset and counter-set default them to 0.
pub fn parse_counter_list_with_default(v: &str, default_value: i32) -> Vec<(String, i32)> {
    parse_counter_list_checked(v, default_value).unwrap_or_default()
}

pub(crate) fn parse_counter_list_checked(
    v: &str,
    default_value: i32,
) -> Option<Vec<(String, i32)>> {
    Some(
        parse_counter_declarations(v, default_value, false)?
            .into_iter()
            .map(|reset| (reset.name, reset.value.unwrap_or(default_value)))
            .collect(),
    )
}

pub(crate) fn parse_counter_reset_checked(v: &str) -> Option<Vec<crate::types::CounterReset>> {
    parse_counter_declarations(v, 0, true)
}

fn parse_counter_declarations(
    v: &str,
    default_value: i32,
    allow_reversed: bool,
) -> Option<Vec<crate::types::CounterReset>> {
    fn space(c: char) -> bool {
        matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
    }
    fn start(c: char) -> bool {
        c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
    }
    fn identifier(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<String> {
        let first = *chars.peek()?;
        let mut look = chars.clone();
        look.next();
        if !(start(first)
            || first == '\\'
            || (first == '-'
                && look
                    .peek()
                    .is_some_and(|c| start(*c) || matches!(c, '-' | '\\'))))
        {
            return None;
        }
        let mut name = String::new();
        while let Some(&c) = chars.peek() {
            if c == '\\' {
                chars.next();
                name.push(super::parser::read_css_ident_escape(chars)?);
            } else if start(c) || c.is_ascii_digit() || c == '-' {
                name.push(c);
                chars.next();
            } else {
                break;
            }
        }
        Some(name)
    }
    let mut chars = v.chars().peekable();
    let mut result = Vec::new();
    loop {
        while chars.peek().is_some_and(|c| space(*c)) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut name = identifier(&mut chars)?;
        let reversed =
            allow_reversed && name.eq_ignore_ascii_case("reversed") && chars.peek() == Some(&'(');
        if reversed {
            chars.next();
            while chars.peek().is_some_and(|c| space(*c)) {
                chars.next();
            }
            name = identifier(&mut chars)?;
            while chars.peek().is_some_and(|c| space(*c)) {
                chars.next();
            }
            if chars.next() != Some(')') {
                return None;
            }
        }
        if name.eq_ignore_ascii_case("none") {
            if reversed {
                return None;
            }
            while chars.peek().is_some_and(|c| space(*c)) {
                chars.next();
            }
            return (result.is_empty() && chars.peek().is_none()).then(Vec::new);
        }
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
        ) {
            return None;
        }
        while chars.peek().is_some_and(|c| space(*c)) {
            chars.next();
        }
        let mut val = if reversed { None } else { Some(default_value) };
        let mut function = chars.clone();
        let mut expression = String::new();
        while function
            .peek()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == '-')
        {
            expression.push(function.next().unwrap());
        }
        if function.peek() == Some(&'(') {
            let mut depth = 0usize;
            for c in function.by_ref() {
                expression.push(c);
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if depth != 0 {
                return None;
            }
            val = Some(super::calc::parse_css_integer(&expression)?);
            chars = function;
            result.push(crate::types::CounterReset {
                name,
                value: val,
                reversed,
                html_list_start: false,
            });
            continue;
        }
        let mut number = chars.clone();
        let negative = number.peek() == Some(&'-');
        if matches!(number.peek(), Some('+' | '-')) {
            number.next();
        }
        if number.peek().is_some_and(|c| c.is_ascii_digit()) {
            // Saturate while scanning, rather than interpreting an overflowing
            // integer as another counter name.
            let limit = if negative {
                i32::MAX as u64 + 1
            } else {
                i32::MAX as u64
            };
            let mut magnitude = 0u64;
            while let Some(digit) = number.peek().and_then(|c| c.to_digit(10)) {
                magnitude = (magnitude * 10 + u64::from(digit)).min(limit);
                number.next();
            }
            if number.peek().is_some_and(|c| !space(*c)) {
                return None;
            }
            val = Some(if negative {
                -(magnitude as i64) as i32
            } else {
                magnitude as i32
            });
            chars = number;
        } else if chars
            .peek()
            .is_some_and(|c| !space(*c) && !start(*c) && !matches!(c, '-' | '\\'))
        {
            return None;
        }
        result.push(crate::types::CounterReset {
            name,
            value: val,
            reversed,
            html_list_start: false,
        });
    }
    (!result.is_empty()).then_some(result)
}

pub fn parse_counter_list(v: &str) -> Vec<(String, i32)> {
    parse_counter_list_with_default(v, 1)
}

/// Split a shorthand value into top-level tokens, respecting parentheses.
/// E.g. "rgb(200,200,200) red" → ["rgb(200,200,200)", "red"]
pub fn split_shorthand_values(v: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = None;
    for (i, ch) in v.char_indices() {
        match ch {
            '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(i);
                }
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            _ if ch.is_whitespace() && depth == 0 => {
                if let Some(s) = start {
                    parts.push(&v[s..i]);
                    start = None;
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
    }
    if let Some(s) = start {
        parts.push(&v[s..]);
    }
    parts
}

pub fn apply_shorthand_4<F: Fn(&str) -> CssLength>(
    v: &str,
    top: &mut CssLength,
    right: &mut CssLength,
    bottom: &mut CssLength,
    left: &mut CssLength,
    parse: F,
) {
    // Split on whitespace but keep calc()/clamp()/var() intact
    let parts = split_css_values(v);
    match parts.len() {
        1 => {
            let x = parse(&parts[0]);
            *top = x.clone();
            *right = x.clone();
            *bottom = x.clone();
            *left = x;
        }
        2 => {
            let tb = parse(&parts[0]);
            let rl = parse(&parts[1]);
            *top = tb.clone();
            *bottom = tb;
            *right = rl.clone();
            *left = rl;
        }
        3 => {
            *top = parse(&parts[0]);
            let rl = parse(&parts[1]);
            *right = rl.clone();
            *left = rl;
            *bottom = parse(&parts[2]);
        }
        4 => {
            *top = parse(&parts[0]);
            *right = parse(&parts[1]);
            *bottom = parse(&parts[2]);
            *left = parse(&parts[3]);
        }
        _ => {}
    }
}

pub fn apply_border_shorthand(style: &mut ComputedStyle, v: &str) {
    // border: <width> <style> <color>
    // Component tokens need not have whitespace between them (8px#d33a2c).
    for part in super::syntax::split_component_tokens(v) {
        if let Some(bs) = try_parse_border_style(part) {
            style.border_top_style = bs;
            style.border_right_style = bs;
            style.border_bottom_style = bs;
            style.border_left_style = bs;
        } else if let Some(c) = parse_color(part) {
            style.border_top_color = c;
            style.border_right_color = c;
            style.border_bottom_color = c;
            style.border_left_color = c;
        } else {
            let w = super::value_parse::parse_border_width(part).unwrap_or(CssLength::Auto);
            // `parse_length` reports an unrecognised token as `auto`; the
            // intrinsic keywords are equally not border widths.
            if !w.is_auto() {
                style.border_top_width = w.clone();
                style.border_right_width = w.clone();
                style.border_bottom_width = w.clone();
                style.border_left_width = w;
            }
        }
    }
}

pub fn apply_border_side_shorthand(
    v: &str,
    width: &mut CssLength,
    style: &mut BorderStyle,
    color: &mut Color,
) {
    for part in super::syntax::split_component_tokens(v) {
        if let Some(bs) = try_parse_border_style(part) {
            *style = bs;
        } else if let Some(c) = parse_color(part) {
            *color = c;
        } else {
            let w = super::value_parse::parse_border_width(part).unwrap_or(CssLength::Auto);
            // `parse_length` reports an unrecognised token as `auto`; the
            // intrinsic keywords are equally not border widths.
            if !w.is_auto() {
                *width = w;
            }
        }
    }
}

pub fn extract_url(v: &str) -> Option<String> {
    let mut remaining = v;
    while let Some((start, end)) = super::syntax::find_url_token(remaining) {
        if let Some((url, _)) = parse_url_function(&remaining[start..]) {
            return Some(url);
        }
        remaining = &remaining[end..];
    }
    None
}

pub(crate) fn parse_url_function(v: &str) -> Option<(String, usize)> {
    let (body, end, quoted) = super::syntax::url_body(v)?;
    if quoted {
        let body = body.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
        let (value, tail) = consume_css_string(body)?;
        let (trivia, _) = super::syntax::trivia_prefix(tail);
        return (trivia == tail.len()).then_some((value, end));
    }
    Some((unescape_css_string(body), end))
}

/// Resolve all `url()` references in CSS text relative to the CSS file's URL.
/// This ensures that `url('../image.jpg')` in an external stylesheet is resolved
/// relative to the stylesheet, not the HTML document.
pub fn resolve_css_urls(css: &str, css_base_url: &str) -> String {
    resolve_css_urls_inner(css, css_base_url, true)
}

fn resolve_css_urls_inner(css: &str, css_base_url: &str, rewrite_image_sets: bool) -> String {
    if css_base_url.is_empty() || !css_base_url.contains("://") {
        return css.to_string();
    }
    let mut result = String::with_capacity(css.len());
    let mut remaining = css;
    while let Some((url_start, token_end, image_set)) =
        super::syntax::find_image_reference(remaining)
    {
        // Copy everything before url(
        result.push_str(&remaining[..url_start]);
        let url_src = &remaining[url_start..];
        if image_set {
            if !rewrite_image_sets {
                result.push_str(&remaining[url_start..token_end]);
                remaining = &remaining[token_end..];
                continue;
            }
            let body_start = token_end - url_start;
            if let Some((inner, end)) = super::syntax::function_body(url_src, body_start) {
                result.push_str(&url_src[..body_start]);
                for (index, option) in super::split_top_level_commas(inner).iter().enumerate() {
                    if index != 0 {
                        result.push_str(", ");
                    }
                    let option = option.trim();
                    if option.starts_with(['\'', '"']) {
                        if let Some((url, rest)) = consume_css_string(option) {
                            let resolved = if url.is_empty() || url.starts_with('#') {
                                url
                            } else {
                                crate::html::resolve_url(&url, css_base_url)
                            };
                            append_resolved_css_url(&mut result, &resolved);
                            result.push_str(rest);
                            continue;
                        }
                    }
                    result.push_str(&resolve_css_urls_inner(option, css_base_url, false));
                }
                result.push(')');
                remaining = &url_src[end..];
                continue;
            }
            result.push_str(&remaining[url_start..token_end]);
            remaining = &remaining[token_end..];
            continue;
        }
        let Some((url_content, consumed)) = parse_url_function(url_src) else {
            result.push_str(&remaining[url_start..token_end]);
            remaining = &remaining[token_end..];
            continue;
        };

        // Only resolve relative URLs (not absolute, data:, or already-resolved)
        let resolved = if url_content.is_empty() || url_content.starts_with('#')
            || url_content.starts_with("data:")
            || url_content.contains("://")
        {
            url_content.to_string()
        } else {
            crate::html::resolve_url(&url_content, css_base_url)
        };

        append_resolved_css_url(&mut result, &resolved);
        remaining = &url_src[consumed..];
    }
    result.push_str(remaining);
    result
}

fn append_resolved_css_url(result: &mut String, resolved: &str) {
    if resolved.contains('\'') {
        result.push_str("url(\"");
        result.push_str(&resolved.replace('\\', "\\\\").replace('"', "\\\""));
        result.push_str("\")");
    } else {
        result.push_str("url('");
        result.push_str(&resolved.replace('\\', "\\\\"));
        result.push_str("')");
    }
}

/// Parse a CSS shadow value: `offset_x offset_y [blur] [color]`
/// Returns (offset_x, offset_y, blur_radius, color).
pub fn parse_shadow_value(v: &str) -> (f32, f32, f32, Color) {
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let color = ComputedStyle::default().color;
    let Some(values) = super::shadow::parse_text_shadows(v) else {
        return (0.0, 0.0, 0.0, color);
    };
    let Some(value) = values.first() else {
        return (0.0, 0.0, 0.0, color);
    };
    let shadow = value.resolve(color, &|length| {
        length.resolve_vp(initial, 0.0, initial, 0.0, 0.0)
    });
    (shadow.offset_x, shadow.offset_y, shadow.blur, shadow.color)
}

/// Find the byte index of a space that is not nested inside parentheses.
pub fn find_split_space(v: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            ' ' if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

/// Split on the commas that separate a function's arguments, leaving the ones
/// inside a nested function — `rgb(255, 0, 0)` — alone.
fn greek_counter(mut value: i32) -> String {
    if value <= 0 {
        return value.to_string();
    }
    const DIGITS: [char; 24] = [
        'α', 'β', 'γ', 'δ', 'ε', 'ζ', 'η', 'θ', 'ι', 'κ', 'λ', 'μ', 'ν', 'ξ', 'ο', 'π', 'ρ', 'σ',
        'τ', 'υ', 'φ', 'χ', 'ψ', 'ω',
    ];
    let mut out = Vec::new();
    while value > 0 {
        value -= 1;
        out.push(DIGITS[(value % DIGITS.len() as i32) as usize]);
        value /= DIGITS.len() as i32;
    }
    out.iter().rev().collect()
}

fn cjk_decimal_counter(value: i32) -> String {
    if value < 0 {
        return value.to_string();
    }
    let digits = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    let mut out = String::new();
    for ch in value.to_string().chars() {
        if let Some(digit) = ch.to_digit(10) {
            out.push(digits[digit as usize]);
        }
    }
    out
}

/// Byte index of the first space outside any parentheses, which is where a
/// colour stop's position begins.
/// The `<angle>` or `to <side>` that may open a `linear-gradient()`.
/// `None` when the component is not a direction at all — the gradient then
/// runs to the bottom and this component is a colour stop.
fn parse_gradient_direction(tokens: &[&str]) -> Option<GradientDirection> {
    if let [angle] = tokens
        && let Some(angle) = super::calc::parse_css_angle_or_zero_deg(angle)
    {
        return Some(GradientDirection::Angle(angle));
    }
    let (intro, sides) = tokens.split_first()?;
    if !super::syntax::keyword_eq(intro, "to") { return None; }
    // Side keywords may be written in either order.
    let mut top = false;
    let mut bottom = false;
    let mut left = false;
    let mut right = false;
    for word in sides {
        match super::syntax::keyword_token(word)?.as_ref() {
            word if word.eq_ignore_ascii_case("top") && !top => top = true,
            word if word.eq_ignore_ascii_case("bottom") && !bottom => bottom = true,
            word if word.eq_ignore_ascii_case("left") && !left => left = true,
            word if word.eq_ignore_ascii_case("right") && !right => right = true,
            _ => return None,
        }
    }
    match (top, bottom, left, right) {
        (true, false, false, false) => Some(GradientDirection::Angle(0.0)),
        (false, false, false, true) => Some(GradientDirection::Angle(90.0)),
        (false, true, false, false) => Some(GradientDirection::Angle(180.0)),
        (false, false, true, false) => Some(GradientDirection::Angle(270.0)),
        (true, false, false, true) => Some(GradientDirection::Corner { x: 1, y: -1 }),
        (false, true, false, true) => Some(GradientDirection::Corner { x: 1, y: 1 }),
        (false, true, true, false) => Some(GradientDirection::Corner { x: -1, y: 1 }),
        (true, false, true, false) => Some(GradientDirection::Corner { x: -1, y: -1 }),
        _ => None,
    }
}

/// The body of a function starting at `open` — the byte index of its `(` —
/// without the parentheses.
///
/// Shared lexical balancing keeps strings, URLs, escapes and comments opaque.
fn function_body(s: &str, open: usize) -> Option<&str> {
    super::syntax::function_body(s, open + 1).map(|(body, _)| body)
}

/// A colour stop as authored. `pos` is `None` when the position was omitted —
/// the fixup rules (css-images-3 §4.3.1) assign it.
struct RawStop {
    color: Color,
    current_color: bool,
    pos: Option<f32>,
    authored_position: Option<GradientStopPosition>,
    interpolation_hint: bool,
}

fn parse_gradient_stop_color(value: &str) -> Option<(Color, bool)> {
    if super::syntax::keyword_eq(value, "currentcolor") {
        Some((Color::TRANSPARENT, true))
    } else {
        parse_color(value).map(|color| (color, false))
    }
}

/// A stop position as a fraction of the gradient line.
///
/// Only `<percentage>` resolves here: a `<length>` is measured along the
/// gradient line, whose used length is a layout result that the cascade has
/// not reached yet, so the stop is left unpositioned and spaced by fixup.
fn parse_stop_position(p: &str) -> Option<f32> {
    super::calc::parse_css_percentage(p).map(|n| n / 100.0)
}

/// Parse one `<linear-color-stop>` = `<color> <length-percentage>{0,2}`,
/// appending the stops it yields.
///
/// The two-position shorthand is the same colour twice: `red 10% 20%` is a
/// solid red band from 10% to 20%.
fn parse_gradient_stop_position(value: &str, conic: bool) -> Option<(GradientStopPosition, Option<f32>)> {
    if conic {
        let position = super::calc::parse_css_angle_percentage(value)?;
        let authored = match position {
            super::calc::AnglePercentage::Degrees(value) => GradientStopPosition::Angle(value),
            super::calc::AnglePercentage::Percent(value) => CssLength::Percent(value).into(),
        };
        return Some((authored, Some(position.turns())));
    }
    let length = super::value_parse::parse_box_length(value, super::value_parse::BoxLengthGrammar::Offset)?;
    if matches!(length, CssLength::Auto) { return None; }
    let position = match &length {
        CssLength::Percent(value) => Some(*value / 100.0),
        _ => None,
    };
    Some((length.into(), position))
}

fn push_color_stop(component: &str, conic: bool, out: &mut Vec<RawStop>) -> bool {
    let c = component.trim();
    if c.is_empty() {
        return false;
    }
    let parts = super::syntax::split_component_tokens(c);
    let Some((first, positions)) = parts.split_first() else { return false; };
    let (color, current_color) = match parse_gradient_stop_color(first) {
        Some(c) => c,
        None => return false,
    };
    if positions.is_empty() {
        out.push(RawStop {
            color,
            current_color,
            pos: None,
            authored_position: None,
            interpolation_hint: false,
        });
        return true;
    }
    if positions.len() > 2 {
        return false;
    }
    for &tok in positions {
        let Some((authored_position, pos)) = parse_gradient_stop_position(tok, conic) else { return false; };
        out.push(RawStop {
            color,
            current_color,
            pos,
            authored_position: Some(authored_position),
            interpolation_hint: false,
        });
    }
    true
}

/// Resolve every stop position, in the four ordered steps of css-images-3
/// §4.3.1 "Color Stop Fixup". Afterwards every stop has a definite position
/// and the list is in ascending order.
fn fixup_color_stops(stops: &mut [RawStop]) {
    if stops.is_empty() {
        return;
    }
    // 1 & 2: the outermost stops anchor the ends of the gradient line.
    if stops[0].pos.is_none() {
        stops[0].pos = Some(0.0);
    }
    let last = stops.len() - 1;
    if stops[last].pos.is_none() {
        stops[last].pos = Some(1.0);
    }
    // 3: a stop may not precede one declared before it — clamp it up to the
    // largest position seen so far.
    let mut running = f32::NEG_INFINITY;
    for s in stops.iter_mut() {
        if let Some(p) = s.pos {
            if p < running {
                s.pos = Some(running);
            } else {
                running = p;
            }
        }
    }
    // 4: each run of unpositioned stops spreads evenly between the positioned
    // stops around it — not evenly across the whole list.
    let mut i = 0;
    while i < stops.len() {
        if stops[i].pos.is_some() {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = start;
        while end < stops.len() && stops[end].pos.is_none() {
            end += 1;
        }
        // Steps 1 and 2 positioned both ends, so a run always has a positioned
        // neighbour on each side.
        let before = stops[start - 1].pos.unwrap_or(0.0);
        let after = stops.get(end).and_then(|s| s.pos).unwrap_or(1.0);
        let gaps = (end - start + 1) as f32;
        for (k, idx) in (start..end).enumerate() {
            stops[idx].pos = Some(before + (after - before) * (k as f32 + 1.0) / gaps);
        }
        i = end;
    }
}

/// Resolve lengths only after the gradient's used size is known. Percentage-
/// only gradients keep their already-fixed positions without another fixup.
#[cfg(test)]
pub(crate) fn resolve_gradient_color_stops(
    stops: &[GradientStop],
    line_length: f32,
    context: crate::types::TransformCtx,
) -> Vec<(Color, f32)> {
    resolve_gradient_color_stops_in_space(stops, line_length, context, None)
}

pub(crate) fn resolve_gradient_color_stops_in_space(
    stops: &[GradientStop],
    line_length: f32,
    context: crate::types::TransformCtx,
    interpolation: Option<super::color_interpolation::ColorInterpolationMethod>,
) -> Vec<(Color, f32)> {
    // The raster backend already interpolates in sRGB; explicit sRGB needs no
    // extra samples, while its authored method remains available for CSSOM.
    let interpolation = interpolation.filter(|method|
        method.space != super::color_interpolation::ColorInterpolationSpace::Srgb);
    let has_hints = stops.iter().any(|stop| stop.interpolation_hint);
    if !has_hints && interpolation.is_none()
        && stops
            .iter()
            .all(|stop| matches!(stop.authored_position, None | Some(GradientStopPosition::Angle(_))
                | Some(GradientStopPosition::LengthPercentage(CssLength::Percent(_)))))
    {
        return stops
            .iter()
            .map(|stop| (stop.color, stop.position))
            .collect();
    }
    let basis = line_length.max(f32::MIN_POSITIVE);
    let mut used: Vec<_> = stops
        .iter()
        .map(|stop| RawStop {
            color: stop.color,
            current_color: stop.current_color,
            authored_position: None,
            interpolation_hint: stop.interpolation_hint,
            pos: stop.authored_position.as_ref().map(|position| match position {
                GradientStopPosition::Angle(value) => *value / 360.0,
                GradientStopPosition::LengthPercentage(position) => position.resolve_vp(
                    context.font_px,
                    basis,
                    context.root_font_px,
                    context.viewport_w,
                    context.viewport_h,
                ) / basis,
            }),
        })
        .collect();
    fixup_color_stops(&mut used);
    if has_hints || interpolation.is_some() {
        let resolved = used.iter().map(|stop| super::gradient_hints::Stop {
            color: stop.color,
            position: stop.pos.unwrap_or(0.0),
            hint: stop.interpolation_hint,
        });
        if let Some(method) = interpolation {
            super::gradient_hints::expand_in_space(resolved, method)
        } else { super::gradient_hints::expand(resolved) }
    } else {
        used.iter()
            .map(|stop| (stop.color, stop.pos.unwrap_or(0.0)))
            .collect()
    }
}

fn parse_legacy_webkit_gradient(style: &mut ComputedStyle, layer: &str, name_at: usize) {
    let Some(open_offset) = layer[name_at..].find('(') else {
        return;
    };
    let Some(inner) = function_body(layer, name_at + open_offset) else {
        return;
    };
    let args = split_top_level_commas(inner);
    if args.len() < 4 || !args[0].trim().eq_ignore_ascii_case("linear") {
        return;
    }
    let point = |value: &str| -> Option<(f32, f32)> {
        let mut parts = value.split_whitespace();
        let coordinate = |part: &str| -> Option<f32> {
            match part.to_ascii_lowercase().as_str() {
                "left" | "top" => Some(0.0),
                "center" => Some(0.5),
                "right" | "bottom" => Some(1.0),
                _ => parse_stop_position(part),
            }
        };
        Some((coordinate(parts.next()?)?, coordinate(parts.next()?)?))
    };
    let (Some(from), Some(to)) = (point(&args[1]), point(&args[2])) else {
        return;
    };
    let angle = (to.0 - from.0).atan2(from.1 - to.1).to_degrees();
    let mut stops = Vec::new();
    for arg in args.iter().skip(3) {
        let arg = arg.trim();
        let lower = arg.to_ascii_lowercase();
        let (position, open) = if lower.starts_with("from(") {
            (0.0, 4)
        } else if lower.starts_with("to(") {
            (1.0, 2)
        } else if lower.starts_with("color-stop(") {
            let Some(inner) = function_body(arg, 10) else {
                return;
            };
            let components = split_top_level_commas(inner);
            if components.len() != 2 {
                continue;
            }
            let position = parse_stop_position(components[0].trim())
                .or_else(|| components[0].trim().parse::<f32>().ok());
            if let (Some(position), Some((color, current_color))) =
                (position, parse_gradient_stop_color(components[1].trim()))
            {
                stops.push(GradientStop {
                    color,
                    position,
                    current_color,
                    authored_position: Some(CssLength::Percent(position * 100.0).into()),
                    interpolation_hint: false,
                });
            }
            continue;
        } else {
            continue;
        };
        let Some(inner) = function_body(arg, open) else {
            return;
        };
        if let Some((color, current_color)) = parse_gradient_stop_color(inner.trim()) {
            stops.push(GradientStop {
                color,
                position,
                current_color,
                authored_position: Some(CssLength::Percent(position * 100.0).into()),
                interpolation_hint: false,
            });
        }
    }
    if stops.len() < 2 {
        return;
    }
    style.gradient_type = GradientType::Linear;
    style.gradient_direction = GradientDirection::Angle(angle);
    style.gradient_angle = angle;
    style.rare_mut().gradient_stops = stops;
    style.rare_mut().gradient_interpolation = None;
}

pub(super) fn gradient_function_name(name: &str) -> bool {
    [
        "linear-gradient",
        "radial-gradient",
        "repeating-linear-gradient",
        "repeating-radial-gradient",
        "conic-gradient",
        "repeating-conic-gradient",
        "-webkit-linear-gradient",
        "-webkit-radial-gradient",
        "-webkit-gradient",
    ]
    .iter()
    .any(|known| name.eq_ignore_ascii_case(known))
}

pub fn apply_gradient(style: &mut ComputedStyle, v: &str) {
    // `background` and `background-image` take a comma-separated list of
    // LAYERS, and only one gradient fits in `ComputedStyle`, so the first layer
    // carrying one wins. The later layers must stay out of it: their stops are
    // not part of this gradient's colour stop list.
    let layers = split_top_level_commas(v);
    let Some(layer) = layers.iter().find_map(|layer| {
        let (start, end) = super::syntax::find_top_level_function(layer, gradient_function_name)?;
        Some(&layer[start..end])
    }) else {
        return;
    };
    let Some((name, body_start, true)) = super::syntax::name_token(layer) else {
        return;
    };
    if name.eq_ignore_ascii_case("-webkit-gradient") {
        parse_legacy_webkit_gradient(style, layer, 0);
        return;
    }
    let kind = if name.eq_ignore_ascii_case("repeating-linear-gradient") {
        GradientType::RepeatingLinear
    } else if name.eq_ignore_ascii_case("repeating-radial-gradient") {
        GradientType::RepeatingRadial
    } else if name.eq_ignore_ascii_case("repeating-conic-gradient") {
        GradientType::RepeatingConic
    } else if name.eq_ignore_ascii_case("conic-gradient") {
        GradientType::Conic
    } else if name.to_ascii_lowercase().ends_with("linear-gradient") {
        GradientType::Linear
    } else if name.to_ascii_lowercase().ends_with("radial-gradient") {
        GradientType::Radial
    } else {
        return;
    };
    let Some((inner, _)) = super::syntax::function_body(layer, body_start) else {
        return;
    };
    let mut args = split_top_level_commas(inner);
    if args.is_empty() {
        return;
    }

    let mut interpolation = None;
    let mut prelude = super::syntax::split_component_tokens(args[0]);
    let descriptor = {
        let tokens = &mut prelude;
        if let Some(at) = tokens.iter().position(|token| super::syntax::keyword_eq(token, "in")) {
            let count = if tokens.get(at + 2).is_some_and(|token|
                super::color_interpolation::HueInterpolation::parse(token).is_some()) { 4 } else { 2 };
            let Some(method) = tokens.get(at..at + count)
                .and_then(super::color_interpolation::ColorInterpolationMethod::parse_tokens) else { return; };
            interpolation = Some(method);
            tokens.drain(at..at + count);
            if tokens.first().is_some_and(|token| parse_gradient_stop_color(token).is_some()) { return; }
            Some(tokens.join(" "))
        } else { None }
    };
    if let Some(descriptor) = descriptor.as_deref() {
        if descriptor.is_empty() {
            args.remove(0);
            if args.is_empty() { return; }
            prelude = super::syntax::split_component_tokens(args[0]);
        }
        else { args[0] = descriptor; }
        if args.is_empty() { return; }
    }

    let direction = (!kind.is_radial() && !kind.is_conic())
        .then(|| parse_gradient_direction(&prelude))
        .flatten();
    let radial_descriptor = if kind.is_radial() {
        prelude.first()
            .is_none_or(|color| parse_gradient_stop_color(color).is_none())
            .then(|| args.remove(0))
    } else {
        None
    };
    if direction.is_some() {
        args.remove(0);
    }
    let mut conic_angle = 0.0;
    let mut conic_position = (CssLength::Percent(50.0), CssLength::Percent(50.0));
    if kind.is_conic() {
        let mut tokens = prelude;
        if tokens.first().is_some_and(|token| super::syntax::keyword_eq(token, "from") || super::syntax::keyword_eq(token, "at")) {
            if super::syntax::keyword_eq(tokens[0], "from") {
                let Some(angle) = tokens.get(1).and_then(|value| super::calc::parse_css_angle_or_zero_deg(value)) else { return; };
                conic_angle = angle;
                tokens.drain(..2);
            }
            if !tokens.is_empty() {
                if !super::syntax::keyword_eq(tokens[0], "at") { return; }
                let Some(position) = super::property_defs::parse_background_position_pair(&tokens[1..].join(" ")) else { return; };
                conic_position = position;
            }
            args.remove(0);
        }
    }
    let mut raw = Vec::with_capacity(args.len());
    let mut color_components = 0;
    let mut previous_hint = false;
    for (index, component) in args.iter().enumerate() {
        let previous_stop_count = raw.len();
        if push_color_stop(component, kind.is_conic(), &mut raw) {
            color_components += raw.len() - previous_stop_count;
            previous_hint = false;
        } else if index > 0
            && index + 1 < args.len()
            && !previous_hint
            && let Some((authored_position, pos)) = parse_gradient_stop_position(component.trim(), kind.is_conic())
        {
            raw.push(RawStop {
                color: Color::TRANSPARENT,
                current_color: false,
                pos,
                authored_position: Some(authored_position),
                interpolation_hint: true,
            });
            previous_hint = true;
        } else {
            return;
        }
    }
    if color_components == 0 {
        return;
    }
    match kind {
        GradientType::Linear | GradientType::RepeatingLinear => {
            // **The direction is OPTIONAL** (css-images-3 §3.4.1). Only consume
            // the first component when it really is one; otherwise it is a
            // colour stop and belongs to the stop list.
            style.gradient_direction = direction.unwrap_or_default();
            style.gradient_angle = match style.gradient_direction {
                GradientDirection::Angle(angle) => angle,
                GradientDirection::Corner { x, y } => match (x, y) {
                    (1, -1) => 45.0,
                    (1, 1) => 135.0,
                    (-1, 1) => 225.0,
                    _ => 315.0,
                },
            };
        }
        GradientType::Radial | GradientType::RepeatingRadial => {
            // The first component is the optional
            // `[<shape> || <size>] [at <position>]` descriptor exactly when it
            // is not a colour stop. The test is on the component's COLOUR part,
            // since a positioned first stop (`red 10%`) is not a `<color>` on
            // its own and would otherwise be eaten as a descriptor.
            if let Some(descriptor) = radial_descriptor {
                if !apply_radial_gradient_descriptor(style, descriptor) {
                    return;
                }
            } else {
                reset_radial_gradient_descriptor(style);
            }
        }
        GradientType::None => {}
        GradientType::Conic | GradientType::RepeatingConic => {
            reset_radial_gradient_descriptor(style);
            style.gradient_angle = conic_angle;
            style.gradient_direction = GradientDirection::Angle(conic_angle);
            (style.gradient_radial_position_x, style.gradient_radial_position_y) = conic_position;
        }
    }

    style.gradient_type = kind;
    style.rare_mut().gradient_interpolation = interpolation;
    fixup_color_stops(&mut raw);
    let stops = &mut style.rare_mut().gradient_stops;
    stops.clear();
    stops.extend(raw.iter().map(|s| GradientStop {
        color: s.color,
        position: s.pos.unwrap_or(0.0),
        current_color: s.current_color,
        authored_position: s.authored_position.clone(),
        interpolation_hint: s.interpolation_hint,
    }));
}

fn reset_radial_gradient_descriptor(style: &mut ComputedStyle) {
    style.gradient_radial_shape = GradientRadialShape::Ellipse;
    style.gradient_radial_size = GradientRadialSize::FarthestCorner;
    style.gradient_radial_radius_x = CssLength::Auto;
    style.gradient_radial_radius_y = CssLength::Auto;
    style.gradient_radial_position_x = CssLength::Percent(50.0);
    style.gradient_radial_position_y = CssLength::Percent(50.0);
}

fn apply_radial_gradient_descriptor(style: &mut ComputedStyle, descriptor: &str) -> bool {
    let tokens = super::syntax::split_component_tokens(descriptor);
    let at = tokens.iter().position(|t| super::syntax::keyword_eq(t, "at"));
    let before = &tokens[..at.unwrap_or(tokens.len())];
    let position = if let Some(at) = at {
        let position = tokens[at + 1..].join(" ");
        let Some(position) = super::property_defs::parse_background_position_pair(&position) else {
            return false;
        };
        Some(position)
    } else {
        None
    };
    let mut shape = None;
    let mut size = None;
    let mut radius_tokens = Vec::new();
    for token in before {
        let keyword = super::syntax::keyword_token(token);
        match keyword.as_deref() {
            Some(word) if (word.eq_ignore_ascii_case("circle") || word.eq_ignore_ascii_case("ellipse")) && shape.is_none() => {
                shape = Some(if word.eq_ignore_ascii_case("circle") {
                    GradientRadialShape::Circle
                } else {
                    GradientRadialShape::Ellipse
                });
            }
            Some(word) if ["closest-side", "farthest-side", "closest-corner", "farthest-corner"]
                .iter().any(|size| word.eq_ignore_ascii_case(size)) && size.is_none() =>
            {
                size = Some(match word {
                    word if word.eq_ignore_ascii_case("closest-side") => GradientRadialSize::ClosestSide,
                    word if word.eq_ignore_ascii_case("farthest-side") => GradientRadialSize::FarthestSide,
                    word if word.eq_ignore_ascii_case("closest-corner") => GradientRadialSize::ClosestCorner,
                    _ => GradientRadialSize::FarthestCorner,
                });
            }
            _ => {
                radius_tokens.push(*token);
            }
        }
    }
    let shape = shape.unwrap_or(if radius_tokens.len() == 1 {
        GradientRadialShape::Circle
    } else {
        GradientRadialShape::Ellipse
    });
    if radius_tokens.len() > 2
        || (size.is_some() && !radius_tokens.is_empty())
        || (shape == GradientRadialShape::Circle
            && !radius_tokens.is_empty() && radius_tokens.len() != 1)
        || (shape == GradientRadialShape::Ellipse && !radius_tokens.is_empty() && radius_tokens.len() != 2)
    {
        return false;
    }
    let mut radii = Vec::with_capacity(radius_tokens.len());
    for token in radius_tokens {
        let percent = shape == GradientRadialShape::Ellipse;
        let length = if !percent && super::calc::is_math_function(token) {
            super::calc::parse_math_length_without_percentage(token)
        } else {
            super::value_parse::parse_box_length(token, super::value_parse::BoxLengthGrammar::Padding)
        };
        let Some(length) = length else { return false; };
        if !percent && length.has_percentage() { return false; }
        radii.push(length);
    }
    reset_radial_gradient_descriptor(style);
    style.gradient_radial_shape = shape;
    if let Some(size) = size {
        style.gradient_radial_size = size;
    }
    if let Some(rx) = radii.first() {
        style.gradient_radial_radius_x = rx.clone();
        style.gradient_radial_radius_y = radii.get(1).cloned().unwrap_or_else(|| rx.clone());
    }

    if let Some((x, y)) = position {
        style.gradient_radial_position_x = x;
        style.gradient_radial_position_y = y;
    }
    true
}

pub fn apply_font_shorthand(style: &mut ComputedStyle, v: &str) {
    let Some(super::font::ParsedFontShorthand::Explicit(parsed)) =
        super::font::parse_font_shorthand(v) else { return; };
    apply_parsed_font_shorthand(style, parsed);
}

pub(crate) fn apply_parsed_font_shorthand(style: &mut ComputedStyle, parsed: super::font::FontShorthand) {
    let inherited_font_weight = style.relative_font_weight_base.unwrap_or(style.font_weight);
    style.font_style = parsed.style;
    style.small_caps = parsed.small_caps;
    CSS_INITIAL_STYLE.with(|defaults| {
        style.font_variant_alternates.clone_from(&defaults.font_variant_alternates);
        if parsed.small_caps {
            style.font_variant_caps.clear();
            style.font_variant_caps.push_str("small-caps");
        } else {
            style.font_variant_caps.clone_from(&defaults.font_variant_caps);
        }
        style.font_variant_east_asian.clone_from(&defaults.font_variant_east_asian);
        style.font_variant_emoji.clone_from(&defaults.font_variant_emoji);
        style.font_variant_ligatures.clone_from(&defaults.font_variant_ligatures);
        style.font_kerning = defaults.font_kerning;
        style.font_variant_numeric.clone_from(&defaults.font_variant_numeric);
        style.font_variant_position.clone_from(&defaults.font_variant_position);
        style.font_stretch = parsed.stretch.unwrap_or(defaults.font_stretch);
    });
    style.font_weight = match parsed.weight {
        super::font::ShorthandWeight::Absolute(weight) => weight,
        super::font::ShorthandWeight::Bolder => super::font::relative_bolder(inherited_font_weight),
        super::font::ShorthandWeight::Lighter => super::font::relative_lighter(inherited_font_weight),
    };
    style.font_size = parsed.size;
    style.line_height = parsed.line_height;
    style.font_family = parsed.family;
    if let Some(rare) = style.rare.as_deref_mut() {
        rare.font_feature_settings.clear();
        rare.compiled_font_feature_settings = None;
        rare.compiled_variant_features = None;
        rare.font_variation_settings.clear();
    }

}


