//! css-masking-1 §5.1 `clip-path` computed values and css-shapes-1
//! §basic-shape-interpolation.
//!
//! The cascade keeps the authored declaration in `ClipPath::source`; the
//! paint geometry (`ClipPath`, the rare rounded-inset radii and the parsed
//! `path()` object) cannot round-trip an omitted `at`, an authored geometry
//! box keyword or `path()` command letters. Both readers serialize Chrome
//! 154's canonical computed form (`$S/paint4/cp.html`):
//!
//! * shape first, then the box; `border-box` is omitted after a shape;
//! * `closest-side` radii and an omitted position are omitted; a position
//!   becomes two length-percentages (`left top` → `0% 0%`, `0 0` → `0px 0px`,
//!   `right 10px` → `calc(100% - 10px)`);
//! * `inset()`, `rect()` and `xywh()` serialize as the shortest `inset()`,
//!   with border-radius style `round` radii omitted when all zero;
//! * `path()` commands become absolute but keep their letters (H/V/A …),
//!   numbers space separated; `nonzero` is omitted.
//!
//! Interpolation (css-shapes-1 §4.1): same shape, same box; circle/ellipse
//! radii only when both are lengths; a missing position is `50% 50%` when
//! the other side has one; `inset` round radii default to zero; polygons and
//! paths need the same fill rule and vertex count/command sequence. Anything
//! else is discrete, which the caller handles.

use crate::types::{ClipPathKind, ComputedStyle, CssLength, ShapeRadius};

#[derive(Clone, Copy)]
pub(crate) struct Lengths {
    pub font_px: f32,
    pub root_font_px: f32,
    /// `None` keeps viewport units symbolic (no viewport is known).
    pub viewport: Option<(f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Geometry {
    Inset { insets: [CssLength; 4], radii: [[CssLength; 4]; 2] },
    Circle { r: ShapeRadius, at: Option<(CssLength, CssLength)> },
    Ellipse { rx: ShapeRadius, ry: ShapeRadius, at: Option<(CssLength, CssLength)> },
    Polygon { even_odd: bool, round: Option<CssLength>, points: Vec<(CssLength, CssLength)> },
    Path { even_odd: bool, segments: Vec<(char, Vec<f32>)> },
    /// css-shapes-2 `shape()`: the computed command list as component tokens.
    Shape { parts: Vec<Vec<String>> },
}

#[derive(Clone, Debug, PartialEq)]
struct Value {
    geometry: Option<Geometry>,
    /// The authored geometry-box keyword, lowercased.
    reference_box: Option<String>,
}

const BOXES: &[&str] = &[
    "margin-box", "border-box", "padding-box", "content-box", "fill-box", "stroke-box", "view-box",
];

fn function<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let head = value.get(..name.len() + 1)?;
    (head[..name.len()].eq_ignore_ascii_case(name) && head.ends_with('(') && value.ends_with(')'))
        .then(|| value[name.len() + 1..value.len() - 1].trim())
}

fn tokens(value: &str) -> Vec<&str> { crate::css::property_defs::split_top_level_whitespace(value) }

fn commas(value: &str) -> Vec<&str> { crate::css::value_parse::split_top_level_commas(value) }

fn compute(length: &CssLength, ctx: Lengths) -> CssLength {
    let mut length = length.clone();
    if ctx.viewport.is_none() && crate::css::calc::length_needs_viewport_context(&length) {
        return length;
    }
    let (vw, vh) = ctx.viewport.unwrap_or((0.0, 0.0));
    crate::css::compute_length_percentage(&mut length, &|value| {
        value.resolve_vp(ctx.font_px, 0.0, ctx.root_font_px, vw, vh)
    });
    length
}

/// `(percent, px)` when the computed length is `p% + x px`.
fn linear(length: &CssLength, ctx: Lengths) -> Option<(f32, f32)> {
    match length {
        CssLength::Px(v) => return Some((0.0, *v)),
        CssLength::Zero => return Some((0.0, 0.0)),
        CssLength::Percent(p) => return Some((*p, 0.0)),
        _ => {}
    }
    if crate::css::length_needs_container_context(length)
        || ctx.viewport.is_none() && crate::css::calc::length_needs_viewport_context(length)
        || length.is_auto()
    {
        return None;
    }
    let (vw, vh) = ctx.viewport.unwrap_or((0.0, 0.0));
    let at = |basis: f32| length.resolve_vp(ctx.font_px, basis, ctx.root_font_px, vw, vh);
    let (px, hundred, thousand) = (at(0.0), at(100.0), at(1000.0));
    let pct = hundred - px;
    let linear = (thousand - (px + 10.0 * pct)).abs() <= 1e-3 * (1.0 + thousand.abs());
    (linear && px.is_finite() && pct.is_finite()).then_some((pct, px))
}

fn number(value: f32) -> String { crate::types::format_css_number(value) }

fn serialize_length(length: &CssLength, ctx: Lengths) -> String {
    let length = compute(length, ctx);
    match &length {
        CssLength::Percent(p) => return format!("{}%", number(*p)),
        CssLength::Px(v) => return format!("{}px", number(*v)),
        CssLength::Zero => return "0px".to_owned(),
        _ => {}
    }
    match linear(&length, ctx) {
        Some((pct, px)) if pct.abs() < 5e-5 => format!("{}px", number(px)),
        Some((pct, px)) if px.abs() < 5e-5 => format!("{}%", number(pct)),
        Some((pct, px)) if px < 0.0 => format!("calc({}% - {}px)", number(pct), number(-px)),
        Some((pct, px)) => format!("calc({}% + {}px)", number(pct), number(px)),
        None => crate::html::serializer::serialize_length(&length),
    }
}

fn shortest<'a>(values: &'a [String; 4]) -> &'a [String] {
    let [top, right, bottom, left] = values;
    if left != right { &values[..] }
    else if bottom != top { &values[..3] }
    else if right != top { &values[..2] }
    else { &values[..1] }
}

fn parse_value(source: &str) -> Option<Option<Value>> {
    let source = source.trim();
    if source.eq_ignore_ascii_case("none") { return Some(None); }
    let mut scratch = ComputedStyle::default();
    if !crate::css::property_defs::apply_clip_path_shape(&mut scratch, source) { return None; }
    let mut reference_box = None;
    let mut shape = None;
    for token in tokens(source) {
        let lower = token.to_ascii_lowercase();
        if BOXES.contains(&lower.as_str()) { reference_box = Some(lower); } else { shape = Some(token); }
    }
    let Some(shape) = shape else {
        return Some(Some(Value { geometry: None, reference_box }));
    };
    let clip = &scratch.effects.clip_path;
    let parse = crate::css::parse_length;
    let geometry = if let Some(inner) = function(shape, "rect").or_else(|| function(shape, "xywh")) {
        let xywh = function(shape, "xywh").is_some();
        let parts = tokens(inner);
        let round_at = parts.iter().position(|token| token.eq_ignore_ascii_case("round"));
        let v: Vec<CssLength> = parts[..round_at.unwrap_or(parts.len())].iter().enumerate().map(|(index, token)|
            if token.eq_ignore_ascii_case("auto") {
                CssLength::Percent(if index == 0 || index == 3 { 0.0 } else { 100.0 })
            } else { parse(token) }).collect();
        if v.len() != 4 { return None; }
        let from_end = |value: CssLength| CssLength::CalcExpr(Box::new(crate::types::CalcNode::Sub(
            Box::new(crate::types::CalcNode::Value(CssLength::Percent(100.0))),
            Box::new(crate::types::CalcNode::Value(value)))));
        let sum = |a: &CssLength, b: &CssLength| CssLength::CalcExpr(Box::new(crate::types::CalcNode::Add(
            Box::new(crate::types::CalcNode::Value(a.clone())), Box::new(crate::types::CalcNode::Value(b.clone())))));
        let insets = if xywh {
            [v[1].clone(), from_end(sum(&v[0], &v[2])), from_end(sum(&v[1], &v[3])), v[0].clone()]
        } else {
            [v[0].clone(), from_end(v[1].clone()), from_end(v[2].clone()), v[3].clone()]
        };
        let radii = scratch.rare().clip_path_inset_round.clone()
            .map_or_else(|| std::array::from_fn(|_| std::array::from_fn(|_| CssLength::Zero)), |(h, v)| [h, v]);
        Geometry::Inset { insets, radii }
    } else {
        match clip.kind {
            ClipPathKind::Inset => Geometry::Inset {
                insets: [clip.inset_top.clone(), clip.inset_right.clone(), clip.inset_bottom.clone(), clip.inset_left.clone()],
                radii: scratch.rare().clip_path_inset_round.clone()
                    .map_or_else(|| std::array::from_fn(|_| std::array::from_fn(|_| CssLength::Zero)), |(h, v)| [h, v]),
            },
            ClipPathKind::Circle | ClipPathKind::Ellipse => {
                let inner = function(shape, "circle").or_else(|| function(shape, "ellipse")).unwrap_or("");
                let at = tokens(inner).iter().any(|token| token.eq_ignore_ascii_case("at"))
                    .then(|| (clip.center_x.clone(), clip.center_y.clone()));
                if clip.kind == ClipPathKind::Circle {
                    Geometry::Circle { r: clip.circle_radius.clone(), at }
                } else {
                    Geometry::Ellipse { rx: clip.ellipse_rx.clone(), ry: clip.ellipse_ry.clone(), at }
                }
            }
            ClipPathKind::Polygon if function(shape, "shape").is_some() => Geometry::Shape { parts: shape_parts(shape)? },
            ClipPathKind::Polygon => Geometry::Polygon {
                even_odd: clip.polygon_even_odd,
                round: clip.polygon_round.clone(),
                points: clip.points.clone(),
            },
            ClipPathKind::Path => {
                let inner = function(shape, "path")?;
                let parts = commas(inner);
                let (even_odd, data) = match parts.as_slice() {
                    [data] => (false, *data),
                    [rule, data] => (rule.trim().eq_ignore_ascii_case("evenodd"), *data),
                    _ => return None,
                };
                let data = data.trim();
                let data = crate::css::apply::unescape_css_string(data.get(1..data.len().checked_sub(1)?)?);
                Geometry::Path { even_odd, segments: absolute_path(&data)? }
            }
            ClipPathKind::None | ClipPathKind::Box => return None,
        }
    };
    Some(Some(Value { geometry: Some(geometry), reference_box }))
}

fn shape_parts(shape: &str) -> Option<Vec<Vec<String>>> {
    let inner = function(shape, "shape")?;
    let mut parts = Vec::new();
    for (index, part) in commas(inner).into_iter().enumerate() {
        let mut out = Vec::new();
        for token in tokens(part.trim()) {
            if index == 0 && token.eq_ignore_ascii_case("nonzero") { continue; }
            out.push(token.to_owned());
        }
        parts.push(out);
    }
    Some(parts)
}

/// A `shape()` component that is a `<length-percentage>`.
fn shape_length(token: &str) -> Option<CssLength> {
    let lower = token.to_ascii_lowercase();
    let numeric = lower.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        || ["calc(", "min(", "max(", "clamp("].iter().any(|prefix| lower.starts_with(prefix));
    if !numeric || ["deg", "rad", "turn"].iter().any(|unit| lower.ends_with(unit)) { return None; }
    if let Ok(number) = lower.parse::<f32>() { return (number == 0.0).then_some(CssLength::Zero); }
    let length = crate::css::parse_length(token);
    (!matches!(length, CssLength::Auto | CssLength::None)).then_some(length)
}

/// SVG path data with every command made absolute, letters kept.
fn absolute_path(data: &str) -> Option<Vec<(char, Vec<f32>)>> {
    let bytes = data.as_bytes();
    let mut i = 0;
    let skip = |i: &mut usize| while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b',') { *i += 1; };
    let read_number = |i: &mut usize| -> Option<f32> {
        skip(i);
        let start = *i;
        if *i < bytes.len() && matches!(bytes[*i], b'+' | b'-') { *i += 1; }
        let mut digits = false;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() { *i += 1; digits = true; }
        if *i < bytes.len() && bytes[*i] == b'.' {
            *i += 1;
            while *i < bytes.len() && bytes[*i].is_ascii_digit() { *i += 1; digits = true; }
        }
        if !digits { *i = start; return None; }
        if *i < bytes.len() && matches!(bytes[*i], b'e' | b'E') {
            let mark = *i;
            *i += 1;
            if *i < bytes.len() && matches!(bytes[*i], b'+' | b'-') { *i += 1; }
            let exp = *i;
            while *i < bytes.len() && bytes[*i].is_ascii_digit() { *i += 1; }
            if *i == exp { *i = mark; }
        }
        data[start..*i].parse::<f32>().ok().filter(|v| v.is_finite())
    };
    let read_flag = |i: &mut usize| -> Option<f32> {
        skip(i);
        let flag = match bytes.get(*i)? { b'0' => 0.0, b'1' => 1.0, _ => return None };
        *i += 1;
        Some(flag)
    };
    let (mut cx, mut cy, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut out = Vec::new();
    let mut command: Option<u8> = None;
    loop {
        skip(&mut i);
        if i >= bytes.len() { break; }
        let c = bytes[i];
        if c.is_ascii_alphabetic() {
            command = Some(c);
            i += 1;
        } else if command.is_none() || matches!(command, Some(b'z' | b'Z')) {
            return None;
        }
        let c = command?;
        let relative = c.is_ascii_lowercase();
        let (ox, oy) = if relative { (cx, cy) } else { (0.0, 0.0) };
        let upper = c.to_ascii_uppercase();
        let pair = |i: &mut usize| -> Option<(f32, f32)> { Some((read_number(i)? + ox, read_number(i)? + oy)) };
        match upper {
            b'Z' => { out.push(('Z', Vec::new())); cx = sx; cy = sy; }
            b'M' | b'L' | b'T' => {
                let (x, y) = pair(&mut i)?;
                out.push((upper as char, vec![x, y]));
                (cx, cy) = (x, y);
                if upper == b'M' {
                    (sx, sy) = (x, y);
                    // Later pairs of a moveto are implicit linetos.
                    command = Some(if relative { b'l' } else { b'L' });
                }
            }
            b'H' => { let x = read_number(&mut i)? + ox; out.push(('H', vec![x])); cx = x; }
            b'V' => { let y = read_number(&mut i)? + oy; out.push(('V', vec![y])); cy = y; }
            b'C' | b'S' | b'Q' => {
                let count = if upper == b'C' { 3 } else { 2 };
                let mut values = Vec::with_capacity(count * 2);
                for _ in 0..count { let (x, y) = pair(&mut i)?; values.extend([x, y]); }
                (cx, cy) = (values[count * 2 - 2], values[count * 2 - 1]);
                out.push((upper as char, values));
            }
            b'A' => {
                let rx = read_number(&mut i)?;
                let ry = read_number(&mut i)?;
                let rotation = read_number(&mut i)?;
                let large = read_flag(&mut i)?;
                let sweep = read_flag(&mut i)?;
                let (x, y) = pair(&mut i)?;
                out.push(('A', vec![rx, ry, rotation, large, sweep, x, y]));
                (cx, cy) = (x, y);
            }
            _ => return None,
        }
    }
    (!out.is_empty() && out[0].0 == 'M').then_some(out)
}

fn serialize_radius(radius: &ShapeRadius, ctx: Lengths) -> String {
    match radius {
        ShapeRadius::ClosestSide => "closest-side".into(),
        ShapeRadius::FarthestSide => "farthest-side".into(),
        ShapeRadius::ClosestCorner => "closest-corner".into(),
        ShapeRadius::FarthestCorner => "farthest-corner".into(),
        ShapeRadius::Length(length) => serialize_length(length, ctx),
    }
}

fn serialize_geometry(geometry: &Geometry, ctx: Lengths) -> String {
    let len = |length: &CssLength| serialize_length(length, ctx);
    let at = |at: &Option<(CssLength, CssLength)>| at.as_ref()
        .map(|(x, y)| format!("at {} {}", len(x), len(y)));
    match geometry {
        Geometry::Inset { insets, radii } => {
            let insets: [String; 4] = std::array::from_fn(|index| len(&insets[index]));
            let mut out = format!("inset({}", shortest(&insets).join(" "));
            let h: [String; 4] = std::array::from_fn(|index| len(&radii[0][index]));
            let v: [String; 4] = std::array::from_fn(|index| len(&radii[1][index]));
            if h.iter().chain(&v).any(|radius| radius != "0px" && radius != "0%") {
                out.push_str(" round ");
                out.push_str(&shortest(&h).join(" "));
                if h != v {
                    out.push_str(" / ");
                    out.push_str(&shortest(&v).join(" "));
                }
            }
            out.push(')');
            out
        }
        Geometry::Circle { r, at: position } => {
            let mut parts = Vec::new();
            if *r != ShapeRadius::ClosestSide { parts.push(serialize_radius(r, ctx)); }
            parts.extend(at(position));
            format!("circle({})", parts.join(" "))
        }
        Geometry::Ellipse { rx, ry, at: position } => {
            let mut parts = Vec::new();
            if !(*rx == ShapeRadius::ClosestSide && *ry == ShapeRadius::ClosestSide) {
                parts.push(serialize_radius(rx, ctx));
                parts.push(serialize_radius(ry, ctx));
            }
            parts.extend(at(position));
            format!("ellipse({})", parts.join(" "))
        }
        Geometry::Polygon { even_odd, round, points } => {
            let mut head = Vec::new();
            if *even_odd { head.push("evenodd".to_owned()); }
            if let Some(round) = round.as_ref().map(len).filter(|round| round != "0px") {
                head.push(format!("round {round}"));
            }
            let mut parts = Vec::new();
            if !head.is_empty() { parts.push(head.join(" ")); }
            parts.extend(points.iter().map(|(x, y)| format!("{} {}", len(x), len(y))));
            format!("polygon({})", parts.join(", "))
        }
        Geometry::Path { even_odd, segments } => {
            let data = segments.iter().map(|(command, values)| {
                let mut out = command.to_string();
                for value in values { out.push(' '); out.push_str(&number(*value)); }
                out
            }).collect::<Vec<_>>().join(" ");
            if *even_odd { format!("path(evenodd, \"{data}\")") } else { format!("path(\"{data}\")") }
        }
        Geometry::Shape { parts } => {
            let parts = parts.iter().map(|part| part.iter().map(|token| match shape_length(token) {
                Some(length) => len(&length),
                None => token.clone(),
            }).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>();
            format!("shape({})", parts.join(", "))
        }
    }
}

fn serialize_value(value: &Option<Value>, ctx: Lengths) -> String {
    let Some(value) = value else { return "none".into() };
    match (&value.geometry, value.reference_box.as_deref()) {
        (None, reference_box) => reference_box.unwrap_or("border-box").to_owned(),
        (Some(geometry), None | Some("border-box")) => serialize_geometry(geometry, ctx),
        (Some(geometry), Some(reference_box)) => format!("{} {reference_box}", serialize_geometry(geometry, ctx)),
    }
}

/// Canonical computed value of an authored `clip-path` declaration.
pub(crate) fn computed_source_css(source: &str, ctx: Lengths) -> Option<String> {
    Some(serialize_value(&parse_value(source)?, ctx))
}

/// The computed `clip-path` of a style, as `getComputedStyle` reports it.
pub(crate) fn computed_css(style: &ComputedStyle, ctx: Lengths) -> String {
    match style.effects.clip_path.source.as_deref() {
        // `<url>` computes to the URL, serialized as a quoted string.
        Some(source) if source.get(..4).is_some_and(|name| name.eq_ignore_ascii_case("url(")) =>
            format!("url(\"{}\")", source[4..].trim_end_matches(')').trim().trim_matches(|c| c == '"' || c == '\'')),
        Some(source) => computed_source_css(source, ctx).unwrap_or_else(|| "none".into()),
        None => "none".into(),
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

fn lerp_length(a: &CssLength, b: &CssLength, t: f32, ctx: Lengths, non_negative: bool) -> CssLength {
    let (a, b) = (compute(a, ctx), compute(b, ctx));
    if let (Some((ap, ax)), Some((bp, bx))) = (linear(&a, ctx), linear(&b, ctx)) {
        let (mut pct, mut px) = (lerp(ap, bp, t), lerp(ax, bx, t));
        let percent_only = |l: &CssLength| matches!(l, CssLength::Percent(_));
        if non_negative && (pct == 0.0 || px == 0.0) { pct = pct.max(0.0); px = px.max(0.0); }
        return if pct.abs() < 5e-5 && !(px.abs() < 5e-5 && percent_only(&a) && percent_only(&b)) {
            CssLength::Px(px)
        } else if px.abs() < 5e-5 {
            CssLength::Percent(pct)
        } else {
            CssLength::CalcExpr(Box::new(crate::types::CalcNode::Add(
                Box::new(crate::types::CalcNode::Value(CssLength::Percent(pct))),
                Box::new(crate::types::CalcNode::Value(CssLength::Px(px))))))
        };
    }
    use crate::types::CalcNode;
    let value = CssLength::CalcExpr(Box::new(CalcNode::Add(
        Box::new(CalcNode::Mul(Box::new(CalcNode::Value(a)), 1.0 - t)),
        Box::new(CalcNode::Mul(Box::new(CalcNode::Value(b)), t)))));
    if non_negative { CssLength::Max(Box::new(vec![CssLength::Zero, value])) } else { value }
}

fn lerp_radius(a: &ShapeRadius, b: &ShapeRadius, t: f32, ctx: Lengths) -> Option<ShapeRadius> {
    match (a, b) {
        // WPT clip-path-interpolation-002: even equal extent keywords
        // (`farthest-side` to `farthest-side`) do not interpolate.
        (ShapeRadius::Length(a), ShapeRadius::Length(b)) => Some(ShapeRadius::Length(lerp_length(a, b, t, ctx, true))),
        _ => None,
    }
}

fn lerp_position(a: &Option<(CssLength, CssLength)>, b: &Option<(CssLength, CssLength)>, t: f32, ctx: Lengths)
    -> Option<(CssLength, CssLength)>
{
    if a.is_none() && b.is_none() { return None; }
    let center = (CssLength::Percent(50.0), CssLength::Percent(50.0));
    let (a, b) = (a.as_ref().unwrap_or(&center), b.as_ref().unwrap_or(&center));
    Some((lerp_length(&a.0, &b.0, t, ctx, false), lerp_length(&a.1, &b.1, t, ctx, false)))
}

fn lerp_geometry(a: &Geometry, b: &Geometry, t: f32, ctx: Lengths) -> Option<Geometry> {
    Some(match (a, b) {
        (Geometry::Inset { insets: ai, radii: ar }, Geometry::Inset { insets: bi, radii: br }) => Geometry::Inset {
            insets: std::array::from_fn(|index| lerp_length(&ai[index], &bi[index], t, ctx, false)),
            radii: std::array::from_fn(|axis| std::array::from_fn(|index|
                lerp_length(&ar[axis][index], &br[axis][index], t, ctx, true))),
        },
        (Geometry::Circle { r: ar, at: aat }, Geometry::Circle { r: br, at: bat }) => Geometry::Circle {
            r: lerp_radius(ar, br, t, ctx)?, at: lerp_position(aat, bat, t, ctx),
        },
        (Geometry::Ellipse { rx: ax, ry: ay, at: aat }, Geometry::Ellipse { rx: bx, ry: by, at: bat }) => Geometry::Ellipse {
            rx: lerp_radius(ax, bx, t, ctx)?, ry: lerp_radius(ay, by, t, ctx)?, at: lerp_position(aat, bat, t, ctx),
        },
        (Geometry::Polygon { even_odd: ae, round: ar, points: ap },
            Geometry::Polygon { even_odd: be, round: br, points: bp }) => {
            if ae != be || ap.len() != bp.len() { return None; }
            let round = match (ar, br) {
                (None, None) => None,
                (Some(a), Some(b)) => Some(lerp_length(a, b, t, ctx, true)),
                (Some(a), None) => Some(lerp_length(a, &CssLength::Zero, t, ctx, true)),
                (None, Some(b)) => Some(lerp_length(&CssLength::Zero, b, t, ctx, true)),
            };
            Geometry::Polygon { even_odd: *ae, round, points: ap.iter().zip(bp).map(|((ax, ay), (bx, by))|
                (lerp_length(ax, bx, t, ctx, false), lerp_length(ay, by, t, ctx, false))).collect() }
        }
        (Geometry::Path { even_odd: ae, segments: asg }, Geometry::Path { even_odd: be, segments: bsg }) => {
            if ae != be || asg.len() != bsg.len() || asg.iter().zip(bsg).any(|(a, b)| a.0 != b.0) { return None; }
            Geometry::Path { even_odd: *ae, segments: asg.iter().zip(bsg).map(|((command, av), (_, bv))| {
                let mut values: Vec<f32> = av.iter().zip(bv).map(|(a, b)| lerp(*a, *b, t)).collect();
                if *command == 'A' {
                    // SVG 2 §9.3.7: flags interpolate as numbers, any non-zero value is true.
                    for flag in &mut values[3..5] { *flag = if *flag != 0.0 { 1.0 } else { 0.0 }; }
                    for radius in &mut values[..2] { *radius = radius.max(0.0); }
                }
                (*command, values)
            }).collect() }
        }
        (Geometry::Shape { parts: ap }, Geometry::Shape { parts: bp }) => {
            if ap.len() != bp.len() { return None; }
            let mut parts = Vec::with_capacity(ap.len());
            for (a, b) in ap.iter().zip(bp) {
                if a.len() != b.len() { return None; }
                let mut part = Vec::with_capacity(a.len());
                for (a, b) in a.iter().zip(b) {
                    match (shape_length(a), shape_length(b)) {
                        (Some(a), Some(b)) => part.push(serialize_length(&lerp_length(&a, &b, t, ctx, false), ctx)),
                        (None, None) if a.eq_ignore_ascii_case(b) => part.push(a.clone()),
                        _ => return None,
                    }
                }
                parts.push(part);
            }
            Geometry::Shape { parts }
        }
        (Geometry::Path { even_odd, segments }, Geometry::Shape { parts })
            => lerp_geometry(&Geometry::Shape { parts: path_as_shape(*even_odd, segments, parts)? }, b, t, ctx)?,
        (Geometry::Shape { parts }, Geometry::Path { even_odd, segments })
            => lerp_geometry(a, &Geometry::Shape { parts: path_as_shape(*even_odd, segments, parts)? }, t, ctx)?,
        _ => return None,
    })
}

/// css-shapes-2 §shape-interpolation: a `path()` interpolates with a
/// `shape()` as the equivalent `shape()`. Each absolute path command becomes
/// the shape command of the same index in `template`, as `to` or `by`
/// (relative to the path's current point) as the template's is, so the two
/// match command for command (WPT css-masking
/// `clip-path-shape-interpolation-003/004`). Lines, moves, cubic and
/// quadratic curves and `close`; other commands keep the pair discrete.
fn path_as_shape(even_odd: bool, segments: &[(char, Vec<f32>)], template: &[Vec<String>]) -> Option<Vec<Vec<String>>> {
    let template_even_odd = template.first()
        .is_some_and(|part| part.first().is_some_and(|token| token.eq_ignore_ascii_case("evenodd")));
    if even_odd != template_even_odd || segments.len() != template.len() { return None; }
    let px = |value: f32| if value == 0.0 { "0px".to_string() } else { format!("{value}px") };
    let (mut current, mut start) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
    let mut parts = Vec::with_capacity(segments.len());
    for (index, ((command, values), part)) in segments.iter().zip(template).enumerate() {
        let part: Vec<&str> = part.iter().map(String::as_str)
            .skip(usize::from(index == 0 && template_even_odd)).collect();
        let by = part.get(1).is_some_and(|mode| mode.eq_ignore_ascii_case("by"));
        let mode = if by { "by" } else { "to" };
        let point = |x: f32, y: f32| if by { [px(x - current.0), px(y - current.1)] } else { [px(x), px(y)] };
        let mut out: Vec<String> = Vec::new();
        let end = match (command, values.as_slice()) {
            ('M', &[x, y]) if index == 0 => { out.extend(["from".into(), px(x), px(y)]); start = (x, y); (x, y) }
            ('M', &[x, y]) => { out.extend(["move".into(), mode.into()]); out.extend(point(x, y)); start = (x, y); (x, y) }
            ('L', &[x, y]) => { out.extend(["line".into(), mode.into()]); out.extend(point(x, y)); (x, y) }
            ('H', &[x]) => {
                out.extend(["hline".into(), mode.into(), px(if by { x - current.0 } else { x })]);
                (x, current.1)
            }
            ('V', &[y]) => {
                out.extend(["vline".into(), mode.into(), px(if by { y - current.1 } else { y })]);
                (current.0, y)
            }
            ('C', &[x1, y1, x2, y2, x, y]) => {
                out.extend(["curve".into(), mode.into()]);
                out.extend(point(x, y));
                out.push("with".into());
                out.extend(point(x1, y1));
                out.push("/".into());
                out.extend(point(x2, y2));
                (x, y)
            }
            ('Q', &[x1, y1, x, y]) => {
                out.extend(["curve".into(), mode.into()]);
                out.extend(point(x, y));
                out.push("with".into());
                out.extend(point(x1, y1));
                (x, y)
            }
            ('Z', &[]) => { out.push("close".into()); start }
            _ => return None,
        };
        current = end;
        if index == 0 && even_odd { out.insert(0, "evenodd".into()); }
        parts.push(out);
    }
    Some(parts)
}

/// A `path()` clip-path with its data scaled by `zoom`: `path()` data is in
/// CSS pixels and zooms with the box (`zoom::scale_clip_path_data` for the
/// cascaded value), so declared keyframes are brought into the zoomed space
/// the same way (WPT css-masking `clip-path-path-interpolation-with-zoom`).
/// `None` for any other value.
pub(crate) fn zoom_path(source: &str, zoom: f32) -> Option<String> {
    let Some(Some(Value { geometry: Some(Geometry::Path { even_odd, mut segments }), reference_box })) =
        parse_value(source) else { return None };
    for (command, values) in &mut segments {
        for (index, value) in values.iter_mut().enumerate() {
            // An arc's rotation and flags are no lengths.
            if *command == 'A' && (2..5).contains(&index) { continue; }
            *value *= zoom;
        }
    }
    let ctx = Lengths { font_px: 16.0, root_font_px: 16.0, viewport: None };
    Some(serialize_value(&Some(Value { geometry: Some(Geometry::Path { even_odd, segments }), reference_box }), ctx))
}

/// A halfway-style sample of two `clip-path` values, or `None` when the
/// pair animates discretely.
pub(crate) fn interpolate(from: &str, to: &str, t: f32, ctx: Lengths) -> Option<String> {
    let (Some(Some(a)), Some(Some(b))) = (parse_value(from), parse_value(to)) else { return None };
    let boxes = |value: &Value| value.reference_box.clone().unwrap_or_else(|| "border-box".into());
    if boxes(&a) != boxes(&b) { return None; }
    let geometry = lerp_geometry(a.geometry.as_ref()?, b.geometry.as_ref()?, t, ctx)?;
    Some(serialize_value(&Some(Value { geometry: Some(geometry), reference_box: a.reference_box }), ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTX: Lengths = Lengths { font_px: 10.0, root_font_px: 16.0, viewport: Some((800.0, 600.0)) };

    #[test]
    fn computed_values_match_chrome_canonical_forms() {
        for (source, expected) in [
            ("circle(10% at 0 0)", "circle(10% at 0px 0px)"),
            ("circle()", "circle()"),
            ("circle(closest-side)", "circle()"),
            ("circle(farthest-side at center)", "circle(farthest-side at 50% 50%)"),
            ("circle(1em at left top)", "circle(10px at 0% 0%)"),
            ("ellipse()", "ellipse()"),
            ("ellipse(10px 20px)", "ellipse(10px 20px)"),
            ("ellipse(closest-side closest-side)", "ellipse()"),
            ("inset(10px round 0)", "inset(10px)"),
            ("inset(10px 20px 10px 20px round 5px 5px 5px 5px / 1px)", "inset(10px 20px round 5px / 1px)"),
            ("inset(1em calc(10% + 2px))", "inset(10px calc(10% + 2px))"),
            ("rect(10px 20px 30px 40px)", "inset(10px calc(100% - 20px) calc(100% - 30px) 40px)"),
            ("xywh(10px 20px 30px 40px round 2px)", "inset(20px calc(100% - 40px) calc(100% - 60px) 10px round 2px)"),
            ("polygon(0 0, 100% 0, 0 100%)", "polygon(0px 0px, 100% 0px, 0px 100%)"),
            ("polygon(evenodd, 0 0, 1em 0, 0 1em)", "polygon(evenodd, 0px 0px, 10px 0px, 0px 10px)"),
            ("polygon(nonzero, 0 0, 1px 0, 0 1px)", "polygon(0px 0px, 1px 0px, 0px 1px)"),
            ("path('M0,0 L100 0 l0 100z')", "path(\"M 0 0 L 100 0 L 100 100 Z\")"),
            ("path(evenodd, 'M0 0 H 10 V10 h-10 Z')", "path(evenodd, \"M 0 0 H 10 V 10 H 0 Z\")"),
            ("path(nonzero, 'M0 0 Q 1 2 3 4 A 5 6 7 1 0 8 9')", "path(\"M 0 0 Q 1 2 3 4 A 5 6 7 1 0 8 9\")"),
            ("fill-box", "fill-box"),
            ("border-box", "border-box"),
            ("inset(1px) content-box", "inset(1px) content-box"),
            ("margin-box circle(1px)", "circle(1px) margin-box"),
            ("shape(from 0 0, line to 100% 0, line by 0 1em, close)", "shape(from 0px 0px, line to 100% 0px, line by 0px 10px, close)"),
            ("shape(nonzero from 0px 0px, hline to 10px, vline by 5%, curve to 10px 10px with 5px 5px / 1px 2px, arc to 1px 1px of 5px cw large, close)",
                "shape(from 0px 0px, hline to 10px, vline by 5%, curve to 10px 10px with 5px 5px / 1px 2px, arc to 1px 1px of 5px cw large, close)"),
            ("none", "none"),
            ("circle(calc(10px + 5%) at right 10px bottom 20%)", "circle(calc(5% + 10px) at calc(100% - 10px) 80%)"),
        ] {
            assert_eq!(computed_source_css(source, CTX).as_deref(), Some(expected), "{source}");
        }
    }

    #[test]
    fn interpolation_follows_css_shapes_and_chrome_halfway_samples() {
        for (from, to, expected) in [
            ("circle(10px)", "circle(50px)", Some("circle(30px)")),
            ("circle(10% at 0 0)", "circle(30% at 100% 100%)", Some("circle(20% at 50% 50%)")),
            ("inset(10px)", "inset(20px round 10px)", Some("inset(15px round 5px)")),
            ("polygon(0 0, 100% 0, 0 100%)", "polygon(10px 10px, 50% 0, 0 50%)", Some("polygon(5px 5px, 75% 0px, 0px 75%)")),
            ("path(\"M0 0 L100 0 L0 100 Z\")", "path(\"M10 10 L50 0 L0 50 Z\")", Some("path(\"M 5 5 L 75 0 L 0 75 Z\")")),
            ("path(\"M0 0 L100 0\")", "path(\"M0 0 C10 10 20 20 30 30\")", None),
            ("ellipse(10px 20px)", "ellipse(30px 40px at 10px 10px)", Some("ellipse(20px 30px at calc(25% + 5px) calc(25% + 5px))")),
            ("circle(10px)", "ellipse(20px 30px)", None),
            ("inset(10px) border-box", "inset(30px) border-box", Some("inset(20px)")),
            ("inset(10px) content-box", "inset(30px)", None),
            ("circle(farthest-side)", "circle(10px)", None),
            ("shape(from 0 0, line to 100% 0, close)", "shape(from 10px 10px, line to 50% 0, close)",
                Some("shape(from 5px 5px, line to 75% 0px, close)")),
        ] {
            assert_eq!(interpolate(from, to, 0.5, CTX).as_deref(), expected, "{from} -> {to}");
        }
        // Easing overshoot keeps radii non-negative so the sample still parses.
        assert_eq!(interpolate("circle(10px)", "circle(50px)", -1.0, CTX).as_deref(), Some("circle(0px)"));
    }

    /// css-shapes-2: `path()` interpolates with `shape()` as the equivalent
    /// `shape()`, each command `to` or `by` as the shape's is (WPT css-masking
    /// `clip-path-shape-interpolation-003/004`).
    #[test]
    fn path_and_shape_interpolate_command_for_command() {
        for (from, to, expected) in [
            ("shape(from 20px 20px, hline by 60px, vline by 60px, close, move to 30px 30px, line by 10px 0)",
                "path(\"M50 50 h50 v50 z M20 20 l20 0\")",
                Some("shape(from 35px 35px, hline by 55px, vline by 55px, close, move to 25px 25px, line by 15px 0px)")),
            ("path(evenodd, \"M0 0 C 10 10 20 20 30 30\")", "shape(evenodd from 10px 10px, curve by 10px 10px with 0px 0px / 10px 10px)",
                Some("shape(evenodd from 5px 5px, curve by 20px 20px with 5px 5px / 15px 15px)")),
            // Fill rules must agree, and so must the command count.
            ("path(\"M0 0 H 10\")", "shape(from 0 0, curve to 1px 1px with 0px 0px)", None),
            ("path(evenodd, \"M0 0 H 10\")", "shape(from 0 0, hline to 20px)", None),
            ("path(\"M0 0 H 10 V 10\")", "shape(from 0 0, hline to 20px)", None),
        ] {
            assert_eq!(interpolate(from, to, 0.5, CTX).as_deref(), expected, "{from} -> {to}");
        }
    }

    /// Declared `path()` keyframes zoom with the box; an arc's rotation and
    /// flags do not (WPT css-masking `clip-path-path-interpolation-with-zoom`).
    #[test]
    fn path_data_zooms_but_arc_angles_and_flags_do_not() {
        assert_eq!(zoom_path("path(evenodd, 'M10 10 h20 A 5 6 30 1 0 40 50 z')", 3.0).as_deref(),
            Some("path(evenodd, \"M 30 30 H 90 A 15 18 30 1 0 120 150 Z\")"));
        assert_eq!(zoom_path("circle(10px)", 3.0), None);
        assert_eq!(super::super::zoom::zoom_declared_value("clip-path", "path('M1 2 L3 4')", 2.0, 1.0).as_deref(),
            Some("path(\"M 2 4 L 6 8\")"));
        // A transition's endpoints serialize the declared source and are
        // zoomed the same way (`animation_helpers` clip-path).
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "clip-path", "shape(from 0px 0px, line to 50px 10%, close)");
        style.text.effective_zoom = 2.0;
        let values = crate::types::animation_helpers::extract_keyframe_style_for(&style, |name| name == "clip-path");
        assert_eq!(values.get("clip-path").map(String::as_str), Some("shape(from 0px 0px, line to 100px 10%, close)"));
    }
}
