//! css-borders-4 §3.9 corner shaping (`corner-*-shape`, `corner-shape`, the
//! `corner*` shorthands) and the side radius shorthands of §3.1
//! (`border-top-radius`, `border-block-start-radius`, ...).
//!
//! A corner shape computes to one superellipse parameter `K`
//! (`superellipse(K)`): `round` 1, `scoop` -1, `bevel` 0, `squircle` 2,
//! `notch` -infinity, `square` infinity. It lives in
//! `RareStyle::corner_shapes` (top-left, top-right, bottom-right,
//! bottom-left), so a style that never names a corner shape carries nothing.
//! Paint and hit testing read the shapes through
//! `ComputedStyle::corner_shapes` and build every contour with
//! `types::corner_geometry::contour`.

use super::properties::PropertyId;
use super::property_defs::PropertyDef;
use crate::types::{ComputedStyle, CssLength, LogicalCornerSlot, LogicalDeclaration};

/// The initial `corner-*-shape`: `round`, `superellipse(1)`.
pub(crate) const ROUND: f32 = 1.0;

#[derive(Clone, Copy, PartialEq)]
enum Family {
    /// `corner-*-shape` and `corner-shape`.
    Shape,
    /// `border-<side>-radius`: radii before and after one slash.
    Radius,
    /// `corner`, `corner-<corner>`, `corner-<side>`: `normal | <radius> || <shape>`
    /// per corner, corners separated by slashes.
    Corner,
}

use LogicalCornerSlot::{
    BottomLeft as BL, BottomRight as BR, EndEnd as EE, EndStart as ES, StartEnd as SE,
    StartStart as SS, TopLeft as TL, TopRight as TR,
};

const BOX: &[LogicalCornerSlot] = &[TL, TR, BR, BL];

fn targets(id: PropertyId) -> Option<(Family, &'static [LogicalCornerSlot])> {
    use PropertyId::*;
    use Family::{Radius, Shape};
    Some(match id {
        CornerShape => (Shape, BOX),
        CornerTopLeftShape => (Shape, &[TL]),
        CornerTopRightShape => (Shape, &[TR]),
        CornerBottomRightShape => (Shape, &[BR]),
        CornerBottomLeftShape => (Shape, &[BL]),
        CornerStartStartShape => (Shape, &[SS]),
        CornerStartEndShape => (Shape, &[SE]),
        CornerEndStartShape => (Shape, &[ES]),
        CornerEndEndShape => (Shape, &[EE]),
        CornerTopShape => (Shape, &[TL, TR]),
        CornerRightShape => (Shape, &[TR, BR]),
        CornerBottomShape => (Shape, &[BL, BR]),
        CornerLeftShape => (Shape, &[TL, BL]),
        CornerBlockStartShape => (Shape, &[SS, SE]),
        CornerBlockEndShape => (Shape, &[ES, EE]),
        CornerInlineStartShape => (Shape, &[SS, ES]),
        CornerInlineEndShape => (Shape, &[SE, EE]),
        BorderTopRadius => (Radius, &[TL, TR]),
        BorderRightRadius => (Radius, &[TR, BR]),
        BorderBottomRadius => (Radius, &[BL, BR]),
        BorderLeftRadius => (Radius, &[TL, BL]),
        BorderBlockStartRadius => (Radius, &[SS, SE]),
        BorderBlockEndRadius => (Radius, &[ES, EE]),
        BorderInlineStartRadius => (Radius, &[SS, ES]),
        BorderInlineEndRadius => (Radius, &[SE, EE]),
        Corner => (Family::Corner, BOX),
        CornerTopLeft => (Family::Corner, &[TL]),
        CornerTopRight => (Family::Corner, &[TR]),
        CornerBottomRight => (Family::Corner, &[BR]),
        CornerBottomLeft => (Family::Corner, &[BL]),
        CornerStartStart => (Family::Corner, &[SS]),
        CornerStartEnd => (Family::Corner, &[SE]),
        CornerEndStart => (Family::Corner, &[ES]),
        CornerEndEnd => (Family::Corner, &[EE]),
        CornerTop => (Family::Corner, &[TL, TR]),
        CornerRight => (Family::Corner, &[TR, BR]),
        CornerBottom => (Family::Corner, &[BL, BR]),
        CornerLeft => (Family::Corner, &[TL, BL]),
        CornerBlockStart => (Family::Corner, &[SS, SE]),
        CornerBlockEnd => (Family::Corner, &[ES, EE]),
        CornerInlineStart => (Family::Corner, &[SS, ES]),
        CornerInlineEnd => (Family::Corner, &[SE, EE]),
        _ => return None,
    })
}

/// Property names, for `properties::resolve_by_name`.
pub(crate) fn property_id(name: &str) -> Option<PropertyId> {
    use PropertyId::*;
    Some(match name {
        "border-shape" => BorderShape,
        "corner-shape" => CornerShape,
        "corner-top-left-shape" => CornerTopLeftShape,
        "corner-top-right-shape" => CornerTopRightShape,
        "corner-bottom-right-shape" => CornerBottomRightShape,
        "corner-bottom-left-shape" => CornerBottomLeftShape,
        "corner-start-start-shape" => CornerStartStartShape,
        "corner-start-end-shape" => CornerStartEndShape,
        "corner-end-start-shape" => CornerEndStartShape,
        "corner-end-end-shape" => CornerEndEndShape,
        "corner-top-shape" => CornerTopShape,
        "corner-right-shape" => CornerRightShape,
        "corner-bottom-shape" => CornerBottomShape,
        "corner-left-shape" => CornerLeftShape,
        "corner-block-start-shape" => CornerBlockStartShape,
        "corner-block-end-shape" => CornerBlockEndShape,
        "corner-inline-start-shape" => CornerInlineStartShape,
        "corner-inline-end-shape" => CornerInlineEndShape,
        "border-top-radius" => BorderTopRadius,
        "border-right-radius" => BorderRightRadius,
        "border-bottom-radius" => BorderBottomRadius,
        "border-left-radius" => BorderLeftRadius,
        "border-block-start-radius" => BorderBlockStartRadius,
        "border-block-end-radius" => BorderBlockEndRadius,
        "border-inline-start-radius" => BorderInlineStartRadius,
        "border-inline-end-radius" => BorderInlineEndRadius,
        "corner" => Corner,
        "corner-top-left" => CornerTopLeft,
        "corner-top-right" => CornerTopRight,
        "corner-bottom-right" => CornerBottomRight,
        "corner-bottom-left" => CornerBottomLeft,
        "corner-start-start" => CornerStartStart,
        "corner-start-end" => CornerStartEnd,
        "corner-end-start" => CornerEndStart,
        "corner-end-end" => CornerEndEnd,
        "corner-top" => CornerTop,
        "corner-right" => CornerRight,
        "corner-bottom" => CornerBottom,
        "corner-left" => CornerLeft,
        "corner-block-start" => CornerBlockStart,
        "corner-block-end" => CornerBlockEnd,
        "corner-inline-start" => CornerInlineStart,
        "corner-inline-end" => CornerInlineEnd,
        _ => return None,
    })
}

macro_rules! defs {
    ($($id:ident $name:literal $copy:expr, [$($long:ident),*];)*) => {
        fn shape_property_def(id: PropertyId) -> Option<&'static PropertyDef> {
            Some(match id {
                $(PropertyId::$id => &PropertyDef {
                    id: PropertyId::$id, name: $name, inherited: false,
                    apply: |style, value| apply(style, PropertyId::$id, value),
                    copy: $copy,
                    longhands: &[$(PropertyId::$long),*],
                },)*
                _ => return None,
            })
        }
    };
}

fn copy_noop(_: &mut ComputedStyle, _: &ComputedStyle) {}

/// css-borders-4 §7 `border-shape` (`css::border_shape`).
static BORDER_SHAPE_DEF: PropertyDef = PropertyDef {
    id: PropertyId::BorderShape, name: "border-shape", inherited: false,
    apply: super::border_shape::apply, copy: super::border_shape::copy, longhands: &[],
};

pub(crate) fn property_def(id: PropertyId) -> Option<&'static PropertyDef> {
    if id == PropertyId::BorderShape {
        return Some(&BORDER_SHAPE_DEF);
    }
    shape_property_def(id)
}

fn copy_shape<const I: usize>(dst: &mut ComputedStyle, src: &ComputedStyle) {
    let value = src.rare.as_ref().map_or(ROUND, |rare| rare.corner_shapes[I]);
    if value != ROUND || dst.rare.as_ref().is_some_and(|rare| rare.corner_shapes[I] != ROUND) {
        dst.rare_mut().corner_shapes[I] = value;
    }
}

defs! {
    CornerShape "corner-shape" copy_noop,
        [CornerTopLeftShape, CornerTopRightShape, CornerBottomRightShape, CornerBottomLeftShape];
    CornerTopLeftShape "corner-top-left-shape" copy_shape::<0>, [];
    CornerTopRightShape "corner-top-right-shape" copy_shape::<1>, [];
    CornerBottomRightShape "corner-bottom-right-shape" copy_shape::<2>, [];
    CornerBottomLeftShape "corner-bottom-left-shape" copy_shape::<3>, [];
    CornerStartStartShape "corner-start-start-shape" copy_noop, [];
    CornerStartEndShape "corner-start-end-shape" copy_noop, [];
    CornerEndStartShape "corner-end-start-shape" copy_noop, [];
    CornerEndEndShape "corner-end-end-shape" copy_noop, [];
    CornerTopShape "corner-top-shape" copy_noop, [CornerTopLeftShape, CornerTopRightShape];
    CornerRightShape "corner-right-shape" copy_noop, [CornerTopRightShape, CornerBottomRightShape];
    CornerBottomShape "corner-bottom-shape" copy_noop, [CornerBottomLeftShape, CornerBottomRightShape];
    CornerLeftShape "corner-left-shape" copy_noop, [CornerTopLeftShape, CornerBottomLeftShape];
    CornerBlockStartShape "corner-block-start-shape" copy_noop, [CornerStartStartShape, CornerStartEndShape];
    CornerBlockEndShape "corner-block-end-shape" copy_noop, [CornerEndStartShape, CornerEndEndShape];
    CornerInlineStartShape "corner-inline-start-shape" copy_noop, [CornerStartStartShape, CornerEndStartShape];
    CornerInlineEndShape "corner-inline-end-shape" copy_noop, [CornerStartEndShape, CornerEndEndShape];
    BorderTopRadius "border-top-radius" copy_noop, [BorderTopLeftRadius, BorderTopRightRadius];
    BorderRightRadius "border-right-radius" copy_noop, [BorderTopRightRadius, BorderBottomRightRadius];
    BorderBottomRadius "border-bottom-radius" copy_noop, [BorderBottomLeftRadius, BorderBottomRightRadius];
    BorderLeftRadius "border-left-radius" copy_noop, [BorderTopLeftRadius, BorderBottomLeftRadius];
    BorderBlockStartRadius "border-block-start-radius" copy_noop, [BorderStartStartRadius, BorderStartEndRadius];
    BorderBlockEndRadius "border-block-end-radius" copy_noop, [BorderEndStartRadius, BorderEndEndRadius];
    BorderInlineStartRadius "border-inline-start-radius" copy_noop, [BorderStartStartRadius, BorderEndStartRadius];
    BorderInlineEndRadius "border-inline-end-radius" copy_noop, [BorderStartEndRadius, BorderEndEndRadius];
    Corner "corner" copy_noop, [BorderTopLeftRadius, BorderTopRightRadius, BorderBottomRightRadius,
        BorderBottomLeftRadius, CornerTopLeftShape, CornerTopRightShape, CornerBottomRightShape,
        CornerBottomLeftShape];
    CornerTopLeft "corner-top-left" copy_noop, [BorderTopLeftRadius, CornerTopLeftShape];
    CornerTopRight "corner-top-right" copy_noop, [BorderTopRightRadius, CornerTopRightShape];
    CornerBottomRight "corner-bottom-right" copy_noop, [BorderBottomRightRadius, CornerBottomRightShape];
    CornerBottomLeft "corner-bottom-left" copy_noop, [BorderBottomLeftRadius, CornerBottomLeftShape];
    CornerStartStart "corner-start-start" copy_noop, [BorderStartStartRadius, CornerStartStartShape];
    CornerStartEnd "corner-start-end" copy_noop, [BorderStartEndRadius, CornerStartEndShape];
    CornerEndStart "corner-end-start" copy_noop, [BorderEndStartRadius, CornerEndStartShape];
    CornerEndEnd "corner-end-end" copy_noop, [BorderEndEndRadius, CornerEndEndShape];
    CornerTop "corner-top" copy_noop, [BorderTopLeftRadius, BorderTopRightRadius, CornerTopLeftShape,
        CornerTopRightShape];
    CornerRight "corner-right" copy_noop, [BorderTopRightRadius, BorderBottomRightRadius,
        CornerTopRightShape, CornerBottomRightShape];
    CornerBottom "corner-bottom" copy_noop, [BorderBottomLeftRadius, BorderBottomRightRadius,
        CornerBottomLeftShape, CornerBottomRightShape];
    CornerLeft "corner-left" copy_noop, [BorderTopLeftRadius, BorderBottomLeftRadius, CornerTopLeftShape,
        CornerBottomLeftShape];
    CornerBlockStart "corner-block-start" copy_noop, [BorderStartStartRadius, BorderStartEndRadius,
        CornerStartStartShape, CornerStartEndShape];
    CornerBlockEnd "corner-block-end" copy_noop, [BorderEndStartRadius, BorderEndEndRadius,
        CornerEndStartShape, CornerEndEndShape];
    CornerInlineStart "corner-inline-start" copy_noop, [BorderStartStartRadius, BorderEndStartRadius,
        CornerStartStartShape, CornerEndStartShape];
    CornerInlineEnd "corner-inline-end" copy_noop, [BorderStartEndRadius, BorderEndEndRadius,
        CornerStartEndShape, CornerEndEndShape];
}

/// `<corner-shape-value>`: a keyword or `superellipse(<number> | infinity | -infinity)`.
pub(crate) fn parse_shape(value: &str) -> Option<f32> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    match lower.as_str() {
        "round" => return Some(1.0),
        "scoop" => return Some(-1.0),
        "bevel" => return Some(0.0),
        "squircle" => return Some(2.0),
        "notch" => return Some(f32::NEG_INFINITY),
        "square" => return Some(f32::INFINITY),
        _ => {}
    }
    let inner = lower.strip_prefix("superellipse(")?.strip_suffix(')')?.trim();
    match inner {
        "infinity" => return Some(f32::INFINITY),
        "-infinity" => return Some(f32::NEG_INFINITY),
        _ => {}
    }
    if inner.is_empty() || inner.contains(',') {
        return None;
    }
    let number = super::calc::parse_css_number(inner)
        .or_else(|| super::calc::parse_calc_number(inner))?;
    (!number.is_nan()).then_some(number)
}

/// The computed `superellipse(K)` form (css-borders-4 §3.9.1).
pub(crate) fn serialize_shape(k: f32) -> String {
    if k == f32::INFINITY {
        "superellipse(infinity)".into()
    } else if k == f32::NEG_INFINITY {
        "superellipse(-infinity)".into()
    } else {
        format!("superellipse({})", (k * 1e6).round() / 1e6)
    }
}

fn slash_parts(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for at in super::syntax::top_level_delimiters(value, b'/') {
        parts.push(value[start..at].trim());
        start = at + 1;
    }
    parts.push(value[start..].trim());
    parts
}

/// Expand 1..=n listed values to n (box order for four, copy for two).
fn expand<T: Clone>(values: Vec<T>, n: usize) -> Option<Vec<T>> {
    if values.is_empty() || values.len() > n {
        return None;
    }
    Some(match (n, values.len()) {
        (_, len) if len == n => values,
        (2, 1) => vec![values[0].clone(), values[0].clone()],
        (4, 1) => vec![values[0].clone(); 4],
        (4, 2) => vec![values[0].clone(), values[1].clone(), values[0].clone(), values[1].clone()],
        (4, 3) => vec![values[0].clone(), values[1].clone(), values[2].clone(), values[1].clone()],
        _ => return None,
    })
}

fn radius_length(value: &str) -> Option<CssLength> {
    super::value_parse::parse_box_length(value, super::value_parse::BoxLengthGrammar::Padding)
}

/// One corner of the `corner*` shorthands: `normal | <radius>{1,2} || <shape>`.
fn parse_corner_item(value: &str) -> Option<((CssLength, CssLength), f32)> {
    let tokens = super::syntax::split_component_values(value);
    if tokens.len() == 1 && super::syntax::keyword_eq(tokens[0], "normal") {
        return Some(((CssLength::Px(0.0), CssLength::Px(0.0)), ROUND));
    }
    let mut shape = None;
    let mut lengths: Vec<CssLength> = Vec::new();
    let mut lengths_done = false;
    for token in tokens {
        if let Some(k) = parse_shape(token) {
            if shape.replace(k).is_some() {
                return None;
            }
            lengths_done = !lengths.is_empty();
        } else {
            let length = radius_length(token)?;
            if lengths_done || lengths.len() == 2 {
                return None;
            }
            lengths.push(length);
        }
    }
    if shape.is_none() && lengths.is_empty() {
        return None;
    }
    let x = lengths.first().cloned().unwrap_or(CssLength::Px(0.0));
    let y = lengths.get(1).cloned().unwrap_or_else(|| x.clone());
    Some(((x, y), shape.unwrap_or(ROUND)))
}

type Radius = (CssLength, CssLength);

/// css-borders-4 §3.9.3 `corner: <'corner-shape'> || <'border-radius'>`.
fn parse_corner_shorthand(value: &str) -> Option<Vec<(Radius, f32)>> {
    let tokens = super::property_defs::split_top_level_whitespace(value.trim());
    let is_shape = |token: &str| parse_shape(token).is_some();
    let leading = tokens.iter().take_while(|token| is_shape(token)).count();
    let trailing = tokens.iter().rev().take_while(|token| is_shape(token)).count();
    let (shapes, radii) = if leading > 0 {
        (&tokens[..leading], &tokens[leading..])
    } else {
        (&tokens[tokens.len() - trailing..], &tokens[..tokens.len() - trailing])
    };
    if shapes.len() > 4 || radii.iter().any(|token| is_shape(token)) || (shapes.is_empty() && radii.is_empty()) {
        return None;
    }
    let shapes = if shapes.is_empty() { vec![ROUND; 4] }
        else { expand(shapes.iter().map(|token| parse_shape(token)).collect::<Option<Vec<_>>>()?, 4)? };
    let radii = if radii.is_empty() {
        vec![(CssLength::Px(0.0), CssLength::Px(0.0)); 4]
    } else {
        let text = radii.join(" ");
        let parts = slash_parts(&text);
        if parts.len() > 2 {
            return None;
        }
        let list = |part: &str| super::syntax::split_component_values(part).into_iter()
            .map(radius_length).collect::<Option<Vec<_>>>().and_then(|values| expand(values, 4));
        let horizontal = list(parts[0])?;
        let vertical = match parts.get(1) { Some(part) => list(part)?, None => horizontal.clone() };
        horizontal.into_iter().zip(vertical).collect()
    };
    Some(radii.into_iter().zip(shapes).collect())
}

enum Parsed {
    Shapes(Vec<f32>),
    Radii(Vec<Radius>),
    Corners(Vec<(Radius, f32)>),
}

fn parse(id: PropertyId, value: &str) -> Option<(Parsed, &'static [LogicalCornerSlot])> {
    let (family, slots) = targets(id)?;
    let n = slots.len();
    let parsed = match family {
        Family::Shape => {
            let shapes = super::syntax::split_component_values(value).into_iter()
                .map(parse_shape).collect::<Option<Vec<_>>>()?;
            Parsed::Shapes(expand(shapes, n)?)
        }
        Family::Radius => {
            let parts = slash_parts(value);
            if parts.len() > 2 {
                return None;
            }
            let list = |part: &str| super::syntax::split_component_values(part).into_iter()
                .map(radius_length).collect::<Option<Vec<_>>>()
                .and_then(|values| expand(values, n));
            let horizontal = list(parts[0])?;
            let vertical = match parts.get(1) { Some(part) => list(part)?, None => horizontal.clone() };
            Parsed::Radii(horizontal.into_iter().zip(vertical).collect())
        }
        Family::Corner => {
            if let Some(corners) = (n == 4).then(|| parse_corner_shorthand(value)).flatten() {
                return Some((Parsed::Corners(corners), slots));
            }
            // WPT's tentative per-corner form, `<radius> <shape> / ...`.
            let items = slash_parts(value).into_iter().map(parse_corner_item).collect::<Option<Vec<_>>>()?;
            Parsed::Corners(expand(items, n)?)
        }
    };
    Some((parsed, slots))
}

pub(crate) fn is_property(id: PropertyId) -> bool {
    id == PropertyId::BorderShape || targets(id).is_some()
}

/// Grammar check for `supports::declaration_grammar`.
pub(crate) fn declaration_valid(id: PropertyId, value: &str) -> Option<bool> {
    if id == PropertyId::BorderShape {
        return Some(super::border_shape::valid(value));
    }
    targets(id)?;
    Some(parse(id, value).is_some())
}

fn corner_index(slot: LogicalCornerSlot) -> Option<usize> {
    match slot {
        TL => Some(0),
        TR => Some(1),
        BR => Some(2),
        BL => Some(3),
        _ => None,
    }
}

/// Set one physical corner's radius (`apply::apply_logical_declarations`
/// resolves logical ones through here too).
pub(crate) fn set_physical_radius(style: &mut ComputedStyle, index: usize, (x, y): Radius) {
    let border = &mut style.border;
    match index {
        0 => {
            border.border_top_left_radius = x;
            border.border_top_left_radius_y = y;
            border.border_radius = border.border_top_left_radius.clone();
        }
        1 => {
            border.border_top_right_radius = x;
            border.border_top_right_radius_y = y;
        }
        2 => {
            border.border_bottom_right_radius = x;
            border.border_bottom_right_radius_y = y;
        }
        _ => {
            border.border_bottom_left_radius = x;
            border.border_bottom_left_radius_y = y;
        }
    }
}

pub(crate) fn set_physical_shape(style: &mut ComputedStyle, index: usize, k: f32) {
    if k != ROUND || style.rare.as_ref().is_some_and(|rare| rare.corner_shapes[index] != ROUND) {
        style.rare_mut().corner_shapes[index] = k;
    }
}

fn set_radius(style: &mut ComputedStyle, slot: LogicalCornerSlot, radius: Radius) {
    match corner_index(slot) {
        // A physical value after a pending logical one keeps declaration
        // order by joining the logical list (`apply.rs` does the same).
        Some(index) if style.rare.as_ref().is_none_or(|rare| rare.logical_declarations.is_empty()) => {
            set_physical_radius(style, index, radius)
        }
        _ => style.rare_mut().logical_declarations.push(LogicalDeclaration::Corner(slot, radius.0, radius.1)),
    }
}

fn set_shape(style: &mut ComputedStyle, slot: LogicalCornerSlot, k: f32) {
    match corner_index(slot) {
        Some(index) if style.rare.as_ref().is_none_or(|rare| rare.logical_declarations.is_empty()) => {
            set_physical_shape(style, index, k)
        }
        _ => style.rare_mut().logical_declarations.push(LogicalDeclaration::CornerShape(slot, k)),
    }
}

/// Resolve a `LogicalDeclaration::CornerShape` against the final axes.
pub(crate) fn apply_logical_shape(
    style: &mut ComputedStyle,
    slot: LogicalCornerSlot,
    k: f32,
    wm: crate::types::WritingMode,
    dir: crate::types::Direction,
) {
    if let Some(index) = corner_index(crate::types::logical::physical_corner(slot, wm, dir)) {
        set_physical_shape(style, index, k);
    }
}

fn apply(style: &mut ComputedStyle, id: PropertyId, value: &str) {
    let Some((parsed, slots)) = parse(id, value) else { return };
    match parsed {
        Parsed::Shapes(shapes) => {
            for (&slot, k) in slots.iter().zip(shapes) {
                set_shape(style, slot, k);
            }
        }
        Parsed::Radii(radii) => {
            for (&slot, radius) in slots.iter().zip(radii) {
                set_radius(style, slot, radius);
            }
        }
        Parsed::Corners(corners) => {
            for (&slot, (radius, k)) in slots.iter().zip(corners) {
                set_radius(style, slot, radius);
                set_shape(style, slot, k);
            }
        }
    }
}

fn minimal(values: &[String]) -> Vec<String> {
    match values.len() {
        4 if values[1] == values[3] => {
            if values[0] == values[2] {
                if values[0] == values[1] { vec![values[0].clone()] } else { values[..2].to_vec() }
            } else {
                values[..3].to_vec()
            }
        }
        2 if values[0] == values[1] => vec![values[0].clone()],
        _ => values.to_vec(),
    }
}

fn radius_of(style: &ComputedStyle, index: usize) -> (&CssLength, &CssLength) {
    let border = &style.border;
    match index {
        0 => (&border.border_top_left_radius, &border.border_top_left_radius_y),
        1 => (&border.border_top_right_radius, &border.border_top_right_radius_y),
        2 => (&border.border_bottom_right_radius, &border.border_bottom_right_radius_y),
        _ => (&border.border_bottom_left_radius, &border.border_bottom_left_radius_y),
    }
}

/// `getComputedStyle` for the properties of this module.
pub(crate) fn computed_css(style: &ComputedStyle, property: &str, len: &dyn Fn(&CssLength) -> String) -> Option<String> {
    let id = property_id(property)?;
    if id == PropertyId::BorderShape {
        return Some(super::border_shape::computed_css(style));
    }
    let (family, slots) = targets(id)?;
    let (mode, direction) = style.logical_property_axes();
    let indices = slots.iter().map(|&slot| corner_index(crate::types::logical::physical_corner(
        slot, mode, direction))).collect::<Option<Vec<_>>>()?;
    let shapes = style.corner_shapes().unwrap_or([ROUND; 4]);
    let shape = |index: usize| serialize_shape(shapes[index]);
    Some(match family {
        Family::Shape => minimal(&indices.iter().map(|&index| shape(index)).collect::<Vec<_>>()).join(" "),
        Family::Radius => {
            let (horizontal, vertical): (Vec<_>, Vec<_>) = indices.iter()
                .map(|&index| { let (x, y) = radius_of(style, index); (len(x), len(y)) }).unzip();
            let (horizontal, vertical) = (minimal(&horizontal).join(" "), minimal(&vertical).join(" "));
            if horizontal == vertical { horizontal } else { format!("{horizontal} / {vertical}") }
        }
        Family::Corner => {
            let items = indices.iter().map(|&index| {
                let (x, y) = radius_of(style, index);
                let (x, y) = (len(x), len(y));
                if shapes[index] == ROUND && x == "0px" && y == "0px" {
                    return "normal".to_string();
                }
                let radius = if x == y { x } else { format!("{x} {y}") };
                format!("{radius} {}", shape(index))
            }).collect::<Vec<_>>();
            minimal(&items).join(" / ")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_shape_keywords_compute_to_superellipse_parameters() {
        assert_eq!(parse_shape("bevel"), Some(0.0));
        assert_eq!(parse_shape("superellipse(.5)"), Some(0.5));
        assert_eq!(parse_shape("superellipse( -infinity )"), Some(f32::NEG_INFINITY));
        assert_eq!(parse_shape("superellipse(calc(0.5 * 4))"), Some(2.0));
        assert_eq!(parse_shape("superellipse()"), None);
        assert_eq!(parse_shape("superellipse(1px)"), None);
        assert_eq!(serialize_shape(-1.0), "superellipse(-1)");
        assert_eq!(serialize_shape(f32::INFINITY), "superellipse(infinity)");
    }

    #[test]
    fn corner_shorthands_set_radii_and_shapes() {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "corner", "bevel 10px 20px / 5px");
        assert_eq!(style.corner_shapes(), Some([0.0; 4]));
        assert_eq!(style.border.border_top_right_radius, CssLength::Px(20.0));
        assert_eq!(style.border.border_top_right_radius_y, CssLength::Px(5.0));
        crate::css::apply_property(&mut style, "corner", "36px round / 18px bevel / 28px scoop / 20px notch");
        assert_eq!(style.corner_shapes(), Some([1.0, 0.0, -1.0, f32::NEG_INFINITY]));
        assert_eq!(style.border.border_top_right_radius, CssLength::Px(18.0));
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "corner-shape", "round");
        assert_eq!(style.corner_shapes(), None, "all-round styles carry no shapes");
        crate::css::apply_property(&mut style, "corner-top-shape", "scoop bevel");
        assert_eq!(style.corner_shapes(), Some([-1.0, 0.0, 1.0, 1.0]));
    }

    #[test]
    fn side_radius_shorthands_split_horizontal_and_vertical_at_the_slash() {
        // css-borders-4 §3.1: values before the slash are horizontal radii,
        // in the order top-left, top-right (bottom: bottom-left, bottom-right).
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "border-top-radius", "1px 2px / 3px 4px");
        assert_eq!(style.border.border_top_left_radius, CssLength::Px(1.0));
        assert_eq!(style.border.border_top_left_radius_y, CssLength::Px(3.0));
        assert_eq!(style.border.border_top_right_radius, CssLength::Px(2.0));
        assert_eq!(style.border.border_top_right_radius_y, CssLength::Px(4.0));
        crate::css::apply_property(&mut style, "border-bottom-radius", "5px 6px");
        assert_eq!(style.border.border_bottom_left_radius, CssLength::Px(5.0));
        assert_eq!(style.border.border_bottom_right_radius_y, CssLength::Px(6.0));
        assert!(declaration_valid(PropertyId::BorderTopRadius, "1px 2% / 3%") == Some(true));
        assert!(declaration_valid(PropertyId::BorderTopRadius, "1px 2px 3px") == Some(false));
    }
}
