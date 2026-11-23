//! CSS Motion Path (motion-1): `offset-path`, `offset-distance`,
//! `offset-rotate`, `offset-anchor` and `offset-position`, and the offset
//! transform they produce.
//!
//! Geometry follows Chrome 155:
//! - `path()` is in the element's own coordinates (its border box's
//!   top-left), and `offset-position` does not move it.
//! - `ray()` and basic shapes are in the containing block element's border
//!   box. A `ray()` starts at `offset-position`; `normal` is that box's center.
//! - Circles and ellipses start at their east point and run clockwise,
//!   polygons start at their first vertex, and insets at their top-left
//!   corner.
//! - A closed path wraps `offset-distance`; an open one clamps it.
//! - The box rotates about its `offset-anchor`; `auto` is `transform-origin`.
//! - The offset transform applies before `transform`.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static LIVE_MOTION_STYLES: AtomicUsize = AtomicUsize::new(0);

/// Whether any style holds non-initial motion properties; gates the layout
/// pass that records containing blocks.
pub(crate) fn motion_styles_live() -> bool { LIVE_MOTION_STYLES.load(Ordering::Relaxed) > 0 }

/// `ray()`'s `<ray-size>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RaySize { #[default] ClosestSide, ClosestCorner, FarthestSide, FarthestCorner, Sides }

/// `offset-position`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum OffsetPosition { #[default] Normal, Auto, At(CssLength, CssLength) }

#[derive(Clone, Debug, Default, PartialEq)]
pub enum OffsetPath {
    #[default]
    None,
    /// SVG path data, and whether it ends closed.
    Path(std::sync::Arc<tiny_skia::Path>, bool),
    Ray { angle_deg: f32, size: RaySize, contain: bool, at: Option<(CssLength, CssLength)> },
    /// A basic shape, parsed by the `clip-path` grammar.
    Shape(Box<ClipPath>),
    /// A `<coord-box>` alone: the containing block's box, rounded by its
    /// `border-radius` and shaped by its `corner-shape`.
    Box(CoordBox),
}

/// motion-1 `<coord-box>`: `fill-box` is the content box, `stroke-box` and
/// `view-box` the border box (css-box-4 §3.2 for CSS boxes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordBox { Content, Padding, Border, Margin }

fn coord_box(value: &str) -> Option<CoordBox> {
    Some(match value.to_ascii_lowercase().as_str() {
        "content-box" | "fill-box" => CoordBox::Content,
        "padding-box" => CoordBox::Padding,
        "border-box" | "stroke-box" | "view-box" => CoordBox::Border,
        "margin-box" => CoordBox::Margin,
        _ => return None,
    })
}

/// The motion longhands; absent from a style while all are initial.
#[derive(Debug, PartialEq)]
pub struct MotionStyle {
    pub path: OffsetPath,
    pub distance: CssLength,
    /// `offset-rotate`: `auto`/`reverse` follow the path direction.
    pub rotate_auto: bool,
    pub rotate_deg: f32,
    /// `offset-anchor`; `None` is `auto`.
    pub anchor: Option<(CssLength, CssLength)>,
    pub position: OffsetPosition,
}

impl Default for MotionStyle {
    fn default() -> Self {
        LIVE_MOTION_STYLES.fetch_add(1, Ordering::Relaxed);
        Self { path: OffsetPath::None, distance: CssLength::Zero, rotate_auto: true, rotate_deg: 0.0,
            anchor: None, position: OffsetPosition::Normal }
    }
}

impl Clone for MotionStyle {
    fn clone(&self) -> Self {
        LIVE_MOTION_STYLES.fetch_add(1, Ordering::Relaxed);
        Self { path: self.path.clone(), distance: self.distance.clone(), rotate_auto: self.rotate_auto,
            rotate_deg: self.rotate_deg, anchor: self.anchor.clone(), position: self.position.clone() }
    }
}

impl Drop for MotionStyle {
    fn drop(&mut self) { LIVE_MOTION_STYLES.fetch_sub(1, Ordering::Relaxed); }
}

impl MotionStyle {
    fn is_initial(&self) -> bool {
        self.path == OffsetPath::None && self.distance == CssLength::Zero && self.rotate_auto
            && self.rotate_deg == 0.0 && self.anchor.is_none() && self.position == OffsetPosition::Normal
    }
}

impl ComputedStyle {
    pub fn motion(&self) -> Option<&MotionStyle> { self.rare().motion.as_deref() }

    /// Edit the motion longhands, dropping the record once all are initial.
    pub(crate) fn update_motion(&mut self, edit: impl FnOnce(&mut MotionStyle)) {
        let mut motion = self.rare().motion.as_deref().cloned().unwrap_or_default();
        edit(&mut motion);
        let value = (!motion.is_initial()).then(|| Box::new(motion));
        if self.rare().motion != value { self.rare_mut().motion = value; }
    }

    /// Whether an `offset-path` gives this box an offset transform.
    pub fn has_offset_path(&self) -> bool {
        self.motion().is_some_and(|motion| motion.path != OffsetPath::None)
    }
}

// ── Parsing ──────────────────────────────────────────────────────────────────

fn words(value: &str) -> Vec<&str> { crate::css::property_defs::split_top_level_whitespace(value.trim()) }

fn parse_angle(value: &str) -> Option<f32> { crate::css::calc::parse_css_angle_deg(value) }

pub(crate) fn parse_position(value: &str) -> Option<(CssLength, CssLength)> {
    crate::css::property_defs::parse_object_position_pair(value)
}

/// `offset-path: none | path() | ray() | <basic-shape>`.
pub(crate) fn parse_offset_path(value: &str) -> Option<OffsetPath> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if lower == "none" { return Some(OffsetPath::None); }
    if let Some(reference) = coord_box(&lower) { return Some(OffsetPath::Box(reference)); }
    if lower.starts_with("path(") {
        // motion-1 `path(<string>)` takes no `<'fill-rule'>` (WPT
        // `offset-path-parsing-invalid`, Chrome 155), unlike `clip-path`.
        if !value[5..].trim_start().starts_with(['"', '\'']) { return None; }
        let shape = format!("path({}", &value[5..]);
        let mut scratch = ComputedStyle::default();
        if !crate::css::property_defs::apply_clip_path_shape(&mut scratch, &shape) {
            return move_only_path(&value[5..]);
        }
        let (path, _) = scratch.rare().clip_path_data.clone()?;
        let closed = path.segments().last().is_some_and(|segment| matches!(segment, tiny_skia::PathSegment::Close));
        return Some(OffsetPath::Path(path, closed));
    }
    if lower.starts_with("ray(") && lower.ends_with(')') {
        let body = &value[4..value.len() - 1];
        let mut parts = words(body).into_iter().peekable();
        let (mut angle, mut size, mut contain, mut at) = (None, None, false, None);
        while let Some(part) = parts.next() {
            let part_lower = part.to_ascii_lowercase();
            let parsed_size = match part_lower.as_str() {
                "closest-side" => Some(RaySize::ClosestSide), "closest-corner" => Some(RaySize::ClosestCorner),
                "farthest-side" => Some(RaySize::FarthestSide), "farthest-corner" => Some(RaySize::FarthestCorner),
                "sides" => Some(RaySize::Sides), _ => None,
            };
            if let Some(found) = parsed_size {
                if size.replace(found).is_some() { return None; }
            } else if part_lower == "contain" {
                if contain { return None; }
                contain = true;
            } else if part_lower == "at" {
                let rest: Vec<&str> = parts.by_ref().collect();
                at = Some(parse_position(&rest.join(" "))?);
            } else if angle.is_none() {
                angle = Some(parse_angle(part)?);
            } else {
                return None;
            }
        }
        return Some(OffsetPath::Ray { angle_deg: angle?, size: size.unwrap_or_default(), contain, at });
    }
    let shape = ["circle(", "ellipse(", "inset(", "polygon(", "rect(", "xywh(", "shape("].iter().any(|prefix| lower.starts_with(prefix));
    if !shape || !lower.ends_with(')') { return None; }
    let mut scratch = ComputedStyle::default();
    if !crate::css::property_defs::apply_clip_path_shape(&mut scratch, value) { return None; }
    Some(OffsetPath::Shape(Box::new(scratch.effects.clip_path.clone())))
}

/// `path("M x y")`: valid path data with no segment to draw, which tiny-skia
/// cannot hold; it is a zero-length path at that point.
fn move_only_path(rest: &str) -> Option<OffsetPath> {
    let data = rest.trim().strip_suffix(')')?.trim();
    let data = data.strip_prefix('"').and_then(|d| d.strip_suffix('"'))
        .or_else(|| data.strip_prefix('\'').and_then(|d| d.strip_suffix('\'')))?.trim();
    let data = data.strip_prefix('M').or_else(|| data.strip_prefix('m'))?;
    let numbers: Vec<f32> = data.split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|word| !word.is_empty()).map(str::parse).collect::<Result<_, _>>().ok()?;
    let [x, y] = numbers[..] else { return None; };
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(x, y);
    builder.line_to(x, y);
    Some(OffsetPath::Path(std::sync::Arc::new(builder.finish()?), false))
}

/// `offset-rotate: [auto | reverse] || <angle>`, as (follows path, degrees).
pub(crate) fn parse_offset_rotate(value: &str) -> Option<(bool, f32)> {
    let (mut keyword, mut angle) = (None, None);
    for part in words(value) {
        match part.to_ascii_lowercase().as_str() {
            "auto" if keyword.is_none() => keyword = Some(0.0),
            "reverse" if keyword.is_none() => keyword = Some(180.0),
            _ if angle.is_none() => angle = Some(parse_angle(part)?),
            _ => return None,
        }
    }
    if keyword.is_none() && angle.is_none() { return None; }
    Some((keyword.is_some(), keyword.unwrap_or(0.0) + angle.unwrap_or(0.0)))
}

/// `offset-anchor: auto | <position>`.
pub(crate) fn parse_offset_anchor(value: &str) -> Option<Option<(CssLength, CssLength)>> {
    if value.trim().eq_ignore_ascii_case("auto") { return Some(None); }
    parse_position(value).map(Some)
}

/// `offset-position: normal | auto | <position>`.
pub(crate) fn parse_offset_position(value: &str) -> Option<OffsetPosition> {
    match value.trim().to_ascii_lowercase().as_str() {
        "normal" => Some(OffsetPosition::Normal),
        "auto" => Some(OffsetPosition::Auto),
        _ => parse_position(value).map(|(x, y)| OffsetPosition::At(x, y)),
    }
}

pub(crate) fn parse_offset_distance(value: &str) -> Option<CssLength> {
    crate::css::parse_length_checked(value.trim())
        .filter(|length| !matches!(length, CssLength::Auto | CssLength::None))
}

/// Split at the first `/` outside parentheses and strings.
fn split_top_level_slash(value: &str) -> Option<(&str, &str)> {
    let (mut depth, mut quote) = (0usize, None);
    for (index, ch) in value.char_indices() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, '/') if depth == 0 => return Some((&value[..index], &value[index + 1..])),
            _ => {}
        }
    }
    None
}

/// The `offset` shorthand's longhands.
pub(crate) struct OffsetShorthand {
    pub(crate) position: OffsetPosition,
    pub(crate) path: OffsetPath,
    /// `offset-path`'s serialized source.
    pub(crate) path_source: String,
    pub(crate) distance: CssLength,
    pub(crate) rotate: (bool, f32),
    pub(crate) anchor: Option<(CssLength, CssLength)>,
}

/// `[ <'offset-position'>? [ <'offset-path'> [ <'offset-distance'> ||
/// <'offset-rotate'> ]? ]? ]! [ / <'offset-anchor'> ]?`.
pub(crate) fn parse_offset_shorthand(value: &str) -> Option<OffsetShorthand> {
    let (main, anchor) = match split_top_level_slash(value) {
        Some((main, anchor)) => (main, Some(parse_offset_anchor(anchor)?)),
        None => (value, None),
    };
    let parts = words(main);
    let path_index = parts.iter().position(|part| part.contains('(') || part.eq_ignore_ascii_case("none"));
    let (position_parts, path_part, rest) = match path_index {
        Some(index) => (&parts[..index], Some(parts[index]), &parts[index + 1..]),
        None => (&parts[..], None, &parts[..0]),
    };
    if position_parts.is_empty() && path_part.is_none() { return None; }
    let position = if position_parts.is_empty() { OffsetPosition::Normal }
        else { parse_offset_position(&position_parts.join(" "))? };
    let path = match path_part { Some(part) => parse_offset_path(part)?, None => OffsetPath::None };
    if path == OffsetPath::None && !rest.is_empty() { return None; }
    let (mut distance, mut rotate_words) = (None, Vec::new());
    for part in rest {
        let rotation = parse_angle(part).is_some() || part.eq_ignore_ascii_case("auto") || part.eq_ignore_ascii_case("reverse");
        if rotation { rotate_words.push(*part); }
        else if distance.is_none() { distance = Some(parse_offset_distance(part)?); }
        else { return None; }
    }
    let rotate = if rotate_words.is_empty() { (true, 0.0) } else { parse_offset_rotate(&rotate_words.join(" "))? };
    Some(OffsetShorthand {
        position, path_source: path_part.filter(|_| path != OffsetPath::None).unwrap_or("none").to_owned(), path,
        distance: distance.unwrap_or(CssLength::Zero), rotate, anchor: anchor.flatten(),
    })
}

// ── Geometry ─────────────────────────────────────────────────────────────────

fn length_at(length: &CssLength, basis: f32, ctx: &TransformCtx) -> f32 {
    length.resolve_vp(ctx.font_px, basis, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h)
}

/// A clockwise ellipse starting at its east point.
fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<tiny_skia::Path> {
    const K: f32 = 0.552_284_8;
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(cx + rx, cy);
    builder.cubic_to(cx + rx, cy + ry * K, cx + rx * K, cy + ry, cx, cy + ry);
    builder.cubic_to(cx - rx * K, cy + ry, cx - rx, cy + ry * K, cx - rx, cy);
    builder.cubic_to(cx - rx, cy - ry * K, cx - rx * K, cy - ry, cx, cy - ry);
    builder.cubic_to(cx + rx * K, cy - ry, cx + rx, cy - ry * K, cx + rx, cy);
    builder.close();
    builder.finish()
}

fn shape_path(shape: &ClipPath, reference: Rect, ctx: &TransformCtx) -> Option<tiny_skia::Path> {
    match shape.kind {
        ClipPathKind::Circle => {
            let rect = shape.circle_rect(reference, ctx.font_px, ctx.root_font_px);
            ellipse_path(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, rect.w / 2.0, rect.w / 2.0)
        }
        ClipPathKind::Ellipse => {
            let rect = shape.ellipse_rect(reference, ctx.font_px, ctx.root_font_px);
            ellipse_path(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, rect.w / 2.0, rect.h / 2.0)
        }
        ClipPathKind::Inset => {
            let rect = shape.inset_rect(reference, ctx.font_px, ctx.root_font_px);
            tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w.max(0.0), rect.h.max(0.0))?)
                .into()
        }
        // css-shapes-2 `shape()`: the commands flattened in the reference box.
        ClipPathKind::Polygon if !shape.shape.is_empty() => {
            let mut builder = tiny_skia::PathBuilder::new();
            for (index, (x, y)) in shape.polygon_outline(reference, ctx.font_px, ctx.root_font_px).into_iter().enumerate() {
                if index == 0 { builder.move_to(x, y); } else { builder.line_to(x, y); }
            }
            builder.close();
            builder.finish()
        }
        ClipPathKind::Polygon => {
            let mut builder = tiny_skia::PathBuilder::new();
            for (index, (x, y)) in shape.points.iter().enumerate() {
                let (x, y) = (reference.x + length_at(x, reference.w, ctx), reference.y + length_at(y, reference.h, ctx));
                if index == 0 { builder.move_to(x, y); } else { builder.line_to(x, y); }
            }
            builder.close();
            builder.finish()
        }
        _ => None,
    }
}

/// The point and direction (radians) at `distance` along a path.
fn point_along(path: &tiny_skia::Path, closed: bool, distance: &CssLength, ctx: &TransformCtx) -> Option<(f32, f32, f32)> {
    let metrics = crate::svg::path::measure_path(path);
    let length = metrics.length();
    let mut along = length_at(distance, length, ctx);
    if closed && length > 0.0 { along = along.rem_euclid(length); }
    metrics.point_at_distance(along.clamp(0.0, length))
}

/// The offset transform for a box with border box `rect`, as an absolute
/// matrix to apply before its `transform`. `reference` is the containing
/// block element's border box, which `ray()` and basic shapes need; without
/// it only `path()` applies.
pub(crate) fn offset_transform(style: &ComputedStyle, rect: Rect, boxes: Option<&OffsetReferenceBoxes<'_>>,
    ctx: &TransformCtx) -> Option<[f32; 6]> {
    let motion = style.motion()?;
    let reference = boxes.map(|boxes| boxes.border);
    // The anchor: `auto` is `transform-origin`.
    let half = CssLength::Percent(50.0);
    let (anchor_x, anchor_y) = match (&motion.anchor, &style.rare().transform_origin) {
        (Some((x, y)), _) => (x, y),
        (None, Some(origin)) => (&origin.x, &origin.y),
        (None, None) => (&half, &half),
    };
    let anchor = (rect.x + length_at(anchor_x, rect.w, ctx), rect.y + length_at(anchor_y, rect.h, ctx));
    let (x, y, direction) = match &motion.path {
        OffsetPath::None => return None,
        OffsetPath::Path(path, closed) => {
            let (x, y, direction) = point_along(path, *closed, &motion.distance, ctx)?;
            (rect.x + x, rect.y + y, direction)
        }
        OffsetPath::Shape(shape) => {
            let reference = reference?;
            let path = shape_path(shape, reference, ctx)?;
            point_along(&path, true, &motion.distance, ctx)?
        }
        OffsetPath::Box(which) => {
            let path = coord_box_path(boxes?, *which, ctx)?;
            point_along(&path, true, &motion.distance, ctx)?
        }
        OffsetPath::Ray { angle_deg, size, contain, at } => {
            let reference = reference?;
            let position = at.clone().or(match &motion.position {
                OffsetPosition::At(x, y) => Some((x.clone(), y.clone())),
                _ => None,
            });
            let start = match position {
                Some((x, y)) => (reference.x + length_at(&x, reference.w, ctx), reference.y + length_at(&y, reference.h, ctx)),
                None => (reference.x + reference.w / 2.0, reference.y + reference.h / 2.0),
            };
            let radians = angle_deg.to_radians();
            let (dx, dy) = (radians.sin(), -radians.cos());
            let sides = [start.0 - reference.x, reference.right() - start.0, start.1 - reference.y, reference.bottom() - start.1];
            let corners = [(reference.x, reference.y), (reference.right(), reference.y),
                (reference.x, reference.bottom()), (reference.right(), reference.bottom())]
                .map(|(cx, cy)| ((cx - start.0).powi(2) + (cy - start.1).powi(2)).sqrt());
            let mut length = match size {
                RaySize::ClosestSide => sides.iter().copied().fold(f32::INFINITY, f32::min),
                RaySize::FarthestSide => sides.iter().copied().fold(0.0, f32::max),
                RaySize::ClosestCorner => corners.iter().copied().fold(f32::INFINITY, f32::min),
                RaySize::FarthestCorner => corners.iter().copied().fold(0.0, f32::max),
                RaySize::Sides => {
                    // Distance along the ray to the reference box's edge.
                    let tx = if dx > 1e-6 { sides[1] / dx } else if dx < -1e-6 { sides[0] / -dx } else { f32::INFINITY };
                    let ty = if dy > 1e-6 { sides[3] / dy } else if dy < -1e-6 { sides[2] / -dy } else { f32::INFINITY };
                    tx.min(ty)
                }
            };
            if *contain {
                // Keep the box inside: shorten by its extent along the ray.
                let extent = [(rect.x, rect.y), (rect.right(), rect.y), (rect.x, rect.bottom()), (rect.right(), rect.bottom())]
                    .iter().map(|(cx, cy)| (cx - anchor.0) * dx + (cy - anchor.1) * dy).fold(0.0, f32::max);
                length = (length - extent).max(0.0);
            }
            let along = length_at(&motion.distance, length, ctx);
            (start.0 + dx * along, start.1 + dy * along, radians - std::f32::consts::FRAC_PI_2)
        }
    };
    let angle = (if motion.rotate_auto { direction.to_degrees() } else { 0.0 } + motion.rotate_deg).to_radians();
    let (sin, cos) = angle.sin_cos();
    // translate(point) · rotate(angle) · translate(-anchor)
    Some([cos, sin, -sin, cos, x - (cos * anchor.0 - sin * anchor.1), y - (sin * anchor.0 + cos * anchor.1)])
}

/// `a · b` for 2D affine matrices `[a, b, c, d, e, f]`.
pub(crate) fn multiply_affine(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

// ── CSSOM ────────────────────────────────────────────────────────────────────

fn serialize_length(length: &CssLength) -> String {
    match length {
        CssLength::Zero => "0px".to_owned(),
        _ => crate::html::serialize_length(length),
    }
}

fn serialize_position((x, y): &(CssLength, CssLength)) -> String {
    format!("{} {}", serialize_length(x), serialize_length(y))
}

fn serialize_angle(degrees: f32) -> String { format!("{degrees}deg") }

pub(crate) fn serialize_offset_distance(style: &ComputedStyle) -> String {
    serialize_length(style.motion().map_or(&CssLength::Zero, |motion| &motion.distance))
}

pub(crate) fn serialize_offset_rotate(style: &ComputedStyle) -> String {
    match style.motion() {
        None => "auto 0deg".to_owned(),
        Some(motion) if motion.rotate_auto => format!("auto {}", serialize_angle(motion.rotate_deg)),
        Some(motion) => serialize_angle(motion.rotate_deg),
    }
}

pub(crate) fn serialize_offset_anchor(style: &ComputedStyle) -> String {
    style.motion().and_then(|motion| motion.anchor.as_ref()).map_or("auto".to_owned(), serialize_position)
}

pub(crate) fn serialize_offset_position(style: &ComputedStyle) -> String {
    match style.motion().map(|motion| &motion.position) {
        None | Some(OffsetPosition::Normal) => "normal".to_owned(),
        Some(OffsetPosition::Auto) => "auto".to_owned(),
        Some(OffsetPosition::At(x, y)) => serialize_position(&(x.clone(), y.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_longhand_grammar() {
        assert!(matches!(parse_offset_path("path('M 0 0 L 10 0 Z')"), Some(OffsetPath::Path(_, true))));
        assert!(matches!(parse_offset_path("ray(45deg closest-corner contain at 10px 20px)"),
            Some(OffsetPath::Ray { size: RaySize::ClosestCorner, contain: true, at: Some(_), .. })));
        assert!(matches!(parse_offset_path("circle(50px at 10px 10px)"), Some(OffsetPath::Shape(_))));
        assert!(matches!(parse_offset_path("shape(from 0 0, line to 100px 0, close)"), Some(OffsetPath::Shape(_))));
        assert_eq!(parse_offset_path("ray(sides)"), None);
        assert_eq!(parse_offset_path("bogus(1)"), None);
        assert_eq!(parse_offset_rotate("reverse 10deg"), Some((true, 190.0)));
        assert_eq!(parse_offset_rotate("45deg"), Some((false, 45.0)));
        assert_eq!(parse_offset_rotate("auto auto"), None);
        assert_eq!(parse_offset_anchor("auto"), Some(None));
        assert_eq!(parse_offset_position("normal"), Some(OffsetPosition::Normal));
    }
}

// ── Layout ───────────────────────────────────────────────────────────────────

/// Records, for every box with an `offset-path`, its containing block's
/// border box relative to its own border box (`ray()` and basic shapes
/// resolve against it). Runs after geometry is final.
pub(crate) fn record_offset_references(root: &mut WebCore, viewport: Rect) {
    if !motion_styles_live() { return; }
    /// A containing block: its element's boxes and style (`None` for the
    /// initial containing block).
    #[derive(Clone, Copy)]
    struct Block<'a> { layout: Option<&'a LayoutBox>, style: Option<&'a std::sync::Arc<ComputedStyle>>, viewport: Rect }
    fn walk(node: &mut WebCore, block: Block<'_>, positioned: Block<'_>, viewport: Block<'_>) {
        if node.style.has_offset_path() {
            let reference = match node.style.box_.position {
                Position::Fixed => viewport,
                Position::Absolute => positioned,
                _ => block,
            };
            let own = node.layout.border_rect;
            let relative = |r: Rect| Rect::new(r.x - own.x, r.y - own.y, r.w, r.h);
            let boxes = match reference.layout {
                Some(layout) => [layout.border_rect, layout.padding_rect, layout.content_rect, layout.margin_rect],
                None => [reference.viewport; 4],
            };
            node.layout.rare_geometry.get_or_insert_with(Default::default).offset_reference =
                Some(Box::new(OffsetReference { border: relative(boxes[0]), padding: relative(boxes[1]),
                    content: relative(boxes[2]), margin: relative(boxes[3]), style: reference.style.cloned() }));
        } else if let Some(rare) = node.layout.rare_geometry.as_mut() {
            rare.offset_reference = None;
        }
        let here = Block { layout: Some(&node.layout), style: Some(&node.style), viewport: viewport.viewport };
        let block = if node.style.is_inline_level() && matches!(node.style.box_.display, Display::Inline) { block } else { here };
        let positioned = if node.style.is_positioned() || node.style.has_transform() { here } else { positioned };
        for child in node.children.iter_mut() { walk(child, block, positioned, viewport); }
    }
    let initial = Block { layout: None, style: None, viewport };
    walk(root, initial, initial, initial);
}

/// The containing block of an `offset-path` box, recorded after layout:
/// its border, padding, content and margin boxes relative to the box's own
/// border box, and its style (`None` for the initial containing block),
/// whose `border-radius` and `corner-shape` shape a `<coord-box>` path.
#[derive(Clone, Debug)]
pub(crate) struct OffsetReference {
    pub(crate) border: Rect,
    pub(crate) padding: Rect,
    pub(crate) content: Rect,
    pub(crate) margin: Rect,
    pub(crate) style: Option<std::sync::Arc<ComputedStyle>>,
}

/// [`OffsetReference`] in the coordinates of a transform reference box.
pub(crate) struct OffsetReferenceBoxes<'a> {
    pub(crate) border: Rect,
    padding: Rect,
    content: Rect,
    margin: Rect,
    style: Option<&'a ComputedStyle>,
}

/// The containing block boxes for `node`'s offset path, in the coordinates
/// of `rect` (the node's transform reference box, possibly shifted by the
/// caller).
pub(crate) fn offset_reference_rect<'a>(node: &'a WebCore, rect: &Rect) -> Option<OffsetReferenceBoxes<'a>> {
    let reference = node.layout.rare_geometry.as_ref()?.offset_reference.as_deref()?;
    let source = transform_reference_rect(node);
    let border = node.layout.border_rect;
    let place = |relative: Rect| Rect::new(rect.x - source.x + border.x + relative.x,
        rect.y - source.y + border.y + relative.y, relative.w, relative.h);
    Some(OffsetReferenceBoxes { border: place(reference.border), padding: place(reference.padding),
        content: place(reference.content), margin: place(reference.margin), style: reference.style.as_deref() })
}

/// motion-1 `<coord-box>` alone: `inset(0 round <border-radius>)` of the
/// containing block's box, its corners shaped by the containing block's
/// `corner-shape` through the contour builder shared with paint and hit
/// testing (`types::corner_geometry::contour`). The path runs clockwise from
/// where the top-left corner meets the top edge, as an `inset()` does
/// (WPT `corner-shape-offset-path-coord-box-001/002`).
fn coord_box_path(boxes: &OffsetReferenceBoxes<'_>, which: CoordBox, ctx: &TransformCtx) -> Option<tiny_skia::Path> {
    let rect = match which {
        CoordBox::Content => boxes.content,
        CoordBox::Padding => boxes.padding,
        CoordBox::Border => boxes.border,
        CoordBox::Margin => boxes.margin,
    };
    let (mut rx, mut ry, mut shapes) = ([0.0; 4], [0.0; 4], [1.0; 4]);
    if let Some(style) = boxes.style {
        // The containing block's own font resolves its `em` radii.
        let font_px = style.font_size_px(ctx.root_font_px, ctx.root_font_px);
        let b = &style.border;
        rx = [&b.border_top_left_radius, &b.border_top_right_radius,
            &b.border_bottom_right_radius, &b.border_bottom_left_radius]
            .map(|radius| radius.resolve(font_px, rect.w, ctx.root_font_px));
        ry = [&b.border_top_left_radius_y, &b.border_top_right_radius_y,
            &b.border_bottom_right_radius_y, &b.border_bottom_left_radius_y]
            .map(|radius| radius.resolve(font_px, rect.h, ctx.root_font_px));
        (rx, ry) = reduce_shape_box_radii(rect.w, rect.h, rx, ry);
        shapes = style.corner_shapes().unwrap_or(shapes);
    }
    let points = super::corner_geometry::contour((rect.x, rect.y, rect.w, rect.h), rx, ry, shapes, [0.0; 4]);
    if points.len() < 2 { return None; }
    // Start where the top-left corner ends on the top edge.
    let top = points.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let first = (0..points.len()).filter(|&i| points[i].1 - top < 1e-3)
        .min_by(|&a, &b| points[a].0.total_cmp(&points[b].0))?;
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(points[first].0, points[first].1);
    for step in 1..points.len() {
        let (x, y) = points[(first + step) % points.len()];
        builder.line_to(x, y);
    }
    builder.close();
    builder.finish()
}
