//! Display list builder — walks the box tree and records paint commands.
//!
//! Uses EXACT positions from the layout engine. Never approximates.
//! Faithfully ports the render_box logic from mod.rs into PaintCmd recording.

use super::display_list::{
    BackgroundPaintSpace, BorderImageSource, DisplayList, GradientPaint, ImageRef, MaskPaintLayer, PaintCmd, PlaceholderTypography,
    TextDecoration,
};
use crate::types::{
    BackgroundClip, BackgroundRepeat, BackgroundRepeatAxis, BackgroundSize, BorderStyle, ClipPathKind, Color,
    ComputedStyle, CssLength, Direction, Display, FontStyle, GradientRadialShape,
    GradientRadialSize, GradientType, ListStylePosition, ListStyleType, MixBlendMode, Overflow,
    Position, TextAlign, TextDecorationStyle, TextOverflow, TextTransform, WhiteSpace,
};
use crate::types::{BackgroundLayer, Rect, TransformCtx, WebCore};
use crate::css::{legacy_clip_rect, format_list_marker};
use unicode_segmentation::UnicodeSegmentation;
use super::background_geometry::{BackgroundGeometry, BackgroundGeometryInput, resolve_background_geometry};

fn used_glyph_paint(style: &ComputedStyle, font_px: f32, root_font_px: f32,
    viewport: Option<[f32; 2]>) -> Option<std::sync::Arc<super::display_list::GlyphPaint>> {
    use crate::css::html_text_paint::{self, HtmlTextPaintContext, PaintChannel, SolidLineJoin};
    use crate::css::fill_stroke::LineCap;
    use super::display_list::{GlyphPaint, GlyphStroke};
    if !style.uses_unprefixed_fill() && !style.uses_unprefixed_stroke()
        && style.rare().fill_stroke.is_none() { return None; }
    let key = super::glyph_paint_cache::Key::new(style, font_px, root_font_px, viewport);
    if let Some(paint) = super::glyph_paint_cache::get(&key) { return Some(paint); }
    let context = HtmlTextPaintContext { viewport, font_px, root_font_px };
    let used = html_text_paint::resolve(style, context);
    let mut paint = GlyphPaint { fill: None, fill_opacity: 1.0, strokes: None, stroke_opacity: 1.0,
        order: style.paint_order(), pending_fill: false, pending_stroke: false };
    match used.fill {
        PaintChannel::Untouched => {}
        PaintChannel::ResolvedSolid(fill) => {
            paint.fill = Some(fill.color);
            paint.fill_opacity = fill.opacity;
        }
        PaintChannel::RequiresGeneralPaint(_) => {
            paint.pending_fill = true;
            paint.fill = Some(Color::TRANSPARENT);
        }
    }
    if paint.fill.is_none() {
        match html_text_paint::opacity(style, crate::css::properties::PropertyId::FillOpacity, context) {
            Ok(opacity) => paint.fill_opacity = opacity,
            Err(_) => { paint.pending_fill = true; paint.fill = Some(Color::TRANSPARENT); }
        }
    }
    match used.stroke {
        PaintChannel::Untouched => {}
        PaintChannel::ResolvedSolid(mut stroke) => {
            let geometry = stroke.geometry;
            let dash = stroke.dash.take().map(|dash| std::sync::Arc::new(
                super::display_list::GlyphDash::new(dash.intervals, dash.offset)
                    .expect("validated finite even nonzero dash pattern")));
            let mut layers = Vec::with_capacity(stroke.layer_count());
            layers.extend(stroke.layers().map(|layer| GlyphStroke {
                color: layer.color,
                dash: dash.clone(),
                geometry: std::sync::Arc::new(tiny_skia::Stroke {
                    width: layer.width, miter_limit: geometry.miter_limit,
                    line_cap: match geometry.line_cap { LineCap::Butt => tiny_skia::LineCap::Butt,
                        LineCap::Round => tiny_skia::LineCap::Round, LineCap::Square => tiny_skia::LineCap::Square },
                    line_join: match geometry.line_join { SolidLineJoin::Miter => tiny_skia::LineJoin::Miter,
                        SolidLineJoin::MiterClip => tiny_skia::LineJoin::MiterClip,
                        SolidLineJoin::Bevel => tiny_skia::LineJoin::Bevel },
                    dash: None,
                }),
            }));
            paint.strokes = Some(layers.into());
            paint.stroke_opacity = stroke.opacity;
        }
        PaintChannel::RequiresGeneralPaint(_) => {
            paint.pending_stroke = true;
            paint.strokes = Some(std::sync::Arc::from([]));
        }
    }
    if paint.strokes.is_none() {
        match html_text_paint::opacity(style, crate::css::properties::PropertyId::StrokeOpacity, context) {
            Ok(opacity) => paint.stroke_opacity = opacity,
            Err(_) => { paint.pending_stroke = true; paint.strokes = Some(std::sync::Arc::from([])); }
        }
    }
    let paint = std::sync::Arc::new(paint);
    super::glyph_paint_cache::insert(key, style, &paint);
    Some(paint)
}

fn glyph_paint_needs_scope(paint: &super::display_list::GlyphPaint) -> bool {
    paint.pending_fill || paint.pending_stroke || paint.strokes.is_some() || paint.stroke_opacity != 1.0
}

fn apply_solid_glyph_fill(color: &mut Color, paint: &super::display_list::GlyphPaint) {
    let fill = paint.fill.unwrap_or(*color);
    *color = Color::rgba(fill.r, fill.g, fill.b, (fill.a as f32 * paint.fill_opacity) as u8);
}

fn push_styled_text(list: &mut DisplayList, mut command: PaintCmd,
    style: &ComputedStyle, context: TransformCtx) {
    let PaintCmd::Text { color, font_size, .. } = &mut command else { unreachable!("text paint command"); };
    let rare = style.rare();
    if let Some(fill) = rare.text_fill_color { *color = fill; }
    let width = rare.text_stroke_width.resolve_vp(*font_size, 0.0, context.root_font_px,
        context.viewport_w, context.viewport_h);
    let stroke_color = rare.text_stroke_color.unwrap_or(style.color);
    let glyph_paint = used_glyph_paint(style, *font_size, context.root_font_px,
        Some([context.viewport_w, context.viewport_h]));
    if let Some(paint) = glyph_paint.as_ref().filter(|paint| !glyph_paint_needs_scope(paint)) {
        apply_solid_glyph_fill(color, paint);
    }
    let glyph_paint = glyph_paint.filter(|paint| glyph_paint_needs_scope(paint));
    let stroke = width.is_finite() && width > 0.0 && stroke_color.a != 0;
    if stroke { list.push(PaintCmd::PushTextStroke { width, color: stroke_color,
        stroke_first: style.paint_order().stroke_before_fill() }); }
    if let Some(paint) = &glyph_paint { list.push(PaintCmd::PushGlyphPaint { paint: paint.clone() }); }
    list.push(command);
    if glyph_paint.is_some() { list.push(PaintCmd::PopGlyphPaint); }
    if stroke { list.push(PaintCmd::PopTextStroke); }
}

#[cfg(test)]
#[path = "../tests/test_text_stroke.rs"]
mod text_stroke_paint_tests;

#[cfg(test)]
#[path = "../tests/test_html_text_paint.rs"]
mod html_text_paint_tests;

#[derive(Clone, Copy)]
struct BackgroundLayerGeometry {
    areas: BackgroundGeometry,
    space: BackgroundPaintSpace,
}

impl BackgroundLayerGeometry {
    fn begin(self, list: &mut DisplayList, radius: [f32; 4], radius_y: [f32; 4]) -> usize {
        if let Some(rect) = self.areas.stationary_scrollport {
            list.push(PaintCmd::PushClip { rect, radius, radius_y });
        }
        list.commands.len()
    }

    fn finish(self, list: &mut DisplayList, start: usize) {
        if self.space != BackgroundPaintSpace::Scroll {
            for command in &mut list.commands[start..] {
                set_background_paint_space(command, self.space);
            }
        }
        if self.areas.stationary_scrollport.is_some() {
            list.push(PaintCmd::PopClip);
        }
    }
}

fn set_background_paint_space(command: &mut PaintCmd, space: BackgroundPaintSpace) {
    match command {
        PaintCmd::BackgroundImage { space: target, .. }
        | PaintCmd::Gradient { space: target, .. }
        | PaintCmd::PushTextGradient { space: target, .. }
        | PaintCmd::BackgroundColor { space: target, .. } => *target = space,
        _ => {}
    }
}

fn background_layer_geometry(
    node: &WebCore, style: &ComputedStyle, ctx: &BuildContext<'_>,
    principal: (Rect, Rect, Rect), sx: f32, sy: f32,
    attachment: crate::types::BackgroundAttachment, origin: BackgroundClip, clip: BackgroundClip,
    canvas_area: Option<Rect>,
) -> BackgroundLayerGeometry {
    use crate::types::BackgroundAttachment;
    // Preserve the established fragment/text path and avoid overflow work for
    // the overwhelmingly common scroll attachment.
    if attachment == BackgroundAttachment::Scroll
        || (attachment == BackgroundAttachment::Fixed && canvas_area.is_none()
            && (ctx.background_transform_capture || (node.transform_applies() && style.has_transform())))
    {
        return BackgroundLayerGeometry {
            areas: BackgroundGeometry {
                used_attachment: BackgroundAttachment::Scroll,
                origin: background_box_rect(origin, principal, sx, sy),
                painting_clip: canvas_area.unwrap_or_else(|| background_box_rect(clip, principal, sx, sy)),
                stationary_scrollport: None,
            },
            space: BackgroundPaintSpace::Scroll,
        };
    }
    let areas = resolve_background_geometry(BackgroundGeometryInput {
        principal, ancestor_offset: (sx, sy),
        own_scroll: (node.layout.scroll_left, node.layout.scroll_top),
        content_overflow: (node.layout.scroll_width, node.layout.scroll_height),
        scroll_container: !ctx.uses_viewport_overflow(node) && is_scroll_container(node, style),
        viewport: Rect::new(0.0, 0.0, ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h),
        attachment, origin, clip,
        transform_capture: ctx.background_transform_capture
            || (node.transform_applies() && style.has_transform()),
        canvas_area,
    });
    let space = match areas.used_attachment {
        BackgroundAttachment::Fixed => BackgroundPaintSpace::Viewport,
        BackgroundAttachment::Local if areas.stationary_scrollport.is_some() => BackgroundPaintSpace::Local {
            node_id: node.node_id, scroll_x: node.layout.scroll_left, scroll_y: node.layout.scroll_top,
        },
        _ => BackgroundPaintSpace::Scroll,
    };
    BackgroundLayerGeometry { areas, space }
}

// Prefetch bounded paint near a viewport band; effects with unknown bounds
// bypass this margin rather than treating it as an effect-size limit.
const PAINT_PREFETCH_MARGIN_CSS_PX: f32 = 256.0;

fn mask_list_value<'a>(values: &'a [&'a str], index: usize, fallback: &'a str) -> &'a str {
    values
        .get(index % values.len().max(1))
        .copied()
        .unwrap_or(fallback)
        .trim()
}

#[derive(Clone)]
enum BackgroundImageSource<'a> {
    Raster { data: std::sync::Arc<Vec<u8>>, width: u32, height: u32 },
    Svg { source: &'a crate::types::SvgBackgroundSource, scale: f32,
        fonts: Option<(u64, *mut cosmic_text::FontSystem)> },
}

fn background_image_source<'a>(node: &'a WebCore, style: &ComputedStyle, index: Option<usize>,
    ctx: &BuildContext<'_>) -> Option<(BackgroundImageSource<'a>, bool, f32)> {
    if let Some(source) = node.svg_background_source(index, style) {
        return Some((BackgroundImageSource::Svg { source, scale: ctx.raster_scale,
            fonts: ctx.font_system.map(|fonts| (ctx.font_fingerprint, fonts)) },
            crate::svg::has_ratio_only(&source.document), source.resolution));
    }
    match index {
        None => Some((BackgroundImageSource::Raster { data: node.bg_image_data.clone()?,
            width: node.bg_image_width, height: node.bg_image_height },
            node.bg_image_ratio_only, node.bg_image_resolution)),
        Some(index) => {
            let image = node.additional_bg_images.get(index)?.as_ref()?;
            Some((BackgroundImageSource::Raster { data: image.data.clone(), width: image.width,
                height: image.height }, image.ratio_only, image.resolution))
        }
    }
}

struct BackgroundImagePaint<'a> {
    source: BackgroundImageSource<'a>,
    ratio_only: bool,
    resolution: f32,
    size: BackgroundSize,
    size_w: &'a CssLength,
    size_h: &'a CssLength,
    position_x: &'a CssLength,
    position_y: &'a CssLength,
    repeat: BackgroundRepeat,
}

fn build_broken_image_indicator(node: &WebCore, list: &mut DisplayList, sx: f32, sy: f32,
    font_px: f32, context: TransformCtx, font_system: Option<*mut cosmic_text::FontSystem>) {
    let content = node.layout.content_rect;
    if content.w <= 0.0 || content.h <= 0.0 { return; }
    let size = crate::images::BROKEN_IMAGE_ICON_SIZE;
    let rtl = node.style.direction == Direction::RTL;
    let icon_x = if rtl { content.right() - size } else { content.x };
    let rect = Rect::new(icon_x - sx, content.y - sy, size, size);
    list.push(PaintCmd::PushClip {
        rect: Rect::new(content.x - sx, content.y - sy, content.w, content.h),
        radius: [0.0; 4], radius_y: [0.0; 4],
    });
    list.push(PaintCmd::Border {
        rect, widths: [1.0; 4], colors: [node.style.color; 4], styles: [1; 4],
        radii: [0.0; 4], radii_y: [0.0; 4], opacity: 1.0,
    });
    // Vector mountain and broken diagonal stay sharp at fractional/HiDPI scales.
    for (points, color) in [
        (vec![(2.0, 13.0), (6.0, 7.0), (9.0, 11.0), (12.0, 8.0), (14.0, 13.0)], node.style.color),
        (vec![(3.0, 2.0), (14.0, 13.0), (13.0, 14.0), (2.0, 3.0)], Color::rgb(180, 40, 40)),
    ] {
        list.push(PaintCmd::PushClipPath {
            points: points.into_iter().map(|(x, y)| (rect.x + x, rect.y + y)).collect(),
            even_odd: false,
        });
        list.push(PaintCmd::FillRect { rect, color, radius: [0.0; 4], radius_y: [0.0; 4] });
        list.push(PaintCmd::PopClip);
    }
    if let Some(text) = node.html_image_alternative_text() {
        let text = apply_text_transform(text, node.style.text_transform);
        let line_height = if node.style.line_height.is_auto() {
            crate::layout::inline_layout::font_metrics_for_style(
                font_system.map(|fonts| unsafe { &mut *fonts }), &node.style, font_px).2
        } else { node.style.line_height.resolve_vp(font_px, font_px, context.root_font_px,
            context.viewport_w, context.viewport_h) };
        emit_text(list, if rtl { content.x } else { content.x + size } - sx,
            content.y - sy, &text, &node.style, font_px, line_height, context);
    }
    list.push(PaintCmd::PopClip);
}

fn push_background_image_paint(
    list: &mut DisplayList,
    layer: BackgroundImagePaint<'_>,
    length_ctx: TransformCtx,
    bg_origin_rect: Rect,
    bg_clip_rect: Rect,
    radii: [f32; 4],
    radii_y: [f32; 4],
    blend_mode: u8,
    image_rendering: crate::types::ImageRendering,
) {
    push_background_image_paint_sized(list, layer, length_ctx, bg_origin_rect,
        bg_clip_rect, radii, radii_y, blend_mode, image_rendering, None);
}

fn push_background_image_paint_sized(
    list: &mut DisplayList,
    layer: BackgroundImagePaint<'_>,
    length_ctx: TransformCtx,
    bg_origin_rect: Rect,
    bg_clip_rect: Rect,
    radii: [f32; 4],
    radii_y: [f32; 4],
    blend_mode: u8,
    image_rendering: crate::types::ImageRendering,
    sizing_area: Option<Rect>,
) {
    let resolution = layer.resolution.max(f32::MIN_POSITIVE);
    let ow = bg_origin_rect.w;
    let oh = bg_origin_rect.h;
    let (iw, ih) = match &layer.source {
        BackgroundImageSource::Raster { width, height, .. } => {
            if *width == 0 || *height == 0 { return; }
            (*width as f32 / resolution, *height as f32 / resolution)
        }
        BackgroundImageSource::Svg { source, .. } => {
            crate::svg::geometry::intrinsic_size(&source.document)
                .map(|(width, height)| (width / resolution, height / resolution))
                .unwrap_or((ow, oh))
        }
    };
    if iw <= 0.0 || ih <= 0.0 { return; }
    let sizing = sizing_area.unwrap_or(bg_origin_rect);
    let (size_w, size_h) = (sizing.w, sizing.h);
    let resolve = |value: &CssLength, basis| value.resolve_vp(
        length_ctx.font_px, basis, length_ctx.root_font_px,
        length_ctx.viewport_w, length_ctx.viewport_h,
    );

    let (draw_w, draw_h) = match layer.size {
        BackgroundSize::Cover => {
            let scale = (size_w / iw).max(size_h / ih);
            (iw * scale, ih * scale)
        }
        BackgroundSize::Contain => {
            let scale = (size_w / iw).min(size_h / ih);
            (iw * scale, ih * scale)
        }
        BackgroundSize::Explicit => {
            let w_auto = layer.size_w.is_auto();
            let h_auto = layer.size_h.is_auto();
            let explicit_w = (!w_auto).then(|| resolve(layer.size_w, size_w));
            let explicit_h = (!h_auto).then(|| resolve(layer.size_h, size_h));
            match (explicit_w, explicit_h) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, w * ih / iw),
                (None, Some(h)) => (h * iw / ih, h),
                (None, None) => (iw, ih),
            }
        }
        BackgroundSize::Auto => {
            if layer.ratio_only && ow > 0.0 && oh > 0.0 {
                let scale = (size_w / iw).min(size_h / ih);
                (iw * scale, ih * scale)
            } else {
                (iw, ih)
            }
        }
    };

    let auto_size = match layer.size {
        BackgroundSize::Auto => (true, true),
        BackgroundSize::Explicit => (layer.size_w.is_auto(), layer.size_h.is_auto()),
        _ => (false, false),
    };
    let (draw_w, draw_h) = rounded_background_size(
        (draw_w, draw_h), sizing, layer.repeat, auto_size, true,
    );
    let pos_x = bg_origin_rect.x + resolve(layer.position_x, ow - draw_w);
    let pos_y = bg_origin_rect.y + resolve(layer.position_y, oh - draw_h);
    let size_mode = match layer.size {
        BackgroundSize::Auto => 0u8,
        BackgroundSize::Cover => 1,
        BackgroundSize::Contain => 2,
        BackgroundSize::Explicit => 3,
    };
    let (repeat_x_mode, repeat_y_mode) = layer.repeat.axis_modes();
    let (data, image_width, image_height) = match layer.source {
        BackgroundImageSource::Raster { data, width, height } => (data, width, height),
        BackgroundImageSource::Svg { source, scale, fonts } => {
            let Some(viewport) = crate::svg::geometry::SvgImageViewport::new(draw_w, draw_h) else { return; };
            let Some(image) = super::svg_raster_cache::background_image_rgba(source, viewport, scale,
                fonts.map(|(identity, fonts)| (identity, unsafe { &mut *fonts }))) else { return; };
            image
        }
    };

    list.push(PaintCmd::BackgroundImage { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
        container: bg_origin_rect,
        clip: bg_clip_rect,
        data: ImageRef::Shared(data, image_width, image_height).with_rendering(image_rendering),
        size_mode,
        draw_w,
        draw_h,
        pos_x,
        pos_y,
        repeat_x_mode,
        repeat_y_mode,
        radii,
        radii_y,
        blend_mode,
    });
}

#[cfg(test)]
mod svg_background_viewport_tests {
    use super::*;

    fn source(mode: &str) -> crate::images::DecodedImage {
        crate::images::decode_image_bytes_ex(format!("<svg width='280' height='160' \
            viewBox='0 0 280 160' preserveAspectRatio='{mode}'>\
            <path fill='#ff0000' d='M0 0h140v80H0z'/>\
            <path fill='#ffff00' d='M140 0h140v80H140z'/>\
            <path fill='#00ff00' d='M0 80h140v80H0z'/>\
            <path fill='#0000ff' d='M140 80h140v80H140z'/></svg>").as_bytes()).unwrap()
    }

    fn node(additional: bool, size: (f32, f32)) -> WebCore {
        let mut node = WebCore::new("div");
        node.node_id = 42;
        let style = std::sync::Arc::make_mut(&mut node.style);
        crate::css::apply_property(style, "display", "block");
        crate::css::apply_property(style, "background-image",
            if additional { "none,url(memory:quadrants.svg)" } else { "url(memory:quadrants.svg)" });
        crate::css::apply_property(style, "background-size", "100% 100%");
        crate::css::apply_property(style, "background-repeat", "no-repeat");
        resize(&mut node, size);
        node
    }

    fn resize(node: &mut WebCore, size: (f32, f32)) {
        let rect = Rect::new(0.0, 0.0, size.0, size.1);
        node.layout.content_rect = rect;
        node.layout.padding_rect = rect;
        node.layout.border_rect = rect;
        node.layout.margin_rect = rect;
    }

    fn install(node: &mut WebCore, additional: bool, decoded: crate::images::DecodedImage) {
        assert!(if additional { crate::images::set_decoded_bg_image_layer_on_node(node, 0, decoded) }
            else { crate::images::set_decoded_bg_image_on_node(node, decoded) });
    }

    fn record(node: &WebCore, scale: f32) -> (std::sync::Arc<Vec<u8>>, u32, u32) {
        let (list, _) = build_display_list_with_background_positions(node, 800.0, 800.0,
            0.0, 0.0, 0.0, 800.0, 0, 0, &Default::default(), "", None, &[], None, scale);
        list.commands.iter().find_map(|command| match command {
            PaintCmd::BackgroundImage { data, draw_w, draw_h, .. } => {
                assert_eq!((*draw_w, *draw_h), (node.layout.padding_rect.w, node.layout.padding_rect.h));
                let (pixels, width, height) = data.shared_parts().unwrap();
                Some((pixels.clone(), width, height))
            }
            _ => None,
        }).expect("retained SVG source produces viewport-sized background pixels")
    }

    fn assert_quadrants(image: &(std::sync::Arc<Vec<u8>>, u32, u32), size: (f32, f32), mode: &str) {
        let (pixels, width, height) = image;
        let (mut sx, mut sy) = (size.0 / 280.0, size.1 / 160.0);
        if mode != "none" {
            let scale = if mode.ends_with("slice") { sx.max(sy) } else { sx.min(sy) };
            sx = scale;
            sy = scale;
        }
        let (dx, dy) = ((size.0 - sx * 280.0) / 2.0, (size.1 - sy * 160.0) / 2.0);
        let mut checked = 0;
        let mut transparent = 0;
        for py in 0..*height {
            for px in 0..*width {
                // Invert logical viewport mapping, not rounded physical aspect.
                let x = ((px as f32 + 0.5) * size.0 / *width as f32 - dx) / sx;
                let y = ((py as f32 + 0.5) * size.1 / *height as f32 - dy) / sy;
                if [x, x - 140.0, x - 280.0, y, y - 80.0, y - 160.0]
                    .iter().any(|distance| distance.abs() < 2.0) { continue; }
                let expected = if x < 0.0 || x > 280.0 || y < 0.0 || y > 160.0 {
                    transparent += 1;
                    [0, 0, 0, 0]
                } else {
                    match (x < 140.0, y < 80.0) {
                        (true, true) => [255, 0, 0, 255],
                        (false, true) => [255, 255, 0, 255],
                        (true, false) => [0, 255, 0, 255],
                        (false, false) => [0, 0, 255, 255],
                    }
                };
                let offset = ((py * *width + px) * 4) as usize;
                assert_eq!(&pixels[offset..offset + 4], &expected,
                    "{mode}, viewport={size:?}, physical={width}x{height}, pixel=({px},{py})");
                checked += 1;
            }
        }
        assert!(checked > 100);
        if mode.ends_with("meet") {
            if dx > 4.0 || dy > 4.0 { assert!(transparent > 10, "meet must retain transparent bands"); }
            // The narrow 288x168 bands are only 1.667 SVG units tall, so
            // the 2-unit corner/AA exclusion above deliberately skips them.
            // Scan a quadrant center independently in physical pixel space.
            let vertical = dy > dx;
            let (count, inset, content_end) = if vertical {
                (*height, dy * *height as f32 / size.1,
                    (dy + sy * 160.0) * *height as f32 / size.1)
            } else {
                (*width, dx * *width as f32 / size.0,
                    (dx + sx * 280.0) * *width as f32 / size.0)
            };
            let mut empty_pixels = 0;
            let mut opaque_pixels = 0;
            let mut edge_pixels = 0;
            for index in 0..count {
                let (x, y) = if vertical { (*width / 4, index) } else { (index, *height / 4) };
                let offset = ((y * *width + x) * 4) as usize;
                let pixel = &pixels[offset..offset + 4];
                let coverage = ((index as f32 + 1.0).min(content_end)
                    - (index as f32).max(inset)).clamp(0.0, 1.0);
                if coverage == 0.0 {
                    assert_eq!(pixel, &[0, 0, 0, 0], "band pixel ({x},{y}), viewport={size:?}");
                    empty_pixels += 1;
                } else if coverage == 1.0 {
                    assert_eq!(pixel[3], 255, "interior pixel ({x},{y}), viewport={size:?}");
                    opaque_pixels += 1;
                } else {
                    // tiny-skia's path AA uses SUPERSAMPLE_SHIFT=2: an
                    // axis-aligned edge has quarter-pixel coverage steps.
                    // Include byte rounding, allowing near-endpoint coverage
                    // to quantize to transparent or opaque, but not a shifted edge.
                    let tolerance = 1.0 / 4.0 + 1.0 / 255.0;
                    let actual_coverage = f32::from(pixel[3]) / 255.0;
                    assert!((actual_coverage - coverage).abs() <= tolerance,
                        "AA edge pixel ({x},{y}), viewport={size:?}, coverage={coverage}, alpha={}", pixel[3]);
                    edge_pixels += 1;
                }
            }
            assert!(empty_pixels > 0 && opaque_pixels > 0 && edge_pixels > 0,
                "must exercise both bands, their AA edges, and opaque content: viewport={size:?}");
        }
    }

    #[test]
    fn svg_background_viewport_quadrants_primary_additional_dpr_resize() {
        for additional in [false, true] {
            for mode in ["xMidYMid meet", "none", "xMidYMid slice"] {
                let mut node = node(additional, (464.0, 324.0));
                let decoded = source(mode);
                if additional {
                    assert!(crate::images::set_decoded_bg_image_layer_on_node(&mut node, 0, decoded));
                } else { assert!(crate::images::set_decoded_bg_image_on_node(&mut node, decoded)); }
                let document = node.svg_background_sources[0].document.clone();
                assert!(node.bg_image_data.is_none() && node.additional_bg_images.iter().all(Option::is_none));
                assert!(!node.has_svg_background_animations());
                for size in [(464.0, 324.0), (288.0, 168.0), (73.25, 131.75)] {
                    resize(&mut node, size);
                    for dpr in [1.0, 2.0] {
                        let image = record(&node, dpr);
                        assert_eq!((image.1, image.2), ((size.0 * dpr).ceil() as u32, (size.1 * dpr).ceil() as u32));
                        assert_quadrants(&image, size, mode);
                        let repeated = record(&node, dpr);
                        assert!(std::sync::Arc::ptr_eq(&image.0, &repeated.0), "static raster cache hit");
                    }
                }
                assert!(std::sync::Arc::ptr_eq(&document, &node.svg_background_sources[0].document));
                assert!(node.svg_background_sources[0].start_time.is_none(), "resize does not create a timeline");
            }
        }
    }

    #[test]
    fn svg_background_viewport_cache_keeps_logical_size_and_replacement_identity() {
        for additional in [false, true] {
        let mut node = node(additional, (73.25, 131.75));
        install(&mut node, additional, source("xMidYMid meet"));
        let first = record(&node, 1.0);
        resize(&mut node, (73.5, 131.5));
        let second = record(&node, 1.0);
        assert_eq!((first.1, first.2), (second.1, second.2));
        assert!(!std::sync::Arc::ptr_eq(&first.0, &second.0), "same physical size, different logical viewport");
        assert_quadrants(&second, (73.5, 131.5), "xMidYMid meet");
        let solid = crate::images::decode_image_bytes_ex(b"<svg width='280' height='160' viewBox='0 0 280 160'><rect width='280' height='160' fill='black'/></svg>").unwrap();
        install(&mut node, additional, solid);
        let replacement = record(&node, 1.0);
        assert_ne!(second.0, replacement.0);
        let before = node.svg_background_sources[0].document.clone();
        assert!(!if additional {
            crate::images::set_decoded_bg_image_layer_for_url_on_node(&mut node, 0,
                source("none"), "memory:stale.svg", "")
        } else { crate::images::set_decoded_bg_image_for_url_on_node(&mut node,
            source("none"), "memory:stale.svg", "") });
        assert!(std::sync::Arc::ptr_eq(&before, &node.svg_background_sources[0].document));
        install(&mut node, additional,
            crate::images::DecodedImage::Raster(std::sync::Arc::new(vec![0, 0, 255, 255]), 1, 1));
        assert!(node.svg_background_sources.is_empty());
        assert!(record(&node, 2.0).0.chunks_exact(4).all(|pixel| pixel == [0, 0, 255, 255]));
        }
    }

    #[test]
    fn svg_background_viewport_animation_offscreen_resume_and_resize_keep_epoch() {
        for additional in [false, true] {
            let mut node = node(additional, (464.0, 324.0));
            let decoded = crate::images::decode_image_bytes_ex(b"<svg width='280' height='160' viewBox='0 0 280 160'><rect width='40' height='160' fill='red'><animate attributeName='x' from='0' to='240' dur='1s' repeatCount='indefinite'/></rect></svg>").unwrap();
            if additional { crate::images::set_decoded_bg_image_layer_on_node(&mut node, 0, decoded); }
            else { crate::images::set_decoded_bg_image_on_node(&mut node, decoded); }
            let now = std::time::Instant::now();
            let band = Rect::new(0.0, 0.0, 800.0, 800.0);
            crate::svg::animation::tick_svg_animations_in_band(&mut node, now, Some(band));
            let sample = node.svg_background_sources[0].overrides.clone();
            node.layout.border_rect.y = 1000.0;
            let (running, visible, damage) = crate::svg::animation::tick_svg_animations_in_band(
                &mut node, now + std::time::Duration::from_millis(500), Some(band));
            assert!(running && !visible && damage.is_empty());
            assert_eq!(node.svg_background_sources[0].overrides, sample);
            resize(&mut node, (288.0, 168.0));
            let (running, visible, damage) = crate::svg::animation::tick_svg_animations_in_band(
                &mut node, now + std::time::Duration::from_millis(750), Some(band));
            assert!(running && visible && !damage.is_empty());
            assert_eq!(node.svg_background_sources[0].start_time, Some(now));
            for dpr in [1.0, 2.0] {
                let (pixels, width, _) = record(&node, dpr);
                let x = (200.0 * 288.0 / 280.0 * dpr) as u32;
                let y = (84.0 * dpr) as u32;
                let offset = ((y * width + x) * 4) as usize;
                assert_eq!(&pixels[offset..offset + 4], &[255, 0, 0, 255], "resume uses elapsed phase, DPR={dpr}");
            }
            let (_, _, damage) = crate::svg::animation::tick_svg_animations_in_band(
                &mut node, now + std::time::Duration::from_millis(750), Some(band));
            assert!(damage.is_empty());
            assert!(node.bg_image_data.is_none() && node.additional_bg_images.iter().all(Option::is_none));
        }
    }

    #[test]
    fn svg_background_viewport_without_viewbox_keeps_css_user_units() {
        let mut node = node(false, (100.0, 50.0));
        let decoded = crate::images::decode_image_bytes_ex(
            b"<svg width='20' height='10'><rect width='10' height='5' fill='red'/></svg>").unwrap();
        assert!(crate::images::set_decoded_bg_image_on_node(&mut node, decoded));
        for dpr in [1.0, 2.0] {
            let (pixels, width, _) = record(&node, dpr);
            for (x, y, expected) in [(5.0, 2.0, [255, 0, 0, 255]), (15.0, 7.0, [0, 0, 0, 0])] {
                let offset = ((((y * dpr) as u32) * width + (x * dpr) as u32) * 4) as usize;
                assert_eq!(&pixels[offset..offset + 4], &expected);
            }
        }
    }
}

/// Fragment content rectangles are in paragraph space. A sliced background
/// instead lives on a virtual strip assembled in the owner's base direction.
/// Only the strip's physical ends carry inline padding/borders.
fn inline_background_image_areas(
    node: &WebCore, origin: BackgroundClip, clip: BackgroundClip,
    sx: f32, sy: f32, mut emit: impl FnMut(Rect, Rect, Rect, bool, bool),
) -> bool {
    inline_background_fragment_areas(node, origin, clip, sx, sy,
        |_, origin, clip, sizing, left, right| emit(origin, clip, sizing, left, right))
}

fn inline_background_fragment_areas(
    node: &WebCore, origin: BackgroundClip, clip: BackgroundClip,
    sx: f32, sy: f32, mut emit: impl FnMut(Rect, Rect, Rect, Rect, bool, bool),
) -> bool {
    let fragments = &node.layout.box_fragments;
    if node.used_display() != Display::Inline || fragments.len() < 2
        || node.style.writing_mode != crate::types::WritingMode::HorizontalTB
        || origin == BackgroundClip::Text
    { return false; }
    let layout = &node.layout;
    if fragments.iter().any(|r| ![r.x, r.y, r.w, r.h].into_iter().all(f32::is_finite)
        || r.w < 0.0 || r.h < 0.0)
    { return false; }
    let rtl = node.style.direction == Direction::RTL;
    let cloned = node.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone;
    let content_width: f32 = fragments.iter().map(|rect| rect.w).sum();
    if !content_width.is_finite() { return false; }
    let max_height = fragments.iter().map(|rect| rect.h).fold(0.0f32, f32::max);
    let insets = |which| match which {
        BackgroundClip::ContentBox => [0.0; 4],
        BackgroundClip::PaddingBox => [layout.resolved_pad_top,
            layout.resolved_pad_right, layout.resolved_pad_bottom, layout.resolved_pad_left],
        BackgroundClip::BorderBox | BackgroundClip::Text => [layout.resolved_pad_top + layout.resolved_border_top,
            layout.resolved_pad_right + layout.resolved_border_right,
            layout.resolved_pad_bottom + layout.resolved_border_bottom,
            layout.resolved_pad_left + layout.resolved_border_left],
    };
    let origin_insets = insets(origin);
    let clip_insets = insets(clip);
    // Paragraph emission may visit bidi pieces in logical item order. The
    // strip is assembled in visual order, including disjoint same-line pieces.
    let mut order: Vec<usize> = (0..fragments.len()).collect();
    order.sort_by(|&a, &b| fragments[a].y.total_cmp(&fragments[b].y).then_with(|| {
        if rtl { fragments[b].x.total_cmp(&fragments[a].x) }
        else { fragments[a].x.total_cmp(&fragments[b].x) }
    }));
    let mut consumed = 0.0;
    for (index, &physical_index) in order.iter().enumerate() {
        let fragment = &fragments[physical_index];
        // Published edge owners index the retained fragment storage, not this
        // direction-dependent strip traversal. Geometry-only fallback uses strip rank.
        let (left, right) = if cloned { (true, true) }
            else if let Some((left, right)) = layout.client_rect_publication.as_ref().and_then(|p| p.edge_owners) {
                (physical_index == left, physical_index == right)
            } else { layout.inline_fragment_edges(index, rtl) };
        let physical_offset = if cloned { 0.0 } else if rtl { content_width - consumed - fragment.w } else { consumed };
        let positioning = Rect::new(
            fragment.x - sx - origin_insets[3] - physical_offset,
            fragment.y - sy - origin_insets[0],
            (if cloned { fragment.w } else { content_width }) + origin_insets[3] + origin_insets[1],
            fragment.h + origin_insets[0] + origin_insets[2]);
        let clipping = Rect::new(fragment.x - sx - if left { clip_insets[3] } else { 0.0 },
            fragment.y - sy - clip_insets[0],
            fragment.w + if left { clip_insets[3] } else { 0.0 }
                + if right { clip_insets[1] } else { 0.0 },
            fragment.h + clip_insets[0] + clip_insets[2]);
        // CSS Break: aspect-derived image sizes use the widest cross-axis
        // fragment, while each piece retains its own positioning height.
        let sizing = Rect::new(positioning.x, positioning.y, positioning.w,
            (if cloned { fragment.h } else { max_height }) + origin_insets[0] + origin_insets[2]);
        emit(Rect::new(fragment.x - sx, fragment.y - sy, fragment.w, fragment.h),
            positioning, clipping, sizing, left, right);
        consumed += fragment.w;
    }
    true
}

fn push_node_background_image_paint(
    list: &mut DisplayList, layer: BackgroundImagePaint<'_>, length_ctx: TransformCtx,
    node: &WebCore, origin: BackgroundClip, clip: BackgroundClip,
    attachment: crate::types::BackgroundAttachment, sx: f32, sy: f32,
    fallback_origin: Rect, fallback_clip: Rect, radii: [f32; 4], radii_y: [f32; 4],
    blend_mode: u8, image_rendering: crate::types::ImageRendering,
) {
    // Fixed/local areas are already resolved by the caller; only scroll
    // backgrounds are assembled onto a virtual inline strip here.
    if attachment != crate::types::BackgroundAttachment::Scroll || clip == BackgroundClip::Text {
        push_background_image_paint(list, layer, length_ctx, fallback_origin,
            fallback_clip, radii, radii_y, blend_mode, image_rendering);
        return;
    }
    let fixed_aspect_size = match layer.size {
        BackgroundSize::Cover | BackgroundSize::Contain => true,
        BackgroundSize::Auto => layer.ratio_only,
        BackgroundSize::Explicit => layer.size_w.is_auto() != layer.size_h.is_auto(),
    };
    let handled = inline_background_image_areas(node, origin, clip, sx, sy,
        |area, clipping, sizing, left, right| {
            let mut rx = radii;
            let mut ry = radii_y;
            if !left { rx[0] = 0.0; rx[3] = 0.0; ry[0] = 0.0; ry[3] = 0.0; }
            if !right { rx[1] = 0.0; rx[2] = 0.0; ry[1] = 0.0; ry[2] = 0.0; }
            push_background_image_paint_sized(list, BackgroundImagePaint {
                source: layer.source.clone(),
                ratio_only: layer.ratio_only, resolution: layer.resolution, size: layer.size,
                size_w: layer.size_w, size_h: layer.size_h, position_x: layer.position_x,
                position_y: layer.position_y, repeat: layer.repeat,
            }, length_ctx, area, clipping, rx, ry, blend_mode, image_rendering,
                fixed_aspect_size.then_some(sizing));
        });
    if !handled {
        push_background_image_paint(list, layer, length_ctx, fallback_origin,
            fallback_clip, radii, radii_y, blend_mode, image_rendering);
    }
}

fn resolved_background_gradient(style: &ComputedStyle, ctx: TransformCtx, origin: Rect) -> GradientPaint {
    #[cfg(test)]
    INLINE_GRADIENT_RESOLUTIONS.with(|count| count.set(count.get() + 1));
    let rect = background_gradient_rect(style.background_size,
        &style.background_size_w, &style.background_size_h,
        &style.background_position_x, &style.background_position_y,
        ctx, origin, style.background_repeat);
    let radial_center_x = style.gradient_radial_position_x.resolve_vp(
        ctx.font_px, rect.w, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h);
    let radial_center_y = style.gradient_radial_position_y.resolve_vp(
        ctx.font_px, rect.h, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h);
    let (radial_radius_x, radial_radius_y, radial_solid) = radial_gradient_used_radii(
        RadialGradientInput {
            gradient_radial_shape: style.gradient_radial_shape,
            gradient_radial_size: style.gradient_radial_size,
            gradient_radial_radius_x: &style.gradient_radial_radius_x,
            gradient_radial_radius_y: &style.gradient_radial_radius_y,
        }, rect.w, rect.h, radial_center_x, radial_center_y, ctx);
    let mut stops = crate::css::resolve_gradient_color_stops_in_space(
        &style.rare().gradient_stops,
        gradient_line_length(style.gradient_type, style.gradient_direction,
            style.gradient_angle, rect, radial_radius_x),
        ctx, style.rare().gradient_interpolation);
    if style.gradient_type.paint_kind() == 2 && radial_solid {
        if let Some(&(color, _)) = stops.last() {
            stops.clear();
            stops.push((color, 0.0));
        }
    }
    GradientPaint { rect, gradient_type: style.gradient_type.paint_kind(),
        angle: style.gradient_angle, direction: style.gradient_direction,
        radial_center_x, radial_center_y, radial_radius_x, radial_radius_y, stops }
}

fn background_box_rect(
    which: BackgroundClip, principal: (Rect, Rect, Rect), sx: f32, sy: f32,
) -> Rect {
    let rect = match which {
        BackgroundClip::ContentBox => principal.0,
        BackgroundClip::PaddingBox | BackgroundClip::Text => principal.1,
        BackgroundClip::BorderBox => principal.2,
    };
    Rect::new(rect.x - sx, rect.y - sy, rect.w, rect.h)
}

fn text_gradient_fill(gradient: GradientPaint, background_color: Color, clip: Rect) -> PaintCmd {
    PaintCmd::PushTextGradient { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
        rect: gradient.rect, clip, background_color, gradient_type: gradient.gradient_type,
        angle: gradient.angle, direction: gradient.direction,
        radial_center_x: gradient.radial_center_x, radial_center_y: gradient.radial_center_y,
        radial_radius_x: gradient.radial_radius_x, radial_radius_y: gradient.radial_radius_y,
        stops: gradient.stops,
    }
}

fn background_color_layer(style: &ComputedStyle) -> (crate::types::BackgroundAttachment, BackgroundClip, BackgroundClip) {
    style.rare().additional_background_layers.last()
        .map(|layer| (layer.attachment, layer.origin, layer.clip))
        .unwrap_or((style.background_attachment, style.background_origin, style.background_clip))
}

fn has_text_background_gradient(style: &ComputedStyle) -> bool {
    style.background_clip == BackgroundClip::Text
        && style.gradient_type != GradientType::None && !style.rare().gradient_stops.is_empty()
}

fn text_background_color(style: &ComputedStyle) -> Color {
    if background_color_layer(style).2 == BackgroundClip::Text { style.background_color }
    else { Color::TRANSPARENT }
}

fn has_text_background_fill(style: &ComputedStyle) -> bool {
    has_text_background_gradient(style) || text_background_color(style).a > 0
}

fn text_background_paint_space(style: &ComputedStyle, space: BackgroundPaintSpace) -> BackgroundPaintSpace {
    // Attachment anchors images, not colors. A solid glyph fill uses the
    // physical painting rectangle, including when its layer specifies fixed.
    if !has_text_background_gradient(style) && space == BackgroundPaintSpace::Viewport {
        BackgroundPaintSpace::Scroll
    } else { space }
}

// Geometry and fill only. Admission, clipping and effects belong to the caller.
fn resolved_text_background_fill(
    style: &ComputedStyle, ctx: TransformCtx, origin: Rect, clip: Rect,
) -> Option<PaintCmd> {
    let color = text_background_color(style);
    if has_text_background_gradient(style) {
        return Some(text_gradient_fill(resolved_background_gradient(style, ctx, origin),
            color, clip));
    }
    (color.a > 0).then(|| PaintCmd::PushTextGradient { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
        rect: clip, clip, background_color: Color::TRANSPARENT, gradient_type: 1,
        angle: 90.0, direction: crate::types::GradientDirection::Angle(90.0),
        radial_center_x: 0.0, radial_center_y: 0.0,
        radial_radius_x: 1.0, radial_radius_y: 1.0,
        stops: vec![(color, 0.0), (color, 1.0)],
    })
}

fn resolved_background_layer_gradient(layer: &BackgroundLayer, ctx: TransformCtx, origin: Rect) -> GradientPaint {
    let rect = background_gradient_rect(layer.size, &layer.size_w, &layer.size_h,
        &layer.position_x, &layer.position_y, ctx, origin, layer.repeat);
    let radial_center_x = layer.gradient_radial_position_x.resolve_vp(
        ctx.font_px, rect.w, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h);
    let radial_center_y = layer.gradient_radial_position_y.resolve_vp(
        ctx.font_px, rect.h, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h);
    let (radial_radius_x, radial_radius_y, radial_solid) = radial_gradient_used_radii(
        RadialGradientInput { gradient_radial_shape: layer.gradient_radial_shape,
            gradient_radial_size: layer.gradient_radial_size,
            gradient_radial_radius_x: &layer.gradient_radial_radius_x,
            gradient_radial_radius_y: &layer.gradient_radial_radius_y },
        rect.w, rect.h, radial_center_x, radial_center_y, ctx);
    let mut stops = crate::css::resolve_gradient_color_stops_in_space(&layer.gradient_stops,
        gradient_line_length(layer.gradient_type, layer.gradient_direction, layer.gradient_angle, rect, radial_radius_x),
        ctx, layer.gradient_interpolation);
    if layer.gradient_type.paint_kind() == 2 && radial_solid {
        if let Some(&(color, _)) = stops.last() { stops.clear(); stops.push((color, 0.0)); }
    }
    GradientPaint { rect, gradient_type: layer.gradient_type.paint_kind(), angle: layer.gradient_angle,
        direction: layer.gradient_direction, radial_center_x, radial_center_y, radial_radius_x, radial_radius_y, stops }
}

fn inline_fragment_radii(mut x: [f32; 4], mut y: [f32; 4], left: bool, right: bool) -> ([f32; 4], [f32; 4]) {
    if !left { x[0] = 0.0; x[3] = 0.0; y[0] = 0.0; y[3] = 0.0; }
    if !right { x[1] = 0.0; x[2] = 0.0; y[1] = 0.0; y[2] = 0.0; }
    (x, y)
}

fn push_inline_background_gradient(
    list: &mut DisplayList, node: &WebCore, origin: BackgroundClip, clip: BackgroundClip,
    attachment: crate::types::BackgroundAttachment, sx: f32, sy: f32,
    radii: [f32; 4], radii_y: [f32; 4], repeat: BackgroundRepeat, blend_mode: u8,
    mut resolve: impl FnMut(Rect) -> GradientPaint,
) -> bool {
    if clip == BackgroundClip::Text || attachment != crate::types::BackgroundAttachment::Scroll { return false; }
    let mut relative = std::collections::HashMap::<(u32, u32), GradientPaint>::new();
    inline_background_image_areas(node, origin, clip, sx, sy, |area, clipping, _, left, right| {
        let gradient = relative.entry((area.w.to_bits(), area.h.to_bits()))
            .or_insert_with(|| resolve(Rect::new(0.0, 0.0, area.w, area.h)));
        let (radii, radii_y) = inline_fragment_radii(radii, radii_y, left, right);
        let (repeat_x_mode, repeat_y_mode) = repeat.axis_modes();
        list.push(PaintCmd::Gradient { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
            rect: Rect::new(area.x + gradient.rect.x, area.y + gradient.rect.y, gradient.rect.w, gradient.rect.h),
            container: area, clip: clipping, repeat_x_mode, repeat_y_mode,
            gradient_type: gradient.gradient_type, angle: gradient.angle, direction: gradient.direction,
            radial_center_x: gradient.radial_center_x, radial_center_y: gradient.radial_center_y,
            radial_radius_x: gradient.radial_radius_x, radial_radius_y: gradient.radial_radius_y,
            stops: gradient.stops.clone(), radii, radii_y, opacity: 1.0, blend_mode,
        });
    })
}

fn gradient_line_length(
    kind: GradientType,
    direction: crate::types::GradientDirection,
    angle: f32,
    rect: Rect,
    radial_radius_x: f32,
) -> f32 {
    if kind.is_conic() {
        return 1.0;
    }
    if kind.is_radial() {
        return radial_radius_x;
    }
    let angle = match direction {
        crate::types::GradientDirection::Angle(_) => angle.to_radians(),
        crate::types::GradientDirection::Corner { x, y } => {
            (x as f32 * rect.w).atan2(-(y as f32 * rect.h))
        }
    };
    (rect.w * angle.sin()).abs() + (rect.h * angle.cos()).abs()
}

fn rounded_background_size(
    size: (f32, f32),
    area: Rect,
    repeat: BackgroundRepeat,
    auto_size: (bool, bool),
    has_ratio: bool,
) -> (f32, f32) {
    let (round_x, round_y) = match repeat {
        BackgroundRepeat::Round => (true, true),
        BackgroundRepeat::TwoValue(x, y) => (
            x == BackgroundRepeatAxis::Round, y == BackgroundRepeatAxis::Round,
        ),
        _ => (false, false),
    };
    let round = |tile: f32, length: f32| {
        if tile > 0.0 && length > 0.0 { length / (length / tile).round().max(1.0) }
        else { tile }
    };
    let (mut w, mut h) = size;
    if round_x { w = round(w, area.w); }
    if round_y { h = round(h, area.h); }
    if has_ratio && size.0 > 0.0 && size.1 > 0.0 {
        if round_x && !round_y && auto_size.1 { h = size.1 * w / size.0; }
        if round_y && !round_x && auto_size.0 { w = size.0 * h / size.1; }
    }
    (w, h)
}

#[test]
fn background_round_size_precedes_position_and_preserves_auto_ratio() {
    let area = Rect::new(20.0, 10.0, 100.0, 40.0);
    let repeat = BackgroundRepeat::TwoValue(BackgroundRepeatAxis::Round, BackgroundRepeatAxis::NoRepeat);
    let (w, h) = rounded_background_size((30.0, 15.0), area, repeat, (false, true), true);
    assert!((w - 100.0 / 3.0).abs() < 0.01);
    assert!((h - 50.0 / 3.0).abs() < 0.01);
    let (_, h) = rounded_background_size((30.0, 15.0), area, repeat, (false, true), false);
    assert_eq!(h, 15.0, "gradients have no natural aspect ratio");
    let rect = background_gradient_rect(
        BackgroundSize::Explicit, &CssLength::Px(30.0), &CssLength::Px(15.0),
        &CssLength::Percent(50.0), &CssLength::Percent(50.0),
        TransformCtx::default(), area, repeat,
    );
    assert!((rect.x - (area.x + (area.w - rect.w) / 2.0)).abs() < 0.01);
    assert_eq!(rect.y, 22.5);
}

pub(super) fn background_gradient_rect(
    size: BackgroundSize,
    size_w: &CssLength,
    size_h: &CssLength,
    position_x: &CssLength,
    position_y: &CssLength,
    length_ctx: TransformCtx,
    bg_origin_rect: Rect,
    repeat: BackgroundRepeat,
) -> Rect {
    let ow = bg_origin_rect.w;
    let oh = bg_origin_rect.h;
    let resolve = |value: &CssLength, basis| value.resolve_vp(
        length_ctx.font_px, basis, length_ctx.root_font_px,
        length_ctx.viewport_w, length_ctx.viewport_h,
    );
    let (draw_w, draw_h) = match size {
        BackgroundSize::Cover | BackgroundSize::Contain | BackgroundSize::Auto => (ow, oh),
        BackgroundSize::Explicit => {
            let w_auto = size_w.is_auto();
            let h_auto = size_h.is_auto();
            let draw_w = if w_auto {
                ow
            } else {
                resolve(size_w, ow)
            };
            let draw_h = if h_auto {
                oh
            } else {
                resolve(size_h, oh)
            };
            (draw_w, draw_h)
        }
    };
    let (draw_w, draw_h) = rounded_background_size(
        (draw_w, draw_h), bg_origin_rect, repeat, (false, false), false,
    );
    let x = bg_origin_rect.x + resolve(position_x, ow - draw_w);
    let y = bg_origin_rect.y + resolve(position_y, oh - draw_h);
    Rect::new(x, y, draw_w.max(0.0), draw_h.max(0.0))
}

fn root_font_size_px(root: &WebCore) -> f32 {
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    root.style.font_size_px(initial, initial)
}

#[derive(Clone, Copy)]
struct CanvasBackground<'a> {
    root: &'a WebCore,
    source: Option<&'a WebCore>,
    area: Rect,
}

impl<'a> CanvasBackground<'a> {
    fn source(root: &'a WebCore) -> Option<&'a WebCore> {
        let has_image = |style: &ComputedStyle| {
            !style.background_image_url.is_empty() || style.gradient_type != GradientType::None
                || style.rare().additional_background_layers.iter().any(|layer|
                    !layer.image_url.is_empty() || layer.gradient_type != GradientType::None)
        };
        if root.used_display() == Display::None {
            None
        } else if root.tag == "html" && root.style.background_color.a == 0 && !has_image(&root.style)
            && !root.style.has_containment() {
            let body = root.children.iter().find(|child| child.tag == "body");
            if body.is_some_and(|body| body.style.has_containment()) {
                Some(root)
            } else {
                body.filter(|body| body.used_display() != Display::None)
            }
        } else {
            Some(root)
        }
    }

    fn new(root: &'a WebCore, viewport_w: f32, viewport_h: f32) -> Self {
        Self { root, source: Self::source(root), area: Rect::new(0.0, 0.0,
            crate::types::Document::scroll_width(root).max(viewport_w),
            crate::types::Document::scroll_height(root).max(viewport_h)) }
    }

    fn body_id(self) -> Option<u32> {
        self.source.filter(|source| !std::ptr::eq(*source, self.root)).map(|source| source.node_id)
    }
}

pub(super) fn canvas_background_color(root: &WebCore) -> Option<Color> {
    CanvasBackground::source(root).map(|source| source.style.background_color)
        .filter(|color| color.a > 0)
}

/// Source identities omitted by the geometry scaffold. The preparation owner
/// supplies these from the same validated source revision, never from geometry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VisibleCheckpointCanvas {
    pub root_is_html: bool,
    pub body_node_id: Option<u32>,
}

fn checkpoint_body_style<'a>(
    snapshot: &'a crate::layout::preparation::VisibleGeometrySnapshot,
    canvas: VisibleCheckpointCanvas,
) -> Option<(u32, &'a ComputedStyle)> {
    let id = canvas.body_node_id?;
    snapshot.scaffolds.iter().find(|s| s.path.len() == 1 && s.node_id == id)
        .map(|s| (id, s.style.as_ref()))
        .or_else(|| snapshot.completed.iter().find(|s| s.path.len() == 1 && s.node.node_id == id && s.node.tag == "body")
            .map(|s| (id, s.node.style.as_ref())))
}

/// Record only certified complete subtrees. Scaffold extents are never invented
/// and this entry has no Document/root from which to discover an unfinished tail.
pub(super) fn build_visible_checkpoint(
    snapshot: &crate::layout::preparation::VisibleGeometrySnapshot,
    canvas: VisibleCheckpointCanvas,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>,
) -> Option<DisplayList> {
    let _glyph_paints = super::glyph_paint_cache::Recording::begin();
    let root = snapshot.scaffolds.first()?;
    let band = snapshot.visible_band;
    if !root.path.is_empty() || snapshot.completed.is_empty()
        || ![band.x, band.y, band.w, band.h].into_iter().all(f32::is_finite)
        || band.x < 0.0 || band.y < 0.0 || band.w <= 0.0 || band.h <= 0.0
        || (!canvas.root_is_html && root.style.background_color.a > 0)
    { return None; }
    let body = checkpoint_body_style(snapshot, canvas);
    if canvas.body_node_id.is_some() && body.is_none() { return None; }
    let propagated_body = if canvas.root_is_html && root.style.background_color.a == 0 {
        body.filter(|(_, style)| style.background_color.a > 0)
    } else { None };
    let mut bounds = std::collections::HashMap::new();
    for subtree in &snapshot.completed { collect_subtree_paint_bounds(&subtree.node, &mut bounds); }
    let mut z_subtrees = std::collections::HashMap::new();
    for subtree in &snapshot.completed { index_z_subtrees(&subtree.node, &mut z_subtrees); }
    // SVG/source references are outside the admitted preparation contract.
    let svg_ids = std::collections::HashMap::new();
    let svg_masks = std::collections::HashMap::new();
    let mut ctx = BuildContext {
        background_transform_capture: false,
        root_style: &root.style,
        raster_scale: 1.0,
        mask_sample_clip: band,
        background_positions: None,
        z_subtrees: Some(&z_subtrees),
        collapsed_table: false, selection: &[], selection_parent: None, selection_owner: None,
        deferred_inline_text: None,
        inline_background_pass: false, inline_backgrounds_prepainted: false,
        line_floats_prepainted: false,
        svg_ids: &svg_ids, svg_masks: &svg_masks, svg_ids_fingerprint: 0, subtree_bounds: Some(&bounds),
        scroll_x: 0.0, scroll_y: 0.0, sticky_scroll_x: band.x, sticky_scroll_y: band.y,
        sticky_scroll_container: None, sticky_containing_block: None,
        hovered_id, active_id, visited_hrefs, base_url, clip: band, paint_clip: band,
        descendant_paint_may_escape: false, suppress_deferred_z_descendants: false,
        viewport_overflow_body: None, canvas_background_body: propagated_body.map(|(id, _)| id),
        canvas_background: None,
        font_system,
        font_fingerprint: super::svg_raster_cache::font_fingerprint(font_system.map(|fonts| unsafe { &*fonts })),
        transform_ctx: crate::types::TransformCtx {
            font_px: match root.style.font_size { CssLength::Px(v) => v, _ => return None },
            root_font_px: match root.style.font_size { CssLength::Px(v) => v, _ => return None },
            viewport_w: band.w, viewport_h: band.h,
        },
    };
    let mut list = DisplayList::new();
    let fill = |list: &mut DisplayList, rect: Rect, color: Color| {
        if color.a > 0 && rect.w > 0.0 && rect.h > 0.0 {
            list.push(PaintCmd::FillRect { rect, color, radius: [0.0; 4], radius_y: [0.0; 4] });
        }
    };
    if canvas.root_is_html {
        // The document canvas includes certified overflow, not merely the
        // visible band. Clipping its fill there introduces an antialiased edge
        // absent from canonical painting when a completed child continues below.
        let canvas_area = Rect::new(0.0, 0.0,
            snapshot.completed.iter().map(|subtree|
                crate::types::Document::scroll_width(&subtree.node))
                .fold(band.right().max(root.content_width), f32::max),
            snapshot.completed.iter().map(|subtree|
                crate::types::Document::scroll_height(&subtree.node))
                .fold(band.bottom(), f32::max));
        if let Some((_, style)) = propagated_body { fill(&mut list, canvas_area, style.background_color); }
        else { fill(&mut list, canvas_area, root.style.background_color); }
    }
    let mut path = Vec::new();
    let mut bottom = 0.0;
    let mut width = f32::INFINITY;
    let mut subtrees = snapshot.completed.iter();
    let mut ids = std::collections::HashSet::new();
    // Completed child placement proves a lower bound for auto-height ancestors.
    // Fixed-height scaffolds bound that contribution to their exact own height.
    let mut background_bottoms = vec![0.0; snapshot.scaffolds.len()];
    let mut nested_bottom: Option<f32> = None;
    for (level, scaffold) in snapshot.scaffolds.iter().enumerate().rev() {
        let child_bottom = snapshot.completed.iter()
            .filter(|subtree| subtree.path.len() == scaffold.path.len() + 1
                && subtree.path.starts_with(&scaffold.path))
            .map(|subtree| subtree.node.layout.margin_rect.bottom())
            .fold(scaffold.content_y, f32::max);
        let known_bottom = match scaffold.style.height {
            CssLength::Px(height) => scaffold.content_y + height,
            CssLength::Auto => child_bottom.max(nested_bottom.unwrap_or(scaffold.content_y)),
            _ => return None,
        };
        if !known_bottom.is_finite() { return None; }
        background_bottoms[level] = known_bottom;
        nested_bottom = Some(known_bottom);
    }
    for (level, scaffold) in snapshot.scaffolds.iter().enumerate() {
        // Mirror the scaffold's effect-free contract, not a general CSS renderer.
        let s = scaffold.style.as_ref();
        let mut plain = ComputedStyle::default();
        plain.display = Display::Block;
        plain.local_inherited_properties = s.local_inherited_properties;
        plain.is_flex_or_grid_item = s.is_flex_or_grid_item;
        plain.width = s.width.clone(); plain.height = s.height.clone();
        plain.color = s.color; plain.background_color = s.background_color;
        plain.font_family = s.font_family.clone(); plain.font_size = s.font_size.clone();
        plain.font_weight = s.font_weight; plain.font_style = s.font_style;
        if s != &plain || scaffold.path != path || scaffold.node_id == 0 || !ids.insert(scaffold.node_id)
            || !(s.width.is_auto() || matches!(s.width, CssLength::Px(w) if w.is_finite() && w > 0.0))
            || !(s.height.is_auto() || matches!(s.height, CssLength::Px(h) if h.is_finite() && h > 0.0))
            || !matches!(s.font_size, CssLength::Px(f) if f.is_finite() && f > 0.0)
            || ![scaffold.content_x, scaffold.content_y, scaffold.content_width].into_iter().all(f32::is_finite)
            || scaffold.content_x != 0.0 || scaffold.content_y != bottom
            || scaffold.content_width <= 0.0 || scaffold.content_width > width
            || band.right() > scaffold.content_width
            || (level > 0 && !s.height.is_auto()
                && !matches!(s.height, CssLength::Px(h) if h.is_finite() && scaffold.content_y + h >= band.bottom()))
        { return None; }
        width = scaffold.content_width;
        ctx.transform_ctx.font_px = match s.font_size { CssLength::Px(px) => px, _ => return None };
        if level > 0 && ctx.canvas_background_body != Some(scaffold.node_id) {
            // Keep canonical raster phase at fractional viewport edges while
            // painting no farther than the certified ancestor extent.
            fill(&mut list, Rect::new(scaffold.content_x, scaffold.content_y,
                scaffold.content_width,
                (background_bottoms[level] - scaffold.content_y).max(0.0)), s.background_color);
        }
        for index in 0..scaffold.completed_children {
            let subtree = subtrees.next()?;
            let mut expected = scaffold.path.clone(); expected.push(index);
            let r = subtree.node.layout.margin_rect;
            if subtree.path != expected
                || !crate::layout::preparation::checkpoint_complete(&subtree.node)
                || !crate::layout::preparation::completed_placement_closed(&subtree.node)
                || !crate::layout::preparation::checkpoint_subtree_ids(&subtree.node, &mut ids)
                || ![r.x, r.y, r.w, r.h].into_iter().all(f32::is_finite)
                || r.x != scaffold.content_x || r.y != bottom || r.w < 0.0 || r.h < 0.0
                || r.right() > scaffold.content_x + width
                || subtree.node.layout.layout_dirty || subtree.node.layout.intrinsic_dirty
                || subtree.node.has_dirty_layout_descendant
            { return None; }
            build_for_box(&subtree.node, &mut list, &ctx);
            bottom = r.bottom();
        }
        path = scaffold.path.clone(); path.push(scaffold.completed_children);
    }
    if subtrees.next().is_some() || band.bottom() > bottom { return None; }
    Some(list)
}

/// Build a display list from a laid-out box tree.
pub fn build_display_list(root: &WebCore, viewport_w: f32, viewport_h: f32) -> DisplayList {
    let _glyph_paints = super::glyph_paint_cache::Recording::begin();
    let z_subtrees = recording_z_subtrees(root);
    let (svg_ids, svg_masks) = crate::svg::paint::document_svg_resources(root);
    let svg_ids_fingerprint = super::svg_raster_cache::document_ids_fingerprint(&svg_ids);
    let visited = std::collections::HashSet::new();
    // Use full document extent as clip — viewport culling is done at replay time.
    // Building with viewport clip causes scrolled-to content to be missing.
    let doc_h = crate::types::Document::scroll_height(root).max(viewport_h);
    let canvas = CanvasBackground::new(root, viewport_w, viewport_h);
    let ctx = BuildContext {
        background_transform_capture: false,
        root_style: &root.style,
        raster_scale: 1.0,
        mask_sample_clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        background_positions: None,
        z_subtrees: Some(&z_subtrees),
        selection: &[],
        collapsed_table: false,
        selection_parent: None,
        selection_owner: None,
        deferred_inline_text: None,
        inline_background_pass: false,
        inline_backgrounds_prepainted: false,
        line_floats_prepainted: false,
        scroll_x: 0.0,
        scroll_y: 0.0,
        sticky_scroll_x: 0.0,
        sticky_scroll_y: 0.0,
        sticky_scroll_container: None,
        sticky_containing_block: None,
        hovered_id: 0,
        active_id: 0,
        visited_hrefs: &visited,
        svg_ids: &svg_ids,
        svg_masks: &svg_masks,
        svg_ids_fingerprint,
        subtree_bounds: None,
        base_url: "",
        clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        paint_clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        descendant_paint_may_escape: false,
        suppress_deferred_z_descendants: false,
        viewport_overflow_body: crate::types::Document::viewport_overflow_body(root),
        canvas_background_body: canvas.body_id(),
        canvas_background: Some(canvas),
        font_system: None,
        font_fingerprint: 0,
        transform_ctx: crate::types::TransformCtx {
            // The root box's font size IS the root font size — `rem`.
            font_px: root_font_size_px(root),
            root_font_px: root_font_size_px(root),
            viewport_w,
            viewport_h,
        },
    };
    let mut list = DisplayList::new();
    build_for_box(root, &mut list, &ctx);
    list
}

/// Build with full context (scroll, hover, etc.).
pub fn build_display_list_full(
    root: &WebCore,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
) -> DisplayList {
    build_display_list_full_with_font_system(
        root,
        viewport_w,
        viewport_h,
        scroll_x,
        scroll_y,
        hovered_id,
        active_id,
        visited_hrefs,
        base_url,
        None,
    )
}

pub fn build_display_list_full_with_font_system(
    root: &WebCore,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>,
) -> DisplayList {
    build_display_list_context(root, root, true, viewport_w, viewport_h, scroll_x,
        scroll_y, hovered_id, active_id, visited_hrefs, base_url, font_system)
}

pub(super) fn build_display_list_subtree_with_font_system(
    node: &WebCore,
    document_root: &WebCore,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>,
) -> DisplayList {
    build_display_list_context(node, document_root, false, viewport_w, viewport_h,
        scroll_x, scroll_y, hovered_id, active_id, visited_hrefs, base_url, font_system)
}

fn build_display_list_context(
    node: &WebCore,
    document_root: &WebCore,
    document_canvas: bool,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>,
) -> DisplayList {
    let _font_resources = recording_font_pass(font_system);
    let _glyph_paints = super::glyph_paint_cache::Recording::begin();
    let z_subtrees = recording_z_subtrees(node);
    let doc_h = crate::types::Document::scroll_height(document_root).max(viewport_h);
    let canvas = document_canvas.then(|| CanvasBackground::new(document_root, viewport_w, viewport_h));
    let (svg_ids, svg_masks) = crate::svg::paint::document_svg_resources(document_root);
    let svg_ids_fingerprint = super::svg_raster_cache::document_ids_fingerprint(&svg_ids);
    let ctx = BuildContext {
        background_transform_capture: false,
        root_style: &document_root.style,
        raster_scale: 1.0,
        mask_sample_clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        background_positions: None,
        z_subtrees: Some(&z_subtrees),
        selection: &[],
        collapsed_table: false,
        selection_parent: None,
        selection_owner: None,
        deferred_inline_text: None,
        inline_background_pass: false,
        inline_backgrounds_prepainted: false,
        line_floats_prepainted: false,
        // ⛔ The list is built in DOCUMENT coordinates so replay can translate
        // it to any scroll position. The caller's scroll is kept only for
        // `position: sticky`, whose position genuinely depends on it.
        scroll_x: 0.0,
        scroll_y: 0.0,
        sticky_scroll_x: scroll_x,
        sticky_scroll_y: scroll_y,
        sticky_scroll_container: None,
        sticky_containing_block: None,
        hovered_id,
        active_id,
        visited_hrefs,
        svg_ids: &svg_ids,
        svg_masks: &svg_masks,
        svg_ids_fingerprint,
        subtree_bounds: None,
        base_url,
        clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        paint_clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        descendant_paint_may_escape: false,
        suppress_deferred_z_descendants: false,
        viewport_overflow_body: if document_canvas { crate::types::Document::viewport_overflow_body(document_root) } else { None },
        canvas_background_body: canvas.and_then(|canvas| canvas.body_id()),
        canvas_background: canvas,
        font_system,
        font_fingerprint: super::svg_raster_cache::font_fingerprint(
            font_system.map(|fonts| unsafe { &*fonts }),
        ),
        transform_ctx: crate::types::TransformCtx {
            // The root box's font size IS the root font size — `rem`.
            font_px: root_font_size_px(document_root),
            root_font_px: root_font_size_px(document_root),
            viewport_w,
            viewport_h,
        },
    };
    let mut list = DisplayList::new();
    build_for_box(node, &mut list, &ctx);

    list
}

fn paint_may_escape_layout_bounds(node: &WebCore) -> bool {
    matches!(node.style.position, Position::Absolute | Position::Fixed | Position::Sticky)
        || (!node.style.transform.is_empty() && node.style.transform != "none")
        || !node.style.css_transform.ops.is_empty()
        || !node.style.css_translate.ops.is_empty()
        || !node.style.css_rotate.ops.is_empty()
        || !node.style.css_scale.ops.is_empty()
        || (node.transform_applies() && node.style.will_change_transform)
        || node.style.box_shadow.iter().any(|shadow| !shadow.inset && shadow.color.a != 0)
        || node.style.text_shadow.iter().any(|shadow| shadow.color.a != 0)
        || (node.style.outline_style != BorderStyle::None
            && node.style.outline_color.a != 0)
        || !node.style.rare().filter.is_empty()
        || !node.style.rare().backdrop_filter.is_empty()
}

fn collect_subtree_paint_bounds(
    node: &WebCore,
    bounds: &mut std::collections::HashMap<usize, Option<Rect>>,
) -> Option<Rect> {
    let key = node as *const WebCore as usize;
    if node.used_display() == Display::None || !node.style.visibility
        || (node.used_display() != Display::Contents && node.style.opacity <= 0.0)
    {
        bounds.insert(key, Some(Rect::default()));
        return Some(Rect::default());
    }

    let mut extent = (!paint_may_escape_layout_bounds(node)).then_some(node.layout.border_rect);
    for child in node.rendered_children() {
        let child_extent = collect_subtree_paint_bounds(child, bounds);
        extent = match (extent, child_extent) {
            (Some(a), Some(b)) => {
                let x = a.x.min(b.x);
                let y = a.y.min(b.y);
                let right = a.right().max(b.right());
                let bottom = a.bottom().max(b.bottom());
                Some(Rect::new(x, y, right - x, bottom - y))
            }
            _ => None,
        };
    }
    bounds.insert(key, extent);
    extent
}

/// Build a display list for a scroll-local paint band.
///
/// Commands remain in document coordinates so replay still scroll-translates the
/// list. The band only limits which boxes emit paint commands; child traversal is
/// preserved for overflow-visible and positioned descendants.
pub fn build_display_list_viewport(
    root: &WebCore,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    paint_top: f32,
    paint_bottom: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
) -> DisplayList {
    build_display_list_viewport_with_font_system(
        root,
        viewport_w,
        viewport_h,
        scroll_x,
        scroll_y,
        paint_top,
        paint_bottom,
        hovered_id,
        active_id,
        visited_hrefs,
        base_url,
        None,
    )
}

pub fn build_display_list_viewport_with_font_system(
    root: &WebCore,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    paint_top: f32,
    paint_bottom: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>,
) -> DisplayList {
    build_display_list_viewport_with_selection(root, viewport_w, viewport_h, scroll_x, scroll_y,
        paint_top, paint_bottom, hovered_id, active_id, visited_hrefs, base_url, font_system, &[])
}

pub(super) fn build_display_list_viewport_with_selection(
    root: &WebCore,
    viewport_w: f32,
    viewport_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    paint_top: f32,
    paint_bottom: f32,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>,
    base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>,
    selection: &[(u32, usize, usize)],
) -> DisplayList {
    build_display_list_viewport_selected(root, viewport_w, viewport_h, scroll_x, scroll_y,
        paint_top, paint_bottom, hovered_id, active_id, visited_hrefs, base_url,
        font_system, selection, None, 1.0)
}

pub(super) fn build_display_list_with_background_positions(
    root: &WebCore, viewport_w: f32, viewport_h: f32, scroll_x: f32, scroll_y: f32,
    paint_top: f32, paint_bottom: f32, hovered_id: u32, active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>, base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>, selection: &[(u32, usize, usize)],
    animation_samples: Option<&std::collections::HashMap<u32, Vec<(String, String)>>>,
    raster_scale: f32,
) -> (DisplayList, Vec<super::background_position::RecordedBackgroundPosition>) {
    let Some(animation_samples) = animation_samples else {
        return (build_display_list_viewport_selected(root, viewport_w, viewport_h,
            scroll_x, scroll_y, paint_top, paint_bottom, hovered_id, active_id,
            visited_hrefs, base_url, font_system, selection, None, raster_scale), Vec::new());
    };
    let slots = std::cell::RefCell::new(Vec::new());
    let list = build_display_list_viewport_selected(root, viewport_w, viewport_h, scroll_x, scroll_y,
        paint_top, paint_bottom, hovered_id, active_id, visited_hrefs, base_url,
        font_system, selection, Some((&slots, animation_samples)), raster_scale);
    (list, slots.into_inner())
}

fn build_display_list_viewport_selected(
    root: &WebCore, viewport_w: f32, viewport_h: f32, scroll_x: f32, scroll_y: f32,
    paint_top: f32, paint_bottom: f32, hovered_id: u32, active_id: u32,
    visited_hrefs: &std::collections::HashSet<String>, base_url: &str,
    font_system: Option<*mut cosmic_text::FontSystem>, selection: &[(u32, usize, usize)],
    background_positions: Option<(&std::cell::RefCell<Vec<super::background_position::RecordedBackgroundPosition>>,
        &std::collections::HashMap<u32, Vec<(String, String)>>)>,
    raster_scale: f32,
) -> DisplayList {
    let doc_h = crate::types::Document::scroll_height(root).max(viewport_h);
    let _glyph_paints = super::glyph_paint_cache::Recording::begin();
    let canvas = CanvasBackground::new(root, viewport_w, viewport_h);
    let (svg_ids, svg_masks) = crate::svg::paint::document_svg_resources(root);
    let svg_ids_fingerprint = super::svg_raster_cache::document_ids_fingerprint(&svg_ids);
    let mut subtree_bounds = std::collections::HashMap::new();
    let _font_resources = recording_font_pass(font_system);
    collect_subtree_paint_bounds(root, &mut subtree_bounds);
    let z_subtrees = recording_z_subtrees(root);
    let paint_top = paint_top.max(0.0);
    let paint_bottom = paint_bottom.max(paint_top).min(doc_h.max(viewport_h));
    let paint_clip = Rect::new(
        0.0,
        paint_top,
        viewport_w,
        (paint_bottom - paint_top).max(0.0),
    );
    let ctx = BuildContext {
        background_transform_capture: false,
        root_style: &root.style,
        raster_scale,
        mask_sample_clip: Rect::new(scroll_x, paint_top, viewport_w, paint_clip.h),
        background_positions,
        z_subtrees: Some(&z_subtrees),
        selection,
        collapsed_table: false,
        selection_parent: None,
        selection_owner: None,
        deferred_inline_text: None,
        inline_background_pass: false,
        inline_backgrounds_prepainted: false,
        line_floats_prepainted: false,
        scroll_x: 0.0,
        scroll_y: 0.0,
        sticky_scroll_x: scroll_x,
        sticky_scroll_y: scroll_y,
        sticky_scroll_container: None,
        sticky_containing_block: None,
        hovered_id,
        active_id,
        visited_hrefs,
        svg_ids: &svg_ids,
        svg_masks: &svg_masks,
        svg_ids_fingerprint,
        subtree_bounds: Some(&subtree_bounds),
        base_url,
        clip: Rect::new(0.0, 0.0, viewport_w, doc_h),
        paint_clip,
        descendant_paint_may_escape: false,
        suppress_deferred_z_descendants: false,
        viewport_overflow_body: crate::types::Document::viewport_overflow_body(root),
        canvas_background_body: canvas.body_id(),
        canvas_background: Some(canvas),
        font_system,
        font_fingerprint: super::svg_raster_cache::font_fingerprint(
            font_system.map(|fonts| unsafe { &*fonts }),
        ),
        transform_ctx: crate::types::TransformCtx {
            font_px: root_font_size_px(root),
            root_font_px: root_font_size_px(root),
            viewport_w,
            viewport_h,
        },
    };
    let mut list = DisplayList::new();
    build_for_box(root, &mut list, &ctx);

    list
}

#[derive(Clone, Copy, Debug)]
struct StickyScrollContainer {
    /// In display list coordinates (before this container's own internal scroll).
    scrollport: Rect,
}

#[inline]
fn is_scroll_container(node: &WebCore, style: &ComputedStyle) -> bool {
    let overflow = node.used_overflow_for_style(style);
    matches!(
        overflow.0,
        Overflow::Hidden | Overflow::Scroll | Overflow::Auto
    ) || matches!(
        overflow.1,
        Overflow::Hidden | Overflow::Scroll | Overflow::Auto
    )
}

#[derive(Clone, Copy)]
struct BuildContext<'a> {
    background_transform_capture: bool,
    root_style: &'a ComputedStyle,
    raster_scale: f32,
    mask_sample_clip: Rect,
    z_subtrees: Option<&'a std::collections::HashMap<usize, bool>>,
    background_positions: Option<(&'a std::cell::RefCell<Vec<super::background_position::RecordedBackgroundPosition>>,
        &'a std::collections::HashMap<u32, Vec<(String, String)>>)>,
    collapsed_table: bool,
    selection: &'a [(u32, usize, usize)],
    selection_parent: Option<&'a WebCore>,
    selection_owner: Option<(u32, usize)>,
    // Recording-local identities only: no node references or commands survive this build.
    deferred_inline_text: Option<&'a std::cell::RefCell<std::collections::HashMap<usize, Vec<PaintCmd>>>>,
    // Normal-flow inline decorations precede their containing line's text.
    inline_background_pass: bool,
    inline_backgrounds_prepainted: bool,
    line_floats_prepainted: bool,
    svg_ids: &'a std::collections::HashMap<String, &'a crate::svg::SvgNode>,
    svg_masks: &'a std::collections::HashMap<String, crate::svg::paint::SvgMaskDefinition<'a>>,
    svg_ids_fingerprint: u64,
    subtree_bounds: Option<&'a std::collections::HashMap<usize, Option<Rect>>>,
    scroll_x: f32,
    scroll_y: f32,
    /// The live scroll offset, for `position: sticky` ONLY.
    ///
    /// ⛔ `scroll_x/y` are 0 now — the list is built in DOCUMENT coordinates so
    /// one cached list can serve every scroll position. Sticky is the one
    /// scheme whose position genuinely depends on the scroll, so it needs the
    /// real value, and a page containing one has to rebuild its list when the
    /// scroll changes (see `Renderer::render`).
    sticky_scroll_x: f32,
    sticky_scroll_y: f32,
    sticky_scroll_container: Option<StickyScrollContainer>,
    sticky_containing_block: Option<Rect>,
    hovered_id: u32,
    active_id: u32,
    visited_hrefs: &'a std::collections::HashSet<String>,
    base_url: &'a str,
    clip: Rect,
    paint_clip: Rect,
    descendant_paint_may_escape: bool,
    suppress_deferred_z_descendants: bool,
    viewport_overflow_body: Option<u32>,
    canvas_background_body: Option<u32>,
    canvas_background: Option<CanvasBackground<'a>>,
    font_system: Option<*mut cosmic_text::FontSystem>,
    font_fingerprint: u64,
    /// What a `transform` needs to resolve `vw`/`vh` and `rem`. Carried on the
    /// context because the element's own box is not enough: a transform length
    /// can name the viewport.
    transform_ctx: crate::types::TransformCtx,
}

impl BuildContext<'_> {
    fn uses_viewport_overflow(&self, node: &WebCore) -> bool {
        self.viewport_overflow_body == Some(node.node_id)
            || self.canvas_background.is_some_and(|canvas| std::ptr::eq(canvas.root, node))
    }
}

fn recording_font_pass(font_system: Option<*mut cosmic_text::FontSystem>)
    -> Option<crate::layout::inline_layout::InlineShapingPass> {
    #[cfg(test)]
    if RECORDING_FONT_BASELINE.with(|baseline| baseline.get()) { return None; }
    // Recording is callback-free; resource installation remains outside this scope.
    font_system.map(|fonts| crate::layout::inline_layout::begin_inline_shaping_pass(unsafe { &*fonts }))
}

#[cfg(test)]
thread_local! {
    static RECORDING_FONT_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn measure_paint_text_width(
    ctx: &BuildContext<'_>,
    text: &str,
    font_px: f32,
    weight: crate::types::FontWeight,
    style: crate::types::FontStyle,
    font_family: &str,
    font_stretch: f32,
    font_features: Option<&cosmic_text::FontFeatures>,
) -> f32 {
    let font_system = ctx.font_system.map(|ptr| unsafe { &mut *ptr });
    if let Some(fonts) = font_system {
        return crate::layout::inline_layout::measure_text_width_fs_attrs_features(
            fonts, text, font_px, cosmic_text::Weight(weight.value()),
            match style {
                FontStyle::Italic => cosmic_text::Style::Italic,
                FontStyle::Oblique => cosmic_text::Style::Oblique,
                _ => cosmic_text::Style::Normal,
            },
            1.0, font_family,
            crate::layout::inline_layout::stretch_from_percent(font_stretch), font_features,
        );
    }
    crate::layout::inline_layout::measure_text_width_weighted(
        text,
        font_px,
        font_system,
        weight,
        style,
        1.0,
        font_family,
        font_stretch,
    )
}

fn encode_filter_ops(filters: &crate::types::CssFilters) -> Vec<(u8, f32, f32, f32, Color)> {
    use crate::types::FilterOp;
    filters
        .ops
        .iter()
        .map(|op| match op {
            FilterOp::Blur(v) => (0, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Brightness(v) => (1, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Contrast(v) => (2, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Grayscale(v) => (3, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::HueRotate(v) => (4, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Invert(v) => (5, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Opacity(v) => (6, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Saturate(v) => (7, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::Sepia(v) => (8, *v, 0.0, 0.0, Color::TRANSPARENT),
            FilterOp::DropShadow {
                dx,
                dy,
                blur,
                color,
            } => (9, *blur, *dx, *dy, *color),
        })
        .collect()
}

fn direct_child_element_has_owned_inline_text_paint(node: &WebCore) -> bool {
    for child in node.rendered_children() {
        if child.used_display() == Display::None || child.style.position == Position::Fixed {
            continue;
        }
        if child.tag != "#text" && !child.layout.line_cache.is_empty() {
            return true;
        }
    }
    false
}

fn resolved_border_radii_for_node(node: &WebCore, p: Rect, context: TransformCtx) -> ([f32; 4], [f32; 4]) {
    let root_font_px = context.root_font_px;
    let font_px = node.style.font_size_px(root_font_px, root_font_px);
    let resolve = |length: &CssLength, basis| length.resolve_vp(
        font_px, basis, root_font_px, context.viewport_w, context.viewport_h);
    let radii = [
        resolve(&node.style.border_top_left_radius, p.w),
        resolve(&node.style.border_top_right_radius, p.w),
        resolve(&node.style.border_bottom_right_radius, p.w),
        resolve(&node.style.border_bottom_left_radius, p.w),
    ];
    let radii_y = [
        resolve(&node.style.border_top_left_radius_y, p.h),
        resolve(&node.style.border_top_right_radius_y, p.h),
        resolve(&node.style.border_bottom_right_radius_y, p.h),
        resolve(&node.style.border_bottom_left_radius_y, p.h),
    ];
    crate::types::reduce_shape_box_radii(p.w, p.h, radii, radii_y)
}

fn padding_edge_radii(
    border: Rect,
    padding: Rect,
    radii: [f32; 4],
    radii_y: [f32; 4],
) -> ([f32; 4], [f32; 4]) {
    let left = (padding.x - border.x).max(0.0);
    let top = (padding.y - border.y).max(0.0);
    let right = (border.right() - padding.right()).max(0.0);
    let bottom = (border.bottom() - padding.bottom()).max(0.0);
    (
        [
            (radii[0] - left).max(0.0),
            (radii[1] - right).max(0.0),
            (radii[2] - right).max(0.0),
            (radii[3] - left).max(0.0),
        ],
        [
            (radii_y[0] - top).max(0.0),
            (radii_y[1] - top).max(0.0),
            (radii_y[2] - bottom).max(0.0),
            (radii_y[3] - bottom).max(0.0),
        ],
    )
}

fn push_inline_descendant_box_backgrounds(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext,
) {
    for child in node.rendered_children() {
        if matches!(child.used_display(), Display::None) || !child.style.visibility {
            continue;
        }

        let is_inline_text_box = child.is_element() && child.used_display() == Display::Inline
            && child.style.position == Position::Static
            && !child.is_image_element()
            && child.layout.line_cache.is_empty();
        // A deferred group must paint its own descendants' backgrounds, too.
        if is_inline_text_box && creates_stacking_context(child) { continue; }
        if is_inline_text_box {
            let background_ctx = BuildContext {
                inline_background_pass: true,
                inline_backgrounds_prepainted: false,
                ..*ctx
            };
            build_for_box(child, list, &background_ctx);
        }

        if is_inline_text_box || matches!(child.used_display(), Display::Contents) {
            push_inline_descendant_box_backgrounds(child, list, ctx);
        }
    }
}

fn is_line_float(node: &WebCore) -> bool {
    node.used_display() != Display::None
        && node.style.float != crate::types::Float::None
        && node.style.position == Position::Static
        && !creates_stacking_context(node)
}

fn collect_line_float_children<'a>(
    node: &'a WebCore,
    ancestors: &mut Vec<&'a WebCore>,
    floats: &mut Vec<(&'a WebCore, Vec<&'a WebCore>)>,
) {
    for child in node.rendered_children() {
        if is_line_float(child) {
            floats.push((child, ancestors.clone()));
        } else if child.used_display() == Display::Contents
            || (child.used_display() == Display::Inline
                && child.style.position == Position::Static
                && !creates_stacking_context(child)
                && child.layout.line_cache.is_empty()) {
            ancestors.push(child);
            collect_line_float_children(child, ancestors, floats);
            ancestors.pop();
        }
    }
}

#[inline]
fn rect_intersects(a: Rect, b: Rect) -> bool {
    a.right() >= b.x && a.x <= b.right() && a.bottom() >= b.y && a.y <= b.bottom()
}

fn inline_relative_visual_offset(root: &WebCore, path: &[usize], root_font_px: f32) -> (f32, f32) {
    let mut cur = root;
    let mut dx = 0.0;
    let mut dy = 0.0;
    for &idx in path {
        let Some(next) = cur.children.get(idx) else {
            break;
        };
        cur = next;
        if cur.style.position != Position::Relative {
            continue;
        }
        let font_px = cur.style.font_size_px(root_font_px, root_font_px);
        let containing_w = cur.layout.content_rect.w.max(root.layout.content_rect.w);
        if !cur.style.left.is_auto() {
            dx += cur.style.left.resolve(font_px, containing_w, root_font_px);
        } else if !cur.style.right.is_auto() {
            dx -= cur.style.right.resolve(font_px, containing_w, root_font_px);
        }
        if !cur.style.top.is_auto() {
            dy += cur.style.top.resolve(font_px, containing_w, root_font_px);
        } else if !cur.style.bottom.is_auto() {
            dy -= cur
                .style
                .bottom
                .resolve(font_px, containing_w, root_font_px);
        }
    }
    (dx, dy)
}

fn inline_background_is_box_painted(root: &WebCore, path: &[usize], color: Color) -> bool {
    let mut node = root;
    if node.style.background_color == color && background_color_layer(&node.style).2 != BackgroundClip::Text {
        return true;
    }
    for &index in path {
        let Some(child) = node.rendered_children().get(index) else { return false; };
        node = child;
        if node.used_display() == Display::Inline && node.style.position == Position::Static
            && node.layout.line_cache.is_empty() && node.style.background_color == color
            && background_color_layer(&node.style).2 != BackgroundClip::Text
        {
            return true;
        }
    }
    false
}

fn node_at_relative_path<'a>(root: &'a WebCore, path: &[usize]) -> Option<&'a WebCore> {
    let mut cur = root;
    for &idx in path {
        cur = cur.children.get(idx)?;
    }
    Some(cur)
}

fn effective_paint_style<'a>(node: &'a WebCore, ctx: &BuildContext<'_>) -> &'a ComputedStyle {
    if !node.style.href.is_empty() && ctx.visited_hrefs.contains(&node.style.href) {
        node.style.visited_style.as_deref().unwrap_or(&node.style)
    } else {
        &node.style
    }
}

fn text_background_source_eligible(node: &WebCore, ctx: &BuildContext<'_>) -> bool {
    !ctx.canvas_background.is_some_and(|canvas| std::ptr::eq(canvas.root, node))
        && ctx.canvas_background_body != Some(node.node_id)
}

fn decoration_paint_position(node: &WebCore, ctx: &BuildContext<'_>, sx: f32, sy: f32) -> (f32, f32) {
    if node.style.position == Position::Sticky {
        sticky_paint_position(node, sx, sy,
            ctx.sticky_scroll_container.map(|sc| sc.scrollport).unwrap_or(Rect::new(
                ctx.sticky_scroll_x, ctx.sticky_scroll_y,
                ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h)),
            ctx.sticky_containing_block, ctx.transform_ctx.root_font_px)
    } else {
        (node.layout.padding_rect.x - sx, node.layout.padding_rect.y - sy)
    }
}

fn build_for_box(node: &WebCore, list: &mut DisplayList, ctx: &BuildContext) {
    #[cfg(test)]
    INLINE_GRADIENT_QUERY_RECORDINGS.with(|count| {
        if INLINE_GRADIENT_QUERY_DEPTH.with(|depth| depth.get() > 0) {
            count.set(count.get() + 1);
        }
    });
    if ctx.line_floats_prepainted && is_line_float(node) {
        return;
    }
    let selection_owner = if ctx.selection.is_empty() {
        None
    } else if node.node_id != 0 {
        Some((node.node_id, 0))
    } else {
        ctx.selection_parent.and_then(|parent| {
            let (id, offset) = ctx.selection_owner?;
            #[cfg(test)]
            SELECTION_OFFSET_SCANS.with(|count| count.set(count.get() + 1));
            let (start, _) = crate::layout::inline_layout::flat_text_child_range(parent, node)?;
            Some((id, offset + start))
        })
    };
    let deferred_inline_text = std::cell::RefCell::new(std::collections::HashMap::new());
    let local = BuildContext { selection_owner,
        deferred_inline_text: ctx.deferred_inline_text.or(Some(&deferred_inline_text)), ..*ctx };
    build_for_box_inner(node, list, &local, false);
}

fn build_collapsed_border_segments(node: &WebCore, list: &mut DisplayList, sx: f32, sy: f32) {
    for segment in &node.layout.collapsed_border_segments {
        if segment.width <= 0.0 || segment.style == BorderStyle::None || segment.color.a == 0 {
            continue;
        }
        let mut widths = [0.0; 4];
        let mut colors = [Color::TRANSPARENT; 4];
        let mut styles = [0; 4];
        let side = if segment.axis == 0 { 0 } else { 3 };
        widths[side] = segment.width;
        colors[side] = segment.color;
        styles[side] = bstyle(segment.style);
        list.push(PaintCmd::Border {
            rect: Rect::new(segment.rect.x - sx, segment.rect.y - sy, segment.rect.w, segment.rect.h),
            widths, colors, styles, radii: [0.0; 4], radii_y: [0.0; 4], opacity: 1.0,
        });
    }
}

fn sticky_subtree_has_paint(commands: &[PaintCmd]) -> bool {
    commands.iter().any(|cmd| {
        !matches!(
            cmd,
            PaintCmd::PushTextGradient { .. }
                | PaintCmd::PopTextGradient
                | PaintCmd::PushClip { .. }
                | PaintCmd::PushClipPath { .. }
                | PaintCmd::PushClipSvgPath { .. }
                | PaintCmd::PopClip
                | PaintCmd::PushTransform { .. }
                | PaintCmd::PopTransform
                | PaintCmd::PushOpacity { .. }
                | PaintCmd::PopOpacity
                | PaintCmd::PushFilter { .. }
                | PaintCmd::PopFilter
                | PaintCmd::PushMask { .. }
                | PaintCmd::PushMaskGroup { .. }
                | PaintCmd::PopMask
                | PaintCmd::PushBlendMode { .. }
                | PaintCmd::PopBlendMode
                | PaintCmd::BeginStackingContext { .. }
                | PaintCmd::EndStackingContext
                | PaintCmd::BeginFixedPosition
                | PaintCmd::EndFixedPosition
        )
    })
}

// Decode/raster command temporaries are scoped before child traversal.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn build_box_replaced_content(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    paint_self: bool,
    font_px: f32,
    scroll: (f32, f32),
    border_radii: ([f32; 4], [f32; 4]),
    svg_paint_may_move: bool,
) {
    let br = node.layout.border_rect;
    let (eff_sx, eff_sy) = scroll;
    let (radii_arr, radii_y_arr) = border_radii;
    // ── (p) Image / SVG / Canvas / Media ────────────────────────────────
    //
    // `<canvas>` joins `<img>` here because by this point it IS one: a canvas
    // keeps its bitmap in `image_data` exactly as a decoded image does, and
    // both are premultiplied RGBA, which is what `PixmapRef::from_bytes` at
    // replay reads. Everything the 2D context drew is already in those bytes,
    // so painting a canvas is painting its bitmap and nothing else — which is
    // also what the spec says a canvas is.
    if paint_self && !node.has_css_replacement_image()
        && (node.tag == "video" || node.tag == "audio") {
        crate::video::build_media_element(node, list, eff_sx, eff_sy, ctx.transform_ctx);
    }

    let css_replacement = node.has_css_replacement_image();
    let replacement = node.current_content_image();
    let image_data = if css_replacement { replacement.and_then(|image| image.image_data.as_ref()) }
        else { node.image_data.as_ref() };
    let svg_document = if css_replacement { replacement.and_then(|image| image.svg_document.as_deref()) }
        else { node.svg_document.as_ref() };
    let (image_width, image_height, data_width, data_height, svg_width, svg_height) =
        if css_replacement {
            replacement.map_or((0, 0, 0, 0, 0.0, 0.0), |image|
                (image.image_width, image.image_height, image.image_data_width,
                    image.image_data_height, image.svg_viewbox_w, image.svg_viewbox_h))
        } else { (node.image_width, node.image_height, node.image_data_width,
            node.image_data_height, node.svg_viewbox_w, node.svg_viewbox_h) };
    if paint_self
        && (css_replacement || node.is_image_element()
            || matches!(node.tag.as_str(), "svg" | "canvas" | "iframe" | "frame"))
    {
        if !css_replacement && node.is_image_element() && node.image_load_failed && !node.counter_symbol_image
            && !node.uses_html_image_alt_flow()
            && !node.terminal_empty_image()
            && !node.terminal_invalid_content_image()
            && node.image_data.is_none() && node.svg_document.is_none()
        {
            build_broken_image_indicator(node, list, eff_sx, eff_sy,
                font_px, ctx.transform_ctx, ctx.font_system);
        }
        if let Some(data) = image_data {
            if image_width > 0 && image_height > 0 {
                let cr = node.layout.content_rect;
                let (dst, clip) = if !css_replacement && matches!(node.tag.as_str(), "iframe" | "frame") {
                    (cr, false)
                } else {
                    object_fit_rect(
                        &node.style,
                        cr,
                        image_width as f32,
                        image_height as f32,
                        font_px,
                        ctx.transform_ctx.root_font_px,
                    )
                };
                let clips_radius =
                    radii_arr.iter().any(|r| *r > 0.5) || radii_y_arr.iter().any(|r| *r > 0.5);
                if clip || clips_radius {
                    list.push(PaintCmd::PushClip {
                        rect: Rect::new(cr.x - eff_sx, cr.y - eff_sy, cr.w, cr.h),
                        radius: if clips_radius { radii_arr } else { [0.0; 4] },
                        radius_y: if clips_radius { radii_y_arr } else { [0.0; 4] },
                    });
                }
                list.push(PaintCmd::Image {
                    rect: Rect::new(dst.x - eff_sx, dst.y - eff_sy, dst.w, dst.h),
                    data: ImageRef::Shared(
                        data.clone(),
                        data_width.max(1),
                        data_height.max(1),
                    ).with_rendering(node.style.rare().image_rendering),
                });
                if clip || clips_radius {
                    list.push(PaintCmd::PopClip);
                }
            }
        } else if (!css_replacement && node.tag == "svg") || svg_document.is_some()
        {
            // SVG: rasterize the parsed native tree on demand at the
            // layout-determined size.
            if svg_document.is_some() {
                let cr = node.layout.content_rect;
                let inline_svg = node.tag == "svg" && !css_replacement;
                let (svg_rect, svg_clip) = if inline_svg { (cr, false) }
                    else { object_fit_rect(&node.style, cr, svg_width, svg_height,
                        font_px, ctx.transform_ctx.root_font_px) };
                let raster_visible = ctx.descendant_paint_may_escape
                    || svg_paint_may_move
                    || rect_intersects(
                        Rect::new(cr.x - eff_sx, cr.y - eff_sy, cr.w, cr.h),
                        ctx.paint_clip,
                    );
                if cr.w > 0.0 && cr.h > 0.0 && raster_visible {
                    let raster_w = svg_rect.w.round() as u32;
                    let raster_h = svg_rect.h.round() as u32;
                    if raster_w > 0 && raster_h > 0 {
                        let c = node.style.color;
                        let _profile_svg =
                            crate::profile::span(crate::profile::Phase::SvgRaster);
                        let rgba = if let Some(doc) = svg_document {
                            let sampled_overrides;
                            let live_overrides = if css_replacement {
                                replacement.map_or(&[][..], |image| image.svg_animation_overrides.as_ref())
                            } else { node.svg_animation_overrides.as_slice() };
                            let overrides = if live_overrides.is_empty() {
                                let mut running = false;
                                sampled_overrides =
                                    crate::svg::animation::sample_svg_animation_overrides(
                                        doc,
                                        0.0,
                                        &mut running,
                                    );
                                sampled_overrides.as_slice()
                            } else {
                                live_overrides
                            };
                            let animated_doc;
                            let doc = if overrides.is_empty() {
                                doc
                            } else {
                                animated_doc =
                                    crate::svg::svg_document_with_animation_overrides(
                                        doc, overrides,
                                    );
                                &animated_doc
                            };
                            let (current_color, fill, stroke) = if node.tag == "svg" && !css_replacement {
                                let specified_svg_paint =
                                    node.style.rare().specified_svg_paint_props;
                                let fill = node.style.svg_fill;
                                let stroke = (specified_svg_paint
                                    & crate::types::SPECIFIED_SVG_STROKE
                                    != 0)
                                    .then_some(node.style.svg_stroke)
                                    .flatten();
                                (c, fill, stroke)
                            } else {
                                (
                                    crate::types::Color::BLACK,
                                    Some(crate::types::Color::BLACK),
                                    None,
                                )
                            };
                            let empty_props = std::collections::HashMap::new();
                            let inline = inline_svg;
                            super::svg_raster_cache::rasterize_with_fonts(
                                node.node_id,
                                Some((br.y, cr.y, ctx.paint_clip.y, ctx.paint_clip.bottom())),
                                doc,
                                raster_w,
                                raster_h,
                                (svg_width, svg_height),
                                current_color,
                                fill,
                                stroke,
                                if inline {
                                    &node.style.custom_props
                                } else {
                                    &empty_props
                                },
                                inline.then_some(node),
                                inline.then_some(ctx.svg_ids),
                                ctx.svg_ids_fingerprint,
                                !overrides.is_empty(),
                                // The builder already borrows this renderer-owned system
                                // for text measurement. Keep this borrow local to painting.
                                if inline {
                                    ctx.font_system.map(|fonts| unsafe {
                                        (ctx.font_fingerprint, &mut *fonts)
                                    })
                                } else {
                                    None
                                },
                                inline.then_some(ctx.transform_ctx.root_font_px),
                            )
                        } else {
                            None
                        };
                        if let Some(rgba) = rgba {
                            let clips_radius = radii_arr.iter().any(|r| *r > 0.5)
                                || radii_y_arr.iter().any(|r| *r > 0.5);
                            if svg_clip || clips_radius {
                                list.push(PaintCmd::PushClip {
                                    rect: Rect::new(cr.x - eff_sx, cr.y - eff_sy, cr.w, cr.h),
                                    radius: if clips_radius { radii_arr } else { [0.0; 4] },
                                    radius_y: if clips_radius { radii_y_arr } else { [0.0; 4] },
                                });
                            }
                            list.push(PaintCmd::Image {
                                rect: Rect::new(svg_rect.x - eff_sx, svg_rect.y - eff_sy, svg_rect.w, svg_rect.h),
                                data: ImageRef::Shared(rgba, raster_w, raster_h),
                            });
                            if svg_clip || clips_radius {
                                list.push(PaintCmd::PopClip);
                            }
                        }
                    }
                }
            }
        }
    }
}

// Mask raster preparation must not occupy recursive recording frames.
#[inline(never)]
fn build_box_masks(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    eff_style: &ComputedStyle,
    font_px: f32,
    scroll: (f32, f32),
    padding: Rect,
) {
    let br = node.layout.border_rect;
    let (eff_sx, eff_sy) = scroll;
    let (px, py, pw, ph) = (padding.x, padding.y, padding.w, padding.h);
    let mask_sources = eff_style.rare();
    let mask_gradient = |index: usize| {
        if index == 0 { mask_sources.mask_gradient.as_deref() }
        else { mask_sources.additional_mask_images[index - 1].gradient.as_deref() }
    };
    let rare = eff_style.rare();
    let mask_axes = crate::types::ViewportAxes::from(eff_style.writing_mode);
    let resolve_mask_length = |value: &CssLength, basis| value.resolve_vp_in(
        font_px, basis, ctx.transform_ctx.root_font_px,
        ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h,
        mask_axes,
    );
    let border_box = Rect::new(br.x - eff_sx, br.y - eff_sy, br.w, br.h);
    let padding_box = Rect::new(px, py, pw, ph);
    let content = node.layout.content_rect;
    let content_box = Rect::new(content.x - eff_sx, content.y - eff_sy, content.w, content.h);
    let mask_box = |value: &str, is_origin: bool| match value {
        "content-box" => content_box,
        "fill-box" if !is_origin => content_box,
        "padding-box" => padding_box,
        _ => border_box,
    };
    let origins = crate::css::value_parse::split_top_level_commas(&rare.mask_origin);
    let clips = crate::css::value_parse::split_top_level_commas(&rare.mask_clip);
    let sizes = crate::css::value_parse::split_top_level_commas(&rare.mask_size);
    let positions = crate::css::value_parse::split_top_level_commas(&rare.mask_position);
    let repeats = crate::css::value_parse::split_top_level_commas(&rare.mask_repeat);
    let modes = crate::css::value_parse::split_top_level_commas(&rare.mask_mode);
    let composites = crate::css::value_parse::split_top_level_commas(&rare.mask_composite);
    let mut layers = Vec::with_capacity(rare.additional_mask_images.len() + 1);
    for index in 0..=rare.additional_mask_images.len() {
        let requested = if index == 0 {
            !rare.mask_image_url.is_empty()
        } else {
            !rare.additional_mask_images[index - 1].url.is_empty()
        };
        let image = requested
            .then(|| {
                node.mask_images.as_ref().and_then(|images| {
                    images.get_for_source(index, eff_style.mask_source_key(index)?)
                })
            })
            .flatten();
        let source_url = if index == 0 { rare.mask_image_url.as_str() }
            else { rare.additional_mask_images[index - 1].url.as_str() };
        let image_set = if index == 0 { rare.mask_image_set_source.is_some() }
            else { rare.additional_mask_images[index - 1].image_set_source.is_some() };
        let local_fragment = (!image_set).then(||
            crate::images::same_document_mask_fragment(source_url, ctx.base_url)).flatten();
        let retained = node.mask_images.as_ref().and_then(|images|
            images.svg_for_source(index, eff_style.mask_source_key(index)?));
        if local_fragment.is_some() || retained.is_some() {
            let definition = local_fragment.as_deref().and_then(|id| ctx.svg_masks.get(id).copied())
                .or_else(|| retained.map(|source| crate::svg::paint::SvgMaskDefinition {
                    document: &source.document, dom_root: None,
                }));
            let fragment = local_fragment.as_deref().or_else(|| retained.map(|source| source.fragment.as_str()));
            let mode = match mask_list_value(&modes, index, "match-source") {
                "alpha" => Some(crate::types::SvgMaskType::Alpha),
                "luminance" => Some(crate::types::SvgMaskType::Luminance),
                _ => None,
            };
            let raster = definition.zip(fragment).and_then(|(definition, fragment)|
                super::svg_raster_cache::css_mask_rgba(definition, fragment, (border_box.w, border_box.h),
                    TransformCtx { font_px, ..ctx.transform_ctx },
                    crate::svg::paint::CssMaskRasterContext {
                        scale: ctx.raster_scale,
                        sample_window: Rect::new(ctx.mask_sample_clip.x - border_box.x,
                            ctx.mask_sample_clip.y - border_box.y, ctx.mask_sample_clip.w, ctx.mask_sample_clip.h),
                        origin: (border_box.x, border_box.y),
                    }, mode,
                    local_fragment.as_ref().map(|_| ctx.svg_ids), ctx.svg_ids_fingerprint,
                    ctx.font_system.map(|fonts| unsafe { (ctx.font_fingerprint, &mut *fonts) })));
            let (data, tile) = raster.map_or((None, border_box), |(pixels, width, height, rect)|
                (Some(ImageRef::Shared(pixels, width, height)), Rect::new(
                    border_box.x + rect.x, border_box.y + rect.y, rect.w, rect.h)));
            layers.push(MaskPaintLayer {
                rect: tile, no_clip: false, origin: tile, tile, data, gradient: None,
                luminance: false, repeat_x_mode: 0, repeat_y_mode: 0,
                composite: match mask_list_value(&composites, index, "add") {
                    "subtract" => 1, "intersect" => 2, "exclude" => 3, _ => 0,
                },
            });
            continue;
        }
        let origin = mask_box(mask_list_value(&origins, index, "border-box"), true);
        let clip_name = mask_list_value(&clips, index, "border-box");
        let clip = mask_box(clip_name, false);
        let (size, mut size_w, mut size_h) = crate::css::property_defs::parse_background_size_layer(
            mask_list_value(&sizes, index, "auto"),
        )
        .unwrap_or((BackgroundSize::Auto, CssLength::Auto, CssLength::Auto));
        size_w.bind_viewport_axes(mask_axes);
        size_h.bind_viewport_axes(mask_axes);
        let (draw_w, draw_h) = if mask_gradient(index).is_some() {
            let rect = background_gradient_rect(
                size,
                &size_w,
                &size_h,
                &CssLength::Percent(0.0),
                &CssLength::Percent(0.0),
                TransformCtx { font_px, ..ctx.transform_ctx },
                origin,
                BackgroundRepeat::NoRepeat,
            );
            (rect.w, rect.h)
        } else if let Some(image) = image {
            let resolution = image.resolution.max(f32::MIN_POSITIVE);
            let iw = image.width as f32 / resolution;
            let ih = image.height as f32 / resolution;
            match size {
                BackgroundSize::Cover => {
                    let scale = (origin.w / iw).max(origin.h / ih);
                    (iw * scale, ih * scale)
                }
                BackgroundSize::Contain => {
                    let scale = (origin.w / iw).min(origin.h / ih);
                    (iw * scale, ih * scale)
                }
                BackgroundSize::Explicit => {
                    let w = (!size_w.is_auto()).then(|| {
                        resolve_mask_length(&size_w, origin.w)
                    });
                    let h = (!size_h.is_auto()).then(|| {
                        resolve_mask_length(&size_h, origin.h)
                    });
                    match (w, h) {
                        (Some(w), Some(h)) => (w, h),
                        (Some(w), None) => (w, w * ih / iw),
                        (None, Some(h)) => (h * iw / ih, h),
                        (None, None) => (iw, ih),
                    }
                }
                BackgroundSize::Auto => (iw, ih),
            }
        } else {
            (0.0, 0.0)
        };
        let (position_x, position_y) =
            crate::css::property_defs::parse_background_position_pair(mask_list_value(
                &positions, index, "0% 0%",
            ))
            .unwrap_or((CssLength::Percent(0.0), CssLength::Percent(0.0)));
        let tile = Rect::new(
            origin.x + resolve_mask_length(&position_x, origin.w - draw_w),
            origin.y + resolve_mask_length(&position_y, origin.h - draw_h),
            draw_w,
            draw_h,
        );
        let repeat = crate::css::property_defs::parse_background_repeat_value(mask_list_value(
            &repeats, index, "repeat",
        ))
        .unwrap_or(BackgroundRepeat::Repeat);
        let (repeat_x_mode, repeat_y_mode) = repeat.axis_modes();
        let composite = match mask_list_value(&composites, index, "add") {
            "subtract" => 1,
            "intersect" => 2,
            "exclude" => 3,
            _ => 0,
        };
        layers.push(MaskPaintLayer {
            rect: clip,
            no_clip: clip_name == "no-clip",
            origin,
            tile,
            data: image
                .map(|image| ImageRef::Shared(image.data.clone(), image.width, image.height)
                    .with_rendering(eff_style.rare().image_rendering)),
            gradient: mask_gradient(index).map(|gradient| {
                std::sync::Arc::new(prepare_image_gradient(
                    &gradient.image,
                    tile,
                    font_px,
                    eff_style.color,
                    ctx.transform_ctx,
                ))
            }),
            luminance: mask_list_value(&modes, index, "match-source")
                .eq_ignore_ascii_case("luminance"),
            repeat_x_mode,
            repeat_y_mode,
            composite,
        });
    }
    if layers.len() == 1 && layers[0].gradient.is_none() && layers[0].data.is_some() {
        let mask = layers.pop().unwrap();
        if let Some(data) = mask.data {
            list.push(PaintCmd::PushMask {
                rect: mask.rect,
                no_clip: mask.no_clip,
                origin: mask.origin,
                tile: mask.tile,
                data,
                luminance: mask.luminance,
                repeat_x_mode: mask.repeat_x_mode,
                repeat_y_mode: mask.repeat_y_mode,
            });
        }
    } else {
        list.push(PaintCmd::PushMaskGroup { layers });
    }
}

// Paint-only temporaries must be gone before recording descendants.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn build_box_decorations(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    eff_style: &ComputedStyle,
    paint_background: bool,
    font_px: f32,
    decoration_boxes: (Rect, Rect, Rect),
    scroll: (f32, f32),
    border_radii: ([f32; 4], [f32; 4]),
    padding_radii_pair: ([f32; 4], [f32; 4]),
    background_root_transform: Option<[f32; 6]>,
) -> (bool, bool, Option<Vec<PaintCmd>>) {
    let (decoration_content, decoration_padding, decoration_border) = decoration_boxes;
    let (eff_sx, eff_sy) = scroll;
    let (radii_arr, radii_y_arr) = border_radii;
    let (padding_radii, padding_radii_y) = padding_radii_pair;
    let decoration_viewport_rect = |rect: Rect| {
        Rect::new(rect.x - eff_sx, rect.y - eff_sy, rect.w, rect.h)
    };
    // Form elements: CSS background/border/padding renders normally (below).
    // The FormElement command only draws the control CONTENT (value text,
    // placeholder, checkbox mark, radio dot, etc.) — not the box decoration.

    let canvas = ctx.canvas_background.filter(|canvas| std::ptr::eq(canvas.root, node));
    let canvas_area = canvas.map(|canvas| canvas.area);
    let background_node = canvas.and_then(|canvas| canvas.source).unwrap_or(node);
    let own_background = std::ptr::eq(background_node, node);
    let background_style = if own_background { eff_style } else { &background_node.style };
    let background_font_px = if own_background { font_px } else {
        background_style.font_size_px(ctx.transform_ctx.root_font_px, ctx.transform_ctx.root_font_px)
    };
    let body_background_propagated = ctx.canvas_background_body == Some(node.node_id);
    let paint_background_layers = if let Some(canvas) = canvas { canvas.source.is_some() }
        else { paint_background && !body_background_propagated };
    let paint_background_text = paint_background && text_background_source_eligible(node, ctx);
    let background_clip_text = canvas.is_none() && background_style.background_clip == BackgroundClip::Text;

    // ── Background painting and positioning areas ────────────────────────────
    // `background-clip` bounds what is PAINTED — initially the border box, so a
    // background bleeds under a transparent or gapped border instead of stopping
    // at the padding edge. `background-origin` is the area an image or gradient
    // is POSITIONED and sized in — initially the padding box. The two are
    // different boxes and must be resolved separately (css-backgrounds-3 §3.6,
    // §3.7).
    let layer_geometry = |attachment, origin, clip| background_layer_geometry(
        node, eff_style, ctx, (decoration_content, decoration_padding, decoration_border),
        eff_sx, eff_sy, attachment, origin, clip, canvas_area);
    let background_radii = |which: BackgroundClip| match which {
        BackgroundClip::BorderBox => (radii_arr, radii_y_arr),
        BackgroundClip::PaddingBox | BackgroundClip::Text => (padding_radii, padding_radii_y),
        BackgroundClip::ContentBox => {
            padding_edge_radii(decoration_padding, decoration_content, padding_radii, padding_radii_y)
        }
    };
    let bg_geometry = layer_geometry(background_style.background_attachment,
        background_style.background_origin, background_style.background_clip);
    let bg_clip_rect = bg_geometry.areas.painting_clip;
    let (bg_clip_radii, bg_clip_radii_y) = if canvas_area.is_some()
        || bg_geometry.areas.stationary_scrollport.is_some()
    { ([0.0; 4], [0.0; 4]) } else { background_radii(background_style.background_clip) };
    let bg_origin_rect = bg_geometry.areas.origin;
    let (color_attachment, color_origin, color_clip) = background_color_layer(background_style);
    let color_clip_text = canvas.is_none() && color_clip == BackgroundClip::Text;
    let raw_bg = background_style.background_color;
    // `background-repeat` decides, per axis, whether the image (or gradient)
    // tiles out of the positioning area to cover the painting area.
    let (bg_repeat_x_mode, bg_repeat_y_mode) = background_style.background_repeat.axis_modes();

    // Transforms 1: propagated canvas paint ignores both source and root
    // transforms. Restore the root's transform before borders/descendants.
    if background_root_transform.is_some() {
        list.push(PaintCmd::PopTransform);
    }

    // CSS Compositing 1 isolates the background stack from the page backdrop.
    // Reuse the pooled source-over group; borders and descendants stay outside.
    let isolate_background = paint_background_layers
        && ((background_blend_mode_to_u8(&background_style.background_blend_mode) != 0
            && ((background_style.gradient_type != GradientType::None
                && !background_style.rare().gradient_stops.is_empty())
                || (!background_style.background_image_url.is_empty()
                    && (background_node.bg_image_data.is_some()
                        || background_node.svg_background_source(None, background_style).is_some()))))
            || background_style
                .rare()
                .additional_background_layers
                .iter()
                .enumerate()
                .any(|(index, layer)| {
                    background_blend_mode_to_u8(&layer.blend_mode) != 0
                        && ((layer.gradient_type != GradientType::None
                            && !layer.gradient_stops.is_empty())
                            || (!layer.image_url.is_empty()
                                && (background_node.additional_bg_images.get(index).is_some_and(Option::is_some)
                                    || background_node.svg_background_source(Some(index), background_style).is_some())))
                }));
    if isolate_background {
        list.push(PaintCmd::PushOpacity { alpha: 1.0 });
    }

    // ── (b) Background color ────────────────────────────────────────────────
    {
        if raw_bg.a > 0 && !color_clip_text
        {
            let bg = raw_bg;
            if paint_background_layers {
                // The color belongs below the bottom image layer and uses
                // that layer's clip and attachment, even if its image is none.
                let color_geometry = layer_geometry(color_attachment, color_origin, color_clip);
                let start = color_geometry.begin(list, padding_radii, padding_radii_y);
                let (color_radii, color_radii_y) = if canvas_area.is_some()
                    || color_geometry.areas.stationary_scrollport.is_some()
                { ([0.0; 4], [0.0; 4]) } else { background_radii(color_clip) };
                let fragmented = color_geometry.areas.stationary_scrollport.is_none()
                    && canvas.is_none() && own_background && inline_background_image_areas(
                    background_node, BackgroundClip::ContentBox, color_clip, eff_sx, eff_sy,
                    |_, clip, _, left, right| {
                        let (radius, radius_y) = inline_fragment_radii(color_radii, color_radii_y, left, right);
                        list.push(PaintCmd::FillRect { rect: clip, color: bg, radius, radius_y });
                    });
                if !fragmented {
                    let rect = color_geometry.areas.painting_clip;
                    if matches!(color_geometry.space, BackgroundPaintSpace::Local { .. }) {
                        list.push(PaintCmd::BackgroundColor { rect, color: bg,
                            radius: color_radii, radius_y: color_radii_y, space: color_geometry.space });
                    } else {
                        // A color has no positioning area, only a painting area.
                        list.push(PaintCmd::FillRect { rect, color: bg,
                            radius: color_radii, radius_y: color_radii_y });
                    }
                }
                color_geometry.finish(list, start);
            }
        }
    }

    // CSS paints the first background image on top. Emit the remaining layers
    // from back to front, keeping each gradient/image at its own stack level.
    if paint_background_layers {
        for (layer_index, layer) in background_style
            .rare()
            .additional_background_layers
            .iter()
            .enumerate()
            .rev()
        {
            let bg_image = if layer.image_url.is_empty() {
                None
            } else {
                background_image_source(background_node, background_style, Some(layer_index), &ctx)
            };
            if layer.gradient_type == GradientType::None && bg_image.is_none() {
                continue;
            }
            let geometry = layer_geometry(layer.attachment, layer.origin, layer.clip);
            let layer_clip_rect = geometry.areas.painting_clip;
            let (layer_clip_radii, layer_clip_radii_y) = if canvas_area.is_some()
                || geometry.areas.stationary_scrollport.is_some()
            { ([0.0; 4], [0.0; 4]) } else { background_radii(layer.clip) };
            let layer_origin_rect = geometry.areas.origin;
            let start = geometry.begin(list, padding_radii, padding_radii_y);
            let blend_mode = background_blend_mode_to_u8(&layer.blend_mode);
            let gradient_fragmented = layer.gradient_type != GradientType::None && !layer.gradient_stops.is_empty()
                && canvas.is_none() && own_background && push_inline_background_gradient(list, background_node,
                    layer.origin, layer.clip, geometry.areas.used_attachment, eff_sx, eff_sy,
                    layer_clip_radii, layer_clip_radii_y, layer.repeat, blend_mode,
                    |area| resolved_background_layer_gradient(layer,
                        TransformCtx { font_px: background_font_px, ..ctx.transform_ctx }, area));
            if layer.gradient_type != GradientType::None && !layer.gradient_stops.is_empty() && !gradient_fragmented {
                let GradientPaint { rect: gradient_rect, gradient_type: grad_type_u8,
                    radial_center_x, radial_center_y, radial_radius_x, radial_radius_y, stops, .. } =
                    resolved_background_layer_gradient(layer,
                        TransformCtx { font_px: background_font_px, ..ctx.transform_ctx }, layer_origin_rect);
                let (repeat_x_mode, repeat_y_mode) = layer.repeat.axis_modes();
                list.push(PaintCmd::Gradient { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
                    rect: gradient_rect,
                    container: layer_origin_rect,
                    clip: layer_clip_rect,
                    repeat_x_mode,
                    repeat_y_mode,
                    gradient_type: grad_type_u8,
                    angle: layer.gradient_angle,
                    direction: layer.gradient_direction,
                    radial_center_x,
                    radial_center_y,
                    radial_radius_x,
                    radial_radius_y,
                    stops,
                    radii: layer_clip_radii,
                    radii_y: layer_clip_radii_y,
                    opacity: 1.0,
                    blend_mode,
                });
            }
            if let Some((source, ratio_only, resolution)) = bg_image {
                push_node_background_image_paint(
                    list,
                    BackgroundImagePaint {
                        source,
                        ratio_only,
                        resolution,
                        size: layer.size,
                        size_w: &layer.size_w,
                        size_h: &layer.size_h,
                        position_x: &layer.position_x,
                        position_y: &layer.position_y,
                        repeat: layer.repeat,
                    },
                    TransformCtx { font_px: background_font_px, ..ctx.transform_ctx },
                    background_node, layer.origin, layer.clip, geometry.areas.used_attachment, eff_sx, eff_sy,
                    layer_origin_rect,
                    layer_clip_rect,
                    layer_clip_radii,
                    layer_clip_radii_y,
                    blend_mode,
                    background_style.rare().image_rendering,
                );
            }
            geometry.finish(list, start);
        }
    }

    let contents_visible = !node.skips_contents() && !ctx.inline_background_pass;
    let deferred_text = if contents_visible {
        ctx.deferred_inline_text.and_then(|pending|
            pending.borrow_mut().remove(&(node as *const WebCore as usize)))
    } else { None };
    let paints_deferred_text = deferred_text.is_some();
    // ── (c) Gradient background ──────────────────────────────────────────────
    let mut has_text_gradient = false;
    let text_geometry = if color_clip_text && !has_text_background_gradient(background_style) {
        layer_geometry(color_attachment, color_origin, color_clip)
    } else { bg_geometry };
    if paint_background_text && has_text_background_fill(background_style) && !paints_deferred_text
        && !ctx.inline_background_pass
        && let Some(mut fill) = resolved_text_background_fill(background_style,
            TransformCtx { font_px: background_font_px, ..ctx.transform_ctx },
            text_geometry.areas.origin, text_geometry.areas.painting_clip)
    {
        has_text_gradient = true;
        set_background_paint_space(&mut fill, text_background_paint_space(background_style, text_geometry.space));
        list.push(fill);
    }
    let primary_background_start = bg_geometry.begin(list, padding_radii, padding_radii_y);
    let gradient_fragmented = paint_background_layers && !background_clip_text
        && background_style.gradient_type != GradientType::None && !background_style.rare().gradient_stops.is_empty()
        && canvas.is_none() && own_background && push_inline_background_gradient(list, background_node,
            background_style.background_origin, background_style.background_clip, bg_geometry.areas.used_attachment,
            eff_sx, eff_sy, bg_clip_radii, bg_clip_radii_y, background_style.background_repeat,
            background_blend_mode_to_u8(&background_style.background_blend_mode),
            |area| resolved_background_gradient(background_style,
                TransformCtx { font_px: background_font_px, ..ctx.transform_ctx }, area));
    if paint_background_layers
        && !gradient_fragmented
        && !background_clip_text
        && background_style.gradient_type != GradientType::None
        && !background_style.rare().gradient_stops.is_empty()
    {
        let GradientPaint { rect: gradient_rect, gradient_type: grad_type_u8,
            radial_center_x, radial_center_y, radial_radius_x, radial_radius_y, stops, .. } =
            resolved_background_gradient(background_style,
                TransformCtx { font_px: background_font_px, ..ctx.transform_ctx }, bg_origin_rect);
        if let Some((slots, owners)) = ctx.background_positions
            && owners.contains_key(&node.node_id)
            && super::background_position::recordable_gradient(node)
            && canvas.is_none() && own_background
            && std::ptr::eq(background_style, node.style.as_ref())
        {
            #[cfg(test)]
            super::background_position::count_work(0);
            let mut slots = slots.borrow_mut();
            if slots.len() <= 1024 {
                slots.push(super::background_position::RecordedBackgroundPosition {
                    node_id: node.node_id, command: list.commands.len(),
                    geometry: [node.layout.border_rect, node.layout.padding_rect, node.layout.content_rect],
                    lengths: TransformCtx { font_px: background_font_px, ..ctx.transform_ctx },
                });
            }
        }
        list.push(PaintCmd::Gradient { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
            rect: gradient_rect,
            container: bg_origin_rect,
            clip: bg_clip_rect,
            repeat_x_mode: bg_repeat_x_mode,
            repeat_y_mode: bg_repeat_y_mode,
            gradient_type: grad_type_u8,
            angle: background_style.gradient_angle,
            direction: background_style.gradient_direction,
            radial_center_x,
            radial_center_y,
            radial_radius_x,
            radial_radius_y,
            stops,
            radii: bg_clip_radii,
            radii_y: bg_clip_radii_y,
            opacity: 1.0,
            blend_mode: background_blend_mode_to_u8(&background_style.background_blend_mode),
        });
    }

    // ── (d) Background image ─────────────────────────────────────────────────
    if paint_background_layers
        && !background_style.background_image_url.is_empty()
        && let Some((source, ratio_only, resolution)) = background_image_source(background_node, background_style, None, &ctx)
    {
        push_node_background_image_paint(
            list,
            BackgroundImagePaint {
                source,
                ratio_only,
                resolution,
                size: background_style.background_size,
                size_w: &background_style.background_size_w,
                size_h: &background_style.background_size_h,
                position_x: &background_style.background_position_x,
                position_y: &background_style.background_position_y,
                repeat: background_style.background_repeat,
            },
            TransformCtx { font_px: background_font_px, ..ctx.transform_ctx },
            background_node, background_style.background_origin, background_style.background_clip,
            bg_geometry.areas.used_attachment, eff_sx, eff_sy,
            bg_origin_rect,
            bg_clip_rect,
            bg_clip_radii,
            bg_clip_radii_y,
            background_blend_mode_to_u8(&background_style.background_blend_mode),
            background_style.rare().image_rendering,
        );
    }
    bg_geometry.finish(list, primary_background_start);

    if isolate_background {
        list.push(PaintCmd::PopOpacity);
    }
    if let Some(transform) = background_root_transform {
        list.push(PaintCmd::PushTransform { node_id: node.node_id, transform });
    }

    // ── (e) Inset box-shadow ─────────────────────────────────────────────────
    for bs in &eff_style.box_shadow {
        if paint_background && bs.inset && bs.color.a != 0 {
            list.push(PaintCmd::BoxShadow {
                rect: decoration_viewport_rect(decoration_padding),
                color: bs.color,
                offset_x: bs.offset_x,
                offset_y: bs.offset_y,
                blur: bs.blur,
                spread: bs.spread,
                inset: true,
                radii: padding_radii,
                radii_y: padding_radii_y,
            });
        }
    }

    // ── (f) Borders ──────────────────────────────────────────────────────────
    // render_box calls draw_borders_masked with eff_sx, eff_sy
    {
        let bw = [
            node.layout.resolved_border_top,
            node.layout.resolved_border_right,
            node.layout.resolved_border_bottom,
            node.layout.resolved_border_left,
        ];
        if paint_background && node.used_display() != Display::Table {
            build_collapsed_border_segments(node, list, eff_sx, eff_sy);
        }
        if paint_background
            && node.layout.collapsed_border_segments.is_empty()
            && !(node.used_display() == Display::Table && node.style.border_collapse
                && crate::layout::table::has_table_grid_cells(node))
            && !(ctx.collapsed_table && matches!(node.used_display(),
                Display::TableCell | Display::TableHeaderCell | Display::TableRow |
                Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup |
                Display::TableColumn | Display::TableColumnGroup))
            && bw.iter().any(|&w| w > 0.0)
        {
            let border_rect = decoration_viewport_rect(decoration_border);
            let border_image_outsets = border_image_side_values(
                &eff_style.border_image_outset,
                bw,
                border_rect,
                TransformCtx { font_px, ..ctx.transform_ctx },
                false,
                crate::types::ViewportAxes::from(eff_style.writing_mode),
                None,
            );
            let border_image_rect = Rect::new(
                border_rect.x - border_image_outsets[3],
                border_rect.y - border_image_outsets[0],
                border_rect.w + border_image_outsets[1] + border_image_outsets[3],
                border_rect.h + border_image_outsets[0] + border_image_outsets[2],
            );
            let border_image_widths = border_image_side_values(
                &eff_style.border_image_width,
                bw,
                border_image_rect,
                TransformCtx { font_px, ..ctx.transform_ctx },
                true,
                crate::types::ViewportAxes::from(eff_style.writing_mode),
                None,
            );
            let mut painted_border_image = false;
            if let Some(src) = crate::css::extract_url(&eff_style.border_image_source) {
                if let Some((data, w, h)) =
                    crate::html::load_paint_image_from_src(&src, ctx.base_url)
                {
                    if w > 0 && h > 0 {
                        let (repeat_x_mode, repeat_y_mode) =
                            border_image_repeat_modes(&eff_style.border_image_repeat);
                        let slices =
                            border_image_slices(&eff_style.border_image_slice, w as f32, h as f32);
                        let image_widths = if eff_style
                            .border_image_width
                            .split_whitespace()
                            .any(|token| token.eq_ignore_ascii_case("auto"))
                        {
                            border_image_side_values(
                                &eff_style.border_image_width,
                                bw,
                                border_image_rect,
                                TransformCtx { font_px, ..ctx.transform_ctx },
                                true,
                                crate::types::ViewportAxes::from(eff_style.writing_mode),
                                Some(slices),
                            )
                        } else {
                            border_image_widths
                        };
                        list.push(PaintCmd::BorderImage {
                            rect: border_image_rect,
                            widths: image_widths,
                            slices,
                            repeat_x_mode,
                            repeat_y_mode,
                            fill_center: eff_style
                                .border_image_slice
                                .split_whitespace()
                                .any(|part| part.eq_ignore_ascii_case("fill")),
                            data: ImageRef::Shared(data, w, h).with_rendering(eff_style.rare().image_rendering).into(),
                        });
                        painted_border_image = true;
                    }
                }
            }
            if !painted_border_image && !eff_style.border_image_source.eq_ignore_ascii_case("none") {
                if let Some(image) = crate::css::property_defs::border_image_gradient(eff_style) {
                    let gradient = prepare_image_gradient(&image.image, border_image_rect,
                        font_px, eff_style.color, ctx.transform_ctx);
                    let slices = border_image_slices(&eff_style.border_image_slice,
                        border_image_rect.w, border_image_rect.h);
                    let widths = border_image_side_values(&eff_style.border_image_width,
                        bw, border_image_rect, TransformCtx { font_px, ..ctx.transform_ctx }, true,
                        crate::types::ViewportAxes::from(eff_style.writing_mode),
                        None);
                    let (repeat_x_mode, repeat_y_mode) =
                        border_image_repeat_modes(&eff_style.border_image_repeat);
                    list.push(PaintCmd::BorderImage {
                        rect: border_image_rect, widths, slices, repeat_x_mode, repeat_y_mode,
                        fill_center: crate::css::property_defs::split_top_level_whitespace(
                            &eff_style.border_image_slice).iter().any(|part| part.eq_ignore_ascii_case("fill")),
                        data: BorderImageSource::Gradient(std::sync::Arc::new(gradient)),
                    });
                    painted_border_image = true;
                }
            }
            if !painted_border_image {
                let mut border_widths = bw;
                let border_colors = [
                    eff_style.border_top_color,
                    eff_style.border_right_color,
                    eff_style.border_bottom_color,
                    eff_style.border_left_color,
                ];
                let mut border_styles = [
                    bstyle(eff_style.border_top_style),
                    bstyle(eff_style.border_right_style),
                    bstyle(eff_style.border_bottom_style),
                    bstyle(eff_style.border_left_style),
                ];
                for side in 0..4 {
                    if border_widths[side] <= 0.0 || border_styles[side] == 0 {
                        border_widths[side] = 0.0;
                        border_styles[side] = 0;
                    }
                }
                if border_widths
                    .iter()
                    .enumerate()
                    .any(|(side, width)| *width > 0.0 && border_colors[side].a > 0)
                {
                    if eff_style.display != Display::Inline
                        || node.layout.box_fragments.is_empty()
                    {
                        list.push(PaintCmd::Border {
                            rect: border_rect,
                            widths: border_widths,
                            colors: border_colors,
                            styles: border_styles,
                            radii: radii_arr,
                            radii_y: radii_y_arr,
                            opacity: 1.0,
                        });
                    } else {
                        // Inline borders follow each line fragment, not the union
                        // rectangle spanning the intervening line boxes.
                        let fragments = &node.layout.box_fragments;
                        for (index, fragment) in fragments.iter().enumerate() {
                            let rtl = eff_style.direction == Direction::RTL;
                            let (left_edge, right_edge) = if eff_style.rare().box_decoration_break
                                == crate::types::BoxDecorationBreak::Clone {
                                (true, true)
                            } else {
                                node.layout.inline_fragment_edges(index, rtl)
                            };
                            let mut widths = border_widths;
                            if !left_edge {
                                widths[3] = 0.0;
                            }
                            if !right_edge {
                                widths[1] = 0.0;
                            }
                            let rect = node
                                .layout
                                .inline_fragment_border_rect_with_edges(*fragment, left_edge, right_edge);
                            let (radii, radii_y) = inline_fragment_radii(
                                radii_arr, radii_y_arr, left_edge, right_edge);
                            list.push(PaintCmd::Border {
                                rect: Rect::new(rect.x - eff_sx, rect.y - eff_sy, rect.w, rect.h),
                                widths,
                                colors: border_colors,
                                styles: border_styles,
                                radii,
                                radii_y,
                                opacity: 1.0,
                            });
                        }
                    }
                }
            }
        }
    }

    // ── (g) Outline ──────────────────────────────────────────────────────────
    if paint_background
        && eff_style.outline_style != crate::types::BorderStyle::None
    {
        let border = decoration_viewport_rect(decoration_border);
        let outline = eff_style.outline_geometry(border, TransformCtx { font_px, ..ctx.transform_ctx });
        if outline.width > 0.0 {
            let rect = outline.rect;
            let x_extent = border.x - rect.x;
            let y_extent = border.y - rect.y;
            let outline_radii = radii_arr.map(|r| if r > 0.0 { (r + x_extent).max(0.0) } else { 0.0 });
            let outline_radii_y = radii_y_arr.map(|r| if r > 0.0 { (r + y_extent).max(0.0) } else { 0.0 });
            list.push(PaintCmd::Outline {
                rect,
                width: outline.width,
                color: eff_style.outline_color,
                style: bstyle(eff_style.outline_style),
                offset: outline.offset,
                radii: outline_radii,
                radii_y: outline_radii_y,
            });
        }
    }
    (has_text_gradient, contents_visible, deferred_text)
}

fn build_for_box_inner(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext,
    deferred_root: bool,
) {
    // ── Early exits (same as render_box) ─────────────────────────────────────
    if matches!(node.used_display(), Display::None) {
        return;
    }
    if !node.style.visibility {
        return;
    }
    if node.used_display() != Display::Contents && node.style.opacity <= 0.0 {
        return;
    }
    if ctx.suppress_deferred_z_descendants && !deferred_root && is_stacking_order_candidate(node) {
        return;
    }

    if let Some(Some(bounds)) = ctx
        .subtree_bounds
        .and_then(|all| all.get(&(node as *const WebCore as usize)))
    {
        if bounds.right() - ctx.scroll_x + PAINT_PREFETCH_MARGIN_CSS_PX < ctx.paint_clip.x
            || bounds.bottom() - ctx.scroll_y + PAINT_PREFETCH_MARGIN_CSS_PX < ctx.paint_clip.y
            || bounds.x - ctx.scroll_x - PAINT_PREFETCH_MARGIN_CSS_PX > ctx.paint_clip.right()
            || bounds.y - ctx.scroll_y - PAINT_PREFETCH_MARGIN_CSS_PX > ctx.paint_clip.bottom()
        {
            return;
        }
    }

    if node.tag == "#text" {
        build_laid_out_text_node(node, list, ctx, ctx.scroll_x, ctx.scroll_y, ctx.paint_clip);
        return;
    }

    // Display::Contents — skip the box itself, render children only
    if matches!(node.used_display(), Display::Contents) {
        for child in node.rendered_children() {
            build_for_box(child, list, ctx);
        }
        return;
    }

    let sticky_command_start =
        (node.style.position == Position::Sticky).then_some(list.commands.len());

    let sx = ctx.scroll_x;
    let sy = ctx.scroll_y;
    let br = node.layout.border_rect;

    // ── Viewport culling ─────────────────────────────────────────────────────
    // Both axes must clip before the clip edge can bound descendant output.
    let overflow = node.used_overflow();
    let clips_children = matches!(
        overflow.0,
        Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
    ) && matches!(
        overflow.1,
        Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
    );
    if clips_children
        && (!ctx.uses_viewport_overflow(node) || node.has_paint_containment())
        && matches!(node.style.position, Position::Static | Position::Relative)
        && !node.style.is_inline_level()
        && !matches!(node.used_display(), Display::Contents)
    {
        let bx = br.x - sx;
        let by = br.y - sy;
        if bx + br.w < ctx.paint_clip.x
            || by + br.h < ctx.paint_clip.y
            || bx > ctx.paint_clip.right()
            || by > ctx.paint_clip.bottom()
        {
            let bounded_subtree = ctx.subtree_bounds
                .and_then(|all| all.get(&(node as *const WebCore as usize)))
                .is_some_and(Option::is_some);
            if !paint_may_escape_layout_bounds(node)
                && (bounded_subtree || node.rendered_children().is_empty())
            {
                let font_px = node.style.font_size_px(ctx.transform_ctx.root_font_px,
                    ctx.transform_ctx.root_font_px);
                let clip = crate::css::overflow_clip_rect_for_node(
                    node, sx, sy, font_px, ctx.transform_ctx.root_font_px,
                );
                let left = bx.min(clip.x);
                let top = by.min(clip.y);
                let right = (bx + br.w).max(clip.right());
                let bottom = (by + br.h).max(clip.bottom());
                if right < ctx.paint_clip.x || bottom < ctx.paint_clip.y
                    || left > ctx.paint_clip.right() || top > ctx.paint_clip.bottom()
                {
                    return;
                }
            }
        }
    }

    let pr = node.layout.padding_rect;
    let pw = pr.w;
    let ph = pr.h;
    let (decoration_content, decoration_padding, decoration_border) =
        node.layout.principal_box_rects(node.used_display());
    let font_px = node.style.font_size_px(
        ctx.transform_ctx.root_font_px,
        ctx.transform_ctx.root_font_px,
    );

    // ── Border radii, per corner ─────────────────────────────────────────────
    //
    // ⛔ THE FOUR LONGHANDS, always. `border_radius` is not a "the shorthand was
    // used" flag — it is a mirror of the top-left longhand, which both the
    // shorthand and `border-top-left-radius` write. Preferring it whenever it
    // was non-zero stamped the top-left value onto all four corners, so
    // `border-radius: 16px 16px 0 0` — the top-rounded card — came out rounded
    // all round, and the same corrupted array feeds the border stroke and the
    // overflow clip.
    let (radii_arr, radii_y_arr) =
        resolved_border_radii_for_node(node, decoration_border, ctx.transform_ctx);
    let (padding_radii, padding_radii_y) = padding_edge_radii(
        decoration_border, decoration_padding, radii_arr, radii_y_arr);

    // ── Hover / active / visited check ───────────────────────────────────────
    // Hover and active are applied by the cascade/layout pass. Applying them again
    // here makes paint disagree with layout: geometry is computed from one style
    // while text/background are drawn from another, which shows up as growing
    // link text and hover backgrounds bleeding into neighbouring boxes.
    let eff_style = effective_paint_style(node, ctx);

    if node.top_layer_kind == Some(crate::types::TopLayerKind::ModalDialog) {
        if let Some(backdrop_style) = node.style.backdrop_style.as_deref() {
            let color = backdrop_style.background_color;
            if color.a > 0 {
                list.push(PaintCmd::FillRect {
                    rect: Rect::new(
                        ctx.sticky_scroll_x,
                        ctx.sticky_scroll_y,
                        ctx.transform_ctx.viewport_w,
                        ctx.transform_ctx.viewport_h,
                    ),
                    color,
                    radius: [0.0; 4],
                    radius_y: [0.0; 4],
                });
            }
        }
    }

    // ── Sticky positioning ───────────────────────────────────────────────────
    let (px, py) = decoration_paint_position(node, ctx, sx, sy);
    let paint_self = paint_may_escape_layout_bounds(node) || rect_intersects(
        Rect::new(
            br.x + px - pr.x - PAINT_PREFETCH_MARGIN_CSS_PX,
            br.y + py - pr.y - PAINT_PREFETCH_MARGIN_CSS_PX,
            br.w + 2.0 * PAINT_PREFETCH_MARGIN_CSS_PX,
            br.h + 2.0 * PAINT_PREFETCH_MARGIN_CSS_PX,
        ),
        ctx.paint_clip,
    );

    // Effective scroll offsets accounting for sticky clamping
    let paint_background = paint_self && !(ctx.inline_backgrounds_prepainted
        && node.used_display() == Display::Inline
        && node.style.position == Position::Static
        && !creates_stacking_context(node)
        && !node.is_image_element()
        && node.layout.line_cache.is_empty());
    let eff_sx = pr.x - px;
    let eff_sy = pr.y - py;
    let decoration_viewport_rect = |rect: Rect| {
        Rect::new(rect.x - eff_sx, rect.y - eff_sy, rect.w, rect.h)
    };

    // ── Legacy clip: rect(top, right, bottom, left) ──────────────────────────
    let legacy_clip = legacy_clip_rect(node, eff_sx, eff_sy);
    if legacy_clip.is_some_and(|rect| rect.w <= 0.0 || rect.h <= 0.0) {
        return;
    }

    let mask_sources = eff_style.rare();
    let mask_gradient = |index: usize| {
        if index == 0 {
            mask_sources.mask_gradient.as_deref()
        } else {
            mask_sources.additional_mask_images[index - 1]
                .gradient
                .as_deref()
        }
    };
    let mask_image_requested = !mask_sources.mask_image_url.trim().is_empty()
        || mask_sources.mask_image_set_source.is_some()
        || mask_sources.mask_gradient.is_some()
        || mask_sources.additional_mask_images.iter().any(|layer| {
            !layer.url.trim().is_empty()
                || layer.image_set_source.is_some()
                || layer.gradient.is_some()
        });
    let has_mask_layer = mask_image_requested
        && (0..=mask_sources.additional_mask_images.len()).any(|index| {
            if mask_gradient(index).is_some() {
                return true;
            }
            let requested = if index == 0 {
                !mask_sources.mask_image_url.is_empty()
            } else {
                !mask_sources.additional_mask_images[index - 1]
                    .url
                    .is_empty()
            };
            let url = if index == 0 { mask_sources.mask_image_url.as_str() }
                else { mask_sources.additional_mask_images[index - 1].url.as_str() };
            let image_set = if index == 0 { mask_sources.mask_image_set_source.is_some() }
                else { mask_sources.additional_mask_images[index - 1].image_set_source.is_some() };
            if requested && !image_set && crate::images::same_document_mask_fragment(url, ctx.base_url).is_some() {
                return true;
            }
            requested
                && node
                    .mask_images
                    .as_ref()
                    .and_then(|images| {
                        let source = eff_style.mask_source_key(index)?;
                        (images.svg_for_source(index, source).is_some()
                            || images.get_for_source(index, source)
                                .is_some_and(|image| image.width > 0 && image.height > 0)).then_some(())
                    })
                    .is_some()
        })
        && pw > 0.0
        && ph > 0.0;
    if paint_self && mask_image_requested && !has_mask_layer {
        return;
    }

    // ── Stacking context ─────────────────────────────────────────────────────
    let blend = blend_mode_to_u8(eff_style.mix_blend_mode);
    let stacking = creates_stacking_context(node);
    if stacking {
        list.push(PaintCmd::BeginStackingContext {
            node_id: node.node_id,
            z_index: stacking_order_level(node),
        });
    }

    // Opacity applies to the completed stacking context, including overlapping
    // descendants. Individual paint colors retain their own alpha.
    if eff_style.opacity < 1.0 {
        list.push(PaintCmd::PushOpacity {
            alpha: eff_style.opacity,
        });
    }

    // ── Blend mode ───────────────────────────────────────────────────────────
    if blend != 0 {
        list.push(PaintCmd::PushBlendMode { mode: blend });
    }

    // ── CSS transform ────────────────────────────────────────────────────────
    // Use the painted position, including sticky displacement and ancestor
    // scrolling. Viewport scroll is applied separately by replay.
    let has_transform =
        node.transform_applies() && (eff_style.has_transform() || eff_style.will_change_transform);
    let svg_paint_may_move = has_transform
        || (!eff_style.transform.is_empty() && eff_style.transform != "none")
        || !eff_style.css_filter.ops.is_empty()
        || !eff_style.rare().filter.is_empty()
        || matches!(eff_style.position, Position::Fixed | Position::Sticky);
    let mut background_root_transform = None;
    let inverse_transform = if has_transform {
        let source_rect = crate::types::transform_reference_rect(node);
        let tr_rect = Rect::new(
            source_rect.x - eff_sx,
            source_rect.y - eff_sy,
            source_rect.w,
            source_rect.h,
        );
        let matrix = compute_transform_matrix(
                eff_style,
                &tr_rect,
                &crate::types::TransformCtx {
                    font_px: eff_style.font_size_px(
                        ctx.transform_ctx.root_font_px,
                        ctx.transform_ctx.root_font_px,
                    ),
                    ..ctx.transform_ctx
                },
            );
        list.push(PaintCmd::PushTransform {
            node_id: node.node_id,
            transform: matrix,
        });
        if ctx.canvas_background.is_some_and(|canvas| std::ptr::eq(canvas.root, node)) {
            background_root_transform = Some(matrix);
        }
        let [a, b, c, d, e, f] = matrix;
        tiny_skia::Transform::from_row(a, b, c, d, e, f).invert()
    } else {
        None
    };
    // Text and descendant culling use coordinates before this transform.
    let local_context = inverse_transform.map(|inverse| BuildContext {
        background_transform_capture: ctx.background_transform_capture
            || (node.transform_applies() && eff_style.has_transform()),
        mask_sample_clip: crate::types::transformed_rect(ctx.mask_sample_clip, inverse),
        raster_scale: inverse.invert().map_or(ctx.raster_scale, |matrix|
            ctx.raster_scale * matrix.sx.hypot(matrix.ky).max(matrix.kx.hypot(matrix.sy))),
        clip: crate::types::transformed_rect(ctx.clip, inverse),
        paint_clip: crate::types::transformed_rect(ctx.paint_clip, inverse),
        ..*ctx
    }).or_else(|| (!ctx.background_transform_capture && node.transform_applies()
        && eff_style.has_transform()).then(|| BuildContext {
            background_transform_capture: true, ..*ctx
        }));
    let ctx = local_context.as_ref().unwrap_or(ctx);

    if let Some(rect) = legacy_clip {
        list.push(PaintCmd::PushClip {
            rect,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
    }

    // Form elements (input, select, button, textarea, etc.) are rendered entirely
    // by the FormElement paint command. Skip CSS background/border/text to avoid
    // double rendering.
    let _is_form_element = matches!(
        node.tag.as_str(),
        "input" | "textarea" | "select" | "button" | "progress" | "meter"
    );

    let backdrop_filters = crate::css::parse_css_filter_with_current_color(
        &eff_style.rare().backdrop_filter,
        eff_style.color,
    );
    if !backdrop_filters.ops.is_empty() {
        if paint_self {
            list.push(PaintCmd::BackdropFilter {
                rect: decoration_viewport_rect(decoration_border),
                radii: radii_arr,
                radii_y: radii_y_arr,
                filters: encode_filter_ops(&backdrop_filters),
            });
        }
    }

    // ── CSS filters ───────────────────────────────────────────────────────────
    let has_filter = !eff_style.css_filter.ops.is_empty();
    if has_filter {
        let filters = encode_filter_ops(&eff_style.css_filter);
        list.push(PaintCmd::PushFilter { filters });
    }

    let clip_reference_rect = eff_style.clip_path.reference_rect(&node.layout);
    let box_radii = if eff_style.clip_path.kind == ClipPathKind::Box {
        eff_style.clip_path.reference_box_radii(
            eff_style,
            &node.layout,
            ctx.transform_ctx.root_font_px,
        )
    } else {
        ([0.0; 4], [0.0; 4])
    };
    let clip_path_rect = clip_path_rect(
        eff_style,
        clip_reference_rect,
        box_radii,
        sx,
        sy,
        font_px,
        ctx.transform_ctx.root_font_px,
    );
    let clip_path_polygon = clip_path_polygon_points(
        eff_style,
        clip_reference_rect,
        sx,
        sy,
        font_px,
        ctx.transform_ctx.root_font_px,
    );
    let clip_path_svg = clip_path_svg(eff_style, clip_reference_rect, sx, sy);
    if let Some((rect, radius, radius_y)) = clip_path_rect {
        list.push(PaintCmd::PushClip {
            rect,
            radius,
            radius_y,
        });
    } else if let Some(points) = clip_path_polygon.as_ref() {
        list.push(PaintCmd::PushClipPath {
            points: points.clone(),
            even_odd: eff_style.clip_path.polygon_even_odd,
        });
    } else if let Some((path, fill_rule, origin)) = clip_path_svg.as_ref() {
        list.push(PaintCmd::PushClipSvgPath {
            path: path.clone(),
            fill_rule: *fill_rule,
            origin: *origin,
        });
    }

    // ── (a) Outer box-shadow ─────────────────────────────────────────────────
    for bs in &eff_style.box_shadow {
        if paint_background && !bs.inset && bs.color.a != 0 {
            list.push(PaintCmd::BoxShadow {
                rect: decoration_viewport_rect(decoration_border),
                color: bs.color,
                offset_x: bs.offset_x,
                offset_y: bs.offset_y,
                blur: bs.blur,
                spread: bs.spread,
                inset: false,
                radii: radii_arr,
                radii_y: radii_y_arr,
            });
        }
    }

    if has_mask_layer {
        build_box_masks(node, list, ctx, eff_style, font_px,
            (eff_sx, eff_sy), Rect::new(px, py, pw, ph));
    }

    // Constant-depth child planes behind the parent must precede its entire
    // plane, including its background and text. Grouping effects flatten depth.
    let mut behind_planes = Vec::new();
    if preserves_constant_depth_planes(node) && !node.skips_contents() {
        for child in node.rendered_children() {
            if child.style.position != Position::Fixed && child.transform_applies()
                && !preserves_constant_depth_planes(child)
                && let Some(depth) = constant_plane_depth(child, &ctx.transform_ctx)
                && depth < 0.0 {
                behind_planes.push((child, depth));
            }
        }
        behind_planes.sort_by(|a, b| a.1.total_cmp(&b.1));
        let behind_ctx = BuildContext {
            scroll_x: eff_sx + node.layout.scroll_left,
            scroll_y: eff_sy + node.layout.scroll_top,
            sticky_containing_block: sticky_containing_block_for_children(node, ctx.sticky_containing_block),
            suppress_deferred_z_descendants: false,
            ..*ctx
        };
        for (child, _) in &behind_planes {
            build_for_box_inner(child, list, &behind_ctx, true);
        }
    }

    let (has_text_gradient, contents_visible, deferred_text) = build_box_decorations(
        node, list, ctx, eff_style, paint_background, font_px,
        (decoration_content, decoration_padding, decoration_border),
        (eff_sx, eff_sy), (radii_arr, radii_y_arr), (padding_radii, padding_radii_y),
        background_root_transform,
    );
    let paints_deferred_text = deferred_text.is_some();

    // ── (h) Overflow clip setup ──────────────────────────────────────────────
    let overflow_clips = node.has_paint_containment()
        || (!ctx.uses_viewport_overflow(node)
            && (matches!(
                node.style.overflow_x,
                Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
            )
            || matches!(
                node.style.overflow_y,
                Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
            )));
    let overflow_clip_rect = crate::css::overflow_clip_rect_for_node_in_paint_bounds(
        node,
        eff_sx,
        eff_sy,
        font_px,
        ctx.transform_ctx.root_font_px,
        ctx.clip,
    );
    let overflow_command_start = list.commands.len();
    if overflow_clips {
        let (clip_radii, clip_radii_y) =
            crate::css::overflow_clip_radii_for_node(node, font_px, ctx.transform_ctx.root_font_px);
        list.push(PaintCmd::PushClip {
            rect: overflow_clip_rect,
            radius: clip_radii,
            radius_y: clip_radii_y,
        });
    }

    // Tighter clip rect for children when overflow is clipping
    let child_clip = if overflow_clips {
        let cx1 = overflow_clip_rect.x.max(ctx.clip.x);
        let cy1 = overflow_clip_rect.y.max(ctx.clip.y);
        let cx2 = overflow_clip_rect.right().min(ctx.clip.right());
        let cy2 = overflow_clip_rect.bottom().min(ctx.clip.bottom());
        Rect::new(cx1, cy1, (cx2 - cx1).max(0.0), (cy2 - cy1).max(0.0))
    } else {
        ctx.clip
    };

    // Per-element scroll: children are shifted by the element's scroll
    let child_sx = eff_sx + node.layout.scroll_left;
    let child_sy = eff_sy + node.layout.scroll_top;

    let is_sc = !ctx.uses_viewport_overflow(node) && is_scroll_container(node, eff_style);
    let sc_container = if is_sc {
        Some(StickyScrollContainer {
            scrollport: Rect::new(pr.x - eff_sx, pr.y - eff_sy, pr.w, pr.h),
        })
    } else {
        ctx.sticky_scroll_container
    };

    let cb_rect = sticky_containing_block_for_children(node, ctx.sticky_containing_block);

    let suppress_z = ctx.suppress_deferred_z_descendants && !stacking;

    let child_ctx = BuildContext {
        background_transform_capture: ctx.background_transform_capture
            || (node.transform_applies() && eff_style.has_transform()),
        root_style: ctx.root_style,
        raster_scale: ctx.raster_scale,
        mask_sample_clip: ctx.mask_sample_clip,
        background_positions: ctx.background_positions,
        z_subtrees: ctx.z_subtrees,
        collapsed_table: match node.used_display() {
            Display::Table => node.style.border_collapse,
            Display::TableCell | Display::TableHeaderCell => false,
            _ => ctx.collapsed_table,
        },
        selection: ctx.selection,
        selection_parent: Some(node),
        selection_owner: ctx.selection_owner,
        deferred_inline_text: ctx.deferred_inline_text,
        inline_background_pass: false,
        inline_backgrounds_prepainted: ctx.inline_backgrounds_prepainted
            && node.used_display() == Display::Inline && node.layout.line_cache.is_empty(),
        line_floats_prepainted: ctx.line_floats_prepainted
            && matches!(node.used_display(), Display::Inline | Display::Contents)
            && node.layout.line_cache.is_empty(),
        scroll_x: child_sx,
        scroll_y: child_sy,
        sticky_scroll_x: ctx.sticky_scroll_x,
        sticky_scroll_y: ctx.sticky_scroll_y,
        sticky_scroll_container: sc_container,
        sticky_containing_block: cb_rect,
        hovered_id: ctx.hovered_id,
        active_id: ctx.active_id,
        visited_hrefs: ctx.visited_hrefs,
        svg_ids: ctx.svg_ids,
        svg_masks: ctx.svg_masks,
        svg_ids_fingerprint: ctx.svg_ids_fingerprint,
        subtree_bounds: ctx.subtree_bounds,
        base_url: ctx.base_url,
        clip: child_clip,
        paint_clip: ctx.paint_clip,
        descendant_paint_may_escape: ctx.descendant_paint_may_escape || svg_paint_may_move,
        suppress_deferred_z_descendants: suppress_z,
        viewport_overflow_body: ctx.viewport_overflow_body,
        canvas_background_body: ctx.canvas_background_body,
        canvas_background: ctx.canvas_background,
        font_system: ctx.font_system,
        font_fingerprint: ctx.font_fingerprint,
        transform_ctx: ctx.transform_ctx,
    };

    let mut line_floats = Vec::new();
    if contents_visible {
        // ── (i) Negative z-index children (paint behind text) ────────────────
        if !suppress_z {
            let eff_children = node.rendered_children();
            let mut negative_z = Vec::new();
            for child in eff_children {
                collect_explicit_z_descendants(
                    child,
                    child_ctx.sticky_containing_block,
                    &mut Vec::new(),
                    &mut negative_z,
                    child_ctx.z_subtrees,
                );
            }
            negative_z.retain(|(c, _)| stacking_order_level(c) < 0
                && !behind_planes.iter().any(|(plane, _)| plane.node_id == c.node_id));
            negative_z.sort_by_key(|(c, _)| stacking_order_level(c));
            let mut z_ctx = child_ctx;
            z_ctx.suppress_deferred_z_descendants = false;
            for (child, ancestry) in negative_z {
                z_ctx.sticky_containing_block = ancestry.containing_block;
                build_deferred_positioned_box(child, &ancestry.nodes, list, &z_ctx);
            }
        }

        // ── (j) ::before pseudo-element (fallback when line_cache is empty) ────
        if !node.suppresses_rendered_children() && !node.style.before_content.is_empty()
            && node.layout.line_cache.is_empty()
            && !matches!(node.used_display(), Display::Inline)
        {
            emit_generated_pseudo_content(
                list,
                node,
                &node.style.before_content,
                node.style.before_style.as_deref().unwrap_or(&node.style),
                eff_sx,
                eff_sy,
                ctx.transform_ctx,
            );
        }

        // ── (k) Inline text content (line_cache) ─────────────────────────────
        //
        // Flex/grid containers usually lay out children as independent items,
        // but some inline descendant trees are represented by the container's
        // own line cache. Suppress the container cache only when a direct child
        // element has its own line cache to paint; otherwise real page text can
        // disappear while avoiding duplicate button/link labels.
        let is_flex_or_grid = matches!(
            node.used_display(),
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        let paints_own_inline_text =
            !is_flex_or_grid || !direct_child_element_has_owned_inline_text_paint(node);
        if let Some(commands) = deferred_text.filter(|_| paint_self && !node.suppresses_rendered_children()) {
            push_inline_descendant_box_backgrounds(node, list, &child_ctx);
            list.commands.extend(commands);
        }
        if paint_self && !node.suppresses_rendered_children()
            && paints_own_inline_text && !node.layout.line_cache.is_empty() {
            // CSS 2 Appendix E: ordinary floats precede in-flow inline content.
            // Keep positioned/stacking-context descendants in their deferred phase.
            if !is_flex_or_grid {
                collect_line_float_children(node, &mut Vec::new(), &mut line_floats);
            }
            for (child, ancestors) in &line_floats {
                let float_ctx = BuildContext {
                    suppress_deferred_z_descendants: true,
                    line_floats_prepainted: false,
                    selection_parent: ancestors.last().copied().or(Some(node)),
                    selection_owner: (child.node_id != 0).then_some((child.node_id, 0)),
                    ..child_ctx
                };
                if ancestors.is_empty() {
                    build_for_box(child, list, &float_ctx);
                } else {
                    build_deferred_positioned_box(child, ancestors, list, &float_ctx);
                }
            }
            push_inline_descendant_box_backgrounds(
                node,
                list,
                &child_ctx,
            );
            build_inline_text(
                node,
                eff_style,
                list,
                ctx,
                child_sx,
                child_sy,
                ctx.paint_clip,
            );
        }
        if paint_self
            && !node.has_css_replacement_image()
            && node.is_pseudo_element()
            && !node.text.is_empty()
            && node.layout.line_cache.is_empty()
        {
            emit_generated_pseudo_content(
                list,
                node,
                &node.text,
                &node.style,
                child_sx,
                child_sy,
                ctx.transform_ctx,
            );
        }

        // ── (l) ::after pseudo-element (fallback when line_cache is empty) ─────
        if !node.suppresses_rendered_children() && !node.style.after_content.is_empty()
            && node.layout.line_cache.is_empty()
            && !matches!(node.used_display(), Display::Inline)
        {
            let mut after_offset = 0.0f32;
            if !node.style.before_content.is_empty() {
                let ps = node.style.before_style.as_deref().unwrap_or(&node.style);
                let fpx = ps
                    .font_size_px(
                        ctx.transform_ctx.root_font_px,
                        ctx.transform_ctx.root_font_px,
                    )
                    .max(1.0);
                after_offset = node.style.before_content.chars().count() as f32 * fpx * 0.55 + 6.0;
            }
            emit_generated_pseudo_content_offset(
                list,
                node,
                &node.style.after_content,
                node.style.after_style.as_deref().unwrap_or(&node.style),
                eff_sx,
                eff_sy,
                after_offset,
                ctx.transform_ctx,
            );
        }

        // ── (m) List markers ─────────────────────────────────────────────────
        if paint_self && node.used_display() == Display::ListItem
            && !node.children.iter().any(|child| child.tag == "::marker")
        {
            build_list_marker(node, list, ctx, eff_sx, eff_sy);
        }

        // ── (n) HR ───────────────────────────────────────────────────────────
        if paint_self && !node.has_css_replacement_image() && node.tag == "hr" {
            let cr = node.layout.border_rect;
            let y_hr = cr.y + cr.h / 2.0 - eff_sy;
            list.push(PaintCmd::HorizontalRule {
                x1: cr.x - eff_sx,
                y1: y_hr,
                x2: cr.right() - eff_sx,
            });
        }

        // ── (o) Form elements (content only — box decoration handled by CSS steps above)
        if paint_self && !node.has_css_replacement_image() {
            build_form_element(node, list, eff_sx, eff_sy, ctx.transform_ctx.root_font_px,
                ctx.font_system, ctx.root_style);
        }

        build_box_replaced_content(node, list, ctx, paint_self, font_px,
            (eff_sx, eff_sy), (radii_arr, radii_y_arr), svg_paint_may_move);

        // ── (q) Children: normal flow, then explicit z-index descendants ────
        // Plain inline pseudo text is handled above. Materialized atomic and
        // block pseudo boxes paint like other children; fixed boxes are deferred.
        {
            let eff_children = node.rendered_children();
            let is_renderable = |c: &WebCore| -> bool {
                !matches!(c.used_display(), Display::None)
                    && !behind_planes.iter().any(|(plane, _)| plane.node_id == c.node_id)
                    && (c.tag != "#text"
                        || (!c.text.trim().is_empty()
                            && !matches!(node.used_display(), Display::Inline)
                            && (matches!(
                                node.used_display(),
                                Display::Flex
                                    | Display::InlineFlex
                                    | Display::Grid
                                    | Display::InlineGrid
                            ) || node.layout.line_cache.is_empty())))
                    && (!matches!(c.tag.as_str(), "::before" | "::after" | "::marker")
                        || c.children.iter().any(WebCore::is_image_element)
                        || c.style.is_positioned()
                        || c.style.is_block_level()
                        || matches!(
                            c.used_display(),
                            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
                        ))
                    && c.style.position != Position::Fixed
            };

            let mut deferred_z = Vec::new();
            if !suppress_z {
                for child in eff_children {
                    collect_explicit_z_descendants(
                        child,
                        child_ctx.sticky_containing_block,
                        &mut Vec::new(),
                        &mut deferred_z,
                        child_ctx.z_subtrees,
                    );
                }
            }

            let mut normal_ctx = child_ctx;
            normal_ctx.inline_backgrounds_prepainted = ctx.inline_backgrounds_prepainted
                || paints_deferred_text || (paints_own_inline_text && !node.layout.line_cache.is_empty());
            normal_ctx.line_floats_prepainted = child_ctx.line_floats_prepainted
                || !line_floats.is_empty();
            normal_ctx.suppress_deferred_z_descendants = suppress_z || !deferred_z.is_empty();

            if !matches!(
                node.tag.as_str(),
                "input" | "select" | "textarea" | "progress" | "meter" | "video" | "audio"
            ) {
                let mut contents_work = Vec::new();
                for child in eff_children {
                    if child.used_display() == Display::Contents {
                        contents_work.extend(child.rendered_children().iter().rev());
                        while let Some(descendant) = contents_work.pop() {
                            if descendant.used_display() == Display::Contents {
                                contents_work.extend(descendant.rendered_children().iter().rev());
                            } else if is_renderable(descendant) {
                                // Text flattened into our line cache is already
                                // painted here, just like direct text children.
                                build_for_box(descendant, list, &normal_ctx);
                            }
                        }
                        continue;
                    }
                    if is_renderable(child) {
                        build_for_box(child, list, &normal_ctx);
                    }
                }
            }

            // Table-owned track/group borders cover in-flow cell backgrounds,
            // but stay below positioned descendants in the table paint order.
            if paint_background && node.used_display() == Display::Table {
                build_collapsed_border_segments(node, list, child_sx, child_sy);
            }
            deferred_z.retain(|(c, _)| {
                (is_renderable(c) || c.style.position == Position::Fixed)
                    && stacking_order_level(c) >= 0
            });
            deferred_z.sort_by_key(|(c, _)| stacking_order_level(c));
            let mut z_ctx = child_ctx;
            for (child, ancestry) in deferred_z {
                z_ctx.sticky_containing_block = ancestry.containing_block;
                z_ctx.suppress_deferred_z_descendants = child.style.z_index_is_auto;
                build_deferred_positioned_box(child, &ancestry.nodes, list, &z_ctx);
            }
        }
    }

    build_element_scrollbar(node, eff_style, list, eff_sx, eff_sy);

    if eff_style.has_resize_grip() {
        let mode = match eff_style.resize.axes(eff_style.writing_mode) {
            (true, true) => 1,
            (true, false) => 2,
            (false, true) => 3,
            (false, false) => 0,
        };
        list.push(PaintCmd::ResizeGrip {
            rect: eff_style.resize.grip_rect(Rect::new(px, py, pw, ph), eff_style.direction),
            color: Color::rgba(0, 0, 0, 120),
            mode,
            from_left: eff_style.direction == Direction::RTL,
        });
    }

    // ── Pop in reverse order ─────────────────────────────────────────────────
    if has_text_gradient {
        list.push(PaintCmd::PopTextGradient);
    }
    if overflow_clips {
        // Deferred positioned descendants can leave an otherwise empty normal
        // flow clip scope. Keep the deferred scope that actually contains paint.
        if list.commands.len() == overflow_command_start + 1 {
            list.commands.truncate(overflow_command_start);
        } else {
            list.push(PaintCmd::PopClip);
        }
    }
    if clip_path_rect.is_some() || clip_path_polygon.is_some() || clip_path_svg.is_some() {
        list.push(PaintCmd::PopClip);
    }
    if has_mask_layer {
        list.push(PaintCmd::PopMask);
    }
    if has_filter {
        list.push(PaintCmd::PopFilter);
    }
    if legacy_clip.is_some() {
        list.push(PaintCmd::PopClip);
    }
    if has_transform {
        list.push(PaintCmd::PopTransform);
    }
    if blend != 0 {
        list.push(PaintCmd::PopBlendMode);
    }
    if eff_style.opacity < 1.0 {
        list.push(PaintCmd::PopOpacity);
    }
    if stacking {
        list.push(PaintCmd::EndStackingContext);
    }
    if let Some(start) = sticky_command_start
        && sticky_subtree_has_paint(&list.commands[start..])
    {
        list.has_scroll_dependent_sticky = true;
    }
    // TODO: clip-path masks — no PaintCmd variant yet
}

pub(super) fn build_element_scrollbar(
    node: &WebCore,
    style: &ComputedStyle,
    list: &mut DisplayList,
    sx: f32,
    sy: f32,
) {
    let cr = node.layout.content_rect;
    let pr = node.layout.padding_rect;
    let scrollbar_w = style.scrollbar_width_px();
    let overflow = node.used_overflow_for_style(style);
    let show_vertical = matches!(overflow.1, Overflow::Scroll)
        || (matches!(overflow.1, Overflow::Auto) && node.layout.scroll_height > cr.h);
    let scrollport_w = node.scrollport_content_width();
    let show_horizontal = matches!(overflow.0, Overflow::Scroll)
        || (matches!(overflow.0, Overflow::Auto) && node.layout.scroll_width > scrollport_w);
    if scrollbar_w <= 0.0 {
        return;
    }

    let (default_thumb, default_track) = crate::types::scrollbar_hit::default_scrollbar_colors();
    let thumb_col = style
        .scrollbar_thumb_color
        .unwrap_or(default_thumb);
    let track_col = style
        .scrollbar_track_color
        .unwrap_or(default_track);

    if show_vertical {
        let track_h = (pr.h - if show_horizontal { scrollbar_w } else { 0.0 }).max(0.0);
        if track_h > 0.0 {
            let scrollable_h = node.layout.scroll_height.max(cr.h) + (pr.h - cr.h).max(0.0);
            let thumb_h = (track_h * pr.h / scrollable_h).max(20.0).min(track_h);
            let max_scroll = (node.layout.scroll_height - cr.h).max(0.0);
            let thumb_y = if max_scroll > 0.0 && track_h > thumb_h {
                node.layout.scroll_top * (track_h - thumb_h) / max_scroll
            } else {
                0.0
            };
            let track_x = pr.x - sx + pr.w - scrollbar_w;
            let track_y = pr.y - sy;

            list.push(PaintCmd::FillRect {
                rect: Rect::new(track_x, track_y, scrollbar_w, track_h),
                color: track_col,
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            });
            list.push(PaintCmd::FillRect {
                rect: Rect::new(
                    track_x + 1.0,
                    track_y + thumb_y + 1.0,
                    (scrollbar_w - 2.0).max(1.0),
                    (thumb_h - 2.0).max(1.0),
                ),
                color: thumb_col,
                radius: [3.0; 4],
                radius_y: [3.0; 4],
            });
        }
    }

    if show_horizontal {
        let (left_gutter, right_gutter) = style.scrollbar_gutter_edges(show_vertical);
        let track_x = pr.x - sx + if left_gutter { scrollbar_w } else { 0.0 };
        let track_w = (pr.w
            - if left_gutter { scrollbar_w } else { 0.0 }
            - if right_gutter { scrollbar_w } else { 0.0 })
        .max(0.0);
        if track_w > 0.0 {
            let scrollable_w =
                node.layout.scroll_width.max(scrollport_w) + (track_w - scrollport_w).max(0.0);
            let thumb_w = (track_w * track_w / scrollable_w).max(20.0).min(track_w);
            let max_scroll = (node.layout.scroll_width - scrollport_w).max(0.0);
            let thumb_x = if max_scroll > 0.0 && track_w > thumb_w {
                node.layout.scroll_left * (track_w - thumb_w) / max_scroll
            } else {
                0.0
            };
            let track_y = pr.y - sy + pr.h - scrollbar_w;

            list.push(PaintCmd::FillRect {
                rect: Rect::new(track_x, track_y, track_w, scrollbar_w),
                color: track_col,
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            });
            list.push(PaintCmd::FillRect {
                rect: Rect::new(
                    track_x + thumb_x + 1.0,
                    track_y + 1.0,
                    (thumb_w - 2.0).max(1.0),
                    (scrollbar_w - 2.0).max(1.0),
                ),
                color: thumb_col,
                radius: [3.0; 4],
                radius_y: [3.0; 4],
            });
        }
    }

    if show_vertical && show_horizontal {
        list.push(PaintCmd::FillRect {
            rect: Rect::new(
                pr.x - sx + pr.w - scrollbar_w,
                pr.y - sy + pr.h - scrollbar_w,
                scrollbar_w,
                scrollbar_w,
            ),
            color: track_col,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
    }
}

fn prepare_image_gradient(
    image: &BackgroundLayer,
    tile: Rect,
    font_px: f32,
    color: Color,
    context: TransformCtx,
) -> GradientPaint {
    let rect = Rect::new(0.0, 0.0, tile.w, tile.h);
    let cx = image
        .gradient_radial_position_x
        .resolve_vp(font_px, tile.w, context.root_font_px, context.viewport_w, context.viewport_h);
    let cy = image
        .gradient_radial_position_y
        .resolve_vp(font_px, tile.h, context.root_font_px, context.viewport_w, context.viewport_h);
    let (rx, ry, solid) = radial_gradient_used_radii(
        RadialGradientInput {
            gradient_radial_shape: image.gradient_radial_shape,
            gradient_radial_size: image.gradient_radial_size,
            gradient_radial_radius_x: &image.gradient_radial_radius_x,
            gradient_radial_radius_y: &image.gradient_radial_radius_y,
        },
        tile.w,
        tile.h,
        cx,
        cy,
        TransformCtx { font_px, ..context },
    );
    let stops = if image.gradient_stops.iter().any(|stop| stop.current_color) {
        std::borrow::Cow::Owned(
            image
                .gradient_stops
                .iter()
                .cloned()
                .map(|mut stop| {
                    if stop.current_color {
                        stop.color = color;
                    }
                    stop
                })
                .collect::<Vec<_>>(),
        )
    } else {
        std::borrow::Cow::Borrowed(image.gradient_stops.as_slice())
    };
    let mut stops = crate::css::resolve_gradient_color_stops_in_space(
        &stops,
        gradient_line_length(
            image.gradient_type,
            image.gradient_direction,
            image.gradient_angle,
            rect,
            rx,
        ),
        TransformCtx { font_px, ..context },
        image.gradient_interpolation,
    );
    if image.gradient_type.paint_kind() == 2
        && solid
        && let Some(&(color, _)) = stops.last()
    {
        stops.clear();
        stops.push((color, 0.0));
    }
    GradientPaint {
        rect,
        gradient_type: image.gradient_type.paint_kind(),
        angle: image.gradient_angle,
        direction: image.gradient_direction,
        radial_center_x: cx,
        radial_center_y: cy,
        radial_radius_x: rx,
        radial_radius_y: ry,
        stops,
    }
}

#[derive(Clone, Copy)]
struct RadialGradientInput<'a> {
    gradient_radial_shape: GradientRadialShape,
    gradient_radial_size: GradientRadialSize,
    gradient_radial_radius_x: &'a CssLength,
    gradient_radial_radius_y: &'a CssLength,
}

fn radial_gradient_used_radii(
    style: RadialGradientInput<'_>,
    w: f32,
    h: f32,
    cx: f32,
    cy: f32,
    context: TransformCtx,
) -> (f32, f32, bool) {
    let (rx, ry) = radial_gradient_shape_radii(style, w, h, cx, cy, context);
    // CSS Images 3 defines zero-radius shapes by their limiting geometry, not
    // a one-pixel substitute. Keep length stops meaningful on that tiny ray.
    const LIMITING_RADIUS: f32 = 1.0e-6;
    const LIMITING_EXTENT_FACTOR: f32 = 1.0e6;
    if style.gradient_radial_shape == GradientRadialShape::Circle {
        if rx == 0.0 {
            return (LIMITING_RADIUS, LIMITING_RADIUS, false);
        }
    } else {
        let large_radius = w.max(h).max(1.0) * LIMITING_EXTENT_FACTOR;
        // Zero width takes precedence when both ellipse radii are zero.
        if rx == 0.0 {
            return (LIMITING_RADIUS, large_radius, false);
        }
        if ry == 0.0 {
            return (large_radius, LIMITING_RADIUS, true);
        }
    }
    (rx, ry, false)
}

fn radial_gradient_shape_radii(
    style: RadialGradientInput<'_>,
    w: f32,
    h: f32,
    cx: f32,
    cy: f32,
    context: TransformCtx,
) -> (f32, f32) {
    let used_radius = |radius: f32| radius.max(0.0);
    if !style.gradient_radial_radius_x.is_auto() {
        let rx = style
            .gradient_radial_radius_x
            .resolve_vp(context.font_px, w, context.root_font_px, context.viewport_w, context.viewport_h);
        let ry = style
            .gradient_radial_radius_y
            .resolve_vp(context.font_px, h, context.root_font_px, context.viewport_w, context.viewport_h);
        return match style.gradient_radial_shape {
            GradientRadialShape::Circle => {
                let r = used_radius(rx.max(ry));
                (r, r)
            }
            GradientRadialShape::Ellipse => (used_radius(rx), used_radius(ry)),
        };
    }
    // CSS Images sizes against extended edge lines, including outside centers.
    let left = cx.abs();
    let right = (w - cx).abs();
    let top = cy.abs();
    let bottom = (h - cy).abs();
    match style.gradient_radial_size {
        GradientRadialSize::ClosestSide => match style.gradient_radial_shape {
            GradientRadialShape::Circle => {
                let r = used_radius(left.min(right).min(top.min(bottom)));
                (r, r)
            }
            GradientRadialShape::Ellipse => {
                (used_radius(left.min(right)), used_radius(top.min(bottom)))
            }
        },
        GradientRadialSize::FarthestSide => match style.gradient_radial_shape {
            GradientRadialShape::Circle => {
                let r = used_radius(left.max(right).max(top.max(bottom)));
                (r, r)
            }
            GradientRadialShape::Ellipse => {
                (used_radius(left.max(right)), used_radius(top.max(bottom)))
            }
        },
        GradientRadialSize::ClosestCorner => {
            let dx = left.min(right);
            let dy = top.min(bottom);
            match style.gradient_radial_shape {
                GradientRadialShape::Circle => {
                    let r = used_radius(dx.hypot(dy));
                    (r, r)
                }
                GradientRadialShape::Ellipse => (
                    used_radius(dx * std::f32::consts::SQRT_2),
                    used_radius(dy * std::f32::consts::SQRT_2),
                ),
            }
        }
        GradientRadialSize::FarthestCorner => {
            let dx = left.max(right);
            let dy = top.max(bottom);
            match style.gradient_radial_shape {
                GradientRadialShape::Circle => {
                    let r = used_radius(dx.hypot(dy));
                    (r, r)
                }
                GradientRadialShape::Ellipse => (
                    used_radius(dx * std::f32::consts::SQRT_2),
                    used_radius(dy * std::f32::consts::SQRT_2),
                ),
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Inline text using EXACT layout positions
// ═══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
thread_local! {
    static INLINE_DEFERRED_OWNER_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn inline_run_deferred_paint_owner(root: &WebCore, path: &[usize]) -> Option<usize> {
    #[cfg(test)]
    INLINE_DEFERRED_OWNER_RESOLUTIONS.with(|count| count.set(count.get() + 1));
    let mut current = root;
    let mut owner = None;
    for &step in path {
        current = current.effective_children().get(step)?;
        if !current.is_text_node() && !matches!(current.used_display(), Display::Inline | Display::Contents) {
            return None; // Atomic/block contents have their own text recording.
        }
        // Moving a paragraph-local clip beneath a new transform would change
        // its coordinate space. Transformable/atomic boxes record their own
        // contents instead; non-replaced inlines cannot establish that matrix.
        if !current.is_text_node() && current.transform_applies() {
            return None;
        }
        if current.used_display() == Display::Inline && !current.is_text_node()
            && current.layout.line_cache.is_empty()
        {
            if creates_stacking_context(current) {
                owner = Some(current as *const WebCore as usize);
            }
        }
    }
    owner
}

fn inline_run_text_gradient_owner<'a>(root: &'a WebCore, path: &[usize]) -> Option<&'a WebCore> {
    let mut current = root;
    let mut owner = has_text_background_fill(&root.style).then_some(root);
    for &step in path {
        current = current.effective_children().get(step)?;
        let style = &current.style;
        if !current.is_text_node() && current.used_display() != Display::Contents
            && has_text_background_fill(style)
        {
            owner = Some(current);
        }
    }
    owner
}

struct InlineOwnerTextGradients {
    whole: Option<PaintCmd>,
    fragments: Vec<(Rect, PaintCmd)>,
    row_bottoms: Vec<f32>,
}

impl InlineOwnerTextGradients {
    fn for_run(&self, run: Rect) -> Option<PaintCmd> {
        if self.fragments.is_empty() { return self.whole.clone(); }
        let end = self.fragments.partition_point(|(fragment, _)| fragment.y < run.bottom());
        let start = self.row_bottoms.partition_point(|bottom| *bottom <= run.y).min(end);
        self.fragments[start..end].iter().filter_map(|(fragment, command)| {
            let width = fragment.right().min(run.right()) - fragment.x.max(run.x);
            let height = fragment.bottom().min(run.bottom()) - fragment.y.max(run.y);
            (width > 0.0 && height > 0.0).then_some((width * height, command))
        }).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, command)| command.clone())
    }
}

#[cfg(test)]
thread_local! {
    static INLINE_GRADIENT_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INLINE_GRADIENT_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INLINE_GRADIENT_QUERY_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INLINE_GRADIENT_QUERY_RECORDINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
struct InlineGradientQueryGuard;

#[cfg(test)]
impl InlineGradientQueryGuard {
    fn enter() -> Self {
        INLINE_GRADIENT_QUERIES.with(|count| count.set(count.get() + 1));
        INLINE_GRADIENT_QUERY_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

#[cfg(test)]
impl Drop for InlineGradientQueryGuard {
    fn drop(&mut self) {
        INLINE_GRADIENT_QUERY_DEPTH.with(|depth| depth.set(depth.get() - 1));
    }
}

fn inline_fragment_text_gradients(
    owner: &WebCore, style: &ComputedStyle, length_ctx: TransformCtx, sx: f32, sy: f32,
) -> Vec<(Rect, PaintCmd)> {
    let mut fragments = Vec::new();
    let mut relative = std::collections::HashMap::<(u32, u32), GradientPaint>::new();
    inline_background_fragment_areas(owner, style.background_origin, BackgroundClip::Text,
        sx, sy, |content, origin, clip, _, _, _| {
            // Owner style/context are fixed for this recording. Translation
            // changes projection, not image sizing, radial geometry, or stops.
            let gradient = relative.entry((origin.w.to_bits(), origin.h.to_bits()))
                .or_insert_with(|| resolved_background_gradient(style, length_ctx,
                    Rect::new(0.0, 0.0, origin.w, origin.h)));
            let mut projected = gradient.clone();
            projected.rect.x += origin.x;
            projected.rect.y += origin.y;
            fragments.push((content, text_gradient_fill(projected, text_background_color(style), clip)));
        });
    fragments
}

fn inline_owner_text_gradients(owner: &WebCore, ctx: &BuildContext<'_>, sx: f32, sy: f32) -> InlineOwnerTextGradients {
    #[cfg(test)]
    let _query = InlineGradientQueryGuard::enter();
    if !text_background_source_eligible(owner, ctx) {
        return InlineOwnerTextGradients { whole: None, fragments: Vec::new(), row_bottoms: Vec::new() };
    }
    let style = effective_paint_style(owner, ctx);
    let length_ctx = TransformCtx {
        font_px: style.font_size_px(ctx.transform_ctx.root_font_px, ctx.transform_ctx.root_font_px),
        ..ctx.transform_ctx
    };
    let (px, py) = decoration_paint_position(owner, ctx, sx, sy);
    let sx = owner.layout.padding_rect.x - px;
    let sy = owner.layout.padding_rect.y - py;
    let principal = owner.layout.principal_box_rects(owner.used_display());
    let (attachment, origin, clip) = if has_text_background_gradient(style) {
        (style.background_attachment, style.background_origin, style.background_clip)
    } else { background_color_layer(style) };
    let geometry = background_layer_geometry(owner, style, ctx, principal, sx, sy,
        attachment, origin, clip, None);
    let mut fragments = Vec::new();
    if has_text_background_gradient(style)
        && geometry.areas.used_attachment == crate::types::BackgroundAttachment::Scroll
    {
        fragments = inline_fragment_text_gradients(owner, style, length_ctx, sx, sy);
    }
    if !fragments.is_empty() {
        let mut bottom = f32::NEG_INFINITY;
        let row_bottoms = fragments.iter().map(|(rect, _)| {
            bottom = bottom.max(rect.bottom());
            bottom
        }).collect();
        return InlineOwnerTextGradients { whole: None, fragments, row_bottoms };
    }
    InlineOwnerTextGradients {
        whole: if has_text_background_fill(style) {
            resolved_text_background_fill(style, length_ctx,
                geometry.areas.origin, geometry.areas.painting_clip).map(|mut fill| {
                    set_background_paint_space(&mut fill, text_background_paint_space(style, geometry.space));
                    fill
                })
        } else { None },
        fragments,
        row_bottoms: Vec::new(),
    }
}

#[cfg(test)]
mod inline_text_gradient_resolver_tests {
    use super::*;

    fn document(markup: &str) -> crate::Document {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        renderer.load_html_vp(&format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}</style>{markup}"), 400.0, 300.0)
    }

    fn with_context<T>(owner: &WebCore, run: impl FnOnce(BuildContext<'_>) -> T) -> T {
        let visited = std::collections::HashSet::new();
        let svg_ids = std::collections::HashMap::new();
        let svg_masks = std::collections::HashMap::new();
        let viewport = Rect::new(0.0, 0.0, 400.0, 300.0);
        run(BuildContext {
            background_transform_capture: false,
            root_style: &owner.style, raster_scale: 1.0, mask_sample_clip: viewport,
            z_subtrees: None, background_positions: None, collapsed_table: false,
            selection: &[], selection_parent: None, selection_owner: None,
            deferred_inline_text: None, inline_background_pass: false,
            inline_backgrounds_prepainted: false, line_floats_prepainted: false,
            svg_ids: &svg_ids, svg_masks: &svg_masks, svg_ids_fingerprint: 0,
            subtree_bounds: None, scroll_x: 0.0, scroll_y: 0.0,
            sticky_scroll_x: 0.0, sticky_scroll_y: 0.0,
            sticky_scroll_container: None, sticky_containing_block: None,
            hovered_id: 0, active_id: 0, visited_hrefs: &visited, base_url: "",
            clip: viewport, paint_clip: viewport, descendant_paint_may_escape: false,
            suppress_deferred_z_descendants: false, viewport_overflow_body: None,
            canvas_background_body: None, canvas_background: None,
            font_system: None, font_fingerprint: 0,
            transform_ctx: TransformCtx { font_px: 16.0, root_font_px: 16.0,
                viewport_w: 400.0, viewport_h: 300.0 },
        })
    }

    fn background_text_replay_fixture(markup: &str) -> (crate::Renderer, DisplayList) {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let doc = renderer.load_html_vp(&format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}</style>{markup}"), 400.0, 300.0);
        let list = build_display_list(&doc.root, 400.0, 300.0);
        (renderer, list)
    }

    fn background_text_replay_pixels(renderer: &mut crate::Renderer, list: &DisplayList,
        scale: f32, scroll_y: f32) -> Vec<u8> {
        let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32, (300.0 * scale) as u32).unwrap();
        super::super::display_list_replay::replay_with_scroll(list, &mut pixels, scale,
            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, scroll_y);
        pixels.data().to_vec()
    }

    fn assert_background_text_pixels(actual: &[u8], expected: &[u8]) {
        assert!(expected.chunks_exact(4).any(|pixel| pixel[3] > 0), "reference must contain visible paint");
        assert_eq!(actual.len(), expected.len());
        for (index, (actual, expected)) in actual.chunks_exact(4).zip(expected.chunks_exact(4)).enumerate() {
            // Solid glyph recoloring and ordinary foreground text may round
            // premultiplied color once at different stages, but not move ink.
            assert_eq!(actual[3], expected[3], "coverage at pixel {index}");
            assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 1),
                "color at pixel {index}: {actual:?} != {expected:?}");
        }
    }

    #[test]
    fn background_attachment_fixed_solid_text_below_fold_matches_foreground_at_each_scroll() {
        // A uniform color has no image anchor. Within the owner's painting
        // area, glyph-clipped red must match independently painted red text.
        for tag in ["div", "span"] {
            let markup = |paint| format!("<div style='height:600px'></div><div><{tag} style='width:160px;height:40px;padding:8px;{paint}'>Ink <b>More</b></{tag}></div>");
            let (mut renderer, list) = background_text_replay_fixture(&markup(
                "background:red;background-clip:text;background-attachment:fixed;color:transparent"));
            let (mut reference_renderer, reference) = background_text_replay_fixture(&markup("color:red"));
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::PushTextGradient { space: BackgroundPaintSpace::Scroll, rect, .. }
                    if rect.y >= 590.0)), "physical color geometry stays in document space");
            for scale in [1.0, 2.0] {
                for scroll_y in [560.0, 580.0, 600.0] {
                    let actual = background_text_replay_pixels(&mut renderer, &list, scale, scroll_y);
                    let expected = background_text_replay_pixels(&mut reference_renderer, &reference, scale, scroll_y);
                    assert_background_text_pixels(&actual, &expected);
                }
            }
        }
    }

    #[test]
    fn background_attachment_mixed_text_then_box_clip_color_matches_rectangular_background() {
        // Backgrounds 3 assigns color to the bottom layer's clip. Transparent
        // image layers cannot change the rectangular, half-alpha color below.
        for tag in ["div", "span"] {
            let markup = |paint| format!("<div style='padding:20px'><{tag} style='width:160px;height:40px;padding:8px;color:transparent;{paint}'>Ink <b>More</b></{tag}></div>");
            let (mut renderer, list) = background_text_replay_fixture(&markup(
                "background-color:rgba(200,40,70,.5);background-image:linear-gradient(transparent,transparent),none;background-clip:text,border-box"));
            let (mut reference_renderer, reference) = background_text_replay_fixture(&markup(
                "background-color:rgba(200,40,70,.5)"));
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::FillRect { color, .. } if color.a > 0 && color.a < 255)));
            for command in &list.commands {
                if let PaintCmd::PushTextGradient { background_color, .. } = command {
                    assert_eq!(*background_color, Color::TRANSPARENT,
                        "the first text-clipped image must not repaint rectangular color on glyphs");
                }
            }
            for scale in [1.0, 2.0] {
                let actual = background_text_replay_pixels(&mut renderer, &list, scale, 0.0);
                let expected = background_text_replay_pixels(&mut reference_renderer, &reference, scale, 0.0);
                assert_background_text_pixels(&actual, &expected);
            }
        }
    }

    #[test]
    fn background_attachment_mixed_box_then_text_clip_color_matches_foreground() {
        // With the bottom layer clipped to text, transparent image layers leave
        // only colored glyphs, not a colored padding or inter-glyph rectangle.
        for tag in ["div", "span"] {
            let markup = |paint| format!("<div style='padding:20px'><{tag} style='width:160px;height:40px;padding:8px;{paint}'>Ink <b>More</b></{tag}></div>");
            let (mut renderer, list) = background_text_replay_fixture(&markup(
                "background-color:rgba(200,40,70,.5);background-image:linear-gradient(transparent,transparent),none;background-clip:border-box,text;color:transparent"));
            let (mut reference_renderer, reference) = background_text_replay_fixture(&markup(
                "color:rgba(200,40,70,.5)"));
            assert!(!list.commands.iter().any(|command| matches!(command,
                PaintCmd::FillRect { color, .. } | PaintCmd::BackgroundColor { color, .. }
                    if color.a > 0)), "text-clipped color must not emit a box or run fill");
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::PushTextGradient { .. })), "bottom-layer text color requires a glyph fill");
            for scale in [1.0, 2.0] {
                let actual = background_text_replay_pixels(&mut renderer, &list, scale, 0.0);
                let expected = background_text_replay_pixels(&mut reference_renderer, &reference, scale, 0.0);
                assert_background_text_pixels(&actual, &expected);
            }
        }
    }

    fn reset_work() {
        INLINE_GRADIENT_QUERIES.with(|count| count.set(0));
        INLINE_GRADIENT_QUERY_RECORDINGS.with(|count| count.set(0));
        INLINE_GRADIENT_RESOLUTIONS.with(|count| count.set(0));
    }

    fn assert_no_query_recording() {
        assert!(INLINE_GRADIENT_QUERIES.with(|count| count.get()) > 0);
        assert_eq!(INLINE_GRADIENT_QUERY_DEPTH.with(|count| count.get()), 0);
        assert_eq!(INLINE_GRADIENT_QUERY_RECORDINGS.with(|count| count.get()), 0,
            "fill queries must never enter build_for_box");
    }

    #[test]
    fn inline_text_gradient_resolver_fallback_matches_normal_fill_for_origins_stops_and_solid() {
        for background in ["linear-gradient(90deg,red 12px,blue 100%)",
            "radial-gradient(ellipse 30px 20px at 25% 75%,red 4px,blue 100%)", "none"] {
            for origin in ["content-box", "padding-box", "border-box"] {
                let doc = document(&format!("<div id=owner style='width:120px;height:40px;padding:5px 9px;border:2px solid black;background-image:{background};background-color:red;background-origin:{origin};background-size:50% 100%;background-position:25% 0;background-clip:text;color:transparent'>Ink</div>"));
                let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
                with_context(owner, |ctx| {
                    reset_work();
                    let query = inline_owner_text_gradients(owner, &ctx, 13.0, 7.0);
                    assert_no_query_recording();
                    assert!(query.fragments.is_empty());
                    let mut recorded = DisplayList::new();
                    let ctx = BuildContext { scroll_x: 13.0, scroll_y: 7.0, ..ctx };
                    build_for_box(owner, &mut recorded, &ctx);
                    let normal = recorded.commands.iter().find(|command|
                        matches!(command, PaintCmd::PushTextGradient { .. })).cloned();
                    assert!(query.whole.is_some());
                    assert_eq!(query.whole, normal, "{background}, origin={origin}");
                    if background.starts_with("linear") {
                        let origin = background_box_rect(owner.style.background_origin,
                            owner.layout.principal_box_rects(owner.used_display()), 13.0, 7.0);
                        let PaintCmd::PushTextGradient { rect, stops, .. } = query.whole.unwrap() else { unreachable!() };
                        assert_eq!(rect.w, origin.w / 2.0);
                        assert_eq!(rect.x, origin.x + origin.w / 8.0);
                        assert!((stops[0].1 - 12.0 / rect.w).abs() < 0.00001);
                    }
                });
            }
        }
        let style = ComputedStyle::default();
        assert!(resolved_text_background_fill(&style, TransformCtx::default(),
            Rect::new(0.0, 0.0, 20.0, 10.0), Rect::new(0.0, 0.0, 20.0, 10.0)).is_none());
    }

    #[test]
    fn inline_text_gradient_resolver_mask_readiness_does_not_admit_normal_paint() {
        let doc = document("<div id=owner style='width:120px;height:40px;mask-image:url(missing-gradient-mask.svg);background:linear-gradient(red,blue);background-clip:text;color:transparent'>Ink</div>");
        let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
        assert!(!owner.style.rare().mask_image_url.is_empty(), "fixture must request an unresolved mask");
        with_context(owner, |ctx| {
            reset_work();
            let query = inline_owner_text_gradients(owner, &ctx, 0.0, 0.0);
            assert_no_query_recording();
            assert!(query.whole.is_some(), "fill geometry is independent of mask readiness");
            let mut normal = DisplayList::new();
            build_for_box(owner, &mut normal, &ctx);
            assert!(normal.commands.is_empty(), "normal paint still rejects an unready mask");
        });
    }

    #[test]
    fn inline_text_gradient_resolver_uses_effective_visited_fill_without_admission_checks() {
        let mut doc = document("<a id=owner href=visited style='background:red;background-clip:text;color:transparent'>Ink</a>");
        let id = doc.query_selector("#owner").unwrap();
        let owner = doc.find_webcore_mut(id).unwrap();
        let mut visited_style = owner.style.as_ref().clone();
        visited_style.background_color = Color::rgb(0, 0, 255);
        std::sync::Arc::make_mut(&mut owner.style).visited_style = Some(Box::new(visited_style));
        with_context(owner, |ctx| {
            assert!(!owner.style.href.is_empty());
            let visited = [owner.style.href.clone()].into_iter().collect();
            let ctx = BuildContext { visited_hrefs: &visited,
                inline_backgrounds_prepainted: true, suppress_deferred_z_descendants: true,
                paint_clip: Rect::new(10000.0, 10000.0, 1.0, 1.0), ..ctx };
            reset_work();
            let query = inline_owner_text_gradients(owner, &ctx, 0.0, 0.0);
            assert_no_query_recording();
            let Some(PaintCmd::PushTextGradient { stops, .. }) = query.whole else { panic!("solid fill") };
            assert!(stops.iter().all(|(color, _)| *color == Color::rgb(0, 0, 255)));
        });
    }

    #[test]
    fn inline_text_gradient_resolver_sticky_and_captioned_table_use_painted_principal_boxes() {
        let doc = document("<div style='height:80px'></div><div id=sticky style='position:sticky;top:5px;width:120px;height:40px;padding:3px;background:red;background-clip:text'>Ink</div><table id=table style='border:2px solid black;padding:4px;background:red;background-clip:text'><caption style='height:30px'>Caption</caption><tr><td>Cell</td></tr></table>");
        let sticky = doc.get_node(doc.query_selector("#sticky").unwrap()).unwrap();
        with_context(sticky, |ctx| {
            let ctx = BuildContext { sticky_scroll_y: 90.0,
                sticky_containing_block: Some(Rect::new(0.0, 0.0, 400.0, 500.0)), ..ctx };
            reset_work();
            let query = inline_owner_text_gradients(sticky, &ctx, 13.0, 7.0);
            assert_no_query_recording();
            let (_, y) = sticky_paint_position(sticky, 13.0, 7.0,
                Rect::new(0.0, 90.0, 400.0, 300.0), ctx.sticky_containing_block, 16.0);
            let Some(PaintCmd::PushTextGradient { rect, .. }) = query.whole else { panic!("sticky fill") };
            assert_eq!(rect.y, y);
            assert_ne!(rect.y, sticky.layout.padding_rect.y - 7.0, "sticky clamp is exercised");
        });
        let table = doc.get_node(doc.query_selector("#table").unwrap()).unwrap();
        with_context(table, |ctx| {
            reset_work();
            let query = inline_owner_text_gradients(table, &ctx, 13.0, 7.0);
            assert_no_query_recording();
            let principal = table.layout.principal_box_rects(table.used_display());
            assert_ne!(principal.1, table.layout.padding_rect, "caption wrapper differs from table box");
            let Some(PaintCmd::PushTextGradient { rect, .. }) = query.whole else { panic!("table fill") };
            assert_eq!(rect, Rect::new(principal.1.x - 13.0, principal.1.y - 7.0, principal.1.w, principal.1.h));
        });
    }

    #[test]
    fn inline_text_gradient_resolver_fallback_work_is_per_owner_not_per_run() {
        for attachment in ["scroll", "fixed", "local"] {
            let doc = document(&format!("<p style='width:90px'><span id=owner style='background:linear-gradient(90deg,red 12px,blue);background-attachment:{attachment};background-clip:text;color:transparent'><b>One</b> Two <i>Three</i> Four Five Six Seven</span></p>"));
            reset_work();
            let list = build_display_list(&doc.root, 400.0, 300.0);
            assert_no_query_recording();
            assert_eq!(INLINE_GRADIENT_QUERIES.with(|count| count.get()), 1, "owner memoization at {attachment}");
            assert!(list.commands.iter().filter(|command| matches!(command, PaintCmd::Text { .. })).count() > 2);
            if attachment != "scroll" {
                assert_eq!(INLINE_GRADIENT_RESOLUTIONS.with(|count| count.get()), 1,
                    "fallback gradient resolution is not repeated per run");
                let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
                let expected = if attachment == "fixed" { Rect::new(0.0, 0.0, 400.0, 300.0) }
                    else { owner.layout.principal_box_rects(owner.used_display()).1 };
                let gradients: Vec<_> = list.commands.iter().filter_map(|command| match command {
                    PaintCmd::PushTextGradient { rect, stops, space, .. } => Some((rect, stops, space)),
                    _ => None,
                }).collect();
                assert!(gradients.len() > 2);
                for (rect, stops, space) in gradients {
                    assert_eq!(*rect, expected, "{attachment} positioning area");
                    assert_eq!(*space, if attachment == "fixed" { BackgroundPaintSpace::Viewport }
                        else { BackgroundPaintSpace::Scroll });
                    assert!((stops[0].1 - 12.0 / rect.w).abs() < 0.00001);
                }
            }
        }
    }

    #[test]
    fn background_attachment_recording_url_gradient_and_local_color_share_geometry() {
        for attachment in ["scroll", "fixed", "local"] {
            for image in ["linear-gradient(90deg,red,blue)", "url(attachment-fixture)"] {
                let mut doc = document(&format!("<div id=owner style='width:120px;height:40px;padding:5px 9px;border:2px solid black;overflow:hidden;border-radius:12px;background-color:red;background-image:{image};background-attachment:{attachment};background-origin:content-box;background-clip:content-box;background-size:50% 100%;background-position:25% 0;background-repeat:no-repeat'></div>"));
                let id = doc.query_selector("#owner").unwrap();
                let owner = doc.find_webcore_mut(id).unwrap();
                owner.layout.scroll_width = 300.0;
                owner.layout.scroll_height = 160.0;
                owner.layout.scroll_left = 19.25;
                owner.layout.scroll_top = 11.5;
                if image.starts_with("url") {
                    owner.bg_image_data = Some(std::sync::Arc::new(vec![255; 4 * 4 * 4]));
                    owner.bg_image_width = 4;
                    owner.bg_image_height = 4;
                }
                with_context(owner, |ctx| {
                    let ctx = BuildContext { scroll_x: 13.0, scroll_y: 7.0, ..ctx };
                    let expected = background_layer_geometry(owner, &owner.style, &ctx,
                        owner.layout.principal_box_rects(owner.used_display()), 13.0, 7.0,
                        owner.style.background_attachment, BackgroundClip::ContentBox,
                        BackgroundClip::ContentBox, None);
                    let mut list = DisplayList::new();
                    build_for_box(owner, &mut list, &ctx);
                    let (origin, clip, space) = list.commands.iter().find_map(|command| match command {
                        PaintCmd::Gradient { container, clip, space, .. }
                        | PaintCmd::BackgroundImage { container, clip, space, .. } => Some((*container, *clip, *space)),
                        _ => None,
                    }).expect("background image or gradient");
                    assert_eq!((origin, clip, space),
                        (expected.areas.origin, expected.areas.painting_clip, expected.space), "{attachment}: {image}");
                    if attachment == "local" {
                        assert_eq!(origin.w, 300.0);
                        assert_eq!(origin.h, 160.0);
                        assert!(list.commands.iter().any(|command| matches!(command,
                            PaintCmd::BackgroundColor { rect, space, .. }
                                if *rect == clip && *space == expected.space)));
                        assert!(list.commands.iter().any(|command| matches!(command,
                            PaintCmd::PushClip { rect, radius, .. }
                                if Some(*rect) == expected.areas.stationary_scrollport
                                    && radius.iter().any(|value| *value > 0.0))));
                    } else if attachment == "fixed" {
                        assert_eq!(origin, Rect::new(0.0, 0.0, 400.0, 300.0));
                        assert_eq!(clip.x, owner.layout.content_rect.x - 13.0);
                    } else {
                        assert!(!list.commands.iter().any(|command|
                            matches!(command, PaintCmd::BackgroundColor { .. })));
                    }
                });
            }
        }
    }

    #[test]
    fn background_attachment_recording_local_color_uses_bottom_layer() {
        let mut doc = document("<div id=owner style='width:120px;height:40px;padding:5px 9px;overflow:hidden;background:red;background-image:linear-gradient(red,blue),linear-gradient(green,blue);background-attachment:fixed,local;background-clip:border-box,content-box'></div>");
        let id = doc.query_selector("#owner").unwrap();
        let owner = doc.find_webcore_mut(id).unwrap();
        owner.layout.scroll_width = 300.0;
        owner.layout.scroll_height = 160.0;
        owner.layout.scroll_left = 19.0;
        owner.layout.scroll_top = 11.0;
        with_context(owner, |ctx| {
            let mut list = DisplayList::new();
            build_for_box(owner, &mut list, &ctx);
            let color_rect = list.commands.iter().find_map(|command| match command {
                PaintCmd::BackgroundColor { rect, space: BackgroundPaintSpace::Local { node_id, .. }, .. }
                    if *node_id == id => Some(*rect),
                _ => None,
            }).expect("color uses the last layer's local attachment");
            assert_eq!(color_rect, Rect::new(owner.layout.content_rect.x - 19.0,
                owner.layout.content_rect.y - 11.0, 300.0, 160.0));
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::Gradient { clip, space: BackgroundPaintSpace::Local { .. }, .. }
                    if *clip == color_rect)));
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::Gradient { space: BackgroundPaintSpace::Viewport, .. })));
        });
    }

    #[test]
    fn background_attachment_recording_fixed_transform_capture_and_canvas_exception() {
        for transform in ["translate(7px,9px)", "matrix(1,0,0,1,0,0)", "scale(0.5)"] {
            let doc = document(&format!("<div style='transform:{transform}'><div id=owner style='width:100px;height:40px;background:linear-gradient(red,blue) fixed'></div></div>"));
            let list = build_display_list(&doc.root, 400.0, 300.0);
            let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
            assert_eq!(owner.style.background_attachment, crate::types::BackgroundAttachment::Fixed);
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::Gradient { container, space: BackgroundPaintSpace::Scroll, .. }
                    if *container == owner.layout.padding_rect)), "{transform}");
            assert!(!list.commands.iter().any(|command| matches!(command,
                PaintCmd::Gradient { space: BackgroundPaintSpace::Viewport, .. })));

            for attachment in ["scroll", "fixed"] {
                let doc = document(&format!("<style>html{{transform:{transform}}}body{{transform:rotate(3deg);background:linear-gradient(red,blue) {attachment}}}div{{width:100px;height:500px}}</style><div></div>"));
                let list = build_display_list(&doc.root, 400.0, 300.0);
                let canvas = CanvasBackground::new(&doc.root, 400.0, 300.0);
                assert!(canvas.body_id().is_some());
                let mut depth = 0usize;
                let mut canvas_seen = false;
                for command in &list.commands {
                    match command {
                        PaintCmd::PushTransform { .. } => depth += 1,
                        PaintCmd::PopTransform => depth = depth.checked_sub(1).expect("balanced transforms"),
                        PaintCmd::Gradient { container, clip, space, .. } => {
                            assert_eq!(depth, 0, "canvas ignores {transform}");
                            let expected_origin = if attachment == "fixed" {
                                Rect::new(0.0, 0.0, 400.0, 300.0)
                            } else { canvas.root.layout.principal_box_rects(canvas.root.used_display()).1 };
                            assert_eq!(*container, expected_origin);
                            assert_eq!(*clip, canvas.area);
                            assert_eq!(*space, if attachment == "fixed" { BackgroundPaintSpace::Viewport }
                                else { BackgroundPaintSpace::Scroll });
                            canvas_seen = true;
                        }
                        _ => {}
                    }
                }
                assert!(canvas_seen);
                assert_eq!(depth, 0);
            }

            let doc = document(&format!("<p style='transform:{transform}'><span style='background:linear-gradient(red,blue) fixed;background-clip:text;color:transparent'>Ink</span></p>"));
            let list = build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::PushTextGradient { space: BackgroundPaintSpace::Scroll, .. })));
            assert!(!list.commands.iter().any(|command| matches!(command,
                PaintCmd::PushTextGradient { space: BackgroundPaintSpace::Viewport, .. })));
        }
    }

    #[test]
    fn background_attachment_singular_transform_does_not_publish_descendant_paint() {
        let doc = document("<div style='transform:scale(0)'><div style='width:100px;height:40px;background:linear-gradient(red,blue) fixed'></div></div>");
        let list = build_display_list(&doc.root, 400.0, 300.0);
        // CSS Transforms hides content whose current transformation matrix is singular.
        assert!(!list.commands.iter().any(|command| matches!(command,
            PaintCmd::Gradient { .. })));
    }

    #[test]
    fn background_attachment_text_fill_geometry_is_shared_without_owner_recording() {
        for attachment in ["fixed", "local"] {
            let mut doc = document(&format!("<div id=owner style='width:120px;height:40px;padding:5px 9px;overflow:hidden;background:linear-gradient(90deg,red 12px,blue);background-attachment:{attachment};background-clip:text;color:transparent'>Ink</div>"));
            let id = doc.query_selector("#owner").unwrap();
            let owner = doc.find_webcore_mut(id).unwrap();
            owner.layout.scroll_width = 300.0;
            owner.layout.scroll_height = 160.0;
            owner.layout.scroll_left = 19.0;
            owner.layout.scroll_top = 11.0;
            with_context(owner, |ctx| {
                reset_work();
                let query = inline_owner_text_gradients(owner, &ctx, 0.0, 0.0);
                assert_no_query_recording();
                let mut list = DisplayList::new();
                build_for_box(owner, &mut list, &ctx);
                let fill = list.commands.iter().find(|command|
                    matches!(command, PaintCmd::PushTextGradient { .. })).cloned();
                assert!(fill.is_some());
                assert_eq!(query.whole, fill, "{attachment}");
                let Some(PaintCmd::PushTextGradient { rect, space, .. }) = fill else { unreachable!() };
                if attachment == "fixed" {
                    assert_eq!(rect, Rect::new(0.0, 0.0, 400.0, 300.0));
                    assert_eq!(space, BackgroundPaintSpace::Viewport);
                } else {
                    assert_eq!((rect.w, rect.h), (318.0, 170.0));
                    assert_eq!(space, BackgroundPaintSpace::Local { node_id: id, scroll_x: 19.0, scroll_y: 11.0 });
                }
            });
        }
    }

    #[test]
    fn inline_text_gradient_resolver_canvas_propagation() {
        let gradient = "background:linear-gradient(red,blue);background-clip:text;color:transparent";
        for (name, markup, expected, gradient_canvas) in [
            ("propagated body", format!("<style>body{{{gradient}}}</style>Body <span>More</span>"),
                vec![("Body", false)], true),
            ("canvas root", format!("<style>html{{{gradient}}}body{{display:contents}}</style>Root <span>More</span>"),
                vec![("Root", false)], true),
            ("non-propagated body", format!("<style>html{{background:white}}body{{{gradient}}}</style>Body <span>More</span>"),
                vec![("Body", true)], false),
            ("explicit descendant", format!("<style>body{{{gradient}}}</style>Body <span style='{gradient}'>Local</span>"),
                vec![("Body", false), ("Local", true)], true),
        ] {
            let doc = document(&markup);
            let canvas = CanvasBackground::new(&doc.root, 400.0, 300.0);
            assert_eq!(canvas.body_id().is_some(), name == "propagated body" || name == "explicit descendant");
            reset_work();
            let list = build_display_list(&doc.root, 400.0, 300.0);
            assert_no_query_recording();
            if gradient_canvas {
                assert!(list.commands.iter().any(|command| matches!(command,
                    PaintCmd::Gradient { clip, .. } if *clip == canvas.area)), "{name}: canvas gradient remains painted");
            } else {
                assert!(list.commands.iter().any(|command| matches!(command,
                    PaintCmd::FillRect { rect, color, .. } if *rect == canvas.area && *color == Color::rgb(255, 255, 255))),
                    "{name}: canvas color remains painted");
            }
            let mut depth = 0usize;
            let mut text = Vec::new();
            for command in &list.commands {
                match command {
                    PaintCmd::PushTextGradient { .. } => depth += 1,
                    PaintCmd::PopTextGradient => { assert!(depth > 0); depth -= 1; }
                    PaintCmd::Text { text: value, .. } => text.push((value.as_str(), depth > 0)),
                    _ => {}
                }
            }
            assert_eq!(depth, 0);
            for (label, fill) in expected {
                let entries: Vec<_> = text.iter().filter(|(value, _)| value.contains(label)).collect();
                assert_eq!(entries.len(), 1, "{name}: exercise {label} exactly once");
                assert_eq!(entries[0].1, fill, "{name}: local fill eligibility of {label}");
            }
        }
    }
}

#[cfg(test)]
mod inline_opacity_owner_tests {
    use super::*;

    fn document(markup: &str) -> crate::Document {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        renderer.load_html_vp(&format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}p{{margin:0}}</style>{markup}"), 400.0, 300.0)
    }

    #[test]
    fn inline_opacity_owner_ordinary_paragraph_skips_owner_metadata() {
        for grouped in [false, true] {
            let markup = if grouped {
                "<p>Before <span style='opacity:.5'>Grouped</span> After</p>"
            } else {
                "<p>Before <span>Ordinary</span> After</p>"
            };
            let doc = document(markup);
            INLINE_DEFERRED_OWNER_RESOLUTIONS.with(|count| count.set(0));
            let list = build_display_list(&doc.root, 400.0, 300.0);
            let resolutions = INLINE_DEFERRED_OWNER_RESOLUTIONS.with(std::cell::Cell::get);
            assert_eq!(resolutions > 0, grouped,
                "ordinary paragraphs must not allocate or resolve deferred-owner metadata");
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::Text { text, .. } if text.contains(if grouped { "Grouped" } else { "Ordinary" }))));
        }
    }

    // Record the active group identities, not just their multiplied alpha.
    fn scopes(list: &DisplayList) -> Vec<(Vec<f32>, Vec<u32>)> {
        let mut opacity = Vec::new();
        let mut transforms = Vec::new();
        let mut clips = 0usize;
        let mut gradients = 0usize;
        let mut result = Vec::new();
        for command in &list.commands {
            match command {
                PaintCmd::PushOpacity { alpha } => opacity.push(*alpha),
                PaintCmd::PopOpacity => { assert!(opacity.pop().is_some()); }
                PaintCmd::PushTransform { node_id, .. } => transforms.push(*node_id),
                PaintCmd::PopTransform => { assert!(transforms.pop().is_some()); }
                PaintCmd::PushClip { .. } | PaintCmd::PushClipPath { .. }
                    | PaintCmd::PushClipSvgPath { .. } => clips += 1,
                PaintCmd::PopClip => { assert!(clips > 0); clips -= 1; }
                PaintCmd::PushTextGradient { .. } => gradients += 1,
                PaintCmd::PopTextGradient => { assert!(gradients > 0); gradients -= 1; }
                _ => {}
            }
            result.push((opacity.clone(), transforms.clone()));
        }
        assert!(opacity.is_empty() && transforms.is_empty());
        assert_eq!((clips, gradients), (0, 0));
        result
    }

    #[test]
    fn inline_opacity_owner_nested_groups_keep_own_background_before_own_text() {
        let doc = document("<p>Before <span id=outer style='opacity:.8;background:linear-gradient(red,blue)'>Outer <span id=inner style='opacity:.5;background:linear-gradient(green,blue)'>Inner</span> Tail</span> After</p>");
        let list = build_display_list(&doc.root, 400.0, 300.0);
        let scopes = scopes(&list);
        for (label, expected) in [("Before", vec![]), ("Outer", vec![0.8]),
            ("Inner", vec![0.8, 0.5]), ("Tail", vec![0.8]), ("After", vec![])] {
            let text: Vec<_> = list.commands.iter().enumerate().filter(|(_, command)|
                matches!(command, PaintCmd::Text { text, .. } if text.contains(label))).collect();
            assert_eq!(text.len(), 1, "one recording of {label}");
            assert_eq!(scopes[text[0].0].0, expected, "group membership for {label}");
            if label == "Outer" || label == "Inner" {
                let selector = if label == "Outer" { "#outer" } else { "#inner" };
                let rect = doc.get_node(doc.query_selector(selector).unwrap()).unwrap().layout.padding_rect;
                let backgrounds: Vec<_> = list.commands.iter().enumerate().filter(|(_, command)|
                    matches!(command, PaintCmd::Gradient { container, .. } if *container == rect)).collect();
                assert_eq!(backgrounds.len(), 1);
                assert!(backgrounds[0].0 < text[0].0, "own background precedes {label}");
                assert_eq!(scopes[backgrounds[0].0], scopes[text[0].0]);
            }
        }
    }

    #[test]
    fn inline_opacity_owner_nested_groups_preserve_ancestor_transform() {
        let doc = document("<div id=host style='transform:translate(17px,11px)'><span style='opacity:.8'>Outer <span style='opacity:.5'>Inner</span></span></div>");
        let host = doc.query_selector("#host").unwrap();
        let list = build_display_list(&doc.root, 400.0, 300.0);
        let scopes = scopes(&list);
        for (label, expected) in [("Outer", vec![0.8]), ("Inner", vec![0.8, 0.5])] {
            let entries: Vec<_> = list.commands.iter().enumerate().filter(|(_, command)|
                matches!(command, PaintCmd::Text { text, .. } if text.contains(label))).collect();
            assert_eq!(entries.len(), 1);
            let scope = &scopes[entries[0].0];
            assert_eq!(scope.0, expected);
            assert!(scope.1.contains(&host), "ancestor transform remains outside the owner group");
        }
    }

    #[test]
    fn inline_opacity_owner_wrapped_shadow_gradient_selection_payloads_are_moved_not_rebuilt() {
        let markup = "<p id=host style='width:90px'><span id=owner style='opacity:.8;text-shadow:1px 2px red;background:linear-gradient(90deg,red,blue);background-clip:text;color:transparent'>One Two Three Four Five Six Seven</span></p>";
        let grouped = document(markup);
        let reference = document(&markup.replace("opacity:.8", "opacity:1"));
        let record = |doc: &crate::Document| {
            let host = doc.query_selector("#host").unwrap();
            build_display_list_viewport_with_selection(&doc.root,
                400.0, 300.0, 0.0, 0.0, 0.0, 300.0, 0, 0,
                &std::collections::HashSet::new(), "", None, &[(host, 0, 1000)])
        };
        let list = record(&grouped);
        let reference = record(&reference);
        let scopes = scopes(&list);
        let payloads = |list: &DisplayList| list.commands.iter().filter(|command|
            matches!(command, PaintCmd::Text { .. } | PaintCmd::TextShadow { .. }
                | PaintCmd::PushTextGradient { .. } | PaintCmd::PopTextGradient))
            .cloned().collect::<Vec<_>>();
        assert_eq!(payloads(&list), payloads(&reference),
            "routing preserves canonical geometry, selection and all text effects");
        let mut lines = Vec::new();
        let mut shadows = 0;
        let mut selected = 0;
        for (index, command) in list.commands.iter().enumerate() {
            match command {
                PaintCmd::Text { y, selection, .. } => {
                    lines.push(*y);
                    selected += usize::from(selection.as_ref().is_some_and(|selection| !selection.rects.is_empty()));
                    assert_eq!(scopes[index].0, vec![0.8]);
                }
                PaintCmd::TextShadow { .. } => {
                    shadows += 1;
                    assert_eq!(scopes[index].0, vec![0.8]);
                }
                _ => {}
            }
        }
        assert!(lines.len() > 1 && lines.iter().any(|y| *y != lines[0]), "wrapped text is exercised");
        assert_eq!(shadows, lines.len(), "each chunk retains its shadow");
        assert!(selected > 0, "selection must be present, not merely equally absent");
        assert!(list.commands.iter().any(|command| matches!(command, PaintCmd::PushTextGradient { .. })));
    }

    #[test]
    fn inline_opacity_owner_clips_match_parent_space_oracle_under_transform_dpr1_dpr2() {
        let markup = "<div style='width:110px;height:65px;overflow:hidden;transform:translate(19px,17px) rotate(9deg)'><p style='width:85px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis ellipsis'><span style='opacity:.8;text-shadow:1px 2px red;background:linear-gradient(90deg,red,blue);background-clip:text;color:transparent'>One Two Three Four Five Six</span></p></div>";
        let grouped = document(markup);
        let reference = document(&markup.replace("opacity:.8", "opacity:1"));
        let actual = build_display_list(&grouped.root, 400.0, 300.0);
        let mut oracle = build_display_list(&reference.root, 400.0, 300.0);
        let first = oracle.commands.iter().position(|command|
            matches!(command, PaintCmd::TextShadow { .. })).expect("shadow payload");
        let last = oracle.commands.iter().rposition(|command|
            matches!(command, PaintCmd::PopTextGradient)).expect("gradient payload");
        assert!(first < last);
        // The reference keeps the paragraph's marker clip OUTSIDE the group.
        // This is independent of the routing path's copied line-local scopes.
        assert!(oracle.commands[..first].iter().filter(|command|
            matches!(command, PaintCmd::PushClip { .. })).count() >= 3,
            "ancestor overflow, paragraph overflow and marker clip must be exercised");
        oracle.commands.insert(last + 1, PaintCmd::PopOpacity);
        oracle.commands.insert(first, PaintCmd::PushOpacity { alpha: 0.8 });
        scopes(&actual);
        scopes(&oracle);
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = cosmic_text::SwashCache::new();
        for scale in [1.0, 2.0] {
            let mut a = tiny_skia::Pixmap::new((400.0 * scale) as u32, (300.0 * scale) as u32).unwrap();
            a.fill(tiny_skia::Color::WHITE);
            let mut b = a.clone();
            super::super::display_list_replay::replay_with_scroll(&actual, &mut a, scale,
                &mut fonts, &mut swash, 0.0, 0.0);
            super::super::display_list_replay::replay_with_scroll(&oracle, &mut b, scale,
                &mut fonts, &mut swash, 0.0, 0.0);
            assert!(a.data().chunks_exact(4).any(|pixel| pixel[0] != pixel[2]), "gradient ink must paint");
            assert!(a.data().iter().zip(b.data()).all(|(a, b)| a.abs_diff(*b) <= 1),
                "ancestor and marker clips must retain their paint space at DPR={scale}");
        }
    }

    #[test]
    fn inline_opacity_owner_background_prepaint_keeps_borders_without_empty_text_gradient_scopes() {
        for background in ["background:linear-gradient(90deg,red,blue)", "background:red"] {
            let doc = document(&format!("<p><span style='{background};background-clip:text;color:transparent;border:2px solid black'>Ink</span></p>"));
            let list = build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::Border { widths, .. } if *widths == [2.0; 4])), "prepainting retains borders");
            let mut gradient_ink = Vec::new();
            let mut painted = 0;
            for command in &list.commands {
                match command {
                    PaintCmd::PushTextGradient { .. } => gradient_ink.push(false),
                    PaintCmd::Text { text, .. } if text.contains("Ink") => {
                        *gradient_ink.last_mut().expect("canonical run gradient remains available") = true;
                        painted += 1;
                    }
                    PaintCmd::PopTextGradient => assert!(gradient_ink.pop().unwrap(),
                        "background prepainting must not emit a text-gradient scope without ink"),
                    _ => {}
                }
            }
            assert!(gradient_ink.is_empty());
            assert_eq!(painted, 1);
        }
    }
}

#[cfg(test)]
mod inline_run_gradient_tests {
    use super::*;

    fn document(markup: &str, width: f32) -> crate::Document {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        renderer.load_html_vp(&format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}.gradient{{background:linear-gradient(90deg,red,blue);background-clip:text;color:transparent}}</style>{markup}"), width, 300.0)
    }

    fn text_scopes(list: &DisplayList) -> Vec<(String, Color, Option<Rect>)> {
        let mut stack = Vec::new();
        let mut text = Vec::new();
        for command in &list.commands {
            match command {
                PaintCmd::PushTextGradient { rect, .. } => stack.push(*rect),
                PaintCmd::PopTextGradient => { assert!(stack.pop().is_some(), "balanced text-gradient scope"); }
                PaintCmd::Text { text: value, color, .. } => text.push((value.clone(), *color, stack.last().copied())),
                _ => {}
            }
        }
        assert!(stack.is_empty());
        text
    }

    #[test]
    fn inline_run_gradient_follows_transparent_nested_span_without_inheriting_background() {
        let doc = document("<p><span id=owner class=gradient><span id=leaf>Alpha</span><input style='display:none'></span></p>", 400.0);
        let owner = doc.query_selector("#owner").unwrap();
        let leaf = doc.query_selector("#leaf").unwrap();
        let owner = doc.get_node(owner).unwrap();
        let leaf = doc.get_node(leaf).unwrap();
        assert!(owner.layout.line_cache.is_empty(), "the paragraph, not the gradient owner, paints the run");
        assert_eq!(leaf.style.gradient_type, GradientType::None);
        assert_eq!(leaf.style.background_clip, BackgroundClip::BorderBox);
        let list = build_display_list(&doc.root, 400.0, 300.0);
        let scopes = text_scopes(&list);
        let alpha = scopes.iter().filter(|(text, _, _)| text.contains("Alpha")).collect::<Vec<_>>();
        assert_eq!(alpha.len(), 1, "one canonical text source");
        assert_eq!(alpha[0].1.a, 0);
        assert_eq!(alpha[0].2, Some(owner.layout.padding_rect));
    }

    #[test]
    fn inline_run_gradient_nested_owner_overrides_and_opaque_text_keeps_its_fill() {
        let doc = document("<p><span id=outer class=gradient><span>Alpha</span><span id=inner class=gradient style='background-image:linear-gradient(90deg,green,purple)'><span>Beta</span></span><span style='color:black'>Solid</span></span></p>", 500.0);
        let outer = doc.get_node(doc.query_selector("#outer").unwrap()).unwrap().layout.padding_rect;
        let inner = doc.get_node(doc.query_selector("#inner").unwrap()).unwrap().layout.padding_rect;
        let list = build_display_list(&doc.root, 500.0, 300.0);
        let scopes = text_scopes(&list);
        for (word, expected) in [("Alpha", Some(outer)), ("Beta", Some(inner)), ("Solid", Some(outer))] {
            let entries: Vec<_> = scopes.iter().filter(|(text, _, _)| text.contains(word)).collect();
            assert_eq!(entries.len(), 1, "one run for {word}");
            assert_eq!(entries[0].2, expected, "nearest owner for {word}");
            if word == "Solid" { assert_eq!(entries[0].1, Color::BLACK); }
        }
    }

    #[test]
    fn inline_run_gradient_keeps_translucent_foreground_and_background_scope() {
        let doc = document("<p><span id=owner class=gradient style='color:rgb(0 0 0 / 50%)'><span>Layered</span></span></p>", 400.0);
        let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
        let list = build_display_list(&doc.root, 400.0, 300.0);
        let scopes = text_scopes(&list);
        let text: Vec<_> = scopes.iter().filter(|(text, _, _)| text.contains("Layered")).collect();
        assert_eq!(text.len(), 1);
        assert_eq!(text[0].1.a, 128);
        assert_eq!(text[0].2, Some(owner.layout.padding_rect));
    }

    #[test]
    fn inline_run_gradient_multiline_uses_owner_coordinates_under_transform_and_scroll() {
        let mut doc = document("<div id=host style='width:90px;height:45px;overflow:auto;transform:translate(11px,13px)'><span id=owner class=gradient style='position:relative;left:3px;top:2px'><span>One Two Three Four Five Six</span></span></div>", 400.0);
        let host = doc.query_selector("#host").unwrap();
        let owner = doc.query_selector("#owner").unwrap();
        let fragments = doc.get_node(owner).unwrap().layout.box_fragments.clone();
        doc.find_webcore_mut(host).unwrap().layout.scroll_left = 5.0;
        doc.find_webcore_mut(host).unwrap().layout.scroll_top = 7.0;
        let list = build_display_list(&doc.root, 400.0, 300.0);
        assert!(list.commands.iter().any(|command| matches!(command, PaintCmd::PushTransform { .. })));
        let scopes = text_scopes(&list);
        let transparent: Vec<_> = scopes.iter().filter(|(_, color, _)| color.a == 0).collect();
        assert!(transparent.len() >= 2, "exercise more than one wrapped text chunk");
        let width: f32 = fragments.iter().map(|rect| rect.w).sum();
        let mut consumed = 0.0;
        let expected: Vec<_> = fragments.iter().map(|fragment| {
            let rect = Rect::new(fragment.x - 5.0 - consumed, fragment.y - 7.0, width, fragment.h);
            consumed += fragment.w;
            rect
        }).collect();
        for (_, _, gradient) in transparent {
            assert!(gradient.is_some_and(|rect| expected.contains(&rect)),
                "wrapped runs must project the joined owner strip into their own fragment");
        }
        for expected in expected {
            assert!(scopes.iter().any(|(_, color, rect)| color.a == 0 && *rect == Some(expected)));
        }
    }

    #[test]
    fn inline_fragment_border_commands_share_cssom_edges_and_corner_radii() {
        for direction in ["ltr", "rtl"] {
            for mode in ["slice", "clone"] {
                let doc = document(&format!("<div style='width:95px;direction:{direction}'><span id=owner style='box-decoration-break:{mode};padding:3px 7px 5px 11px;border:2px solid green;border-radius:8px'>One Two Three Four Five Six Seven</span></div>"), 400.0);
                let id = doc.query_selector("#owner").unwrap();
                let owner = doc.get_node(id).unwrap();
                let expected = doc.get_client_rects(id);
                assert!(expected.len() > 1);
                let list = build_display_list(&doc.root, 400.0, 300.0);
                let borders: Vec<_> = list.commands.iter().filter_map(|command| match command {
                    PaintCmd::Border { rect, widths, radii, radii_y, colors, .. }
                        if *colors == [owner.style.border_top_color; 4] =>
                            Some((*rect, *widths, *radii, *radii_y)),
                    _ => None,
                }).collect();
                assert_eq!(borders.len(), expected.len());
                for (index, ((rect, widths, radii, radii_y), expected)) in
                    borders.into_iter().zip(expected).enumerate() {
                    assert_eq!(rect, expected, "{direction}/{mode}/{index}");
                    let (left, right) = if mode == "clone" { (true, true) }
                        else { owner.layout.inline_fragment_edges(index, direction == "rtl") };
                    assert_eq!(widths, [2.0, if right { 2.0 } else { 0.0 },
                        2.0, if left { 2.0 } else { 0.0 }]);
                    let expected_radii = [if left { 8.0 } else { 0.0 },
                        if right { 8.0 } else { 0.0 }, if right { 8.0 } else { 0.0 },
                        if left { 8.0 } else { 0.0 }];
                    assert_eq!(radii, expected_radii);
                    assert_eq!(radii_y, expected_radii);
                }
            }
        }
    }

    fn fragment_owner(rtl: bool, cloned: bool) -> WebCore {
        let mut owner = WebCore::new("span");
        let style = std::sync::Arc::make_mut(&mut owner.style);
        style.display = Display::Inline;
        style.direction = if rtl { Direction::RTL } else { Direction::LTR };
        style.rare_mut().box_decoration_break = if cloned {
            crate::types::BoxDecorationBreak::Clone
        } else { crate::types::BoxDecorationBreak::Slice };
        crate::css::apply_property(style, "background", "linear-gradient(90deg, red 40px, blue 100%)");
        owner.layout.box_fragments = vec![Rect::new(100.0, 20.0, 80.0, 16.0), Rect::new(20.0, 44.0, 40.0, 16.0)];
        owner.layout.resolved_pad_left = 4.0;
        owner.layout.resolved_pad_right = 6.0;
        owner.layout.resolved_pad_top = 2.0;
        owner.layout.resolved_pad_bottom = 3.0;
        owner
    }

    fn projected(owner: &WebCore) -> Vec<GradientPaint> {
        let mut gradients = Vec::new();
        assert!(inline_background_image_areas(owner, BackgroundClip::PaddingBox, BackgroundClip::Text,
            0.0, 0.0, |origin, _, _, _, _| gradients.push(resolved_background_gradient(&owner.style,
                TransformCtx { font_px: 16.0, root_font_px: 16.0, viewport_w: 400.0, viewport_h: 300.0 }, origin))));
        gradients
    }

    #[test]
    fn inline_run_gradient_bordered_fragment_selection_uses_original_content_geometry() {
        let context = TransformCtx { font_px: 16.0, root_font_px: 16.0, viewport_w: 400.0, viewport_h: 300.0 };
        for rtl in [false, true] {
            for cloned in [false, true] {
                let mut owner = fragment_owner(rtl, cloned);
                owner.layout.resolved_border_top = 7.0;
                owner.layout.resolved_border_right = 11.0;
                owner.layout.resolved_border_bottom = 13.0;
                owner.layout.resolved_border_left = 17.0;
                let fragments = inline_fragment_text_gradients(&owner, &owner.style, context, 3.0, 5.0);
                assert_eq!(fragments.len(), owner.layout.box_fragments.len());
                let mut bottom = f32::NEG_INFINITY;
                let row_bottoms = fragments.iter().map(|(rect, _)| {
                    bottom = bottom.max(rect.bottom()); bottom
                }).collect();
                let cache = InlineOwnerTextGradients { whole: None, fragments, row_bottoms };
                for (index, fragment) in owner.layout.box_fragments.iter().enumerate() {
                    let content = Rect::new(fragment.x - 3.0, fragment.y - 5.0, fragment.w, fragment.h);
                    assert_eq!(cache.fragments[index].0, content,
                        "padding/border clipping must not shift or shrink selection content");
                    assert!(cache.for_run(Rect::new(content.x, content.y, 1.0, content.h)).is_some(),
                        "the first content pixel remains selectable with asymmetric borders");
                    assert!(cache.for_run(Rect::new(content.right() - 1.0, content.y, 1.0, content.h)).is_some(),
                        "the last content pixel remains selectable with asymmetric borders");
                }
            }
        }
    }

    #[test]
    fn inline_run_gradient_resolves_once_per_unique_owner_size_then_projects_radial_and_length_stops() {
        let context = TransformCtx { font_px: 16.0, root_font_px: 16.0, viewport_w: 400.0, viewport_h: 300.0 };
        for cloned in [false, true] {
            for gradient in ["linear-gradient(45deg, red 40px, blue 100%)",
                "radial-gradient(circle 30px at 25% 75%, red 15px, blue)"]
            {
                let mut owner = fragment_owner(false, cloned);
                owner.layout.box_fragments.extend([Rect::new(10.0, 80.0, 35.0, 24.0), Rect::new(20.0, 115.0, 40.0, 16.0)]);
                let style = std::sync::Arc::make_mut(&mut owner.style);
                crate::css::apply_property(style, "background-image", gradient);
                crate::css::apply_property(style, "background-size", "50% 200%");
                crate::css::apply_property(style, "background-position", "25% 75%");
                INLINE_GRADIENT_RESOLUTIONS.with(|count| count.set(0));
                let actual = inline_fragment_text_gradients(&owner, &owner.style, context, 3.0, 5.0);
                assert_eq!(INLINE_GRADIENT_RESOLUTIONS.with(std::cell::Cell::get), if cloned { 3 } else { 2 });
                let mut index = 0;
                inline_background_fragment_areas(&owner, owner.style.background_origin, BackgroundClip::Text,
                    3.0, 5.0, |content, origin, _, _, _, _| {
                        let expected = resolved_background_gradient(&owner.style, context, origin);
                        assert_eq!(actual[index].0, content);
                        if let PaintCmd::PushTextGradient { rect, radial_center_x, radial_center_y,
                            radial_radius_x, radial_radius_y, stops, .. } = &actual[index].1
                        {
                            assert_eq!(*rect, expected.rect);
                            assert_eq!((*radial_center_x, *radial_center_y),
                                (expected.radial_center_x, expected.radial_center_y));
                            assert_eq!((*radial_radius_x, *radial_radius_y),
                                (expected.radial_radius_x, expected.radial_radius_y));
                            assert_eq!(*stops, expected.stops);
                        } else { panic!("expected a text gradient"); }
                        index += 1;
                    });
                assert_eq!(index, actual.len());
            }
        }
    }

    #[test]
    fn inline_run_gradient_slice_clone_rtl_resolve_lengths_against_the_actual_gradient_box() {
        for rtl in [false, true] {
            for cloned in [false, true] {
                let owner = fragment_owner(rtl, cloned);
                let gradients = projected(&owner);
                for (index, gradient) in gradients.iter().enumerate() {
                    let fragment = owner.layout.box_fragments[index];
                    let offset = if cloned { 0.0 } else if rtl {
                        if index == 0 { 40.0 } else { 0.0 }
                    } else if index == 0 { 0.0 } else { 80.0 };
                    let width = if cloned { fragment.w + 10.0 } else { 130.0 };
                    assert_eq!(gradient.rect, Rect::new(fragment.x - 4.0 - offset, fragment.y - 2.0, width, 21.0));
                    assert!((gradient.stops[0].1 - 40.0 / width).abs() < 0.00001);
                    assert_eq!(gradient.stops.last().unwrap().1, 1.0);
                }
            }
        }
    }

    #[test]
    fn inline_run_gradient_projected_size_position_and_radial_geometry_are_not_just_phase_offsets() {
        for cloned in [false, true] {
            let mut owner = fragment_owner(false, cloned);
            let style = std::sync::Arc::make_mut(&mut owner.style);
            crate::css::apply_property(style, "background-image", "radial-gradient(circle 30px at 25% 75%, red 15px, blue)");
            crate::css::apply_property(style, "background-size", "50% 200%");
            crate::css::apply_property(style, "background-position", "25% 75%");
            for (index, gradient) in projected(&owner).iter().enumerate() {
                let width = if cloned { owner.layout.box_fragments[index].w + 10.0 } else { 130.0 };
                assert_eq!(gradient.rect.w, width / 2.0);
                assert_eq!(gradient.rect.h, 42.0);
                let offset = if cloned || index == 0 { 0.0 } else { 80.0 };
                assert_eq!(gradient.rect.x, owner.layout.box_fragments[index].x - 4.0 - offset + width / 8.0);
                assert_eq!(gradient.rect.y, owner.layout.box_fragments[index].y - 2.0 - 15.75);
                assert_eq!(gradient.radial_center_x, width / 8.0);
                assert_eq!(gradient.radial_center_y, 31.5);
                assert_eq!((gradient.radial_radius_x, gradient.radial_radius_y), (30.0, 30.0));
                assert!((gradient.stops[0].1 - 0.5).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn inline_run_gradient_wrapped_slice_clone_pixels_match_virtual_strip_oracle_dpr1_dpr2() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = cosmic_text::SwashCache::new();
        for rtl in [false, true] {
            for cloned in [false, true] {
                let doc = document(&format!("<div style='width:90px;direction:{}'><span id=owner class=gradient style='box-decoration-break:{};background-image:linear-gradient(90deg,red 12px,blue 100%)'><span>One Two Three Four Five Six</span></span></div>",
                    if rtl { "rtl" } else { "ltr" }, if cloned { "clone" } else { "slice" }), 400.0);
                let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
                assert_eq!(owner.style.rare().box_decoration_break,
                    if cloned { crate::types::BoxDecorationBreak::Clone } else { crate::types::BoxDecorationBreak::Slice });
                let mut fragments = owner.layout.box_fragments.clone();
                fragments.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(||
                    if rtl { b.x.total_cmp(&a.x) } else { a.x.total_cmp(&b.x) }));
                assert!(fragments.len() > 1);
                let width: f32 = fragments.iter().map(|rect| rect.w).sum();
                let mut consumed = 0.0;
                let expected: Vec<_> = fragments.iter().map(|fragment| {
                    let offset = if cloned { 0.0 } else if rtl { width - consumed - fragment.w } else { consumed };
                    consumed += fragment.w;
                    Rect::new(fragment.x - offset, fragment.y,
                        if cloned { fragment.w } else { width }, fragment.h)
                }).collect();
                let actual = build_display_list(&doc.root, 400.0, 300.0);
                let mut oracle = actual.clone();
                let mut stack = Vec::new();
                let mut painted = 0;
                for index in 0..actual.commands.len() {
                    match &actual.commands[index] {
                        PaintCmd::PushTextGradient { .. } => stack.push(index),
                        PaintCmd::PopTextGradient => { stack.pop().unwrap(); }
                        PaintCmd::Text { y, color, .. } if color.a == 0 => {
                            let fragment = fragments.iter().enumerate().min_by(|(_, a), (_, b)|
                                (a.y - y).abs().total_cmp(&(b.y - y).abs())).unwrap().0;
                            let rect = expected[fragment];
                            let slot = *stack.last().expect("every wrapped run has its owner gradient");
                            assert!(matches!(actual.commands[slot], PaintCmd::PushTextGradient { rect: actual, .. } if actual == rect));
                            if let PaintCmd::PushTextGradient { rect: target, stops, .. } = &mut oracle.commands[slot] {
                                *target = rect;
                                *stops = vec![(Color::rgb(255, 0, 0), 12.0 / rect.w), (Color::rgb(0, 0, 255), 1.0)];
                            }
                            painted += 1;
                        }
                        _ => {}
                    }
                }
                assert!(painted > 1);
                for scale in [1.0, 2.0] {
                    let mut a = tiny_skia::Pixmap::new((400.0 * scale) as u32, (300.0 * scale) as u32).unwrap();
                    a.fill(tiny_skia::Color::WHITE);
                    let mut b = a.clone();
                    super::super::display_list_replay::replay_with_scroll(&actual, &mut a, scale,
                        &mut fonts, &mut swash, 0.0, 0.0);
                    super::super::display_list_replay::replay_with_scroll(&oracle, &mut b, scale,
                        &mut fonts, &mut swash, 0.0, 0.0);
                    assert!(a.data().iter().zip(b.data()).all(|(a, b)| a.abs_diff(*b) <= 1),
                        "rtl={rtl}, clone={cloned}, DPR={scale}");
                    assert!(a.data().chunks_exact(4).any(|p| p[0] != p[2]), "gradient ink must paint");
                }
            }
        }
    }
}

// The text rotation must not rotate the owner's physical background. This is
// only a quarter-turn coordinate change, so the existing gradient command can
// be expressed exactly in the line's logical space without a new surface.
fn sideways_text_gradient(mut command: PaintCmd, inverse: tiny_skia::Transform) -> PaintCmd {
    if let PaintCmd::PushTextGradient {
        rect, clip, angle, direction, radial_center_x, radial_center_y,
        radial_radius_x, radial_radius_y, ..
    } = &mut command {
        let mut center = tiny_skia::Point::from_xy(rect.x + *radial_center_x, rect.y + *radial_center_y);
        inverse.map_point(&mut center);
        *rect = crate::types::transformed_rect(*rect, inverse);
        *clip = crate::types::transformed_rect(*clip, inverse);
        *radial_center_x = center.x - rect.x;
        *radial_center_y = center.y - rect.y;
        std::mem::swap(radial_radius_x, radial_radius_y);
        *angle = (*angle + inverse.ky.atan2(inverse.sx).to_degrees()).rem_euclid(360.0);
        *direction = match *direction {
            crate::types::GradientDirection::Angle(_) => crate::types::GradientDirection::Angle(*angle),
            crate::types::GradientDirection::Corner { x, y } => crate::types::GradientDirection::Corner {
                x: (inverse.sx * x as f32 + inverse.kx * y as f32) as i8,
                y: (inverse.ky * x as f32 + inverse.sy * y as f32) as i8,
            },
        };
    }
    command
}

fn build_inline_text(
    node: &WebCore,
    eff_style: &ComputedStyle,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    sx: f32,
    sy: f32,
    paint_clip: Rect,
) {
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    if flat.is_empty() {
        return;
    }

    let opacity = 1.0;
    let flow = node.layout.inline_flow_geometry();
    let text_content = flow.map_or(node.layout.content_rect, |flow| flow.logical_content);
    // Resolve ownership once per retained run, never once per deferred owner or line.
    let may_defer = ctx.deferred_inline_text.is_some()
        && ctx.z_subtrees.and_then(|index| index.get(&(node as *const WebCore as usize))) != Some(&false);
    let deferred_owners: Vec<_> = if may_defer {
        node.layout.inline_runs.iter().map(|run|
            inline_run_deferred_paint_owner(node, &run.path)).collect()
    } else { Vec::new() };
    let has_deferred_owners = deferred_owners.iter().any(Option::is_some);
    let mut text_gradient_owners: std::collections::HashMap<usize, InlineOwnerTextGradients> =
        std::collections::HashMap::new();
    let root_font_px = ctx.transform_ctx.root_font_px;
    let fallback_font_px = node.style.font_size_px(root_font_px, root_font_px);
    let fallback_letter_spc =
        node.style
            .letter_spacing
            .resolve(fallback_font_px, 0.0, root_font_px);
    let fallback_word_spc = node
        .style
        .word_spacing
        .resolve(fallback_font_px, 0.0, root_font_px);

    // When overflow is clipping and text-indent pushes content far outside the
    // element's box, skip all text rendering — the clip would hide it anyway and
    // this avoids emitting paint commands for offscreen text.
    let overflow_clips = matches!(
        node.style.overflow_x,
        Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
    ) || matches!(
        node.style.overflow_y,
        Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
    );
    if overflow_clips {
        let ti = node.style.text_indent.resolve(
            fallback_font_px,
            text_content.w,
            root_font_px,
        );
        if ti < -(text_content.w + 100.0) {
            return;
        }
    }

    for line in &node.layout.line_cache {
        let line_start = floor_cb(&flat, line.text_start.min(flat.len()));
        let line_end = floor_cb(&flat, (line.text_start + line.text_length).min(flat.len()));
        if line_start >= line_end {
            continue;
        }
        if flat[line_start..line_end].trim().is_empty() {
            continue;
        }

        // EXACT positions from layout
        let lx = line.x - sx;
        let ly = line.y - sy;
        let physical_line = node.layout.physical_line_rect(line);
        if physical_line.bottom() - sy < paint_clip.y || physical_line.y - sy > paint_clip.bottom() {
            continue;
        }
        let line_scope_start = list.commands.len();
        let line_inverse = flow.map(|flow| {
            let [a, b, c, d, e, f] = flow.line_paint_transform(node.layout.content_rect,
                Rect::new(line.x, line.y, line.width, line.height));
            // Existing text coordinates already subtract the physical scroll.
            let transform = [a, b, c, d, e + a * sx + c * sy - sx, f + b * sx + d * sy - sy];
            // Formatting geometry is not an authored CSS transform slot.
            list.push(PaintCmd::PushTransform { node_id: 0, transform });
            tiny_skia::Transform::from_row(transform[0], transform[1], transform[2],
                transform[3], transform[4], transform[5]).invert().expect("orthogonal text rotation")
        });
        let text_clip = line_inverse.map_or(ctx.clip, |inverse| crate::types::transformed_rect(ctx.clip, inverse));

        // ── Build chunks from inline_runs / visual_segments ──────────────
        #[derive(Clone, Copy)]
        struct Chunk {
            s: usize,
            e: usize,
            run_idx: Option<usize>,
            rtl: bool,
            visual_x: Option<f32>,
            visual_w: f32,
            starts_visual_segment: bool,
        }
        let mut chunks: Vec<Chunk> = Vec::new();

        let has_rtl_visual_segments = line.visual_segments.iter().any(|vs| (vs.level & 1) != 0);
        let use_bidi_visual_segments =
            has_rtl_visual_segments && !node.layout.inline_runs.is_empty();
        if use_bidi_visual_segments {
            // BiDi: use visual segment order
            for vs in &line.visual_segments {
                let seg_s = vs.logical_start;
                let seg_e = vs.logical_start + vs.length;
                let is_rtl = (vs.level & 1) != 0;
                let mut seg_chunks: Vec<Chunk> = Vec::new();
                for (ri, run) in node.layout.inline_runs.iter().enumerate() {
                    let rs = run.text_offset;
                    let re = rs + run.length;
                    let cs = seg_s.max(rs);
                    let ce = seg_e.min(re);
                    if cs < ce {
                        seg_chunks.push(Chunk {
                            s: cs,
                            e: ce,
                            run_idx: Some(ri),
                            rtl: is_rtl,
                            visual_x: None,
                            visual_w: 0.0,
                            starts_visual_segment: false,
                        });
                    }
                }
                if is_rtl {
                    seg_chunks.reverse();
                }
                for chunk in &mut seg_chunks {
                    chunk.visual_x = Some(vs.x);
                    chunk.visual_w = vs.width;
                }
                if let Some(first) = seg_chunks.first_mut() {
                    first.starts_visual_segment = true;
                }
                chunks.extend(seg_chunks);
            }
        } else if node.layout.inline_runs.is_empty() {
            chunks.push(Chunk {
                s: line_start,
                e: line_end,
                run_idx: None,
                rtl: false,
                visual_x: None,
                visual_w: 0.0,
                starts_visual_segment: false,
            });
        } else {
            for (ri, run) in node.layout.inline_runs.iter().enumerate() {
                let cs = line_start.max(run.text_offset);
                let ce = line_end.min(run.text_offset + run.length);
                if cs < ce {
                    chunks.push(Chunk {
                        s: cs,
                        e: ce,
                        run_idx: Some(ri),
                        rtl: false,
                        visual_x: None,
                        visual_w: 0.0,
                        starts_visual_segment: false,
                    });
                }
            }
        }

        let text_modes = crate::layout::inline_layout::inline_text_modes(
            &flat, &node.layout.inline_runs, line_start, line_end,
        );
        // Preserved tabs have layout-owned advances, not glyphs. Shape only
        // the text between them so the shaper cannot add its own tab width.
        if !use_bidi_visual_segments && flat[line_start..line_end].contains('\t') {
            let mut separated = Vec::with_capacity(chunks.len());
            for chunk in chunks {
                let mut start = chunk.s;
                for (offset, ch) in flat[chunk.s..chunk.e].char_indices() {
                    let index = chunk.s + offset;
                    if ch == '\t' && matches!(text_modes[index - line_start],
                        crate::layout::inline_layout::InlineTextMode::Retain) {
                        if start < index { separated.push(Chunk { s: start, e: index, ..chunk }); }
                        start = index + 1;
                    }
                }
                if start < chunk.e { separated.push(Chunk { s: start, ..chunk }); }
            }
            chunks = separated;
        }

        let clamp_at_left = line.has_clamped_continuation && node.style.direction == Direction::RTL;
        let left_marker = if clamp_at_left {
            Some("…")
        } else {
            node.style
                .text_overflow
                .marker_at_edge(false, node.style.direction)
        };
        let content_left = text_content.x - sx + node.layout.scroll_left;
        let line_left = lx + line.text_x_offset;
        let left_overflow = clamp_at_left
            || (overflow_clips
                && left_marker.is_some()
                && line.width > text_content.w
                && (line_left < content_left || node.style.direction == Direction::RTL));
        let left_marker_width = if left_overflow {
            let marker = left_marker.unwrap_or("");
            measure_paint_text_width(
                ctx,
                marker,
                fallback_font_px,
                node.style.used_font_weight(),
                node.style.font_style,
                &node.style.font_family,
                node.style.font_stretch,
                node.style.shaping_font_features().as_deref(),
            ) + fallback_letter_spc * marker.chars().count().saturating_sub(1) as f32
                + fallback_word_spc * marker.chars().filter(|ch| *ch == ' ').count() as f32
        } else {
            0.0
        };
        let content_right = content_left + text_content.w;
        let right_marker = node
            .style
            .text_overflow
            .marker_at_edge(true, node.style.direction);
        let fixed_right_marker = matches!(node.style.text_overflow, TextOverflow::Pair(_))
            && overflow_clips
            && right_marker.is_some()
            && line.width > text_content.w
            && line_left + line.width > content_right;
        let right_marker_width = if fixed_right_marker {
            let marker = right_marker.unwrap_or("");
            measure_paint_text_width(
                ctx,
                marker,
                fallback_font_px,
                node.style.used_font_weight(),
                node.style.font_style,
                &node.style.font_family,
                node.style.font_stretch,
                node.style.shaping_font_features().as_deref(),
            ) + fallback_letter_spc * marker.chars().count().saturating_sub(1) as f32
                + fallback_word_spc * marker.chars().filter(|ch| *ch == ' ').count() as f32
        } else {
            0.0
        };
        let text_clip_left = content_left + left_marker_width;
        let text_clip_right = (content_right - right_marker_width).max(text_clip_left);
        let marker_clip = left_marker_width > 0.0 || right_marker_width > 0.0;
        let complete_text_range = if (left_overflow || fixed_right_marker)
            && !use_bidi_visual_segments
            && crate::types::inline_axis_is_horizontal(node.style.writing_mode)
            && line.char_x.len() > line_end - line_start
            && node.layout.inline_runs.iter()
                .filter(|run| run.text_offset < line_end && run.text_offset + run.length > line_start)
                .all(|run|
                inline_relative_visual_offset(node, &run.path, root_font_px) == (0.0, 0.0))
        {
            let mut first = None;
            let mut last = line_start;
            let mut valid = true;
            // Scan the whole line, not each style run: a cluster can cross a
            // run boundary. Retained advances avoid reshaping candidate prefixes.
            for (offset, cluster) in flat[line_start..line_end].grapheme_indices(true) {
                let end = offset + cluster.len();
                let a = line_left + line.char_x[offset];
                let b = line_left + line.char_x[end];
                if !a.is_finite() || !b.is_finite() || b < a {
                    valid = false;
                    break;
                }
                let fits = a >= text_clip_left && b <= text_clip_right;
                // CSS Overflow preserves the first character by clipping it
                // instead of replacing it when it alone cannot fit.
                let first_character = offset == 0 && a < text_clip_right && b > text_clip_left;
                if fits || first_character {
                    first.get_or_insert(line_start + offset);
                    last = line_start + end;
                }
            }
            valid.then_some((first.unwrap_or(line_end), if first.is_some() { last } else { line_end }))
        } else { None };
        if marker_clip {
            list.push(PaintCmd::PushClip {
                rect: Rect::new(
                    text_clip_left,
                    text_clip.y,
                    (text_clip_right - text_clip_left).max(0.0),
                    text_clip.h,
                ),
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            });
        }
        let line_scopes = if has_deferred_owners {
            list.commands[line_scope_start..].to_vec()
        } else { Vec::new() };

        let mut cursor_x = lx + line.text_x_offset;
        let mut previous_logical_end: Option<usize> = None;
        let mut first_letter_painted = complete_text_range.is_some_and(|range|
            flat[line_start..range.0].chars().any(|ch| !ch.is_whitespace()));

        for (chunk_idx, chunk) in chunks.iter().enumerate() {
            let s = floor_cb(&flat, chunk.s).max(complete_text_range.map_or(line_start, |range| range.0));
            let e = floor_cb(&flat, chunk.e).min(complete_text_range.map_or(line_end, |range| range.1));
            if e <= s {
                continue;
            }

            let (run_style, run_font_px, run_letter_spc, authored_word_spc, run_extra) =
                if let Some(ri) = chunk.run_idx {
                    let run = &node.layout.inline_runs[ri];
                    let fp = run
                        .metrics
                        .map(|metrics| metrics.font_size)
                        .unwrap_or_else(|| run.style.font_size_px(fallback_font_px, root_font_px))
                        .max(0.0);
                    let (ls, ws) = run.used_spacings(fallback_font_px, root_font_px);
                    (Some(&run.style), fp, ls, ws, line.extra_space_per_word)
                } else {
                    (
                        None,
                        fallback_font_px,
                        fallback_letter_spc,
                        fallback_word_spc,
                        line.extra_space_per_word,
                    )
                };
            let run_word_spc = authored_word_spc + run_extra;

            let style_ref: &ComputedStyle = run_style.unwrap_or(&node.style);
            let paint_style_ref: &ComputedStyle = chunk
                .run_idx
                .and_then(|ri| node.layout.inline_runs.get(ri))
                .and_then(|run| node_at_relative_path(node, &run.path))
                .map(|source| source.style.as_ref())
                .unwrap_or(style_ref);
            let first_line_paint = node.layout.line_cache.first()
                .filter(|first| std::ptr::eq(*first, line))
                .and(node.style.first_line_style.as_deref());
            let first_line_paint = first_line_paint.and_then(|first| {
                use crate::css::properties::PropertyId::*;
                let compatibility = [Color, WebkitTextFillColor, WebkitTextStrokeWidth,
                    WebkitTextStrokeColor, PaintOrder];
                let owned: Vec<_> = crate::css::property_defs::INHERITED_IDS.iter().copied()
                    .filter(|id| crate::css::fill_stroke::is_property(*id))
                    .chain(compatibility).filter(|id| {
                        let mask = crate::css::property_defs::inherited_property_mask(*id);
                        mask != 0 && first.local_inherited_properties & mask != 0
                    }).collect();
                if owned.is_empty() { return None; }
                let mut paint = paint_style_ref.clone();
                for id in owned {
                    crate::css::inherit::copy_property_from_style(&mut paint, first,
                        crate::css::property_defs::get(id).name);
                }
                Some(paint)
            });
            let paint_style_ref = first_line_paint.as_ref().unwrap_or(paint_style_ref);
            let (relative_dx, relative_dy) = chunk
                .run_idx
                .and_then(|ri| node.layout.inline_runs.get(ri))
                .map(|run| inline_relative_visual_offset(node, &run.path, root_font_px))
                .unwrap_or((0.0, 0.0));
            let seg_text = &flat[s..e];

            // Normalize raw newlines to spaces
            let seg_text_clean: String;
            let seg_text_for_draw: &str = if seg_text.contains('\n') || seg_text.contains('\r') {
                seg_text_clean = seg_text
                    .chars()
                    .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c })
                    .collect();
                &seg_text_clean
            } else {
                seg_text
            };
            let collapsed_text: String = seg_text_for_draw.char_indices().filter_map(|(offset, ch)| {
                match text_modes[s + offset - line_start] {
                    crate::layout::inline_layout::InlineTextMode::Omit => None,
                    crate::layout::inline_layout::InlineTextMode::Space => Some(' '),
                    crate::layout::inline_layout::InlineTextMode::Retain => Some(ch),
                }
            }).collect();
            let text_for_transform = collapsed_text.as_str();
            let mut draw_text = apply_text_transform(text_for_transform, style_ref.text_transform);
            let mut leading_draw_advance = 0.0f32;
            // Bidi segments already share logical whitespace normalization with
            // caret shaping. Trimming a styled separator here loses its advance.
            if !use_bidi_visual_segments && !chunk.rtl && collapses_spaces_for_paint(style_ref.white_space) {
                if let Some(visible_start) = draw_text
                    .char_indices()
                    .find_map(|(idx, ch)| (!ch.is_whitespace()).then_some(idx))
                {
                    if visible_start > 0 {
                        let leading = &draw_text[..visible_start];
                        let start_offset = s.saturating_sub(line_start);
                        let layout_separator = line.char_x.get(start_offset).copied()
                            .filter(|start| start.is_finite())
                            .zip(line.char_x.get(start_offset + visible_start).copied())
                            .filter(|(_, end)| end.is_finite());
                        // A leading atomic inline reserves the separator in
                        // text_x_offset. Its byte caret starts before that
                        // origin; trimming ink must not discard the advance.
                        if previous_logical_end.is_some()
                            || complete_text_range.is_some_and(|range| range.0 > line_start)
                            || layout_separator.is_some_and(|(start, _)| start < 0.0)
                        {
                            leading_draw_advance = layout_separator
                                .map(|(start, end)| (end - start).max(0.0))
                                .unwrap_or_else(|| measure_paint_text_width(
                                ctx,
                                leading,
                                run_font_px,
                                style_ref.used_font_weight(),
                                style_ref.font_style,
                                &style_ref.font_family,
                                style_ref.font_stretch,
                                style_ref.shaping_font_features().as_deref(),
                            ) + run_letter_spc
                                * leading.chars().count() as f32
                                + run_word_spc
                                    * leading.chars().filter(|&c| c == ' ').count() as f32);
                        }
                        draw_text = draw_text[visible_start..].to_string();
                    }
                } else if !draw_text.is_empty() {
                    draw_text.clear();
                }
            }
            if !chunk.rtl
                && collapses_spaces_for_paint(style_ref.white_space)
                && should_insert_missing_inline_gap(&draw_text)
                && let Some(prev_end) = previous_logical_end
            {
                let gap_start = floor_cb(&flat, prev_end.min(flat.len()));
                if gap_start < s {
                    let gap = &flat[gap_start..s];
                    if !gap.is_empty() && gap.chars().all(char::is_whitespace) {
                        let char_gap = if !line.char_x.is_empty() {
                            let start_off = gap_start.saturating_sub(line_start);
                            let end_off = s.saturating_sub(line_start);
                            if start_off < line.char_x.len() && end_off < line.char_x.len() {
                                let start = line.char_x[start_off];
                                let end = line.char_x[end_off];
                                if start.is_finite() && end.is_finite() {
                                    (end - start).max(0.0)
                                } else {
                                    0.0
                                }
                            } else {
                                0.0
                            }
                        } else {
                            0.0
                        };
                        let gap_w = if char_gap > 0.1 {
                            char_gap
                        } else {
                            measure_paint_text_width(
                                ctx,
                                " ",
                                run_font_px,
                                style_ref.used_font_weight(),
                                style_ref.font_style,
                                &style_ref.font_family,
                                style_ref.font_stretch,
                                style_ref.shaping_font_features().as_deref(),
                            ) + run_letter_spc
                                + run_word_spc
                        };
                        cursor_x += gap_w;
                    }
                }
            }

            let run_metrics = chunk
                .run_idx
                .and_then(|index| node.layout.inline_runs[index].metrics);
            let run_line_h = run_metrics
                .map(|metrics| metrics.line_height)
                .unwrap_or_else(|| {
                    if line.height > 0.0 {
                        line.height
                    } else {
                        style_ref
                            .line_height
                            .resolve(run_font_px, run_font_px, root_font_px)
                            .max(run_font_px * 1.2)
                    }
                });

            // A bidi boundary has two visual caret positions but char_x stores
            // only one per logical offset. Paint bidi chunks from their visual
            // segments, including LTR continuations after an RTL segment.
            let char_x_start_end = if !use_bidi_visual_segments && !line.char_x.is_empty() {
                let start_off = s.saturating_sub(line_start);
                let end_off = e.saturating_sub(line_start);
                if start_off < line.char_x.len() && end_off < line.char_x.len() {
                    let start = line.char_x[start_off];
                    let end = line.char_x[end_off];
                    if start.is_finite() && end.is_finite() && end > start {
                        Some((start, end))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if chunk.starts_visual_segment {
                if let Some(visual_x) = chunk.visual_x {
                    cursor_x = lx + line.text_x_offset + visual_x;
                }
            }

            let measured_advance = measure_paint_text_width(
                ctx,
                &draw_text,
                run_font_px,
                style_ref.used_font_weight(),
                style_ref.font_style,
                &style_ref.font_family,
                style_ref.font_stretch,
                style_ref.shaping_font_features().as_deref(),
            ) + run_letter_spc * draw_text.chars().count() as f32
                + run_word_spc * draw_text.chars().filter(|&c| c == ' ').count() as f32;

            let layout_advance = if !use_bidi_visual_segments && !line.char_x.is_empty() {
                let start_off = s.saturating_sub(line_start);
                let end_off = e.saturating_sub(line_start);
                if start_off < line.char_x.len() && end_off < line.char_x.len() {
                    let advance = (line.char_x[end_off] - line.char_x[start_off]).abs();
                    if advance > 0.0 && advance.is_finite() {
                        Some(advance)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let mut chunk_advance = layout_advance.unwrap_or(measured_advance);
            if chunk.rtl {
                if let Some(visual_x) = chunk.visual_x {
                    let segment_right = lx + line.text_x_offset + visual_x + chunk.visual_w;
                    let remaining = (segment_right - cursor_x).max(0.0);
                    if remaining.is_finite() && remaining > 0.0 {
                        chunk_advance = chunk_advance.min(remaining);
                    }
                }
            };

            if draw_text.is_empty() {
                if previous_logical_end.is_some() {
                    cursor_x += chunk_advance;
                    previous_logical_end = Some(e);
                }
                continue;
            }

            let x_pos = if let Some((start, _)) = char_x_start_end {
                lx + line.text_x_offset + start
            } else {
                cursor_x
            };
            let v_shift = run_metrics
                .map(|metrics| line.ascent - metrics.ascent)
                .unwrap_or_else(|| vertical_align_y_shift(&style_ref.vertical_align, run_font_px));
            let is_vertical = flow.is_none() && !crate::types::inline_axis_is_horizontal(node.style.writing_mode);
            let (x_pos, y_pos) = if is_vertical {
                (x_pos + v_shift, ly)
            } else {
                (x_pos, ly + v_shift)
            };
            let x_pos = x_pos + leading_draw_advance + relative_dx;
            let y_pos = y_pos + relative_dy;
            let is_final_chunk = chunk_idx + 1 == chunks.len();
            let line_clamp_marker =
                line.has_clamped_continuation && is_final_chunk && !clamp_at_left;
            let overflow_marker = if line_clamp_marker {
                "…"
            } else {
                node.style
                    .text_overflow
                    .marker_at_edge(true, node.style.direction)
                    .unwrap_or("")
            };
            if !fixed_right_marker
                && (line_clamp_marker
                    || node
                        .style
                        .text_overflow
                        .marker_at_edge(true, node.style.direction)
                        .is_some())
                && (overflow_clips || line_clamp_marker)
                && !chunk.rtl
                && (line.width > text_content.w || line_clamp_marker)
            {
                let content_right = text_content.x - sx
                    + node.layout.scroll_left
                    + text_content.w;
                if x_pos >= content_right {
                    continue;
                }
                let available = (content_right - x_pos).max(0.0);
                let marker_width = measure_paint_text_width(
                    ctx,
                    overflow_marker,
                    run_font_px,
                    style_ref.used_font_weight(),
                    style_ref.font_style,
                    &style_ref.font_family,
                    style_ref.font_stretch,
                    style_ref.shaping_font_features().as_deref(),
                ) + run_letter_spc
                    * overflow_marker.chars().count().saturating_sub(1) as f32
                    + run_word_spc * overflow_marker.chars().filter(|ch| *ch == ' ').count() as f32;
                let budget = (available - marker_width).max(0.0);
                let full_width = measure_paint_text_width(
                    ctx,
                    &draw_text,
                    run_font_px,
                    style_ref.used_font_weight(),
                    style_ref.font_style,
                    &style_ref.font_family,
                    style_ref.font_stretch,
                    style_ref.shaping_font_features().as_deref(),
                ) + run_letter_spc
                    * draw_text.chars().count().saturating_sub(1) as f32
                    + run_word_spc * draw_text.chars().filter(|ch| *ch == ' ').count() as f32;
                if line_clamp_marker && full_width <= budget {
                    draw_text.push_str(overflow_marker);
                } else {
                    let start_off = s - line_start;
                    let end_off = e - line_start;
                    if !line.char_x.is_empty()
                        && end_off < line.char_x.len()
                        && start_off < line.char_x.len()
                    {
                        let base_x = line.char_x[start_off];
                        let mut cut = s;
                        for (rel, cluster) in flat[s..e].grapheme_indices(true) {
                            let off = start_off + rel + cluster.len();
                            if off < line.char_x.len() && line.char_x[off] - base_x <= budget {
                                cut = s + rel + cluster.len();
                            } else {
                                break;
                            }
                        }
                        if cut < e || line_clamp_marker {
                            let cut = floor_cb(&flat, cut);
                            draw_text = format!(
                                "{}{}",
                                apply_text_transform(&flat[s..cut], style_ref.text_transform),
                                overflow_marker
                            );
                        }
                    } else {
                        let mut cut = s;
                        for (rel, cluster) in flat[s..e].grapheme_indices(true) {
                            let next = s + rel + cluster.len();
                            let candidate =
                                apply_text_transform(&flat[s..next], style_ref.text_transform);
                            let width = measure_paint_text_width(
                                ctx,
                                &candidate,
                                run_font_px,
                                style_ref.used_font_weight(),
                                style_ref.font_style,
                                &style_ref.font_family,
                                style_ref.font_stretch,
                                style_ref.shaping_font_features().as_deref(),
                            ) + run_letter_spc * candidate.chars().count() as f32
                                + run_word_spc
                                    * candidate.chars().filter(|ch| *ch == ' ').count() as f32;
                            if width <= budget {
                                cut = next;
                            } else {
                                break;
                            }
                        }
                        if cut < e || line_clamp_marker {
                            draw_text = format!(
                                "{}{}",
                                apply_text_transform(&flat[s..cut], style_ref.text_transform),
                                overflow_marker
                            );
                        }
                    }
                }
            }

            let chunk_paint_start = list.commands.len();
            // Run background color
            let run_background = paint_style_ref.background_color;
            if run_background.a > 0
                && background_color_layer(style_ref).2 != BackgroundClip::Text
                && background_color_layer(paint_style_ref).2 != BackgroundClip::Text
                && !chunk.run_idx.and_then(|index| node.layout.inline_runs.get(index))
                    .is_some_and(|run| inline_background_is_box_painted(node, &run.path, run_background))
            {
                let run_w = if !line.char_x.is_empty() {
                    let start_off = s - line_start;
                    let end_off = e - line_start;
                    let x_start = if start_off < line.char_x.len() {
                        line.char_x[start_off]
                    } else {
                        0.0
                    };
                    let x_end = if end_off < line.char_x.len() {
                        line.char_x[end_off]
                    } else if !line.char_x.is_empty() {
                        *line.char_x.last().unwrap()
                    } else {
                        0.0
                    };
                    (x_end - x_start).abs()
                } else {
                    // Fallback only when no char_x
                    draw_text.len() as f32 * run_font_px * 0.6
                };
                list.push(PaintCmd::FillRect {
                    rect: Rect::new(x_pos, y_pos, run_w, line.height),
                    color: run_background,
                    radius: [0.0; 4],
                    radius_y: [0.0; 4],
                });
            }

            let run_color = paint_style_ref.color;
            let alpha = ((run_color.a as f32) * opacity) as u8;
            let text_color = Color::rgba(run_color.r, run_color.g, run_color.b, alpha);

            // Text shadow
            for ts in paint_style_ref.text_shadow.iter().rev() {
                let shadow_alpha = ((ts.color.a as f32) * opacity).round().clamp(0.0, 255.0) as u8;
                if shadow_alpha == 0 {
                    continue;
                }
                let (shadow_x, shadow_y) = line_inverse.map_or((ts.offset_x, ts.offset_y), |inverse| {
                    (inverse.sx * ts.offset_x + inverse.kx * ts.offset_y,
                        inverse.ky * ts.offset_x + inverse.sy * ts.offset_y)
                });
                let shadow_color = Color::rgba(ts.color.r, ts.color.g, ts.color.b, shadow_alpha);
                let stroke_width = paint_style_ref.rare().text_stroke_width.resolve_vp(
                    run_font_px, 0.0, ctx.transform_ctx.root_font_px,
                    ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h);
                let stroke_color = paint_style_ref.rare().text_stroke_color.unwrap_or(paint_style_ref.color);
                let stroke = stroke_width.is_finite() && stroke_width > 0.0 && stroke_color.a != 0;
                if stroke {
                    list.push(PaintCmd::PushTextStroke { width: stroke_width,
                        color: Color::rgba(255, 255, 255, stroke_color.a), stroke_first: false });
                }
                let glyph_paint = used_glyph_paint(paint_style_ref, run_font_px,
                    ctx.transform_ctx.root_font_px,
                    Some([ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h]))
                    .filter(|paint| glyph_paint_needs_scope(paint));
                if let Some(paint) = &glyph_paint { list.push(PaintCmd::PushGlyphPaint { paint: paint.clone() }); }
                list.push(PaintCmd::TextShadow {
                    font_synthesis: style_ref.font_synthesis(),
                    font_features: style_ref.shaping_font_features(),
                    x: x_pos + shadow_x,
                    y: y_pos + shadow_y,
                    text: draw_text.clone(),
                    font_family: style_ref.font_family.clone(),
                    font_size: run_font_px,
                    font_weight: style_ref.used_font_weight().value(),
                    font_style: match style_ref.font_style {
                        FontStyle::Italic => 1,
                        FontStyle::Oblique => 2,
                        _ => 0,
                    },
                    font_stretch: style_ref.font_stretch,
                    line_height: run_line_h,
                    color: shadow_color,
                    blur: ts.blur,
                    letter_spacing: run_letter_spc,
                    word_spacing: run_word_spc,
                    small_caps: style_ref.small_caps,
                });
                if glyph_paint.is_some() { list.push(PaintCmd::PopGlyphPaint); }
                if stroke { list.push(PaintCmd::PopTextStroke); }
            }

            // Main text
            let gradient_run_rect = Rect::new(x_pos, physical_line.y - sy + relative_dy,
                measured_advance.max(f32::EPSILON), physical_line.h);
            let run_gradient = chunk.run_idx.and_then(|index| node.layout.inline_runs.get(index))
                    .and_then(|run| inline_run_text_gradient_owner(node, &run.path))
                    .and_then(|owner| text_gradient_owners.entry(owner as *const WebCore as usize)
                        .or_insert_with(|| inline_owner_text_gradients(owner, ctx, sx, sy)).for_run(gradient_run_rect))
                .or_else(|| flow.and_then(|_| text_gradient_owners.entry(node as *const WebCore as usize)
                    .or_insert_with(|| inline_owner_text_gradients(node, ctx, sx, sy)).for_run(gradient_run_rect)))
                .map(|command| if let Some(inverse) = line_inverse {
                    sideways_text_gradient(command, inverse)
                } else { command });
            let has_run_gradient = run_gradient.is_some();
            if let Some(gradient) = run_gradient { list.push(gradient); }
            let deco_t =
                style_ref
                    .text_decoration_thickness
                    .resolve_vp(run_font_px, run_font_px, root_font_px,
                        ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h);
            let underline_offset = TextDecoration::resolve_underline_offset(
                &style_ref.text_underline_offset, run_font_px, ctx.transform_ctx,
            );
            let letter_sp = run_letter_spc;

            emit_text_emphasis_marks(
                list,
                x_pos,
                y_pos,
                &draw_text,
                style_ref,
                run_font_px,
                run_line_h,
                text_color,
                letter_sp,
                run_word_spc,
            );

            let mut emit_text_run = |text: String,
                                     x: f32,
                                     style: &ComputedStyle,
                                     paint_style: &ComputedStyle,
                                     font_px: f32,
                                     line_h: f32,
                                     color: Color,
                                     letter_spacing: f32,
                                     word_spacing: f32| {
                let rects: Vec<Rect> = ctx.selection.iter().filter_map(|&(id, start, end)| {
                    let (owner, offset) = ctx.selection_owner.unwrap_or((node.node_id, 0));
                    if id != owner || end <= offset {
                        return None;
                    }
                    let start = start.saturating_sub(offset).max(s);
                    let end = end.saturating_sub(offset).min(e);
                    if start >= end {
                        return None;
                    }
                    let boundary_x = |offset| {
                        if offset == s {
                            x_pos + if chunk.rtl { chunk_advance } else { 0.0 }
                        } else if offset == e {
                            x_pos + if chunk.rtl { 0.0 } else { chunk_advance }
                        } else {
                            crate::layout::hit_test::get_caret_x(&flat, &node.layout.inline_runs, line, offset)
                                - sx + line.text_x_offset + relative_dx
                        }
                    };
                    let a = boundary_x(start);
                    let b = boundary_x(end);
                    (a.is_finite() && b.is_finite() && (b-a).abs() > 0.0)
                        .then(|| Rect::new(a.min(b), ly + relative_dy, (b-a).abs(), line.height))
                }).collect();
                let selection = (!rects.is_empty()).then(|| {
                    let colors = paint_style_ref.selection_style.as_deref()
                        .or(node.style.selection_style.as_deref());
                    super::display_list::NormalTextSelection {
                        rects: rects.into(),
                        background: colors.map_or(Color::rgba(0,120,215,160), |style| style.background_color),
                        foreground: colors.map_or(Color::rgb(255,255,255), |style| style.color),
                    }
                });
                push_styled_text(list, PaintCmd::Text {
                    font_synthesis: style.font_synthesis(),
                    font_features: style.shaping_font_features(),
                    selection,
                    x,
                    y: y_pos,
                    text,
                    font_family: style.font_family.clone(),
                    font_size: font_px,
                    font_weight: style.used_font_weight().value(),
                    font_style: match style.font_style {
                        FontStyle::Italic => 1,
                        FontStyle::Oblique => 2,
                        _ => 0,
                    },
                    font_stretch: style.font_stretch,
                    line_height: line_h,
                    color,
                    decoration: TextDecoration {
                        underline: style.text_decoration.underline,
                        overline: style.text_decoration.overline,
                        strikethrough: style.text_decoration.strikethrough,
                        color: style.text_decoration_color.unwrap_or(color),
                        style: match style.text_decoration_style {
                            TextDecorationStyle::Double => 1,
                            TextDecorationStyle::Dotted => 2,
                            TextDecorationStyle::Dashed => 3,
                            TextDecorationStyle::Wavy => 4,
                            _ => 0,
                        },
                        thickness: if deco_t > 0.0 {
                            deco_t
                        } else {
                            (font_px / 12.0).max(1.0)
                        },
                        thickness_source: TextDecoration::thickness_source(style),
                        underline_offset,
                        underline_position: style.text_underline_position,
                        skip_ink: !style.text_decoration_skip_ink.eq_ignore_ascii_case("none"),
                    },
                    letter_spacing,
                    word_spacing,
                    small_caps: style.small_caps,
                }, paint_style, ctx.transform_ctx);
            };

            if !first_letter_painted
                && !chunk.rtl
                && let Some(first_style) = node.style.first_letter_style.as_deref()
                && let Some((first_start, first_ch)) =
                    draw_text.char_indices().find(|(_, ch)| !ch.is_whitespace())
            {
                first_letter_painted = true;
                let first_end = first_start + first_ch.len_utf8();
                let leading = &draw_text[..first_start];
                let first = &draw_text[first_start..first_end];
                let trailing = &draw_text[first_end..];
                let mut letter_x = x_pos;
                if !leading.is_empty() {
                    emit_text_run(
                        leading.to_string(),
                        x_pos,
                        style_ref,
                        paint_style_ref,
                        run_font_px,
                        run_line_h,
                        text_color,
                        letter_sp,
                        run_word_spc,
                    );
                    letter_x += measure_paint_text_width(
                        ctx,
                        leading,
                        run_font_px,
                        style_ref.used_font_weight(),
                        style_ref.font_style,
                        &style_ref.font_family,
                        style_ref.font_stretch,
                        style_ref.shaping_font_features().as_deref(),
                    ) + letter_sp * leading.chars().count() as f32
                        + run_word_spc * leading.chars().filter(|&c| c == ' ').count() as f32;
                }
                let first_font_px = first_style
                    .font_size_px(fallback_font_px, root_font_px)
                    .max(0.0);
                let first_line_h = first_style
                    .line_height
                    .resolve(first_font_px, 0.0, root_font_px)
                    .max(first_font_px * 1.2);
                let first_color = first_style.color;
                let first_alpha = ((first_color.a as f32) * opacity) as u8;
                let first_text_color =
                    Color::rgba(first_color.r, first_color.g, first_color.b, first_alpha);
                let first_letter_sp =
                    first_style
                        .letter_spacing
                        .resolve(first_font_px, 0.0, root_font_px);
                let first_word_sp =
                    first_style
                        .word_spacing
                        .resolve(first_font_px, 0.0, root_font_px);
                emit_text_run(
                    first.to_string(),
                    letter_x,
                    first_style,
                    first_style,
                    first_font_px,
                    first_line_h,
                    first_text_color,
                    first_letter_sp,
                    first_word_sp,
                );
                if !trailing.is_empty() {
                    let first_w = measure_paint_text_width(
                        ctx,
                        first,
                        first_font_px,
                        first_style.used_font_weight(),
                        first_style.font_style,
                        &first_style.font_family,
                        first_style.font_stretch,
                        first_style.shaping_font_features().as_deref(),
                    ) + first_letter_sp;
                    emit_text_run(
                        trailing.to_string(),
                        letter_x + first_w,
                        style_ref,
                        paint_style_ref,
                        run_font_px,
                        run_line_h,
                        text_color,
                        letter_sp,
                        run_word_spc,
                    );
                }
            } else {
                emit_text_run(
                    draw_text.clone(),
                    x_pos,
                    style_ref,
                    paint_style_ref,
                    run_font_px,
                    run_line_h,
                    text_color,
                    letter_sp,
                    run_word_spc,
                );
            }

            if has_run_gradient { list.push(PaintCmd::PopTextGradient); }
            if let Some(owner) = chunk.run_idx.and_then(|index| deferred_owners.get(index).copied().flatten()) {
                if let Some(pending) = ctx.deferred_inline_text {
                    let mut pending = pending.borrow_mut();
                    let commands = pending.entry(owner).or_default();
                    commands.extend(line_scopes.iter().cloned());
                    // Tail-drain the complete payload; do not reshape or clone text.
                    commands.extend(list.commands.drain(chunk_paint_start..));
                    for scope in line_scopes.iter().rev() {
                        commands.push(match scope {
                            PaintCmd::PushClip { .. } => PaintCmd::PopClip,
                            PaintCmd::PushTransform { .. } => PaintCmd::PopTransform,
                            _ => unreachable!("line-local formatting scope"),
                        });
                    }
                }
            }

            // Advance cursor using char_x if available and sane. Some relayout
            // paths can leave byte-offset caret positions collapsed at a run
            // boundary; trusting those positions paints all chunks at one x.
            if chunk.rtl {
                cursor_x += chunk_advance;
            } else if let Some((_, end)) = char_x_start_end {
                let next = lx + line.text_x_offset + end;
                if next > cursor_x + 0.5 {
                    cursor_x = next;
                } else {
                    cursor_x += chunk_advance;
                }
                cursor_x = cursor_x.max(x_pos + measured_advance);
            } else {
                cursor_x += chunk_advance;
                cursor_x = cursor_x.max(x_pos + measured_advance);
            }
            previous_logical_end = Some(e);
        }
        if marker_clip {
            list.push(PaintCmd::PopClip);
        }
        if left_overflow {
            let marker = left_marker.unwrap_or("");
            if !marker.is_empty() {
                push_styled_text(list, PaintCmd::Text {
                    font_synthesis: node.style.font_synthesis(),
                    font_features: node.style.shaping_font_features(),
                    selection: None,
                    x: content_left,
                    y: ly,
                    text: marker.to_owned(),
                    font_family: node.style.font_family.clone(),
                    font_size: fallback_font_px,
                    font_weight: node.style.used_font_weight().value(),
                    font_style: match node.style.font_style {
                        FontStyle::Italic => 1,
                        FontStyle::Oblique => 2,
                        _ => 0,
                    },
                    font_stretch: node.style.font_stretch,
                    line_height: line.height,
                    color: eff_style.color,
                    decoration: TextDecoration::default(),
                    letter_spacing: fallback_letter_spc,
                    word_spacing: fallback_word_spc,
                    small_caps: node.style.small_caps,
                }, &node.style, ctx.transform_ctx);
            }
        }
        if fixed_right_marker {
            let marker = right_marker.unwrap_or("");
            if !marker.is_empty() {
                push_styled_text(list, PaintCmd::Text {
                    font_synthesis: node.style.font_synthesis(),
                    font_features: node.style.shaping_font_features(),
                    selection: None,
                    x: content_right - right_marker_width,
                    y: ly,
                    text: marker.to_owned(),
                    font_family: node.style.font_family.clone(),
                    font_size: fallback_font_px,
                    font_weight: node.style.used_font_weight().value(),
                    font_style: match node.style.font_style {
                        FontStyle::Italic => 1,
                        FontStyle::Oblique => 2,
                        _ => 0,
                    },
                    font_stretch: node.style.font_stretch,
                    line_height: line.height,
                    color: eff_style.color,
                    decoration: TextDecoration::default(),
                    letter_spacing: fallback_letter_spc,
                    word_spacing: fallback_word_spc,
                    small_caps: node.style.small_caps,
                }, &node.style, ctx.transform_ctx);
            }
        }
        if line_inverse.is_some() { list.push(PaintCmd::PopTransform); }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// List marker
// ═══════════════════════════════════════════════════════════════════════════════

fn push_marker_text(
    mut command: PaintCmd,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    style: &ComputedStyle,
) {
    let PaintCmd::ListMarker { marker_type: 3, color, font_size, .. } = &mut command else {
        list.push(command);
        return;
    };
    let rare = style.rare();
    if let Some(fill) = rare.text_fill_color { *color = fill; }
    let width = rare.text_stroke_width.resolve_vp(*font_size, 0.0,
        ctx.transform_ctx.root_font_px, ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h);
    let stroke_color = rare.text_stroke_color.unwrap_or(style.color);
    let glyph_paint = used_glyph_paint(style, *font_size, ctx.transform_ctx.root_font_px,
        Some([ctx.transform_ctx.viewport_w, ctx.transform_ctx.viewport_h]));
    if let Some(paint) = glyph_paint.as_ref().filter(|paint| !glyph_paint_needs_scope(paint)) {
        apply_solid_glyph_fill(color, paint);
    }
    let glyph_paint = glyph_paint.filter(|paint| glyph_paint_needs_scope(paint));
    let stroke = width.is_finite() && width > 0.0 && stroke_color.a != 0;
    if stroke {
        list.push(PaintCmd::PushTextStroke { width, color: stroke_color,
            stroke_first: style.paint_order().stroke_before_fill() });
    }
    if let Some(paint) = &glyph_paint { list.push(PaintCmd::PushGlyphPaint { paint: paint.clone() }); }
    push_marker_text_runs(command, list, ctx, style);
    if glyph_paint.is_some() { list.push(PaintCmd::PopGlyphPaint); }
    if stroke { list.push(PaintCmd::PopTextStroke); }
}

fn push_marker_text_runs(
    command: PaintCmd,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    style: &ComputedStyle,
) {
    let PaintCmd::ListMarker {
        font_synthesis,
        font_features,
        marker_type: 3, text_align, x, y, size, color, text,
        font_family, font_size, font_weight, font_style, line_height, ..
    } = &command else {
        list.push(command);
        return;
    };
    if style.direction == Direction::LTR && text.is_ascii() {
        list.push(command);
        return;
    }
    let mut line = crate::types::LayoutLine { text_length: text.len(), ..Default::default() };
    crate::layout::text::resolve_bidi_line(text, &mut line, style.direction, style.unicode_bidi);
    if line.visual_segments.len() <= 1 {
        list.push(command);
        return;
    }
    for segment in &mut line.visual_segments {
        let source = &text[segment.logical_start..segment.logical_start + segment.length];
        segment.width = measure_paint_text_width(ctx, source, *font_size,
            style.used_font_weight(), style.font_style, font_family, style.font_stretch, style.shaping_font_features().as_deref(),);
    }
    let width: f32 = line.visual_segments.iter().map(|segment| segment.width).sum();
    let mut cursor = if *text_align == TextAlign::Right { x - width } else { *x };
    // Preserve logical text within each shaped run; only the common bidi
    // resolver determines their visual order and physical placement.
    for segment in line.visual_segments {
        list.push(PaintCmd::ListMarker {
            font_synthesis: *font_synthesis,
            font_features: font_features.clone(),
            marker_type: 3,
            text_align: TextAlign::Left,
            x: cursor, y: *y, size: *size, color: *color,
            text: text[segment.logical_start..segment.logical_start + segment.length].into(),
            image: None, font_family: font_family.clone(),
            font_size: *font_size, font_weight: *font_weight,
            font_style: *font_style, line_height: *line_height,
        });
        cursor += segment.width;
    }
}

fn build_list_marker(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    sx: f32,
    sy: f32,
) {
    let ms = node.style.marker_style.as_deref();
    let authored_content = ms.map(|style| style.rare().content.trim()).unwrap_or("");
    if authored_content == "none" {
        return;
    }
    let custom_content = !matches!(authored_content, "" | "normal" | "initial" | "unset");
    let content_image = ms.and_then(|style| match style.rare().content_template.as_slice() {
        [crate::types::GeneratedContentPart::Image(url)] => Some(url.as_str()),
        _ => None,
    });
    // Empty strings and non-emitting quote/attr content override the default too.
    if custom_content && node.style.marker_content.is_empty() && content_image.is_none() {
        return;
    }
    // Skip marker entirely when list-style-type is None
    if matches!(node.style.list_style_type, ListStyleType::None)
        && node.style.marker_content.is_empty()
        && node.style.list_style_image.is_empty()
        && content_image.is_none()
    {
        return;
    }
    let font_px = ms
        .map(|s| {
            s.font_size_px(
                ctx.transform_ctx.root_font_px,
                ctx.transform_ctx.root_font_px,
            )
        })
        .unwrap_or_else(|| {
            node.style.font_size_px(
                ctx.transform_ctx.root_font_px,
                ctx.transform_ctx.root_font_px,
            )
        });
    if font_px <= 0.0 && content_image.is_none() && node.style.list_style_image.is_empty() {
        return;
    }
    let fallback_line_y = node.layout.content_rect.y;
    let fallback_line_h = node
        .style
        .line_height
        .resolve(font_px, font_px, ctx.transform_ctx.root_font_px)
        .max(font_px * 1.2);
    let (line_x, line_y, line_h) = match node.layout.line_cache.first() {
        Some(l) => (l.x, l.y, l.height),
        None => (node.layout.content_rect.x, fallback_line_y, fallback_line_h),
    };
    let inside = node.style.list_style_position == ListStylePosition::Inside;
    let rtl = node.style.direction == Direction::RTL;
    let line_right = node
        .layout
        .line_cache
        .first()
        .map(|line| line.x + line.width)
        .unwrap_or_else(|| node.layout.content_rect.right());
    // Outside markers belong to the principal box, not its padded line box.
    let marker_start = if inside { line_x } else { node.layout.border_rect.x };
    let marker_end = if inside { line_right } else { node.layout.border_rect.right() };
    let shape_x = if rtl {
        if inside {
            line_right - sx - 4.0
        } else {
            marker_end - sx + 10.0
        }
    } else if inside {
        line_x - sx + 4.0
    } else {
        marker_start - sx - 10.0
    };
    let c = ms.map(|s| s.color).unwrap_or(node.style.color);
    let text_align = if rtl == inside {
        TextAlign::Right
    } else {
        TextAlign::Left
    };
    let text_x = if rtl {
        marker_end - sx
    } else {
        marker_start - sx
    };
    let marker_family = ms
        .map(|s| s.font_family.clone())
        .unwrap_or_else(|| node.style.font_family.clone());
    let marker_weight = ms
        .map(|s| s.used_font_weight())
        .unwrap_or(node.style.used_font_weight())
        .value();
    let marker_style = match ms.map(|s| s.font_style).unwrap_or(node.style.font_style) {
        FontStyle::Italic => 1,
        FontStyle::Oblique => 2,
        _ => 0,
    };
    let marker_line_height = ms
        .map(|s| {
            s.line_height
                .resolve(font_px, font_px, ctx.transform_ctx.root_font_px)
                .max(font_px * 1.2)
        })
        .unwrap_or_else(|| {
            node.style
                .line_height
                .resolve(font_px, font_px, ctx.transform_ctx.root_font_px)
                .max(font_px * 1.2)
        });
    let paint_resolved_text = |list: &mut DisplayList| {
        push_marker_text(PaintCmd::ListMarker {
            font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
            font_features: ms.unwrap_or(&node.style).shaping_font_features(),
            marker_type: 3,
            text_align,
            x: text_x,
            y: line_y - sy,
            size: 0.0,
            color: c,
            text: apply_text_transform(&node.style.marker_content,
                ms.map(|style| style.text_transform).unwrap_or(TextTransform::None)),
            image: None,
            font_family: marker_family.clone(),
            font_size: font_px,
            font_weight: marker_weight,
            font_style: marker_style,
            line_height: marker_line_height,
        }, list, ctx, ms.unwrap_or(&node.style));
    };
    if custom_content && !node.style.marker_content.is_empty() {
        paint_resolved_text(list);
        return;
    }

    let image_url = content_image.unwrap_or(&node.style.list_style_image);
    if !image_url.is_empty() {
        let image =
            crate::html::load_paint_image_from_src(image_url, ctx.base_url)
                .map(|(data, w, h)| ImageRef::Shared(data, w, h)
                    .with_rendering(node.style.rare().image_rendering));
        if let Some(image) = image {
            let (image_w, image_h) = image.dimensions();
            let (image_w, image_h) = (image_w as f32, image_h as f32);
            let mx = if rtl {
                marker_end - sx - if inside { image_w } else { 0.0 }
            } else if inside {
                line_x - sx
            } else {
                marker_start - sx - image_w
            };
            list.push(PaintCmd::ListMarker {
                font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
                font_features: ms.unwrap_or(&node.style).shaping_font_features(),
                marker_type: 4,
                text_align: TextAlign::Left,
                x: mx,
                y: line_y - sy + (line_h - image_h) / 2.0,
                size: image_w.max(image_h),
                color: c,
                text: image_url.to_string(),
                image: Some(image),
                font_family: marker_family.clone(),
                font_size: font_px,
                font_weight: marker_weight,
                font_style: marker_style,
                line_height: fallback_line_h,
            });
            return;
        }
        if custom_content {
            return;
        }
    }

    if !node.style.marker_content.is_empty() {
        paint_resolved_text(list);
        return;
    }

    // Shape markers scale with the marker font, just as textual markers do.
    let bullet_radius = font_px * (3.0 / 16.0);
    match node.style.list_style_type {
        ListStyleType::Disc => {
            let bx = shape_x;
            let by = line_y - sy + line_h / 2.0;
            list.push(PaintCmd::ListMarker {
                font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
                font_features: ms.unwrap_or(&node.style).shaping_font_features(),
                marker_type: 0,
                text_align: TextAlign::Left,
                x: bx,
                y: by,
                size: bullet_radius,
                color: c,
                text: String::new(),
                image: None,
                font_family: marker_family.clone(),
                font_size: font_px,
                font_weight: marker_weight,
                font_style: marker_style,
                line_height: marker_line_height,
            });
        }
        ListStyleType::Circle => {
            let bx = shape_x;
            let by = line_y - sy + line_h / 2.0;
            list.push(PaintCmd::ListMarker {
                font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
                font_features: ms.unwrap_or(&node.style).shaping_font_features(),
                marker_type: 1,
                text_align: TextAlign::Left,
                x: bx,
                y: by,
                size: bullet_radius,
                color: c,
                text: String::new(),
                image: None,
                font_family: marker_family.clone(),
                font_size: font_px,
                font_weight: marker_weight,
                font_style: marker_style,
                line_height: marker_line_height,
            });
        }
        ListStyleType::Square => {
            let bx = shape_x;
            let by = line_y - sy + line_h / 2.0;
            list.push(PaintCmd::ListMarker {
                font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
                font_features: ms.unwrap_or(&node.style).shaping_font_features(),
                marker_type: 2,
                text_align: TextAlign::Left,
                x: bx,
                y: by,
                size: bullet_radius * 2.0,
                color: c,
                text: String::new(),
                image: None,
                font_family: marker_family.clone(),
                font_size: font_px,
                font_weight: marker_weight,
                font_style: marker_style,
                line_height: marker_line_height,
            });
        }
        ListStyleType::Decimal
        | ListStyleType::DecimalLeadingZero
        | ListStyleType::Numeric(_)
        | ListStyleType::LowerAlpha
        | ListStyleType::UpperAlpha
        | ListStyleType::LowerLatin
        | ListStyleType::UpperLatin
        | ListStyleType::LowerRoman
        | ListStyleType::UpperRoman
        | ListStyleType::LowerGreek
        | ListStyleType::Armenian
        | ListStyleType::UpperArmenian
        | ListStyleType::LowerArmenian
        | ListStyleType::Georgian
        | ListStyleType::Hebrew
        | ListStyleType::Hiragana
        | ListStyleType::Katakana
        | ListStyleType::HiraganaIroha
        | ListStyleType::KatakanaIroha
        | ListStyleType::CjkDecimal => {
            let formatted = format_list_marker(node.style.list_style_type, node.style.list_index);
            let marker_text = formatted.strip_suffix(' ').unwrap_or(&formatted);
            // Keep the formatter's suffix, including styles without a space.
            // Outside placement measures the space at the content-facing edge.
            let suffix_gap = if inside || marker_text.len() == formatted.len() { 0.0 } else {
                let style = ms.unwrap_or(&node.style);
                measure_paint_text_width(ctx, " ", font_px, style.used_font_weight(),
                    style.font_style, &style.font_family, style.font_stretch, style.shaping_font_features().as_deref(),)
            };
            let marker = apply_text_transform(
                marker_text,
                ms.map(|style| style.text_transform).unwrap_or(TextTransform::None),
            );
            let my = line_y - sy;
            push_marker_text(PaintCmd::ListMarker {
                font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
                font_features: ms.unwrap_or(&node.style).shaping_font_features(),
                marker_type: 3,
                text_align,
                x: text_x + if rtl { suffix_gap } else { -suffix_gap },
                y: my,
                size: 0.0,
                color: c,
                text: marker,
                image: None,
                font_family: marker_family.clone(),
                font_size: font_px,
                font_weight: marker_weight,
                font_style: marker_style,
                line_height: marker_line_height,
            }, list, ctx, ms.unwrap_or(&node.style));
        }
        ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed => {
            let my = line_y - sy;
            let text = if matches!(node.style.list_style_type, ListStyleType::DisclosureOpen) {
                "\u{25be}"
            } else if rtl {
                "\u{25c2}"
            } else {
                "\u{25b8}"
            };
            push_marker_text(PaintCmd::ListMarker {
                font_synthesis: ms.unwrap_or(&node.style).font_synthesis(),
                font_features: ms.unwrap_or(&node.style).shaping_font_features(),
                marker_type: 3,
                text_align,
                x: text_x,
                y: my,
                size: 0.0,
                color: c,
                text: text.to_string(),
                image: None,
                font_family: marker_family.clone(),
                font_size: font_px,
                font_weight: marker_weight,
                font_style: marker_style,
                line_height: marker_line_height,
            }, list, ctx, ms.unwrap_or(&node.style));
        }
        ListStyleType::None | ListStyleType::String => {}
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Form element
// ═══════════════════════════════════════════════════════════════════════════════

pub(crate) fn control_text_layout(
    node: &WebCore,
    width: f32,
) -> Option<super::display_list::ControlTextLayout> {
    if node.tag != "textarea" {
        return None;
    }
    let rtl = node.style.direction == crate::types::Direction::RTL;
    let align = match node.style.text_align {
        crate::types::TextAlign::Center => cosmic_text::Align::Center,
        crate::types::TextAlign::Right => cosmic_text::Align::Right,
        crate::types::TextAlign::Start if rtl => cosmic_text::Align::Right,
        crate::types::TextAlign::End if !rtl => cosmic_text::Align::Right,
        crate::types::TextAlign::Justify => cosmic_text::Align::Justified,
        _ => cosmic_text::Align::Left,
    };
    Some(super::display_list::ControlTextLayout {
        width: width.max(0.0),
        wrap: if matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap) {
            cosmic_text::Wrap::None
        } else if node.style.word_break == crate::types::WordBreak::BreakAll {
            cosmic_text::Wrap::Glyph
        } else if node.style.word_break == crate::types::WordBreak::BreakWord
            || matches!(
                node.style.overflow_wrap,
                crate::types::OverflowWrap::BreakWord | crate::types::OverflowWrap::Anywhere
            )
        {
            cosmic_text::Wrap::WordOrGlyph
        } else {
            cosmic_text::Wrap::Word
        },
        align,
    })
}

pub(crate) fn native_control_typography(
    node: &WebCore,
    style: &ComputedStyle,
    font_px: f32,
    root_font_px: f32,
    width: f32,
    metrics: &crate::types::FontRelativeMetrics,
) -> PlaceholderTypography {
    let context = node.layout.control_length_context.as_deref().copied().unwrap_or_default();
    let mut typography = control_typography_with_metrics(style, font_px, root_font_px, metrics, context);
    typography.layout = control_text_layout(node, width);
    typography
}

#[cfg(test)]
pub(crate) fn control_typography(
    style: &ComputedStyle,
    font_px: f32,
    root_font_px: f32,
) -> PlaceholderTypography {
    control_typography_with_metrics(style, font_px, root_font_px,
        &crate::types::FontRelativeMetrics::default(), crate::types::ControlLengthContext::default())
}

pub(crate) fn control_font_metrics(
    style: &ComputedStyle,
    root_style: &ComputedStyle,
    fonts: Option<*mut cosmic_text::FontSystem>,
) -> crate::types::FontRelativeMetrics {
    if !control_uses_font_metrics(style) {
        return crate::types::FontRelativeMetrics::default();
    }
    let Some(fonts) = fonts else { return crate::types::FontRelativeMetrics::default(); };
    let fonts = unsafe { &mut *fonts };
    crate::types::FontRelativeMetrics {
        current: crate::layout::inline_layout::font_relative_ratios(fonts, style),
        root: crate::layout::inline_layout::font_relative_ratios(fonts, root_style),
    }
}

pub(crate) fn control_uses_font_metrics(style: &ComputedStyle) -> bool {
    [&style.line_height, &style.letter_spacing, &style.word_spacing,
        &style.text_decoration_thickness, &style.text_underline_offset, &style.text_indent,
        &style.rare().text_stroke_width]
        .iter().any(|length| length.has_font_relative())
}

pub(crate) fn native_control_text_indent(
    node: &WebCore, font_px: f32, root_font_px: f32, width: f32,
    metrics: &crate::types::FontRelativeMetrics,
) -> f32 {
    let context = node.layout.control_length_context.as_deref().copied().unwrap_or_default();
    node.style.text_indent.resolve_font_query_vp(font_px, width, root_font_px,
        context.viewport[0], context.viewport[1], context.query, metrics)
}

pub(crate) fn control_uses_length_context(style: &ComputedStyle) -> bool {
    let contextual = |style: &ComputedStyle| {
        style.uses_unprefixed_fill() || style.uses_unprefixed_stroke()
            || [&style.line_height, &style.letter_spacing, &style.word_spacing,
            &style.text_decoration_thickness, &style.text_underline_offset, &style.text_indent,
            &style.rare().text_stroke_width]
            .iter().any(|length| crate::css::length_needs_viewport_context(length)
                || crate::css::length_needs_container_context(length))
    };
    contextual(style) || style.placeholder_style.as_deref().is_some_and(contextual)
        || style.file_selector_button_style.as_deref().is_some_and(contextual)
}

fn control_typography_with_metrics(
    style: &ComputedStyle,
    font_px: f32,
    root_font_px: f32,
    metrics: &crate::types::FontRelativeMetrics,
    context: crate::types::ControlLengthContext,
) -> PlaceholderTypography {
    let size = style.font_size_px(font_px, root_font_px);
    let resolve = |length: &CssLength, basis| length.resolve_font_query_vp(
        size, basis, root_font_px, context.viewport[0], context.viewport[1], context.query, metrics);
    PlaceholderTypography {
        font_synthesis: style.font_synthesis(),
        font_features: style.shaping_font_features(),
        opacity: style.opacity,
        font_size: size,
        font_weight: style.used_font_weight().value(),
        font_style: match style.font_style {
            FontStyle::Italic => 1,
            FontStyle::Oblique => 2,
            _ => 0,
        },
        font_family: style.font_family.clone(),
        font_stretch: style.font_stretch,
        normal_line_height: style.line_height.is_auto(),
        line_height: resolve(&style.line_height, size),
        letter_spacing: resolve(&style.letter_spacing, 0.0),
        word_spacing: resolve(&style.word_spacing, 0.0),
        text_transform: style.text_transform,
        text_fill_color: style.rare().text_fill_color,
        text_stroke_width: resolve(&style.rare().text_stroke_width, 0.0).max(0.0),
        text_stroke_color: style.rare().text_stroke_color,
        paint_order: style.paint_order(),
        glyph_paint: used_glyph_paint(style, size, root_font_px, Some(context.viewport)),
        shadow: style.text_shadow.clone(),
        layout: None,
        decoration: TextDecoration {
            underline: style.text_decoration.underline,
            overline: style.text_decoration.overline,
            strikethrough: style.text_decoration.strikethrough,
            color: style.text_decoration_color.unwrap_or(style.color),
            style: match style.text_decoration_style {
                TextDecorationStyle::Double => 1,
                TextDecorationStyle::Dotted => 2,
                TextDecorationStyle::Dashed => 3,
                TextDecorationStyle::Wavy => 4,
                _ => 0,
            },
            thickness: {
                let thickness = resolve(&style.text_decoration_thickness, size);
                if thickness > 0.0 {
                    thickness
                } else {
                    (size / 12.0).max(1.0)
                }
            },
            thickness_source: TextDecoration::thickness_source(style),
            underline_offset: (!style.text_underline_offset.is_auto())
                .then(|| resolve(&style.text_underline_offset, size)),
            underline_position: style.text_underline_position,
            skip_ink: !style.text_decoration_skip_ink.eq_ignore_ascii_case("none"),
        },
    }
}

pub(crate) fn build_form_element(
    node: &WebCore,
    list: &mut DisplayList,
    sx: f32,
    sy: f32,
    root_font_px: f32,
    fonts: Option<*mut cosmic_text::FontSystem>,
    root_style: &ComputedStyle,
) {
    let tag = node.tag.as_str();
    let input_type = crate::html::forms::normalized_input_type(node
        .attributes
        .get("type")
        .map(|s| s.as_str())
        .unwrap_or("text"));

    let is_form = match tag {
        "input" | "textarea" | "select" | "button" | "progress" | "meter" => true,
        _ => false,
    };
    if !is_form {
        return;
    }

    let cr = super::native_control_content_rect(node);
    let font_px = node.style.font_size_px(root_font_px, root_font_px);
    let value_metrics = control_font_metrics(&node.style, root_style, fonts);
    let value = if tag == "select" {
        // The shown text is "the label of an option of which selectedness is
        // set to true" (HTML §15.5.16) — SELECTEDNESS, not the `selected`
        // attribute, which is only the default. Reading the attribute meant a
        // drop-down the user had changed kept painting the author's choice.
        //
        // With nothing selected there is nothing to show, which is the normal
        // resting state of a list box. The old fallback to the first option
        // drew a label for a selection that did not exist.
        crate::html::forms::list_of_options(node)
            .iter()
            .find(|o| o.selectedness)
            .map(|opt| crate::html::forms::option_label(opt))
            .unwrap_or_default()
    } else {
        crate::types::input_value(node)
    };
    let placeholder = node
        .attributes
        .get("placeholder")
        .cloned()
        .unwrap_or_default();
    // What is PAINTED is the live checkedness, not the author's default —
    // otherwise a box the user ticked draws empty, and one they unticked keeps
    // its tick because the markup still says `checked`.
    let checked = node.checkedness;

    let attrs: Vec<(String, String)> = node
        .attributes
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    // A `<select>` carries its option labels and which of them are selected: a
    // list box paints the options itself, and only the element knows them.
    //
    // `selected` is the FIRST selected option, for the single-select highlight;
    // `selected_all` is every one, which is what a `multiple` list box needs
    // and what a single index could never express.
    let (options, selected, selected_all) = if tag == "select" {
        let opts = crate::html::forms::list_of_options(node);
        let labels: Vec<String> = opts
            .iter()
            .map(|o| crate::html::forms::option_label(o))
            .collect();
        let all: Vec<bool> = opts.iter().map(|o| o.selectedness).collect();
        let first = all.iter().position(|s| *s).map(|i| i as i32).unwrap_or(-1);
        (labels, first, all)
    } else {
        (Vec::new(), -1, Vec::new())
    };

    let text_selection = node.style.selection_style.as_ref().and_then(|style| {
        if !crate::types::is_text_input(node) || node.input_cursor == node.input_sel_anchor {
            return None;
        }
        let display_offset = |offset: usize| {
            let prefix: String = value.chars().take(offset).collect();
            if input_type == "password" {
                prefix.chars().count()
            } else {
                apply_text_transform(&prefix, node.style.text_transform)
                    .chars()
                    .count()
            }
        };
        Some(super::display_list::ControlTextSelection {
            range: display_offset(node.input_cursor.min(node.input_sel_anchor))
                ..display_offset(node.input_cursor.max(node.input_sel_anchor)),
            background: style.background_color,
            foreground: style.color,
        })
    });
    list.push(PaintCmd::FormElement {
        progress_animation: None,
        font_synthesis: node.style.font_synthesis(),
        tag: tag.to_string(),
        input_type: input_type.to_string(),
        rect: Rect::new(cr.x - sx, cr.y - sy, cr.w, cr.h),
        node_id: node.node_id,
        attributes: attrs,
        font_size: font_px,
        font_weight: node.style.used_font_weight().value(),
        font_family: node.style.font_family.clone(),
        color: node.style.color,
        text_align: node.style.text_align,
        accent_color: node.style.rare().accent_color,
        direction: node.style.direction,
        text_indent: native_control_text_indent(node, font_px, root_font_px, cr.w, &value_metrics),
        placeholder_color: node
            .style
            .placeholder_style
            .as_ref()
            .map(|s| s.color)
            .unwrap_or_else(|| {
                let mut c = node.style.color;
                c.a = (c.a as f32 * 0.5) as u8;
                c
            }),
        value_typography: Some(Box::new(native_control_typography(
            node,
            &node.style,
            root_font_px,
            root_font_px,
            cr.w,
            &value_metrics,
        ))),
        placeholder_typography: node
            .style
            .placeholder_style
            .as_ref()
            .map(|style| native_control_typography(node, style, font_px, root_font_px, cr.w,
                &control_font_metrics(style, root_style, fonts))),
        file_button_typography: (tag == "input" && input_type == "file").then(|| {
            let style = node.style.file_selector_button_style.as_deref().unwrap_or(&node.style);
            Box::new(native_control_typography(node, style, font_px, root_font_px, cr.w,
                &control_font_metrics(style, root_style, fonts)))
        }),
        file_button_color: node
            .style
            .file_selector_button_style
            .as_ref()
            .map(|s| s.color)
            .unwrap_or(node.style.color),
        file_button_background: node
            .style
            .file_selector_button_style
            .as_ref()
            .map(|s| s.background_color)
            .unwrap_or(Color::TRANSPARENT),
        file_button_font_size: node
            .style
            .file_selector_button_style
            .as_ref()
            .map(|s| s.font_size_px(font_px, font_px))
            .unwrap_or(font_px),
        file_button_font_weight: node
            .style
            .file_selector_button_style
            .as_ref()
            .map(|s| s.used_font_weight().value())
            .unwrap_or_else(|| node.style.used_font_weight().value()),
        file_button_font_family: node
            .style
            .file_selector_button_style
            .as_ref()
            .map(|s| s.font_family.clone())
            .unwrap_or_else(|| node.style.font_family.clone()),
        file_button_font_synthesis: node.style.file_selector_button_style.as_deref().unwrap_or(&node.style).font_synthesis(),
        file_button_font_features: node.style.file_selector_button_style.as_deref()
            .unwrap_or(&node.style).shaping_font_features(),
        checked,
        value,
        placeholder,
        input_cursor: node.input_cursor,
        text_selection,
        appearance_none: node.style.appearance == "none",
        slider_orientation: node.style.rare().slider_orientation,
        vertical: !matches!(
            node.style.writing_mode,
            crate::types::WritingMode::HorizontalTB
        ),
        options,
        selected,
        selected_all,
        content_scroll: (node.layout.scroll_left, node.layout.scroll_top),
    });
}

// ═══════════════════════════════════════════════════════════════════════════════
// Helpers
// ═══════════════════════════════════════════════════════════════════════════════

fn build_laid_out_text_node(
    node: &WebCore,
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
    sx: f32,
    sy: f32,
    paint_clip: Rect,
) {
    if !node.layout.line_cache.is_empty() {
        build_inline_text(node, &node.style, list, ctx, sx, sy, paint_clip);
        return;
    }

    let text = if matches!(
        node.style.white_space,
        WhiteSpace::Normal | WhiteSpace::Nowrap
    ) {
        node.text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        node.text.clone()
    };
    if text.trim().is_empty() {
        return;
    }

    let font_px = node
        .style
        .font_size_px(
            ctx.transform_ctx.root_font_px,
            ctx.transform_ctx.root_font_px,
        )
        .max(0.0);
    let line_h = node
        .style
        .line_height
        .resolve(font_px, 0.0, ctx.transform_ctx.root_font_px)
        .max(font_px * 1.2);
    let y = node.layout.content_rect.y - sy;
    if y + line_h < paint_clip.y || y > paint_clip.bottom() {
        return;
    }
    emit_text(
        list,
        node.layout.content_rect.x - sx,
        y,
        &apply_text_transform(&text, node.style.text_transform),
        &node.style,
        font_px,
        line_h,
        ctx.transform_ctx,
    );
}

fn emit_generated_pseudo_content(
    list: &mut DisplayList,
    node: &WebCore,
    text: &str,
    style: &ComputedStyle,
    sx: f32,
    sy: f32,
    context: TransformCtx,
) {
    emit_generated_pseudo_content_offset(list, node, text, style, sx, sy, 0.0, context);
}

fn emit_generated_pseudo_content_offset(
    list: &mut DisplayList,
    node: &WebCore,
    text: &str,
    style: &ComputedStyle,
    sx: f32,
    sy: f32,
    offset_x: f32,
    context: TransformCtx,
) {
    let root_font_px = context.root_font_px;
    if text.is_empty() || !style.visibility
        || !crate::layout::inline_layout::generated_inline_content_in_flow(style)
    {
        return;
    }
    let font_px = style
        .font_size_px(
            node.style.font_size_px(root_font_px, root_font_px),
            root_font_px,
        )
        .max(0.0);
    let line_h = style
        .line_height
        .resolve_vp(font_px, 0.0, root_font_px, context.viewport_w, context.viewport_h)
        .max(font_px * 1.2);
    let mut x = node.layout.content_rect.x - sx + offset_x;
    let text_w = text.chars().count() as f32 * font_px * 0.55;
    match style.text_align {
        TextAlign::Center => {
            x += ((node.layout.content_rect.w - text_w) * 0.5).max(0.0);
        }
        TextAlign::Right | TextAlign::End if !matches!(style.direction, Direction::RTL) => {
            x += (node.layout.content_rect.w - text_w).max(0.0);
        }
        TextAlign::Left | TextAlign::Start if matches!(style.direction, Direction::RTL) => {
            x += (node.layout.content_rect.w - text_w).max(0.0);
        }
        _ => {}
    }
    let y = node.layout.content_rect.y - sy + (node.layout.content_rect.h - line_h) * 0.5;
    emit_text(list, x, y, text, style, font_px, line_h, context);
}

fn emit_text(
    list: &mut DisplayList,
    x: f32,
    y: f32,
    text: &str,
    style: &ComputedStyle,
    font_px: f32,
    line_h: f32,
    context: TransformCtx,
) {
    let root_font_px = context.root_font_px;
    if text.is_empty() {
        return;
    }
    let fp = font_px.max(0.0);
    let lh = if line_h > 0.0 { line_h } else { fp * 1.2 };
    let letter_sp = style.letter_spacing.resolve_vp(fp, 0.0, root_font_px, context.viewport_w, context.viewport_h);
    let word_sp = style.word_spacing.resolve_vp(fp, 0.0, root_font_px, context.viewport_w, context.viewport_h);
    let deco_t = style
        .text_decoration_thickness
        .resolve_vp(fp, fp, root_font_px, context.viewport_w, context.viewport_h);
    let underline_offset = TextDecoration::resolve_underline_offset(
        &style.text_underline_offset, fp, context,
    );
    push_styled_text(list, PaintCmd::Text {
        font_synthesis: style.font_synthesis(),
        font_features: style.shaping_font_features(),
        selection: None,
        x,
        y,
        text: text.to_string(),
        font_family: style.font_family.clone(),
        font_size: fp,
        font_weight: style.used_font_weight().value(),
        font_style: match style.font_style {
            FontStyle::Italic => 1,
            FontStyle::Oblique => 2,
            _ => 0,
        },
        font_stretch: style.font_stretch,
        line_height: lh,
        color: style.color,
        decoration: TextDecoration {
            underline: style.text_decoration.underline,
            overline: style.text_decoration.overline,
            strikethrough: style.text_decoration.strikethrough,
            color: style.text_decoration_color.unwrap_or(style.color),
            style: match style.text_decoration_style {
                TextDecorationStyle::Double => 1,
                TextDecorationStyle::Dotted => 2,
                TextDecorationStyle::Dashed => 3,
                TextDecorationStyle::Wavy => 4,
                _ => 0,
            },
            thickness: if deco_t > 0.0 { deco_t } else { 1.0 },
            thickness_source: TextDecoration::thickness_source(style),
            underline_offset,
            underline_position: style.text_underline_position,
            skip_ink: !style.text_decoration_skip_ink.eq_ignore_ascii_case("none"),
        },
        letter_spacing: letter_sp,
        word_spacing: word_sp,
        small_caps: style.small_caps,
    }, style, context);
}

fn clip_path_rect(
    style: &ComputedStyle,
    border_rect: Rect,
    box_radii: ([f32; 4], [f32; 4]),
    scroll_x: f32,
    scroll_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> Option<(Rect, [f32; 4], [f32; 4])> {
    match style.clip_path.kind {
        ClipPathKind::Box => Some((
            Rect::new(
                border_rect.x - scroll_x,
                border_rect.y - scroll_y,
                border_rect.w,
                border_rect.h,
            ),
            box_radii.0,
            box_radii.1,
        )),
        ClipPathKind::Inset => {
            let rect = style
                .clip_path
                .inset_rect(border_rect, font_px, root_font_px);
            let (radius, radius_y) =
                style
                    .clip_path
                    .inset_round_radii(style, rect, font_px, root_font_px);
            Some((
                Rect::new(rect.x - scroll_x, rect.y - scroll_y, rect.w, rect.h),
                radius,
                radius_y,
            ))
        }
        ClipPathKind::Circle => {
            let rect = style
                .clip_path
                .circle_rect(border_rect, font_px, root_font_px);
            let r = rect.w * 0.5;
            Some((
                Rect::new(rect.x - scroll_x, rect.y - scroll_y, rect.w, rect.h),
                [r; 4],
                [r; 4],
            ))
        }
        ClipPathKind::Ellipse => {
            let rect = style
                .clip_path
                .ellipse_rect(border_rect, font_px, root_font_px);
            let rx = rect.w * 0.5;
            let ry = rect.h * 0.5;
            Some((
                Rect::new(rect.x - scroll_x, rect.y - scroll_y, rect.w, rect.h),
                [rx; 4],
                [ry; 4],
            ))
        }
        _ => None,
    }
}

fn clip_path_svg(
    style: &ComputedStyle,
    reference: Rect,
    scroll_x: f32,
    scroll_y: f32,
) -> Option<(
    std::sync::Arc<tiny_skia::Path>,
    tiny_skia::FillRule,
    (f32, f32),
)> {
    if style.clip_path.kind != ClipPathKind::Path {
        return None;
    }
    let (path, rule) = style.rare.as_ref()?.clip_path_data.as_ref()?;
    Some((
        path.clone(),
        *rule,
        (reference.x - scroll_x, reference.y - scroll_y),
    ))
}

fn clip_path_polygon_points(
    style: &ComputedStyle,
    border_rect: Rect,
    scroll_x: f32,
    scroll_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> Option<Vec<(f32, f32)>> {
    if style.clip_path.kind != ClipPathKind::Polygon {
        return None;
    }
    Some(
        style
            .clip_path
            .polygon_outline(border_rect, font_px, root_font_px)
            .into_iter()
            .map(|(x, y)| (x - scroll_x, y - scroll_y))
            .collect(),
    )
}

/// An `<option>`'s label — HTML §4.11.3.5: "the value of the option element's
/// `label` attribute, if there is one, or else the option element's DESCENDANT
/// TEXT CONTENT, with ASCII whitespace stripped and collapsed."
///
/// The descendant part is what was missing: this collected the option's DIRECT
/// `#text` children only, so a label wrapped in any element — which is what a
/// framework that nests a text widget produces — rendered as an empty entry.
/// The wrapper is invalid markup on the author's side and a browser still shows
/// the word, because the label is defined over descendants.
pub(crate) fn option_label(opt: &WebCore) -> String {
    if let Some(label) = opt.attributes.get("label") {
        return label.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let mut text = String::new();
    descendant_text(opt, &mut text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every text node under `node`, in tree order — DOM's "descendant text
/// content". Unlike `collect_flat_text` this does NOT filter by `display`: the
/// label of an option is defined over the tree, not over what is rendered.
fn descendant_text(node: &WebCore, out: &mut String) {
    if node.tag == "#text" {
        out.push_str(&node.text);
    }
    for child in &node.children {
        descendant_text(child, out);
    }
}

fn floor_cb(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn bstyle(s: crate::types::BorderStyle) -> u8 {
    use crate::types::BorderStyle::*;
    match s {
        None => 0,
        Solid => 1,
        Dashed => 2,
        Dotted => 3,
        Double => 4,
        Groove => 5,
        Ridge => 6,
        Inset => 7,
        Outset => 8,
        _ => 0,
    }
}

fn clamp_sticky_axis(coordinate: f32, natural: f32, start: f32, end: f32, extent: f32) -> f32 {
    if coordinate > natural {
        coordinate.min(end - extent).max(natural)
    } else if coordinate < natural {
        coordinate.max(start).min(natural)
    } else {
        natural
    }
}

fn border_image_slices(value: &str, image_w: f32, image_h: f32) -> [f32; 4] {
    let mut vals = Vec::new();
    for part in crate::css::property_defs::split_top_level_whitespace(value) {
        if part.eq_ignore_ascii_case("fill") {
            continue;
        }
        match crate::css::property_defs::parse_border_image_slice_value(part) {
            Some(crate::css::property_defs::BorderImageSliceValue::Percent(percent)) => {
                vals.push((image_h * percent / 100.0, image_w * percent / 100.0));
            }
            Some(crate::css::property_defs::BorderImageSliceValue::Number(number)) => {
                vals.push((number, number));
            }
            None => {}
        }
    }
    let pick = |idx: usize| vals.get(idx).copied();
    let top = pick(0).unwrap_or((image_h, image_w)).0;
    let right = pick(1).or_else(|| pick(0)).unwrap_or((image_h, image_w)).1;
    let bottom = pick(2).or_else(|| pick(0)).unwrap_or((image_h, image_w)).0;
    let left = pick(3)
        .or_else(|| pick(1))
        .or_else(|| pick(0))
        .unwrap_or((image_h, image_w))
        .1;
    [
        top.clamp(0.0, image_h),
        right.clamp(0.0, image_w),
        bottom.clamp(0.0, image_h),
        left.clamp(0.0, image_w),
    ]
}

fn border_image_repeat_modes(value: &str) -> (u8, u8) {
    fn mode(token: &str) -> u8 {
        match token.to_ascii_lowercase().as_str() {
            "repeat" => 1,
            "space" => 2,
            "round" => 3,
            _ => 0,
        }
    }

    let tokens = crate::css::property_defs::split_top_level_whitespace(value);
    let horizontal = tokens.first().copied().map(mode).unwrap_or(0);
    let vertical = tokens.get(1).copied().map(mode).unwrap_or(horizontal);
    (horizontal, vertical)
}

fn border_image_side_values(
    value: &str,
    border_widths: [f32; 4],
    rect: Rect,
    context: TransformCtx,
    width_value: bool,
    axes: crate::types::ViewportAxes,
    natural_slices: Option<[f32; 4]>,
) -> [f32; 4] {
    let tokens = crate::css::property_defs::split_top_level_whitespace(value);
    if tokens.is_empty() {
        return if width_value { border_widths } else { [0.0; 4] };
    }
    // Parse each authored component once; CSS side expansion shares the value.
    let mut parsed = std::array::from_fn::<_, 4, _>(|_| None);
    for (index, token) in tokens.iter().take(4).enumerate() {
        parsed[index] = crate::css::property_defs::parse_border_image_side_value(token, width_value);
    }
    let refs = [rect.h, rect.w, rect.h, rect.w];
    let resolve_side = |side: usize| -> f32 {
        use crate::css::property_defs::BorderImageSideValue;
        let index = match (tokens.len(), side) {
            (1, _) | (2, 2) => 0,
            (2 | 3, 3) => 1,
            _ => side,
        };
        match parsed[index].as_ref() {
            Some(BorderImageSideValue::Auto) => {
                natural_slices
                    .map(|slices| slices[side])
                    .unwrap_or(border_widths[side])
            }
            Some(BorderImageSideValue::Number(multiplier)) =>
                (border_widths[side] * multiplier).max(0.0),
            Some(BorderImageSideValue::Length(length)) =>
                length.resolve_vp_in(context.font_px, refs[side], context.root_font_px,
                    context.viewport_w, context.viewport_h, axes).max(0.0),
            None => if width_value { border_widths[side] } else { 0.0 },
        }
    };
    [
        resolve_side(0),
        resolve_side(1),
        resolve_side(2),
        resolve_side(3),
    ]
}

#[cfg(test)]
thread_local! {
    static SELECTION_OFFSET_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod float_selection_paint_tests {
    use super::*;

    #[test]
    fn recording_font_resource_snapshot_scans_once_and_preserves_commands() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let html = format!("<style>body{{margin:0;font-family:'Rune Cache Fixture'}}\
            p{{width:70px;margin:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}</style>{}",
            "<p>Long repeated clipped text</p>".repeat(48));
        let doc = renderer.load_html_vp(&html, 400.0, 1200.0);
        let record = |fonts: &mut cosmic_text::FontSystem| {
            build_display_list_viewport_with_selection(&doc.root,
                400.0, 1200.0, 0.0, 0.0, 0.0, 1200.0, 0, 0,
                &std::collections::HashSet::new(), "", Some(fonts as *mut _), &[])
        };
        for replace_fonts in [false, true] {
            if replace_fonts {
                renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
            }
            let before = crate::layout::inline_layout::inline_resource_scans_for_test();
            let optimized = record(&mut renderer.font_system);
            assert_eq!(crate::layout::inline_layout::inline_resource_scans_for_test() - before, 1);
            struct Restore(bool);
            impl Drop for Restore {
                fn drop(&mut self) { RECORDING_FONT_BASELINE.with(|flag| flag.set(self.0)); }
            }
            let before = crate::layout::inline_layout::inline_resource_scans_for_test();
            let restore = Restore(RECORDING_FONT_BASELINE.with(|flag| flag.replace(true)));
            let original = record(&mut renderer.font_system);
            drop(restore);
            assert!(crate::layout::inline_layout::inline_resource_scans_for_test() - before > 16,
                "fixture must exercise repeated resource validation");
            assert_eq!(optimized.commands, original.commands);
            assert_eq!(optimized.fixed_commands, original.fixed_commands);
        }
    }

    #[test]
    fn unselected_recording_skips_selection_offset_scans_without_changing_commands() {
        let mut renderer = crate::Renderer::new();
        let mut html = String::from("<!doctype html><style>body{margin:0}#pane{height:100px;overflow:auto}p{margin:0}</style><div id=pane>");
        for _ in 0..64 {
            html.push_str("<div>before<span>inline</span><p>block</p>after</div>");
        }
        html.push_str("</div>");
        let mut doc = renderer.load_html_vp(&html, 400.0, 300.0);
        let id = doc.get_element_by_id("pane").unwrap();
        for scroll in [0.0, 40.0, 80.0, 0.0] {
            doc.get_box_by_id_mut(id).unwrap().layout.scroll_top = scroll;
            let record = |selection: &[(u32, usize, usize)]| {
                build_display_list_viewport_with_selection(&doc.root,
                    400.0, 300.0, 0.0, 0.0, 0.0, 300.0, 0, 0,
                    &std::collections::HashSet::new(), "", None, selection)
            };
            SELECTION_OFFSET_SCANS.with(|count| count.set(0));
            let unselected = record(&[]);
            assert_eq!(SELECTION_OFFSET_SCANS.with(|count| count.get()), 0);
            let unmatched_selection = record(&[(u32::MAX, 0, 1)]);
            assert!(SELECTION_OFFSET_SCANS.with(|count| count.get()) > 0,
                "fixture must exercise the old anonymous selection scan");
            assert_eq!(unselected.commands, unmatched_selection.commands,
                "selection-free recording must preserve every paint command at scroll={scroll}");
        }
    }

    #[test]
    fn prepainted_nested_float_retains_its_text_selection_owner() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(r#"<!doctype html><style>
            body{margin:0;font:16px/24px monospace}
            #row{width:300px;display:flow-root}
            #float{float:left;width:100px;height:100px;background:lightblue}
            </style><div id=row><span><span id=float>FX</span></span>
            <span>following text</span></div>"#, 400.0, 300.0);
        let float = doc.get_node(doc.get_element_by_id("float").unwrap()).unwrap();
        let list = build_display_list_viewport_with_selection(&doc.root,
            400.0, 300.0, 0.0, 0.0, 0.0, 300.0, 0, 0,
            &std::collections::HashSet::new(), "", None, &[(float.node_id, 0, 2)]);
        let selected: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, selection, .. } if text == "FX" => Some(selection),
            _ => None,
        }).collect();
        assert_eq!(selected.len(), 1, "nested float text painted more than once");
        assert!(selected[0].as_ref().is_some_and(|selection| !selection.rects.is_empty()),
            "float selection must not inherit the containing line's owner");
    }
}

#[cfg(test)]
mod border_image_math_tests {
    use super::*;

    #[test]
    fn border_image_logical_units_resolve_paint_viewport_and_changed_axes() {
        use crate::types::ViewportAxes;
        let borders = [2.0, 4.0, 6.0, 8.0];
        let area = Rect::new(0.0, 0.0, 200.0, 100.0);
        for (width, height) in [(800.0, 600.0), (1000.0, 400.0), (800.0, 600.0)] {
            let context = TransformCtx { font_px:20.0, root_font_px:16.0,
                viewport_w:width, viewport_h:height };
            for axes in [ViewportAxes::Horizontal, ViewportAxes::Vertical] {
                let (inline, block) = if axes == ViewportAxes::Horizontal { (width, height) } else { (height, width) };
                for (unit, basis) in [("vi", inline), ("vb", block), ("svi", inline),
                    ("svb", block), ("lvi", inline), ("lvb", block), ("dvi", inline), ("dvb", block)] {
                    let source = format!("10{unit}");
                    assert_eq!(border_image_side_values(&source, borders, area, context,
                        true, axes, None), [basis / 10.0; 4]);
                    assert_eq!(border_image_side_values(&source, borders, area, context,
                        false, axes, None), [basis / 10.0; 4]);
                }
                let actual = border_image_side_values("calc(10% + 1vi)", borders, area,
                    context, true, axes, None);
                assert_eq!(actual, [10.0 + inline / 100.0, 20.0 + inline / 100.0,
                    10.0 + inline / 100.0, 20.0 + inline / 100.0]);
                assert_eq!(border_image_side_values("min(1em, 10vi) 1rem", borders, area,
                    context, false, axes, None), [20.0, 16.0, 20.0, 16.0]);
                assert_eq!(border_image_side_values("auto 2", borders, area, context,
                    true, axes, Some([3.0, 4.0, 5.0, 6.0])), [3.0, 8.0, 5.0, 16.0]);
            }
        }
    }

    #[test]
    fn mask_logical_unit_tiles_preserve_inherited_axes_and_warm_resize() {
        fn tile(frame: &mut crate::frame::EngineFrame, bitmap: bool, width: f32, height: f32) -> (Rect, Rect) {
            frame.set_viewport(width, height);
            frame.update_frame();
            if bitmap {
                let node = crate::dom::query_selector_mut(&mut frame.doc.root, "#masked").unwrap();
                assert!(crate::images::set_decoded_mask_image_for_url_on_node(node,
                    crate::images::DecodedImage::Raster(std::sync::Arc::new(vec![255; 4]), 1, 1),
                    "https://example.test/mask.png", "https://example.test/page"));
            }
            let list = build_display_list(&frame.doc.root, width, height);
            list.commands.iter().find_map(|command| match command {
                PaintCmd::PushMask { tile, origin, .. } => Some((*tile, *origin)),
                PaintCmd::PushMaskGroup { layers } => layers.first().map(|layer| (layer.tile, layer.origin)),
                _ => None,
            }).expect("mask tile")
        }
        for bitmap in [false, true] {
            for inherited in [false, true] {
                let source = if bitmap { "url(mask.png)" } else { "linear-gradient(white,white)" };
                let size = if inherited { "inherit" } else { "var(--size)" };
                let position = if inherited { "inherit" } else { "var(--position)" };
                let html = format!("<style>body{{margin:0}}#parent{{writing-mode:horizontal-tb;mask-size:10vi 10vb;mask-position:1vi 1vb;--size:10vi 10vb;--position:1vi 1vb}}#masked{{writing-mode:vertical-rl;width:400px;height:200px;background:red;mask-image:{source};mask-size:{size};mask-position:{position};mask-repeat:no-repeat}}</style><div id=parent><div id=masked></div></div>");
                let document = || crate::html::parse_html_with_base(&html, "https://example.test/page");
                let mut frame = crate::frame::EngineFrame::new(document(), 800.0, 600.0);
                for (width, height) in [(800.0, 600.0), (1000.0, 400.0), (800.0, 600.0)] {
                    let (actual, origin) = tile(&mut frame, bitmap, width, height);
                    let mut cold = crate::frame::EngineFrame::new(document(), width, height);
                    let expected = tile(&mut cold, bitmap, width, height);
                    assert_eq!((actual, origin), expected, "bitmap={bitmap}, inherited={inherited}");
                    let (inline, block) = if inherited { (width, height) } else { (height, width) };
                    for (actual, expected) in [(actual.x - origin.x, inline / 100.0),
                        (actual.y - origin.y, block / 100.0), (actual.w, inline / 10.0), (actual.h, block / 10.0)] {
                        assert!((actual - expected).abs() < 0.0001,
                            "bitmap={bitmap}, inherited={inherited}: {actual} != {expected}");
                    }
                }
            }
        }
    }

    #[test]
    fn responsive_corner_math_uses_the_paint_viewport_and_box_axes() {
        let mut node = WebCore::new("img");
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "border-radius", "clamp(0px, -999900% - 39996px + 999900vw, 50%) / 50%");
        let context = TransformCtx { viewport_w: 1200.0, viewport_h: 800.0,
            ..TransformCtx::default() };
        assert_eq!(resolved_border_radii_for_node(&node, Rect::new(0.0, 0.0, 60.0, 60.0), context),
            ([30.0; 4], [30.0; 4]));
        assert_eq!(resolved_border_radii_for_node(&node, Rect::new(0.0, 0.0, 1196.0, 60.0), context),
            ([0.0; 4], [30.0; 4]));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "border-radius", "min(5vw, 50%) / min(10vh, 50%)");
        assert_eq!(resolved_border_radii_for_node(&node, Rect::new(0.0, 0.0, 200.0, 100.0), context),
            ([60.0; 4], [50.0; 4]));
        let resized = TransformCtx { viewport_w: 400.0, viewport_h: 200.0, ..context };
        assert_eq!(resolved_border_radii_for_node(&node, Rect::new(0.0, 0.0, 200.0, 100.0), resized),
            ([20.0; 4], [20.0; 4]));
    }

    #[test]
    fn streamed_border_image_math_updates_before_html_completion() {
        let mut frame = crate::frame::EngineFrame::empty(320.0, 200.0);
        frame.start_streaming("https://border-image.test/");
        frame.feed_html_chunk(br#"<style>#box{width:40px;height:20px;border:2px solid transparent}</style><div id=box>Text</div>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("box").unwrap();
        frame.feed_html_chunk(br#"<style>#box{border-image-width:calc(2 + 1);border-image-outset:calc(1 + 1)}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "border-image-width"), "3");
        assert_eq!(frame.doc.computed_style_property(id, "border-image-outset"), "2");
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(border_image_side_values(&item.style.border_image_width,
            [2.0; 4], item.layout.border_rect, TransformCtx::default(), true,
            crate::types::ViewportAxes::Horizontal, None), [6.0; 4]);
        frame.feed_html_chunk(br#"<style>#box{border-image-width:calc(2deg);border-image-outset:calc(10px + 5%)}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "border-image-width"), "3");
        assert_eq!(frame.doc.computed_style_property(id, "border-image-outset"), "2");
    }

    #[test]
    fn border_image_math_preserves_side_tokens_and_numeric_dimensions() {
        let borders = [2.0, 4.0, 6.0, 8.0];
        let area = Rect::new(0.0, 0.0, 200.0, 100.0);
        for (value, width, expected) in [
            ("calc(2 + 1)", true, [6.0, 12.0, 18.0, 24.0]),
            ("calc(10px + 2px)", true, [12.0; 4]),
            ("calc(5% + 5%)", true, [10.0, 20.0, 10.0, 20.0]),
            ("calc(3 - 1)", false, [4.0, 8.0, 12.0, 16.0]),
            ("min(1em, 20px)", false, [16.0; 4]),
            ("calc(1 - 3)", false, [0.0; 4]),
        ] {
            assert_eq!(border_image_side_values(value, borders, area,
                TransformCtx { font_px:16.0, root_font_px:20.0, ..TransformCtx::default() },
                width, crate::types::ViewportAxes::Horizontal, None), expected, "{value}");
        }
    }
}

fn blend_mode_to_u8(m: MixBlendMode) -> u8 {
    use MixBlendMode::*;
    match m {
        Normal => 0,
        Multiply => 1,
        Screen => 2,
        Overlay => 3,
        Darken => 4,
        Lighten => 5,
        ColorDodge => 6,
        ColorBurn => 7,
        HardLight => 8,
        SoftLight => 9,
        Difference => 10,
        Exclusion => 11,
        Hue => 12,
        Saturation => 13,
        Color => 14,
        Luminosity => 15,
    }
}

fn background_blend_mode_to_u8(modes: &str) -> u8 {
    match modes.split(',').next().unwrap_or("normal").trim() {
        "multiply" => 1,
        "screen" => 2,
        "overlay" => 3,
        "darken" => 4,
        "lighten" => 5,
        "color-dodge" => 6,
        "color-burn" => 7,
        "hard-light" => 8,
        "soft-light" => 9,
        "difference" => 10,
        "exclusion" => 11,
        "hue" => 12,
        "saturation" => 13,
        "color" => 14,
        "luminosity" => 15,
        _ => 0,
    }
}

/// The 2D affine matrix a `transform` resolves to, as `[a, b, c, d, e, f]`.
///
/// Public because CSSOM asks the same question: `getComputedStyle().transform`
/// serializes exactly this matrix.
pub fn compute_transform_matrix(
    style: &ComputedStyle,
    rect: &Rect,
    ctx: &crate::types::TransformCtx,
) -> [f32; 6] {
    let [a, b, c, d, e, f] = compute_transform_matrix_raw(style, rect.w, rect.h, ctx);
    // css-transforms-1 §transform-rendering: the matrix is applied about the
    // transform origin — translate(origin) · M · translate(-origin).
    let half = crate::types::CssLength::Percent(50.0);
    let (ox_len, oy_len) = match &style.rare().transform_origin {
        Some(origin) => (&origin.x, &origin.y),
        None => (&half, &half),
    };
    let axes = crate::types::ViewportAxes::from(style.writing_mode);
    let ox = rect.x + ox_len.resolve_vp_in(ctx.font_px, rect.w, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h, axes);
    let oy = rect.y + oy_len.resolve_vp_in(ctx.font_px, rect.h, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h, axes);
    [
        a,
        b,
        c,
        d,
        e + ox - (a * ox + c * oy),
        f + oy - (b * ox + d * oy),
    ]
}

/// The transformation matrix M itself, with NO `transform-origin` applied.
///
/// This is what CSSOM serializes for `getComputedStyle().transform`: the origin
/// is a separate property and is not baked into the reported matrix. Painting
/// wants the sandwiched form, which is `compute_transform_matrix`.
///
/// `ref_w`/`ref_h` are the reference box, which percentages in `translate()`
/// resolve against — width for the X component, height for the Y.
pub fn compute_transform_matrix_raw(
    style: &ComputedStyle,
    ref_w: f32,
    ref_h: f32,
    ctx: &crate::types::TransformCtx,
) -> [f32; 6] {
    use crate::types::TransformOp;
    let axes = crate::types::ViewportAxes::from(style.writing_mode);
    let (mut a, mut b, mut c, mut d, mut e, mut f) =
        (1.0f32, 0.0f32, 0.0f32, 1.0f32, 0.0f32, 0.0f32);
    let rx = |l: &crate::types::CssLength| {
        l.resolve_vp_in(
            ctx.font_px,
            ref_w,
            ctx.root_font_px,
            ctx.viewport_w,
            ctx.viewport_h,
            axes,
        )
    };
    let ry = |l: &crate::types::CssLength| {
        l.resolve_vp_in(
            ctx.font_px,
            ref_h,
            ctx.root_font_px,
            ctx.viewport_w,
            ctx.viewport_h,
            axes,
        )
    };
    // ⛔ Each function POST-multiplies the matrix built so far — css-transforms-1
    // §transform-rendering step 3. `translate` used to do `e += tx; f += ty` and
    // `scale` `a *= sx; d *= sy`, both of which ignore the matrix to their left:
    // `rotate(90deg) translateX(100px)` moved the box RIGHT instead of DOWN, and
    // `rotate(45deg) scale(2)` scaled along the un-rotated axes and sheared it.
    for op in style
        .css_translate
        .ops
        .iter()
        .chain(style.css_rotate.ops.iter())
        .chain(style.css_scale.ops.iter())
        .chain(style.css_transform.ops.iter())
    {
        match op {
            TransformOp::Translate(tx, ty) => {
                let (tx, ty) = (rx(tx), ry(ty));
                e += a * tx + c * ty;
                f += b * tx + d * ty;
            }
            TransformOp::TranslateX(tx) => {
                let tx = rx(tx);
                e += a * tx;
                f += b * tx;
            }
            TransformOp::TranslateY(ty) => {
                let ty = ry(ty);
                e += c * ty;
                f += d * ty;
            }
            TransformOp::TranslateZ(_) => {}
            TransformOp::Scale(sx, sy) => {
                a *= sx;
                b *= sx;
                c *= sy;
                d *= sy;
            }
            TransformOp::ScaleX(sx) => {
                a *= sx;
                b *= sx;
            }
            TransformOp::ScaleY(sy) => {
                c *= sy;
                d *= sy;
            }
            TransformOp::Rotate(deg) => {
                let rad = deg * std::f32::consts::PI / 180.0;
                let (cos, sin) = (rad.cos(), rad.sin());
                let (na, nb) = (a * cos + c * sin, b * cos + d * sin);
                let (nc, nd) = (a * -sin + c * cos, b * -sin + d * cos);
                a = na;
                b = nb;
                c = nc;
                d = nd;
            }
            TransformOp::SkewX(deg) => {
                let t = (deg * std::f32::consts::PI / 180.0).tan();
                c += a * t;
                d += b * t;
            }
            TransformOp::SkewY(deg) => {
                let t = (deg * std::f32::consts::PI / 180.0).tan();
                a += c * t;
                b += d * t;
            }
            TransformOp::Matrix(m0, m1, m2, m3, m4, m5) => {
                let (na, nb, nc, nd) = (
                    a * m0 + c * m1,
                    b * m0 + d * m1,
                    a * m2 + c * m3,
                    b * m2 + d * m3,
                );
                let (ne, nf) = (a * m4 + c * m5 + e, b * m4 + d * m5 + f);
                a = na;
                b = nb;
                c = nc;
                d = nd;
                e = ne;
                f = nf;
            }
        }
    }
    [a, b, c, d, e, f]
}

pub(crate) fn apply_text_transform(text: &str, tt: TextTransform) -> String {
    match tt {
        TextTransform::Uppercase => text.to_uppercase(),
        TextTransform::Lowercase => text.to_lowercase(),
        TextTransform::Capitalize => capitalize_words(text),
        TextTransform::FullWidth => text.chars().map(to_full_width_char).collect(),
        TextTransform::FullSizeKana => text.chars().map(to_full_size_kana).collect(),
        TextTransform::MathAuto => to_math_auto(text),
        TextTransform::None => text.to_owned(),
    }
}

pub(crate) fn to_full_size_kana(ch: char) -> char {
    match ch {
        // Hiragana small characters -> full-size
        'ぁ' => 'あ',
        'ぃ' => 'い',
        'ぅ' => 'う',
        'ぇ' => 'え',
        'ぉ' => 'お',
        'っ' => 'つ',
        'ゃ' => 'や',
        'ゅ' => 'ゆ',
        'ょ' => 'よ',
        'ゎ' => 'わ',
        'ゕ' => 'か',
        'ゖ' => 'け',
        // Katakana small characters -> full-size
        'ァ' => 'ア',
        'ィ' => 'イ',
        'ゥ' => 'ウ',
        'ェ' => 'エ',
        'ォ' => 'オ',
        'ッ' => 'ツ',
        'ャ' => 'ヤ',
        'ュ' => 'ユ',
        'ョ' => 'ヨ',
        'ヮ' => 'ワ',
        'ヵ' => 'カ',
        'ヶ' => 'ケ',
        // Katakana phonetic extensions
        'ㇰ' => 'ク',
        'ㇱ' => 'シ',
        'ㇲ' => 'ス',
        'ㇳ' => 'ト',
        'ㇴ' => 'ヌ',
        'ㇵ' => 'ハ',
        'ㇶ' => 'ヒ',
        'ㇷ' => 'フ',
        'ㇸ' => 'ヘ',
        'ㇹ' => 'ホ',
        'ㇺ' => 'ム',
        'ㇻ' => 'ラ',
        'ㇼ' => 'リ',
        'ㇽ' => 'ル',
        'ㇾ' => 'レ',
        'ㇿ' => 'ロ',
        // Halfwidth Katakana small characters
        'ｧ' => 'ｱ',
        'ｨ' => 'ｲ',
        'ｩ' => 'ｳ',
        'ｪ' => 'ｴ',
        'ｫ' => 'ｵ',
        'ｬ' => 'ﾔ',
        'ｭ' => 'ﾕ',
        'ｮ' => 'ﾖ',
        'ｯ' => 'ﾂ',
        _ => ch,
    }
}

pub(crate) fn to_math_auto(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut chars = text.chars().peekable();
    let mut alphabetic_run = Vec::new();

    while let Some(ch) = chars.next() {
        if is_math_letter(ch) {
            alphabetic_run.push(ch);
            if chars
                .peek()
                .map_or(true, |next_ch| !is_math_letter(*next_ch))
            {
                if alphabetic_run.len() == 1 {
                    out.push(to_math_italic(alphabetic_run[0]));
                } else {
                    for r in &alphabetic_run {
                        out.push(*r);
                    }
                }
                alphabetic_run.clear();
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_math_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || ('\u{0391}'..='\u{03A9}').contains(&ch)
        || ('\u{03B1}'..='\u{03C9}').contains(&ch)
        || ch == '∂'
}

fn to_math_italic(ch: char) -> char {
    match ch {
        'a' => '\u{1D44E}',
        'b' => '\u{1D44F}',
        'c' => '\u{1D450}',
        'd' => '\u{1D451}',
        'e' => '\u{1D452}',
        'f' => '\u{1D453}',
        'g' => '\u{1D454}',
        'h' => '\u{210E}', // Planck constant h
        'i' => '\u{1D456}',
        'j' => '\u{1D457}',
        'k' => '\u{1D458}',
        'l' => '\u{1D459}',
        'm' => '\u{1D45A}',
        'n' => '\u{1D45B}',
        'o' => '\u{1D45C}',
        'p' => '\u{1D45D}',
        'q' => '\u{1D45E}',
        'r' => '\u{1D45F}',
        's' => '\u{1D460}',
        't' => '\u{1D461}',
        'u' => '\u{1D462}',
        'v' => '\u{1D463}',
        'w' => '\u{1D464}',
        'x' => '\u{1D465}',
        'y' => '\u{1D466}',
        'z' => '\u{1D467}',
        'A'..='Z' => char::from_u32(ch as u32 - 'A' as u32 + 0x1D434).unwrap_or(ch),
        'α'..='ω' => char::from_u32(ch as u32 - 0x03B1 + 0x1D6C2).unwrap_or(ch),
        '∂' => '\u{1D6DB}',
        'Α'..='Ω' => char::from_u32(ch as u32 - 0x0391 + 0x1D6A8).unwrap_or(ch),
        _ => ch,
    }
}

fn to_full_width_char(ch: char) -> char {
    match ch {
        ' ' => char::from_u32(0x3000).unwrap_or(ch),
        '!'..='~' => char::from_u32(ch as u32 - 0x21 + 0xff01).unwrap_or(ch),
        _ => ch,
    }
}

fn emit_text_emphasis_marks(
    list: &mut DisplayList,
    x: f32,
    y: f32,
    text: &str,
    style: &ComputedStyle,
    font_px: f32,
    line_h: f32,
    fallback_color: Color,
    letter_spacing: f32,
    word_spacing: f32,
) {
    if font_px <= 0.0 {
        return;
    }
    let Some(mark) = text_emphasis_mark(&style.text_emphasis_style) else {
        return;
    };
    let mark_count = text.chars().filter(|ch| !ch.is_whitespace()).count();
    if mark_count == 0 {
        return;
    }

    let mark_text = mark.repeat(mark_count);
    let mark_font_px = (font_px * 0.5).max(1.0);
    let mark_y = if style
        .text_emphasis_position
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("under"))
    {
        y + line_h * 0.55
    } else {
        y - font_px * 0.45
    };
    let color = style.text_emphasis_color.unwrap_or(fallback_color);

    list.push(PaintCmd::Text {
        font_synthesis: style.font_synthesis(),
        font_features: style.shaping_font_features(),
        selection: None,
        x,
        y: mark_y,
        text: mark_text,
        font_family: style.font_family.clone(),
        font_size: mark_font_px,
        font_weight: style.used_font_weight().value(),
        font_style: match style.font_style {
            FontStyle::Italic => 1,
            FontStyle::Oblique => 2,
            _ => 0,
        },
        font_stretch: style.font_stretch,
        line_height: mark_font_px,
        color,
        decoration: TextDecoration {
            underline: false,
            thickness_source: Default::default(),
            overline: false,
            strikethrough: false,
            color,
            style: 0,
            thickness: 1.0,
            underline_offset: None,
            underline_position: style.text_underline_position,
            skip_ink: true,
        },
        letter_spacing,
        word_spacing,
        small_caps: false,
    });
}

fn text_emphasis_mark(style: &str) -> Option<String> {
    let value = style.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Some(custom) = quoted_text(value) {
        return if custom.is_empty() {
            None
        } else {
            Some(custom.to_string())
        };
    }

    let open = value
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("open"));
    let mark = if value
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("sesame"))
    {
        if open { 0xfe46 } else { 0xfe45 }
    } else if value
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("double-circle"))
    {
        0x25ce
    } else if value
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("triangle"))
    {
        if open { 0x25b3 } else { 0x25b2 }
    } else if value
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("circle"))
    {
        if open { 0x25cb } else { 0x25cf }
    } else if open {
        0x25e6
    } else {
        0x2022
    };
    Some(char::from_u32(mark).unwrap_or('*').to_string())
}

fn quoted_text(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        Some(&value[1..value.len() - 1])
    } else {
        None
    }
}

fn collapses_spaces_for_paint(white_space: WhiteSpace) -> bool {
    matches!(
        white_space,
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
    )
}

fn should_insert_missing_inline_gap(text: &str) -> bool {
    let Some(ch) = text.chars().find(|ch| !ch.is_whitespace()) else {
        return false;
    };
    !matches!(
        ch,
        ',' | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | ')'
            | ']'
            | '}'
            | '›'
            | '»'
            | '、'
            | '。'
            | '，'
            | '؟'
            | '؛'
    )
}

fn vertical_align_y_shift(vertical_align: &crate::types::VerticalAlign, font_px: f32) -> f32 {
    let shift =
        crate::layout::inline_layout::vertical_align_shift(vertical_align, font_px, font_px);
    match vertical_align {
        crate::types::VerticalAlign::Super => -shift,
        crate::types::VerticalAlign::Sub => shift,
        crate::types::VerticalAlign::TextTop | crate::types::VerticalAlign::TextBottom => -shift,
        crate::types::VerticalAlign::Length(_) => -shift,
        _ => 0.0,
    }
}

fn capitalize_words(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut prev_space = true;
    for c in text.chars() {
        if prev_space && c.is_alphabetic() {
            for uc in c.to_uppercase() {
                result.push(uc);
            }
        } else {
            result.push(c);
        }
        prev_space = c.is_whitespace();
    }
    result
}


fn build_positioned_box(node: &WebCore, list: &mut DisplayList, ctx: &BuildContext<'_>) {
    if !node.is_viewport_fixed() {
        build_for_box_inner(node, list, ctx, true);
        return;
    }
    let viewport_w = ctx.transform_ctx.viewport_w;
    let viewport_h = ctx.transform_ctx.viewport_h;
    let fixed_ctx = BuildContext {
        scroll_x: 0.0,
        scroll_y: 0.0,
        sticky_scroll_x: 0.0,
        sticky_scroll_y: 0.0,
        sticky_scroll_container: None,
        sticky_containing_block: None,
        clip: Rect::new(0.0, 0.0, viewport_w, viewport_h),
        paint_clip: Rect::new(0.0, 0.0, viewport_w, viewport_h),
        suppress_deferred_z_descendants: ctx.suppress_deferred_z_descendants,
        ..*ctx
    };
    let start = list.commands.len();
    list.push(PaintCmd::BeginFixedPosition);
    build_for_box_inner(node, list, &fixed_ctx, true);
    if sticky_subtree_has_paint(&list.commands[start + 1..]) {
        list.push(PaintCmd::EndFixedPosition);
    } else {
        list.commands.truncate(start);
    }
}

fn preserves_constant_depth_planes(node: &WebCore) -> bool {
    let style = &node.style;
    let rare = style.rare();
    style.transform_style_3d == "preserve-3d"
        && crate::css::transform_parse::transform_list_has_constant_depth(&style.transform)
        && style.opacity == 1.0 && !style.isolation
        && style.mix_blend_mode == MixBlendMode::Normal
        && style.overflow_x == Overflow::Visible && style.overflow_y == Overflow::Visible
        && style.clip_rect.is_none() && style.clip_path.kind == ClipPathKind::None
        && style.css_filter.ops.is_empty()
        && (rare.filter.is_empty() || rare.filter == "none")
        && (rare.backdrop_filter.is_empty() || rare.backdrop_filter == "none")
        && !node.has_paint_containment()
        && rare.mask_image_url.is_empty() && rare.mask_image_set_source.is_none()
        && rare.mask_gradient.is_none()
        && rare.additional_mask_images.iter().all(|mask| mask.url.is_empty()
            && mask.image_set_source.is_none() && mask.gradient.is_none())
}

fn constant_plane_depth(node: &WebCore, ctx: &TransformCtx) -> Option<f32> {
    if !crate::css::transform_parse::transform_list_has_constant_depth(&node.style.transform) {
        return None;
    }
    let font = node.style.font_size_px(ctx.root_font_px, ctx.root_font_px);
    let mut depth = 0.0;
    for op in node.style.css_translate.ops.iter().chain(node.style.css_transform.ops.iter()) {
        if let crate::types::TransformOp::TranslateZ(length) = op {
            depth += length.resolve_vp_in(font, 0.0, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h,
                crate::types::ViewportAxes::from(node.style.writing_mode));
        }
    }
    depth.is_finite().then_some(depth)
}

#[cfg(test)]
thread_local! {
    static STACKING_DISPLAY_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[inline]
fn stacking_used_display(node: &WebCore) -> Display {
    #[cfg(test)]
    STACKING_DISPLAY_RESOLUTIONS.with(|count| count.set(count.get() + 1));
    node.used_display()
}

fn positioned_stacking_style(node: &WebCore) -> bool {
    (node.style.is_flex_or_grid_item && !node.style.z_index_is_auto) || matches!(
        node.style.position,
        Position::Fixed | Position::Absolute | Position::Relative | Position::Sticky
    )
}

fn box_creates_stacking_context(node: &WebCore, positioned: bool) -> bool {
    let eff_style = &node.style;
    (positioned && !eff_style.z_index_is_auto)
        || preserves_constant_depth_planes(node)
        || eff_style.opacity < 1.0
        || (node.transform_applies() && eff_style.has_transform())
        || node.will_change_creates_stacking_context(eff_style)
        || !eff_style.css_filter.ops.is_empty()
        || !eff_style.rare().backdrop_filter.is_empty()
        || eff_style.isolation
        || blend_mode_to_u8(eff_style.mix_blend_mode) != 0
        || matches!(eff_style.position, Position::Fixed | Position::Sticky)
        || node.has_layout_containment()
        || node.has_paint_containment()
}

fn creates_stacking_context(node: &WebCore) -> bool {
    !matches!(stacking_used_display(node), Display::None | Display::Contents)
        && box_creates_stacking_context(node, positioned_stacking_style(node))
}

pub(crate) fn is_explicit_z_positioned(node: &WebCore) -> bool {
    !matches!(stacking_used_display(node), Display::None | Display::Contents)
        && positioned_stacking_style(node)
}

pub(crate) fn is_stacking_order_candidate(node: &WebCore) -> bool {
    if matches!(stacking_used_display(node), Display::None | Display::Contents) { return false; }
    let positioned = positioned_stacking_style(node);
    positioned || box_creates_stacking_context(node, positioned)
}

pub(crate) fn stacking_order_level(node: &WebCore) -> i32 {
    // A static transform/opacity/filter context participates at level zero.
    // Its z-index only applies if positioned or a flex/grid item.
    if is_explicit_z_positioned(node) && !node.style.z_index_is_auto {
        node.style.z_index
    } else { 0 }
}

#[cfg(test)]
mod stacking_classification_reuse_tests {
    use super::*;

    fn old_positioned(node: &WebCore) -> bool {
        !matches!(stacking_used_display(node), Display::None | Display::Contents)
            && positioned_stacking_style(node)
    }

    fn old_context(node: &WebCore) -> bool {
        !matches!(stacking_used_display(node), Display::None | Display::Contents)
            && box_creates_stacking_context(node, old_positioned(node))
    }

    fn old_candidate(node: &WebCore) -> bool {
        !matches!(stacking_used_display(node), Display::None | Display::Contents)
            && (old_positioned(node) || old_context(node))
    }

    #[test]
    fn stacking_classification_reuse_keeps_hidden_replaced_and_context_semantics() {
        for display in [Display::None, Display::Contents, Display::Block, Display::Inline,
            Display::InlineBlock, Display::Flex, Display::Grid, Display::TableRow,
            Display::TableCell, Display::TableColumn] {
            for position in [Position::Static, Position::Relative, Position::Absolute,
                Position::Fixed, Position::Sticky] {
                for auto in [false, true] {
                    for effect in 0..9 {
                        for hidden in [false, true] {
                            for replaced in [false, true] {
                                let mut node = WebCore::new("div");
                                node.node_id = 1;
                                node.layout.disclosure_content_skipped = hidden;
                                let style = std::sync::Arc::make_mut(&mut node.style);
                                style.display = display;
                                style.position = position;
                                style.z_index_is_auto = auto;
                                match effect {
                                    1 => style.opacity = 0.5,
                                    2 => crate::css::apply_property(style, "transform", "translateX(5px)"),
                                    3 => style.is_flex_or_grid_item = true,
                                    4 => style.isolation = true,
                                    5 => style.contain_paint = true,
                                    6 => style.will_change_transform = true,
                                    7 => crate::css::apply_property(style, "filter", "blur(2px)"),
                                    8 => crate::css::apply_property(style, "transform-style", "preserve-3d"),
                                    _ => {}
                                }
                                if replaced { crate::css::apply_property(style, "content", "url(example.png)"); }
                                assert_eq!(is_explicit_z_positioned(&node), old_positioned(&node));
                                assert_eq!(creates_stacking_context(&node), old_context(&node));
                                assert_eq!(is_stacking_order_candidate(&node), old_candidate(&node),
                                    "{display:?} {position:?} auto={auto} effect={effect} hidden={hidden} replaced={replaced}");
                                let context = creates_stacking_context(&node);
                                let candidate = is_stacking_order_candidate(&node);
                                assert!(!context || candidate, "index simplification requires context => candidate");
                                for pseudo_boundary in [false, true] {
                                    for descendants in [false, true] {
                                        let visible = node.used_display() != Display::None;
                                        let old = visible && (candidate
                                            || (!context && !pseudo_boundary && descendants));
                                        let new = visible && (candidate || (!pseudo_boundary && descendants));
                                        assert_eq!(new, old);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn stacking_classification_reuse_resolves_static_display_once_instead_of_four() {
        let mut node = WebCore::new("div");
        node.node_id = 1;
        std::sync::Arc::make_mut(&mut node.style).display = Display::Block;
        STACKING_DISPLAY_RESOLUTIONS.with(|count| count.set(0));
        let expected = old_candidate(&node);
        assert_eq!(STACKING_DISPLAY_RESOLUTIONS.with(std::cell::Cell::get), 4);
        STACKING_DISPLAY_RESOLUTIONS.with(|count| count.set(0));
        assert_eq!(is_stacking_order_candidate(&node), expected);
        assert_eq!(STACKING_DISPLAY_RESOLUTIONS.with(std::cell::Cell::get), 1);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct StickyGeometryContext {
    sx: f32,
    sy: f32,
    scrollport: Rect,
    containing_block: Option<Rect>,
    root_font_px: f32,
    viewport_body: Option<u32>,
    viewport_root: u32,
}

impl StickyGeometryContext {
    pub(crate) fn for_viewport_fixed(mut self, viewport_w: f32, viewport_h: f32) -> Self {
        self.sx = 0.0;
        self.sy = 0.0;
        self.scrollport = Rect::new(0.0, 0.0, viewport_w, viewport_h);
        self.containing_block = None;
        self
    }

    pub(crate) fn new(doc: &crate::types::Document) -> Self {
        Self {
            sx: 0.0,
            sy: 0.0,
            scrollport: Rect::new(doc.scroll_x, doc.scroll_y, doc.viewport_w, doc.viewport_h),
            containing_block: None,
            root_font_px: doc.root_font_px(),
            viewport_body: crate::types::Document::viewport_overflow_body(&doc.root),
            viewport_root: doc.root.node_id,
        }
    }

    // Advance root-to-leaf using the same clamp as display-list painting.
    pub(crate) fn enter(&mut self, node: &WebCore) -> (f32, f32) {
        let pr = node.layout.padding_rect;
        let offset = if node.style.position == Position::Sticky {
            let (x, y) = sticky_paint_position(
                node,
                self.sx,
                self.sy,
                self.scrollport,
                self.containing_block,
                self.root_font_px,
            );
            let offset = (x - (pr.x - self.sx), y - (pr.y - self.sy));
            self.sx = pr.x - x;
            self.sy = pr.y - y;
            offset
        } else {
            (0.0, 0.0)
        };
        if self.viewport_root != node.node_id && self.viewport_body != Some(node.node_id)
            && is_scroll_container(node, &node.style) {
            self.scrollport = Rect::new(pr.x - self.sx, pr.y - self.sy, pr.w, pr.h);
        }
        self.containing_block = sticky_containing_block_for_children(node, self.containing_block);
        self.sx += node.layout.scroll_left;
        self.sy += node.layout.scroll_top;
        offset
    }
}

pub(crate) fn sticky_input_offsets(
    doc: &crate::types::Document,
) -> std::collections::HashMap<u32, (f32, f32)> {
    fn visit(
        node: &WebCore,
        mut context: StickyGeometryContext,
        offsets: &mut std::collections::HashMap<u32, (f32, f32)>,
    ) {
        if node.used_display() == Display::None {
            return;
        }
        let offset = context.enter(node);
        if node.style.position == Position::Sticky {
            offsets.insert(node.node_id, offset);
        }
        for child in node.rendered_children() {
            visit(child, context, offsets);
        }
    }
    let mut offsets = std::collections::HashMap::new();
    visit(&doc.root, StickyGeometryContext::new(doc), &mut offsets);
    offsets
}

fn sticky_paint_position(
    node: &WebCore,
    sx: f32,
    sy: f32,
    scrollport: Rect,
    containing_block: Option<Rect>,
    root_font_px: f32,
) -> (f32, f32) {
    let pr = node.layout.padding_rect;
    let br = node.layout.border_rect;
    let (pw, ph) = (br.w, br.h);
    let font_px = node.style.font_size_px(root_font_px, root_font_px);
    let (viewport_left, viewport_top, viewport_right, viewport_bottom) = (
        scrollport.x,
        scrollport.y,
        scrollport.right(),
        scrollport.bottom(),
    );
    let top_val = node
        .style
        .top
        .resolve(font_px, viewport_bottom - viewport_top, root_font_px);
    let left_val = node
        .style
        .left
        .resolve(font_px, viewport_right - viewport_left, root_font_px);
    let bottom_val =
        node.style
            .bottom
            .resolve(font_px, viewport_bottom - viewport_top, root_font_px);
    let right_val = node
        .style
        .right
        .resolve(font_px, viewport_right - viewport_left, root_font_px);
    let nat_x = br.x - sx;
    let nat_y = br.y - sy;

    let has_left = !node.style.left.is_auto();
    let has_right = !node.style.right.is_auto();
    let has_top = !node.style.top.is_auto();
    let has_bottom = !node.style.bottom.is_auto();

    let mut cx = nat_x;
    let v_w = viewport_right - viewport_left;
    if has_left && has_right {
        if pw + left_val + right_val > v_w {
            if node.style.direction == Direction::RTL {
                cx = cx.min(viewport_right - right_val - pw);
            } else {
                cx = cx.max(viewport_left + left_val);
            }
        } else {
            if node.style.direction == Direction::RTL {
                cx = cx.min(viewport_right - right_val - pw);
                cx = cx.max(viewport_left + left_val);
            } else {
                cx = cx.max(viewport_left + left_val);
                cx = cx.min(viewport_right - right_val - pw);
            }
        }
    } else if has_left {
        cx = cx.max(viewport_left + left_val);
    } else if has_right {
        cx = cx.min(viewport_right - right_val - pw);
    }

    let mut cy = nat_y;
    let v_h = viewport_bottom - viewport_top;
    if has_top && has_bottom {
        if ph + top_val + bottom_val > v_h {
            cy = cy.max(viewport_top + top_val);
        } else {
            cy = cy.max(viewport_top + top_val);
            cy = cy.min(viewport_bottom - bottom_val - ph);
        }
    } else if has_top {
        cy = cy.max(viewport_top + top_val);
    } else if has_bottom {
        cy = cy.min(viewport_bottom - bottom_val - ph);
    }

    // Containing block clamp
    if let Some(cb) = containing_block {
        let cb_left = cb.x - sx;
        let cb_top = cb.y - sy;
        let cb_right = cb_left + cb.w;
        let cb_bottom = cb_top + cb.h;

        // Position 3's position box uses margins, reduced when the natural
        // margin edge is closer to the containing-block edge than the margin.
        let mr = node.layout.margin_rect;
        let ml = node.layout.resolved_margin_left.min(mr.x - cb.x);
        let mt = node.layout.resolved_margin_top.min(mr.y - cb.y);
        let mr_used = node.layout.resolved_margin_right.min(cb.right() - mr.right());
        let mb = node.layout.resolved_margin_bottom.min(cb.bottom() - mr.bottom());
        if cb.w > 0.0 {
            cx = clamp_sticky_axis(cx, nat_x, cb_left + ml, cb_right - mr_used, pw);
        }
        if cb.h > 0.0 {
            cy = clamp_sticky_axis(cy, nat_y, cb_top + mt, cb_bottom - mb, ph);
        }
    }

    (cx + pr.x - br.x, cy + pr.y - br.y)
}

fn sticky_containing_block_for_children(node: &WebCore, inherited: Option<Rect>) -> Option<Rect> {
    if node.tag == "anonymous-block"
        || matches!(
            node.used_display(),
            Display::Inline | Display::Contents | Display::None
        )
    {
        return inherited;
    }
    let mut rect = if node.layout.content_rect.w > 0.0 || node.layout.content_rect.h > 0.0 {
        node.layout.content_rect
    } else if node.layout.padding_rect.w > 0.0 || node.layout.padding_rect.h > 0.0 {
        node.layout.padding_rect
    } else {
        node.layout.border_rect
    };
    if is_scroll_container(node, &node.style) {
        rect.w = rect.w.max(node.layout.scroll_width);
        rect.h = rect.h.max(node.layout.scroll_height);
    }
    Some(rect)
}

struct PositionedAncestry<'a> {
    containing_block: Option<Rect>,
    nodes: Vec<&'a WebCore>,
}

#[cfg(test)]
mod deferred_scroll_coordinates_tests {
    use super::*;

    #[test]
    fn deferred_absolute_cards_follow_containing_block_scroll_offsets() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(include_str!("../../examples/html/deferred_scroll_cards.html"),
            640.0, 360.0);
        let scroller = doc.get_element_by_id("cards").unwrap();
        for offset in [0.0, 64.0, 150.5, 250.0, 0.0] {
            doc.find_webcore_mut(scroller).unwrap().layout.scroll_left = offset;
            let list = build_display_list_full_with_font_system(&doc.root, 640.0, 360.0,
                0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
            for id in ["first", "second", "third"] {
                let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
                let expected = node.layout.border_rect;
                assert!(list.commands.iter().any(|command| matches!(command,
                    PaintCmd::FillRect { rect, color, .. }
                        if color.r == 211 && color.g == 29 && color.b == 149
                        && (rect.x - (expected.x - offset)).abs() < 0.01
                        && (rect.y - expected.y).abs() < 0.01)),
                    "{id} must follow its containing block at offset {offset}");
            }
        }
    }
}

fn build_deferred_positioned_box(
    node: &WebCore,
    ancestors: &[&WebCore],
    list: &mut DisplayList,
    ctx: &BuildContext<'_>,
) {
    // Deferred descendants must retain legacy ancestor clips, including empty
    // clips that prevented the ancestor's normal subtree paint entirely.
    if ancestors.iter().any(|ancestor| {
        ancestor.style.display != Display::Contents
            && legacy_clip_rect(ancestor, 0.0, 0.0).is_some_and(|rect| rect.w <= 0.0 || rect.h <= 0.0)
    }) {
        return;
    }
    // Static ancestors skipped for z-order still scroll and clip in-flow
    // positioned descendants. Absolute/fixed boxes retain their containing
    // block's context rather than acquiring intermediate static clips.
    if matches!(node.style.position, Position::Absolute | Position::Fixed) {
        let mut clips = 0;
        let mut scroll_x = ctx.scroll_x;
        let mut scroll_y = ctx.scroll_y;
        let mut local = *ctx;
        let containing_block = ancestors.iter().rposition(|ancestor| {
            ancestor.style.display != Display::Contents
                && if node.style.position == Position::Fixed {
                    crate::layout::establishes_fixed_positioned_containing_block(ancestor)
                } else {
                    crate::layout::establishes_positioned_containing_block(ancestor)
                }
        });
        for (index, ancestor) in ancestors.iter().enumerate() {
            if ancestor.style.display == Display::Contents {
                continue;
            }
            // Overflow on the containing block and its ancestors still clips
            // deferred paint. Only ancestors between the box and that block
            // are bypassed by absolute positioning (CSS 2.1 section 11.1).
            let style = &ancestor.style;
            if let Some(rect) = legacy_clip_rect(ancestor, scroll_x, scroll_y) {
                list.push(PaintCmd::PushClip {
                    rect,
                    radius: [0.0; 4],
                    radius_y: [0.0; 4],
                });
                clips += 1;
            }
            if containing_block.is_some_and(|cb| index <= cb)
                && (ancestor.has_paint_containment()
                    || (!ctx.uses_viewport_overflow(ancestor)
                        && (!matches!(style.overflow_x, Overflow::Visible)
                            || !matches!(style.overflow_y, Overflow::Visible))))
            {
                let font = style.font_size_px(
                    ctx.transform_ctx.root_font_px,
                    ctx.transform_ctx.root_font_px,
                );
                let rect = crate::css::overflow_clip_rect_for_node_in_paint_bounds(
                    ancestor,
                    scroll_x,
                    scroll_y,
                    font,
                    ctx.transform_ctx.root_font_px,
                    ctx.clip,
                );
                let (radius, radius_y) = crate::css::overflow_clip_radii_for_node(
                    ancestor,
                    font,
                    ctx.transform_ctx.root_font_px,
                );
                list.push(PaintCmd::PushClip {
                    rect,
                    radius,
                    radius_y,
                });
                clips += 1;
            }
            if ancestor.style.clip_path.kind != ClipPathKind::None {
                let style = &ancestor.style;
                let reference = style.clip_path.reference_rect(&ancestor.layout);
                let box_radii = if style.clip_path.kind == ClipPathKind::Box {
                    style.clip_path.reference_box_radii(
                        style,
                        &ancestor.layout,
                        ctx.transform_ctx.root_font_px,
                    )
                } else {
                    ([0.0; 4], [0.0; 4])
                };
                let font_px = style.font_size_px(
                    ctx.transform_ctx.root_font_px,
                    ctx.transform_ctx.root_font_px,
                );
                if let Some((rect, radius, radius_y)) = clip_path_rect(
                    style,
                    reference,
                    box_radii,
                    scroll_x,
                    scroll_y,
                    font_px,
                    ctx.transform_ctx.root_font_px,
                ) {
                    list.push(PaintCmd::PushClip {
                        rect,
                        radius,
                        radius_y,
                    });
                    clips += 1;
                } else if let Some(points) = clip_path_polygon_points(
                    style,
                    reference,
                    scroll_x,
                    scroll_y,
                    font_px,
                    ctx.transform_ctx.root_font_px,
                ) {
                    list.push(PaintCmd::PushClipPath {
                        points,
                        even_odd: style.clip_path.polygon_even_odd,
                    });
                    clips += 1;
                } else if let Some((path, fill_rule, origin)) =
                    clip_path_svg(style, reference, scroll_x, scroll_y)
                {
                    list.push(PaintCmd::PushClipSvgPath {
                        path,
                        fill_rule,
                        origin,
                    });
                    clips += 1;
                }
            }
            scroll_x += ancestor.layout.scroll_left;
            scroll_y += ancestor.layout.scroll_top;
            // The containing block scrolls with its ancestors. Static boxes
            // between that block and an out-of-flow descendant do not supply
            // its positioning scroll offset (CSS 2.1 section 11.1).
            if containing_block.is_some_and(|cb| index <= cb) {
                local.scroll_x = scroll_x;
                local.scroll_y = scroll_y;
            }
        }
        build_positioned_box(node, list, &local);
        for _ in 0..clips {
            list.push(PaintCmd::PopClip);
        }
        return;
    }
    let mut local = *ctx;
    let mut clips = 0;
    for ancestor in ancestors {
        if ancestor.style.display == Display::Contents {
            continue;
        }
        let style = &ancestor.style;
        if let Some(rect) = legacy_clip_rect(ancestor, local.scroll_x, local.scroll_y) {
            list.push(PaintCmd::PushClip {
                rect,
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            });
            clips += 1;
        }
        let pr = ancestor.layout.padding_rect;
        let scrollport = Rect::new(pr.x - local.scroll_x, pr.y - local.scroll_y, pr.w, pr.h);
        let viewport_overflow = local.uses_viewport_overflow(ancestor);
        if !viewport_overflow && is_scroll_container(ancestor, style) {
            local.sticky_scroll_container = Some(StickyScrollContainer { scrollport });
        }
        if !viewport_overflow
            && (is_scroll_container(ancestor, style)
                || ancestor.has_paint_containment()
                || matches!(style.overflow_x, Overflow::Clip)
                || matches!(style.overflow_y, Overflow::Clip))
        {
            let font = style.font_size_px(
                local.transform_ctx.root_font_px,
                local.transform_ctx.root_font_px,
            );
            let rect = crate::css::overflow_clip_rect_for_node_in_paint_bounds(
                ancestor,
                local.scroll_x,
                local.scroll_y,
                font,
                local.transform_ctx.root_font_px,
                local.clip,
            );
            let (radius, radius_y) = crate::css::overflow_clip_radii_for_node(
                ancestor,
                font,
                local.transform_ctx.root_font_px,
            );
            list.push(PaintCmd::PushClip {
                rect,
                radius,
                radius_y,
            });
            clips += 1;
            let x = local.clip.x.max(rect.x);
            let y = local.clip.y.max(rect.y);
            local.clip = Rect::new(
                x,
                y,
                (local.clip.right().min(rect.right()) - x).max(0.0),
                (local.clip.bottom().min(rect.bottom()) - y).max(0.0),
            );
        }
        local.scroll_x += ancestor.layout.scroll_left;
        local.scroll_y += ancestor.layout.scroll_top;
    }
    build_positioned_box(node, list, &local);
    for _ in 0..clips {
        list.push(PaintCmd::PopClip);
    }
}

#[cfg(test)]
thread_local! {
    static Z_SUBTREE_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static Z_SUBTREE_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

fn recording_z_subtrees(root: &WebCore) -> std::collections::HashMap<usize, bool> {
    let mut index = std::collections::HashMap::new();
    index_z_subtrees(root, &mut index);
    index
}

fn index_z_subtrees(node: &WebCore, index: &mut std::collections::HashMap<usize, bool>) -> bool {
    #[cfg(test)]
    {
        if Z_SUBTREE_BASELINE.with(|baseline| baseline.get()) { return true; }
        Z_SUBTREE_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
    }
    // Populate descendants even across boundaries: they can be painted as
    // independent roots, although this node's collector cannot cross them.
    let mut descendants = false;
    for child in node.rendered_children() {
        descendants |= index_z_subtrees(child, index);
    }
    let has_z = node.used_display() != Display::None
        // Every stacking context is already an order candidate. Outside a
        // pseudo boundary, a positive child also makes classification redundant.
        && ((!matches!(node.tag.as_str(), "::before" | "::after") && descendants)
            || is_stacking_order_candidate(node));
    index.insert(node as *const WebCore as usize, has_z);
    has_z
}

fn collect_explicit_z_descendants<'a>(
    node: &'a WebCore,
    containing_block: Option<Rect>,
    ancestors: &mut Vec<&'a WebCore>,
    out: &mut Vec<(&'a WebCore, PositionedAncestry<'a>)>,
    z_subtrees: Option<&std::collections::HashMap<usize, bool>>,
) {
    if z_subtrees.and_then(|index| index.get(&(node as *const WebCore as usize))) == Some(&false) {
        return;
    }
    #[cfg(test)]
    Z_SUBTREE_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
    if matches!(node.used_display(), Display::None) {
        return;
    }
    if is_stacking_order_candidate(node) {
        out.push((
            node,
            PositionedAncestry {
                containing_block,
                nodes: ancestors.clone(),
            },
        ));
        if !node.style.z_index_is_auto || creates_stacking_context(node) {
            return;
        }
    }
    if creates_stacking_context(node) {
        return;
    }
    if node.tag == "::before" || node.tag == "::after" {
        return;
    }
    let child_containing_block = sticky_containing_block_for_children(node, containing_block);
    ancestors.push(node);
    for child in node.rendered_children() {
        collect_explicit_z_descendants(child, child_containing_block, ancestors, out, z_subtrees);
    }
    ancestors.pop();
}

/// The concrete object rect for a replaced element (css-images-3 §5.5):
/// `object-fit` chooses the drawn size from the natural size and the content
/// box, `object-position` places it inside that box. Returns the destination
/// rect and whether it overflows the box (so the caller clips).
///
/// ⛔ Both properties were parsed into `ComputedStyle` and read by nobody, so
/// every replaced element painted stretched to its content box — the `fill`
/// behaviour — whatever the author asked for.
pub(crate) fn object_fit_rect(
    style: &crate::types::ComputedStyle,
    cr: Rect,
    iw: f32,
    ih: f32,
    font_px: f32,
    root_font_px: f32,
) -> (Rect, bool) {
    use crate::types::ObjectFit;
    if iw <= 0.0 || ih <= 0.0 || cr.w <= 0.0 || cr.h <= 0.0 {
        return (cr, false);
    }
    let contain = (cr.w / iw).min(cr.h / ih);
    let cover = (cr.w / iw).max(cr.h / ih);
    let (ow, oh) = match style.object_fit {
        ObjectFit::Fill => (cr.w, cr.h),
        ObjectFit::Contain => (iw * contain, ih * contain),
        ObjectFit::Cover => (iw * cover, ih * cover),
        ObjectFit::None => (iw, ih),
        // `scale-down` is the SMALLER of `none` and `contain`.
        ObjectFit::ScaleDown => {
            if contain >= 1.0 {
                (iw, ih)
            } else {
                (iw * contain, ih * contain)
            }
        }
    };
    // A percentage aligns that fraction of the object with the same fraction of
    // the box, so it distributes the free space — which is negative when the
    // object is larger, and correctly shifts it left/up.
    let place = |len: &crate::types::CssLength, free: f32, extent: f32| -> f32 {
        match len {
            crate::types::CssLength::Percent(p) => free * (p / 100.0),
            other @ (crate::types::CssLength::Calc(_) | crate::types::CssLength::CalcExpr(_)) => {
                other.resolve(font_px, free, root_font_px)
            }
            other => other.resolve(font_px, extent, root_font_px),
        }
    };
    let x = cr.x + place(&style.object_position_x, cr.w - ow, cr.w);
    let y = cr.y + place(&style.object_position_y, cr.h - oh, cr.h);
    let overflows = ow > cr.w + 0.01 || oh > cr.h + 0.01;
    (Rect::new(x, y, ow, oh), overflows)
}

#[cfg(test)]
mod marker_content_paint_tests {
    use super::*;

    #[test]
    fn html_image_replaced_states_suppress_generated_boxes_not_computed_styles() {
        for loaded in [false, true] {
            for stale_failure in [false, true] {
                if !loaded && stale_failure { continue; }
                let mut node = WebCore::new("img");
                node.attributes.insert("alt", "Alternative");
                node.image_load_failed = stale_failure;
                node.layout.content_rect = Rect::new(10.0, 10.0, 80.0, 40.0);
                node.layout.padding_rect = node.layout.content_rect;
                node.layout.border_rect = node.layout.content_rect;
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.display = Display::Block;
                style.before_content = "BEFORE".into();
                style.after_content = "AFTER".into();
                let mut child = WebCore::new("::after");
                child.text = "MATERIALIZED".into();
                child.layout.content_rect = node.layout.content_rect;
                child.layout.padding_rect = node.layout.content_rect;
                child.layout.border_rect = node.layout.content_rect;
                let child_style = std::sync::Arc::make_mut(&mut child.style);
                child_style.display = Display::Block;
                child_style.position = Position::Absolute;
                child_style.z_index = 2;
                child_style.z_index_is_auto = false;
                node.children.push(child);
                if loaded {
                    node.image_width = 1;
                    node.image_height = 1;
                    node.image_data_width = 1;
                    node.image_data_height = 1;
                    node.image_data = Some(std::sync::Arc::new(vec![255, 0, 0, 255]));
                }
                assert!(node.suppresses_rendered_children());
                assert!(node.rendered_children().is_empty());
                let list = build_display_list(&node, 120.0, 80.0);
                assert!(!list.commands.iter().any(|command| matches!(command, PaintCmd::Text { .. })),
                    "loaded={loaded}, stale_failure={stale_failure}: replaced image painted generated text");
                assert_eq!(node.style.before_content, "BEFORE");
                assert_eq!(node.style.after_content, "AFTER");
                assert_eq!(node.children.len(), 1, "box suppression must not discard DOM children");
            }
        }
    }

    #[test]
    fn failed_html_image_alternative_is_clipped_styled_and_directional() {
        for direction in [Direction::LTR, Direction::RTL] {
            let mut node = WebCore::new("img");
            node.attributes.insert("alt", "Alternative text");
            node.image_load_failed = true;
            node.layout.content_rect = Rect::new(40.0, 30.0, 140.0, 120.0);
            node.layout.padding_rect = node.layout.content_rect;
            node.layout.border_rect = node.layout.content_rect;
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.direction = direction;
            style.color = Color::rgb(190, 40, 90);
            style.font_size = CssLength::Px(20.0);
            style.line_height = CssLength::Px(30.0);
            style.text_transform = TextTransform::Uppercase;
            let list = build_display_list(&node, 240.0, 200.0);
            let text = list.commands.iter().find_map(|command| match command {
                PaintCmd::Text { text, x, y, color, font_size, line_height, .. } =>
                    Some((text.as_str(), *x, *y, *color, *font_size, *line_height)),
                _ => None,
            }).unwrap();
            let x = if direction == Direction::RTL { 40.0 }
                else { 40.0 + crate::images::BROKEN_IMAGE_ICON_SIZE };
            assert_eq!(text, ("ALTERNATIVE TEXT", x, 30.0, Color::rgb(190, 40, 90), 20.0, 30.0));
            assert!(list.commands.iter().any(|command| matches!(command,
                PaintCmd::PushClip { rect, .. } if *rect == node.layout.content_rect)));
            node.image_load_failed = false;
            let pending = build_display_list(&node, 240.0, 200.0);
            assert!(!pending.commands.iter().any(|command| matches!(command, PaintCmd::Text { .. })));
        }
    }

    #[test]
    fn failed_generated_content_image_does_not_paint_html_indicator() {
        let mut node = WebCore::new("img");
        node.generated_content_image = true;
        node.attributes.insert("src", "generated.svg");
        node.image_load_failed = true;
        node.layout.content_rect = Rect::new(40.0, 30.0, 32.0, 32.0);
        node.layout.padding_rect = node.layout.content_rect;
        node.layout.border_rect = node.layout.content_rect;
        let list = build_display_list(&node, 200.0, 100.0);
        assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })));
        node.generated_content_image = false;
        let list = build_display_list(&node, 200.0, 100.0);
        assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })));
    }

    #[test]
    fn failed_css_content_image_does_not_paint_html_broken_indicator() {
        let mut node = WebCore::new("img");
        node.layout.content_rect = Rect::new(40.0, 30.0, 32.0, 32.0);
        node.layout.padding_rect = node.layout.content_rect;
        node.layout.border_rect = node.layout.content_rect;
        node.image_load_failed = true;
        for source in ["url(failed.svg)", "url('')"] {
            crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", source);
            let list = build_display_list(&node, 200.0, 100.0);
            assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })), "{source}");
        }
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", "none");
        let list = build_display_list(&node, 200.0, 100.0);
        assert!(list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })));
    }

    #[test]
    fn broken_image_indicator_is_absent_while_pending_and_clipped_to_content() {
        let mut node = WebCore::new("img");
        node.layout.content_rect = Rect::new(40.0, 30.0, 8.0, 12.0);
        node.layout.padding_rect = node.layout.content_rect;
        node.layout.border_rect = node.layout.content_rect;
        let pending = build_display_list(&node, 200.0, 100.0);
        assert!(!pending.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })));
        node.image_load_failed = true;
        let failed = build_display_list(&node, 200.0, 100.0);
        assert!(failed.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::PushClip { rect, .. } if *rect == node.layout.content_rect)));
        assert!(failed.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::Border { rect, .. } if rect.x == 40.0 && rect.y == 30.0
                && rect.w == crate::images::BROKEN_IMAGE_ICON_SIZE)));
        node.attributes.insert("alt", "");
        let empty_alternative = build_display_list(&node, 200.0, 100.0);
        assert!(!empty_alternative.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })));
        crate::images::set_image_on_node(&mut node, vec![255; 4], 1, 1);
        let ready = build_display_list(&node, 200.0, 100.0);
        assert!(!ready.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Border { .. })));
    }

    fn marker_node(content: &str) -> WebCore {
        let mut node = WebCore::new("li");
        node.layout.content_rect = Rect::new(40.0, 10.0, 120.0, 24.0);
        node.layout.padding_rect = node.layout.content_rect;
        node.layout.border_rect = node.layout.content_rect;
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.display = Display::ListItem;
        style.list_style_type = ListStyleType::Decimal;
        style.list_index = 2;
        let mut marker = ComputedStyle::default();
        marker.rare_mut().content = content.to_string();
        marker.text_transform = TextTransform::Uppercase;
        style.marker_style = Some(Box::new(marker));
        node
    }

    #[test]
    fn marker_none_and_empty_string_do_not_fall_back_to_list_style() {
        for content in ["none", r#""""#] {
            let list = build_display_list(&marker_node(content), 200.0, 80.0);
            assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::ListMarker { .. })),
                "{content}");
        }
        let list = build_display_list(&marker_node("normal"), 200.0, 80.0);
        assert!(list.commands.iter().any(|cmd|
            matches!(cmd, PaintCmd::ListMarker { text, .. } if text == "2.")));
    }

    #[test]
    fn marker_text_transform_applies_to_custom_and_default_text() {
        let mut node = marker_node(r#""label""#);
        std::sync::Arc::make_mut(&mut node.style).marker_content = "label".into();
        let list = build_display_list(&node, 200.0, 80.0);
        assert!(list.commands.iter().any(|cmd|
            matches!(cmd, PaintCmd::ListMarker { text, .. } if text == "LABEL")));
        let mut node = marker_node("normal");
        std::sync::Arc::make_mut(&mut node.style).list_style_type = ListStyleType::LowerAlpha;
        let list = build_display_list(&node, 200.0, 80.0);
        assert!(list.commands.iter().any(|cmd|
            matches!(cmd, PaintCmd::ListMarker { text, .. } if text == "B.")));
    }

    #[test]
    fn outside_marker_uses_its_own_direction_and_preserves_logical_runs() {
        for (origin, direction, source, expected) in [
            (Direction::RTL, Direction::LTR, "2.", vec!["2."]),
            (Direction::LTR, Direction::RTL, "2.", vec![".", "2"]),
            (Direction::RTL, Direction::RTL, "12. אב", vec![". אב", "12"]),
        ] {
            let mut node = marker_node("'authored'");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.direction = origin;
            style.marker_content = source.into();
            let marker = style.marker_style.as_mut().unwrap();
            marker.direction = direction;
            marker.unicode_bidi = crate::types::UnicodeBidi::Isolate;
            let list = build_display_list(&node, 200.0, 80.0);
            let texts: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
                PaintCmd::ListMarker { marker_type: 3, text, .. } => Some(text.as_str()),
                _ => None,
            }).collect();
            assert_eq!(texts, expected, "origin={origin:?} marker={direction:?}");
            assert_eq!(node.style.marker_content, source);
        }
    }

    #[test]
    fn outside_rtl_numeric_marker_uses_css_bidi_run_order() {
        let mut node = marker_node("normal");
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.direction = Direction::RTL;
        style.marker_style.as_mut().unwrap().direction = Direction::RTL;
        let list = build_display_list(&node, 200.0, 80.0);
        let markers: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::ListMarker { marker_type: 3, text, x, .. } => Some((text.as_str(), *x)),
            _ => None,
        }).collect();
        assert_eq!(markers.iter().map(|(text, _)| *text).collect::<Vec<_>>(), [".", "2"]);
        assert!(markers[0].1 >= node.layout.content_rect.right());
        assert!(markers[1].1 > markers[0].1);
    }

    #[test]
    fn outside_cjk_marker_keeps_its_suffix_without_an_extra_space() {
        for direction in [Direction::LTR, Direction::RTL] {
            let mut node = marker_node("normal");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.direction = direction;
            style.list_style_type = ListStyleType::CjkDecimal;
            style.marker_style.as_mut().unwrap().direction = direction;
            let anchor = if direction == Direction::LTR {
                node.layout.content_rect.x
            } else { node.layout.content_rect.right() };
            let list = build_display_list(&node, 200.0, 80.0);
            let expected = if direction == Direction::LTR { "二、" } else { "、" };
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                PaintCmd::ListMarker { text, x, .. } if text == expected && *x == anchor)));
        }
    }

    #[test]
    fn outside_numeric_marker_suffix_uses_its_font_advance() {
        let mut fonts = cosmic_text::FontSystem::new();
        for direction in [Direction::LTR, Direction::RTL] {
            for family in ["Arial", "monospace"] {
                let mut previous_gap = 0.0;
                for size in [16.0, 32.0] {
                    let mut node = marker_node("normal");
                    let style = std::sync::Arc::make_mut(&mut node.style);
                    style.direction = direction;
                    let marker = style.marker_style.as_mut().unwrap();
                    marker.direction = direction;
                    marker.font_size = CssLength::Px(size);
                    marker.font_family = family.into();
                    let gap = crate::layout::inline_layout::measure_text_width_weighted(
                        " ", size, Some(&mut fonts), marker.used_font_weight(),
                        marker.font_style, 1.0, family, marker.font_stretch);
                    let anchor = if direction == Direction::LTR {
                        node.layout.content_rect.x - gap
                    } else { node.layout.content_rect.right() + gap };
                    let list = build_display_list_full_with_font_system(&node,
                        200.0, 80.0, 0.0, 0.0, 0, 0,
                        &std::collections::HashSet::new(), "", Some(&mut fonts));
                    let expected = if direction == Direction::LTR { "2." } else { "." };
                    assert!(list.commands.iter().any(|cmd| matches!(cmd,
                        PaintCmd::ListMarker { text, x, .. }
                            if text == expected && (*x - anchor).abs() < 0.001)),
                        "{direction:?} {family} {size}px gap={gap}");
                    assert!(gap > previous_gap);
                    previous_gap = gap;
                }
            }
        }
    }

    #[test]
    fn outside_literal_marker_does_not_gain_a_counter_suffix_gap() {
        for direction in [Direction::LTR, Direction::RTL] {
            let mut node = marker_node("normal");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.direction = direction;
            style.list_style_type = ListStyleType::String;
            style.custom_list_style_type = "none".into();
            style.marker_content = "none".into();
            let list = build_display_list(&node, 200.0, 80.0);
            let anchor = if direction == Direction::LTR {
                node.layout.content_rect.x
            } else { node.layout.content_rect.right() };
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                PaintCmd::ListMarker { text, x, .. } if text == "NONE" && *x == anchor)));
        }
    }

    fn marker_image_source() -> String {
        use base64::Engine;
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 3, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        format!("data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()))
    }

    #[test]
    fn list_style_image_precedes_literal_and_custom_counter_text_but_not_authored_content() {
        let image = marker_image_source();
        for kind in [ListStyleType::String, ListStyleType::None] {
            let mut node = marker_node("normal");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.list_style_type = kind;
            style.custom_list_style_type = "label".into();
            style.marker_content = "label".into();
            style.list_style_image = image.clone();
            let list = build_display_list(&node, 200.0, 80.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                PaintCmd::ListMarker { marker_type: 4, .. })));
            assert!(!list.commands.iter().any(|cmd| matches!(cmd,
                PaintCmd::ListMarker { marker_type: 3, .. })));
            std::sync::Arc::make_mut(&mut node.style).list_style_image = "data:image/png;base64,bogus".into();
            let list = build_display_list(&node, 200.0, 80.0);
            assert!(list.commands.iter().any(|cmd| matches!(cmd,
                PaintCmd::ListMarker { marker_type: 3, text, .. } if text == "LABEL")));
        }
        let mut node = marker_node("'author'");
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.marker_content = "author".into();
        style.list_style_image = image;
        let list = build_display_list(&node, 200.0, 80.0);
        assert!(list.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::ListMarker { marker_type: 3, text, .. } if text == "AUTHOR")));
        assert!(!list.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::ListMarker { marker_type: 4, .. })));
    }

    #[test]
    fn marker_generated_image_overrides_list_style_and_keeps_intrinsic_dimensions() {
        let url = marker_image_source();
        let mut frame = crate::frame::EngineFrame::empty(200.0, 80.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(format!(
            "<style>li {{ margin-left:40px;list-style-type:none }} li::marker {{ content:url('{url}') / 'badge' }}\
             </style><li id='item'>Item</li>"
        ).as_bytes());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            frame.update_frame();
            let item = frame.doc.find_webcore(frame.doc.get_element_by_id("item").unwrap()).unwrap();
            let image = &item.children[0].children[0];
            if image.image_data.is_some() && !frame.doc.has_dirty_layout() { break; }
            assert!(std::time::Instant::now() < deadline, "authored marker image did not decode");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let item = frame.doc.find_webcore(frame.doc.get_element_by_id("item").unwrap()).unwrap();
        let image = &item.children[0].children[0];
        assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (2.0, 3.0));
        let list = build_display_list(&frame.doc.root, 200.0, 80.0);
        assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::ListMarker { .. })));
        assert!(list.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::Image { data: ImageRef::Shared(_, 2, 3), .. })));
    }

    #[test]
    fn broken_generated_marker_image_does_not_fall_back_to_a_bullet() {
        let mut node = marker_node("url('data:image/png;base64,bogus')");
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.list_style_type = ListStyleType::Disc;
        style.marker_style.as_mut().unwrap().rare_mut().content_template = vec![
            crate::types::GeneratedContentPart::Image("data:image/png;base64,bogus".into())
        ];
        let list = build_display_list(&node, 200.0, 80.0);
        assert!(!list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::ListMarker { .. })));
    }
}

#[cfg(test)]
mod transparent_shadow_tests {
    use super::*;

    #[test]
    fn offscreen_transform_hint_keeps_retained_animation_commands() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(
            "<style>body{margin:0}#box{position:relative;left:1100px;width:40px;height:40px;overflow:clip;background:red;will-change:transform}</style><div id=box></div>",
            100.0, 100.0,
        );
        let list = build_display_list_viewport_with_font_system(
            &doc.root, 100.0, 100.0, 0.0, 0.0, 0.0, 100.0, 0, 0,
            &std::collections::HashSet::new(), "", None,
        );
        assert!(list.commands.iter().any(|command| matches!(command, PaintCmd::PushTransform { .. })));
        assert!(list.commands.iter().any(|command| matches!(command,
            PaintCmd::FillRect { color, .. } if *color == Color::rgb(255, 0, 0))));
    }

    #[test]
    fn bounded_offscreen_clipped_boxes_still_skip_paint_commands() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(
            "<style>body{margin:0}#box{position:relative;left:110px;width:40px;height:40px;overflow:clip;background:red;box-shadow:inset 5px 5px 8px black}#child{height:20px;background:blue}</style><div id=box><div id=child></div></div>",
            100.0, 100.0,
        );
        let list = build_display_list_viewport_with_font_system(
            &doc.root, 100.0, 100.0, 0.0, 0.0, 0.0, 100.0, 0, 0,
            &std::collections::HashSet::new(), "", None,
        );
        assert!(!list.commands.iter().any(|command| matches!(command,
            PaintCmd::FillRect { color, .. }
            if *color == Color::rgb(255, 0, 0) || *color == Color::rgb(0, 0, 255))));
        assert!(!list.commands.iter().any(|command| matches!(command, PaintCmd::BoxShadow { .. })));
    }

    #[test]
    fn transparent_shadows_do_not_record_or_change_rendered_pixels_at_dpr() {
        let markup = |shadows: &str| format!(
            "<body style='margin:0'><div style='width:180px;height:60px;background:#ace;\
             border-radius:8px;opacity:.7;{shadows}'>Shadow text</div></body>"
        );
        let mut renderer = crate::renderer::Renderer::new();
        let mut baseline = renderer.load_html_vp(&markup(""), 240.0, 100.0);
        let mut transparent = renderer.load_html_vp(&markup(
            "box-shadow:3px 2px 5px 1px transparent,inset -2px 1px 4px rgba(100,20,40,0);\
             text-shadow:4px 1px 7px transparent;"
        ), 240.0, 100.0);
        let list = build_display_list(&transparent.root, 240.0, 100.0);
        assert!(!list.commands.iter().any(|command|
            matches!(command, PaintCmd::BoxShadow { .. } | PaintCmd::TextShadow { .. })));
        for scale in [1.0, 2.0] {
            let width = (240.0 * scale) as u32;
            let height = (100.0 * scale) as u32;
            let mut expected = tiny_skia::Pixmap::new(width, height).unwrap();
            let mut actual = tiny_skia::Pixmap::new(width, height).unwrap();
            renderer.render(&mut baseline, &mut expected, scale);
            renderer.render(&mut transparent, &mut actual, scale);
            assert_eq!(actual.data(), expected.data(), "DPR {scale}");
        }
    }

    #[test]
    fn visible_shadows_remain_recorded_and_outside_bounded_culling() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(
            "<div id='shadow' style='width:100px;height:40px;\
             box-shadow:2px 1px 4px #123,inset 1px 2px 3px #456;\
             text-shadow:2px 1px 3px #789'>Visible</div>", 240.0, 100.0);
        let list = build_display_list(&doc.root, 240.0, 100.0);
        assert_eq!(list.commands.iter().filter(|command|
            matches!(command, PaintCmd::BoxShadow { .. })).count(), 2);
        assert!(list.commands.iter().any(|command| matches!(command, PaintCmd::TextShadow { .. })));
        let id = doc.get_element_by_id("shadow").unwrap();
        let node = crate::tests::harness::find_box(&doc.root, &|node| node.node_id == id).unwrap();
        assert!(collect_subtree_paint_bounds(node, &mut std::collections::HashMap::new()).is_none());
    }

    #[test]
    fn transparent_shadows_keep_bounded_subtree_culling() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(
            "<div id='shadow' style='width:100px;height:40px;\
             box-shadow:2px 1px 4px transparent;\
             text-shadow:2px 1px 3px transparent'>Invisible shadow</div>", 240.0, 100.0);
        let id = doc.get_element_by_id("shadow").unwrap();
        let node = crate::tests::harness::find_box(&doc.root, &|node| node.node_id == id).unwrap();
        assert!(collect_subtree_paint_bounds(node, &mut std::collections::HashMap::new()).is_some());
    }
}

#[cfg(test)]
mod generated_fallback_visibility_tests {
    use super::*;

    #[test]
    fn legacy_generated_fallback_does_not_paint_nonparticipating_text() {
        let mut node = WebCore::new("div");
        node.layout.content_rect = Rect::new(0.0, 0.0, 200.0, 40.0);
        let mut visible = ComputedStyle::default();
        visible.display = Display::Inline;
        let mut list = DisplayList::new();
        emit_generated_pseudo_content(&mut list, &node, "visible", &visible, 0.0, 0.0, TransformCtx::default());
        assert!(!list.commands.is_empty());
        for mode in 0..4 {
            let mut style = visible.clone();
            match mode {
                0 => style.display = Display::None,
                1 => style.visibility = false,
                2 => style.position = Position::Absolute,
                _ => style.position = Position::Fixed,
            }
            let mut list = DisplayList::new();
            emit_generated_pseudo_content(&mut list, &node, "hidden", &style, 0.0, 0.0, TransformCtx::default());
            assert!(list.commands.is_empty(), "fallback mode {mode}");
        }
    }
}

#[cfg(test)]
mod sticky_geometry_tests {
    use super::clamp_sticky_axis;

    #[test]
    fn rounded_containing_block_bounds_do_not_panic() {
        let start = 6.1035156e-5;
        assert_eq!(clamp_sticky_axis(1.0, start, start, start, start), start);
        assert_eq!(clamp_sticky_axis(-1.0, start, start, start, start), start);
        assert_eq!(clamp_sticky_axis(50.0, 30.0, 10.0, 100.0, 20.0), 50.0);
        assert_eq!(clamp_sticky_axis(90.0, 30.0, 10.0, 100.0, 20.0), 80.0);
    }
}

#[cfg(test)]
mod svg_paint_band_tests {
    use super::*;

    fn viewport_root_overflow_fixture(z: &str, restriction: &str) -> String {
        format!("<!doctype html><style>\
            html{{height:0;overflow:auto;scrollbar-width:none;background:white;{restriction}}}\
            body{{margin:0;height:0;overflow:visible}}\
            #absolute{{position:absolute;left:0;top:0;width:400px;height:2100px;background:blue;z-index:{z}}}\
            #header{{height:64px;background:red}}\
            #marker{{position:absolute;left:0;top:600px;width:40px;height:40px;background:green}}\
            </style><div id=absolute><div id=header></div><div id=marker></div></div>")
    }

    fn assert_viewport_root_pixels_equal(actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap,
        context: &str) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .position(|(actual, expected)| actual != expected) {
            let byte = index * 4;
            panic!("{context}: pixel ({},{}) actual={:?} expected={:?}",
                index % actual.width() as usize, index / actual.width() as usize,
                &actual.data()[byte..byte + 4], &expected.data()[byte..byte + 4]);
        }
    }

    #[test]
    fn viewport_root_overflow_zero_height_absolute_full_partial_and_deferred_paint() {
        for z in ["auto", "7"] {
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let html = viewport_root_overflow_fixture(z, "");
                    let mut doc = renderer.load_html_vp(&html, 400.0, 120.0);
                    assert_eq!(doc.root.layout.border_rect.h, 0.0);
                    let body = doc.root.children.iter().find(|node| node.tag == "body").unwrap();
                    assert_eq!(body.layout.border_rect.h, 0.0);
                    assert!(crate::types::Document::scroll_height(&doc.root) >= 2100.0);
                    for scroll in [0.0, 600.0, 1980.0, 0.0] {
                        doc.scroll_y = scroll;
                        let full = build_display_list(&doc.root, 400.0, 120.0);
                        let partial = build_display_list_viewport(&doc.root, 400.0, 120.0,
                            0.0, scroll, scroll, scroll + 120.0, 0, 0,
                            &std::collections::HashSet::new(), "");
                        assert!(!partial.commands.iter().any(|command| matches!(command,
                            PaintCmd::PushClip { rect, .. } if rect.h == 0.0)),
                            "viewport overflow must not install the root's empty element clip");
                        let mut expected = tiny_skia::Pixmap::new((400.0 * scale) as u32,
                            (120.0 * scale) as u32).unwrap();
                        let mut regional = expected.clone();
                        let mut rendered = expected.clone();
                        expected.fill(tiny_skia::Color::WHITE);
                        regional.fill(tiny_skia::Color::WHITE);
                        super::super::display_list_replay::replay_with_scroll(&full, &mut expected, scale,
                            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, scroll);
                        super::super::display_list_replay::replay_with_scroll(&partial, &mut regional, scale,
                            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, scroll);
                        renderer.render(&mut doc, &mut rendered, scale);
                        let context = format!("root overflow z={z} DPR={scale} tiled={tiled} scroll={scroll}");
                        assert_viewport_root_pixels_equal(&regional, &expected, &context);
                        assert_viewport_root_pixels_equal(&rendered, &expected, &context);
                        let color = if scroll == 0.0 { (255, 0, 0) }
                            else if scroll == 600.0 { (0, 128, 0) } else { (0, 0, 255) };
                        let pixel = expected.pixel((10.0 * scale) as u32, (10.0 * scale) as u32)
                            .unwrap().demultiply();
                        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), color, "{context}");
                    }
                }
            }
        }
    }

    #[test]
    fn viewport_root_overflow_retains_paint_containment_and_element_overflow_clips() {
        for z in ["auto", "7"] {
            for restriction in ["contain:paint", "clip-path:inset(0)",
                "position:absolute;clip:rect(0px,400px,0px,0px)"] {
                for scale in [1.0, 2.0] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    let doc = renderer.load_html_vp(&viewport_root_overflow_fixture(z, restriction), 400.0, 120.0);
                    let list = build_display_list(&doc.root, 400.0, 120.0);
                    let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32,
                        (120.0 * scale) as u32).unwrap();
                    pixels.fill(tiny_skia::Color::WHITE);
                    super::super::display_list_replay::replay(&list, &mut pixels, scale);
                    assert!(pixels.pixels().iter().all(|pixel| pixel.demultiply()
                        == tiny_skia::ColorU8::from_rgba(255, 255, 255, 255)),
                        "root restriction must still clip: {restriction}, z={z}, DPR={scale}");
                }
            }
            for scale in [1.0, 2.0] {
                let html = format!("<!doctype html><style>html{{height:0;overflow:auto;background:white}}\
                    body{{margin:0;height:0}}#clip{{position:relative;height:0;overflow:hidden}}\
                    #paint{{position:absolute;top:0;width:100px;height:64px;background:red;z-index:{z}}}\
                    </style><div id=clip><div id=paint></div></div>");
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let doc = renderer.load_html_vp(&html, 400.0, 120.0);
                let list = build_display_list(&doc.root, 400.0, 120.0);
                assert!(list.commands.iter().any(|command| matches!(command,
                    PaintCmd::PushClip { rect, .. } if rect.h == 0.0)),
                    "the non-root element must retain its empty overflow clip");
                let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32,
                    (120.0 * scale) as u32).unwrap();
                pixels.fill(tiny_skia::Color::WHITE);
                super::super::display_list_replay::replay(&list, &mut pixels, scale);
                assert!(pixels.pixels().iter().all(|pixel| pixel.demultiply()
                    == tiny_skia::ColorU8::from_rgba(255, 255, 255, 255)),
                    "non-root overflow must still clip: z={z}, DPR={scale}");
            }
        }
    }

    #[test]
    fn offscreen_static_svg_is_rasterized_when_its_band_becomes_visible() {
        let html = r#"<body style="margin:0">
            <svg width="40" height="40" viewBox="0 0 40 40"><rect width="40" height="40" fill="red"/></svg>
            <div style="height:400px"></div>
            <svg width="40" height="40" viewBox="0 0 40 40"><rect width="40" height="40" fill="blue"/></svg>
        </body>"#;
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(html, 300.0, 200.0);
        let list_for = |top, bottom| {
            build_display_list_viewport(
                &doc.root,
                300.0,
                200.0,
                0.0,
                top,
                top,
                bottom,
                0,
                0,
                &std::collections::HashSet::new(),
                "",
            )
        };
        let image_count = |list: DisplayList| {
            list.commands
                .iter()
                .filter(|cmd| matches!(cmd, PaintCmd::Image { .. }))
                .count()
        };
        assert_eq!(image_count(list_for(0.0, 200.0)), 1);
        assert_eq!(image_count(list_for(400.0, 650.0)), 1);
    }

    #[test]
    fn transformed_ancestor_keeps_offscreen_svg_in_the_display_list() {
        let html = r#"<body style="margin:0">
            <div style="height:400px"></div>
            <div style="transform:translateY(-400px)">
                <svg width="40" height="40" viewBox="0 0 40 40"><rect width="40" height="40" fill="red"/></svg>
            </div>
        </body>"#;
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(html, 300.0, 200.0);
        let list = build_display_list_viewport(
            &doc.root,
            300.0,
            200.0,
            0.0,
            0.0,
            0.0,
            200.0,
            0,
            0,
            &std::collections::HashSet::new(),
            "",
        );
        assert!(
            list.commands
                .iter()
                .any(|cmd| matches!(cmd, PaintCmd::Image { .. }))
        );
    }

    #[test]
    fn one_axis_overflow_clip_preserves_visible_axis_through_transforms_and_scroll() {
        for horizontal_visible in [true, false] {
            for rotated in [false, true] {
                let (axes, dimensions, visible, clipped) = if horizontal_visible {
                    ("overflow-x:visible;overflow-y:clip", "width:0;height:40px",
                        (30.0, 50.0), (50.0, 35.0))
                } else {
                    ("overflow-x:clip;overflow-y:visible", "width:40px;height:0",
                        (50.0, 30.0), (35.0, 50.0))
                };
                let transform = if rotated { "transform:rotate(90deg);transform-origin:0 0" } else { "" };
                // Compare page replay, not the root scrollbar painted afterward
                // by Renderer::render and absent from a display-list reference.
                let html = format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white}}\
                    #outer{{position:absolute;left:20px;top:20px;width:140px;height:140px;overflow:hidden}}\
                    #inner{{position:relative;left:20px;top:20px;{dimensions};{axes};border-radius:30px;{transform}}}\
                    #paint{{position:absolute;left:-15px;top:-15px;width:80px;height:80px;background:red}}\
                    #spacer{{height:800px}}</style>\
                    <div id=outer><div id=inner><div id=paint></div></div></div><div id=spacer></div>");
                for scale in [1.0, 2.0] {
                    let mut renderer = crate::renderer::Renderer::new();
                    renderer.use_tiles = true;
                    let mut doc = renderer.load_html_vp(&html, 200.0, 200.0);
                    let mut actual = tiny_skia::Pixmap::new((200.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    for scroll in [0.0, 8.0, 32.0, 0.0] {
                        doc.scroll_y = scroll;
                        renderer.render(&mut doc, &mut actual, scale);
                        let list = build_display_list(&doc.root, 200.0, 200.0);
                        let mut expected = actual.clone();
                        expected.fill(tiny_skia::Color::WHITE);
                        super::super::display_list_replay::replay_with_scroll(&list, &mut expected, scale,
                            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, scroll);
                        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                            .position(|(a, b)| a != b)
                        {
                            let offset = index * 4;
                            panic!("retained scroll={scroll} scale={scale} horizontal_visible={horizontal_visible} rotated={rotated} first=({},{}): {:?} vs {:?}",
                                index % actual.width() as usize, index / actual.width() as usize,
                                &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
                        }
                        if scroll <= 8.0 {
                            let map = |(x, y): (f32, f32)| {
                                let (x, y) = if rotated { (80.0 - y, x) } else { (x, y) };
                                ((x * scale) as u32, ((y - scroll) * scale) as u32)
                            };
                            let (x, y) = map(visible);
                            let pixel = actual.pixel(x, y).unwrap().demultiply();
                            assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 0, 0),
                                "visible-axis paint: scale={scale} horizontal_visible={horizontal_visible} rotated={rotated}");
                            let (x, y) = map(clipped);
                            assert_eq!(actual.pixel(x, y).unwrap().demultiply(), tiny_skia::ColorU8::from_rgba(255, 255, 255, 255));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn animated_contents_opacity_does_not_prune_flattened_or_positioned_paint() {
        let html = "<style>body{margin:0;background:white}#row{display:flex;gap:8px}\
            #contents{display:contents;position:relative;z-index:40;color:#207040}\
            #contents::before{content:'';display:block;width:12px;height:24px;background:yellow}\
            #nested{display:contents}\
            #label{width:70px;height:24px;background:currentColor}\
            #positioned{position:relative;z-index:2;width:30px;height:24px;background:blue}\
            #absolute{position:absolute;left:110px;top:40px;width:30px;height:20px;background:blue}\
            #hidden{width:20px;height:24px;background:red;visibility:hidden}\
            #transparent{width:20px;height:24px;background:red;opacity:0}</style>\
            <div id=row><div id=contents><div id=nested><div id=label></div></div>\
            <div id=positioned></div><div id=absolute></div><div id=hidden></div>\
            <div id=transparent></div></div></div>";
        for scale in [1.0, 2.0] {
            let mut renderer = crate::renderer::Renderer::new();
            renderer.use_tiles = true;
            let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
            let owner = doc.get_element_by_id("contents").unwrap();
            let label = doc.get_element_by_id("label").unwrap();
            let mut actual = tiny_skia::Pixmap::new((200.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            let mut expected: Option<Vec<u8>> = None;
            for opacity in ["1", "0.5", "0", "1"] {
                doc.animation_overrides.insert(owner, vec![("opacity".into(), opacity.into())]);
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut actual, scale);
                if let Some(expected) = &expected {
                    assert_eq!(actual.data(), expected.as_slice(), "contents animation opacity={opacity} DPR={scale}");
                } else {
                    expected = Some(actual.data().to_vec());
                }
                let rect = doc.find_webcore(label).unwrap().layout.content_rect;
                let pixel = actual.pixel(((rect.x + 5.0) * scale) as u32,
                    ((rect.y + 5.0) * scale) as u32).unwrap().demultiply();
                assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()), (32, 112, 64, 255));
                assert!(actual.pixels().iter().any(|pixel| pixel.blue() == 255 && pixel.red() == 0));
                let absolute = actual.pixel((115.0 * scale) as u32,
                    (45.0 * scale) as u32).unwrap().demultiply();
                assert_eq!((absolute.red(), absolute.green(), absolute.blue(), absolute.alpha()),
                    (0, 0, 255, 255), "absolute descendant opacity={opacity} DPR={scale}");
                assert!(!actual.pixels().iter().any(|pixel| pixel.red() == 255 && pixel.green() == 0 && pixel.blue() == 0));
            }
        }
    }
}

#[cfg(test)]
mod inline_background_slice_tests {
    use super::*;

    #[test]
    fn inline_background_slice_wrapped_decorations_never_paint_union_background() {
        for rtl in [false, true] {
            for cloned in [false, true] {
                for kind in ["color", "gradient", "layers", "image"] {
                    let background = match kind {
                        "gradient" => "linear-gradient(90deg,#b4dcd0,#eeb3cb)",
                        "layers" => "linear-gradient(90deg,red,blue),linear-gradient(0deg,green,purple) #b4dcd0",
                        _ => "#b4dcd0",
                    };
                    let html = format!("<!doctype html><style>body{{margin:0;background:white;font:16px/48px 'Rune Cache Fixture'}}#host{{width:110px;direction:{}}}#owner{{border:2px solid black;border-radius:5px;padding:3px 12px;background:{background};box-decoration-break:{}}}</style><div id=host><span id=owner>One two three four five six seven eight nine.</span></div>",
                        if rtl { "rtl" } else { "ltr" }, if cloned { "clone" } else { "slice" });
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    let mut doc = renderer.load_html_vp(&html, 240.0, 600.0);
                    let id = doc.get_element_by_id("owner").unwrap();
                    if kind == "image" {
                        let owner = doc.get_box_by_id_mut(id).unwrap();
                        crate::css::apply_property(std::sync::Arc::make_mut(&mut owner.style),
                            "background-image", "url(owned-fragment-fixture)");
                        owner.bg_image_data = Some(std::sync::Arc::new([180, 220, 208, 255].repeat(4)));
                        owner.bg_image_width = 2;
                        owner.bg_image_height = 2;
                    }
                    let owner = doc.get_box_by_id(id).unwrap();
                    let fragments = owner.layout.box_fragments.clone();
                    assert!(fragments.len() > 1);
                    let mut clips = Vec::new();
                    for (index, fragment) in fragments.iter().enumerate() {
                        let (left, right) = if cloned { (true, true) } else {
                            owner.layout.inline_fragment_edges(index, rtl)
                        };
                        let layout = &owner.layout;
                        let left = if left { layout.resolved_pad_left + layout.resolved_border_left } else { 0.0 };
                        let right = if right { layout.resolved_pad_right + layout.resolved_border_right } else { 0.0 };
                        let top = layout.resolved_pad_top + layout.resolved_border_top;
                        let bottom = layout.resolved_pad_bottom + layout.resolved_border_bottom;
                        clips.push(Rect::new(fragment.x - left, fragment.y - top,
                            fragment.w + left + right, fragment.h + top + bottom));
                    }
                    let list = build_display_list(&doc.root, 240.0, 600.0);
                    let mut gradients = 0;
                    let mut images = 0;
                    let mut colors = 0;
                    for command in &list.commands {
                        match command {
                            PaintCmd::Gradient { clip, .. } => {
                                assert!(clips.contains(clip), "union gradient clip: {clip:?}");
                                gradients += 1;
                            }
                            PaintCmd::BackgroundImage { clip, .. } => {
                                assert!(clips.contains(clip), "union image clip: {clip:?}");
                                images += 1;
                            }
                            PaintCmd::FillRect { rect, color, .. } if *color == Color::rgb(180, 220, 208) => {
                                assert!(clips.contains(rect), "union color fill: {rect:?}");
                                colors += 1;
                            }
                            _ => {}
                        }
                    }
                    assert_eq!(gradients, fragments.len() * match kind { "gradient" => 1, "layers" => 2, _ => 0 });
                    assert_eq!(images, if kind == "image" { fragments.len() } else { 0 });
                    assert_eq!(colors, if kind == "gradient" { 0 } else { fragments.len() });
                    let left = clips.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
                    let right = clips.iter().map(|r| r.right()).fold(f32::NEG_INFINITY, f32::max);
                    let top = clips.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
                    let bottom = clips.iter().map(|r| r.bottom()).fold(f32::NEG_INFINITY, f32::max);
                    let gap = (top.ceil().max(0.0) as u32..bottom.floor().min(600.0) as u32)
                        .flat_map(|y| (left.ceil().max(0.0) as u32..right.floor().min(240.0) as u32).map(move |x| (x, y)))
                        .find(|&(x, y)| clips.iter().all(|r| x as f32 + 2.0 < r.x || x as f32 > r.right() + 2.0
                            || y as f32 + 2.0 < r.y || y as f32 > r.bottom() + 2.0)).expect("visible inter-fragment gap");
                    for dpr in [1u32, 2] {
                        let mut pixels = tiny_skia::Pixmap::new(240 * dpr, 600 * dpr).unwrap();
                        pixels.fill(tiny_skia::Color::WHITE);
                        // This oracle checks background coverage, deliberately excluding glyph paint.
                        super::super::display_list_replay::replay(&list, &mut pixels, dpr as f32);
                        let pixel = pixels.pixel(gap.0 * dpr, gap.1 * dpr).unwrap();
                        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 255, 255),
                            "background leaked through union gap: {kind}, rtl={rtl}, clone={cloned}, DPR={dpr}");
                        assert!(pixels.data().chunks_exact(4).any(|p| p[0] != p[1] || p[1] != p[2]),
                            "fragment backgrounds must remain painted");
                    }
                    assert_eq!(doc.get_box_by_id(id).unwrap().layout.box_fragments, fragments);
                }
            }
        }
    }

    fn node(rtl: bool) -> WebCore {
        let mut doc = crate::parse_html("<a id=subject>Text</a>");
        let id = doc.get_element_by_id("subject").unwrap();
        let node = doc.find_webcore_mut(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.display = Display::Inline;
        style.direction = if rtl { Direction::RTL } else { Direction::LTR };
        node.layout.box_fragments = vec![Rect::new(100.0, 20.0, 80.0, 16.0),
            Rect::new(20.0, 44.0, 40.0, 16.0)];
        node.layout.resolved_pad_right = 16.0;
        node.clone()
    }

    fn areas(node: &WebCore, origin: BackgroundClip, clip: BackgroundClip) -> Vec<(Rect, Rect, Rect)> {
        let mut result = Vec::new();
        assert!(inline_background_image_areas(node, origin, clip, 3.0, 7.0,
            |origin, clip, sizing, _, _| result.push((origin, clip, sizing))));
        result
    }

    #[test]
    fn inline_background_slice_exact_virtual_strip_and_clip_geometry() {
        let slice = areas(&node(false), BackgroundClip::PaddingBox, BackgroundClip::BorderBox);
        assert_eq!(slice[0].0, Rect::new(97.0, 13.0, 136.0, 16.0));
        assert_eq!(slice[1].0, Rect::new(-63.0, 37.0, 136.0, 16.0));
        assert_eq!(slice[0].1, Rect::new(97.0, 13.0, 80.0, 16.0));
        assert_eq!(slice[1].1, Rect::new(17.0, 37.0, 56.0, 16.0));
        let rtl = areas(&node(true), BackgroundClip::PaddingBox, BackgroundClip::BorderBox);
        assert_eq!(rtl[0].0, Rect::new(57.0, 13.0, 136.0, 16.0));
        assert_eq!(rtl[1].0, Rect::new(17.0, 37.0, 136.0, 16.0));
        assert_eq!(rtl[0].1.w, 96.0);
        assert_eq!(rtl[1].1.w, 40.0);
    }

    #[test]
    fn inline_background_slice_rtl_published_edges_use_storage_indices_not_strip_ranks() {
        let mut subject = node(true);
        subject.layout.box_fragments = vec![Rect::new(10.0, 20.0, 20.0, 16.0),
            Rect::new(50.0, 20.0, 30.0, 16.0), Rect::new(5.0, 44.0, 40.0, 16.0)];
        subject.layout.resolved_pad_left = 4.0;
        subject.layout.resolved_pad_right = 6.0;
        subject.layout.resolved_border_left = 1.0;
        subject.layout.resolved_border_right = 2.0;
        subject.layout.client_rect_publication = Some(Box::new(crate::types::InlineClientRectPublication {
            edge_owners: Some((2, 1)), ..Default::default()
        }));
        let expected = areas(&subject, BackgroundClip::PaddingBox, BackgroundClip::BorderBox);
        assert_eq!(expected[0].1, Rect::new(47.0, 13.0, 38.0, 16.0));
        assert_eq!(expected[1].1, Rect::new(7.0, 13.0, 20.0, 16.0));
        assert_eq!(expected[2].1, Rect::new(-3.0, 37.0, 45.0, 16.0));
        subject.layout.box_fragments.reverse();
        subject.layout.client_rect_publication.as_mut().unwrap().edge_owners = Some((0, 1));
        assert_eq!(areas(&subject, BackgroundClip::PaddingBox, BackgroundClip::BorderBox), expected,
            "remapping retained indices must preserve visual strip geometry and endpoint decoration");
    }

    #[test]
    fn inline_background_slice_origin_clip_and_visual_order_are_independent() {
        let mut subject = node(false);
        subject.layout.resolved_pad_left = 4.0;
        subject.layout.resolved_pad_top = 2.0;
        subject.layout.resolved_pad_bottom = 3.0;
        subject.layout.resolved_border_left = 1.0;
        subject.layout.resolved_border_right = 2.0;
        subject.layout.resolved_border_top = 1.0;
        subject.layout.resolved_border_bottom = 1.0;
        let result = areas(&subject, BackgroundClip::ContentBox, BackgroundClip::BorderBox);
        assert_eq!(result[0].0, Rect::new(97.0, 13.0, 120.0, 16.0));
        assert_eq!(result[0].1, Rect::new(92.0, 10.0, 85.0, 23.0));
        assert_eq!(result[1].1, Rect::new(17.0, 34.0, 58.0, 23.0));
        subject.layout.box_fragments.reverse();
        assert_eq!(areas(&subject, BackgroundClip::ContentBox, BackgroundClip::BorderBox), result,
            "stored traversal order must not replace visual strip order");
    }

    #[test]
    fn inline_background_slice_exact_image_size_and_paint_clips() {
        {
            let subject = node(false);
            let mut list = DisplayList::new();
            let auto = CssLength::Auto;
            let x = crate::css::parse_length("calc(100% - 2px)");
            let y = CssLength::Percent(50.0);
            push_node_background_image_paint(&mut list, BackgroundImagePaint {
                source: BackgroundImageSource::Raster { data: std::sync::Arc::new(vec![255; 8 * 16 * 4]),
                    width: 8, height: 16 }, ratio_only: false, resolution: 1.0,
                size: BackgroundSize::Contain, size_w: &auto, size_h: &auto,
                position_x: &x, position_y: &y, repeat: BackgroundRepeat::NoRepeat,
            }, TransformCtx { font_px: 16.0, root_font_px: 16.0, viewport_w: 240.0, viewport_h: 120.0 },
                &subject, BackgroundClip::PaddingBox, BackgroundClip::BorderBox,
                crate::types::BackgroundAttachment::Scroll, 0.0, 0.0,
                Rect::new(20.0, 20.0, 176.0, 40.0), Rect::new(20.0, 20.0, 176.0, 40.0),
                [0.0; 4], [0.0; 4], 0, crate::types::ImageRendering::Auto);
            assert_eq!(list.commands.len(), 2);
            for (index, command) in list.commands.iter().enumerate() {
                let PaintCmd::BackgroundImage { container, clip, draw_w, draw_h, pos_x, pos_y, .. } = command
                    else { panic!("expected background image command"); };
                assert_eq!((*draw_w, *draw_h), (8.0, 16.0), "must not contain-fit against union height 40");
                assert_eq!(clip.h, 16.0);
                assert_eq!(*pos_y, if index == 0 { 20.0 } else { 44.0 });
                assert_eq!(*pos_x, container.x + (container.w - 8.0) - 2.0);
                assert_eq!(container.w, 136.0);
                assert_eq!(*clip, if index == 0 { Rect::new(100.0, 20.0, 80.0, 16.0) }
                    else { Rect::new(20.0, 44.0, 56.0, 16.0) });
                if index == 0 { assert!(*pos_x > clip.right()); }
                if index == 1 { assert!(*pos_x >= 60.0 && *pos_x + *draw_w < clip.right()); }
            }
        }
    }

    #[test]
    fn inline_background_slice_strip_replay_exact_pixels_dpr_1_2() {
        let subject = node(false);
        let auto = CssLength::Auto;
        let x = crate::css::parse_length("calc(100% - 2px)");
        let y = CssLength::Percent(50.0);
        let data = std::sync::Arc::new([200, 30, 40, 255].repeat(8 * 16));
        let layer = || BackgroundImagePaint {
            source: BackgroundImageSource::Raster { data: data.clone(), width: 8, height: 16 },
            ratio_only: false, resolution: 1.0, size: BackgroundSize::Contain,
            size_w: &auto, size_h: &auto, position_x: &x, position_y: &y,
            repeat: BackgroundRepeat::NoRepeat,
        };
        let context = TransformCtx { font_px: 16.0, root_font_px: 16.0,
            viewport_w: 240.0, viewport_h: 100.0 };
        let mut sliced = DisplayList::new();
        push_node_background_image_paint(&mut sliced, layer(), context, &subject,
            BackgroundClip::PaddingBox, BackgroundClip::BorderBox,
            crate::types::BackgroundAttachment::Scroll, 0.0, 0.0,
            Rect::default(), Rect::default(), [0.0; 4], [0.0; 4], 0,
            crate::types::ImageRendering::Auto);
        // Independent oracle: paint one UNFRAGMENTED strip using the existing
        // canonical helper, then copy its two known slices into paragraph space.
        let mut canonical = DisplayList::new();
        let strip = Rect::new(0.0, 0.0, 136.0, 16.0);
        push_background_image_paint(&mut canonical, layer(), context, strip, strip,
            [0.0; 4], [0.0; 4], 0, crate::types::ImageRendering::Auto);
        for dpr in [1u32, 2] {
            let base = tiny_skia::Color::from_rgba8(29, 43, 61, 255);
            let mut actual = tiny_skia::Pixmap::new(240 * dpr, 100 * dpr).unwrap();
            actual.fill(base);
            let mut expected = actual.clone();
            let untouched = actual.data().to_vec();
            super::super::display_list_replay::replay(&sliced, &mut actual, dpr as f32);
            let mut strip_pixels = tiny_skia::Pixmap::new(136 * dpr, 16 * dpr).unwrap();
            strip_pixels.fill(base);
            super::super::display_list_replay::replay(&canonical, &mut strip_pixels, dpr as f32);
            for (destination_x, destination_y, width, source_x) in [(100, 20, 80, 0), (20, 44, 56, 80)] {
                for row in 0..16 * dpr {
                    let source = ((row * 136 * dpr + source_x * dpr) * 4) as usize;
                    let destination = (((destination_y * dpr + row) * 240 * dpr
                        + destination_x * dpr) * 4) as usize;
                    let bytes = (width * dpr * 4) as usize;
                    expected.data_mut()[destination..destination + bytes]
                        .copy_from_slice(&strip_pixels.data()[source..source + bytes]);
                }
            }
            assert!(actual.data() == expected.data(), "DPR={dpr}, first differing byte={:?}",
                actual.data().iter().zip(expected.data()).position(|(a, b)| a != b));
            assert!(actual.data() != untouched.as_slice(), "fixture must paint visible image ink");
        }
    }

    #[test]
    fn inline_background_slice_wrapped_link_records_per_fragment_without_layout_mutation() {
        for attachment in ["scroll", "fixed", "local"] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let html = format!("<style>html{{scrollbar-width:none}}body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}\
                p{{width:210px}}a{{padding:0 1em 0 0;\
                background:url('about:blank#neutral-icon')right .1em center/9px no-repeat;\
                background-size:contain;background-attachment:{attachment}}}.kern{{margin-right:-.2em}}</style>\
                <p>Author, Person. <span><a id=subject>A neutral article title with a wrapping inline background icon<span class=kern></span>\"</a></span>. Journal.</p>");
            let mut doc = renderer.load_html_vp(&html, 400.0, 240.0);
            let id = doc.get_element_by_id("subject").unwrap();
            let subject = doc.find_webcore_mut(id).unwrap();
            subject.bg_image_data = Some(std::sync::Arc::new(vec![255; 8 * 16 * 4]));
            subject.bg_image_width = 8;
            subject.bg_image_height = 16;
            assert_eq!(subject.layout.resolved_pad_right, 16.0);
            let fragments = subject.layout.box_fragments.clone();
            let geometry = (subject.layout.content_rect, subject.layout.padding_rect, subject.layout.border_rect);
            assert!(fragments.len() >= 2, "fixture must actually wrap");
            let list = build_display_list(&doc.root, 400.0, 240.0);
            let images: Vec<_> = list.commands.iter().filter_map(|command| match command {
                PaintCmd::BackgroundImage { container, clip, draw_h, .. } => Some((*container, *clip, *draw_h)),
                _ => None,
            }).collect();
            if attachment == "scroll" {
                assert_eq!(images.len(), fragments.len());
                for (container, clip, height) in images {
                    assert!(height < geometry.0.h, "must not size against multi-line union");
                    assert!(clip.h < geometry.0.h, "paint clips must not cover the gaps between line fragments");
                    assert!(container.h < geometry.0.h);
                }
            } else {
                assert_eq!(images.len(), 1, "fixed/local retain their existing coordinate path");
                // Fixed images use the viewport positioning area, not the
                // multi-line owner union; their painting clip stays on the owner.
                let positioning_area = if attachment == "fixed" {
                    Rect::new(0.0, 0.0, 400.0, 240.0)
                } else {
                    geometry.1
                };
                assert_eq!(images[0].0, positioning_area);
                assert_eq!(images[0].1, geometry.2);
            }
            let subject = doc.find_webcore(id).unwrap();
            assert_eq!(subject.layout.box_fragments, fragments);
            assert_eq!((subject.layout.content_rect, subject.layout.padding_rect, subject.layout.border_rect), geometry);
        }
    }

    #[test]
    fn inline_background_slice_fixed_local_keep_exact_coordinate_commands_and_pixels() {
        let subject = node(false);
        let auto = CssLength::Auto;
        let x = CssLength::Percent(100.0);
        let y = CssLength::Percent(50.0);
        let data = std::sync::Arc::new([200, 30, 40, 255].repeat(8 * 16));
        let layer = || BackgroundImagePaint {
            source: BackgroundImageSource::Raster { data: data.clone(), width: 8, height: 16 },
            ratio_only: false, resolution: 1.0, size: BackgroundSize::Contain,
            size_w: &auto, size_h: &auto, position_x: &x, position_y: &y,
            repeat: BackgroundRepeat::NoRepeat,
        };
        let context = TransformCtx { font_px: 16.0, root_font_px: 16.0,
            viewport_w: 240.0, viewport_h: 100.0 };
        for attachment in [crate::types::BackgroundAttachment::Fixed, crate::types::BackgroundAttachment::Local] {
            for (sx, sy) in [(0.0, 0.0), (3.0, 7.0), (1.25, 2.5)] {
                let origin = Rect::new(20.0 - sx, 20.0 - sy, 176.0, 40.0);
                let clip = Rect::new(18.0 - sx, 18.0 - sy, 180.0, 44.0);
                let mut actual = DisplayList::new();
                let mut canonical = DisplayList::new();
                push_node_background_image_paint(&mut actual, layer(), context, &subject,
                    BackgroundClip::PaddingBox, BackgroundClip::BorderBox, attachment,
                    sx, sy, origin, clip, [0.0; 4], [0.0; 4], 0, crate::types::ImageRendering::Auto);
                push_background_image_paint(&mut canonical, layer(), context, origin, clip,
                    [0.0; 4], [0.0; 4], 0, crate::types::ImageRendering::Auto);
                assert_eq!(actual.commands, canonical.commands, "attachment={attachment:?} offset=({sx},{sy})");
                for dpr in [1u32, 2] {
                    let mut a = tiny_skia::Pixmap::new(240 * dpr, 100 * dpr).unwrap();
                    a.fill(tiny_skia::Color::from_rgba8(29, 43, 61, 255));
                    let mut b = a.clone();
                    super::super::display_list_replay::replay(&actual, &mut a, dpr as f32);
                    super::super::display_list_replay::replay(&canonical, &mut b, dpr as f32);
                    assert!(a.data() == b.data(), "attachment={attachment:?} offset=({sx},{sy}) DPR={dpr}");
                }
            }
        }
    }

    #[test]
    fn inline_background_slice_single_fragment_and_noninline_keep_existing_path() {
        let mut subject = node(false);
        subject.layout.box_fragments.truncate(1);
        assert!(!inline_background_image_areas(&subject, BackgroundClip::PaddingBox,
            BackgroundClip::BorderBox, 0.0, 0.0, |_, _, _, _, _| panic!("unexpected callback")));
        subject = node(false);
        std::sync::Arc::make_mut(&mut subject.style).display = Display::InlineBlock;
        assert!(!inline_background_image_areas(&subject, BackgroundClip::PaddingBox,
            BackgroundClip::BorderBox, 0.0, 0.0, |_, _, _, _, _| panic!("unexpected callback")));
    }
}

#[cfg(test)]
mod static_stacking_candidate_tests {
    use super::*;

    #[test]
    fn static_stacking_candidates_paint_once_at_zero_level_with_nested_z_isolation() {
        for effect in ["transform:translateZ(0)", "opacity:.8", "filter:brightness(1)", "isolation:isolate"] {
            for unused_z in [-7, 7] {
                let html = format!("<style>body{{margin:0}}#host{{position:relative;width:200px;height:100px}}\
                    #overlay{{position:absolute;inset:0;background:red}}\
                    #card{{{effect};z-index:{unused_z};width:200px;height:100px}}\
                    #link{{display:block;position:relative;width:200px;height:100px;background:blue}}\
                    #inside{{position:absolute;left:20px;top:20px;width:40px;height:40px;z-index:99;background:yellow}}\
                    #negative{{position:absolute;left:80px;top:0;width:30px;height:30px;z-index:-2;background:magenta}}\
                    #positive{{position:absolute;left:35px;top:35px;width:20px;height:20px;z-index:2;background:lime}}\
                    </style><div id=host><div id=overlay></div><div><div id=card>\
                    <a id=link href='/booking'><span id=inside></span></a></div></div>\
                    <div id=negative></div><div id=positive></div></div>");
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&html);
                for width in [240.0, 220.0, 240.0] {
                    renderer.layout_engine().layout(&mut doc, width);
                    let card = doc.get_element_by_id("card").unwrap();
                    let list = build_display_list(&doc.root, width, 160.0);
                    assert_eq!(list.commands.iter().filter(|command| matches!(command,
                        PaintCmd::BeginStackingContext { node_id, z_index: 0 } if *node_id == card)).count(), 1,
                        "static context is recorded once at level zero: {effect}, z={unused_z}");
                    assert_eq!(list.commands.iter().filter(|command| matches!(command,
                        PaintCmd::FillRect { color, .. } if *color == Color::rgb(0, 0, 255))).count(), 1,
                        "deferral must not duplicate normal-flow paint: {effect}");
                    for scale in [1.0, 2.0] {
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (160.0 * scale) as u32).unwrap();
                        super::super::display_list_replay::replay_with_scroll(&list, &mut pixels, scale,
                            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, 0.0);
                        let blue: [u8; 4] = if effect == "opacity:.8" { [51, 0, 204, 255] } else { [0, 0, 255, 255] };
                        let yellow: [u8; 4] = if effect == "opacity:.8" { [255, 204, 0, 255] } else { [255, 255, 0, 255] };
                        for ((x, y), expected) in [((10.0, 10.0), blue), ((25.0, 25.0), yellow),
                            ((40.0, 40.0), [0, 255, 0, 255]), ((90.0, 15.0), blue)]
                        {
                            let pixel = pixels.pixel((x * scale) as u32, (y * scale) as u32).unwrap();
                            let actual = [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()];
                            for (actual, expected) in actual.into_iter().zip(expected) {
                                assert!((i16::from(actual) - i16::from(expected)).abs() <= 1,
                                    "paint order/compositing: {effect}, z={unused_z}, width={width}, DPR={scale}, ({x},{y})");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod z_subtree_index_tests {
    use super::*;

    #[test]
    fn positive_z_index_propagates_without_reclassifying_ordinary_ancestors() {
        struct Restore(usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                STACKING_DISPLAY_RESOLUTIONS.with(|count| count.set(self.0));
            }
        }
        let _restore = Restore(STACKING_DISPLAY_RESOLUTIONS.with(|count| count.replace(0)));
        let mut node = WebCore::new("div");
        std::sync::Arc::make_mut(&mut node.style).display = Display::Block;
        std::sync::Arc::make_mut(&mut node.style).opacity = 0.5;
        for _ in 0..16 {
            let mut parent = WebCore::new("div");
            std::sync::Arc::make_mut(&mut parent.style).display = Display::Block;
            parent.children.push(node);
            node = parent;
        }
        let actual = recording_z_subtrees(&node);
        let classifications = STACKING_DISPLAY_RESOLUTIONS.with(std::cell::Cell::get);
        assert_eq!(actual.len(), 17);
        assert!(actual.values().all(|has_z| *has_z));
        assert_eq!(classifications, 1, "only the leaf needs classification");

        node.tag = "::before".into();
        let actual = recording_z_subtrees(&node);
        assert_eq!(actual.get(&(&node as *const WebCore as usize)), Some(&false),
            "a pseudo boundary must still stop descendant propagation");
        std::sync::Arc::make_mut(&mut node.style).opacity = 0.5;
        let actual = recording_z_subtrees(&node);
        assert!(actual.values().all(|has_z| *has_z),
            "a pseudo boundary's own stacking context must still participate");
    }

    #[test]
    fn empty_z_index_classifies_each_node_once_with_identical_entries() {
        struct Restore(usize, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                STACKING_DISPLAY_RESOLUTIONS.with(|count| count.set(self.0));
                Z_SUBTREE_WORK.with(|work| work.set(self.1));
            }
        }
        fn reference(node: &WebCore, index: &mut std::collections::HashMap<usize, bool>) -> bool {
            let mut descendants = false;
            for child in node.rendered_children() { descendants |= reference(child, index); }
            let has_z = node.used_display() != Display::None
                && (is_stacking_order_candidate(node)
                    || (!creates_stacking_context(node)
                        && !matches!(node.tag.as_str(), "::before" | "::after") && descendants));
            index.insert(node as *const WebCore as usize, has_z);
            has_z
        }
        let _restore = Restore(
            STACKING_DISPLAY_RESOLUTIONS.with(|count| count.replace(0)),
            Z_SUBTREE_WORK.with(|work| work.replace([0; 2])),
        );
        let block = || {
            let mut node = WebCore::new("div");
            std::sync::Arc::make_mut(&mut node.style).display = Display::Block;
            node
        };
        let mut root = block();
        root.children = (0..16).map(|_| block()).collect();
        let nodes = node_count(&root);
        let mut expected = std::collections::HashMap::new();
        reference(&root, &mut expected);
        assert_eq!(STACKING_DISPLAY_RESOLUTIONS.with(std::cell::Cell::get), 2 * nodes);
        STACKING_DISPLAY_RESOLUTIONS.with(|count| count.set(0));
        let actual = recording_z_subtrees(&root);
        assert_eq!(actual, expected);
        assert_eq!(actual.len(), nodes);
        assert!(actual.values().all(|has_z| !has_z));
        assert_eq!(STACKING_DISPLAY_RESOLUTIONS.with(std::cell::Cell::get), nodes);
        assert_eq!(Z_SUBTREE_WORK.with(std::cell::Cell::get), [nodes, 0]);
    }

    fn baseline<T>(record: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { Z_SUBTREE_BASELINE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(Z_SUBTREE_BASELINE.with(|flag| flag.replace(true)));
        record()
    }

    fn node_count(node: &WebCore) -> usize {
        1 + node.effective_children().iter().map(|child| node_count(child)).sum::<usize>()
    }

    fn record(renderer: &mut super::super::Renderer, doc: &crate::types::Document) -> DisplayList {
        build_display_list_viewport_with_selection(&doc.root, 240.0, 200.0,
            doc.scroll_x, doc.scroll_y, 0.0, 1200.0, doc.hovered_box, doc.active_box,
            &doc.visited_urls, &doc.base_url, Some(&mut renderer.font_system as *mut _), &[])
    }

    #[test]
    fn empty_z_subtree_index_has_linear_visits_and_zero_collector_expansions() {
        let mut renderer = super::super::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let html = format!("<style>body{{margin:0}}div{{padding:1px}}</style>{}leaf{}",
            "<div>".repeat(64), "</div>".repeat(64));
        let doc = renderer.load_html_vp(&html, 240.0, 200.0);
        Z_SUBTREE_WORK.with(|work| work.set([0; 2]));
        let optimized = record(&mut renderer, &doc);
        assert_eq!(Z_SUBTREE_WORK.with(|work| work.get()), [node_count(&doc.root), 0]);
        Z_SUBTREE_WORK.with(|work| work.set([0; 2]));
        let original = baseline(|| record(&mut renderer, &doc));
        let work = Z_SUBTREE_WORK.with(|work| work.get());
        assert_eq!(work[0], 0);
        assert!(work[1] > node_count(&doc.root) * 8, "baseline must expose repeated deep walks: {work:?}");
        assert_eq!(optimized.commands, original.commands);
        assert_eq!(optimized.fixed_commands, original.fixed_commands);
    }

    #[test]
    fn empty_z_subtree_index_preserves_shadow_slots_scroll_and_stacking_commands_and_pixels() {
        let mut renderer = super::super::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let html = "<style>html{scrollbar-width:none}body{margin:0;background:white}\
            #outer{width:220px;height:140px;overflow:auto;position:relative}\
            #inner{width:260px;height:90px;overflow:auto;position:relative}\
            .negative{position:relative;z-index:-2;background:red;height:15px}\
            .auto{position:relative;background:green;height:20px}\
            .positive{position:absolute;left:30px;top:35px;z-index:3;background:blue;width:60px;height:20px}\
            .boundary{opacity:.6;position:relative;height:25px}\
            .boundary::before{content:'pseudo';position:relative;z-index:2}\
            #host{display:block;height:80px}#spacer{height:900px}\
            </style><div id=outer><div id=inner><div class=negative>negative</div>\
            <div class=auto>auto<div class=positive>positive</div></div>\
            <div class=boundary><span style='position:relative;z-index:1'>inside boundary</span></div>\
            <div style='transform:translateX(2px)'>transform boundary\
            <span style='position:relative;z-index:4'>nested z</span></div>\
            <div><div class=negative>negative-only branch</div></div>\
            <div style='height:200px'>inner tail</div></div>\
            <x-host id=host><template shadowrootmode=open><style>\
            section{position:relative;background:#ddd}slot{display:contents}\
            .shadow-z{position:relative;z-index:2;background:#acf}\
            </style><section><slot name=content></slot><div class=shadow-z>shadow z</div></section>\
            </template><span slot=content style='position:relative;z-index:1'>assigned slot</span>\
            <span>unassigned light child</span></x-host>\
            <div style='height:250px'>outer tail</div></div>\
            <div style='position:fixed;right:0;top:0;background:#fac'>fixed</div><div id=spacer></div>";
        let mut doc = renderer.load_html_vp(html, 240.0, 200.0);
        let host = doc.get_element_by_id("host").unwrap();
        assert!(doc.get_node(host).unwrap().shadow_root.is_some(), "fixture must use a real shadow tree");
        let outer = doc.get_element_by_id("outer").unwrap();
        let inner = doc.get_element_by_id("inner").unwrap();
        for offset in [0.0, 18.0, 70.0, 0.0] {
            doc.find_webcore_mut(outer).unwrap().layout.scroll_top = offset;
            let inner_node = doc.find_webcore_mut(inner).unwrap();
            inner_node.layout.scroll_top = offset;
            inner_node.layout.scroll_left = offset.min(20.0);
            let optimized = record(&mut renderer, &doc);
            let original = baseline(|| record(&mut renderer, &doc));
            assert!(!optimized.commands.is_empty());
            assert!(optimized.commands.iter().any(|command| matches!(command,
                PaintCmd::Text { text, .. } if text.contains("assigned slot"))),
                "fixture must paint assigned light content through its slot");
            assert!(optimized.commands.iter().any(|command| matches!(command,
                PaintCmd::Text { text, .. } if text.contains("shadow z"))),
                "fixture must paint shadow-owned positioned content");
            assert!(!optimized.commands.iter().any(|command| matches!(command,
                PaintCmd::Text { text, .. } if text.contains("unassigned light child"))),
                "unassigned light content must not enter the composed paint tree");
            assert_eq!(optimized.commands, original.commands, "inner scroll={offset}");
            assert_eq!(optimized.fixed_commands, original.fixed_commands, "inner scroll={offset}");
            for scale in [1.0, 2.0] {
                let mut actual = tiny_skia::Pixmap::new((240.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                let mut expected = actual.clone();
                super::super::display_list_replay::replay_with_scroll(&optimized, &mut actual, scale,
                    &mut renderer.font_system, &mut renderer.swash_cache, doc.scroll_x, doc.scroll_y);
                super::super::display_list_replay::replay_with_scroll(&original, &mut expected, scale,
                    &mut renderer.font_system, &mut renderer.swash_cache, doc.scroll_x, doc.scroll_y);
                assert_eq!(actual.data(), expected.data(), "inner scroll={offset} DPR={scale}");
                assert!(actual.pixels().iter().any(|pixel| pixel.alpha() != 0));
            }
        }
    }
}
