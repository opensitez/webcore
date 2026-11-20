//! css-borders-4 §7 `border-shape: none | [<basic-shape> <geometry-box>?]{1,2}`.
//!
//! Each `<basic-shape>` is parsed by the `clip-path` parser into a scratch
//! style (`ClipPath` plus its `round` radii and `path()` data), so the shape
//! grammar and its geometry (`ClipPath::inset_rect`, `polygon_outline`, ...)
//! are the ones `clip-path` already uses. Paint resolves the shapes against
//! the box with [`BorderShape::paths`] (`renderer::corner_paint`).

use crate::types::{ClipPathKind, ComputedStyle, Rect};
use std::sync::Arc;

/// The stroke of a single shape mitres every join: css-borders-4 §7
/// ("stroke mode") gives the stroke only a width, and SVG's default
/// `stroke-miterlimit` of 4 is contradicted by WPT
/// `border-shape-polygon-miter-limit` (its 19px bowtie mitres at a ratio of
/// 4.0003). Chrome 157, measured on bowtie polygons at 2-10px widths,
/// mitres every join up to a ratio of about 90.5 and bevels beyond at any
/// width: that is Skia's "nearly 180°" rule (`1 + dot < 1/4096`, so ratio
/// > sqrt(8192)), which tiny-skia's stroker shares, not a miter limit. A
/// limit of 1000 therefore leaves that rule as the only bevel, as in
/// Chrome; the cusps where `border-shape-shape-arc-miter-limit`'s true arcs
/// meet (ratio about 112) bevel by it.
pub(crate) const STROKE_MITER_LIMIT: f32 = 1000.0;

/// `<geometry-box>` plus css-borders-4's `half-border-box`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ShapeBox {
    Margin,
    Border,
    HalfBorder,
    Padding,
    Content,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BorderShapePart {
    /// A style holding only the parsed `clip-path` for this shape.
    shape: Box<ComputedStyle>,
    reference: Option<ShapeBox>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BorderShape {
    parts: Vec<BorderShapePart>,
    source: Box<str>,
}

/// The box rectangles a shape can reference, in the caller's coordinates.
pub(crate) struct ShapeBoxes {
    pub margin: Rect,
    pub border: Rect,
    pub padding: Rect,
    pub content: Rect,
}

fn shape_box(token: &str) -> Option<ShapeBox> {
    Some(match token.to_ascii_lowercase().as_str() {
        "margin-box" => ShapeBox::Margin,
        "border-box" | "stroke-box" | "view-box" => ShapeBox::Border,
        "half-border-box" => ShapeBox::HalfBorder,
        "padding-box" => ShapeBox::Padding,
        "content-box" | "fill-box" => ShapeBox::Content,
        _ => return None,
    })
}

pub(crate) fn parse(value: &str) -> Option<Option<BorderShape>> {
    let value = value.trim();
    if super::syntax::keyword_eq(value, "none") {
        return Some(None);
    }
    let mut parts: Vec<BorderShapePart> = Vec::new();
    for token in super::syntax::split_component_values(value) {
        if let Some(reference) = shape_box(token) {
            let last = parts.last_mut()?;
            if last.reference.replace(reference).is_some() {
                return None;
            }
            continue;
        }
        if !token.ends_with(')') || token.get(..4).is_some_and(|head| head.eq_ignore_ascii_case("url(")) {
            return None;
        }
        let mut shape = Box::new(ComputedStyle::default());
        super::apply_property(&mut shape, "clip-path", token);
        if shape.effects.clip_path.kind == ClipPathKind::None || shape.effects.clip_path.kind == ClipPathKind::Box {
            return None;
        }
        parts.push(BorderShapePart { shape, reference: None });
    }
    if parts.is_empty() || parts.len() > 2 {
        return None;
    }
    Some(Some(BorderShape { parts, source: value.into() }))
}

pub(crate) fn valid(value: &str) -> bool {
    parse(value).is_some()
}

pub(crate) fn apply(style: &mut ComputedStyle, value: &str) {
    let Some(shape) = parse(value) else { return };
    if shape.is_some() || style.rare.as_ref().is_some_and(|rare| rare.border_shape.is_some()) {
        style.rare_mut().border_shape = shape.map(Arc::new);
    }
}

pub(crate) fn copy(dst: &mut ComputedStyle, src: &ComputedStyle) {
    let shape = src.rare.as_ref().and_then(|rare| rare.border_shape.clone());
    if shape.is_some() || dst.rare.as_ref().is_some_and(|rare| rare.border_shape.is_some()) {
        dst.rare_mut().border_shape = shape;
    }
}

pub(crate) fn computed_css(style: &ComputedStyle) -> String {
    style.rare.as_ref().and_then(|rare| rare.border_shape.as_ref())
        .map_or_else(|| "none".to_string(), |shape| shape.source.to_string())
}

fn ellipse(builder: &mut tiny_skia::PathBuilder, rect: Rect) {
    if let Some(oval) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) {
        builder.push_oval(oval);
    }
}

impl BorderShape {
    /// One shape strokes its path; two fill the area between them.
    pub(crate) fn is_single(&self) -> bool {
        self.parts.len() == 1
    }

    /// The shapes' paths: the single shape against `half-border-box` by
    /// default; an outer one against the border box and an inner one against
    /// the padding box (css-borders-4 §7.3).
    pub(crate) fn paths(&self, boxes: &ShapeBoxes, font_px: f32, root_font_px: f32) -> Vec<tiny_skia::Path> {
        let half = Rect::new((boxes.border.x + boxes.padding.x) * 0.5, (boxes.border.y + boxes.padding.y) * 0.5,
            (boxes.border.w + boxes.padding.w) * 0.5, (boxes.border.h + boxes.padding.h) * 0.5);
        self.parts.iter().enumerate().filter_map(|(index, part)| {
            let default = match (self.parts.len(), index) {
                (1, _) => ShapeBox::HalfBorder,
                (_, 0) => ShapeBox::Border,
                _ => ShapeBox::Padding,
            };
            let reference = match part.reference.unwrap_or(default) {
                ShapeBox::Margin => boxes.margin,
                ShapeBox::Border => boxes.border,
                ShapeBox::HalfBorder => half,
                ShapeBox::Padding => boxes.padding,
                ShapeBox::Content => boxes.content,
            };
            shape_path(&part.shape, reference, font_px, root_font_px, 0.0)
        }).collect()
    }

    /// The outer (first) shape grown by `grow` along its normals (negative
    /// shrinks): the edge a shadow spread, an outline or the inside of a
    /// single shape's stroke follows. Corners stay mitred, like the stroke.
    pub(crate) fn outer_path(&self, boxes: &ShapeBoxes, font_px: f32, root_font_px: f32, grow: f32)
        -> Option<tiny_skia::Path>
    {
        self.part_path(0, boxes, font_px, root_font_px, grow)
    }

    /// Shape `index` grown by `grow` as a rounded rectangle (its box and
    /// its x and y radii, top-left first) when it is one: a circle, an
    /// ellipse or an `inset()`. Such a shape paints its shadow as the
    /// rounded box's own shadow, so a `border-shape` circle and a
    /// `border-radius: 50%` box cast the same pixels (WPT
    /// `border-shape-shadow-circle`, `-ellipse`, `-transparent`).
    pub(crate) fn part_rounded_rect(&self, index: usize, boxes: &ShapeBoxes, font_px: f32, root_font_px: f32,
        grow: f32) -> Option<(Rect, [f32; 4], [f32; 4])>
    {
        let part = self.parts.get(index)?;
        let reference = self.reference_box(index, boxes)?;
        let clip = &part.shape.effects.clip_path;
        let grown = |rect: Rect| Rect::new(rect.x - grow, rect.y - grow, rect.w + 2.0 * grow, rect.h + 2.0 * grow);
        let (rect, rx, ry) = match clip.kind {
            ClipPathKind::Circle | ClipPathKind::Ellipse => {
                let rect = grown(if clip.kind == ClipPathKind::Circle {
                    clip.circle_rect(reference, font_px, root_font_px)
                } else {
                    clip.ellipse_rect(reference, font_px, root_font_px)
                });
                (rect, [rect.w * 0.5; 4], [rect.h * 0.5; 4])
            }
            ClipPathKind::Inset => {
                let rect = clip.inset_rect(reference, font_px, root_font_px);
                let (rx, ry) = clip.inset_round_radii(&part.shape, rect, reference, font_px, root_font_px);
                let (rx, ry) = crate::types::reduce_shape_box_radii(rect.w, rect.h, rx, ry);
                // A rounded corner's offset curve is the radius grown by the
                // offset; a square corner stays square, as `contour` does.
                let offset = |r: [f32; 4]| r.map(|r| if r > 0.0 { (r + grow).max(0.0) } else { 0.0 });
                (grown(rect), offset(rx), offset(ry))
            }
            _ => return None,
        };
        (rect.w > 0.0 && rect.h > 0.0).then_some((rect, rx, ry))
    }

    fn reference_box(&self, index: usize, boxes: &ShapeBoxes) -> Option<Rect> {
        let part = self.parts.get(index)?;
        let default = match (self.parts.len(), index) {
            (1, _) => ShapeBox::HalfBorder,
            (_, 0) => ShapeBox::Border,
            _ => ShapeBox::Padding,
        };
        let half = Rect::new((boxes.border.x + boxes.padding.x) * 0.5, (boxes.border.y + boxes.padding.y) * 0.5,
            (boxes.border.w + boxes.padding.w) * 0.5, (boxes.border.h + boxes.padding.h) * 0.5);
        Some(match part.reference.unwrap_or(default) {
            ShapeBox::Margin => boxes.margin,
            ShapeBox::Border => boxes.border,
            ShapeBox::HalfBorder => half,
            ShapeBox::Padding => boxes.padding,
            ShapeBox::Content => boxes.content,
        })
    }

    /// Shape `index` (0 outer, 1 inner) grown by `grow`, as [`Self::outer_path`].
    pub(crate) fn part_path(&self, index: usize, boxes: &ShapeBoxes, font_px: f32, root_font_px: f32, grow: f32)
        -> Option<tiny_skia::Path>
    {
        let part = self.parts.get(index)?;
        shape_path(&part.shape, self.reference_box(index, boxes)?, font_px, root_font_px, grow)
    }
}

/// `points` (a closed polygon) with every edge moved `grow` outward and
/// adjacent edges meeting at their mitre.
fn offset_polygon(points: &[(f32, f32)], grow: f32) -> Vec<(f32, f32)> {
    let n = points.len();
    if n < 3 || grow == 0.0 {
        return points.to_vec();
    }
    let area: f32 = (0..n).map(|i| {
        let (a, b) = (points[i], points[(i + 1) % n]);
        a.0 * b.1 - b.0 * a.1
    }).sum();
    // Outward is to the left of a clockwise (screen) edge's direction.
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let shifted = |i: usize| {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx.hypot(dy);
        if length <= 0.0 { return None; }
        let normal = (dy / length * sign * grow, -dx / length * sign * grow);
        Some(((a.0 + normal.0, a.1 + normal.1), (dx, dy)))
    };
    (0..n).filter_map(|i| {
        let previous = shifted((i + n - 1) % n)?;
        let current = shifted(i)?;
        let denominator = previous.1.0 * current.1.1 - previous.1.1 * current.1.0;
        if denominator.abs() < 1e-6 {
            return Some(current.0);
        }
        let offset = (current.0.0 - previous.0.0, current.0.1 - previous.0.1);
        let t = (offset.0 * current.1.1 - offset.1 * current.1.0) / denominator;
        Some((previous.0.0 + previous.1.0 * t, previous.0.1 + previous.1.1 * t))
    }).collect()
}

fn shape_path(style: &ComputedStyle, reference: Rect, font_px: f32, root_font_px: f32, grow: f32)
    -> Option<tiny_skia::Path>
{
    let grown = |rect: Rect| Rect::new(rect.x - grow, rect.y - grow, rect.w + 2.0 * grow, rect.h + 2.0 * grow);
    let clip = &style.effects.clip_path;
    let mut builder = tiny_skia::PathBuilder::new();
    match clip.kind {
        ClipPathKind::Inset => {
            let rect = clip.inset_rect(reference, font_px, root_font_px);
            let (rx, ry) = clip.inset_round_radii(style, rect, reference, font_px, root_font_px);
            let (rx, ry) = crate::types::reduce_shape_box_radii(rect.w, rect.h, rx, ry);
            let points = crate::types::corner_geometry::contour((rect.x, rect.y, rect.w, rect.h), rx, ry,
                [1.0; 4], [-grow; 4]);
            push_polygon(&mut builder, &points);
        }
        ClipPathKind::Circle => ellipse(&mut builder, grown(clip.circle_rect(reference, font_px, root_font_px))),
        ClipPathKind::Ellipse => ellipse(&mut builder, grown(clip.ellipse_rect(reference, font_px, root_font_px))),
        // `shape()` keeps its curves (true arcs, Béziers), so the stroke
        // joins where the curves meet; it grows like a `path()`.
        ClipPathKind::Polygon if !clip.shape.is_empty() => {
            let path = crate::types::css_types_extra::shape_path(&clip.shape, reference, font_px, root_font_px)?;
            return if grow == 0.0 { Some(path) } else { stroke_edge(&path, 2.0 * grow.abs(), grow < 0.0) };
        }
        ClipPathKind::Polygon => push_polygon(&mut builder,
            &offset_polygon(&clip.polygon_outline(reference, font_px, root_font_px), grow)),
        ClipPathKind::Path => {
            let (path, _) = style.rare.as_ref()?.clip_path_data.as_ref()?;
            let path = path.as_ref().clone().transform(tiny_skia::Transform::from_translate(reference.x, reference.y))?;
            // A general path grows by its stroke's outer (or inner) edge.
            return if grow == 0.0 { Some(path) } else { stroke_edge(&path, 2.0 * grow.abs(), grow < 0.0) };
        }
        ClipPathKind::None | ClipPathKind::Box => {
            let rect = grown(reference);
            push_polygon(&mut builder, &[(rect.x, rect.y), (rect.right(), rect.y), (rect.right(), rect.bottom()),
                (rect.x, rect.bottom())]);
        }
    }
    // A shape that collapses to no area (`circle(0%)`, an inset past the
    // middle) is no shape at all.
    builder.finish().filter(|path| path.bounds().width() > 0.0 && path.bounds().height() > 0.0)
}

fn push_polygon(builder: &mut tiny_skia::PathBuilder, points: &[(f32, f32)]) {
    let Some((&(x, y), rest)) = points.split_first() else { return };
    builder.move_to(x, y);
    for &(x, y) in rest {
        builder.line_to(x, y);
    }
    builder.close();
}

/// One edge of `path`'s stroke of `width`: the stroker emits an outer and
/// an inner contour for a closed path; `inner` picks the smallest, otherwise
/// the largest. The outer one is the union of the shape and its stroke, so
/// it fills once (a translucent shadow does not double up where they
/// overlap); the inner one is the shape shrunk by half the width.
pub(crate) fn stroke_edge(path: &tiny_skia::Path, width: f32, inner: bool) -> Option<tiny_skia::Path> {
    let stroke = (width > 0.0).then(|| path.stroke(&tiny_skia::Stroke { width, miter_limit: STROKE_MITER_LIMIT,
        line_join: tiny_skia::LineJoin::Miter, ..Default::default() }, 1.0)).flatten();
    let Some(stroke) = stroke else { return Some(path.clone()) };
    let mut contours: Vec<tiny_skia::PathBuilder> = Vec::new();
    for segment in stroke.segments() {
        use tiny_skia::PathSegment;
        match segment {
            PathSegment::MoveTo(p) => {
                let mut builder = tiny_skia::PathBuilder::new();
                builder.move_to(p.x, p.y);
                contours.push(builder);
            }
            PathSegment::LineTo(p) => { contours.last_mut()?.line_to(p.x, p.y); }
            PathSegment::QuadTo(a, p) => { contours.last_mut()?.quad_to(a.x, a.y, p.x, p.y); }
            PathSegment::CubicTo(a, b, p) => { contours.last_mut()?.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y); }
            PathSegment::Close => { contours.last_mut()?.close(); }
        }
    }
    let area = |path: &tiny_skia::Path| path.bounds().width() * path.bounds().height();
    let contours: Vec<tiny_skia::Path> = contours.into_iter().filter_map(tiny_skia::PathBuilder::finish).collect();
    if inner && contours.len() < 2 {
        // A stroke that covers the whole shape leaves no inside.
        return None;
    }
    if inner {
        contours.into_iter().min_by(|a, b| area(a).total_cmp(&area(b)))
    } else {
        contours.into_iter().max_by(|a, b| area(a).total_cmp(&area(b)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_shape_parses_one_or_two_shapes_with_boxes() {
        assert!(valid("circle()"));
        assert!(valid("polygon(50% 0, 100% 50%, 50% 100%, 0 50%) circle(20%)"));
        assert!(valid("inset(0px) border-box"));
        assert!(valid("none"));
        assert!(!valid("border-box"));
        assert!(!valid("circle() circle() circle()"));
        assert!(!valid("url(#a)"));
        let shape = parse("circle(50%) border-box").unwrap().unwrap();
        let boxes = ShapeBoxes { margin: Rect::new(0.0, 0.0, 100.0, 100.0), border: Rect::new(0.0, 0.0, 100.0, 100.0),
            padding: Rect::new(10.0, 10.0, 80.0, 80.0), content: Rect::new(10.0, 10.0, 80.0, 80.0) };
        let paths = shape.paths(&boxes, 16.0, 16.0);
        assert_eq!(paths.len(), 1);
        let bounds = paths[0].bounds();
        assert!((bounds.width() - 100.0).abs() < 0.5, "{bounds:?}");
    }
}
