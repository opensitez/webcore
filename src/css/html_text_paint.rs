//! Solid HTML glyph paint used values, independent of compatibility text paint.

use super::fill_stroke::{self, Declaration, JoinFallback, JoinShape, LineCap,
    PaintColor, PaintOpacity, PaintSource, StrokeAlign};
use super::properties::PropertyId;
use crate::types::{CalcNode, Color, ComputedStyle, CssLength};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug)]
pub(crate) struct HtmlTextPaintContext {
    /// CSS pixels; None means that a percentage basis is not available yet.
    pub viewport: Option<[f32; 2]>,
    pub font_px: f32,
    pub root_font_px: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PaintChannel<T> {
    Untouched,
    ResolvedSolid(T),
    RequiresGeneralPaint(GeneralPaintReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GeneralPaintReason {
    MissingComputedValue(PropertyId),
    InvalidList(PropertyId),
    UrlImage { layer: usize },
    GeneratedImage { layer: usize },
    ChildPaint { layer: usize },
    UncomputedLength(PropertyId),
    MissingViewport,
    InvalidViewport,
    InvalidLength(PropertyId),
    UncomputedOpacity(PropertyId),
    InvalidOpacity(PropertyId),
    StrokeAlignment(StrokeAlign),
    ArcsJoin,
    CropRoundJoin,
    MiterRoundJoin,
    InvalidMiterLimit,
    DashCorner,
    DashJustification,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SolidFill {
    pub color: Color,
    /// Not multiplied into color: applies to the complete channel operation.
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SolidStrokeGeometry {
    pub line_cap: LineCap,
    pub line_join: SolidLineJoin,
    pub miter_limit: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SolidLineJoin { Miter, MiterClip, Bevel }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SolidStrokeLayer {
    pub color: Color,
    pub width: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct SolidStroke<'a> {
    pub opacity: f32,
    pub geometry: SolidStrokeGeometry,
    pub dash: Option<SolidDash>,
    images: &'a [PaintSource],
    colors: &'a [PaintColor],
    widths: &'a [CssLength],
    layer_count: usize,
    current_color: Color,
    context: HtmlTextPaintContext,
    percentage_basis: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct SolidDash {
    pub intervals: Vec<f32>,
    pub offset: f32,
}

impl SolidStroke<'_> {
    pub(crate) fn layer_count(&self) -> usize { self.layer_count }

    /// Topmost first. Lists are borrowed and widths were validated at admission.
    pub(crate) fn layers(&self) -> impl ExactSizeIterator<Item = SolidStrokeLayer> + '_ {
        (0..self.layer_count).map(move |index| {
            let (_, color) = fill_stroke::stroke_layer(self.images, self.colors, index)
                .expect("admitted stroke layer index");
            SolidStrokeLayer {
                color: color.resolve(self.current_color),
                width: resolve_width(&self.widths[index % self.widths.len()],
                    self.context, self.percentage_basis).expect("admitted computed stroke width"),
            }
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct HtmlTextPaint<'a> {
    pub fill: PaintChannel<SolidFill>,
    pub stroke: PaintChannel<SolidStroke<'a>>,
}

/// Untouched channels neither consult initial declarations nor allocate storage.
pub(crate) fn resolve(style: &ComputedStyle, context: HtmlTextPaintContext) -> HtmlTextPaint<'_> {
    let fill = if style.uses_unprefixed_fill() { channel(resolve_fill(style, context)) }
        else { PaintChannel::Untouched };
    let stroke = if style.uses_unprefixed_stroke() { channel(resolve_stroke(style, context)) }
        else { PaintChannel::Untouched };
    HtmlTextPaint { fill, stroke }
}

fn channel<T>(value: Result<T, GeneralPaintReason>) -> PaintChannel<T> {
    match value {
        Ok(value) => PaintChannel::ResolvedSolid(value),
        Err(reason) => PaintChannel::RequiresGeneralPaint(reason),
    }
}

fn value(style: &ComputedStyle, id: PropertyId) -> Result<&Declaration, GeneralPaintReason> {
    match fill_stroke::value(style, id) {
        Some(Cow::Borrowed(value)) => Ok(value),
        _ => Err(GeneralPaintReason::MissingComputedValue(id)),
    }
}

fn colors(style: &ComputedStyle, id: PropertyId) -> Result<&[PaintColor], GeneralPaintReason> {
    match value(style, id)? {
        Declaration::Colors(_, values) if !values.is_empty() => Ok(values),
        _ => Err(GeneralPaintReason::InvalidList(id)),
    }
}

fn images(style: &ComputedStyle, id: PropertyId) -> Result<&[PaintSource], GeneralPaintReason> {
    let Declaration::Images(_, values) = value(style, id)? else {
        return Err(GeneralPaintReason::InvalidList(id));
    };
    if values.is_empty() { return Err(GeneralPaintReason::InvalidList(id)); }
    for (layer, image) in values.iter().enumerate() {
        let reason = match image {
            PaintSource::None => continue,
            PaintSource::Url(_) => GeneralPaintReason::UrlImage { layer },
            PaintSource::Image(_) => GeneralPaintReason::GeneratedImage { layer },
            PaintSource::LastChild | PaintSource::Child(_) => GeneralPaintReason::ChildPaint { layer },
        };
        return Err(reason);
    }
    Ok(values)
}

/// Channel modifier independent of source selection. Unresolved calculations
/// remain explicit errors; callers must not substitute zero or initial opacity.
pub(crate) fn opacity(style: &ComputedStyle, id: PropertyId, context: HtmlTextPaintContext)
    -> Result<f32, GeneralPaintReason> {
    let number = match value(style, id)? {
        Declaration::Opacity(_, PaintOpacity::Number(number)) => *number as f64,
        Declaration::Opacity(_, PaintOpacity::Calculation(node, percentage)) => {
            if !computed_math(node) { return Err(GeneralPaintReason::UncomputedOpacity(id)); }
            // All contextual leaves have already been computed. Percent opacity
            // uses 100, independently of the stroke-width viewport percentage.
            let number = node.resolve_font_query_vp_wide(context.font_px, 100.0,
                context.root_font_px, 0.0, 0.0, Default::default(), &Default::default());
            if *percentage { number / 100.0 } else { number }
        }
        _ => return Err(GeneralPaintReason::MissingComputedValue(id)),
    };
    if !number.is_finite() { return Err(GeneralPaintReason::InvalidOpacity(id)); }
    Ok(number.clamp(0.0, 1.0) as f32)
}

fn resolve_fill(style: &ComputedStyle, context: HtmlTextPaintContext) -> Result<SolidFill, GeneralPaintReason> {
    images(style, PropertyId::FillImage)?;
    let colors = colors(style, PropertyId::FillColor)?;
    if colors.len() != 1 { return Err(GeneralPaintReason::InvalidList(PropertyId::FillColor)); }
    // Fill-rule does not alter font-defined glyph interiors. Fragmentation
    // areas affect resource positioning, not uniform solid paint.
    Ok(SolidFill { color: colors[0].resolve(style.text.color),
        opacity: opacity(style, PropertyId::FillOpacity, context)? })
}

fn resolve_stroke(style: &ComputedStyle, context: HtmlTextPaintContext)
    -> Result<SolidStroke<'_>, GeneralPaintReason> {
    let images = images(style, PropertyId::StrokeImage)?;
    let colors = colors(style, PropertyId::StrokeColor)?;
    let Declaration::StrokeWidths(widths) = value(style, PropertyId::StrokeWidth)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeWidth));
    };
    if widths.is_empty() { return Err(GeneralPaintReason::InvalidList(PropertyId::StrokeWidth)); }
    let layer_count = images.len().max(colors.len());
    // Width lists cycle from the front and never create additional paint layers.
    let used_widths = &widths[..widths.len().min(layer_count)];
    let needs_percentage = used_widths.iter().any(CssLength::has_percentage);
    let percentage_basis = if needs_percentage {
        let [width, height] = context.viewport.ok_or(GeneralPaintReason::MissingViewport)?;
        fill_stroke::scaled_viewport_size(width, height)
            .ok_or(GeneralPaintReason::InvalidViewport)?
    } else { 0.0 };
    for width in used_widths { resolve_width(width, context, percentage_basis)?; }
    Ok(SolidStroke { opacity: opacity(style, PropertyId::StrokeOpacity, context)?,
        geometry: geometry(style)?, dash: resolve_dash(style, context)?,
        images, colors, widths: used_widths, layer_count, current_color: style.text.color, context, percentage_basis })
}

fn geometry(style: &ComputedStyle) -> Result<SolidStrokeGeometry, GeneralPaintReason> {
    let Declaration::StrokeAlign(align) = value(style, PropertyId::StrokeAlign)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeAlign));
    };
    if *align != StrokeAlign::Center { return Err(GeneralPaintReason::StrokeAlignment(*align)); }
    if !matches!(value(style, PropertyId::StrokeDashCorner)?, Declaration::DashCorner(None)) {
        return Err(GeneralPaintReason::DashCorner);
    }
    if !matches!(value(style, PropertyId::StrokeDashJustify)?,
        Declaration::DashJustify(fill_stroke::DashJustify::None)) {
        return Err(GeneralPaintReason::DashJustification);
    }
    let Declaration::LineCap(cap) = value(style, PropertyId::StrokeLinecap)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeLinecap));
    };
    let line_cap = *cap;
    let Declaration::MiterLimit(limit) = value(style, PropertyId::StrokeMiterlimit)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeMiterlimit));
    };
    if !limit.is_finite() || *limit < 1.0 { return Err(GeneralPaintReason::InvalidMiterLimit); }
    let Declaration::LineJoin(join) = value(style, PropertyId::StrokeLinejoin)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeLinejoin));
    };
    let shape = join.shape.unwrap_or(JoinShape::Crop);
    let fallback = join.fallback.unwrap_or(JoinFallback::Fallback);
    let line_join = match (shape, fallback) {
        // Property prose clips along the diagonal, not at segment endpoints.
        (JoinShape::Crop, JoinFallback::Bevel) => SolidLineJoin::MiterClip,
        (JoinShape::Miter, JoinFallback::Bevel) => SolidLineJoin::MiterClip,
        // Follow the stroke-shape algorithm's legacy endpoint-bevel fallback.
        // The property's prose instead describes crop+bevel (clipping at 1);
        // that ambiguity must not suppress the default miter stroke channel.
        (JoinShape::Miter, JoinFallback::Fallback) => SolidLineJoin::Miter,
        (JoinShape::Crop, JoinFallback::Fallback) => SolidLineJoin::Bevel,
        (JoinShape::Crop, JoinFallback::Round) => return Err(GeneralPaintReason::CropRoundJoin),
        (JoinShape::Miter, JoinFallback::Round) => return Err(GeneralPaintReason::MiterRoundJoin),
        (JoinShape::Arcs, _) => return Err(GeneralPaintReason::ArcsJoin),
    };
    Ok(SolidStrokeGeometry { line_cap, line_join,
        miter_limit: if shape == JoinShape::Crop { 1.0 } else { *limit } })
}

fn resolve_dash(style: &ComputedStyle, context: HtmlTextPaintContext)
    -> Result<Option<SolidDash>, GeneralPaintReason> {
    let Declaration::DashArray(values) = value(style, PropertyId::StrokeDasharray)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeDasharray));
    };
    // An unused offset cannot make a continuous stroke depend on a viewport.
    if values.is_empty() { return Ok(None); }
    let Declaration::DashOffset(offset) = value(style, PropertyId::StrokeDashoffset)? else {
        return Err(GeneralPaintReason::MissingComputedValue(PropertyId::StrokeDashoffset));
    };
    let percentage = values.iter().any(CssLength::has_percentage);
    let basis = if percentage {
        let [width, height] = context.viewport.ok_or(GeneralPaintReason::MissingViewport)?;
        fill_stroke::scaled_viewport_size(width, height).ok_or(GeneralPaintReason::InvalidViewport)?
    } else { 0.0 };
    let mut intervals = values.iter().map(|value|
        resolve_distance(value, context, basis, PropertyId::StrokeDasharray)
            .map(|value| value.max(0.0))).collect::<Result<Vec<_>, _>>()?;
    if intervals.iter().all(|value| *value == 0.0) { return Ok(None); }
    if intervals.len() % 2 != 0 { intervals.extend_from_within(..); }
    if !intervals.iter().sum::<f32>().is_finite() {
        return Err(GeneralPaintReason::InvalidLength(PropertyId::StrokeDasharray));
    }
    let offset_basis = if offset.has_percentage() && !percentage {
        let [width, height] = context.viewport.ok_or(GeneralPaintReason::MissingViewport)?;
        fill_stroke::scaled_viewport_size(width, height).ok_or(GeneralPaintReason::InvalidViewport)?
    } else { basis };
    Ok(Some(SolidDash { intervals,
        offset: resolve_distance(offset, context, offset_basis, PropertyId::StrokeDashoffset)? }))
}

fn computed_length(value: &CssLength) -> bool {
    match value {
        CssLength::Zero | CssLength::Px(_) | CssLength::Percent(_) => true,
        CssLength::Calc(values) => values[2..].iter().all(|value| *value == 0.0),
        CssLength::CalcExpr(node) => computed_math(node),
        CssLength::Min(values) | CssLength::Max(values) => !values.is_empty()
            && values.iter().all(computed_length),
        CssLength::Clamp(values) => values.iter().all(computed_length),
        _ => false,
    }
}

fn computed_math(node: &CalcNode) -> bool {
    match node {
        CalcNode::Value(value) => computed_length(value),
        CalcNode::Scalar(_, _) => true,
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
            | CalcNode::Quotient(a, b) => computed_math(a) && computed_math(b),
        CalcNode::Mul(node, _) | CalcNode::Div(node, _) => computed_math(node),
        CalcNode::Function(_, args) => args.iter().all(computed_math),
    }
}

fn resolve_width(value: &CssLength, context: HtmlTextPaintContext, basis: f32)
    -> Result<f32, GeneralPaintReason> {
    // Negative mathematical results are clamped to the property's used range.
    resolve_distance(value, context, basis, PropertyId::StrokeWidth).map(|value| value.max(0.0))
}

fn resolve_distance(value: &CssLength, context: HtmlTextPaintContext, basis: f32,
    id: PropertyId) -> Result<f32, GeneralPaintReason> {
    if !computed_length(value) {
        return Err(GeneralPaintReason::UncomputedLength(id));
    }
    let used = value.resolve(context.font_px, basis, context.root_font_px);
    if !used.is_finite() { return Err(GeneralPaintReason::InvalidLength(id)); }
    Ok(used)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> HtmlTextPaintContext {
        HtmlTextPaintContext { viewport: Some([800.0, 200.0]), font_px: 20.0, root_font_px: 16.0 }
    }

    #[test]
    fn html_text_paint_dash_patterns_preserve_css_lists_and_signed_offsets() {
        for (source, expected) in [("3px", vec![3.0, 3.0]),
            ("2px 3px 4px", vec![2.0, 3.0, 4.0, 2.0, 3.0, 4.0]),
            ("0 5px", vec![0.0, 5.0])] {
            let style = style(&[("stroke-color", "red"), ("stroke-dasharray", source),
                ("stroke-dashoffset", "-7px")]);
            let used = stroke(&style);
            let dash = used.dash.unwrap();
            assert_eq!(dash.intervals, expected);
            assert_eq!(dash.offset, -7.0);
            let Declaration::DashArray(specified) = value(&style, PropertyId::StrokeDasharray).unwrap()
                else { panic!("typed pattern"); };
            assert_eq!(specified.len(), source.split_whitespace().count());
        }
    }

    #[test]
    fn html_text_paint_dash_percentages_and_unused_offsets_use_exact_context() {
        let style = style(&[("stroke-color", "red"), ("stroke-dasharray", "2% 3px"),
            ("stroke-dashoffset", "-1%")]);
        let dash = stroke(&style).dash.unwrap();
        assert_eq!(dash.intervals, [8.0, 3.0]);
        assert_eq!(dash.offset, -4.0);
        assert!(matches!(resolve(&style, HtmlTextPaintContext { viewport: None, ..context() }).stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::MissingViewport)));
        for pattern in ["none", "0 0 0"] {
            let style = self::style(&[("stroke-color", "red"), ("stroke-dasharray", pattern),
                ("stroke-dashoffset", "2%")]);
            let PaintChannel::ResolvedSolid(stroke) = resolve(&style,
                HtmlTextPaintContext { viewport: None, ..context() }).stroke else {
                panic!("unused offset must not require a viewport");
            };
            assert!(stroke.dash.is_none());
        }
    }

    #[test]
    fn html_text_paint_dash_context_is_not_guessed_and_negative_math_clamps() {
        let mut style = style(&[("stroke-color", "red"),
            ("stroke-dasharray", "calc(1em - 30px) 2ch"), ("stroke-dashoffset", "-1em")]);
        assert!(matches!(resolve(&style, context()).stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::UncomputedLength(PropertyId::StrokeDasharray))));
        let fonts = crate::types::FontRelativeMetrics {
            current: crate::types::FontRelativeRatios { ch: Some(0.5), ..Default::default() },
            root: Default::default(),
            ..Default::default()
        };
        fill_stroke::finalize_with_context(&mut style, &fill_stroke::PaintLengthContext {
            font_px: 20.0, root_font_px: 16.0, viewport: [800.0, 200.0],
            query: Default::default(), fonts: &fonts, axes: crate::types::ViewportAxes::Horizontal,
        }).unwrap();
        let dash = stroke(&style).dash.unwrap();
        assert_eq!(dash.intervals[0], 0.0);
        assert_eq!(dash.intervals[1], 20.0);
        assert_eq!(dash.offset, -20.0);
    }

    fn style(declarations: &[(&str, &str)]) -> ComputedStyle {
        let mut style = ComputedStyle::default();
        style.text.color = Color::rgb(12, 34, 56);
        for &(name, value) in declarations { super::super::apply_property(&mut style, name, value); }
        style
    }

    fn stroke(style: &ComputedStyle) -> SolidStroke<'_> {
        match resolve(style, context()).stroke {
            PaintChannel::ResolvedSolid(value) => value,
            other => panic!("expected solid stroke: {other:?}"),
        }
    }

    #[test]
    fn html_text_paint_untouched_channels_do_not_allocate_or_select_compatibility() {
        for declarations in [vec![], vec![("-webkit-text-stroke", "5px red"),
            ("-webkit-text-fill-color", "blue")], vec![("stroke-width", "8px"),
            ("fill-opacity", ".2"), ("stroke-linejoin", "arcs round")]] {
            let style = style(&declarations);
            let storage = style.rare().fill_stroke.as_ref().map(std::sync::Arc::as_ptr);
            for _ in 0..4 {
                let paint = resolve(&style, HtmlTextPaintContext {
                    viewport: None, font_px: f32::NAN, root_font_px: f32::NAN,
                });
                assert!(matches!(paint.fill, PaintChannel::Untouched));
                assert!(matches!(paint.stroke, PaintChannel::Untouched));
                assert_eq!(storage, style.rare().fill_stroke.as_ref().map(std::sync::Arc::as_ptr));
            }
        }
        let plain = ComputedStyle::default();
        let _ = resolve(&plain, context());
        assert!(plain.rare().fill_stroke.is_none());
    }

    #[test]
    fn html_text_paint_channels_are_independent_and_opacity_stays_separate() {
        let fill_style = style(&[("fill-color", "currentColor"), ("fill-opacity", "25%"),
            ("-webkit-text-fill-color", "red"), ("fill-rule", "evenodd")]);
        let paint = resolve(&fill_style, context());
        let PaintChannel::ResolvedSolid(fill) = paint.fill else { panic!("solid fill"); };
        assert_eq!(fill.color, fill_style.text.color);
        assert_eq!(fill.color.a, 255);
        assert_eq!(fill.opacity, 0.25);
        assert!(matches!(paint.stroke, PaintChannel::Untouched));
        let stroke_style = style(&[("stroke-image", "none"), ("stroke-opacity", ".5"),
            ("-webkit-text-stroke", "7px red")]);
        let paint = resolve(&stroke_style, context());
        assert!(matches!(paint.fill, PaintChannel::Untouched));
        let PaintChannel::ResolvedSolid(stroke) = paint.stroke else { panic!("solid stroke"); };
        assert_eq!(stroke.opacity, 0.5);
        assert_eq!(stroke.layers().next().unwrap(), SolidStrokeLayer {
            color: Color::TRANSPARENT, width: 1.0,
        });
    }

    #[test]
    fn html_text_paint_stroke_lists_end_align_and_widths_only_cycle() {
        let style = style(&[("stroke-color", "red, currentColor"),
            ("stroke-image", "none, none, none, none, none"), ("stroke-width", "2px, 10%")]);
        let stroke = stroke(&style);
        assert_eq!(stroke.layer_count(), 5);
        let layers: Vec<_> = stroke.layers().collect();
        assert_eq!(layers.iter().map(|l| l.width).collect::<Vec<_>>(), [2.0, 40.0, 2.0, 40.0, 2.0]);
        assert_eq!(layers.iter().map(|l| l.color).collect::<Vec<_>>(),
            [Color::TRANSPARENT, Color::TRANSPARENT, Color::TRANSPARENT,
                Color::rgb(255, 0, 0), style.text.color]);
        let style = self::style(&[("stroke-color", "red, blue, green"),
            ("stroke-image", "none"), ("stroke-width", "1px, 2px, 3px, 4px, 5px")]);
        let stroke = self::stroke(&style);
        assert_eq!(stroke.layer_count(), 3);
        assert_eq!(stroke.layers().map(|l| l.width).collect::<Vec<_>>(), [1.0, 2.0, 3.0]);
        let Declaration::StrokeWidths(widths) = value(&style, PropertyId::StrokeWidth).unwrap() else { unreachable!() };
        assert_eq!(stroke.widths.as_ptr(), widths.as_ptr(), "used view borrows the computed list");
    }

    #[test]
    fn html_text_paint_width_percentage_basis_and_computed_math_are_context_strict() {
        let computed = style(&[("stroke-color", "currentColor"),
            ("stroke-width", "calc(10% + 2px), min(8px, 5%), clamp(1px, 2%, 12px)")]);
        assert_eq!(stroke(&computed).layers().map(|l| l.width).collect::<Vec<_>>(), [42.0]);
        let many = style(&[("stroke-color", "red, blue, green"),
            ("stroke-width", "calc(10% + 2px), min(8px, 5%), clamp(1px, 2%, 12px)")]);
        assert_eq!(stroke(&many).layers().map(|l| l.width).collect::<Vec<_>>(), [42.0, 8.0, 8.0]);
        let mut missing = context();
        missing.viewport = None;
        assert!(matches!(resolve(&computed, missing).stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::MissingViewport)));
        missing.viewport = Some([f32::NAN, 200.0]);
        assert!(matches!(resolve(&computed, missing).stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::InvalidViewport)));
        let absolute = style(&[("stroke-color", "red"), ("stroke-width", "calc(2px + 3px)")]);
        missing.viewport = None;
        let PaintChannel::ResolvedSolid(absolute) = resolve(&absolute, missing).stroke else { panic!("context-free math"); };
        assert_eq!(absolute.layers().next().unwrap().width, 5.0);
        let uncomputed = style(&[("stroke-color", "red"), ("stroke-width", "calc(2px + 1em)")]);
        assert!(matches!(resolve(&uncomputed, context()).stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::UncomputedLength(PropertyId::StrokeWidth))));
        let mut finalized = uncomputed.clone();
        fill_stroke::finalize(&mut finalized, &|value| value.resolve(20.0, 0.0, 16.0));
        assert_eq!(stroke(&finalized).layers().next().unwrap().width, 22.0);
        let zero_viewport = HtmlTextPaintContext { viewport: Some([0.0, 200.0]), ..context() };
        let PaintChannel::ResolvedSolid(zero) = resolve(&computed, zero_viewport).stroke else { panic!("known zero viewport"); };
        assert_eq!(zero.layers().next().unwrap().width, 2.0);
    }

    #[test]
    fn html_text_paint_image_sources_never_fall_back_to_compatibility() {
        for (image, reason) in [
            ("url(paint.png)", GeneralPaintReason::UrlImage { layer: 0 }),
            ("linear-gradient(red, blue)", GeneralPaintReason::GeneratedImage { layer: 0 }),
            ("child", GeneralPaintReason::ChildPaint { layer: 0 }),
        ] {
            let style = style(&[("fill-image", image), ("stroke-image", image),
                ("-webkit-text-fill-color", "red"), ("-webkit-text-stroke", "9px blue")]);
            let paint = resolve(&style, context());
            assert!(matches!(paint.fill, PaintChannel::RequiresGeneralPaint(actual) if actual == reason), "{image}");
            assert!(matches!(paint.stroke, PaintChannel::RequiresGeneralPaint(actual) if actual == reason), "{image}");
        }
        let style = style(&[("fill-image", "none, none"), ("fill-color", "blue"),
            ("stroke-image", "none, url(stroke.png)")]);
        let paint = resolve(&style, context());
        assert!(matches!(paint.fill, PaintChannel::ResolvedSolid(_)));
        assert!(matches!(paint.stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::UrlImage { layer: 1 })));
    }

    #[test]
    fn html_text_paint_classic_geometry_maps_exact_backend_capabilities() {
        for (join, expected, limit) in [
            ("miter", SolidLineJoin::Miter, 7.0),
            ("miter fallback", SolidLineJoin::Miter, 7.0),
            ("crop", SolidLineJoin::Bevel, 1.0),
            ("crop fallback", SolidLineJoin::Bevel, 1.0),
            ("miter bevel", SolidLineJoin::MiterClip, 7.0),
            ("crop bevel", SolidLineJoin::MiterClip, 1.0),
        ] {
            let style = style(&[("stroke-color", "red"), ("stroke-linejoin", join),
                ("stroke-linecap", "square"), ("stroke-miterlimit", "7")]);
            let geometry = stroke(&style).geometry;
            assert_eq!(geometry.line_join, expected, "{join}");
            assert_eq!(geometry.miter_limit, limit, "{join}");
            assert_eq!(geometry.line_cap, LineCap::Square);
        }
    }

    #[test]
    fn html_text_paint_crop_bevel_is_not_an_endpoint_bevel_at_right_angles() {
        let style = style(&[("stroke-color", "red"), ("stroke-linejoin", "crop bevel")]);
        let geometry = stroke(&style).geometry;
        assert_eq!(geometry.line_join, SolidLineJoin::MiterClip);
        assert_eq!(geometry.miter_limit, 1.0);
        let mut path = tiny_skia::PathBuilder::new();
        path.move_to(0.0, 20.0);
        path.line_to(20.0, 20.0);
        path.line_to(20.0, 0.0);
        let path = path.finish().unwrap();
        let support = |join| {
            let outline = path.stroke(&tiny_skia::Stroke {
                width: 10.0, miter_limit: geometry.miter_limit, line_join: join,
                ..Default::default()
            }, 1.0).unwrap();
            outline.points().iter().map(|p| p.x + p.y).fold(f32::NEG_INFINITY, f32::max)
        };
        assert!((support(tiny_skia::LineJoin::Bevel) - 45.0).abs() < 0.002);
        assert!((support(tiny_skia::LineJoin::MiterClip)
            - (40.0 + 5.0 * 2.0_f32.sqrt())).abs() < 0.002);
    }

    #[test]
    fn html_text_paint_extended_geometry_has_named_rejections() {
        for (property, input, reason) in [
            ("stroke-linejoin", "arcs round", GeneralPaintReason::ArcsJoin),
            ("stroke-linejoin", "crop round", GeneralPaintReason::CropRoundJoin),
            ("stroke-linejoin", "round", GeneralPaintReason::CropRoundJoin),
            ("stroke-linejoin", "miter round", GeneralPaintReason::MiterRoundJoin),
            ("stroke-align", "inset", GeneralPaintReason::StrokeAlignment(StrokeAlign::Inset)),
            ("stroke-align", "outset", GeneralPaintReason::StrokeAlignment(StrokeAlign::Outset)),
            ("stroke-dash-corner", "2px", GeneralPaintReason::DashCorner),
            ("stroke-dash-justify", "stretch gaps", GeneralPaintReason::DashJustification),
        ] {
            let style = style(&[("stroke-color", "red"), (property, input)]);
            assert!(matches!(resolve(&style, context()).stroke,
                PaintChannel::RequiresGeneralPaint(actual) if actual == reason), "{property}: {input}");
        }
        let mut implicit = ComputedStyle::default();
        super::super::apply_property(&mut implicit, "stroke-color", "red");
        let default_stroke = stroke(&implicit);
        assert_eq!(default_stroke.geometry.line_join, SolidLineJoin::Miter);
        assert_eq!(default_stroke.geometry.miter_limit, 4.0);
        assert_eq!(default_stroke.layers().next().unwrap().width, 1.0);
    }

    #[test]
    fn html_text_paint_opacity_only_resolves_without_selecting_sources() {
        for (property, id, input, expected) in [
            ("fill-opacity", PropertyId::FillOpacity, ".25", 0.25),
            ("fill-opacity", PropertyId::FillOpacity, "75%", 0.75),
            ("stroke-opacity", PropertyId::StrokeOpacity, "calc(.2 + .3)", 0.5),
            ("stroke-opacity", PropertyId::StrokeOpacity, "calc(25% + 50%)", 0.75),
        ] {
            let style = style(&[("-webkit-text-fill-color", "red"),
                ("-webkit-text-stroke", "2px blue"), (property, input)]);
            assert!(!style.uses_unprefixed_fill());
            assert!(!style.uses_unprefixed_stroke());
            let paint = resolve(&style, context());
            assert!(matches!(paint.fill, PaintChannel::Untouched));
            assert!(matches!(paint.stroke, PaintChannel::Untouched));
            assert_eq!(opacity(&style, id, context()), Ok(expected));
            let other = if id == PropertyId::FillOpacity { PropertyId::StrokeOpacity }
                else { PropertyId::FillOpacity };
            assert_eq!(opacity(&style, other, context()), Ok(1.0));
        }
        let style = style(&[("fill-opacity", "calc(1vw / 1px)")]);
        assert!(!style.uses_unprefixed_fill());
        assert!(matches!(resolve(&style, context()).fill, PaintChannel::Untouched));
        assert_eq!(opacity(&style, PropertyId::FillOpacity, context()),
            Err(GeneralPaintReason::UncomputedOpacity(PropertyId::FillOpacity)));
        assert_eq!(opacity(&style, PropertyId::FillOpacity,
            HtmlTextPaintContext { viewport: None, ..context() }),
            Err(GeneralPaintReason::UncomputedOpacity(PropertyId::FillOpacity)));
    }

    #[test]
    fn html_text_paint_opacity_math_is_resolved_without_premultiplying_color() {
        let style = style(&[("fill-color", "rgba(255, 0, 0, .5)"),
            ("fill-opacity", "calc(50% + 25%)"), ("stroke-color", "blue"),
            ("stroke-opacity", "calc(.2 + .3)")]);
        let paint = resolve(&style, context());
        let PaintChannel::ResolvedSolid(fill) = paint.fill else { panic!("solid fill"); };
        assert_eq!(fill.opacity, 0.75);
        assert_eq!(fill.color.a, 128);
        let PaintChannel::ResolvedSolid(stroke) = paint.stroke else { panic!("solid stroke"); };
        assert_eq!(stroke.opacity, 0.5);
        assert_eq!(stroke.layers().next().unwrap().color.a, 255);
    }

    #[test]
    fn html_text_paint_uncomputed_and_nonfinite_values_are_not_zero_substitutes() {
        for length in [CssLength::Auto, CssLength::Em(1.0), CssLength::Rem(1.0),
            CssLength::Vw(1.0), CssLength::Cqi(1.0)] {
            assert_eq!(resolve_width(&length, context(), 400.0),
                Err(GeneralPaintReason::UncomputedLength(PropertyId::StrokeWidth)));
        }
        for number in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(resolve_width(&CssLength::Px(number), context(), 400.0),
                Err(GeneralPaintReason::InvalidLength(PropertyId::StrokeWidth)));
        }
        let zero = style(&[("stroke-color", "red"), ("stroke-width", "0%")]);
        let missing = HtmlTextPaintContext { viewport: None, ..context() };
        assert!(matches!(resolve(&zero, missing).stroke,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::MissingViewport)));
        let opacity = style(&[("fill-color", "red"), ("fill-opacity", "calc(1vw / 1px)")]);
        assert!(matches!(resolve(&opacity, context()).fill,
            PaintChannel::RequiresGeneralPaint(GeneralPaintReason::UncomputedOpacity(PropertyId::FillOpacity))));
    }
}
