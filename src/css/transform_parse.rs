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
                scale(2)?;
                ops.push(TransformOp::Scale(scale(0)?, scale(1)?));
            }
            "scalez" => {
                scale(0)?;
            }
            "rotate" | "rotatez" => ops.push(TransformOp::Rotate(ang(0)?)),
            "rotatex" | "rotatey" => {
                ang(0)?;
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
                for i in 0..16 {
                    number(i)?;
                }
                ops.push(TransformOp::Matrix(
                    number(0)?,
                    number(1)?,
                    number(4)?,
                    number(5)?,
                    number(12)?,
                    number(13)?,
                ));
            }
            "perspective" => {
                len(0, false)?;
            }
            _ => return None,
        }
    }
    // Valid depth-only functions can intentionally produce no affine ops.
    Some(CssTransform { ops })
}

fn transform_function_prefix(source: &str) -> Option<(std::borrow::Cow<'_, str>, &str, &str)> {
    let (trivia, _) = super::syntax::trivia_prefix(source);
    let source = &source[trivia..];
    let (name, body_start, function) = super::syntax::name_token(source)?;
    if !function { return None; }
    let (body, end) = super::syntax::function_body(source, body_start)?;
    Some((name, body, &source[end..]))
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
            | CssLength::FitContentArg(_)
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
    Some(CssTransform {
        ops: vec![TransformOp::Translate(
            lengths[0].clone(),
            lengths.get(1).cloned().unwrap_or(CssLength::Zero),
        )],
    })
}

pub fn parse_individual_rotate(v: &str) -> Option<crate::types::CssTransform> {
    let values = individual_transform_values(v)?;
    if values.is_empty() {
        return Some(CssTransform::default());
    }
    if values.len() != 1 {
        return None;
    }
    let value = values[0];
    let angle = parse_transform_angle(value)?;
    Some(CssTransform {
        ops: vec![TransformOp::Rotate(angle)],
    })
}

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
    Some(CssTransform {
        ops: vec![TransformOp::Scale(
            scales[0],
            scales.get(1).copied().unwrap_or(scales[0]),
        )],
    })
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
                assert_eq!(style.css_transform, before.css_transform, "{invalid}, compiled={compiled}");
                assert_eq!(style.transform, before.transform, "{invalid}, compiled={compiled}");
                assert_eq!(style.css_scale, before.css_scale, "{invalid}, compiled={compiled}");
                assert_eq!(style.css_rotate, before.css_rotate, "{invalid}, compiled={compiled}");
                assert!(!crate::css::supports_condition_matches(&format!("({property}: {invalid})")));
            }
        }
        for condition in ["(scale: 1e2% -50%)", r"(scale: \63 alc(50% * 2))",
            r"(transform: sc\61 le(1e2%))", r"(rotate: 9e1d\65 g)"] {
            assert!(crate::css::supports_condition_matches(condition), "{condition}");
        }
    }
}
