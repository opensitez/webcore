//! Parsing `transform` and `transform-origin`.
//!
//! ⛔ Value PARSING, which had ended up in the file that APPLIES values.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use std::collections::{HashMap, HashSet};

/// Parse a CSS `transform` value string into a `CssTransform`.
pub fn parse_css_transform(v: &str) -> crate::types::CssTransform {
    parse_css_transform_checked(v).unwrap_or_default()
}

/// Parse a CSS `transform` value, rejecting the whole declaration if any
/// transform function is unknown or malformed.
pub fn parse_css_transform_checked(v: &str) -> Option<crate::types::CssTransform> {
    use crate::types::{CssTransform, TransformOp};
    let mut ops = Vec::new();
    let v = v.trim();
    if super::syntax::keyword_eq(v, "none") {
        return Some(CssTransform::default());
    }
    if v.is_empty() {
        return None;
    }
    let (leading, _) = super::syntax::trivia_prefix(v);
    let mut rest = &v[leading..];
    if rest.is_empty() { return None; }
    while !rest.is_empty() {
        let (trivia, _) = super::syntax::trivia_prefix(rest);
        rest = &rest[trivia..];
        if rest.is_empty() {
            break;
        }
        let (name, args_str, after_func) = transform_function_prefix(rest)?;
        let func = name.to_ascii_lowercase();
        rest = after_func;

        let raw = split_transform_args(args_str);
        let count = match func.as_str() {
            "translate" | "scale" | "skew" => 1..=2,
            "translate3d" | "scale3d" => 3..=3,
            "rotate3d" => 4..=4,
            "matrix" => 6..=6,
            "matrix3d" => 16..=16,
            _ => 1..=1,
        };
        if !count.contains(&raw.len()) {
            return None;
        }
        let len = |i: usize, percent: bool| parse_transform_length(raw[i], percent);
        // Transform functions, unlike the rotate property, allow literal zero.
        let ang = |i: usize| super::calc::parse_css_angle_or_zero_deg(raw[i]);
        let scale = |i: usize| parse_transform_scale(raw[i]);
        let number = |i: usize| super::calc::parse_css_number(raw[i]);

        match func.as_str() {
            "translate" => ops.push(TransformOp::Translate(
                len(0, true)?,
                if raw.len() == 2 {
                    len(1, true)?
                } else {
                    CssLength::Zero
                },
            )),
            "translatex" => ops.push(TransformOp::TranslateX(len(0, true)?)),
            "translatey" => ops.push(TransformOp::TranslateY(len(0, true)?)),
            "translate3d" => {
                ops.push(TransformOp::Translate(len(0, true)?, len(1, true)?));
                ops.push(TransformOp::TranslateZ(len(2, false)?));
            }
            "translatez" => {
                ops.push(TransformOp::TranslateZ(len(0, false)?));
            }
            "scale" => ops.push(TransformOp::Scale(
                scale(0)?,
                if raw.len() == 2 { scale(1)? } else { scale(0)? },
            )),
            "scalex" => ops.push(TransformOp::ScaleX(scale(0)?)),
            "scaley" => ops.push(TransformOp::ScaleY(scale(0)?)),
            "scale3d" => {
                let z = scale(2)?;
                if z == 1.0 {
                    ops.push(TransformOp::Scale(scale(0)?, scale(1)?));
                } else {
                    ops.push(TransformOp::Matrix3d(Box::new(crate::types::scale3d_matrix(scale(0)?, scale(1)?, z))));
                }
            }
            "scalez" => {
                let z = scale(0)?;
                if z != 1.0 {
                    ops.push(TransformOp::Matrix3d(Box::new(crate::types::scale3d_matrix(1.0, 1.0, z))));
                }
            }
            "rotate" | "rotatez" => ops.push(TransformOp::Rotate(ang(0)?)),
            "rotatex" | "rotatey" => {
                let axis = if func == "rotatex" { (1.0, 0.0, 0.0) } else { (0.0, 1.0, 0.0) };
                ops.push(TransformOp::Matrix3d(Box::new(
                    crate::types::rotate3d_matrix(axis.0, axis.1, axis.2, ang(0)?))));
            }
            "rotate3d" => {
                let (x, y, z) = (number(0)?, number(1)?, number(2)?);
                ops.push(TransformOp::Matrix3d(Box::new(crate::types::rotate3d_matrix(x, y, z, ang(3)?))));
            }
            "skew" => {
                let x = ang(0)?.to_radians().tan();
                let y = if raw.len() == 2 {
                    ang(1)?.to_radians().tan()
                } else {
                    0.0
                };
                ops.push(TransformOp::Matrix(1.0, y, x, 1.0, 0.0, 0.0));
            }
            "skewx" => ops.push(TransformOp::SkewX(ang(0)?)),
            "skewy" => ops.push(TransformOp::SkewY(ang(0)?)),
            "matrix" => ops.push(TransformOp::Matrix(
                number(0)?,
                number(1)?,
                number(2)?,
                number(3)?,
                number(4)?,
                number(5)?,
            )),
            "matrix3d" => {
                let mut m = [0.0; 16];
                for (i, value) in m.iter_mut().enumerate() {
                    *value = number(i)?;
                }
                ops.push(TransformOp::Matrix3d(Box::new(m)));
            }
            // css-transforms-2 §13.1: `perspective(none)` is the identity
            // (an infinite depth), which interpolation also pads with.
            "perspective" if raw[0].trim().eq_ignore_ascii_case("none") => {}
            "perspective" => {
                // css-transforms-2 §13.1: depths below 1px render as 1px.
                // Font- and viewport-relative depths resolve at use time.
                match len(0, false)? {
                    CssLength::Px(depth) if depth < 0.0 => return None,
                    CssLength::Px(depth) => {
                        let mut m = crate::types::MATRIX4_IDENTITY;
                        m[11] = -1.0 / depth.max(1.0);
                        ops.push(TransformOp::Matrix3d(Box::new(m)));
                    }
                    CssLength::Zero => {
                        let mut m = crate::types::MATRIX4_IDENTITY;
                        m[11] = -1.0;
                        ops.push(TransformOp::Matrix3d(Box::new(m)));
                    }
                    length => {
                        if length_is_negative_literal(&length) { return None; }
                        ops.push(TransformOp::Perspective(length));
                    }
                }
            }
            _ => return None,
        }
    }
    // Valid depth-only functions can intentionally produce no affine ops.
    Some(CssTransform { ops })
}

/// A negative relative length literal (`perspective(-1em)` is invalid).
fn length_is_negative_literal(length: &CssLength) -> bool {
    match length {
        CssLength::Em(v) | CssLength::Rem(v) | CssLength::Vw(v) | CssLength::Vh(v) => *v < 0.0,
        _ => false,
    }
}

fn transform_function_prefix(source: &str) -> Option<(std::borrow::Cow<'_, str>, &str, &str)> {
    let (trivia, _) = super::syntax::trivia_prefix(source);
    let source = &source[trivia..];
    let (name, body_start, function) = super::syntax::name_token(source)?;
    if !function { return None; }
    let (body, end) = super::syntax::function_body(source, body_start)?;
    Some((name, body, &source[end..]))
}

/// Geometry Interfaces 1 §6.2: parse a CSS transform list that has no
/// element or layout reference, and preserve whether it used a 3D function.
pub(crate) fn parse_geometry_matrix(source: &str) -> Option<(bool, [f64; 16])> {
    if source.is_empty() || super::syntax::keyword_eq(source, "none") {
        return Some((true, crate::types::MATRIX4_IDENTITY.map(f64::from)));
    }

    let contextual_length = |length: &CssLength| {
        matches!(length, CssLength::Em(_) | CssLength::Rem(_))
            || length.has_font_relative() || super::length_needs_container_context(length)
            || super::calc::length_needs_viewport_context(length)
    };
    // Include lengths inside numeric math, such as scale(sign(1em)).
    if super::syntax::numeric_components(source).iter().any(|component| {
        !component.unit.is_empty()
            && parse_transform_length(&source[component.range.clone()], true)
                .is_some_and(|length| contextual_length(&length))
    }) {
        return None;
    }
    let transform = parse_css_transform_checked(source)?;
    if transform.ops.iter().any(|op| match op {
        TransformOp::Translate(x, y) => x.has_percentage() || y.has_percentage(),
        TransformOp::TranslateX(length) | TransformOp::TranslateY(length)
        | TransformOp::TranslateZ(length) | TransformOp::Perspective(length) => length.has_percentage(),
        _ => false,
    }) {
        return None;
    }

    // Matrix strings are also accepted through the interface's stringifier.
    // Decode literal members directly to doubles before the renderer's f32
    // representation can round their values.
    if let Some((name, arguments, tail)) = transform_function_prefix(source)
        && super::syntax::trivia_prefix(tail).0 == tail.len()
        && (name.eq_ignore_ascii_case("matrix") || name.eq_ignore_ascii_case("matrix3d"))
        && let Some(values) = split_transform_args(arguments).into_iter()
            .map(|argument| argument.parse::<f64>().ok().filter(|value| value.is_finite()))
            .collect::<Option<Vec<_>>>()
    {
        if let Ok(values) = <[f64; 16]>::try_from(values.as_slice()) {
            return Some((false, values));
        }
        if let &[a, b, c, d, e, f] = values.as_slice() {
            return Some((true, [a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, e, f, 0.0, 1.0]));
        }
    }

    // The CSS parser can simplify an identity 3D operation into a 2D op.
    // Determine is2D from the original functions before their matrix fold.
    let mut is_2d = true;
    let mut rest = source;
    while let Some((name, _, tail)) = transform_function_prefix(rest) {
        is_2d &= !matches!(name.to_ascii_lowercase().as_str(),
            "matrix3d" | "translate3d" | "translatez" | "scale3d" | "scalez"
            | "rotate3d" | "rotatex" | "rotatey" | "rotatez" | "perspective");
        rest = tail;
    }

    let mut style = ComputedStyle::default();
    style.effects.css_transform = transform;
    let matrix = crate::renderer::display_list_builder::transform_matrix4(
        &style, 0.0, 0.0, &TransformCtx::default(),
    ).map(f64::from);
    Some((is_2d, matrix))
}

#[cfg(test)]
mod constant_depth_tests {
    use super::*;

    #[test]
    fn depth_translation_is_retained_without_changing_xy() {
        let transform = parse_css_transform_checked("translate3d(10px, 20px, -1px)").unwrap();
        assert!(matches!(transform.ops.as_slice(), [TransformOp::Translate(CssLength::Px(10.0), CssLength::Px(20.0)), TransformOp::TranslateZ(CssLength::Px(-1.0))]));
        assert!(parse_css_transform_checked("translateZ(20%)").is_none());
        assert!(matches!(parse_css_transform_checked("translateZ(-1px)").unwrap().ops.as_slice(), [TransformOp::TranslateZ(CssLength::Px(-1.0))]));
    }

    #[test]
    fn constant_depth_guard_excludes_nonplanar_transforms() {
        assert!(transform_list_has_constant_depth("translateZ(-1px) rotate(20deg) scale(2)"));
        for transform in ["perspective(100px)", "rotateX(20deg)", "rotateY(20deg)", "scaleZ(2)", "matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1)"] {
            assert!(!transform_list_has_constant_depth(transform), "{transform}");
        }
    }
}

/// Constant-depth planes can share the affine renderer. Perspective and
/// rotations out of the plane retain the existing rendering fallback.
pub(crate) fn transform_list_has_constant_depth(source: &str) -> bool {
    let mut rest = source.trim();
    if rest.is_empty() || super::syntax::keyword_eq(rest, "none") {
        return true;
    }
    while !rest.is_empty() {
        let (trivia, _) = super::syntax::trivia_prefix(rest);
        rest = &rest[trivia..];
        if rest.is_empty() { break; }
        let Some((name, _, tail)) = transform_function_prefix(rest) else { return false; };
        if !["translate", "translatex", "translatey", "translatez", "translate3d",
            "scale", "scalex", "scaley", "rotate", "rotatez", "skew", "skewx", "skewy", "matrix"]
            .iter().any(|allowed| name.eq_ignore_ascii_case(allowed)) {
            return false;
        }
        rest = tail.trim_start();
    }
    true
}

fn parse_transform_length(value: &str, percentage: bool) -> Option<CssLength> {
    let length = crate::css::value_parse::parse_length_checked(value)?;
    if matches!(
        length,
        CssLength::Auto
            | CssLength::None
            | CssLength::MinContent
            | CssLength::MaxContent
            | CssLength::FitContent
            | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
            | CssLength::Content
            | CssLength::Stretch
    ) || super::calc::parse_css_number(value).is_some_and(|number| number != 0.0)
        || (!percentage && length.has_percentage())
    {
        return None;
    }
    Some(length)
}

fn parse_transform_angle(value: &str) -> Option<f32> {
    super::calc::parse_css_angle_deg(value)
}

fn parse_transform_scale(value: &str) -> Option<f32> {
    super::calc::parse_css_number(value)
        .or_else(|| super::calc::parse_css_percentage(value).map(|number| number / 100.0))
        .filter(|n| n.is_finite())
}

/// css-transforms-2 §6.1 `translate: none | <length-percentage> [
/// <length-percentage> <length>? ]?`. A z length becomes a trailing
/// `TranslateZ` op (omitted when it is a literal zero).
pub fn parse_individual_translate(v: &str) -> Option<crate::types::CssTransform> {
    let values = individual_transform_values(v)?;
    if values.is_empty() {
        return Some(CssTransform::default());
    }
    if values.len() > 3 {
        return None;
    }
    let mut lengths = Vec::new();
    for (axis, value) in values.iter().enumerate() {
        lengths.push(parse_transform_length(value, axis != 2)?);
    }
    let mut ops = vec![TransformOp::Translate(
        lengths[0].clone(),
        lengths.get(1).cloned().unwrap_or(CssLength::Zero),
    )];
    if let Some(z) = lengths.get(2).filter(|z| match z {
        CssLength::Zero => false,
        CssLength::Px(value) => *value != 0.0,
        _ => true,
    }) {
        ops.push(TransformOp::TranslateZ(z.clone()));
    }
    Some(CssTransform { ops })
}

/// css-transforms-2 §6.2 `rotate: none | <angle> | [ x | y | z |
/// <number>{3} ] && <angle>`. A z axis (`z`, or numbers along +z) is the 2D
/// `Rotate`; any other axis keeps its components in `Rotate3d`.
pub fn parse_individual_rotate(v: &str) -> Option<crate::types::CssTransform> {
    let values = individual_transform_values(v)?;
    if values.is_empty() {
        return Some(CssTransform::default());
    }
    let (angle_index, angle) = match values.as_slice() {
        [single] => (0, parse_transform_angle(single)?),
        [first, .., last] => match parse_transform_angle(first) {
            Some(angle) => (0, angle),
            None => (values.len() - 1, parse_transform_angle(last)?),
        },
        [] => return None,
    };
    let axis_tokens: Vec<&str> = values.iter().enumerate()
        .filter(|(index, _)| *index != angle_index).map(|(_, value)| *value).collect();
    let (x, y, z) = match axis_tokens.as_slice() {
        [] => (0.0, 0.0, 1.0),
        [keyword] => {
            let keyword = super::syntax::keyword_token(keyword)?;
            if keyword.eq_ignore_ascii_case("x") { (1.0, 0.0, 0.0) }
            else if keyword.eq_ignore_ascii_case("y") { (0.0, 1.0, 0.0) }
            else if keyword.eq_ignore_ascii_case("z") { (0.0, 0.0, 1.0) }
            else { return None; }
        }
        [x, y, z] => (
            super::calc::parse_css_number(x)?,
            super::calc::parse_css_number(y)?,
            super::calc::parse_css_number(z)?,
        ),
        _ => return None,
    };
    let op = if x == 0.0 && y == 0.0 && z > 0.0 {
        TransformOp::Rotate(angle)
    } else if x == 0.0 && y == 0.0 && z < 0.0 {
        TransformOp::Rotate(-angle)
    } else {
        TransformOp::Rotate3d(x, y, z, angle)
    };
    Some(CssTransform { ops: vec![op] })
}

/// The specified-value serialization of `translate`, `rotate` and `scale`
/// (css-transforms-2 §6, WPT `*-parsing-valid.html`, Chrome 154): trailing
/// identity components drop (`100px 0px 0px` -> `100px`, `2 2 1` -> `2`),
/// scale percentages become numbers (`100%` -> `1`), and a rotation axis
/// comes first as a keyword where it lies along x, y or z (`400grad
/// -1 0 0` -> `x -400grad`, `0 0 1 30deg` -> `30deg`). `None` keeps the
/// text as written.
pub(crate) fn canonical_individual_transform(prop: &str, value: &str) -> Option<String> {
    let parts = super::syntax::split_component_values(value.trim());
    let zero_px = |token: &str| token == "0" || token.eq_ignore_ascii_case("0px");
    match prop {
        "translate" => {
            parse_individual_translate(value)?;
            let mut parts: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
            if parts.len() == 3 && super::calc::parse_css_number(&parts[2]).is_some_and(|n| n == 0.0)
                || parts.len() == 3 && zero_px(&parts[2]) { parts.pop(); }
            if parts.len() == 2 && zero_px(&parts[1]) { parts.pop(); }
            for part in &mut parts { if part == "0" { *part = "0px".into(); } }
            Some(parts.join(" "))
        }
        "scale" => {
            parse_individual_scale(value)?;
            let mut parts: Vec<String> = parts.iter().map(|part| match part.strip_suffix('%') {
                Some(number) if number.parse::<f32>().is_ok() =>
                    crate::types::animation_helpers::format_css_number(number.parse::<f32>().unwrap_or(0.0) / 100.0),
                _ => (*part).to_owned(),
            }).collect();
            if parts.len() == 3 && parts[2] == "1" { parts.pop(); }
            if parts.len() == 2 && parts[0] == parts[1] { parts.pop(); }
            Some(parts.join(" "))
        }
        "rotate" => {
            let parsed = parse_individual_rotate(value)?;
            if parsed.ops.is_empty() { return Some("none".into()); }
            let angle = parts.iter().copied().find(|part| parse_transform_angle(part).is_some())?;
            let negate = || match angle.strip_prefix('-') {
                Some(positive) => Some(positive.to_owned()),
                None if angle.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '+') =>
                    Some(format!("-{}", angle.trim_start_matches('+'))),
                None => None,
            };
            Some(match parsed.ops[0] {
                TransformOp::Rotate(_) => {
                    let negative_z = parts.len() == 4 && parts.iter().filter(|part| **part != angle)
                        .filter_map(|part| super::calc::parse_css_number(part)).last().is_some_and(|z| z < 0.0);
                    if negative_z { negate()? } else { angle.to_owned() }
                }
                TransformOp::Rotate3d(x, y, z, _) => {
                    let along_x = y == 0.0 && z == 0.0 && x != 0.0;
                    if along_x || (x == 0.0 && z == 0.0 && y != 0.0) {
                        let keyword = if along_x { "x" } else { "y" };
                        let positive = if keyword == "x" { x > 0.0 } else { y > 0.0 };
                        format!("{keyword} {}", if positive { angle.to_owned() } else { negate()? })
                    } else {
                        let axis: Vec<&str> = parts.iter().copied().filter(|part| *part != angle).collect();
                        format!("{} {angle}", axis.join(" "))
                    }
                }
                _ => return None,
            })
        }
        _ => None,
    }
}

/// css-transforms-2 §6.2 serialization of an out-of-plane `rotate`: an axis
/// along x or y serializes as its keyword (a negative one negates the angle,
/// `-1 0 0 45deg` is `x -45deg`); any other axis keeps its three numbers.
/// `angle` is the serialized angle; it gains or loses a leading `-`.
pub(crate) fn serialize_rotate_axis(x: f32, y: f32, z: f32, angle: &str) -> String {
    let negated = || match angle.strip_prefix('-') {
        Some(positive) => positive.to_owned(),
        None => format!("-{angle}"),
    };
    let number = |value: f32| crate::types::animation_helpers::format_css_number(value);
    match (x, y, z) {
        (x, y, z) if y == 0.0 && z == 0.0 && x != 0.0 =>
            if x > 0.0 { format!("x {angle}") } else { format!("x {}", negated()) },
        (x, y, z) if x == 0.0 && z == 0.0 && y != 0.0 =>
            if y > 0.0 { format!("y {angle}") } else { format!("y {}", negated()) },
        _ => format!("{} {} {} {angle}", number(x), number(y), number(z)),
    }
}

/// css-transforms-2 §6.3 `scale: none | [ <number> | <percentage> ]{1,3}`.
/// A z factor other than 1 becomes a trailing `scale3d(1, 1, z)` matrix.
pub fn parse_individual_scale(v: &str) -> Option<crate::types::CssTransform> {
    let values = individual_transform_values(v)?;
    if values.is_empty() {
        return Some(CssTransform::default());
    }
    if values.len() > 3 {
        return None;
    }
    let scales: Option<Vec<_>> = values
        .iter()
        .map(|value| parse_transform_scale(value))
        .collect();
    let scales = scales?;
    let mut ops = vec![TransformOp::Scale(
        scales[0],
        scales.get(1).copied().unwrap_or(scales[0]),
    )];
    if let Some(&z) = scales.get(2).filter(|&&z| z != 1.0) {
        ops.push(TransformOp::Matrix3d(Box::new(crate::types::scale3d_matrix(1.0, 1.0, z))));
    }
    Some(CssTransform { ops })
}

fn individual_transform_values(v: &str) -> Option<Vec<&str>> {
    let value = v.trim();
    if super::syntax::keyword_token(value).is_some_and(|keyword| keyword.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }
    if value.is_empty() {
        return None;
    }
    Some(super::syntax::split_component_values(value))
}

/// Parse a CSS `transform-origin` into a pair of lengths from the reference
/// box's top-left corner — css-transforms-1 §transform-origin.
///
/// ⛔ NOT a 0..1 fraction. A percentage IS a fraction of the box, but a
/// `<length>` is a fixed offset: this returned the raw number for `px`, which
/// the matrix builder then multiplied by the box size, so `transform-origin:
/// 10px 10px` on a 200px box put the origin 2000px outside it — a `rotate()`
/// flung the element off-screen. Keeping the `CssLength` makes both kinds
/// resolve correctly against the same containing size (the box's own).
pub fn parse_transform_origin(v: &str) -> (CssLength, CssLength) {
    parse_transform_origin_checked(v)
        .map(|origin| (origin.x, origin.y))
        .unwrap_or((CssLength::Percent(50.0), CssLength::Percent(50.0)))
}

pub(crate) fn parse_transform_origin_checked(v: &str) -> Option<crate::types::TransformOrigin> {
    let parts = super::syntax::split_component_values(v);
    let mut depth = CssLength::Zero;
    let xy = match parts.as_slice() {
        [_, _] | [_] => parts.as_slice(),
        [_, _, z] => {
            depth = if super::calc::is_math_function(z) {
                super::calc::parse_math_length_without_percentage(z)?
            } else {
                let length = super::value_parse::parse_box_length(
                    z, super::value_parse::BoxLengthGrammar::Offset,
                )?;
                if length.has_percentage() || matches!(length, CssLength::Auto) {
                    return None;
                }
                length
            };
            &parts[..2]
        }
        _ => return None,
    };
    let (x, y) = super::property_defs::parse_position_pair_tokens(xy)?;
    Some(crate::types::TransformOrigin { x, y, z: depth })
}

fn split_transform_args(src: &str) -> Vec<&str> {
    super::value_parse::split_top_level_commas(src)
        .into_iter()
        .map(str::trim)
        .collect()
}

#[cfg(test)]
mod transform_numeric_grammar_tests {
    use super::*;
    use crate::css::properties::PropertyId;

    #[test]
    fn transform_numeric_grammar_rejects_malformed_scale_tokens_atomically() {
        for value in ["1.", "+1.", "-1.", "10.%", ".5.%", "1.e2", "1.e2%",
            "1e", "1e+", "1e-", "10 %", "10/**/%", r"10\%", r"10\25",
            "NaN", "inf", "Infinity", "1e999", "1e999%", "1px", "calc(10.%)",
            "calc(1.)", "min(1., 2)", "calc(1px)"] {
            assert!(parse_transform_scale(value).is_none(), "{value}");
            for individual in [value.to_owned(), format!("2 {value}"), format!("2 3 {value}")] {
                assert!(parse_individual_scale(&individual).is_none(), "scale: {individual}");
            }
            for function in [format!("scale({value})"), format!("scale(2, {value})"),
                format!("scaleX({value})"), format!("scaleY({value})"),
                format!("scaleZ({value})"), format!("scale3d(2, 3, {value})")] {
                let list = format!("translateX(7px) {function} rotate(90deg)");
                assert!(parse_css_transform_checked(&list).is_none(), "{list}");
            }
        }
    }

    #[test]
    fn transform_numeric_grammar_preserves_scale_math_scientific_and_escapes() {
        for (value, expected) in [("1e2%", 1.0), ("-5E1%", -0.5), ("+2.5e-1", 0.25),
            ("-.5", -0.5), ("150%", 1.5), ("calc(1 + 2)", 3.0),
            ("calc(25% * 2)", 0.5), ("min(50%, 75%)", 0.5),
            ("clamp(.25, .5, 1)", 0.5), (r"\63 alc(50% * 2)", 1.0)] {
            assert_eq!(parse_transform_scale(value), Some(expected), "{value}");
            assert_eq!(parse_individual_scale(value).unwrap().ops,
                vec![TransformOp::Scale(expected, expected)], "{value}");
            assert_eq!(parse_css_transform_checked(&format!(r"sc\61 le({value})")).unwrap().ops,
                vec![TransformOp::Scale(expected, expected)], "{value}");
            assert_eq!(parse_css_transform_checked(&format!("scale3d({value}, 2, 1)")).unwrap().ops,
                vec![TransformOp::Scale(expected, 2.0)], "{value}");
        }
        assert_eq!(parse_css_transform_checked("scale(calc(1 /*)*/ + 1))").unwrap().ops,
            vec![TransformOp::Scale(2.0, 2.0)]);
        let transform = parse_css_transform_checked(r"/*lead*/sc\61 le(50%)/**/rotate(9e1d\65 g)/*tail*/").unwrap();
        assert_eq!(transform.ops, vec![TransformOp::Scale(0.5, 0.5), TransformOp::Rotate(90.0)]);
        assert!(transform_list_has_constant_depth(r"sc\61 le(50%)/**/rotate(90deg)"));
        assert!(parse_css_transform_checked(r"n\6f ne").unwrap().ops.is_empty());
    }

    #[test]
    fn transform_numeric_grammar_angles_and_function_boundaries_use_css_tokens() {
        for value in ["0.", "+0.", "-0.", "0.e0", "1.deg", "1.e2deg", "10.%"] {
            for function in ["rotate", "rotateX", "rotateY", "skew", "skewX", "skewY"] {
                let source = format!("{function}({value})");
                assert!(parse_css_transform_checked(&source).is_none(), "{source}");
            }
            assert!(parse_individual_rotate(value).is_none(), "rotate: {value}");
        }
        for value in ["0", "-0", "+0e2"] {
            assert_eq!(parse_css_transform_checked(&format!("rotate({value})")).unwrap().ops,
                vec![TransformOp::Rotate(0.0)]);
            assert!(parse_individual_rotate(value).is_none(), "individual rotate requires an angle");
        }
        assert_eq!(parse_individual_rotate(r"9e1d\65 g").unwrap().ops, vec![TransformOp::Rotate(90.0)]);
        for value in ["/**/", "scale (1)", "scale/**/(1)", "sc/**/ale(1)",
            "scale(1)junk", "scale(1))", "scale(1]", "scale(1,)" ] {
            assert!(parse_css_transform_checked(value).is_none(), "{value}");
        }
    }

    #[test]
    fn transform_numeric_grammar_invalid_overrides_preserve_style_and_supports() {
        for compiled in [false, true] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, "transform", "translateX(7px) scale(2)");
            crate::css::apply_property(&mut style, "scale", "2 3");
            crate::css::apply_property(&mut style, "rotate", "90deg");
            let before = style.clone();
            for (property, id, invalid) in [
                ("transform", PropertyId::Transform, "translateX(9px) scale(10.%)"),
                ("transform", PropertyId::Transform, "scale(2) rotate(0.)"),
                ("scale", PropertyId::Scale, "4 10.%"),
                ("scale", PropertyId::Scale, "4 5 1."),
                ("rotate", PropertyId::Rotate, "1.deg"),
            ] {
                if compiled {
                    let value = crate::css::rule::pre_parse_value(id, invalid);
                    crate::css::apply::apply_css_value(&mut style, id, &value);
                } else {
                    crate::css::apply_property(&mut style, property, invalid);
                }
                assert_eq!(style.effects.css_transform, before.effects.css_transform, "{invalid}, compiled={compiled}");
                assert_eq!(style.effects.transform, before.effects.transform, "{invalid}, compiled={compiled}");
                assert_eq!(style.effects.css_scale, before.effects.css_scale, "{invalid}, compiled={compiled}");
                assert_eq!(style.effects.css_rotate, before.effects.css_rotate, "{invalid}, compiled={compiled}");
                assert!(!crate::css::supports_condition_matches(&format!("({property}: {invalid})")));
            }
        }
        for condition in ["(scale: 1e2% -50%)", r"(scale: \63 alc(50% * 2))",
            r"(transform: sc\61 le(1e2%))", r"(rotate: 9e1d\65 g)"] {
            assert!(crate::css::supports_condition_matches(condition), "{condition}");
        }
    }
}
