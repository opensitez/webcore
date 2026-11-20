//! Syntax shared by shape feature queries, cascade validation, and float layout.

use super::{property_defs, value_parse};
use crate::types::CssLength;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShapeBox {
    Margin,
    Border,
    HalfBorder,
    Padding,
    Content,
}

pub(crate) fn split_shape_at(inner: &str) -> (Option<&str>, Option<&str>) {
    let trimmed = inner.trim();
    let lower = trimmed.to_ascii_lowercase();
    let split = if lower.starts_with("at ") {
        Some((0, 3))
    } else {
        lower.find(" at ").map(|index| (index, index + 4))
    };
    if let Some((before_end, after_start)) = split {
        let before = trimmed[..before_end].trim();
        let after = trimmed[after_start..].trim();
        (
            if before.is_empty() {
                None
            } else {
                Some(before)
            },
            Some(after),
        )
    } else {
        (
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            },
            None,
        )
    }
}

pub(crate) fn shape_box_kind(value: &str) -> Option<ShapeBox> {
    Some(match value.to_ascii_lowercase().as_str() {
        "margin-box" => ShapeBox::Margin,
        "border-box" => ShapeBox::Border,
        "half-border-box" => ShapeBox::HalfBorder,
        "padding-box" => ShapeBox::Padding,
        "content-box" => ShapeBox::Content,
        _ => return None,
    })
}

fn shape_box(value: &str) -> bool {
    shape_box_kind(value).is_some()
}

fn shape_length(value: &str, negative: bool) -> bool {
    let value = value.trim();
    if value.parse::<f32>().is_ok_and(|number| number != 0.0)
        || (!negative && value.starts_with('-'))
    {
        return false;
    }
    value_parse::parse_length_checked(value).is_some_and(|length| {
        !length.is_auto()
            && !matches!(
                length,
                CssLength::None | CssLength::Stretch | CssLength::Content
            )
    })
}

pub(crate) fn valid_shape_margin(value: &str) -> bool {
    shape_length(value, false)
}

/// css-shapes-1 §3.1: `rect(<top> <right> <bottom> <left> [round …])` and
/// `xywh(<x> <y> <width> <height> [round …])` are the same rectangles as
/// `inset()`s against the reference box; `auto` rect edges are the box's.
pub(crate) fn rect_shape_as_inset(value: &str) -> Option<String> {
    let (name, inner) = value.trim().split_once('(')?;
    let inner = inner.strip_suffix(')')?;
    let tokens = value_parse::split_css_values(inner);
    let round = tokens.iter().position(|token| token.eq_ignore_ascii_case("round")).unwrap_or(tokens.len());
    let edges = &tokens[..round];
    if edges.len() != 4 { return None; }
    // A bare `0` is a <number> inside calc(), so it is written as `0px`.
    let zero = |edge: &str| if edge.trim() == "0" { "0px".to_string() } else { edge.trim().to_string() };
    let rest = |edge: &str| format!("calc(100% - ({edge}))");
    let insets = match name.trim().to_ascii_lowercase().as_str() {
        "rect" => {
            let auto = |edge: &String| edge.eq_ignore_ascii_case("auto");
            if edges.iter().any(|edge| !auto(edge) && !shape_length(edge, true)) { return None; }
            let near = |edge: &String| if auto(edge) { "0".to_string() } else { edge.clone() };
            let far = |edge: &String| if auto(edge) { "0".to_string() } else { rest(&zero(edge)) };
            [near(&edges[0]), far(&edges[1]), far(&edges[2]), near(&edges[3])]
        }
        "xywh" => {
            if !edges.iter().all(|edge| shape_length(edge, true))
                || edges[2..].iter().any(|size| size.trim_start().starts_with('-')) { return None; }
            [edges[1].clone(), rest(&format!("{} + {}", zero(&edges[0]), zero(&edges[2]))),
                rest(&format!("{} + {}", zero(&edges[1]), zero(&edges[3]))), edges[0].clone()]
        }
        _ => return None,
    };
    let radius = if round < tokens.len() { format!(" {}", tokens[round..].join(" ")) } else { String::new() };
    Some(format!("inset({}{radius})", insets.join(" ")))
}

/// css-shapes-2 `shape([<fill-rule>,]? from <position>, <command>#)` as SVG
/// path data in px, with `len(token, vertical)` resolving each
/// length-percentage against the reference box's width or height. Covered:
/// `move`/`line`/`hline`/`vline`/`curve`/`smooth`/`arc` (`to` and `by`) and
/// `close`; `to` positions take the one-, two- or four-value `<position>`.
pub(crate) fn shape_function_path_data(inner: &str, len: &dyn Fn(&str, bool) -> Option<f32>) -> Option<String> {
    let mut parts = value_parse::split_top_level_commas(inner).into_iter().map(|part| part.trim().to_string());
    let mut first = parts.next()?;
    if matches!(first.to_ascii_lowercase().as_str(), "nonzero" | "evenodd") { first = parts.next()?; }
    let keyword = |token: &str, vertical: bool| -> Option<f32> {
        let percent = match token.to_ascii_lowercase().as_str() {
            "left" if !vertical => 0.0, "top" if vertical => 0.0, "center" => 50.0,
            "right" if !vertical => 100.0, "bottom" if vertical => 100.0, _ => return len(token, vertical),
        };
        len(&format!("{percent}%"), vertical)
    };
    let is = |token: &str, names: &[&str]| names.iter().any(|name| token.eq_ignore_ascii_case(name));
    // css-values-4 `<position>`: one, two or four components (the
    // three-value form belongs to `background-position` only).
    let point = |tokens: &[String], absolute: bool| -> Option<(f32, f32)> {
        if !absolute {
            let [x, y] = tokens else { return None };
            return Some((len(x, false)?, len(y, true)?));
        }
        match tokens {
            [only] if is(only, &["top", "bottom"]) => Some((keyword("center", false)?, keyword(only, true)?)),
            [only] => Some((keyword(only, false)?, keyword("center", true)?)),
            [x, y] => {
                // A keyword pair may name the vertical edge first (`top left`).
                let vertical_first = is(x, &["top", "bottom"]) || is(y, &["left", "right"]);
                let (x, y) = if vertical_first { (y, x) } else { (x, y) };
                Some((keyword(x, false)?, keyword(y, true)?))
            }
            // `right 10px bottom 20%`: each edge keyword takes an offset.
            [a, a_offset, b, b_offset] => {
                let edges = ["left", "right", "top", "bottom"];
                if !is(a, &edges) || !is(b, &edges) || is(a_offset, &edges) || is(b_offset, &edges) { return None }
                let ((h, h_offset), (v, v_offset)) = match (is(a, &["left", "right"]), is(b, &["top", "bottom"])) {
                    (true, true) => ((a, a_offset), (b, b_offset)),
                    (false, false) if is(a, &["top", "bottom"]) && is(b, &["left", "right"]) => ((b, b_offset), (a, a_offset)),
                    _ => return None,
                };
                let from = |edge: &str, offset: &str, vertical: bool| -> Option<f32> {
                    let offset = len(offset, vertical)?;
                    Some(if is(edge, &["right", "bottom"]) { len("100%", vertical)? - offset } else { offset })
                };
                Some((from(h, h_offset, false)?, from(v, v_offset, true)?))
            }
            _ => None,
        }
    };
    let from = value_parse::split_css_values(&first);
    if !from.first()?.eq_ignore_ascii_case("from") { return None; }
    let (x, y) = point(&from[1..], true)?;
    // Every command is emitted in absolute coordinates, so relative
    // control points can be anchored on the segment's start, end or the
    // reference box origin.
    let mut data = format!("M{x} {y}");
    let (mut current, mut subpath) = ((x, y), (x, y));
    let mut commands = 0;
    for part in parts {
        let tokens = value_parse::split_css_values(&part);
        let name = tokens.first()?.to_ascii_lowercase();
        if name == "close" && tokens.len() == 1 {
            data.push_str(" Z");
            current = subpath;
            commands += 1;
            continue;
        }
        let mode = tokens.get(1)?.to_ascii_lowercase();
        let absolute = match mode.as_str() { "to" => true, "by" => false, _ => return None };
        let rest = &tokens[2..];
        let target = |tokens: &[String]| -> Option<(f32, f32)> {
            let (x, y) = point(tokens, absolute)?;
            Some(if absolute { (x, y) } else { (current.0 + x, current.1 + y) })
        };
        match name.as_str() {
            "move" | "line" => {
                let end = target(rest)?;
                data.push_str(&format!(" {}{} {}", if name == "move" { 'M' } else { 'L' }, end.0, end.1));
                if name == "move" { subpath = end; }
                current = end;
            }
            "hline" | "vline" => {
                let [value] = rest else { return None };
                let vertical = name == "vline";
                let value = if absolute { keyword(value, vertical)? } else { len(value, vertical)? };
                if vertical {
                    current.1 = if absolute { value } else { current.1 + value };
                    data.push_str(&format!(" V{}", current.1));
                } else {
                    current.0 = if absolute { value } else { current.0 + value };
                    data.push_str(&format!(" H{}", current.0));
                }
            }
            "curve" | "smooth" => {
                let with = rest.iter().position(|token| token.eq_ignore_ascii_case("with"));
                let end = target(&rest[..with.unwrap_or(rest.len())])?;
                // css-shapes-2 `<control-point>`: a `<position>` (absolute
                // commands only) or `<length-percentage>{2}` with an optional
                // `from start | end | origin` anchor (`start` by default for
                // `by`, `origin` for `to`).
                let control = |tokens: &[String]| -> Option<(f32, f32)> {
                    let anchor_at = tokens.iter().position(|token| token.eq_ignore_ascii_case("from"));
                    let anchor = match anchor_at {
                        Some(at) => {
                            let [anchor] = &tokens[at + 1..] else { return None };
                            match anchor.to_ascii_lowercase().as_str() {
                                "start" => current, "end" => end, "origin" => (0.0, 0.0), _ => return None,
                            }
                        }
                        None if absolute => return point(tokens, true),
                        None => current,
                    };
                    let [dx, dy] = &tokens[..anchor_at.unwrap_or(tokens.len())] else { return None };
                    Some((anchor.0 + len(dx, false)?, anchor.1 + len(dy, true)?))
                };
                let controls: Vec<(f32, f32)> = match with {
                    Some(at) => rest[at + 1..].split(|token| token == "/").map(control)
                        .collect::<Option<_>>()?,
                    None => Vec::new(),
                };
                match (name.as_str(), controls.as_slice()) {
                    ("curve", [c]) => data.push_str(&format!(" Q{} {} {} {}", c.0, c.1, end.0, end.1)),
                    ("curve", [a, b]) => data.push_str(&format!(" C{} {} {} {} {} {}", a.0, a.1, b.0, b.1, end.0, end.1)),
                    ("smooth", []) => data.push_str(&format!(" T{} {}", end.0, end.1)),
                    ("smooth", [c]) => data.push_str(&format!(" S{} {} {} {}", c.0, c.1, end.0, end.1)),
                    _ => return None,
                }
                current = end;
            }
            "arc" => {
                let of = rest.iter().position(|token| token.eq_ignore_ascii_case("of"))?;
                let end = target(&rest[..of])?;
                let mut radii = Vec::new();
                let (mut sweep, mut large, mut rotate) = (0, 0, 0.0f32);
                // css-shapes-2 `<arc-command>`: `<arc-sweep>`, `<arc-size>` and
                // `rotate` each appear at most once (`small large`, `cw ccw`
                // are invalid; WPT `shape-outside-shape-invalid`).
                let (mut seen_sweep, mut seen_size, mut seen_rotate) = (false, false, false);
                let once = |seen: &mut bool| if std::mem::replace(seen, true) { None } else { Some(()) };
                let mut index = of + 1;
                while let Some(token) = rest.get(index) {
                    match token.to_ascii_lowercase().as_str() {
                        "cw" => { once(&mut seen_sweep)?; sweep = 1 }
                        "ccw" => { once(&mut seen_sweep)?; sweep = 0 }
                        "large" => { once(&mut seen_size)?; large = 1 }
                        "small" => { once(&mut seen_size)?; large = 0 }
                        "rotate" => {
                            once(&mut seen_rotate)?;
                            index += 1;
                            rotate = rest.get(index)?.strip_suffix("deg")?.parse().ok()?;
                        }
                        _ if radii.len() < 2 => radii.push(len(token, radii.len() == 1)?),
                        _ => return None,
                    }
                    index += 1;
                }
                let (rx, ry) = match radii.as_slice() { [r] => (*r, *r), [rx, ry] => (*rx, *ry), _ => return None };
                data.push_str(&format!(" A{rx} {ry} {rotate} {large} {sweep} {} {}", end.0, end.1));
                current = end;
            }
            _ => return None,
        }
        commands += 1;
    }
    (commands > 0).then_some(data)
}

/// css-values-4 `<position>`: one value, two values (`<x> <y>`, or two
/// keywords in either order), or four (`[left | right] <length-percentage>`
/// and `[top | bottom] <length-percentage>` in either order). The legacy
/// three-value `<bg-position>` form is not a `<position>` (WPT css-shapes
/// `shape-outside-invalid-position`: `circle(at center left 1px)`).
pub(crate) fn valid_position(value: &str) -> bool {
    let tokens = value_parse::split_css_values(value);
    let lower: Vec<String> = tokens.iter().map(|token| token.trim().to_ascii_lowercase()).collect();
    let is = |token: &str, set: &[&str]| set.contains(&token);
    let lp = |token: &str| !token.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && shape_length(token, true) || token.starts_with("calc(") || token.starts_with("min(")
        || token.starts_with("max(") || token.starts_with("clamp(");
    const X: &[&str] = &["left", "center", "right"];
    const Y: &[&str] = &["top", "center", "bottom"];
    match lower.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [a] => is(a, X) || is(a, Y) || lp(a),
        [a, b] => ((is(a, X) || lp(a)) && (is(b, Y) || lp(b)))
            || (is(a, Y) && is(b, X)),
        [a, b, c, d] => (is(a, &["left", "right"]) && lp(b) && is(c, &["top", "bottom"]) && lp(d))
            || (is(a, &["top", "bottom"]) && lp(b) && is(c, &["left", "right"]) && lp(d)),
        _ => false,
    }
}

pub(crate) fn valid_basic_shape(value: &str) -> bool {
    if value.trim().get(..6).is_some_and(|name| name.eq_ignore_ascii_case("shape(")) {
        let Some(inner) = value.trim().get(6..).and_then(|rest| rest.strip_suffix(')')) else { return false };
        return shape_function_path_data(inner, &|token, _| shape_length(token, true).then_some(0.0))
            .is_some_and(|data| crate::svg::path::parse_path_data(&data).is_some());
    }
    if let Some(inset) = rect_shape_as_inset(value) {
        return valid_basic_shape(&inset);
    }
    if value.trim().get(..5).is_some_and(|name| name.eq_ignore_ascii_case("path(")) {
        return property_defs::parse_css_clip_path_data(value.trim()).is_some();
    }
    let Some((name, inner)) = value.trim().split_once('(') else {
        return false;
    };
    let Some(inner) = inner.strip_suffix(')') else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "circle" | "ellipse" => {
            let (radii, position) = split_shape_at(inner);
            if position.is_some_and(|position| {
                !valid_position(position) || property_defs::parse_background_position_pair(position).is_none()
            }) {
                return false;
            }
            let radii = value_parse::split_css_values(radii.unwrap_or(""));
            let keyword = |value: &str| {
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "closest-side" | "farthest-side" | "closest-corner" | "farthest-corner"
                )
            };
            if name.eq_ignore_ascii_case("circle") {
                radii.len() <= 1
                    && radii
                        .first()
                        .is_none_or(|radius| keyword(radius) || shape_length(radius, false))
            } else {
                match radii.as_slice() {
                    // css-shapes-1: an ellipse takes no radius or two, each a
                    // length-percentage or a `<radial-extent>` (corner
                    // keywords included, csswg#14010; WPT `ellipse-function-valid`).
                    // One radius is invalid (WPT `clip-path-invalid`; Chrome
                    // 155 rejects `ellipse(closest-side)`).
                    [] => true,
                    [horizontal, vertical] => [horizontal, vertical]
                        .into_iter()
                        .all(|radius| keyword(radius) || shape_length(radius, false)),
                    _ => false,
                }
            }
        }
        "inset" => {
            let tokens = value_parse::split_css_values(inner);
            let round = tokens
                .iter()
                .position(|token| token.eq_ignore_ascii_case("round"))
                .unwrap_or(tokens.len());
            (1..=4).contains(&round)
                && tokens[..round]
                    .iter()
                    .all(|token| shape_length(token, true))
                && (round == tokens.len()
                    || (round + 1 < tokens.len()
                        && super::supports::declaration_value(
                            super::properties::PropertyId::BorderRadius,
                            &tokens[round + 1..].join(" "),
                        )))
        }
        "polygon" => {
            let parts = value_parse::split_top_level_commas(inner);
            let first_is_rule = parts
                .first()
                .is_some_and(|part| matches!(part.trim(), "evenodd" | "nonzero"));
            let coordinates = &parts[usize::from(first_is_rule)..];
            !coordinates.is_empty()
                && coordinates.iter().all(|part| {
                    let tokens = value_parse::split_css_values(part);
                    tokens.len() == 2 && tokens.iter().all(|token| shape_length(token, true))
                })
        }
        _ => false,
    }
}

pub(crate) fn valid_shape_outside_non_image(value: &str) -> bool {
    if value.trim().eq_ignore_ascii_case("none") {
        return true;
    }
    let tokens = value_parse::split_css_values(value);
    match tokens.as_slice() {
        [one] => shape_box(one) || valid_basic_shape(one),
        [first, second] => {
            (shape_box(first) && valid_basic_shape(second))
                || (valid_basic_shape(first) && shape_box(second))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `to` points take every `<position>` form: one value (the other axis
    /// centred), two values in either keyword order, and four values with
    /// edge offsets; three values are a `background-position`-only form.
    #[test]
    fn shape_positions_take_one_two_and_four_components() {
        // A 200×100 reference box.
        let len = |token: &str, vertical: bool| -> Option<f32> {
            let full = if vertical { 100.0 } else { 200.0 };
            if let Some(percent) = token.strip_suffix('%') { return Some(percent.parse::<f32>().ok()? * full / 100.0) }
            token.strip_suffix("px")?.parse().ok()
        };
        let data = |inner: &str| shape_function_path_data(inner, &len);
        assert_eq!(data("from top, line to right").as_deref(), Some("M100 0 L200 50"));
        assert_eq!(data("from 10px, line to bottom left").as_deref(), Some("M10 50 L0 100"));
        assert_eq!(data("from right 10px bottom 20%, line to top 5px left 30px").as_deref(),
            Some("M190 80 L30 5"));
        assert_eq!(data("from left 10px top, line to 0px 0px"), None, "three values");
        assert_eq!(data("from left 10px right 5px, line to 0px 0px"), None, "two horizontal edges");
        assert_eq!(data("from 0px 0px, line by left 0px top 0px"), None, "`by` takes a coordinate pair");
        assert!(valid_basic_shape("shape(from right 10px bottom 20%, line to center, close)"));
    }

    /// css-shapes-2 `<relative-control-point>`: a control point may be
    /// anchored `from start`, `end` or `origin`; path data is emitted in
    /// absolute coordinates so each anchor resolves, and `close` returns the
    /// current point to the subpath start for the next `by` command.
    #[test]
    fn shape_control_points_resolve_their_anchor_in_absolute_coordinates() {
        let len = |token: &str, vertical: bool| -> Option<f32> {
            let full = if vertical { 100.0 } else { 200.0 };
            if let Some(percent) = token.strip_suffix('%') { return Some(percent.parse::<f32>().ok()? * full / 100.0) }
            if token == "0" { return Some(0.0) }
            token.strip_suffix("px")?.parse().ok()
        };
        let data = |inner: &str| shape_function_path_data(inner, &len);
        assert_eq!(data("from 0px 0px, curve by 200px 0 with 50% -50% from start / -50% -50% from end").as_deref(),
            Some("M0 0 C100 -50 100 -50 200 0"));
        assert_eq!(data("from 0px 50px, curve to 200px 50px with 10px 0px from origin").as_deref(),
            Some("M0 50 Q10 0 200 50"));
        assert_eq!(data("from 10px 10px, line by 5px 5px, hline by 10px, close, line by 1px 1px").as_deref(),
            Some("M10 10 L15 15 H25 Z L11 11"));
    }
}
