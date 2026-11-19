//! Native SVG rasterization.

use crate::renderer::raster_guard::{checked_invert, GuardedDraw, GuardedMaskDraw};
use super::filter_color::FilterColorSpace;
use super::geometry::{
    AlignX, AlignY, PreserveAspectRatio, SvgViewBox, intrinsic_size,
    parse_preserve_aspect_ratio, parse_view_box,
};
use super::path::{
    measure_path, number, number_list, parse_path_data, parse_transform_list,
};
use super::tree::SvgContent;
use super::{SvgDocument, SvgElementKind, SvgNode, parse_svg_document};
use crate::canvas::{
    FontStyle, FontWeight, Matrix, TextAlign, TextBaseline,
};
#[cfg(test)]
use crate::canvas::{Canvas, Font, TinySkiaCanvas};
use crate::css::{
    AttrOp, Combinator, CssRule, CssSelector, Declarations, SelectorPart, parse_color,
    parse_declarations_important,
    parse_stylesheet,
};
// Substituted identifier escapes decode, as in ordinary declarations.
use crate::css::apply::resolve_var_references_decoding_escapes as resolve_var_references;
use crate::svg::animation::{WEBCORE_ANIMATED_ATTR_NS, WEBCORE_ANIMATED_ATTR_PREFIX};
use crate::svg::condition;
use crate::types::{
    Color, Direction, Overflow, SPECIFIED_SVG_FILL, SPECIFIED_SVG_STROKE,
    SPECIFIED_SVG_STROKE_WIDTH, SPECIFIED_SVG_FLOOD_COLOR, SPECIFIED_SVG_FLOOD_OPACITY, WebCore,
};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};
use tiny_skia::{
    FillRule, GradientStop as SkGradientStop, LineCap, LineJoin, LinearGradient, Mask, MaskType,
    Paint, Path, PathBuilder, Pixmap, PixmapPaint, PixmapRef, Point as SkPoint,
    PremultipliedColorU8, RadialGradient, SpreadMode, Stroke, StrokeDash, Transform,
};
use webcanvas::fonts::{FontSynthesis, GlyphRasterCache, GlyphRasterOptions};

#[path = "text_whitespace.rs"]
mod text_whitespace;

thread_local! {
    static SVG_TEXT_SYSTEM: RefCell<Option<(cosmic_text::FontSystem, GlyphRasterCache)>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static SVG_ZERO_OPACITY_ELISION_DISABLED: Cell<bool> = const { Cell::new(false) };
    static SVG_CONTAINER_PAINT_OPERATIONS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static SVG_FILTER_COPIED_BYTES: Cell<usize> = const { Cell::new(0) };
    static SVG_FILTER_ALPHA_BUILDS: Cell<usize> = const { Cell::new(0) };
}

fn elide_zero_opacity_container(opacity: f32) -> bool {
    #[cfg(test)]
    if SVG_ZERO_OPACITY_ELISION_DISABLED.with(Cell::get) {
        return false;
    }
    opacity == 0.0
}

struct SvgTextSystem(Option<(cosmic_text::FontSystem, GlyphRasterCache)>);

struct BorrowedSvgText<'a> {
    fonts: &'a mut cosmic_text::FontSystem,
    swash: GlyphRasterCache,
}

struct SvgShapedText {
    buffer: cosmic_text::Buffer,
    options: HashMap<fontdb::ID, GlyphRasterOptions>,
}

type SvgTextShapes = HashMap<(String, u32, u32), SvgShapedText>;

// Match the existing Canvas text line box; the shared canvas API exposes no metrics constant.
const SVG_CANVAS_LINE_HEIGHT_FACTOR: f32 = 1.3;

/// SVG positions are in user units; only uniform positive scales use bitmaps.
/// Other transforms and strokes share the same resolved outline resources.
struct SvgTextCanvas<'a> {
    pixmap: &'a mut Pixmap,
    fonts: &'a mut cosmic_text::FontSystem,
    cache: &'a mut GlyphRasterCache,
    request: crate::fonts::FontRequest,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    family: String,
    size: f32,
    shapes: SvgTextShapes,
    transform: Transform,
    alpha: f32,
    align: TextAlign,
    baseline: TextBaseline,
    fill: crate::canvas::Color,
    stroke: crate::canvas::Color,
    stroke_geometry: Stroke,
    /// Preserved-tab interval source; `None` when tabs were converted or collapsed.
    tab_size: Option<crate::types::TabSize>,
}

impl<'a> SvgTextCanvas<'a> {
    fn new(pixmap: &'a mut Pixmap, fonts: &'a mut cosmic_text::FontSystem,
        cache: &'a mut GlyphRasterCache, state: &PaintState) -> Self {
        Self { pixmap, fonts, cache, request: state.font_request,
            features: state.font_features.clone(),
            family: state.font_family.clone(), size: state.font_size * state.font_size_adjust_scale,
            shapes: HashMap::new(),
            tab_size: (state.css_white_space && state.white_space.preserves_tabs())
                .then(|| state.tab_size.clone()),
            transform: Transform::identity(), alpha: 1.0, align: TextAlign::Start,
            baseline: TextBaseline::Alphabetic, fill: to_canvas_color(Color::BLACK),
            stroke: to_canvas_color(Color::BLACK),
            stroke_geometry: Self::stroke_geometry(state) }
    }

    fn stroke_geometry(state: &PaintState) -> Stroke {
        Stroke {
            width: state.stroke_width, line_cap: state.stroke_linecap,
            line_join: state.stroke_linejoin, miter_limit: state.stroke_miterlimit,
            dash: state.stroke_dasharray.as_ref().and_then(|values| {
                let basis = length_reference(LengthAxis::Normalized, state);
                prepare_svg_dash(values, &state.stroke_dashoffset,
                    |value| resolve_path_distance(value, state, basis, 1.0) as f32)
            }),
        }
    }

    fn set_transform(&mut self, transform: Matrix) { self.transform = transform.to_tiny_skia(); }
    fn set_global_alpha(&mut self, alpha: f32) { self.alpha = alpha.clamp(0.0, 1.0); }
    fn set_text_align(&mut self, align: TextAlign) { self.align = align; }
    fn set_text_baseline(&mut self, baseline: TextBaseline) { self.baseline = baseline; }
    fn set_fill_color(&mut self, color: crate::canvas::Color) { self.fill = color; }
    fn set_stroke_color(&mut self, color: crate::canvas::Color) { self.stroke = color; }
    fn set_line_width(&mut self, width: f32) { self.stroke_geometry.width = width; }

    fn shape(&mut self, text: &str, scale: f32) -> SvgShapedText {
        let family = crate::layout::inline_layout::resolve_css_family(self.fonts, &self.family);
        let mut attrs = cosmic_text::Attrs::new().family(family.as_family())
            .weight(self.request.weight).style(self.request.style);
        if let Some(features) = &self.features {
            attrs = attrs.font_features((**features).clone());
        }
        let spans = crate::layout::inline_layout::resolved_css_font_spans(
            self.fonts, text, &self.family, &attrs, self.request.synthesis);
        for span in &spans {
            crate::fonts::prepare_variable_weight(self.fonts, &span.attrs.as_attrs());
        }
        let mut buffer = cosmic_text::Buffer::new(self.fonts,
            cosmic_text::Metrics::new(self.size, self.size * SVG_CANVAS_LINE_HEIGHT_FACTOR).scale(scale));
        buffer.set_rich_text(
            spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
            &attrs, cosmic_text::Shaping::Advanced, None);
        buffer.shape_until_scroll(self.fonts, false);
        let mut options = HashMap::new();
        for glyph in buffer.layout_runs().flat_map(|run| run.glyphs.iter()) {
            options.entry(glyph.font_id).or_insert_with(|| {
                let key = glyph.physical((0.0, 0.0), 1.0).cache_key;
                let resolved = crate::layout::inline_layout::resolve_shaped_glyph_synthesis(self.fonts,
                    key, &spans, self.request.weight, self.request.style, self.request.synthesis);
                trace_svg_shaped_face(self.fonts, &self.family, self.request, key, &spans, resolved);
                resolved
            });
        }
        SvgShapedText { buffer, options }
    }

    fn take_shape(&mut self, text: &str, scale: f32) -> SvgShapedText {
        self.shapes.remove(&(text.to_string(), scale.to_bits(), self.size.to_bits()))
            .unwrap_or_else(|| self.shape(text, scale))
    }

    /// Preserved-tab interval and 0.5ch minimum, with `spacing` added to each space.
    fn tab_stop(&mut self, spacing: f32) -> Option<(f32, f32)> {
        let interval = match self.tab_size.clone()? {
            crate::types::TabSize::Number(number) => number * (self.measure_text(" ").width + spacing),
            crate::types::TabSize::Length(length) => length.resolve(self.size, 0.0, self.size),
        }.max(0.0);
        Some((interval, 0.5 * self.measure_text("0").width))
    }

    /// Tab-free segments with their offsets from the text start, plus the total
    /// advance. The shaper's fixed tab stops never see a preserved tab.
    fn tab_segments(&mut self, text: &str) -> Option<(Vec<(std::ops::Range<usize>, f32)>, f32)> {
        if !text.contains('\t') { return None; }
        let (interval, minimum) = self.tab_stop(0.0)?;
        let (mut segments, mut cursor, mut start) = (Vec::new(), 0.0, 0);
        for (index, _) in text.match_indices('\t').chain([(text.len(), "")]) {
            if start < index {
                segments.push((start..index, cursor));
                cursor += self.measure_text(&text[start..index]).width;
            }
            if index < text.len() {
                cursor += crate::layout::inline_layout::tab_stop_advance(cursor, interval, minimum);
            }
            start = index + 1;
        }
        Some((segments, cursor))
    }

    fn measure_text(&mut self, text: &str) -> crate::canvas::TextMetrics {
        if let Some((_, width)) = self.tab_segments(text) {
            return crate::canvas::TextMetrics { width, ..Default::default() };
        }
        let shaped = self.take_shape(text, 1.0);
        let width = shaped.buffer.layout_runs().next().map_or(0.0, |run| run.line_w);
        self.shapes.insert((text.to_string(), 1.0_f32.to_bits(), self.size.to_bits()), shaped);
        crate::canvas::TextMetrics { width, ..Default::default() }
    }

    fn line_edges(&mut self, shaped: &SvgShapedText, baseline: f32) -> (f32, f32) {
        let first_glyph = shaped.buffer.layout_runs().next()
            .and_then(|run| run.glyphs.first().map(|glyph| (glyph.font_id, glyph.font_weight, glyph.font_size)));
        first_glyph
            .and_then(|(id, weight, size)| self.fonts.get_font(id, weight)
                .and_then(|font| crate::fonts::em_line_metrics(font.metrics()))
                .map(|(ascent, descent, _)| (ascent * size, descent * size)))
            .or_else(|| shaped.buffer.lines.first()
                .and_then(|line| line.layout_opt())
                .and_then(|layout| layout.first())
                .map(|line| (line.max_ascent, line.max_descent.abs())))
            .unwrap_or((baseline, 0.0))
    }

    fn line_top(&self, y: f32, scale: f32, baseline: f32, ascent: f32, descent: f32) -> f32 {
        y * scale - match self.baseline {
            TextBaseline::Top => baseline - ascent,
            TextBaseline::Hanging => baseline - 0.8 * ascent,
            TextBaseline::Middle => self.size * SVG_CANVAS_LINE_HEIGHT_FACTOR * scale / 2.0,
            TextBaseline::Alphabetic => baseline,
            TextBaseline::Ideographic | TextBaseline::Bottom => baseline + descent,
        }
    }

    /// SVG 2 §8.10: accumulate full glyph cells with the line's baseline
    /// and transform, including advances that have no visible outline.
    fn glyph_cells(&mut self, text: &str, x: f32, y: f32, advance: Option<f32>) -> Option<tiny_skia::Rect> {
        let shaped = self.take_shape(text, 1.0);
        let (width, baseline) = shaped.buffer.layout_runs().next()
            .map_or((0.0, 0.0), |run| (run.line_w, run.line_y));
        let width = advance.unwrap_or(width);
        let x = x - match self.align {
            TextAlign::Center => width / 2.0,
            TextAlign::End | TextAlign::Right => width,
            _ => 0.0,
        };
        let (ascent, descent) = self.line_edges(&shaped, baseline);
        // The ordinary SVG layout box rounds each font edge to a user unit.
        let y = self.line_top(y, 1.0, baseline, ascent, descent) + baseline - ascent.round();
        let cells = tiny_skia::Rect::from_xywh(x, y, width, ascent.round() + descent.round())
            .and_then(|cell| cell.transform(self.transform));
        self.shapes.insert((text.to_string(), 1.0_f32.to_bits(), self.size.to_bits()), shaped);
        cells
    }

    fn fill_text(&mut self, text: &str, x: f32, y: f32) { self.draw(text, x, y, false, None); }
    fn stroke_text(&mut self, text: &str, x: f32, y: f32) { self.draw(text, x, y, true, None); }

    fn draw(&mut self, text: &str, x: f32, y: f32, stroked: bool,
        stroke_bounds: Option<&Cell<Option<tiny_skia::Rect>>>) {
        // css-fonts-4 §4.9: text whose matched face is in its font-display
        // block period paints invisibly; layout (measure_text) is unchanged.
        // Only a document font system publishes block periods, so SVG text
        // painted with the standalone system never blocks.
        if stroke_bounds.is_none()
            && crate::fonts::font_display::hides_text_for(Some(&mut *self.fonts as *mut _), &self.family,
            self.request.weight.0, self.request.style, fontdb::Stretch::Normal, Some(text)) {
            return;
        }
        if let Some((segments, width)) = self.tab_segments(text) {
            let align = std::mem::replace(&mut self.align, TextAlign::Start);
            let origin = x - match align {
                TextAlign::Center => width / 2.0,
                TextAlign::End | TextAlign::Right => width,
                _ => 0.0,
            };
            for (range, offset) in segments {
                self.draw(&text[range], origin + offset, y, stroked, stroke_bounds);
            }
            self.align = align;
            return;
        }
        let bitmap = !stroked && self.transform.kx == 0.0 && self.transform.ky == 0.0
            && self.transform.sx > 0.0 && self.transform.sx == self.transform.sy;
        let scale = if bitmap { self.transform.sx } else { 1.0 };
        let mut shaped = self.take_shape(text, scale);
        let (width, baseline) = shaped.buffer.layout_runs().next()
            .map_or((0.0, 0.0), |run| (run.line_w, run.line_y));
        let x = x * scale - match self.align {
            TextAlign::Center => width / 2.0,
            TextAlign::End | TextAlign::Right => width,
            _ => 0.0,
        };
        // css-inline-3 §4.1 baseline tables from the font's ascent and
        // descent: `text-before-edge` (Top) is the ascent edge,
        // `text-after-edge`/`ideographic` the descent edge, and `hanging`
        // falls back to 80% of the ascent, as Blink does without a BASE
        // table. `y` becomes the line top: the baseline sits `baseline`
        // below it.
        // The first glyph's face gives the edges, read as every other face
        // metric is (`fonts::em_line_metrics`: a positive descender is still
        // a depth below the baseline, as CoreText and Chrome read it;
        // cosmic-text's own `max_descent` keeps the sign).
        let (ascent, descent) = self.line_edges(&shaped, baseline);
        let y = self.line_top(y, scale, baseline, ascent, descent);
        let color = if stroked { self.stroke } else { self.fill };
        let alpha = (f32::from(color.a) * self.alpha).round() as u8;
        if bitmap {
            crate::canvas::text::blit_shaped_buffer_resolved(self.pixmap, self.fonts, self.cache,
                &mut |_, key| shaped.options.get(&key.font_id).copied().unwrap_or_default(),
                &mut shaped.buffer, x + self.transform.tx, blit_line_top(y + self.transform.ty, baseline),
                cosmic_text::Color::rgba(color.r, color.g, color.b, alpha), None);
        } else {
            let mut path = PathBuilder::new();
            let mut bitmaps = Vec::new();
            for run in shaped.buffer.layout_runs() {
                for glyph in run.glyphs {
                    let physical = glyph.physical((0.0, run.line_y), 1.0);
                    let options = shaped.options.get(&glyph.font_id).copied().unwrap_or_default();
                    let rasterizable = crate::renderer::display_list_replay::glyph_rasterizable(physical.cache_key);
                    let color_bitmap = !stroked && rasterizable && self.cache.image(self.fonts, physical.cache_key, options)
                        .as_ref().is_some_and(|image| image.content == cosmic_text::SwashContent::Color);
                    let mut key = physical.cache_key;
                    key.flags.insert(cosmic_text::CacheKeyFlags::DISABLE_HINTING);
                    let outline = if color_bitmap { None } else { self.cache.outline(self.fonts, key, options) };
                    if let Some(commands) = outline {
                        let ox = x + glyph.x + glyph.font_size * glyph.x_offset;
                        let oy = y + run.line_y + glyph.y - glyph.font_size * glyph.y_offset;
                        for command in commands {
                            use swash::zeno::Command;
                            match *command {
                                Command::MoveTo(p) => path.move_to(ox + p.x, oy - p.y),
                                Command::LineTo(p) => path.line_to(ox + p.x, oy - p.y),
                                Command::QuadTo(c, p) => path.quad_to(ox + c.x, oy - c.y, ox + p.x, oy - p.y),
                                Command::CurveTo(a, b, p) => path.cubic_to(ox + a.x, oy - a.y,
                                    ox + b.x, oy - b.y, ox + p.x, oy - p.y),
                                Command::Close => path.close(),
                            }
                        }
                    } else if !stroked && rasterizable {
                        if let Some(image) = self.cache.image(self.fonts, physical.cache_key, options).as_ref() {
                            bitmaps.push((physical, image.clone()));
                        }
                    }
                }
            }
            let mut paint = Paint::default();
            paint.set_color_rgba8(color.r, color.g, color.b, alpha);
            if let Some(path) = path.finish() {
                if let Some(bounds) = stroke_bounds {
                    let stroke = Stroke {
                        width: self.stroke_geometry.width,
                        line_cap: self.stroke_geometry.line_cap,
                        line_join: self.stroke_geometry.line_join,
                        miter_limit: self.stroke_geometry.miter_limit,
                        dash: None,
                    };
                    if let Some(rect) = path.stroke(&stroke, 1.0)
                        .and_then(|outline| outline.transform(self.transform))
                        .and_then(|outline| outline.compute_tight_bounds())
                    {
                        bounds.set(bounds.get().and_then(|previous| previous.join(&rect)).or(Some(rect)));
                    }
                } else if stroked {
                    let stroke = &self.stroke_geometry;
                    let thin = stroke.width > 0.0
                        && stroke.width * self.transform.sx.abs() <= 1.0
                        && stroke.width * self.transform.sy.abs() <= 1.0
                        && self.transform.kx == 0.0 && self.transform.ky == 0.0;
                    let frame = if thin && is_closed_rectangle(&path) {
                        rect_stroke_frame(&path, stroke, self.transform)
                    } else {
                        None
                    };
                    if let Some(frame) = frame {
                        self.pixmap.guarded_fill_path(&frame, &paint, FillRule::EvenOdd, self.transform, None);
                    } else {
                        self.pixmap.guarded_stroke_path(&path, &paint, stroke, self.transform, None);
                    }
                } else {
                    self.pixmap.guarded_fill_path(&path, &paint, FillRule::Winding, self.transform, None);
                }
            }
            for (glyph, image) in bitmaps {
                let Some(mut pixels) = Pixmap::new(image.placement.width, image.placement.height) else { continue; };
                for (index, pixel) in pixels.pixels_mut().iter_mut().enumerate() {
                    let rgba = match image.content {
                        cosmic_text::SwashContent::Color => {
                            let rgba = &image.data[index * 4..index * 4 + 4];
                            [rgba[0], rgba[1], rgba[2], (f32::from(rgba[3]) * self.alpha).round() as u8]
                        }
                        cosmic_text::SwashContent::Mask => [color.r, color.g, color.b,
                            (u32::from(image.data[index]) * u32::from(alpha) / u32::from(u8::MAX)) as u8],
                        _ => continue,
                    };
                    let a = u32::from(rgba[3]);
                    let channel = |v| (u32::from(v) * a / u32::from(u8::MAX)) as u8;
                    *pixel = PremultipliedColorU8::from_rgba(channel(rgba[0]), channel(rgba[1]),
                        channel(rgba[2]), rgba[3]).unwrap();
                }
                self.pixmap.draw_pixmap(0, 0, pixels.as_ref(), &PixmapPaint::default(),
                    self.transform.pre_translate(x + glyph.x as f32 + image.placement.left as f32,
                        y + glyph.y as f32 - image.placement.top as f32), None);
            }
        }
        self.shapes.insert((text.to_string(), scale.to_bits(), self.size.to_bits()), shaped);
    }
}

fn trace_svg_shaped_face(
    fonts: &cosmic_text::FontSystem,
    family: &str,
    request: crate::fonts::FontRequest,
    key: cosmic_text::CacheKey,
    spans: &[crate::layout::inline_layout::ResolvedCssFontSpan<'_>],
    options: GlyphRasterOptions,
) {
    static PROFILE: LazyLock<bool> = LazyLock::new(||
        std::env::var("WEBCORE_PROFILE_SVG_FONTS").is_ok_and(|value| value == "1"));
    if !*PROFILE { return; }
    thread_local! {
        static SEEN: RefCell<std::collections::HashSet<String>> = RefCell::default();
    }
    const MAX_TRACE_FACES: usize = 512;
    if SEEN.with(|seen| seen.borrow().len() >= MAX_TRACE_FACES) { return; }
    let selected = spans.iter().filter_map(|span| span.resolved.as_ref())
        .find(|face| face.physical_face_id == key.font_id || face.shaping_face_id == key.font_id);
    let binding = selected.map(|face| format!(
        "orig_request={:?} physical_id={:?} shaping_id={:?} physical_weight={} physical_style={:?} bound_weight={} bound_style={:?} capabilities={:?} missing_bold={} missing_style={} selected_options={:?}",
        face.request, face.physical_face_id, face.shaping_face_id, face.physical_weight.0,
        face.physical_style, face.bound_attrs.as_attrs().weight.0, face.bound_attrs.as_attrs().style,
        face.capabilities, face.missing_bold, face.missing_style, face.raster_options,
    )).unwrap_or_else(|| "system-fallback".into());
    let actual = fonts.db().face(key.font_id).map(|face|
        (&face.families, &face.post_script_name, face.weight.0, face.style));
    let message = format!(
        "[svg-font-resolve] db={:p} faces={} raw={family:?} orig_request={request:?} requested_weight={} style={:?} match={:?} shaped_weight={} selected=[{binding}] actual_face_metadata={actual:?} effective_options={options:?}",
        fonts.db(), fonts.db().len(), request.weight.0, request.style, key.font_id, key.font_weight.0,
    );
    if SEEN.with(|seen| seen.borrow_mut().insert(message.clone())) { eprintln!("{message}"); }
}

#[cfg(test)]
fn canvas_text_font(state: &PaintState, fonts: &cosmic_text::FontSystem) -> Font {
    // Canvas accepts one family, while SVG inherits a CSS family stack.
    let resolved = crate::layout::inline_layout::resolve_css_family(fonts, &state.font_family);
    let family = match &resolved {
        crate::layout::inline_layout::ResolvedFamily::Named(name) => name.to_string(),
        crate::layout::inline_layout::ResolvedFamily::Generic(name) => name.to_string(),
        crate::layout::inline_layout::ResolvedFamily::Monospace(_) => "monospace".to_string(),
    };
    static PROFILE: LazyLock<bool> = LazyLock::new(||
        std::env::var("WEBCORE_PROFILE_SVG_FONTS").is_ok_and(|value| value == "1"));
    if *PROFILE {
        thread_local! {
            static SEEN: RefCell<std::collections::HashSet<String>> = RefCell::default();
        }
        let weight = match state.font_weight {
            FontWeight::Normal => cosmic_text::Weight::NORMAL,
            FontWeight::Bold => cosmic_text::Weight::BOLD,
        };
        let style = match state.font_style {
            FontStyle::Normal => cosmic_text::Style::Normal,
            FontStyle::Italic => cosmic_text::Style::Italic,
        };
        let id = fonts.db().query(&fontdb::Query {
            families: &[resolved.as_family()],
            weight, style, ..Default::default()
        });
        let face = id.and_then(|id| fonts.db().face(id));
        let message = format!("[svg-font-resolve] db={:p} faces={} raw={:?} resolved={:?} requested_weight={} style={style:?} match={id:?} face={:?}",
            fonts.db(), fonts.db().len(), state.font_family, family, weight.0,
            face.map(|face| (&face.families, &face.post_script_name, face.weight.0, face.monospaced)));
        if SEEN.with(|seen| { let mut seen = seen.borrow_mut(); seen.len() < 512 && seen.insert(message.clone()) }) {
            eprintln!("{message}");
        }
    }
    Font {
        family,
        size: state.font_size * state.font_size_adjust_scale,
        weight: state.font_weight,
        style: state.font_style,
    }
}

impl SvgTextSystem {
    fn take() -> Self {
        SVG_TEXT_SYSTEM.with(|slot| {
            Self(Some(slot.borrow_mut().take().unwrap_or_else(|| {
                (
                    cosmic_text::FontSystem::new(),
                    GlyphRasterCache::new(),
                )
            })))
        })
    }
}

impl Drop for SvgTextSystem {
    fn drop(&mut self) {
        if let Some(state) = self.0.take() {
            SVG_TEXT_SYSTEM.with(|slot| *slot.borrow_mut() = Some(state));
        }
    }
}

const FOREIGN_OBJECT_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Hash, PartialEq, Eq)]
struct ForeignObjectKey {
    markup: String,
    width_bits: u32,
    height_bits: u32,
}

#[derive(Default)]
struct ForeignObjectCache {
    entries: HashMap<ForeignObjectKey, (Arc<Pixmap>, usize, u64)>,
    order: VecDeque<(ForeignObjectKey, u64)>,
    bytes: usize,
    generation: u64,
}

impl ForeignObjectCache {
    fn get(&mut self, key: &ForeignObjectKey) -> Option<Arc<Pixmap>> {
        let (image, _, entry_generation) = self.entries.get_mut(key)?;
        self.generation = self.generation.wrapping_add(1).max(1);
        *entry_generation = self.generation;
        self.order.push_back((key.clone(), self.generation));
        let image = Arc::clone(image);
        self.compact_order_if_needed();
        Some(image)
    }

    fn insert(&mut self, key: ForeignObjectKey, image: Arc<Pixmap>) {
        let bytes = key.markup.len().saturating_add(image.data().len());
        if bytes > FOREIGN_OBJECT_CACHE_MAX_BYTES {
            return;
        }
        if let Some((_, old_bytes, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old_bytes);
        }
        while self.bytes.saturating_add(bytes) > FOREIGN_OBJECT_CACHE_MAX_BYTES {
            let Some((old_key, generation)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&old_key)
                .is_some_and(|entry| entry.2 == generation)
                && let Some((_, old_bytes, _)) = self.entries.remove(&old_key)
            {
                self.bytes = self.bytes.saturating_sub(old_bytes);
            }
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.bytes += bytes;
        self.order.push_back((key.clone(), self.generation));
        self.entries.insert(key, (image, bytes, self.generation));
        self.compact_order_if_needed();
    }

    fn compact_order_if_needed(&mut self) {
        if self.order.len() > self.entries.len().saturating_mul(4).saturating_add(32) {
            self.order.retain(|(key, generation)| {
                self.entries
                    .get(key)
                    .is_some_and(|entry| entry.2 == *generation)
            });
        }
    }
}

static FOREIGN_OBJECT_CACHE: LazyLock<Mutex<ForeignObjectCache>> =
    LazyLock::new(|| Mutex::new(ForeignObjectCache::default()));

/// A `foreignObject` with a cascaded `backdrop-filter`, seen while painting
/// an inline SVG: its DOM node, its box in user units and the user-to-raster
/// transform, plus the opacity its content paints with. The raster has no
/// page backdrop, so the display-list builder paints the filtered backdrop
/// beneath the SVG image (filter-effects-2 §BackdropFilterProperty; WPT
/// `backdrop-filter-svg-foreignObject`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ForeignObjectBackdrop {
    pub node_id: u32,
    pub transform: Transform,
    pub rect: (f32, f32, f32, f32),
    pub opacity: f32,
}

thread_local! {
    static FOREIGN_OBJECT_BACKDROPS: RefCell<Vec<ForeignObjectBackdrop>> = const { RefCell::new(Vec::new()) };
}

/// The `foreignObject` backdrop filters recorded on this thread since the
/// last call, in paint order.
pub(crate) fn take_foreign_object_backdrops() -> Vec<ForeignObjectBackdrop> {
    FOREIGN_OBJECT_BACKDROPS.with(|records| std::mem::take(&mut *records.borrow_mut()))
}

/// Restores records `take_foreign_object_backdrops` removed, ahead of any
/// recorded since (a nested rasterization's own are taken first).
pub(crate) fn restore_foreign_object_backdrops(mut records: Vec<ForeignObjectBackdrop>) {
    FOREIGN_OBJECT_BACKDROPS.with(|current| {
        let mut current = current.borrow_mut();
        records.append(&mut current);
        *current = records;
    });
}

/// A cropped portion of an inline SVG raster. A nonzero mode blends this
/// source against the display list's backdrop when the SVG is drawn.
pub(crate) struct SvgBlendRun {
    pub(crate) pixels: Arc<Vec<u8>>,
    pub(crate) bounds: [u32; 4],
    pub(crate) mode: u8,
}

struct SvgBlendRecorder {
    document: *const SvgDocument,
    target: *const Pixmap,
    runs: Vec<SvgBlendRun>,
}

thread_local! {
    static SVG_BLEND_RECORDER: RefCell<Option<SvgBlendRecorder>> = const { RefCell::new(None) };
}

/// Captures blends that target the top-level raster, preserving native
/// blending in temporary isolation layers and nested SVG images.
pub(crate) struct SvgBlendCapture(Option<SvgBlendRecorder>);

impl SvgBlendCapture {
    pub(crate) fn enter(document: &SvgDocument) -> Self {
        let recorder = SvgBlendRecorder {
            document,
            target: std::ptr::null(),
            runs: Vec::new(),
        };
        Self(SVG_BLEND_RECORDER.with(|slot| slot.replace(Some(recorder))))
    }

    pub(crate) fn take_runs(&self) -> Vec<SvgBlendRun> {
        SVG_BLEND_RECORDER.with(|slot| std::mem::take(&mut slot.borrow_mut().as_mut().unwrap().runs))
    }
}

impl Drop for SvgBlendCapture {
    fn drop(&mut self) {
        SVG_BLEND_RECORDER.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}

fn bind_svg_blend_target(document: &SvgDocument, target: &Pixmap) {
    SVG_BLEND_RECORDER.with(|slot| {
        if let Some(recorder) = slot.borrow_mut().as_mut()
            && std::ptr::eq(recorder.document, document)
            && recorder.target.is_null()
        {
            recorder.target = target;
        }
    });
}

fn crop_svg_blend_run(pixmap: &Pixmap, mode: u8) -> Option<SvgBlendRun> {
    let stride = pixmap.width() as usize * 4;
    let rows = pixmap.data().chunks_exact(stride);
    let (mut x0, mut y0, mut x1, mut y1) = (stride / 4, pixmap.height() as usize, 0, 0);
    for (y, row) in rows.clone().enumerate() {
        let mut pixels = row.chunks_exact(4);
        let Some(left) = pixels.position(|pixel| pixel[3] != 0) else { continue };
        let right = pixels.rposition(|pixel| pixel[3] != 0).map_or(left, |index| left + 1 + index);
        x0 = x0.min(left);
        x1 = x1.max(right + 1);
        y0 = y0.min(y);
        y1 = y + 1;
    }
    if y0 == y1 || x0 >= x1 { return None; }
    // Retain transparent neighbours for filtered sampling after placement.
    x0 = x0.saturating_sub(2);
    y0 = y0.saturating_sub(2);
    x1 = (x1 + 2).min(pixmap.width() as usize);
    y1 = (y1 + 2).min(pixmap.height() as usize);
    let mut pixels = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for row in rows.skip(y0).take(y1 - y0) {
        pixels.extend_from_slice(&row[x0 * 4..x1 * 4]);
    }
    Some(SvgBlendRun {
        pixels: Arc::new(pixels),
        bounds: [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32],
        mode,
    })
}

fn record_svg_blend(target: &mut Pixmap, layer: &Pixmap, mode: u8) -> bool {
    SVG_BLEND_RECORDER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(recorder) = slot.as_mut().filter(|recorder| std::ptr::eq(recorder.target, target))
            else { return false };
        let Some(source) = crop_svg_blend_run(layer, mode) else { return true };
        if let Some(normal) = crop_svg_blend_run(target, 0) {
            recorder.runs.push(normal);
            target.fill(tiny_skia::Color::TRANSPARENT);
        }
        recorder.runs.push(source);
        true
    })
}

/// The line top to hand webcanvas's `blit_shaped_buffer_resolved` (the only
/// webcanvas text blit webcore calls; HTML text replays through its own
/// `display_list_replay::shaped_buffer_ink`) for a line whose top is `top`
/// and whose baseline sits `line_y` below it. webcanvas (crates.io, not
/// patched) truncates the top to whole pixels (`y as i32`) and then adds the
/// glyph's `line_y`, which cosmic-text also truncates
/// (`LayoutGlyph::physical`: "hinting in Y axis"). That drops both fractions
/// and can put the baseline a pixel high: a 13.6 top with a 14.4 `line_y`
/// gave 27 for a baseline at 28 (WPT svg/painting `text-shadow-01..03`). A
/// whole-pixel top less the truncated `line_y` lands the baseline on its
/// rounded position. (Subtracting the *rounded* `line_y` put it a pixel high
/// whenever `line_y`'s fraction was at least one half:
/// `inline_svg_borrows_loaded_html_font_for_measurement_and_paint`.)
fn blit_line_top(top: f32, line_y: f32) -> f32 {
    (top + line_y).round() - line_y.trunc()
}

#[derive(Clone)]
enum PaintSource {
    Color(Color),
    /// A paint server reference, its fallback color, and the
    /// `fill-opacity`/`stroke-opacity` the server's paint is multiplied by
    /// (SVG 2 §13.3; WPT svg/pservers `pattern-opacity-01`).
    Url(String, Option<Color>, f32),
}

/// Alternative RGB for ordinary projected shape fill beneath a visited
/// link. Keep it scoped to the raster so it cannot affect CSSOM or the
/// computed paint state used by geometry and paint servers.
pub(crate) struct SvgVisitedFill {
    root: *const WebCore,
    colors: Vec<(u32, Color)>,
}

impl SvgVisitedFill {
    pub(crate) fn new(root: &WebCore, color: Color) -> Option<Self> {
        use crate::css::fill_stroke::Target;
        use crate::css::properties::PropertyId;
        let ownership = crate::css::property_defs::inherited_property_mask(PropertyId::Color);
        let mut colors = Vec::new();
        let mut nodes = vec![(root, color)];
        while let Some((node, inherited)) = nodes.pop() {
            let style = &node.style;
            let normal = style.text.color;
            let variant = style.visited_style.as_deref().unwrap_or(style);
            let owns_color = (style.local_inherited_properties | variant.local_inherited_properties) & ownership != 0
                || variant.text.color != normal;
            let color = if !std::ptr::eq(node, root) && owns_color { variant.text.color } else { inherited };
            match node.tag.as_str() {
                "svg" | "g" | "switch" => nodes.extend(node.children.iter().map(|child| (child, color))),
                "a" if !crate::css::matching::is_link(&node.tag, &node.attributes) => {
                    nodes.extend(node.children.iter().map(|child| (child, color)));
                }
                "rect" | "ellipse" | "circle" | "line" | "polyline" | "polygon" | "path" => {
                    if (color.r, color.g, color.b) != (normal.r, normal.g, normal.b)
                        && typed_paint_is_current_color(style, Target::Fill) == Some(true)
                    {
                        colors.push((node.node_id, color));
                    }
                }
                _ => {}
            }
        }
        colors.sort_unstable_by_key(|(id, _)| *id);
        (!colors.is_empty()).then_some(Self { root, colors })
    }

    pub(crate) fn hash_colors(&self, hash: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        for &(id, color) in &self.colors {
            (id, color.r, color.g, color.b).hash(hash);
        }
    }
}

thread_local! {
    static VISITED_SVG_FILL: RefCell<Option<SvgVisitedFill>> = const { RefCell::new(None) };
}

pub(crate) struct SvgVisitedFillScope(Option<SvgVisitedFill>);

impl SvgVisitedFillScope {
    pub(crate) fn enter(fill: Option<SvgVisitedFill>) -> Self {
        Self(VISITED_SVG_FILL.with(|cell| cell.replace(fill)))
    }
}

impl Drop for SvgVisitedFillScope {
    fn drop(&mut self) {
        let _ = VISITED_SVG_FILL.with(|cell| cell.replace(self.0.take()));
    }
}

fn visited_shape_fill(state: &PaintState, dom_node: Option<&WebCore>) -> Option<PaintSource> {
    if !state.paint_follows_current_color[0] || state.clip_content || state.use_instance
        || state.instance_styled || state.fill_context.is_some() { return None; }
    let PaintSource::Color(fill) = state.fill.as_ref()? else { return None; };
    let root = state.dom_root?;
    let node = dom_node?;
    let color = VISITED_SVG_FILL.with(|cell| {
        let fill = cell.borrow();
        let scope = fill.as_ref().filter(|fill| std::ptr::eq(fill.root, root))?;
        let index = scope.colors.binary_search_by_key(&node.node_id, |&(id, _)| id).ok()?;
        Some(scope.colors[index].1)
    })?;
    // The palette selects the typed keyword and the ordinary fill supplies alpha.
    Some(PaintSource::Color(Color { a: fill.a, ..color }))
}

/// The paint a `context-fill`/`context-stroke` names (SVG 2 §13.4): the
/// context element's fill or stroke, with its object bounding box (in its
/// user space) and its user-to-device transform, against which a paint
/// server resolves.
struct ContextPaint {
    paint: Option<PaintSource>,
    bbox: Option<Path>,
    transform: Transform,
    /// The context element's `color` when its paint is `currentcolor`:
    /// that keyword is its computed value (css-color-4 §currentcolor), so
    /// the element painted with `context-fill` resolves it with its own
    /// `color` (WPT `paint-context-003`).
    current_color: Option<Color>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaintOp {
    Fill,
    Stroke,
}

struct RootViewBoxMapping {
    transform: Transform,
    origin: (f32, f32),
    rebased_transform: Transform,
}

#[derive(Clone)]
struct PaintState<'fonts> {
    root_view_box_mapping: Option<&'fonts RootViewBoxMapping>,
    target_id: Option<Arc<str>>,
    /// The document's wrapped `<text>` lines (`SvgDocument::text_lines`).
    text_lines: Arc<HashMap<u32, Arc<super::tree::SvgTextLines>>>,
    image_resources: Arc<HashMap<usize, super::tree::SvgImageResource>>,
    cors_gradient_documents: Option<super::tree::CorsGradientDocuments>,
    external_images_allowed: bool,
    /// `SvgDocument::quirks`: unitless `var()` geometry numbers are lengths.
    quirks: bool,
    image_rendering: crate::types::ImageRendering,
    inherited_image_rendering: crate::types::ImageRendering,
    /// css-images-3 §5.3 `image-orientation: none` for `<image>` rasters.
    image_orientation_none: bool,
    filter_color_space: crate::types::SvgFilterColorInterpolation,
    inherited_filter_color_space: crate::types::SvgFilterColorInterpolation,
    /// SVG 2 §13.4.1 `color-interpolation` (gradient interpolation space).
    color_interpolation: crate::types::SvgFilterColorInterpolation,
    /// CSS Fonts 5 §3.3 `font-size-adjust`: used/computed font size of the
    /// glyphs (`em` units keep the computed `font_size`).
    font_size_adjust_scale: f32,
    text_system: Option<Rc<RefCell<BorrowedSvgText<'fonts>>>>,
    dom_root: Option<&'fonts WebCore>,
    /// Inline SVG: the page's initial containing block, which viewport units
    /// in CSS transforms resolve against (css-values-4 §6.1.2); else the
    /// SVG viewport stands in.
    page_viewport: Option<(f32, f32)>,
    /// A CSS box's `filter: url()`: its own border-box size, against which a
    /// `userSpaceOnUse` primitive subregion's percentages resolve (the box
    /// stands in for the viewport; WPT `svg-filter-primitive-units-user-space`).
    primitive_viewport: Option<(f32, f32)>,
    remaining_nodes: Rc<Cell<usize>>,
    displayed: bool,
    visible: bool,
    current_color: Color,
    /// Whether the used `color-scheme` is dark (css-color-adjust-1 §2.1);
    /// inherited, and it picks the `light-dark()` branch of paint values.
    dark_scheme: bool,
    fill: Option<PaintSource>,
    stroke: Option<PaintSource>,
    custom_props: crate::types::var_map::VarMap,
    initial_custom_props: Arc<crate::types::var_map::VarMap>,
    font_family: String,
    font_size: f32,
    inherited_font_size: f32,
    root_font_size: f32,
    computed_root_font_size: Option<f32>,
    outer_root_font_size: bool,
    font_weight: FontWeight,
    font_style: FontStyle,
    font_request: crate::fonts::FontRequest,
    inherited_font_request: crate::fonts::FontRequest,
    font_kerning: webcanvas::canvas::FontKerning,
    inherited_font_kerning: webcanvas::canvas::FontKerning,
    font_explicit_features: Option<Arc<cosmic_text::FontFeatures>>,
    inherited_font_explicit_features: Option<Arc<cosmic_text::FontFeatures>>,
    font_variant_features: Option<Arc<cosmic_text::FontFeatures>>,
    font_features: Option<Arc<cosmic_text::FontFeatures>>,
    letter_spacing: f32,
    word_spacing: f32,
    white_space: crate::types::WhiteSpace,
    inherited_white_space: crate::types::WhiteSpace,
    css_white_space: bool,
    tab_size: crate::types::TabSize,
    inherited_tab_size: crate::types::TabSize,
    text_align: TextAlign,
    text_baseline: TextBaseline,
    direction: Direction,
    /// `unicode-bidi` (not inherited; from the projected element's style).
    unicode_bidi: crate::types::UnicodeBidi,
    /// `text-transform` (css-text-3 §2.1; inherited), applied to the
    /// normalized text (`text_whitespace::Text`).
    pub(super) text_transform: crate::css::case_mapping::TextTransformSpec,
    baseline_shift: f32,
    viewport_width: f32,
    viewport_height: f32,
    overflow_visible: bool,
    stroke_width: f32,
    stroke_linecap: LineCap,
    stroke_linejoin: LineJoin,
    stroke_miterlimit: f32,
    stroke_dasharray: Option<Arc<[crate::types::CssLength]>>,
    stroke_dashoffset: crate::types::CssLength,
    inherited_dasharray: Option<Arc<[crate::types::CssLength]>>,
    inherited_dashoffset: crate::types::CssLength,
    non_scaling_stroke: bool,
    /// The outer `<svg>`'s effective zoom: raster pixels per CSS pixel of
    /// the host, the space a non-scaling stroke's width is in (WPT svg
    /// `non-scaling-stroke-008`), while user units read lengths unzoomed.
    host_zoom: f32,
    /// The DOM style whose font `ex`/`ch`/`cap`/`ic`/`lh` in length
    /// attributes measure (`svg_font_metrics`), unzoomed.
    metrics_style: Option<Arc<crate::types::ComputedStyle>>,
    /// The root element's, for the `r*` forms; one per raster entry.
    root_font_metrics: Option<SvgRootFontMetrics>,
    fill_rule: FillRule,
    clip_rule: FillRule,
    mask_type: MaskType,
    inherited_mask_type: MaskType,
    mask: Option<String>,
    /// The cascaded `clip-path` (presentation attribute or CSS); not inherited.
    clip_path: Option<String>,
    stop_color: Color,
    stop_opacity: f32,
    flood_color: Option<Color>,
    /// The element's `flood-color` names `currentcolor` (directly or inside
    /// a color function); its flood is a tainted filter result.
    flood_color_current: bool,
    flood_opacity: f32,
    /// `lighting-color` (not inherited); `None` is `currentcolor`.
    lighting_color: Option<Color>,
    /// The `lighting-color` names `currentcolor`: a tainted lighting result.
    lighting_color_current: bool,
    inherited_lighting_color: Color,
    inherited_flood_color: Color,
    inherited_flood_opacity: f32,
    paint_order: [PaintOp; 2],
    /// How many of `paint_order`'s operations paint before the markers.
    markers_at: u8,
    opacity: f32,
    /// The element's own `transform`, `translate`/`rotate`/`scale`,
    /// `transform-origin` and `transform-box` from CSS; not inherited.
    css_transform: Option<Arc<crate::types::ComputedStyle>>,
    /// A valid CSS `transform` declaration (even `none`) replaces the
    /// `transform` presentation attribute.
    css_transform_declared: bool,
    /// SVG 2 geometry properties (`x`, `y`, `width`, `height`, `cx`, `cy`,
    /// `r`, `rx`, `ry`) declared in CSS for the element at `geometry_owner`;
    /// not inherited. They take precedence over the attributes.
    geometry: Vec<(&'static str, String)>,
    geometry_owner: usize,
    path_length: Option<crate::types::CssLength>,
    inherited_path_length: Option<crate::types::CssLength>,
    /// The `::selection` style of a selected `<text>` (css-pseudo-4 §3),
    /// applied over every state in its subtree (`apply_text_selection_paint`).
    text_selection: Option<Arc<crate::types::ComputedStyle>>,
    /// Painting `<clipPath>` content (css-masking-1 §5.1 "The raw geometry
    /// of each child element"): every state in the subtree paints an opaque
    /// fill and no stroke, whatever its `fill`, `stroke` or `opacity`
    /// (`clip_path_coverage`). Inherited.
    clip_content: bool,
    /// Painting a text's coverage for a paint server
    /// (`paint_text_with_servers`): no shadows. Inherited.
    text_coverage: bool,
    /// SVG 2 §11.7.2 with css-writing-modes-4 §5.1 `text-orientation:
    /// mixed`: inside a vertical `<text>` (`paint_text`), East Asian
    /// characters stand upright in their cells. Inherited.
    vertical_upright: bool,
    /// Inside a vertical `<text>`: the user-space point its lines are
    /// turned about and the angle (`paint_text`). Inherited.
    text_turn: Option<(f32, f32, f32)>,
    /// css-writing-modes-4 §5.1 `text-orientation: upright` in a vertical
    /// `<text>`: every character stands upright (`stands_upright`). Inherited.
    vertical_all_upright: bool,
    /// SVG 2 §13.4: the context element's fill and stroke inside a `<use>`
    /// instance or a marker's content; `None` elsewhere (`context-fill`
    /// is then `none`). Inherited.
    context_fill: Option<Arc<ContextPaint>>,
    context_stroke: Option<Arc<ContextPaint>>,
    /// `marker-start`, `marker-mid`, `marker-end` (inherited): the
    /// referenced `<marker>` ids.
    markers: [Option<Arc<str>>; 3],
    /// `fill`/`stroke` came from a context paint: a paint server resolves
    /// against the context element's box and user space.
    fill_context: Option<Arc<ContextPaint>>,
    stroke_context: Option<Arc<ContextPaint>>,
    /// `fill` / `stroke` is `currentcolor` (inherited): a context paint
    /// taken from this state keeps the keyword (`ContextPaint::current_color`).
    paint_follows_current_color: [bool; 2],
    /// SVG 2 §5.6.2: a `<use>`'s own `width`/`height` replace those of the
    /// `<svg>` it references. Set on the instance's state and taken by
    /// that `<svg>` alone (`prepare_node_paint`), so no descendant sees it.
    use_viewport_size: [Option<f32>; 2],
    /// Painting a `<use>`'s instance (inherited): SVG 2 §5.6.2, the
    /// instance inherits from the `<use>`, so a projected element's DOM
    /// value of an inherited property (inherited from the referenced
    /// element's own ancestors) applies only where it is declared on that
    /// element (`apply_dom_computed_style`).
    use_instance: bool,
    /// Painting a `<use>`'s instance from its styled shadow tree
    /// (`svg::instance`): the DOM nodes are the instance clones, whose
    /// computed styles are the whole answer (the instance-owned filter
    /// above and the native SVG-sheet matching, which would see the
    /// `<use>`'s ancestors, do not apply).
    instance_styled: bool,
    /// With `instance_styled`: the length of the paint ancestor chain at the
    /// instance root. The native SVG-sheet matching sees only the ancestors
    /// below it (the shadow tree's own), and no rule naming `:root` matches
    /// (no instance element is or descends from the document element).
    instance_depth: u16,
    /// The nearest `<use>`'s paint data (inherited into its instance): each
    /// instance element's own keyframe sample against its instance style,
    /// and the styled shadow tree (`RareStyle::use_instance`).
    use_paint: Option<std::sync::Arc<crate::svg::instance::UseInstancePaint>>,
    /// compositing-1 §5 `mix-blend-mode` of this element (not inherited), as
    /// the display list's code (`blend_mode_to_u8`); 0 is `normal`.
    blend_mode: u8,
    /// `isolation: isolate` (not inherited): the container is an isolated
    /// group (compositing-1 §3.2), a layer its blended children blend in.
    isolate: bool,
    /// One-shot: the node is being painted into its own blend layer
    /// (`paint_node_blended`), so it does not blend again.
    blend_layer_open: bool,
}

impl Default for PaintState<'_> {
    fn default() -> Self {
        let font_size = 16.0;
        Self {
            root_view_box_mapping: None,
            target_id: None,
            quirks: false,
            text_lines: Default::default(),
            primitive_viewport: None,
            image_resources: Default::default(),
            cors_gradient_documents: None,
            external_images_allowed: true,
            image_rendering: crate::types::ImageRendering::Auto,
            inherited_image_rendering: crate::types::ImageRendering::Auto,
            image_orientation_none: false,
            filter_color_space: crate::types::SvgFilterColorInterpolation::default(),
            inherited_filter_color_space: crate::types::SvgFilterColorInterpolation::default(),
            color_interpolation: crate::types::SvgFilterColorInterpolation::Srgb,
            font_size_adjust_scale: 1.0,
            text_system: None,
            dom_root: None,
            page_viewport: None,
            remaining_nodes: Rc::new(Cell::new(65_536)),
            displayed: true,
            visible: true,
            current_color: Color::BLACK,
            dark_scheme: false,
            fill: Some(PaintSource::Color(Color::BLACK)),
            stroke: None,
            custom_props: crate::types::var_map::VarMap::new(),
            initial_custom_props: Arc::new(crate::types::var_map::VarMap::new()),
            font_family: "sans-serif".to_string(),
            font_size,
            inherited_font_size: font_size,
            root_font_size: font_size,
            computed_root_font_size: None,
            outer_root_font_size: false,
            font_weight: FontWeight::Normal,
            font_style: FontStyle::Normal,
            font_request: crate::fonts::FontRequest::from_attrs(&cosmic_text::Attrs::new(), FontSynthesis::default()),
            inherited_font_request: crate::fonts::FontRequest::from_attrs(&cosmic_text::Attrs::new(), FontSynthesis::default()),
            font_kerning: webcanvas::canvas::FontKerning::Auto,
            inherited_font_kerning: webcanvas::canvas::FontKerning::Auto,
            font_explicit_features: None,
            inherited_font_explicit_features: None,
            font_variant_features: None,
            font_features: None,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            white_space: crate::types::WhiteSpace::Normal,
            inherited_white_space: crate::types::WhiteSpace::Normal,
            css_white_space: false,
            tab_size: crate::types::TabSize::INITIAL,
            inherited_tab_size: crate::types::TabSize::INITIAL,
            text_align: TextAlign::Start,
            text_baseline: TextBaseline::Alphabetic,
            direction: Direction::LTR,
            unicode_bidi: crate::types::UnicodeBidi::Normal,
            text_transform: crate::css::case_mapping::TextTransformSpec::default(),
            baseline_shift: 0.0,
            viewport_width: 0.0,
            viewport_height: 0.0,
            overflow_visible: false,
            stroke_width: 1.0,
            stroke_linecap: LineCap::Butt,
            stroke_linejoin: LineJoin::Miter,
            stroke_miterlimit: 4.0,
            stroke_dasharray: None,
            stroke_dashoffset: crate::types::CssLength::Zero,
            inherited_dasharray: None,
            inherited_dashoffset: crate::types::CssLength::Zero,
            non_scaling_stroke: false,
            host_zoom: 1.0,
            metrics_style: None,
            root_font_metrics: None,
            fill_rule: FillRule::Winding,
            clip_rule: FillRule::Winding,
            mask_type: MaskType::Luminance,
            inherited_mask_type: MaskType::Luminance,
            mask: None,
            clip_path: None,
            stop_color: Color::BLACK,
            stop_opacity: 1.0,
            flood_color: Some(Color::BLACK),
            flood_color_current: false,
            flood_opacity: 1.0,
            lighting_color: Some(Color::WHITE),
            lighting_color_current: false,
            inherited_lighting_color: Color::WHITE,
            inherited_flood_color: Color::BLACK,
            inherited_flood_opacity: 1.0,
            paint_order: [PaintOp::Fill, PaintOp::Stroke],
            markers_at: 2,
            opacity: 1.0,
            css_transform: None,
            css_transform_declared: false,
            geometry: Vec::new(),
            geometry_owner: 0,
            path_length: None,
            inherited_path_length: None,
            text_selection: None,
            clip_content: false,
            text_coverage: false,
            vertical_upright: false,
            text_turn: None,
            vertical_all_upright: false,
            context_fill: None,
            context_stroke: None,
            markers: [None, None, None],
            fill_context: None,
            stroke_context: None,
            paint_follows_current_color: [false; 2],
            use_viewport_size: [None; 2],
            use_instance: false,
            use_paint: None,
            instance_styled: false,
            instance_depth: 0,
            blend_mode: 0,
            isolate: false,
            blend_layer_open: false,
        }
    }
}

pub fn rasterize_svg_to_rgba(svg: &str, width: u32, height: u32) -> Option<Vec<u8>> {
    let mut doc = parse_svg_document(svg).ok()?;
    super::resources::attach_data_url_resources(&mut doc);
    rasterize_svg_document_to_rgba(
        &doc,
        width,
        height,
        intrinsic_size(&doc).unwrap_or((0.0, 0.0)),
        Color::BLACK,
        Some(Color::BLACK),
        None,
    )
}

pub fn rasterize_svg_document_to_rgba(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_to_rgba_with_vars(
        doc,
        width,
        height,
        intrinsic_size,
        current_color,
        fill,
        stroke,
        &crate::types::var_map::VarMap::new(),
    )
}

pub(crate) fn rasterize_svg_document_to_rgba_with_vars(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
) -> Option<Vec<u8>> {
    rasterize_svg_document_to_rgba_with_dom(
        doc,
        width,
        height,
        intrinsic_size,
        current_color,
        fill,
        stroke,
        custom_props,
        None,
        None,
    )
}

pub(crate) fn rasterize_svg_document_to_rgba_with_dom(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_to_rgba_with_fonts(
        doc,
        width,
        height,
        intrinsic_size,
        current_color,
        fill,
        stroke,
        custom_props,
        dom_root,
        document_ids,
        None,
        None,
    )
}

pub(crate) fn rasterize_svg_document_to_rgba_with_fonts(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<f32>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_to_rgba_with_fonts_vp(doc, width, height, intrinsic_size, current_color,
        fill, stroke, custom_props, dom_root, document_ids, fonts,
        root_font_size.map(|size| SvgRootFontSize::new(size, 1.0)), None, None)
}

/// [`rasterize_svg_document_to_rgba_with_fonts`] for inline SVG, with the
/// page viewport that `vw`/`vh` in CSS transforms resolve against.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_svg_document_to_rgba_with_fonts_vp(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<SvgRootFontSize>,
    root_metrics: Option<SvgRootFontMetrics>,
    page_viewport: Option<(f32, f32)>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_with_viewport(doc, width, height, intrinsic_size, current_color,
        fill, stroke, custom_props, dom_root, document_ids, fonts, root_font_size, root_metrics, None, None,
        page_viewport)
}

/// An inline `<svg>` root rasterized at `scale` device pixels per CSS
/// pixel (the page's device scale times its ancestors' transform scale,
/// the builder's `raster_scale`): `width`x`height` are device pixels, so a
/// transformed or high-density root is drawn 1:1 instead of resampled (WPT
/// svg/painting `non-scaling-stroke-003`). Lengths, percentages and
/// non-scaling strokes resolve as at scale 1.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_inline_svg_at_scale(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<SvgRootFontSize>,
    root_metrics: Option<SvgRootFontMetrics>,
    page_viewport: Option<(f32, f32)>,
    scale: f32,
) -> Option<Vec<u8>> {
    let window = (scale.is_finite() && scale > 0.0 && scale != 1.0)
        .then_some(SvgRasterWindow { offset_x: 0.0, offset_y: 0.0, scale });
    rasterize_svg_document_with_viewport(doc, width, height, intrinsic_size, current_color,
        fill, stroke, custom_props, dom_root, document_ids, fonts, root_font_size, root_metrics, None, window,
        page_viewport)
}

/// A device-pixel window into an SVG image raster: the pixmap holds the
/// pixels from `offset` of the image rasterized at `scale` device pixels per
/// CSS px, so a huge concrete size paints only its visible part.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SvgRasterWindow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub scale: f32,
}

/// [`rasterize_svg_image_in_viewport`] for a `width`x`height` window of the
/// image at `viewport`, rasterized at `window.scale`.
pub(crate) fn rasterize_svg_image_window(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    viewport: super::geometry::SvgImageViewport,
    window: SvgRasterWindow,
    fonts: Option<&mut cosmic_text::FontSystem>,
) -> Option<Vec<u8>> {
    if !(window.scale.is_finite() && window.scale > 0.0
        && window.offset_x.is_finite() && window.offset_y.is_finite()) { return None; }
    rasterize_svg_document_with_viewport(doc, width, height,
        intrinsic_size(doc).unwrap_or((0.0, 0.0)), Color::BLACK, Some(Color::BLACK), None,
        &crate::types::var_map::VarMap::new(), None, None, fonts, None, None, Some(viewport), Some(window), None)
}

pub(crate) fn rasterize_svg_image_in_viewport(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    viewport: super::geometry::SvgImageViewport,
    fonts: Option<&mut cosmic_text::FontSystem>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_with_viewport(doc, width, height,
        intrinsic_size(doc).unwrap_or((0.0, 0.0)), Color::BLACK, Some(Color::BLACK), None,
        &crate::types::var_map::VarMap::new(), None, None, fonts, None, None, Some(viewport), None, None)
}

#[allow(clippy::too_many_arguments)]
fn rasterize_svg_document_with_viewport(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<SvgRootFontSize>,
    root_metrics: Option<SvgRootFontMetrics>,
    viewport: Option<super::geometry::SvgImageViewport>,
    window: Option<SvgRasterWindow>,
    page_viewport: Option<(f32, f32)>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_overflowing(doc, width, height, intrinsic_size, current_color, fill,
        stroke, custom_props, dom_root, document_ids, fonts, root_font_size, root_metrics, viewport, window,
        page_viewport, None).map(|(pixels, _)| pixels)
}

/// An inline `<svg>` root rasterized with room for content outside its
/// viewport (css-overflow-3: a root `<svg>` with `overflow: visible` on an
/// axis, or an `overflow-clip-margin`, paints outside its content box).
/// `max_pads` (top, right, bottom, left, device px) bounds how far the
/// raster may grow past the `width`x`height` viewport on each side; the
/// raster grows only as far as the content's stroke bounds reach (or to
/// the bound when filters, markers or text shadows may paint further).
/// Returns the pixels, `width + left + right` by `height + top + bottom`,
/// and the pads used, with the viewport origin at (left, top).
#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_inline_svg_overflowing(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<SvgRootFontSize>,
    root_metrics: Option<SvgRootFontMetrics>,
    page_viewport: Option<(f32, f32)>,
    max_pads: [f32; 4],
) -> Option<(Vec<u8>, [u32; 4])> {
    rasterize_svg_document_overflowing(doc, width, height, intrinsic_size, current_color, fill,
        stroke, custom_props, dom_root, document_ids, fonts, root_font_size, root_metrics, None, None,
        page_viewport, Some(max_pads))
}

/// Whether painting may reach past the elements' stroke bounds: filters
/// or markers. (Text is measured by `svg_bbox`; a `text-shadow` on it is
/// checked on the projected nodes, `dom_paint_may_exceed_stroke_bounds`.)
/// `<use>` and nested `<svg>` content is not measured by `svg_bbox` (no
/// reference or viewport transform there), so it counts as unbounded too.
fn svg_paint_may_exceed_stroke_bounds(node: &SvgNode) -> bool {
    matches!(node.kind, SvgElementKind::Filter | SvgElementKind::Marker)
        || node.attr("filter").is_some()
        || node.children.iter().any(|child| matches!(child.kind, SvgElementKind::Use | SvgElementKind::Svg)
            || svg_paint_may_exceed_stroke_bounds(child))
}

/// A projected element with a CSS `filter` or a `text-shadow`.
fn dom_paint_may_exceed_stroke_bounds(dom: &WebCore) -> bool {
    let mut stack = vec![dom];
    while let Some(node) = stack.pop() {
        let filter = &node.style.rare().filter;
        if (!filter.is_empty() && filter != "none") || !node.style.text_shadow.is_empty() { return true; }
        stack.extend(node.children.iter());
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn rasterize_svg_document_overflowing(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<SvgRootFontSize>,
    root_metrics: Option<SvgRootFontMetrics>,
    viewport: Option<super::geometry::SvgImageViewport>,
    window: Option<SvgRasterWindow>,
    page_viewport: Option<(f32, f32)>,
    overflow: Option<[f32; 4]>,
) -> Option<(Vec<u8>, [u32; 4])> {
    if width == 0 || height == 0 {
        return None;
    }
    let overflow = overflow.filter(|_| viewport.is_none() && window.is_none())
        .filter(|pads| pads.iter().any(|pad| *pad >= 1.0));
    let mut pixmap = if let Some(viewport) = viewport {
        super::geometry::SvgImageViewport::new(viewport.width, viewport.height)?;
        if width > (i32::MAX / 4) as u32 || height > i32::MAX as u32 { return None; }
        let size = tiny_skia::IntSize::from_wh(width, height)?;
        let bytes = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(bytes).ok()?;
        pixels.resize(bytes, 0);
        Pixmap::from_vec(pixels, size)?
    } else { Pixmap::new(width, height)? };
    let (iw, ih) = intrinsic_size;
    // A fragment naming a `<view>` replaces the root's `viewBox` and
    // `preserveAspectRatio` (WPT `background-size-cover-svg-view`).
    let (root_view_box, root_aspect) = super::geometry::root_view_attributes(doc);
    let vb = root_view_box.and_then(|v| parse_view_box(Some(v)));
    // SVG 2 §8.6: a negative viewBox size is an error (the attribute is
    // ignored) and a zero one disables rendering (WPT css-backgrounds
    // `background-size/vector/zero-*-ratio-*`: an empty image).
    let vb = vb.filter(|vb| vb.width >= 0.0 && vb.height >= 0.0);
    if vb.is_some_and(|vb| vb.width == 0.0 || vb.height == 0.0) {
        return Some((pixmap.take(), [0; 4]));
    }
    // An inline root with a window rasters at `window.scale` device pixels
    // per CSS pixel (`rasterize_inline_svg_at_scale`): its viewport is the
    // raster size in CSS pixels, and the device scale applies last.
    let inline_scale = window.filter(|_| viewport.is_none()).map(|window| window.scale);
    let device = inline_scale.unwrap_or(1.0);
    let (viewport_w, viewport_h) = viewport.map_or((width as f32 / device, height as f32 / device),
        |viewport| (viewport.width, viewport.height));
    // css-viewport-1 §5: an inline `<svg>`'s effective zoom scales its user
    // space; the painter reads its DOM styles unzoomed (`user_space_style`).
    // With a `viewBox` the zoomed viewport already carries it.
    let zoom = dom_root.map_or(1.0, |dom| crate::css::zoom::effective(&dom.style))
        .max(f32::MIN_POSITIVE);
    let transform = if viewport.is_some() && vb.is_none() {
        // An SVG image whose root has a natural width and height but no
        // `viewBox` synthesizes one from them, each axis on its own (WPT
        // svg/coordinate-systems `viewBox-synthesized-in-img-001`; Chrome 155
        // stretches `<img>` and CSS background SVGs alike,
        // `agent-tools/svgr7/chrome/synth2.png`).
        // An axis with no natural length (omitted, a percentage, negative)
        // takes the viewport's size, and an explicit zero synthesizes
        // nothing (`synthesized_view_box_size`).
        match super::geometry::synthesized_view_box_size(doc) {
            Some((w, h)) => Transform::from_scale(w.map_or(1.0, |w| viewport_w / w),
                h.map_or(1.0, |h| viewport_h / h)),
            None => Transform::identity(),
        }
    } else {
        svg_viewport_mapping(vb, root_aspect, (viewport_w, viewport_h), (iw, ih), zoom)
    };
    // An `svgView(transform(...))` fragment transforms the root's content
    // inside its viewBox mapping (SVG 2 §16.2.4; WPT svg/linking
    // `svgview-transform`).
    let root_view_transform = super::geometry::root_view_transform(doc);
    let transform = match root_view_transform {
        Some(view) => transform.pre_concat(view),
        None => transform,
    };
    // SVG 2 §5.13: the document's current translate and scale apply
    // outside the viewBox mapping, in the root's viewport.
    let transform = match doc.current_view {
        Some((tx, ty, scale)) => transform.post_concat(Transform::from_row(scale, 0.0, 0.0, scale, tx, ty)),
        None => transform,
    };
    let raster_transform = |transform: Transform| {
        if let Some(window) = window.filter(|_| viewport.is_some()) {
            transform.post_scale(window.scale, window.scale)
                .post_translate(-window.offset_x, -window.offset_y)
        } else if viewport.is_some() {
            transform.post_scale(width as f32 / viewport_w, height as f32 / viewport_h)
        } else if let Some(scale) = inline_scale {
            transform.post_scale(scale, scale)
        } else {
            transform
        }
    };
    let transform = raster_transform(transform);
    let mut id_map = HashMap::new();
    if let Some(ids) = document_ids {
        id_map.extend(ids.iter().map(|(id, node)| (id.clone(), *node)));
    }
    collect_id_nodes(&doc.root, &mut id_map);
    collect_external_ids(doc, &mut id_map);
    let styles = collect_style_rules(&doc.root);
    let viewport_size = if viewport.is_some() && vb.is_none() {
        match super::geometry::synthesized_view_box_size(doc) {
            Some((w, h)) => (w.unwrap_or(viewport_w), h.unwrap_or(viewport_h)),
            None => (viewport_w, viewport_h),
        }
    } else {
        zoomed_viewport_user_size(vb, iw, ih, viewport_w.round() as u32, viewport_h.round() as u32, zoom)
    };
    let mut image_fonts = (doc.image_document && dom_root.is_none())
        .then(|| doc.image_fonts.as_deref()).flatten()
        .and_then(super::resources::SvgImageFontSystem::new);
    let fonts = image_fonts.as_mut().map(|image| &mut image.fonts).or(fonts);
    let root_view_box_mapping;
    let mut initial_state = initial_paint_state(doc, viewport.is_some(), root_font_size, dom_root,
        page_viewport, fonts, (current_color, fill, stroke), custom_props, viewport_size);
    // The host coordinate space of an SVG image is its viewport's CSS
    // pixels; the raster holds `width / viewport.width` device pixels per
    // CSS pixel (zoom and device scale), which a non-scaling stroke keeps
    // (SVG 2 §13.6; WPT svg/painting `non-scaling-stroke-009/010`).
    initial_state.host_zoom = match (viewport, window) {
        (Some(_), Some(window)) => window.scale,
        (Some(viewport), None) => width as f32 / viewport.width,
        // An inline root's host space stays its CSS pixels at any raster
        // scale, so a raster at device scale paints what a CSS-size one did.
        (None, Some(window)) => zoom * window.scale,
        _ => zoom,
    }.max(f32::MIN_POSITIVE);
    initial_state.root_font_metrics = root_metrics;
    // css-backgrounds-3 §2.11.2: the root element's background paints the
    // canvas, which for an SVG image is the whole image viewport (WPT
    // `css-ui/box-sizing-*`: `<svg style="background: green">`). Inline
    // SVG roots are boxes painted by the HTML renderer instead.
    if doc.image_document && dom_root.is_none()
        && let Some(color) = svg_root_background(&doc.root, &styles, doc.target_id.as_deref(), custom_props)
    {
        pixmap.fill(tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a));
    }
    let mut pads = [0u32; 4];
    let mut transform = transform;
    if let Some(max_pads) = overflow {
        let reach = if svg_paint_may_exceed_stroke_bounds(&doc.root)
            || dom_root.is_some_and(dom_paint_may_exceed_stroke_bounds)
        {
            Some(max_pads)
        } else {
            let root_state = state_for_node(&doc.root, initial_state.clone(), &styles, &mut Vec::new(), dom_root);
            svg_bbox(&doc.root, &root_state, &styles, &mut Vec::new(), 0, BBoxKind::Ink, dom_root).map(|bounds| {
                let mut corners = [
                    tiny_skia::Point::from_xy(bounds.left(), bounds.top()),
                    tiny_skia::Point::from_xy(bounds.right(), bounds.top()),
                    tiny_skia::Point::from_xy(bounds.left(), bounds.bottom()),
                    tiny_skia::Point::from_xy(bounds.right(), bounds.bottom()),
                ];
                transform.map_points(&mut corners);
                let fold = |pick: fn(f32, f32) -> f32, axis: fn(&tiny_skia::Point) -> f32| {
                    corners.iter().map(axis).fold(axis(&corners[0]), pick)
                };
                let (left, right) = (fold(f32::min, |p| p.x), fold(f32::max, |p| p.x));
                let (top, bottom) = (fold(f32::min, |p| p.y), fold(f32::max, |p| p.y));
                // Antialiasing and glyph overhang past the text's cell box
                // reach a few pixels past the measured geometry.
                const SLACK: f32 = 4.0;
                [-top + SLACK, right - width as f32 + SLACK, bottom - height as f32 + SLACK, -left + SLACK]
            })
        };
        if let Some(reach) = reach {
            for side in 0..4 {
                let pad = reach[side].min(max_pads[side]);
                pads[side] = if pad.is_finite() && pad > 0.0 { pad.ceil().min(4096.0) as u32 } else { 0 };
            }
        }
        if pads.iter().any(|pad| *pad > 0) {
            let grown = Pixmap::new(width.checked_add(pads[1] + pads[3])?,
                height.checked_add(pads[0] + pads[2])?)?;
            pixmap = grown;
            transform = transform.post_translate(pads[3] as f32, pads[0] as f32);
        }
    }
    // Keep the root viewBox origin available before solid shape points
    // are mapped to device space. A large origin loses subpixels when the
    // scaled coordinates and viewBox translation round separately.
    root_view_box_mapping = vb
        .filter(|box_| (box_.min_x != 0.0 || box_.min_y != 0.0)
            && root_view_transform.is_none() && doc.current_view.is_none())
        .map(|box_| {
            let origin = (box_.min_x, box_.min_y);
            let rebased = SvgViewBox { min_x: 0.0, min_y: 0.0, ..box_ };
            let rebased_transform = raster_transform(view_box_transform(rebased, viewport_w,
                viewport_h, parse_preserve_aspect_ratio(root_aspect)))
                .post_translate(pads[3] as f32, pads[0] as f32);
            RootViewBoxMapping { transform, origin, rebased_transform }
        });
    initial_state.root_view_box_mapping = root_view_box_mapping.as_ref();
    bind_svg_blend_target(doc, &pixmap);
    paint_node(
        &doc.root,
        &mut pixmap,
        initial_state,
        transform,
        &id_map,
        &styles,
        &mut Vec::new(),
        &mut Vec::new(),
        None,
        true,
        dom_root,
    );
    Some((pixmap.take(), pads))
}

/// The root element's font metrics (`rex`, `rch`, `rcap`, `ric`, `rlh` in
/// SVG length attributes), measured once per raster entry by the caller
/// with the shared `font_relative_ratios`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SvgRootFontMetrics {
    pub ratios: crate::types::FontRelativeRatios,
    pub line_height: Option<crate::types::LineHeightBasis>,
}

impl SvgRootFontMetrics {
    pub(crate) fn measure(fonts: &mut cosmic_text::FontSystem, root: &crate::types::ComputedStyle) -> Self {
        Self {
            ratios: crate::layout::inline_layout::font_relative_ratios(fonts, root),
            line_height: crate::layout::line_height_basis(Some(fonts), root),
        }
    }
}

thread_local! {
    /// An element's font metrics by its (unzoomed) style `Arc`, kept alive
    /// here so the identity stays valid: measured once, not per raster.
    static ELEMENT_FONT_METRICS: RefCell<HashMap<usize, (Arc<crate::types::ComputedStyle>,
        crate::types::FontRelativeRatios, Option<crate::types::LineHeightBasis>)>> = RefCell::new(HashMap::new());
}

/// The metrics a length attribute's `ex`/`ch`/`cap`/`ic`/`lh` (and `r*`)
/// resolve with: the element's font, measured lazily (only for such a
/// length) and cached per style `Arc`; the root's from the raster entry.
fn svg_font_metrics(state: &PaintState) -> crate::types::FontRelativeMetrics {
    let root = state.root_font_metrics.unwrap_or_default();
    let mut metrics = crate::types::FontRelativeMetrics {
        root: root.ratios, root_line_height: root.line_height, ..Default::default() };
    let Some(style) = &state.metrics_style else { return metrics; };
    let key = Arc::as_ptr(style) as usize;
    let cached = ELEMENT_FONT_METRICS.with(|cache| cache.borrow().get(&key).map(|(_, ratios, line)| (*ratios, *line)));
    let measured = cached.or_else(|| {
        let system = state.text_system.as_ref()?;
        let mut system = system.try_borrow_mut().ok()?;
        let fonts = &mut *system.fonts;
        let ratios = crate::layout::inline_layout::font_relative_ratios(fonts, style);
        let line = crate::layout::line_height_basis(Some(fonts), style);
        ELEMENT_FONT_METRICS.with(|cache| {
            let mut cache = cache.borrow_mut();
            // Bounded: styles are per element; a long session sheds them.
            if cache.len() >= 4096 { cache.clear(); }
            cache.insert(key, (style.clone(), ratios, line));
        });
        Some((ratios, line))
    });
    if let Some((ratios, line)) = measured {
        metrics.current = ratios;
        metrics.line_height = line;
    }
    metrics
}

/// SVG attributes resolve against the unzoomed root. Cascaded CSS
/// geometry still needs the computed root font that its rem terms expect.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SvgRootFontSize {
    pub(crate) unzoomed: f32,
    pub(crate) computed: f32,
}

impl SvgRootFontSize {
    pub(crate) fn new(computed: f32, root_zoom: f32) -> Self {
        Self { unzoomed: computed / root_zoom.max(f32::MIN_POSITIVE), computed }
    }
}

/// The state the root of `doc` starts from: the one setup painting and the
/// geometry queries (`element_object_bbox`) share.
#[allow(clippy::too_many_arguments)]
fn initial_paint_state<'f>(
    doc: &SvgDocument,
    image_viewport: bool,
    root_font_size: Option<SvgRootFontSize>,
    dom_root: Option<&'f WebCore>,
    page_viewport: Option<(f32, f32)>,
    fonts: Option<&'f mut cosmic_text::FontSystem>,
    (current_color, fill, stroke): (Color, Option<Color>, Option<Color>),
    custom_props: &crate::types::var_map::VarMap,
    (viewport_width, viewport_height): (f32, f32),
) -> PaintState<'f> {
    let mut initial_state = PaintState::default();
    if let Some(size) = root_font_size.filter(|size| size.unzoomed.is_finite() && size.unzoomed >= 0.0) {
        initial_state.root_font_size = size.unzoomed;
        initial_state.computed_root_font_size = Some(size.computed);
        initial_state.outer_root_font_size = true;
    }
    initial_state.target_id = doc.target_id.clone();
    initial_state.text_lines = Arc::clone(&doc.text_lines);
    initial_state.quirks = doc.quirks;
    initial_state.external_images_allowed = !doc.image_document && !image_viewport;
    if initial_state.external_images_allowed {
        initial_state.cors_gradient_documents = doc.cors_gradient_documents.clone();
    }
    let mut images = HashMap::new();
    collect_svg_images(doc, &mut images);
    initial_state.image_resources = Arc::new(images);
    initial_state.dom_root = dom_root;
    initial_state.page_viewport = page_viewport.filter(|_| dom_root.is_some());
    initial_state.text_system = fonts.map(|fonts| {
        Rc::new(RefCell::new(BorrowedSvgText {
            fonts,
            swash: GlyphRasterCache::new(),
        }))
    });
    initial_state.current_color = current_color;
    initial_state.fill = fill.map(PaintSource::Color);
    initial_state.stroke = stroke.map(PaintSource::Color);
    initial_state.custom_props = custom_props.clone();
    initial_state.initial_custom_props = Arc::new(custom_props.clone());
    initial_state.viewport_width = viewport_width;
    initial_state.viewport_height = viewport_height;
    initial_state
}

#[path = "paint_intersection.rs"]
mod intersection_query;
pub(crate) use intersection_query::element_intersection_list;

/// SVG 2 §5.10.1: the object bounding box of element `id` in its own user
/// space (`getBBox()`, fill geometry, no stroke). The state is the chain
/// `svg_bbox` itself descends, `state_for_node` from the inline `<svg>` root
/// that holds the element's native tree down its `svg_tree_path`.
pub(crate) fn element_object_bbox(doc: &crate::types::Document, id: u32) -> Option<tiny_skia::Rect> {
    with_element_paint_state(doc, id, |node, state, styles, ancestors, dom, svg|
        svg_bbox(node, state, styles, ancestors, 0, BBoxKind::query(false, svg), dom))
}

/// SVG 2 §5.10.1: the stroke bounding box of element `id` in its own user
/// space, used by `getBBox({stroke:true})`.
pub(crate) fn element_stroke_bbox(doc: &crate::types::Document, id: u32) -> Option<tiny_skia::Rect> {
    with_element_paint_state(doc, id, |node, state, styles, ancestors, dom, svg| {
        if let Some(stroke) = state.dom_root
            .and_then(|root| root.svg_document.as_deref())
            .and_then(|svg| svg.projected_text_geometry.as_deref())
            .and_then(|bounds| bounds.get(&id))
            .and_then(|geometry| geometry.stroke)
        {
            let fill = svg_leaf_bbox(node, state, styles, ancestors, BBoxKind::query(false, svg), dom);
            return match (fill, stroke) {
                (Some(fill), Some(stroke)) => fill.join(&stroke),
                (fill, stroke) => fill.or(stroke),
            };
        }
        svg_bbox(node, state, styles, ancestors, 0, BBoxKind::query(true, svg), dom)
    })
}

pub(crate) fn element_bbox_with_fill_stroke(doc: &crate::types::Document, id: u32,
    fill: bool, stroke: bool) -> Option<tiny_skia::Rect> {
    if fill {
        return if stroke { element_stroke_bbox(doc, id) } else { element_object_bbox(doc, id) };
    }
    with_element_paint_state(doc, id, |node, state, styles, ancestors, dom, svg|
        svg_bbox(node, state, styles, ancestors, 0, BBoxKind::Query { fill, stroke, svg, projected: true }, dom))
}

/// SVG 2 §9.3.1 `getTotalLength()`: the length of element `id`'s shape
/// path (`node_path`, the geometry the painter fills) in its user space;
/// `None` for an element that is not a shape in a rendered inline `<svg>`.
pub(crate) fn element_total_length(doc: &crate::types::Document, id: u32) -> Option<f32> {
    with_element_paint_state(doc, id, |node, state, _, _, _, _|
        node_path(node, state).map(|path| super::path::measured_path_length(&path)))
}

/// SVG 2 §4.4.3: a point at a clamped distance in the shape's user space.
pub(crate) fn element_point_at_length(doc: &crate::types::Document, id: u32, distance: f32)
    -> Option<(f32, f32)>
{
    if !distance.is_finite() { return None; }
    with_element_paint_state(doc, id, |node, state, _, _, _, _| {
        let path = node_path(node, state)?;
        super::path::measure_path(&path).point_at_distance(distance)
            .map(|(x, y, _)| (x, y))
            .or_else(|| path.points().first().map(|point| (point.x, point.y)))
    })
}

pub(crate) fn element_is_point_in_fill(doc: &crate::types::Document, id: u32, point: (f64, f64))
    -> Option<bool>
{
    if !(point.0.is_finite() && point.1.is_finite()) { return Some(false); }
    with_element_paint_state(doc, id, |node, state, _, _, _, _| {
        let path = node_path(node, state)?;
        Some(super::path::fill_contains_point(&path, state.fill_rule, point))
    })
}

pub(crate) fn element_is_point_in_stroke(doc: &crate::types::Document, id: u32, point: (f64, f64))
    -> Option<bool>
{
    if !(point.0.is_finite() && point.1.is_finite()) { return Some(false); }
    with_element_geometry(doc, id, true, |node, state, _, _, _, _, host| {
        let path = node_path(node, state)?;
        if state.stroke_width <= 0.0 { return Some(false); }
        let host = host?;
        let device_space = state.non_scaling_stroke && !is_similarity(host);
        let host_scale = transform_scale(host);
        if !host_scale.is_finite() { return Some(false); }
        let scale = if state.non_scaling_stroke && !device_space { host_scale } else { 1.0 };
        let mut stroke = svg_shape_stroke_geometry(&path, state, scale);
        let resolution = if device_space { 1.0 }
            else { tiny_skia::PathStroker::compute_resolution_scale(&host).max(1.0) };
        let (path, point) = if device_space {
            let Some(mapped) = path.transform(host) else { return Some(false); };
            (mapped, (
                point.0 * f64::from(host.sx) + point.1 * f64::from(host.kx),
                point.0 * f64::from(host.ky) + point.1 * f64::from(host.sy),
            ))
        } else { (path, point) };
        // tiny-skia's path stroker builds the solid outline of its input.
        let path = if let Some(dash) = stroke.dash.take() {
            let Some(dashed) = path.dash(&dash, resolution) else { return Some(false); };
            dashed
        } else { path };
        Some(path.stroke(&stroke, resolution).is_some_and(|outline|
            super::path::fill_contains_point(&outline, FillRule::Winding, point)))
    })
}

/// Sparse eligibility check for projected text after cascade. A span or
/// first letter can paint a stroke even when the root text has none.
pub(crate) fn projected_text_has_stroke(node: &WebCore) -> bool {
    let stroke = |style: &crate::types::ComputedStyle| {
        style.svg_stroke.is_some() || style.rare().svg_stroke_paint.is_some()
            || crate::css::fill_stroke::channel_selected(style, crate::css::fill_stroke::Target::Stroke)
    };
    stroke(&node.style) || node.style.first_letter_style.as_deref().is_some_and(stroke)
        || node.children.iter().filter(|child| {
            child.tag == "tspan" || child.tag.eq_ignore_ascii_case("textPath")
        }).any(projected_text_has_stroke)
}

pub(crate) struct ProjectedTextGeometryCandidate {
    pub(crate) id: u32,
    pub(crate) path: Vec<usize>,
    pub(crate) cells: bool,
    pub(crate) span_cells: bool,
    pub(crate) stroke: bool,
}

/// CSSOM glyph-cell and stroke geometry for the live projection. Use the
/// document fonts after its wrapped lines have been finalized.
pub(crate) fn projected_text_geometry(
    root: &WebCore,
    candidates: &[ProjectedTextGeometryCandidate],
    fonts: &mut cosmic_text::FontSystem,
    root_font_px: f32,
    page_viewport: (f32, f32),
) -> Option<super::tree::ProjectedTextGeometry> {
    let svg = root.svg_document.as_deref()?;
    // A font relayout can run inside the renderer's selection scope.
    let _selection = SELECTED_SVG_TEXT.with(|selection| {
        let mut selection = selection.borrow_mut();
        (!selection.is_empty()).then(|| SelectedSvgTextScope {
            previous: std::mem::take(&mut *selection),
        })
    });
    let styles = collect_style_rules(&svg.root);
    let mut ids = HashMap::new();
    collect_id_nodes(&svg.root, &mut ids);
    collect_external_ids(svg, &mut ids);
    let initial = projected_initial_paint_state(root, svg, SvgRootFontSize::new(root_font_px, 1.0),
        page_viewport, Some(fonts));
    let root_state = state_for_node(&svg.root, initial, &styles, &[], Some(root));
    let mut scratch = Pixmap::new(1, 1)?;
    let mut result = HashMap::with_capacity(candidates.len());
    for &ProjectedTextGeometryCandidate { id, ref path, cells, span_cells, stroke } in candidates {
        let resolved = || {
            let mut ancestors = Vec::with_capacity(path.len());
            let mut node = &svg.root;
            let mut dom = root;
            let mut state = root_state.clone();
            for &index in path {
                ancestors.push(node);
                node = node.children.get(index)?;
                dom = svg_dom_child(dom, index)?;
                state = state_for_node(node, state, &styles, &ancestors, Some(dom));
                if matches!(node.kind, SvgElementKind::Svg) {
                    set_projected_nested_svg_viewport(node, &mut state, None);
                }
            }
            (dom.node_id == id && matches!(node.kind, SvgElementKind::Text))
                .then_some((node, dom, state, ancestors))
        };
        let Some((node, dom, state, mut ancestors)) = resolved() else { continue; };
        let mut measure = |pass| {
            let _pass = enter_text_paint_pass(pass);
            paint_text(node, &mut scratch, &state, Transform::identity(), None, &ids,
                &styles, &mut ancestors, Some(dom));
        };
        let cells = (cells || span_cells).then(|| {
            let capture = TextCellCapture {
                bounds: Rc::new(Cell::new(None)),
                by_node: span_cells.then(|| Rc::new(RefCell::new(HashMap::new()))),
            };
            measure(TextPaintPass::GlyphCells(capture.clone()));
            capture.by_node.as_ref().map_or_else(|| capture.bounds.get(), |nodes|
                project_svg_text_span_cells(node, dom, &nodes.borrow(), &mut result))
        });
        let stroke = stroke.then(|| {
            let bounds = Rc::new(Cell::new(None));
            measure(TextPaintPass::StrokeBounds(Rc::clone(&bounds)));
            bounds.get()
        });
        result.insert(id, super::tree::ProjectedTextBounds { cells, stroke });
    }
    Some(result)
}

/// Join captured runs through the displayed DOM text subtree, with each box
/// still in the enclosing text element's local coordinate space.
fn project_svg_text_span_cells(node: &SvgNode, dom: &WebCore,
    cells: &HashMap<usize, tiny_skia::Rect>, result: &mut super::tree::ProjectedTextGeometry)
    -> Option<tiny_skia::Rect> {
    let mut indexed = Vec::<(u32, Option<usize>, Option<tiny_skia::Rect>)>::new();
    let mut pending = vec![(node, dom, None)];
    while let Some((node, dom, parent)) = pending.pop() {
        if dom.style.box_.display == crate::types::Display::None { continue; }
        let index = indexed.len();
        indexed.push((dom.node_id, parent, cells.get(&(node as *const SvgNode as usize)).copied()));
        pending.extend(node.children.iter().enumerate().filter_map(|(index_in_parent, child)| {
            matches!(child.kind, SvgElementKind::Tspan | SvgElementKind::TextPath | SvgElementKind::Anchor)
                .then(|| svg_dom_child(dom, index_in_parent).map(|child_dom| (child, child_dom, Some(index))))
                .flatten()
        }));
    }
    for index in (1..indexed.len()).rev() {
        let (owner, parent, bounds) = indexed[index];
        result.insert(owner, super::tree::ProjectedTextBounds { cells: Some(bounds), stroke: None });
        if let (Some(parent), Some(bounds)) = (parent, bounds) {
            let combined = &mut indexed[parent].2;
            *combined = combined.and_then(|previous| previous.join(&bounds)).or(Some(bounds));
        }
    }
    indexed.first().and_then(|entry| entry.2)
}

/// SVG 2 §8.9: projected descendants use the closest SVG viewport in
/// its user units, which are the viewBox dimensions when one is present.
fn set_projected_nested_svg_viewport(
    node: &SvgNode, state: &mut PaintState, host_matrix: Option<&mut Transform>,
) {
    let width = attr_length(node, "width", LengthAxis::X, state).unwrap_or(state.viewport_width);
    let height = attr_length(node, "height", LengthAxis::Y, state).unwrap_or(state.viewport_height);
    let view_box = node.attr_ascii_case_insensitive("viewBox")
        .and_then(|value| parse_view_box(Some(value)))
        .filter(|view| view.width >= 0.0 && view.height >= 0.0);
    if let (Some(view), Some(host)) = (view_box, host_matrix) {
        let viewport = view_box_transform(view, width.max(0.0), height.max(0.0),
            parse_preserve_aspect_ratio(node.attr_ascii_case_insensitive("preserveAspectRatio")));
        *host = host.pre_concat(viewport);
    }
    (state.viewport_width, state.viewport_height) = view_box
        .map_or((width.max(0.0), height.max(0.0)), |view| (view.width, view.height));
}

fn projected_initial_paint_state<'f>(
    root: &'f WebCore,
    svg: &SvgDocument,
    root_font_px: SvgRootFontSize,
    page_viewport: (f32, f32),
    fonts: Option<&'f mut cosmic_text::FontSystem>,
) -> PaintState<'f> {
    let (root_view_box, _) = super::geometry::root_view_attributes(svg);
    let view_box = root_view_box.and_then(|value| parse_view_box(Some(value)));
    let content = root.layout.content_rect;
    let style = &root.style;
    let viewport_size = zoomed_viewport_user_size(view_box, root.svg_viewbox_w, root.svg_viewbox_h,
        content.w.round().max(0.0) as u32, content.h.round().max(0.0) as u32,
        crate::css::zoom::effective(style).max(f32::MIN_POSITIVE));
    initial_paint_state(svg, false, Some(root_font_px), Some(root), Some(page_viewport), fonts,
        (style.text.color, style.svg_fill,
            (style.rare().specified_svg_paint_props & crate::types::SPECIFIED_SVG_STROKE != 0)
                .then_some(style.svg_stroke).flatten()), &style.custom_props, viewport_size)
}

/// Runs `f` on element `id`'s native node with the paint state the
/// painter would give it: `state_for_node` from the inline `<svg>` root
/// that holds the element's native tree down its `svg_tree_path`.
fn with_element_paint_state<T>(doc: &crate::types::Document, id: u32,
    f: impl for<'b> FnOnce(&'b SvgNode, &PaintState, &[CssRule], &mut Vec<&'b SvgNode>, Option<&WebCore>, &'b SvgDocument) -> Option<T>)
    -> Option<T> {
    with_element_geometry(doc, id, false, |node, state, styles, ancestors, dom, svg, _|
        f(node, state, styles, ancestors, dom, svg))
}

/// Track the matrix used by SVG paint only for geometry that depends on
/// the host coordinate space. An outer CSS transform is applied after SVG
/// rasterization and is outside this space.
fn with_element_geometry<T>(doc: &crate::types::Document, id: u32, track_host_matrix: bool,
    f: impl for<'b> FnOnce(&'b SvgNode, &PaintState, &[CssRule], &mut Vec<&'b SvgNode>, Option<&WebCore>,
        &'b SvgDocument, Option<Transform>) -> Option<T>) -> Option<T> {
    // The DOM ancestors of `id`, root first.
    let mut chain: Vec<&WebCore> = Vec::new();
    let mut stack = vec![(&doc.root, 0usize)];
    let mut found = false;
    while let Some((node, depth)) = stack.pop() {
        chain.truncate(depth);
        chain.push(node);
        if node.node_id == id { found = true; break; }
        stack.extend(node.children.iter().rev().map(|child| (child, depth + 1)));
    }
    if !found { return None; }
    let target_path = chain.last()?.svg_tree_path.clone()?;
    let root_dom = *chain.iter().rev().find(|node| node.svg_document.is_some())?;
    let svg = root_dom.svg_document.as_deref()?;
    let root_font_px = SvgRootFontSize::new(doc.root_font_px(), crate::css::zoom::effective(&doc.root.style));
    let initial = projected_initial_paint_state(root_dom, svg, root_font_px,
        (doc.viewport_w, doc.viewport_h), None);
    let styles = collect_style_rules(&svg.root);
    let mut node = &svg.root;
    let mut dom = Some(root_dom);
    let mut state = state_for_node(node, initial, &styles, &[], dom);
    let mut ancestors: Vec<&SvgNode> = Vec::new();
    let mut host_matrix = track_host_matrix.then(|| projected_svg_host_transform(root_dom, svg));
    let mut chain = target_path.into_iter();
    loop {
        if let Some(host) = host_matrix.as_mut()
            && let Some(local) = svg_local_transform_with_bbox(node, &state, &styles, &ancestors, None, dom)
        {
            *host = host.pre_concat(local);
        }
        let Some(index) = chain.next() else { break; };
        if !ancestors.is_empty() && matches!(node.kind, SvgElementKind::Svg) {
            set_projected_nested_svg_viewport(node, &mut state, host_matrix.as_mut());
        }
        ancestors.push(node);
        node = node.children.get(index)?;
        dom = dom.and_then(|dom| svg_dom_child(dom, index));
        state = state_for_node(node, state, &styles, &ancestors, dom);
    }
    // Stroke membership measures the same point and outline. Translation
    // cancels and need not round them into large host-coordinate origins.
    let host_matrix = host_matrix.map(|mut host| { host.tx = 0.0; host.ty = 0.0; host });
    f(node, &state, &styles, &mut ancestors, dom, svg, host_matrix)
}

fn projected_svg_host_transform(root: &WebCore, doc: &SvgDocument) -> Transform {
    let (view_box, aspect) = super::geometry::root_view_attributes(doc);
    let view_box = parse_view_box(view_box).filter(|view| view.width >= 0.0 && view.height >= 0.0);
    let content = root.layout.content_rect;
    let zoom = crate::css::zoom::effective(&root.style).max(f32::MIN_POSITIVE);
    let mut host = svg_viewport_mapping(view_box, aspect, (content.w, content.h),
        (root.svg_viewbox_w, root.svg_viewbox_h), zoom);
    if let Some(view) = super::geometry::root_view_transform(doc) {
        host = host.pre_concat(view);
    }
    if let Some((_, _, scale)) = doc.current_view {
        host = host.post_scale(scale, scale);
    }
    host
}

pub fn rasterize_svg_intrinsic(svg: &str) -> Option<(Vec<u8>, u32, u32)> {
    let doc = parse_svg_document(svg).ok()?;
    rasterize_svg_document_intrinsic(&doc)
}

pub fn rasterize_svg_document_intrinsic(doc: &SvgDocument) -> Option<(Vec<u8>, u32, u32)> {
    let intrinsic = intrinsic_size(&doc).unwrap_or((0.0, 0.0));
    let (w, h) = intrinsic;
    let w = w.ceil().max(1.0) as u32;
    let h = h.ceil().max(1.0) as u32;
    rasterize_svg_document_to_rgba(
        &doc,
        w,
        h,
        intrinsic,
        Color::BLACK,
        Some(Color::BLACK),
        None,
    )
    .map(|rgba| (rgba, w, h))
}

fn collect_id_nodes<'a>(node: &'a SvgNode, ids: &mut HashMap<String, &'a SvgNode>) {
    if let Some(id) = node.attr("id") {
        ids.insert(id.to_string(), node);
    }
    for child in &node.children {
        collect_id_nodes(child, ids);
    }
}

fn collect_svg_images(doc: &SvgDocument, images: &mut HashMap<usize, super::tree::SvgImageResource>) {
    fn collect(node: &SvgNode, doc: &SvgDocument, images: &mut HashMap<usize, super::tree::SvgImageResource>) {
        if matches!(node.kind, SvgElementKind::Image | SvgElementKind::FeImage)
            && let Some(href) = node.reference_href()
            && let Some(resource) = doc.external_images.get(href)
        { images.insert(node as *const SvgNode as usize, resource.clone()); }
        for child in &node.children { collect(child, doc, images); }
    }
    collect(&doc.root, doc, images);
    for external in doc.external_documents.values() { collect_svg_images(external, images); }
}

/// Indexes every element of `doc`'s external documents under `source#id`
/// (`source#` is the document's root). A referenced document's own
/// references are indexed under its key too (`source#nested#id`), so
/// `external_document_ids` gives each document its whole view.
fn collect_external_ids<'a>(doc: &'a SvgDocument, ids: &mut HashMap<String, &'a SvgNode>) {
    fn collect<'a>(doc: &'a SvgDocument, prefix: &str, depth: usize, ids: &mut HashMap<String, &'a SvgNode>) {
        // Documents are immutable snapshots, so references form no cycle;
        // the depth only bounds a pathological chain.
        if depth > 8 { return; }
        for (source, external) in doc.external_documents.iter() {
            let key = format!("{prefix}{source}#");
            ids.insert(key.clone(), &external.root);
            let mut local = HashMap::new();
            collect_id_nodes(&external.root, &mut local);
            for (id, node) in local {
                ids.insert(format!("{key}{id}"), node);
            }
            collect(external, &key, depth + 1, ids);
        }
    }
    collect(doc, "", 0, ids);
}

/// The id index of the external document referenced as `source`: its
/// elements and its own external references, from the referencing
/// document's index (`collect_external_ids`).
fn external_document_ids<'a>(ids: &HashMap<String, &'a SvgNode>, source: &str) -> HashMap<String, &'a SvgNode> {
    let prefix = format!("{source}#");
    ids.iter()
        .filter_map(|(key, node)| key.strip_prefix(&prefix)
            .filter(|rest| !rest.is_empty())
            .map(|rest| (rest.to_owned(), *node)))
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct SvgMaskDefinition<'a> {
    pub document: &'a SvgDocument,
    pub dom_root: Option<&'a WebCore>,
}

/// Same-document resources share one index, including hidden definition libraries.
pub(crate) fn document_svg_resources(root: &WebCore) -> (
    HashMap<String, &SvgNode>, HashMap<String, SvgMaskDefinition<'_>>,
) {
    document_svg_resources_with(root, &[])
}

/// The inline `<svg>` roots with live SMIL overrides whose elements another
/// root references (`<use href="#id">`, `url(#id)`), each as its document
/// with the overrides applied, keyed by the root's node id. A `<use>`
/// instance mirrors the animated state of the element it references (SVG 2
/// §5.6.3), also when that element sits in a `display: none` root whose
/// timeline keeps running (WPT svg/animations
/// `use-animate-display-none-symbol`). Empty, with one walk of the box
/// tree, when no root animates.
pub(crate) fn animated_svg_resource_documents(root: &WebCore) -> Vec<(u32, SvgDocument)> {
    let mut roots: Vec<&WebCore> = Vec::new();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        if node.tag == "svg" && node.svg_document.is_some() {
            roots.push(node);
            continue;
        }
        nodes.extend(node.children.iter().rev());
    }
    if roots.len() < 2 || roots.iter().all(|root| root.svg_animation_overrides.is_empty()) {
        return Vec::new();
    }
    animated_cross_referenced_roots(&roots)
}

#[inline(never)]
fn animated_cross_referenced_roots(roots: &[&WebCore]) -> Vec<(u32, SvgDocument)> {
    fn references<'a>(node: &'a SvgNode, out: &mut std::collections::HashSet<&'a str>) {
        if let Some(id) = node.reference_href().and_then(|href| href.strip_prefix('#')) {
            out.insert(id);
        }
        for attr in &node.attributes {
            if let Some(id) = parse_url_id(&attr.value) { out.insert(id); }
        }
        for child in &node.children { references(child, out); }
    }
    fn has_id(node: &SvgNode, ids: &std::collections::HashSet<&str>) -> bool {
        node.attr("id").is_some_and(|id| ids.contains(id)) || node.children.iter().any(|child| has_id(child, ids))
    }
    // Each root's references, collected once: id -> the referencing roots.
    let mut referenced: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, root) in roots.iter().enumerate() {
        let Some(doc) = root.svg_document.as_deref() else { continue };
        let mut own = std::collections::HashSet::new();
        references(&doc.root, &mut own);
        for id in own { referenced.entry(id).or_default().push(index); }
    }
    let mut animated = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        if root.svg_animation_overrides.is_empty() { continue; }
        let Some(doc) = root.svg_document.as_deref() else { continue };
        let elsewhere: std::collections::HashSet<&str> = referenced.iter()
            .filter(|(_, by)| by.iter().any(|by| *by != index)).map(|(id, _)| *id).collect();
        if !elsewhere.is_empty() && has_id(&doc.root, &elsewhere) {
            animated.push((root.node_id,
                super::svg_document_with_animation_overrides(doc, &root.svg_animation_overrides)));
        }
    }
    animated
}

/// `document_svg_resources`, with each root listed in `animated`
/// (`animated_svg_resource_documents`) indexed by its animated document.
pub(crate) fn document_svg_resources_with<'a>(root: &'a WebCore, animated: &'a [(u32, SvgDocument)]) -> (
    HashMap<String, &'a SvgNode>, HashMap<String, SvgMaskDefinition<'a>>,
) {
    let mut ids = HashMap::new();
    let mut masks = HashMap::new();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        if node.tag == "svg" {
            let live = animated.iter().find(|(id, _)| *id == node.node_id).map(|(_, doc)| doc);
            if let Some(doc) = live.or(node.svg_document.as_deref()) {
                collect_external_ids(doc, &mut ids);
                let mut svg_nodes = vec![&doc.root];
                while let Some(svg) = svg_nodes.pop() {
                    if let Some(id) = svg.attr("id") {
                        ids.entry(id.to_string()).or_insert(svg);
                        // `<clipPath>`s share the index: CSS `clip-path: url()` on boxes.
                        // `<filter>`s too: CSS `filter: url()` on boxes.
                        if matches!(svg.kind, SvgElementKind::Mask | SvgElementKind::ClipPath | SvgElementKind::Filter) {
                            masks.entry(id.to_string()).or_insert(SvgMaskDefinition {
                                document: doc, dom_root: Some(node),
                            });
                        }
                    }
                    svg_nodes.extend(svg.children.iter().rev());
                }
                continue;
            }
        }
        nodes.extend(node.children.iter().rev());
    }
    (ids, masks)
}

fn collect_style_rules(node: &SvgNode) -> Vec<CssRule> {
    let mut rules = Vec::new();
    collect_style_rules_into(node, &mut rules);
    rules
}

fn collect_style_rules_into(node: &SvgNode, rules: &mut Vec<CssRule>) {
    if matches!(node.kind, SvgElementKind::Style) {
        if let Some(parsed) = parse_stylesheet(&node.text) {
            rules.extend(parsed);
        }
    }
    for child in &node.children {
        collect_style_rules_into(child, rules);
    }
}

fn paint_node<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    inherited: PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
) {
    paint_node_impl(node, pixmap, &inherited, transform, ids, styles, ancestors,
        stack, clip, allow_filter, dom_node, false);
}

/// `paint_node` from a borrowed parent state: the recursive callers
/// (`paint_children`, `paint_use`, markers, masks) pass their own state
/// instead of a clone in their frame; the child's state is built on the heap.
#[inline]
fn paint_node_ref<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    inherited: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
) {
    paint_node_impl(node, pixmap, inherited, transform, ids, styles, ancestors,
        stack, clip, allow_filter, dom_node, false);
}

/// One element's paint setup (`prepare_node_paint`): its state, user-space
/// transform and the clips it adds. Boxed, so `paint_node_impl`, which
/// recurses once per container and `use` level, holds one pointer.
struct NodePaint<'f> {
    state: PaintState<'f>,
    transform: Transform,
    nested_viewport_clip: Option<Mask>,
    local_mask: Option<Mask>,
    hidden_container: bool,
}

/// Whether reference expansion may go one level deeper. Every `use`,
/// marker, mask, pattern and filter reference pushes one entry on `stack`
/// (a reference cycle is an error, SVG 2 §5.6.2, and is stopped where it
/// is followed); the expansion stops at the depth every pass shares
/// (`stack_guard::MAX_TREE_DEPTH`), like the element nesting.
#[inline]
fn reference_depth_allows(stack: &[String]) -> bool {
    stack.len() <= crate::layout::stack_guard::max_tree_depth()
}

fn paint_node_impl<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    inherited: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
    filter_source: bool,
) {
    // Reference expansion can be exponentially larger than the parsed tree:
    // `remaining_nodes` bounds the work. Element nesting (`ancestors`) and
    // reference nesting (`stack`) each stop at the depth every pass shares
    // (`stack_guard::MAX_TREE_DEPTH`); the frames below are sized for it
    // (release: about 2 KB per `<g><use>` level, see
    // `tests::test_stack_depth`). Debug builds also stop when the stack runs
    // low (their frames are several times larger).
    let remaining = inherited.remaining_nodes.get();
    if remaining == 0 || !reference_depth_allows(stack)
        || ancestors.len() >= crate::layout::stack_guard::max_tree_depth()
        || !crate::layout::stack_guard::debug_stack_has_room()
    {
        return;
    }
    inherited.remaining_nodes.set(remaining - 1);
    #[cfg(test)]
    SVG_CONTAINER_PAINT_OPERATIONS.with(|count| {
        let (nodes, layers) = count.get();
        count.set((nodes + 1, layers));
    });
    let Some(prepared) = prepare_node_paint(node, pixmap.width(), pixmap.height(), inherited,
        transform, ids, styles, ancestors, stack, clip, allow_filter, dom_node, filter_source)
    else { return; };
    let prepared = &*prepared;
    let state = &prepared.state;
    // compositing-1 §5: the element (with its filter, clip, mask and opacity)
    // in its own layer, blended onto the backdrop of its isolated group.
    // `normal` costs this one byte test.
    if state.blend_mode != 0 && !filter_source && !ancestors.is_empty() {
        paint_node_blended(node, pixmap, inherited, transform, ids, styles, ancestors, stack, clip,
            allow_filter, dom_node, state.blend_mode);
        return;
    }
    let transform = prepared.transform;
    let active_clip = prepared.local_mask.as_ref()
        .or(prepared.nested_viewport_clip.as_ref())
        .or(clip);
    if allow_filter && !filter_source && (node.attr("filter").is_some()
        || node.attr("style").is_some_and(|style| style.contains("filter"))
        || dom_css_filter(dom_node).is_some())
        && paint_node_filtered(node, pixmap, state, transform, ids, styles, ancestors, stack,
            dom_node, active_clip)
    {
        return;
    }
    if !state.visible && !prepared.hidden_container { return; }
    if matches!(node.kind, SvgElementKind::Switch) {
        paint_switch_node(node, pixmap, state, transform, ids, styles, ancestors, stack,
            active_clip, allow_filter, dom_node);
        return;
    }
    if matches!(
        node.kind,
        SvgElementKind::Svg
            | SvgElementKind::Group
            | SvgElementKind::Anchor
            | SvgElementKind::Stop
            | SvgElementKind::Unknown(_)
    ) && (state.opacity < 0.999 || state.isolate
        // compositing-1 §3.2 (css-masking-1 §5.1, §7.1): a `clip-path` or
        // `mask` also makes the container an isolated group. The layer is
        // observable only when a descendant blends.
        || (prepared.local_mask.is_some() && subtree_blends(node, styles, dom_node)))
    {
        // This branch composites the complete child layer with group opacity.
        // Filters above retain their existing ordering; ID collection is separate.
        paint_children_in_opacity_layer(node, pixmap, state, transform, ids, styles, ancestors,
            stack, active_clip, allow_filter, dom_node);
        if matches!(node.kind, SvgElementKind::Group | SvgElementKind::Anchor) {
            paint_svg_outline(node, pixmap, state, transform, styles, ancestors, active_clip, dom_node);
        }
        return;
    }
    match node.kind {
        SvgElementKind::Svg
        | SvgElementKind::Group
        | SvgElementKind::Anchor
        | SvgElementKind::Stop
        | SvgElementKind::Unknown(_) => {}
        SvgElementKind::Defs
        | SvgElementKind::Mask
        | SvgElementKind::ClipPath
        | SvgElementKind::Pattern
        | SvgElementKind::Marker
        | SvgElementKind::LinearGradient
        | SvgElementKind::RadialGradient
        | SvgElementKind::Symbol
        | SvgElementKind::View
        | SvgElementKind::Cursor
        | SvgElementKind::Title
        | SvgElementKind::Desc
        | SvgElementKind::Metadata
        | SvgElementKind::Script
        | SvgElementKind::Animate
        | SvgElementKind::AnimateColor
        | SvgElementKind::AnimateTransform
        | SvgElementKind::AnimateMotion
        | SvgElementKind::MPath
        | SvgElementKind::Set
        | SvgElementKind::Filter
        | SvgElementKind::FeGaussianBlur
        | SvgElementKind::FeOffset
        | SvgElementKind::FeDropShadow
        | SvgElementKind::FeFlood
        | SvgElementKind::FeComposite
        | SvgElementKind::FeBlend
        | SvgElementKind::FeColorMatrix
        | SvgElementKind::FeComponentTransfer
        | SvgElementKind::FeFuncR
        | SvgElementKind::FeFuncG
        | SvgElementKind::FeFuncB
        | SvgElementKind::FeFuncA
        | SvgElementKind::FeMorphology
        | SvgElementKind::FeMerge
        | SvgElementKind::FeMergeNode
        | SvgElementKind::FeImage
        | SvgElementKind::FeTile
        | SvgElementKind::FeConvolveMatrix
        | SvgElementKind::FeDisplacementMap
        | SvgElementKind::Style => return,
        SvgElementKind::Use => {
            paint_use(node, pixmap, state, transform, ids, styles, ancestors, stack, active_clip);
            return;
        }
        SvgElementKind::Rect
        | SvgElementKind::Circle
        | SvgElementKind::Ellipse
        | SvgElementKind::Line
        | SvgElementKind::Polyline
        | SvgElementKind::Polygon
        | SvgElementKind::Path
        | SvgElementKind::Image => {
            // Filters and paint-server references push a resource id while their subtrees draw.
            paint_shape_kind(node, pixmap, state, transform, ids, styles, ancestors, stack, active_clip,
                dom_node, !filter_source && stack.is_empty());
            paint_svg_outline(node, pixmap, state, transform, styles, ancestors, active_clip, dom_node);
        }
        // Its content paints once, as the HTML it is (`paint_foreign_object`
        // renders it into its own layer, an isolated group per compositing-1
        // §3.2); its parsed SVG children are not painted again natively, which
        // drew them twice (a `mix-blend-mode` child then blended with its own
        // copy; WPT svg `foreignObject/isolation-with-svg`).
        SvgElementKind::ForeignObject => {
            paint_shape_kind(node, pixmap, state, transform, ids, styles, ancestors, stack, active_clip,
                dom_node, false);
            return;
        }
        SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath => {
            paint_text(node, pixmap, state, transform, active_clip, ids, styles, ancestors, dom_node);
            if matches!(node.kind, SvgElementKind::Text) {
                paint_svg_outline(node, pixmap, state, transform, styles, ancestors, active_clip, dom_node);
            }
            return;
        }
        _ => {}
    }
    paint_children(node, pixmap, state, transform, ids, styles, ancestors, stack, active_clip,
        allow_filter, dom_node);
    // A container's ring (an `<a>`'s focus ring, `outline: auto`) encloses
    // its children's object bounding boxes.
    if matches!(node.kind, SvgElementKind::Group | SvgElementKind::Anchor) {
        paint_svg_outline(node, pixmap, state, transform, styles, ancestors, active_clip, dom_node);
    }
}

/// css-ui-4 §3 `outline` on an SVG graphics element (a shape, image or
/// `<text>`) or a `<g>`/`<a>` container (the union of its children, so a
/// focused link's `outline: auto` ring takes this path too): the ring is
/// drawn around the element's object bounding box
/// (`svg_bbox`, fill geometry, in its own user space, through its
/// transform), after its content, with the HTML outline geometry
/// (`ComputedStyle::outline_geometry`: width, offset, `auto`) and the one
/// outline painter (`display_list_replay::paint_outline`). It comes from the
/// projected element's computed style, so an SVG image's own sheets draw
/// none. Chrome 155 rings the same box (WPT svg `painting/svg-with-outline`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_svg_outline(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    styles: &[CssRule],
    ancestors: &[&SvgNode],
    clip: Option<&Mask>,
    dom_node: Option<&WebCore>,
) {
    let Some(dom) = dom_node else { return; };
    if dom.style.border.outline_style == crate::types::BorderStyle::None || !state.visible { return; }
    let style = user_space_style(&dom.style);
    let mut chain = ancestors.to_vec();
    let Some(bbox) = svg_bbox(node, state, styles, &mut chain, 0, BBoxKind::Fill, Some(dom)) else { return; };
    let (viewport_w, viewport_h) = state.page_viewport.unwrap_or((state.viewport_width, state.viewport_height));
    let ctx = crate::types::TransformCtx {
        font_px: state.font_size, root_font_px: state.root_font_size, viewport_w, viewport_h,
    };
    let border = crate::types::Rect::new(bbox.x(), bbox.y(), bbox.width(), bbox.height());
    let outline = style.outline_geometry(border, ctx);
    if outline.width <= 0.0 { return; }
    // The focus ring rounds a square box as the HTML one does.
    let corner = if style.border.outline_auto { crate::types::OUTLINE_AUTO_RING_PX * 2.0 } else { 0.0 };
    crate::renderer::display_list_replay::paint_outline(pixmap, &outline.rect, outline.width,
        style.border.outline_color, crate::renderer::display_list_builder::bstyle(style.border.outline_style),
        ([corner; 4], [corner; 4]), transform, clip);
}

/// The element's state, transform, nested-viewport clip and mask/clip-path
/// coverage, or `None` when it paints nothing (`display: none`, hidden,
/// zero group opacity). Out of line and boxed: see `NodePaint`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
/// Whether `node` is an element in another namespace than SVG: its DOM
/// element says so, or (an SVG document without projected DOM) its name
/// carries a prefix other than `svg:`.
fn is_foreign_namespace_element(node: &SvgNode, dom_node: Option<&WebCore>) -> bool {
    let SvgElementKind::Unknown(name) = &node.kind else { return false };
    // A prefixed name other than `svg:` is another vocabulary's element even
    // where the parser kept it in the SVG namespace (an XML document read
    // by the HTML parser: WPT svg/struct `nested-svg-through-display-contents`).
    let foreign_prefix = name.split_once(':').is_some_and(|(prefix, _)| prefix != "svg");
    if let Some(dom) = dom_node {
        use crate::types::Namespace;
        return foreign_prefix
            || matches!(dom.namespaces.namespace(), Namespace::Html | Namespace::MathMl | Namespace::Other(_));
    }
    foreign_prefix
}

fn prepare_node_paint<'a, 'f>(
    node: &'a SvgNode,
    pixmap_width: u32,
    pixmap_height: u32,
    inherited: &PaintState<'f>,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
    filter_source: bool,
) -> Option<Box<NodePaint<'f>>> {
    // SVG 2 §5.8.4: an element whose conditional processing attributes
    // evaluate to false is not rendered (inside a `<switch>` or not).
    if !filter_source && !ancestors.is_empty() && !condition::switch_accepts(node) {
        return None;
    }
    // An element outside the SVG namespace (other than inside
    // `<foreignObject>`, which paints through the CSS box tree) is never
    // rendered, nor its subtree (SVG 2 §5.10 "unknown elements"; WPT
    // svg/struct `nested-svg-through-display-contents`).
    if !ancestors.is_empty() && is_foreign_namespace_element(node, dom_node) {
        return None;
    }
    let mut state = if filter_source { inherited.clone() }
        else { state_for_node(node, inherited.clone(), styles, ancestors, dom_node) };
    let use_viewport_size = std::mem::take(&mut state.use_viewport_size);
    // Filter Effects 1: a `visibility: hidden` element still runs its filter
    // (over an empty SourceGraphic), so an `feFlood` still paints (WPT
    // `svg-visibility-hidden-element-with-filter-*`).
    let hidden_filtered = !state.visible && allow_filter && !filter_source
        && node.attr("filter").is_some_and(|value| value.contains("url("));
    // A hidden container still paints descendants that are visible or
    // filtered (`visibility` inherits; each shape checks its own).
    let hidden_container = !state.visible && matches!(node.kind,
        SvgElementKind::Svg | SvgElementKind::Group | SvgElementKind::Anchor | SvgElementKind::Switch);
    if !state.displayed || (!state.visible && !hidden_filtered && !hidden_container)
        || elide_zero_opacity_container(state.opacity) {
        return None;
    }
    let mut transform = if filter_source { transform } else {
        svg_local_transform_with_bbox(node, &state, styles, ancestors, None, dom_node)
            .map(|local| transform.pre_concat(local))
            .unwrap_or(transform) };
    let mut nested_viewport_clip = None;
    if !filter_source && matches!(node.kind, SvgElementKind::Svg) && !ancestors.is_empty() {
        let viewport_transform = transform;
        let viewport_w = use_viewport_size[0]
            .or_else(|| attr_length(node, "width", LengthAxis::X, &state))
            .unwrap_or(state.viewport_width)
            .max(0.0);
        let viewport_h = use_viewport_size[1]
            .or_else(|| attr_length(node, "height", LengthAxis::Y, &state))
            .unwrap_or(state.viewport_height)
            .max(0.0);
        let x = attr_length(node, "x", LengthAxis::X, &state).unwrap_or(0.0);
        let y = attr_length(node, "y", LengthAxis::Y, &state).unwrap_or(0.0);
        state.viewport_width = viewport_w;
        state.viewport_height = viewport_h;
        if !state.overflow_visible {
            nested_viewport_clip = nested_svg_viewport_mask(
                pixmap_width,
                pixmap_height,
                viewport_transform,
                x,
                y,
                viewport_w,
                viewport_h,
                clip,
            );
        }
        transform = transform.pre_translate(x, y);
        let view_box = node.attr_ascii_case_insensitive("viewBox")
            .and_then(|value| parse_view_box(Some(value)))
            // SVG 2 §8.6: a negative size is an error (ignored) and a zero
            // one disables rendering of the element.
            .filter(|vb| vb.width >= 0.0 && vb.height >= 0.0);
        if view_box.is_some_and(|vb| vb.width == 0.0 || vb.height == 0.0) {
            return None;
        }
        if let Some(vb) = view_box
        {
            transform = transform.pre_concat(view_box_transform(
                vb,
                viewport_w,
                viewport_h,
                parse_preserve_aspect_ratio(
                    node.attr_ascii_case_insensitive("preserveAspectRatio"),
                ),
            ));
            // Inside a viewBox, the nearest viewport is the viewBox in user
            // units: percentages and `transform-box: view-box` resolve
            // against its size (SVG 2 §units, css-transforms-1
            // §transform-box; WPT `view-box-viewbox-nested`).
            state.viewport_width = vb.width.max(0.0);
            state.viewport_height = vb.height.max(0.0);
        }
    }
    let local_mask = if filter_source { None } else { compositing_mask_for_node(
        node,
        &state,
        pixmap_width,
        pixmap_height,
        transform,
        ids,
        styles,
        ancestors,
        stack,
        nested_viewport_clip.as_ref().or(clip),
    ) };
    // CSS mask layers (`mask-image` with bitmap or SVG images) on an
    // element without an SVG `mask` reference.
    let local_mask = match (local_mask, dom_node) {
        (local, Some(dom)) if !filter_source && state.mask.as_deref().and_then(parse_url_id).is_none() =>
            match css_mask_layers_for_node(node, &state, dom, pixmap_width, pixmap_height, transform,
                ids, styles, ancestors, stack) {
                Some(mut mask) => {
                    if let Some(parent) = local.as_ref().or(nested_viewport_clip.as_ref()).or(clip) {
                        for (value, parent_value) in mask.data_mut().iter_mut().zip(parent.data()) {
                            *value = ((*value as u16 * *parent_value as u16 + 127) / 255) as u8;
                        }
                    }
                    Some(mask)
                }
                None => local,
            },
        (local, _) => local,
    };
    Some(Box::new(NodePaint { state, transform, nested_viewport_clip, local_mask, hidden_container }))
}

/// The `filter` arms of `paint_node_impl`: a CSS filter chain, or a lone
/// `url()` reference to a `<filter>`. Returns whether the element was
/// painted (or disabled: an empty shape has no filter either).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_node_filtered<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    dom_node: Option<&WebCore>,
    active_clip: Option<&Mask>,
) -> bool {
    // A shape whose geometry disables rendering (zero-sized, no path
    // data) has no filter either (WPT `svg-empty-element-with-filter-001`).
    let empty_shape = match node.kind {
        SvgElementKind::Rect | SvgElementKind::Circle | SvgElementKind::Ellipse
        | SvgElementKind::Path | SvgElementKind::Polygon | SvgElementKind::Polyline =>
            node_path(node, state).is_none(),
        SvgElementKind::Image => ["width", "height"].into_iter().zip([LengthAxis::X, LengthAxis::Y])
            .any(|(name, axis)| attr_length(node, name, axis, state).is_some_and(|value| value <= 0.0)),
        _ => false,
    };
    if empty_shape { return true; }
    if paint_svg_css_filter_chain(node, pixmap, state, transform, ids, styles, ancestors, stack,
        dom_node, active_clip) {
        return true;
    }
    let Some(id) = node.attr("filter").and_then(parse_filter_url_key) else { return false; };
    if stack.iter().any(|seen| seen == id) { return false; }
    let Some(filter_node) = ids.get(id).copied().filter(|node| is_svg_filter_node(node)) else {
        return false;
    };
    let filter_node = filter_template(filter_node, ids);
    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
        return true;
    };
    #[cfg(test)]
    SVG_CONTAINER_PAINT_OPERATIONS.with(|count| {
        let (nodes, layers) = count.get();
        count.set((nodes, layers + 1));
    });
    stack.push(id.to_string());
    // SourceGraphic excludes this element's compositing opacity,
    // clip and mask. Apply those once to the completed filter.
    let mut source_state = state.clone();
    source_state.opacity = 1.0;
    source_state.mask = None;
    paint_node_impl(node, &mut layer, &source_state, transform, ids, styles, ancestors, stack,
        None, true, dom_node, true);
    stack.pop();
    apply_svg_filter(&mut layer, filter_node, node, state, transform, styles, ancestors);
    let paint = PixmapPaint { opacity: state.opacity.clamp(0.0, 1.0), ..PixmapPaint::default() };
    pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), active_clip);
    true
}

/// Whether an element below `node` has a `mix-blend-mode` other than
/// `normal`, from its computed style (projected content), its `style`
/// attribute, or (conservatively) any rule of the SVG's own sheets that
/// declares it. Asked only for containers with a clip or mask.
fn subtree_blends(node: &SvgNode, styles: &[CssRule], dom_node: Option<&WebCore>) -> bool {
    let declares = |declarations: &Declarations| declarations.iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("mix-blend-mode")
            && !crate::css::syntax::keyword_eq(value.trim(), "normal"));
    if styles.iter().any(|rule| declares(&rule.declarations) || declares(&rule.important_declarations)) {
        return true;
    }
    if let Some(dom) = dom_node {
        let mut pending: Vec<&WebCore> = dom.children.iter().collect();
        while let Some(child) = pending.pop() {
            if child.style.effects.mix_blend_mode != crate::types::MixBlendMode::Normal { return true; }
            pending.extend(child.children.iter());
        }
    }
    let mut pending: Vec<&SvgNode> = node.children.iter().collect();
    while let Some(child) = pending.pop() {
        if child.attr("style").is_some_and(|style| style.to_ascii_lowercase().contains("mix-blend-mode")) {
            return true;
        }
        pending.extend(child.children.iter());
    }
    false
}

/// A blended element (compositing-1 §5): the element painted again into a
/// transparent layer with the blend left off (`blend_layer_open`), then
/// composited with the display list's own blend (`blend_composite`). The
/// backdrop is `pixmap`: the nearest isolated group (an opacity, isolation,
/// filter or switch layer) or the SVG raster itself.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_node_blended<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    inherited: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
    mode: u8,
) {
    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else { return; };
    let mut state = Box::new(inherited.clone());
    state.blend_layer_open = true;
    paint_node_impl(node, &mut layer, &state, transform, ids, styles, ancestors, stack, clip,
        allow_filter, dom_node, false);
    if !record_svg_blend(pixmap, &layer, mode) {
        crate::renderer::display_list_replay::blend_composite(pixmap, &layer, mode);
    }
}

/// A `<switch>`: its first accepted child, in a layer when the switch has
/// group opacity.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_switch_node<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    active_clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
) {
    if state.opacity >= 0.999 {
        paint_switch_child(node, pixmap, state, transform, ids, styles, ancestors, stack,
            active_clip, allow_filter, dom_node);
        return;
    }
    if elide_zero_opacity_container(state.opacity) {
        return;
    }
    #[cfg(test)]
    SVG_CONTAINER_PAINT_OPERATIONS.with(|count| {
        let (nodes, layers) = count.get();
        count.set((nodes, layers + 1));
    });
    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
        return;
    };
    let mut child_state = Box::new(state.clone());
    child_state.opacity = 1.0;
    paint_switch_child(node, &mut layer, &child_state, transform, ids, styles, ancestors, stack,
        active_clip, allow_filter, dom_node);
    let paint = PixmapPaint {
        opacity: state.opacity.clamp(0.0, 1.0),
        blend_mode: tiny_skia::BlendMode::SourceOver,
        quality: tiny_skia::FilterQuality::Nearest,
    };
    pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), active_clip);
}

/// A container with group opacity: its children in one layer, composited
/// with the opacity.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_children_in_opacity_layer<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    active_clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
) {
    if elide_zero_opacity_container(state.opacity) {
        return;
    }
    #[cfg(test)]
    SVG_CONTAINER_PAINT_OPERATIONS.with(|count| {
        let (nodes, layers) = count.get();
        count.set((nodes, layers + 1));
    });
    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
        return;
    };
    let mut child_state = Box::new(state.clone());
    child_state.opacity = 1.0;
    paint_children(node, &mut layer, &child_state, transform, ids, styles, ancestors, stack,
        active_clip, allow_filter, dom_node);
    let paint = PixmapPaint {
        opacity: state.opacity.clamp(0.0, 1.0),
        blend_mode: tiny_skia::BlendMode::SourceOver,
        quality: tiny_skia::FilterQuality::Nearest,
    };
    pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), active_clip);
}

/// The shape, image and foreign-object arms of `paint_node_impl`, out of
/// line: their paint-state clones and path temporaries would otherwise sit
/// in its frame, which recurses once per container and `use` level (debug
/// builds give every temporary its own slot).
#[inline(never)]
fn paint_shape_kind<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    active_clip: Option<&Mask>,
    dom_node: Option<&WebCore>,
    allow_visited_fill: bool,
) {
    let visited_fill = allow_visited_fill.then(|| visited_shape_fill(state, dom_node)).flatten();
    let fill = visited_fill.as_ref().or(state.fill.as_ref());
    match node.kind {
        SvgElementKind::Rect => {
            if let Some(path) = rect_path(node, &state) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
                    fill,
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
        }
        SvgElementKind::Circle => {
            if let Some(path) = circle_path(node, &state) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
                    fill,
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
        }
        SvgElementKind::Ellipse => {
            if let Some(path) = ellipse_path(node, &state) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
                    fill,
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
        }
        SvgElementKind::Line | SvgElementKind::Polyline | SvgElementKind::Polygon | SvgElementKind::Path => {
            use super::markers::{path_marker_vertices, points_marker_vertices};
            let (path, vertices) = match node.kind {
                SvgElementKind::Line => {
                    let ends = [
                        (attr_length(node, "x1", LengthAxis::X, state).unwrap_or(0.0),
                            attr_length(node, "y1", LengthAxis::Y, state).unwrap_or(0.0)),
                        (attr_length(node, "x2", LengthAxis::X, state).unwrap_or(0.0),
                            attr_length(node, "y2", LengthAxis::Y, state).unwrap_or(0.0)),
                    ];
                    (line_path(node, state), points_marker_vertices(&ends, false))
                }
                SvgElementKind::Polyline | SvgElementKind::Polygon => {
                    let closed = matches!(node.kind, SvgElementKind::Polygon);
                    let points = points_list(node, state);
                    (points_path_from_pairs(&points, closed), points_marker_vertices(&points, closed))
                }
                _ => {
                    let Some(d) = path_data(node, state) else { return };
                    // SVG 2 §9.5.4: render up to the last complete segment
                    // before an error (WPT svg/path/error-handling
                    // `render-until-error`).
                    (parse_path_data_up_to_first_error(d), path_marker_vertices(d))
                }
            };
            // `paint-order` (SVG 2 §13.5.1) places the markers among the
            // fill and the stroke.
            let (before, after) = state.paint_order.split_at(usize::from(state.markers_at.min(2)));
            if let Some(path) = &path {
                paint_path_ops(pixmap, path, node, state, fill, transform, ids, styles, ancestors, stack,
                    active_clip, before);
            }
            paint_vertex_markers(node, &vertices, pixmap, state, transform, ids, styles, ancestors,
                stack, active_clip);
            if let Some(path) = &path {
                paint_path_ops(pixmap, path, node, state, fill, transform, ids, styles, ancestors, stack,
                    active_clip, after);
            }
        }
        SvgElementKind::ForeignObject => {
            paint_foreign_object(node, pixmap, &state, transform, active_clip, dom_node, ancestors);
        }
        SvgElementKind::Image => {
            paint_image(node, pixmap, &state, transform, active_clip);
        }
        _ => {}
    }
}


/// The computed `filter` of a projected SVG element from the shared cascade.
fn dom_css_filter(dom_node: Option<&WebCore>) -> Option<&str> {
    let filter = dom_node?.style.rare().filter.as_str().trim();
    (!filter.is_empty() && !filter.eq_ignore_ascii_case("none")).then_some(filter)
}

/// A `filter` attribute or property with CSS filter functions (alone or
/// mixed with `url()` references) on an SVG element: Filter Effects 1
/// §FilterProperty applies the list in order. A lone `url()` keeps the
/// dedicated path above. Returns whether the element was painted.
#[allow(clippy::too_many_arguments)]
fn paint_svg_css_filter_chain<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    dom_node: Option<&WebCore>,
    active_clip: Option<&Mask>,
) -> bool {
    use crate::types::FilterOp;
    // The outer `<svg>` of an HTML document is a CSS box: the renderer
    // already runs its `filter`.
    if ancestors.is_empty() && dom_node.is_some() { return false; }
    // An inline `style` `filter` (as on an SVG image's root, WPT
    // `svg-image-root-filter`) overrides the presentation attribute.
    let styled = node.attr("style").and_then(|style| {
        let (normal, important) = crate::css::parser::parse_declarations_important(style);
        important.get("filter").or_else(|| normal.get("filter")).cloned()
    });
    // Document style sheets reach projected SVG content only through the
    // shared cascade, whose computed `filter` already resolved `currentcolor`
    // (WPT `drop-shadow-currentcolor-dynamic-002`).
    let cascaded = if styled.is_none() && node.attr("filter").is_none() { dom_css_filter(dom_node) } else { None };
    let Some(value) = styled.as_deref().or_else(|| node.attr("filter")).or(cascaded) else { return false; };
    let filters = crate::css::apply::parse_css_filter_with_current_color(value, state.current_color);
    if filters.ops.is_empty() || (styled.is_none() && cascaded.is_none()
        && matches!(filters.ops.as_slice(), [FilterOp::Url(_)])) {
        return false;
    }
    // Every reference must name a `<filter>`; otherwise the whole chain is
    // ignored and the element paints unfiltered.
    let mut references = Vec::new();
    for op in &filters.ops {
        if let FilterOp::Url(url) = op {
            let id = url.trim().strip_prefix('#').unwrap_or(url.trim());
            match ids.get(id).copied().filter(|node| is_svg_filter_node(node)) {
                Some(filter) if !stack.iter().any(|seen| seen == id) => references.push(filter_template(filter, ids)),
                _ => return false,
            }
        }
    }
    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else { return true; };
    let mut source_state = state.clone();
    source_state.opacity = 1.0;
    source_state.mask = None;
    stack.push(String::from("\u{0}css-filter-chain"));
    paint_node_impl(node, &mut layer, &source_state, transform, ids, styles, ancestors, stack,
        None, true, dom_node, true);
    stack.pop();
    let scale = transform_scale(transform);
    let mut references = references.into_iter();
    let mut tainted = false;
    for (index, op) in filters.ops.iter().enumerate() {
        match op {
            FilterOp::Url(_) => {
                let Some(filter) = references.next() else { break; };
                apply_svg_filter_tainted(&mut layer, filter, node, state, transform, styles, ancestors, tainted);
            }
            FilterOp::Blur(radius) => crate::canvas::effects::blur_pixmap(&mut layer, radius * scale),
            FilterOp::DropShadow { dx, dy, blur, color } => {
                let (mut offset, mut corner) = ([tiny_skia::Point::from_xy(*dx, *dy)], [tiny_skia::Point::from_xy(0.0, 0.0)]);
                transform.map_points(&mut offset);
                transform.map_points(&mut corner);
                crate::canvas::effects::drop_shadow(&mut layer, offset[0].x - corner[0].x,
                    offset[0].y - corner[0].y, blur * scale, *color);
                tainted |= filters.current_color_shadows & (1 << index.min(31)) != 0;
            }
            other => {
                let (kind, amount) = match other {
                    FilterOp::Brightness(v) => (1, *v),
                    FilterOp::Contrast(v) => (2, *v),
                    FilterOp::Grayscale(v) => (3, *v),
                    FilterOp::HueRotate(v) => (4, *v),
                    FilterOp::Invert(v) => (5, *v),
                    FilterOp::Opacity(v) => (6, *v),
                    FilterOp::Saturate(v) => (7, *v),
                    FilterOp::Sepia(v) => (8, *v),
                    _ => continue,
                };
                crate::renderer::display_list_replay::apply_pixel_filter(&mut layer, kind, amount);
            }
        }
    }
    let paint = PixmapPaint { opacity: state.opacity.clamp(0.0, 1.0), ..PixmapPaint::default() };
    pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), active_clip);
    true
}

fn paint_children<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
) {
    ancestors.push(node);
    // Bound dense scratch setup by work this paint is still allowed to perform.
    let use_resolver = node.children.len() > 1
        && state.remaining_nodes.get() >= node.children.len();
    #[cfg(test)]
    let use_resolver = use_resolver && !dom_resolver_tests::reference_enabled();
    let mut dom_children: Option<SvgDomChildren<'_>> = None;
    for (index, child) in node.children.iter().enumerate() {
        if state.remaining_nodes.get() == 0 {
            break;
        }
        paint_node_ref(
            child,
            pixmap,
            state,
            transform,
            ids,
            styles,
            ancestors,
            stack,
            clip,
            allow_filter,
            match dom_node {
                Some(dom) if use_resolver => dom_children
                    .get_or_insert_with(|| SvgDomChildren::new(dom, node.children.len())).get(index),
                Some(dom) => svg_dom_child(dom, index),
                None => None,
            },
        );
    }
    ancestors.pop();
}

fn paint_switch_child<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    allow_filter: bool,
    dom_node: Option<&WebCore>,
) {
    ancestors.push(node);
    if let Some((index, child)) = node
        .children
        .iter()
        .enumerate()
        .find(|(_, child)| condition::switch_accepts(child))
    {
        paint_node_ref(
            child,
            pixmap,
            state,
            transform,
            ids,
            styles,
            ancestors,
            stack,
            clip,
            allow_filter,
            dom_node.and_then(|dom| svg_dom_child(dom, index)),
        );
    }
    ancestors.pop();
}

fn initial_text_coordinate(node: &SvgNode, name: &str, axis: LengthAxis, state: &PaintState,
    wrapped: bool) -> Option<f32> {
    attr_length(node, name, axis, state).or_else(|| {
        if !wrapped { return None; }
        let value = node.attr_ascii_case_insensitive(name)?;
        let positions = svg_text_distance_list(value, axis, state);
        (positions.len() > 1).then(|| positions[0])
    })
}

/// Walk the first rendered tspan's native path with its actual paint state.
fn fill_initial_tspan_position<'a>(
    mut node: &'a SvgNode,
    mut dom: Option<&WebCore>,
    state: &PaintState,
    path: &[usize],
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    position: &mut [Option<f32>; 2],
) {
    let depth = ancestors.len();
    let mut state = state.clone();
    let mut fallback = [None; 2];
    for &index in path {
        let Some(child) = node.children.get(index) else { break };
        ancestors.push(node);
        dom = dom.and_then(|dom| svg_dom_child(dom, index));
        node = child;
        state = state_for_node(node, state, styles, ancestors, dom);
        if node.kind != SvgElementKind::Tspan { continue; }
        for (index, (name, axis)) in [("x", LengthAxis::X), ("y", LengthAxis::Y)].into_iter().enumerate() {
            if position[index].is_none()
                && let Some(value) = initial_text_coordinate(node, name, axis, &state, true)
            {
                fallback[index] = Some(value);
            }
        }
    }
    ancestors.truncate(depth);
    for (axis, child) in position.iter_mut().zip(fallback) {
        *axis = axis.or(child);
    }
}

fn paint_text<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    clip: Option<&Mask>,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    dom_node: Option<&WebCore>,
) {
    if !has_text_content(node) {
        return;
    }
    // css-pseudo-4 §3: a `<text>` whose text the selection covers paints
    // with its `::selection` style (`selected_svg_text_elements`).
    let capture_geometry = TEXT_PAINT_PASS.with(|pass| matches!(&*pass.borrow(), TextPaintPass::StrokeBounds(_) | TextPaintPass::GlyphCells(_)));
    let selection = dom_node
        .filter(|dom| !capture_geometry && !state.clip_content && matches!(node.kind, SvgElementKind::Text)
            && svg_text_selected(dom.node_id))
        .map(|dom| dom.style.selection_style.clone().unwrap_or_else(|| crate::css::cascade::highlight::ua_style(
            (crate::css::cascade::highlight::UA_SELECTION_FOREGROUND,
                crate::css::cascade::highlight::UA_SELECTION_BACKGROUND))));
    let selected_state;
    let state = if let Some(selection) = &selection {
        let mut selected = state.clone();
        selected.text_selection = Some(selection.clone());
        apply_text_selection_paint(&mut selected, dom_node);
        selected_state = selected;
        &selected_state
    } else { state };
    if !capture_geometry
        && paint_text_with_servers(node, pixmap, state, transform, clip, ids, styles, ancestors, dom_node)
    {
        return;
    }
    // css-pseudo-4 §3.2 (SVG 2 §11.10.2 lists `::first-letter` among the
    // text properties' selectors): the `<text>`'s first letter paints with
    // its `::first-letter` paint (WPT svg `text/reftests/first-letter`).
    let _first_letter = enter_svg_first_letter(dom_node
        .filter(|_| matches!(node.kind, SvgElementKind::Text) && !state.clip_content)
        .and_then(|dom| dom.style.first_letter_style.clone()));
    let wrapped = dom_node.and_then(|dom| state.text_lines.get(&dom.node_id));
    let mut position = [
        initial_text_coordinate(node, "x", LengthAxis::X, state, wrapped.is_some()),
        initial_text_coordinate(node, "y", LengthAxis::Y, state, wrapped.is_some()),
    ];
    if position.iter().any(Option::is_none)
        && let Some(path) = wrapped.and_then(|lines| lines.initial_span_path.as_deref())
    {
        fill_initial_tspan_position(node, dom_node, state, path, styles, ancestors, &mut position);
    }
    let [x, y] = position.map(|coordinate| coordinate.unwrap_or(0.0));
    let mut cursor = TextCursor { x, y };
    // SVG 2 §11.7.2 vertical text: the inline direction runs down the
    // page. The text is laid out as a horizontal line turned about its
    // start point, on the central baseline when the dominant baseline is
    // left `auto` (glyphs centred on `x`, WPT `lengthAdjust-vertical`).
    let vertical = vertical_text_turn(node, dom_node);
    // The text's user space; the selection background box below is
    // recorded there, already turned for vertical text.
    let user_transform = transform;
    let turned_state;
    let (transform, state) = match vertical {
        Some(degrees) => {
            let mut turned = state.clone();
            if turned.text_baseline == TextBaseline::Alphabetic { turned.text_baseline = TextBaseline::Middle; }
            turned.vertical_upright = vertical_text_upright(node, dom_node);
            turned.text_turn = Some((cursor.x, cursor.y, degrees));
            turned.vertical_all_upright = turned.vertical_upright && dom_node
                .is_some_and(|dom| dom.style.text.text_orientation == crate::types::TextOrientation::Upright);
            turned_state = turned;
            (transform.pre_translate(cursor.x, cursor.y).pre_rotate(degrees).pre_translate(-cursor.x, -cursor.y),
                &turned_state)
        }
        None => (transform, state),
    };
    // After the turn, so `<tspan>` states inherit the vertical baseline
    // and orientation.
    let normalized = text_whitespace::Text::new(node, state, styles, ancestors, dom_node);
    // A `<tspan>` with its own paint server in text painted flat
    // (`paint_text_with_servers` handles a server on the `<text>`); the
    // box is measured before the text system is borrowed for painting.
    let tspan_servers = if capture_geometry || state.text_coverage {
        Vec::new()
    } else {
        text_descendant_servers(&normalized)
    };
    let tspan_bbox = (!tspan_servers.is_empty()).then(|| {
        let mut chain = ancestors.clone();
        svg_bbox(node, state, styles, &mut chain, 0, BBoxKind::Fill, dom_node)
    }).flatten();
    if wrapped.is_none() && !has_text_position_lists(node, state) {
        cursor.x += attr_length(node, "dx", LengthAxis::X, state).unwrap_or(0.0);
        cursor.y += attr_length(node, "dy", LengthAxis::Y, state).unwrap_or(0.0);
    }
    let mut default_system;
    let mut borrowed_system;
    let (font_system, swash_cache) = if let Some(system) = &state.text_system {
        borrowed_system = system.borrow_mut();
        let system = &mut *borrowed_system;
        (&mut *system.fonts, &mut system.swash)
    } else {
        default_system = SvgTextSystem::take();
        let (fonts, swash) = default_system.0.as_mut().unwrap();
        (fonts, swash)
    };
    swash_cache.bind_font_resources(webcanvas::fonts::font_resource_signature(font_system));
    // css-text-decor-3 §4: `text-shadow` applies to SVG text too; the shadow
    // takes the shape of the painted glyphs (fill and stroke, so a
    // `fill="none"` or dashed outline casts an outline shadow; WPT
    // css-text-decor `text-shadow/svg-*`).
    if let Some((selection, text)) = selection.as_ref().zip(dom_node.and_then(|dom| dom.layout.svg_text_box()))
        && selection.background.background_color.a > 0
        && let Some(rect) = tiny_skia::Rect::from_xywh(text.x, text.y, text.w, text.h)
    {
        let color = selection.background.background_color;
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.r, color.g, color.b, color.a);
        pixmap.guarded_fill_rect(rect, &paint, user_transform, clip);
    }
    // The selection's shadows paint with the text's own, below them (WPT
    // css-pseudo `svg-text-selection-shadow`).
    let shadows = dom_node
        .filter(|_| !capture_geometry && !state.clip_content && !state.text_coverage
            && matches!(node.kind, SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath))
        .map(|dom| {
            let mut shadows = user_space_style(&dom.style).text_shadow.to_vec();
            if let Some(selection) = &selection { shadows.extend(selection.text_shadow.iter().cloned()); }
            (Arc::<[crate::types::TextShadow]>::from(shadows), dom.style.text.color)
        })
        .filter(|(shadows, _)| !shadows.is_empty());
    macro_rules! paint_tree {
        ($target:expr) => {
            if tspan_servers.is_empty() {
                paint_text_tree(node, &normalized, $target, state, transform, &user_transform, ids, styles, ancestors,
                    &mut cursor, &mut Vec::new(), false, font_system, swash_cache, dom_node);
            } else {
                let start = TextCursor { x: cursor.x, y: cursor.y };
                let flat = enter_text_paint_pass(TextPaintPass::FlatOnly);
                paint_text_tree(node, &normalized, $target, state, transform, &user_transform, ids, styles, ancestors,
                    &mut cursor, &mut Vec::new(), false, font_system, swash_cache, dom_node);
                drop(flat);
                for (op, source) in &tspan_servers {
                    let (Some(bbox), Some(mut coverage)) = (tspan_bbox, Pixmap::new($target.width(), $target.height()))
                        else { continue };
                    let mut pass_cursor = TextCursor { x: start.x, y: start.y };
                    let pass = enter_text_paint_pass(TextPaintPass::Coverage(*op, source.clone()));
                    paint_text_tree(node, &normalized, &mut coverage, state, transform, &user_transform, ids, styles, ancestors,
                        &mut pass_cursor, &mut Vec::new(), false, font_system, swash_cache, dom_node);
                    drop(pass);
                    let mask = Mask::from_pixmap(coverage.as_ref(), MaskType::Alpha);
                    paint_text_server_through(&mut *$target, &mask, *op, source, bbox, state,
                        user_transform, ids, styles, ancestors);
                }
            }
        };
    }
    if clip.is_some() || shadows.is_some() {
        let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
            return;
        };
        paint_tree!(&mut layer);
        if let Some((shadows, text_color)) = &shadows {
            layer = text_with_shadows(layer, shadows, *text_color, transform);
        }
        let pp = PixmapPaint::default();
        pixmap.draw_pixmap(0, 0, layer.as_ref(), &pp, Transform::identity(), clip);
    } else {
        paint_tree!(pixmap);
    }
}

/// Which text runs `fill_and_stroke_text` draws: all, as their flat paint
/// (`Normal`; a server paints its fallback); only flat operations
/// (`FlatOnly`); or, in opaque white, only the operation `op` painting with
/// the server `source` (`Coverage`), the mask its server fills through.
/// The stroke geometry pass accumulates dashless bounds without rasterizing.
#[derive(Clone)]
enum TextPaintPass {
    Normal,
    FlatOnly,
    Coverage(PaintOp, PaintSource),
    StrokeBounds(Rc<Cell<Option<tiny_skia::Rect>>>),
    GlyphCells(TextCellCapture),
}

#[derive(Clone)]
struct TextCellCapture {
    bounds: Rc<Cell<Option<tiny_skia::Rect>>>,
    by_node: Option<Rc<RefCell<HashMap<usize, tiny_skia::Rect>>>>,
}

impl TextCellCapture {
    fn record(&self, owner: usize, cells: Option<tiny_skia::Rect>) {
        let Some(cells) = cells else { return; };
        self.bounds.set(self.bounds.get().and_then(|previous| previous.join(&cells)).or(Some(cells)));
        if let Some(by_node) = &self.by_node {
            by_node.borrow_mut().entry(owner).and_modify(|previous| {
                if let Some(joined) = previous.join(&cells) { *previous = joined; }
            }).or_insert(cells);
        }
    }
}

thread_local! {
    static TEXT_PAINT_PASS: std::cell::RefCell<TextPaintPass> = const { std::cell::RefCell::new(TextPaintPass::Normal) };
}

/// Restores the previous text paint pass when dropped.
struct TextPaintPassGuard(Option<TextPaintPass>);

impl Drop for TextPaintPassGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() { TEXT_PAINT_PASS.with(|pass| *pass.borrow_mut() = previous); }
    }
}

fn enter_text_paint_pass(pass: TextPaintPass) -> TextPaintPassGuard {
    TextPaintPassGuard(Some(TEXT_PAINT_PASS.with(|current| current.replace(pass))))
}

/// The paint servers the `<text>`'s descendants (`<tspan>`s) paint with,
/// by operation, each once.
fn text_descendant_servers(normalized: &text_whitespace::Text) -> Vec<(PaintOp, PaintSource)> {
    let mut servers: Vec<(PaintOp, PaintSource)> = Vec::new();
    for state in normalized.states() {
        for (op, paint) in [(PaintOp::Fill, &state.fill), (PaintOp::Stroke, &state.stroke)] {
            if let Some(source @ PaintSource::Url(..)) = paint
                && (op == PaintOp::Fill || state.stroke_width > 0.0)
                && !servers.iter().any(|(seen_op, seen)| *seen_op == op && same_paint_source(seen, source))
            {
                servers.push((op, source.clone()));
            }
        }
    }
    servers
}

fn same_paint_source(a: &PaintSource, b: &PaintSource) -> bool {
    match (a, b) {
        (PaintSource::Color(a), PaintSource::Color(b)) => a == b,
        (PaintSource::Url(a, fa, oa), PaintSource::Url(b, fb, ob)) => a == b && fa == fb && oa.to_bits() == ob.to_bits(),
        _ => false,
    }
}

/// SVG 2 §13.3: a `<tspan>`'s paint server fills the `<text>` element's
/// object bounding box (grown for a stroke) through `mask`, the coverage
/// of the runs painting with it. The box is the whole text's, as for a
/// server on the `<text>` (`paint_text_with_servers`), which is what Blink
/// does; SVG 2 does not give a `<tspan>` a bounding box of its own.
#[allow(clippy::too_many_arguments)]
fn paint_text_server_through<'a>(
    pixmap: &mut Pixmap,
    mask: &Mask,
    op: PaintOp,
    source: &PaintSource,
    bbox: tiny_skia::Rect,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
) {
    let grow = if op == PaintOp::Stroke { state.stroke_width.max(0.0) * 2.0 + 1.0 } else { 0.0 };
    let Some(rect) = tiny_skia::Rect::from_ltrb(bbox.left() - grow, bbox.top() - grow,
        bbox.right() + grow, bbox.bottom() + grow) else { return };
    let area = PathBuilder::from_rect(rect);
    let fill_box = PathBuilder::from_rect(bbox);
    let mut server_state = state.clone();
    server_state.fill = Some(source.clone());
    paint_area_fill(pixmap, &area, &fill_box, &server_state, server_state.fill.as_ref(), transform,
        ids, styles, ancestors, &mut Vec::new(), None, Some(mask));
}

/// The turn (degrees) that lays a vertical `<text>`'s line down the page:
/// `writing-mode` from the projected element's computed style, else the
/// attribute (SVG 1.1 `tb`/`tb-rl` included). Every glyph is set sideways,
/// as `text-orientation: mixed` sets Latin; upright CJK is not separated,
/// and `x`/`y` lists on later characters keep horizontal semantics.
fn vertical_text_turn(node: &SvgNode, dom_node: Option<&WebCore>) -> Option<f32> {
    if !matches!(node.kind, SvgElementKind::Text) { return None; }
    use crate::types::WritingMode;
    let mode = match dom_node {
        Some(dom) => dom.style.text.writing_mode,
        None => match node.attr_ascii_case_insensitive("writing-mode").map(str::trim) {
            Some(value) if ["tb", "tb-rl", "vertical-rl"].iter().any(|v| value.eq_ignore_ascii_case(v)) =>
                WritingMode::VerticalRL,
            Some(value) if value.eq_ignore_ascii_case("vertical-lr") => WritingMode::VerticalLR,
            _ => WritingMode::HorizontalTB,
        },
    };
    vertical_turn_for(mode)
}

/// Whether a vertical `<text>` stands East Asian characters upright:
/// `vertical-rl`/`-lr` (SVG 1.1 `tb`/`tb-rl` included) with
/// `text-orientation: mixed` or `upright`. Sideways modes and
/// `text-orientation: sideways` set every glyph sideways.
fn vertical_text_upright(node: &SvgNode, dom_node: Option<&WebCore>) -> bool {
    use crate::types::WritingMode;
    match dom_node {
        Some(dom) => matches!(dom.style.text.writing_mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
            && dom.style.text.text_orientation != crate::types::TextOrientation::Sideways,
        None => vertical_text_turn(node, None).is_some(),
    }
}

/// The turn (degrees) of a vertical `<text>` line in writing mode `mode`.
pub(crate) fn vertical_turn_for(mode: crate::types::WritingMode) -> Option<f32> {
    use crate::types::WritingMode;
    match mode {
        WritingMode::HorizontalTB => None,
        WritingMode::SidewaysLR => Some(-90.0),
        _ => Some(90.0),
    }
}

/// SVG 2 §11.7.2: the user-space box (x, y, w, h) of a vertical `<text>`
/// line as `paint_text` draws it: glyph cells `advance` long, starting
/// `anchor_shift` before (x, y) along the line, `depth` (ascent + descent)
/// across it and centred on it (the central baseline), turned `degrees`
/// about (x, y). The object bounding box, `getBBox()`, client rects, hit
/// testing and the raster's overflow bound all read this box.
pub(crate) fn turned_text_line_box(x: f32, y: f32, anchor_shift: f32, advance: f32, depth: f32, degrees: f32)
    -> (f32, f32, f32, f32)
{
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (mut left, mut top, mut right, mut bottom) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (u, v) in [(-anchor_shift, -depth / 2.0), (advance - anchor_shift, -depth / 2.0),
        (-anchor_shift, depth / 2.0), (advance - anchor_shift, depth / 2.0)]
    {
        let (px, py) = (x + u * cos - v * sin, y + u * sin + v * cos);
        left = left.min(px); top = top.min(py); right = right.max(px); bottom = bottom.max(py);
    }
    // Snap the turn's rounding error (cos 90° is not exactly zero).
    let snap = |value: f32| if (value - value.round()).abs() < 1e-3 { value.round() } else { value };
    (snap(left), snap(top), snap(right) - snap(left), snap(bottom) - snap(top))
}

/// `layer` (painted SVG text) over its `text-shadow`s: each shadow is the
/// layer's coverage in the shadow colour, offset and blurred in the text's
/// user space, the first shadow on top (css-text-decor-3 §4).
fn text_with_shadows(layer: Pixmap, shadows: &[crate::types::TextShadow], text_color: Color,
    transform: Transform) -> Pixmap {
    let Some(mut out) = Pixmap::new(layer.width(), layer.height()) else { return layer; };
    let (sx, sy) = (transform.sx.abs(), transform.sy.abs());
    let (scale_x, scale_y) = if transform.kx == 0.0 && transform.ky == 0.0
        && sx != 0.0 && sy != 0.0 && sx != sy
    {
        (sx, sy)
    } else {
        let scale = (transform.sx * transform.sy - transform.kx * transform.ky).abs().sqrt();
        (scale, scale)
    };
    for shadow in shadows.iter().rev() {
        let color = shadow.used_color(text_color);
        if color.a == 0 { continue; }
        let mut cast = layer.clone();
        let alpha = color.a as u32;
        for pixel in cast.data_mut().chunks_exact_mut(4) {
            let coverage = pixel[3] as u32 * alpha / 255;
            pixel[0] = (color.r as u32 * coverage / 255) as u8;
            pixel[1] = (color.g as u32 * coverage / 255) as u8;
            pixel[2] = (color.b as u32 * coverage / 255) as u8;
            pixel[3] = coverage as u8;
        }
        if shadow.blur > 0.0 && scale_x.is_finite() && scale_y.is_finite() {
            // The blur radius is twice the user-space deviation. Project each axis.
            let deviation_x = shadow.blur * scale_x / 2.0;
            let deviation_y = shadow.blur * scale_y / 2.0;
            super::filter_blur::blur_axes(&mut cast, deviation_x, deviation_y);
        }
        let dx = transform.sx * shadow.offset_x + transform.kx * shadow.offset_y;
        let dy = transform.ky * shadow.offset_x + transform.sy * shadow.offset_y;
        if !(dx.is_finite() && dy.is_finite()) { continue; }
        out.draw_pixmap(0, 0, cast.as_ref(), &PixmapPaint::default(),
            Transform::from_translate(dx, dy), None);
    }
    out.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    out
}

/// The document selection as the SVG text painter sees it
/// (`selected_svg_text_elements`): projected `<text>` elements whose text
/// it covers entirely, and, inside the others, each text content element
/// (`<text>`/`<tspan>`) whose own text it covers in part, as a byte range
/// of that element's direct text (its text node children's data in order,
/// the `SvgNode::text` that `text_whitespace` maps runs back to).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct SvgTextSelection {
    whole: Vec<u32>,
    partial: Vec<(u32, u32, u32)>,
}

impl SvgTextSelection {
    fn is_empty(&self) -> bool { self.whole.is_empty() && self.partial.is_empty() }
}

thread_local! {
    /// The `::first-letter` style of the `<text>` being painted, until its
    /// first letter is painted (css-pseudo-4 §3.2; `paint_text`).
    static SVG_FIRST_LETTER: RefCell<Option<Arc<crate::types::ComputedStyle>>> = const { RefCell::new(None) };
}

/// Whether a `::first-letter` is still waiting for its run.
fn svg_first_letter_pending() -> bool {
    SVG_FIRST_LETTER.with(|cell| cell.borrow().is_some())
}

/// Restores the pending `::first-letter` style of an enclosing paint.
struct SvgFirstLetterScope(Option<Arc<crate::types::ComputedStyle>>);
impl Drop for SvgFirstLetterScope {
    fn drop(&mut self) { SVG_FIRST_LETTER.with(|cell| *cell.borrow_mut() = self.0.take()); }
}

fn enter_svg_first_letter(style: Option<Arc<crate::types::ComputedStyle>>) -> SvgFirstLetterScope {
    SvgFirstLetterScope(SVG_FIRST_LETTER.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), style)))
}

/// css-pseudo-4 §3.2: claims the pending `::first-letter` for a run of
/// `text`, with the letter's byte range (leading punctuation, the letter
/// and trailing punctuation; not the white space before it). White space
/// alone leaves it pending for the next run; `paintable` false (a run the
/// span painter cannot split) drops it.
fn take_svg_first_letter(text: &str, paintable: bool, dutch: bool)
    -> Option<(std::ops::Range<usize>, Arc<crate::types::ComputedStyle>)>
{
    SVG_FIRST_LETTER.with(|cell| {
        cell.borrow().as_ref()?;
        let start = text.find(|ch: char| !ch.is_whitespace())?;
        let style = cell.borrow_mut().take()?;
        let end = crate::layout::inline_layout::first_letter_end_in(text, dutch)
            .or_else(|| text.chars().all(|ch| ch.is_whitespace()
                || crate::layout::inline_layout::first_letter_punctuation(ch)).then_some(text.len()))?;
        (paintable && start < end).then_some((start..end, style))
    })
}

/// The paint of a `<text>`'s first letter over `state`: the letter's
/// declared `fill`, `stroke` and `stroke-width` (`apply_pseudo_text_paint`).
fn first_letter_paint_state<'s, 'f>(state: &'s PaintState<'f>, letter: &crate::types::ComputedStyle)
    -> PaintState<'f>
{
    let mut letter_state = state.clone();
    apply_pseudo_text_paint(&mut letter_state, letter, None, false);
    letter_state
}

/// Whether the pseudo declares its own font-size, rather than inheriting
/// a font that might differ from the first letter's originating span.
pub(crate) fn svg_first_letter_declares_font_size(style: &crate::types::ComputedStyle) -> bool {
    let mask = crate::css::property_defs::inherited_property_mask(crate::css::properties::PropertyId::FontSize);
    style.local_inherited_properties & mask != 0
}

pub(crate) fn svg_first_letter_declares_font_family(style: &crate::types::ComputedStyle) -> bool {
    let mask = crate::css::property_defs::inherited_property_mask(crate::css::properties::PropertyId::FontFamily);
    style.local_inherited_properties & mask != 0
}

fn svg_first_letter_font_family<'style>(state: &PaintState, style: &'style crate::types::ComputedStyle)
    -> Option<&'style String>
{
    svg_first_letter_declares_font_family(style)
        .then_some(&style.font.font_family).filter(|family| *family != &state.font_family)
}

fn svg_first_letter_font_size(state: &PaintState, style: &Arc<crate::types::ComputedStyle>) -> Option<f32> {
    svg_first_letter_declares_font_size(style).then(|| {
        user_space_style(style).font_size_px(state.font_size, state.root_font_size)
    })
}

fn first_letter_state_with_font_size<'f>(state: &PaintState<'f>, style: &Arc<crate::types::ComputedStyle>,
    font_size: f32) -> PaintState<'f>
{
    let mut letter = state.clone();
    letter.font_size = font_size;
    apply_pseudo_text_paint(&mut letter, style, None, false);
    letter
}

struct TextPathFirstLetter<'f> {
    bytes: std::ops::Range<usize>,
    paint: PaintState<'f>,
    size: Option<TextPathFontSize>,
    authored_family: bool,
}

/// Claims the first letter's logical byte range and its style for the path's
/// grapheme placement pass.
fn take_text_path_first_letter<'f>(text: &str, state: &PaintState<'f>, dutch: bool)
    -> Option<TextPathFirstLetter<'f>>
{
    take_svg_first_letter(text, true, dutch).map(|(bytes, letter)| {
        let font_size = svg_first_letter_font_size(state, &letter);
        let mut paint = font_size.map_or_else(|| first_letter_paint_state(state, &letter),
            |size| first_letter_state_with_font_size(state, &letter, size));
        let authored_family = svg_first_letter_declares_font_family(&letter);
        if authored_family { paint.font_family.clone_from(&letter.font.font_family); }
        let size = font_size.map(|_| TextPathFontSize::of(&paint));
        TextPathFirstLetter { bytes, paint, size, authored_family }
    })
}

/// The logical byte offset in `text` of each character of its visual
/// order, as `svg_directional_text` (`first_paragraph`, controls kept) or
/// `svg_visual_chars` (every paragraph, `drop_controls`) produce it, so a
/// per-character painter can find the logical first letter
/// (css-pseudo-4 §3.2 counts the first letter in logical order).
fn svg_visual_char_offsets(text: &str, rtl_base: bool, first_paragraph: bool, drop_controls: bool) -> Vec<usize> {
    let base = if rtl_base { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let info = unicode_bidi::BidiInfo::new(text, Some(base));
    let mut out = Vec::with_capacity(text.len());
    let paragraphs = if first_paragraph { &info.paragraphs[..info.paragraphs.len().min(1)] } else { &info.paragraphs[..] };
    for para in paragraphs {
        let chars: Vec<(usize, char)> = text[para.range.clone()].char_indices()
            .map(|(offset, ch)| (para.range.start + offset, ch)).collect();
        let levels = info.reordered_levels_per_char(para, para.range.clone());
        let first = text[..para.range.start].chars().count();
        let Some(levels) = levels.get(first..first + chars.len()) else { continue };
        for logical in unicode_bidi::BidiInfo::reorder_visual(levels) {
            let (offset, ch) = chars[logical];
            if !(drop_controls && is_bidi_control(ch)) { out.push(offset); }
        }
    }
    out
}

thread_local! {
    /// The selected SVG text for the document being painted on this thread;
    /// scoped by [`SelectedSvgTextScope`].
    static SELECTED_SVG_TEXT: RefCell<Arc<SvgTextSelection>> = RefCell::new(Arc::default());
    /// The selection each renderer (by address) last painted with, so a
    /// change invalidates only that renderer's retained list.
    static SELECTED_SVG_TEXT_BY_OWNER: RefCell<Vec<(usize, Arc<SvgTextSelection>)>> = const { RefCell::new(Vec::new()) };
}

/// Restores the previous selected-SVG-text set when one document's paint
/// ends, so it never reaches another document painted on this thread.
pub(crate) struct SelectedSvgTextScope {
    previous: Arc<SvgTextSelection>,
}

impl Drop for SelectedSvgTextScope {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.previous);
        SELECTED_SVG_TEXT.with(|cell| *cell.borrow_mut() = previous);
    }
}

/// Makes `selection` the selected SVG text for the paint of `owner`'s
/// document until the scope drops; the flag is `true` when `owner` last
/// painted with a different selection.
pub(crate) fn enter_selected_svg_text(owner: usize, selection: SvgTextSelection) -> (SelectedSvgTextScope, bool) {
    let selection = Arc::new(selection);
    let changed = SELECTED_SVG_TEXT_BY_OWNER.with(|cell| {
        let mut owners = cell.borrow_mut();
        match owners.iter_mut().find(|(id, _)| *id == owner) {
            Some((_, last)) if *last == selection => false,
            Some((_, last)) => { *last = selection.clone(); true }
            None if selection.is_empty() => false,
            None => {
                if owners.len() >= 64 { owners.remove(0); }
                owners.push((owner, selection.clone()));
                true
            }
        }
    });
    let previous = SELECTED_SVG_TEXT.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), selection));
    (SelectedSvgTextScope { previous }, changed)
}

/// A raster cache key component for the selected SVG text (0 for none).
pub(crate) fn selected_svg_text_fingerprint() -> u64 {
    use std::hash::{Hash, Hasher};
    SELECTED_SVG_TEXT.with(|cell| {
        let selection = cell.borrow();
        if selection.is_empty() { return 0; }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        selection.hash(&mut hash);
        hash.finish() | 1
    })
}

fn svg_text_selected(id: u32) -> bool {
    SELECTED_SVG_TEXT.with(|cell| cell.borrow().whole.contains(&id))
}

/// The selected byte range of element `id`'s direct text, when the
/// selection covers part of a `<text>` (`SvgTextSelection::partial`).
fn svg_text_partially_selected(id: u32) -> Option<std::ops::Range<usize>> {
    SELECTED_SVG_TEXT.with(|cell| cell.borrow().partial.iter()
        .find(|(element, _, _)| *element == id)
        .map(|&(_, start, end)| start as usize..end as usize))
}

/// css-pseudo-4 §3: the inline SVG text the document's selection range
/// covers. SVG text is painted inside the SVG raster, where the HTML
/// highlight painter never reaches, so the SVG painter paints it: a
/// `<text>` covered entirely recolours whole (`paint_text`), and a range
/// that covers part of one recolours the covered characters of each run
/// (`paint_run_with_pseudo_span`).
pub(crate) fn selected_svg_text_elements(doc: &crate::types::Document) -> SvgTextSelection {
    use std::cmp::Ordering;
    let mut out = SvgTextSelection::default();
    let Some(range) = doc.dom_selection_range() else { return out };
    // No script selection (the common case) or a collapsed one costs no
    // tree walk; otherwise one walk of the box tree finds the inline SVGs.
    if doc.range_collapsed(range) { return out; }
    let (Some(start), Some(start_offset), Some(end), Some(end_offset)) = (doc.range_start_container(range),
        doc.range_start_offset(range), doc.range_end_container(range), doc.range_end_offset(range))
    else { return out };
    // The selected UTF-16 range of text node `id` (`None` when empty).
    let selected_units = |id: u32| -> Option<(usize, usize)> {
        let len = doc.node_length(id);
        let from = if id == start { start_offset }
            else if doc.compare_points(start, start_offset, id, 0) != Some(Ordering::Greater) { 0 }
            else { len };
        let to = if id == end { end_offset }
            else if doc.compare_points(id, len, end, end_offset) != Some(Ordering::Greater) { len }
            else { 0 };
        (from < to.min(len)).then_some((from, to.min(len)))
    };
    let covered = |element: u32| {
        let mut any = false;
        let mut stack = doc.child_nodes(element);
        while let Some(id) = stack.pop() {
            if doc.node_type(id) == 3 {
                let len = doc.node_length(id);
                if len == 0 { continue; }
                any = true;
                if selected_units(id) != Some((0, len)) { return false; }
            } else {
                stack.extend(doc.child_nodes(id));
            }
        }
        any
    };
    // Each text content element under `text` with selected direct text.
    let partial = |text: u32, out: &mut Vec<(u32, u32, u32)>| {
        let mut elements = vec![text];
        while let Some(element) = elements.pop() {
            let (mut base, mut selected) = (0usize, None::<(usize, usize)>);
            for id in doc.child_nodes(element) {
                match doc.node_type(id) {
                    3 => {
                        let data = doc.text_data(id);
                        if let Some((from, to)) = selected_units(id) {
                            let byte = |units: usize| {
                                let mut seen = 0;
                                data.char_indices().find(|(_, ch)| {
                                    let here = seen >= units;
                                    seen += ch.len_utf16();
                                    here
                                }).map_or(data.len(), |(at, _)| at)
                            };
                            let (from, to) = (base + byte(from), base + byte(to));
                            selected = Some(selected.map_or((from, to), |(a, b): (usize, usize)| (a.min(from), b.max(to))));
                        }
                        base += data.len();
                    }
                    1 => elements.push(id),
                    _ => {}
                }
            }
            if let Some((from, to)) = selected {
                out.push((element, from as u32, to as u32));
            }
        }
    };
    let mut stack = vec![&doc.root];
    while let Some(node) = stack.pop() {
        if node.tag == "svg" && node.svg_document.is_some() {
            let mut inner: Vec<&WebCore> = node.children.iter().collect();
            while let Some(child) = inner.pop() {
                if child.tag.eq_ignore_ascii_case("text") {
                    if child.node_id == 0 { continue; }
                    if covered(child.node_id) { out.whole.push(child.node_id); }
                    else { partial(child.node_id, &mut out.partial); }
                } else {
                    inner.extend(child.children.iter());
                }
            }
            continue;
        }
        stack.extend(node.children.iter());
    }
    out.whole.sort_unstable();
    out.partial.sort_unstable();
    out
}

/// The output byte range of `run` whose source characters lie inside
/// `selected` (a byte range of the element's direct text), when not empty.
fn run_selected_output(run: &text_whitespace::Run, selected: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let mut out: Option<std::ops::Range<usize>> = None;
    for character in &run.source {
        if character.output.is_empty() || character.source.start < selected.start
            || character.source.end > selected.end
        {
            continue;
        }
        out = Some(match out {
            Some(range) => range.start.min(character.output.start)..range.end.max(character.output.end),
            None => character.output.clone(),
        });
    }
    out.filter(|range| range.start < range.end)
}

/// One left-to-right run with its `selected` bytes painted in the
/// `::selection` style (css-pseudo-4 §3): the run is shaped and placed once,
/// as `paint_text_onto` would; the selection background fills the selected
/// glyphs' cells, and the text paints twice, in its own paint outside the
/// selected span and in the selection's inside it, so ligatures and kerning
/// do not change. Returns the run's advance.
///
/// A `::first-letter` span with unchanged shaping metrics uses the same
/// paint split. A changed font size or family shapes a distinct run.
#[allow(clippy::too_many_arguments)]
fn paint_run_with_pseudo_span(
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    text: &str,
    x: f32,
    y: f32,
    selected: std::ops::Range<usize>,
    pseudo: RunPseudo,
    rtl: bool,
    dom_node: Option<&WebCore>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> f32 {
    let first_letter = match pseudo { RunPseudo::FirstLetter(style) => Some(style), RunPseudo::Selection => None };
    if let Some(style) = &first_letter {
        let font_size = svg_first_letter_font_size(state, style).unwrap_or(state.font_size);
        let font_family = svg_first_letter_font_family(state, style);
        if (font_size != state.font_size || font_family.is_some()) && !rtl && !text.chars().any(is_bidi_control) {
            let mut letter = first_letter_state_with_font_size(state, style, font_size);
            if let Some(family) = font_family { letter.font_family.clone_from(family); }
            return paint_run_with_first_letter_font(pixmap, state, transform, text, x, y, selected,
                letter, font_system, swash_cache);
        }
    }
    let mut selected_state = state.clone();
    let background = if let Some(letter) = &first_letter {
        apply_pseudo_text_paint(&mut selected_state, letter, dom_node, false);
        let same_paint = |before: &Option<PaintSource>, after: &Option<PaintSource>| match (before, after) {
            (Some(a), Some(b)) => same_paint_source(a, b),
            (None, None) => true,
            _ => false,
        };
        let paint = letter.rare();
        // Keep unresolved context paint or server declarations in the mask path.
        if paint.svg_fill_paint.is_none() && paint.svg_stroke_paint.is_none()
            && same_paint(&state.fill, &selected_state.fill) && same_paint(&state.stroke, &selected_state.stroke)
            && state.stroke_width == selected_state.stroke_width
        {
            // Two complementary antialiased masks do not reconstruct a
            // single source-over draw where the clipping edge crosses ink.
            return paint_text_onto(pixmap, state, transform, text, x, y, None, "spacing", font_system, swash_cache);
        }
        Color::TRANSPARENT
    } else {
        let selection = dom_node.and_then(|dom| dom.style.selection_style.clone()).unwrap_or_else(|| {
            crate::css::cascade::highlight::ua_style((crate::css::cascade::highlight::UA_SELECTION_FOREGROUND,
                crate::css::cascade::highlight::UA_SELECTION_BACKGROUND))
        });
        let background = selection.background.background_color;
        selected_state.text_selection = Some(selection);
        apply_text_selection_paint(&mut selected_state, dom_node);
        background
    };
    let (total, from, to) = {
        let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
        (canvas.measure_text(text).width, canvas.measure_text(&text[..selected.start]).width,
            canvas.measure_text(&text[..selected.end]).width)
    };
    // A right-to-left run (an override run of a bidi chunk) lays its
    // logical start at its right edge, so the span is mirrored.
    let (from, to) = if rtl { (total - to, total - from) } else { (from, to) };
    let left = x - match svg_physical_anchor(state) {
        TextAlign::Center => total / 2.0,
        TextAlign::Right => total,
        _ => 0.0,
    };
    let (ascent, descent, _) = crate::layout::inline_layout::font_metrics_for_attrs(Some(&mut *font_system),
        &state.font_family, state.font_size, state.font_request.weight, state.font_request.style,
        cosmic_text::Stretch::Normal);
    let baseline = y + state.baseline_shift;
    let Some(cell) = tiny_skia::Rect::from_xywh(left + from, baseline - ascent, (to - from).max(0.0),
        ascent + descent) else {
        return paint_text_onto(pixmap, state, transform, text, x, y, None, "spacing", font_system, swash_cache);
    };
    if background.a > 0 {
        let mut paint = Paint::default();
        paint.set_color_rgba8(background.r, background.g, background.b, background.a);
        pixmap.guarded_fill_rect(cell, &paint, transform, None);
    }
    let (Some(mut inside), Some(mut own)) = (Mask::new(pixmap.width(), pixmap.height()),
        Pixmap::new(pixmap.width(), pixmap.height()))
    else {
        return paint_text_onto(pixmap, state, transform, text, x, y, None, "spacing", font_system, swash_cache);
    };
    // The span splits glyphs by advance only: a glyph reaching past the
    // font's ascent or descent still paints whole in its span's paint.
    let reach = state.font_size.abs() * 4.0 + ascent + descent;
    let span = tiny_skia::Rect::from_xywh(cell.x(), cell.y() - reach, cell.width(), cell.height() + 2.0 * reach)
        .unwrap_or(cell);
    inside.guarded_fill_path(&PathBuilder::from_rect(span), FillRule::Winding, true, transform);
    let mut outside = inside.clone();
    outside.invert();
    let advance = paint_text_onto(&mut own, state, transform, text, x, y, None, "spacing", font_system, swash_cache);
    pixmap.draw_pixmap(0, 0, own.as_ref(), &PixmapPaint::default(), Transform::identity(), Some(&outside));
    own.fill(tiny_skia::Color::TRANSPARENT);
    paint_text_onto(&mut own, &selected_state, transform, text, x, y, None, "spacing", font_system, swash_cache);
    pixmap.draw_pixmap(0, 0, own.as_ref(), &PixmapPaint::default(), Transform::identity(), Some(&inside));
    advance
}

/// Shape each part in its own font and position the full run at its SVG anchor.
fn paint_run_with_first_letter_font<'f>(
    pixmap: &mut Pixmap, state: &PaintState<'f>, transform: Transform, text: &str, x: f32, y: f32,
    range: std::ops::Range<usize>, mut letter: PaintState<'f>,
    font_system: &mut cosmic_text::FontSystem, swash_cache: &mut GlyphRasterCache,
) -> f32 {
    let anchor = svg_physical_anchor(state);
    let mut rest = state.clone();
    rest.text_align = TextAlign::Left;
    letter.text_align = TextAlign::Left;
    let parts = [(&text[..range.start], &rest), (&text[range.clone()], &letter), (&text[range.end..], &rest)];
    let mut cursor = x;
    if matches!(anchor, TextAlign::Center | TextAlign::Right) {
        let advance: f32 = parts.iter().filter(|(part, style)| !part.is_empty() && style.font_size > 0.0)
            .map(|(part, style)| SvgTextCanvas::new(pixmap, font_system, swash_cache, style).measure_text(part).width)
            .sum();
        cursor -= if anchor == TextAlign::Center { advance / 2.0 } else { advance };
    }
    let start = cursor;
    for (part, style) in parts {
        if !part.is_empty() {
            cursor += paint_text_onto(pixmap, style, transform, part, cursor, y, None, "spacing",
                font_system, swash_cache);
        }
    }
    cursor - start
}

/// A selected text's paint (css-pseudo-4 §3.6, fill-stroke-3): `fill`,
/// `stroke` and `stroke-width` declared on `::selection` replace the
/// text's own; otherwise a `::selection` `color` other than the text's
/// recolours the fill (WPT css-pseudo `svg-text-selection-002`), and the
/// stroke stays (`svg-text-selection-fill-only`).
fn apply_text_selection_paint(state: &mut PaintState, dom_node: Option<&WebCore>) {
    let Some(selection) = state.text_selection.clone() else { return };
    apply_pseudo_text_paint(state, &selection, dom_node, true);
}

/// Which pseudo-element styles a span of a run (`paint_run_with_pseudo_span`).
enum RunPseudo {
    Selection,
    FirstLetter(Arc<crate::types::ComputedStyle>),
}

/// A text pseudo-element's paint over the text's own: declared `fill`,
/// `stroke` and `stroke-width` replace it; for `::selection`
/// (`color_recolours`), a `color` other than the text's recolours the fill.
fn apply_pseudo_text_paint(state: &mut PaintState, selection: &crate::types::ComputedStyle,
    dom_node: Option<&WebCore>, color_recolours: bool)
{
    let specified = selection.rare().specified_svg_paint_props;
    let own_color = dom_node.map_or(state.current_color, |dom| dom.style.text.color);
    if specified & crate::types::SPECIFIED_SVG_FILL != 0 {
        state.fill = selection.svg_fill.map(PaintSource::Color);
    } else if color_recolours && selection.text.color != own_color {
        state.fill = Some(PaintSource::Color(selection.text.color));
    }
    if specified & crate::types::SPECIFIED_SVG_STROKE != 0 {
        state.stroke = selection.svg_stroke.map(PaintSource::Color);
    }
    if specified & SPECIFIED_SVG_STROKE_WIDTH != 0
        && let Some(width) = selection.rare().svg_stroke_width.as_ref()
    {
        let basis = state.viewport_width.hypot(state.viewport_height) / std::f32::consts::SQRT_2;
        let width = width.resolve(state.font_size, basis, state.root_font_size);
        if width.is_finite() { state.stroke_width = width.max(0.0); }
    }
}

struct TextCursor {
    x: f32,
    y: f32,
}

struct TextPositions {
    /// `x`, `y`, `dx`, `dy` and `rotate` (degrees).
    lists: [Vec<f32>; 5],
    index: usize,
}

const TEXT_POSITION_DISTANCES: [(&str, LengthAxis); 4] = [
    ("x", LengthAxis::X), ("y", LengthAxis::Y),
    ("dx", LengthAxis::X), ("dy", LengthAxis::Y),
];

impl TextPositions {
    fn for_node(node: &SvgNode, state: &PaintState) -> Self {
        Self {
            lists: std::array::from_fn(|index| {
                if let Some(&(name, axis)) = TEXT_POSITION_DISTANCES.get(index) {
                    node.attr_ascii_case_insensitive(name)
                        .map(|value| svg_text_distance_list(value, axis, state))
                        .unwrap_or_default()
                } else {
                    node.attr_ascii_case_insensitive("rotate")
                        .map(svg_text_rotate_list)
                        .unwrap_or_default()
                }
            }),
            index: 0,
        }
    }
}

fn positioned_text_active(positions: &[TextPositions]) -> bool {
    positions
        .iter()
        .any(|frame| frame.lists.iter().any(|list| list.len() > 1) || !frame.lists[4].is_empty())
}

/// Moves the text cursor to a child's absolute `x`/`y` and by its
/// `dx`/`dy`. These are user-space coordinates (SVG 2 §11.8.2); in a
/// vertical `<text>` (`turn`: centre and angle) the cursor lives in the
/// turned frame the line is drawn in, so the move is made in user space
/// and mapped back (SVG 2 §11.7.2).
fn place_in_turned_text(cursor: &mut TextCursor, turn: Option<(f32, f32, f32)>, x: Option<f32>, y: Option<f32>,
    dx: f32, dy: f32) {
    let Some((cx, cy, degrees)) = turn else {
        if let Some(x) = x { cursor.x = x; }
        if let Some(y) = y { cursor.y = y; }
        cursor.x += dx;
        cursor.y += dy;
        return;
    };
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (u, v) = (cursor.x - cx, cursor.y - cy);
    let (mut px, mut py) = (cx + u * cos - v * sin, cy + u * sin + v * cos);
    if let Some(x) = x { px = x; }
    if let Some(y) = y { py = y; }
    px += dx;
    py += dy;
    let (a, b) = (px - cx, py - cy);
    cursor.x = cx + a * cos + b * sin;
    cursor.y = cy - a * sin + b * cos;
}

/// Group glyphs with the same orientation so a sideways run can shape
/// together. A variation selector or combining mark stays with its base.
fn wrapped_mixed_orientation_runs<'t>(text: &'t str, state: &PaintState) -> Option<Vec<(&'t str, bool)>> {
    if !state.vertical_upright || state.vertical_all_upright || !matches!(state.direction, Direction::LTR)
        || state.unicode_bidi != crate::types::UnicodeBidi::Normal
        || state.letter_spacing != 0.0 || state.word_spacing != 0.0 || text.is_ascii()
    {
        return None;
    }
    let mut clusters = unicode_segmentation::UnicodeSegmentation::grapheme_indices(text, true);
    let upright = |cluster: &str| cluster.chars().next().is_some_and(|ch| stands_upright(state, ch));
    let (_, first) = clusters.next()?;
    let mut start = 0;
    let mut standing = upright(first);
    let mut runs = Vec::new();
    for (index, cluster) in clusters {
        let next = upright(cluster);
        if next != standing {
            runs.push((&text[start..index], standing));
            start = index;
            standing = next;
        }
    }
    if runs.is_empty() || text.chars().any(|ch| is_bidi_control(ch) || matches!(
        unicode_bidi::bidi_class(ch), unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL))
    {
        return None;
    }
    runs.push((&text[start..], standing));
    Some(runs)
}

/// The CSS feature compiler treats a mixed line as vertical (CSS Fonts 4 §6.3).
/// Its sideways runs need horizontal kerning. Keep authored low-level
/// settings and all unrelated shaping features in their existing order.
fn wrapped_sideways_kerning_state<'f>(state: &PaintState<'f>) -> Option<PaintState<'f>> {
    use webcanvas::canvas::FontKerning;
    if state.font_kerning == FontKerning::Auto { return None; }
    let kern = cosmic_text::FeatureTag::new(b"kern");
    let vkrn = cosmic_text::FeatureTag::new(b"vkrn");
    let authored = |tag| state.font_explicit_features.as_deref().is_some_and(|settings|
        settings.features.iter().any(|feature| feature.tag == tag));
    let (authored_kern, authored_vkrn) = (authored(kern), authored(vkrn));
    if authored_kern && authored_vkrn { return None; }
    let mut features = state.font_features.as_deref().cloned().unwrap_or_default();
    features.features.retain(|feature|
        (feature.tag != kern || authored_kern) && (feature.tag != vkrn || authored_vkrn));
    if !authored_kern { features.set(kern, u32::from(state.font_kerning == FontKerning::Normal)); }
    let mut sideways = state.clone();
    sideways.font_features = Some(Arc::new(features));
    Some(sideways)
}

/// SVG 2 §11.4.2: paints the wrapped `<text>` `node`'s lines (from layout,
/// `SvgDocument::text_lines`): the first line's baseline at the cursor, each
/// later one its line-box distance below, every line anchored about the
/// cursor's x by `text-anchor`; each part shaped with its element's paint.
#[inline(never)]
fn paint_wrapped_text<'f>(
    node: &SvgNode,
    normalized: &text_whitespace::Text<'f>,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    cursor: &mut TextCursor,
    lines: &super::tree::SvgTextLines,
    dom_node: Option<&WebCore>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) {
    // The painted element of each DOM node id under the `<text>`.
    fn owners<'n>(node: &'n SvgNode, dom: &WebCore, out: &mut Vec<(u32, &'n SvgNode)>) {
        out.push((dom.node_id, node));
        for part in node.content() {
            if let SvgContent::Element(index, child) = part
                && let Some(child_dom) = svg_dom_child(dom, index)
            {
                owners(child, child_dom, out);
            }
        }
    }
    let mut table = Vec::new();
    if let Some(dom) = dom_node { owners(node, dom, &mut table); }
    let state_of = |owner: u32| {
        let element = table.iter().find(|(id, _)| *id == owner).map_or(node, |(_, element)| *element);
        let mut part: PaintState<'f> = normalized.state(element).clone();
        part.text_align = TextAlign::Left;
        part
    };
    let (x, y) = (cursor.x, cursor.y);
    let anchor = svg_physical_anchor(state);
    let rtl = matches!(state.direction, Direction::RTL);
    let letter = dom_node.and_then(|dom| dom.style.first_letter_style.as_ref());
    for line in &lines.lines {
        let parts: Vec<_> = line.segments.iter().enumerate().map(|(index, (owner, text))| {
            let mut part = state_of(*owner);
            if line.first_letter_segment == Some(index) && let Some(style) = letter {
                let size = svg_first_letter_font_size(&part, style).unwrap_or(part.font_size);
                let family = svg_first_letter_font_family(&part, style);
                part = first_letter_state_with_font_size(&part, style, size);
                if let Some(family) = family { part.font_family.clone_from(family); }
            }
            let runs = if rtl { None } else { wrapped_mixed_orientation_runs(text, &part) };
            let sideways = runs.as_ref().and_then(|_| wrapped_sideways_kerning_state(&part));
            let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, &part);
            let width = if let Some(runs) = &runs {
                // Match the measurement of the existing upright cell paint.
                runs.iter().map(|&(run, upright)| {
                    if upright {
                        run.chars().map(|ch| canvas.measure_text(&ch.to_string()).width).sum::<f32>()
                    } else if let Some(sideways) = &sideways {
                        SvgTextCanvas::new(canvas.pixmap, canvas.fonts, canvas.cache, sideways)
                            .measure_text(run).width
                    } else {
                        canvas.measure_text(run).width
                    }
                }).sum()
            } else {
                canvas.measure_text(text).width
            };
            (part, text.as_str(), width, runs, sideways)
        }).collect();
        let width: f32 = parts.iter().map(|(_, _, width, _, _)| width).sum();
        let left = x - match anchor {
            TextAlign::Center => width / 2.0,
            TextAlign::Right => width,
            _ => 0.0,
        };
        let baseline = y + line.baseline_offset();
        // A right-to-left line places its parts from its right end.
        let mut pen = if rtl { left + width } else { left };
        for (part, text, part_width, runs, sideways) in &parts {
            let at = if rtl { pen - part_width } else { pen };
            // css-writing-modes-4 §5.1: upright East Asian characters of a
            // vertical line, as the tree painter draws them.
            let single;
            let runs = match runs {
                Some(runs) => runs.as_slice(),
                None => {
                    single = [(*text, text.chars().any(|ch| stands_upright(part, ch)))];
                    &single
                }
            };
            let mut part_cursor = TextCursor { x: at, y: baseline };
            for &(run, upright) in runs {
                if upright {
                    paint_positioned_text_onto(pixmap, part, transform, &mut [], run, &mut part_cursor,
                        false, None, None, font_system, swash_cache);
                } else {
                    let run_state = sideways.as_ref().unwrap_or(part);
                    part_cursor.x += paint_text_onto(pixmap, run_state, transform, run, part_cursor.x,
                        baseline, None, "spacing", font_system, swash_cache);
                }
            }
            pen = if rtl { at } else { part_cursor.x };
        }
        cursor.x = if rtl { left + width } else { pen };
        cursor.y = baseline;
    }
}

fn text_children_are_nonpositioning_empty(node: &SvgNode) -> bool {
    node.children.iter().all(|child| {
        if !matches!(child.kind, SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath) {
            return true;
        }
        !matches!(child.kind, SvgElementKind::TextPath)
            && child.text.is_empty()
            && ["x", "y", "dx", "dy", "rotate", "textLength"].iter()
                .all(|name| child.attr_ascii_case_insensitive(name).is_none())
            && text_children_are_nonpositioning_empty(child)
    })
}

fn paint_text_tree<'a>(
    node: &'a SvgNode,
    normalized: &text_whitespace::Text,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    user_transform: &Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    cursor: &mut TextCursor,
    positions: &mut Vec<TextPositions>,
    chunk_anchored: bool,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
    dom_node: Option<&WebCore>,
) {
    // SVG 2 §11.4.2: a wrapped `<text>` paints the lines layout broke it into.
    if positions.is_empty() && matches!(node.kind, SvgElementKind::Text)
        && let Some(lines) = dom_node.and_then(|dom| state.text_lines.get(&dom.node_id))
    {
        paint_wrapped_text(node, normalized, pixmap, state, transform, cursor, lines, dom_node,
            font_system, swash_cache);
        return;
    }
    if positions.is_empty() && matches!(node.kind, SvgElementKind::Text)
        && paint_bidi_text_chunk(node, normalized, pixmap, state, transform, cursor,
            dom_node.is_some_and(|dom| dom.style.font.content_dutch), font_system, swash_cache)
    {
        return;
    }
    let mut node_positions = TextPositions::for_node(node, state);
    if !positioned_text_active(positions) && !node_positions.lists[..4].iter().any(|list| list.len() > 1) {
        // Scalar positions were applied when entering this ordinary text run.
        // A deeper list must not apply those offsets a second time. A
        // `rotate` list stays: one value already turns every character
        // (SVG 2 §11.5.3), which the positioned painter does.
        for list in &mut node_positions.lists[..4] {
            list.clear();
        }
    }
    positions.push(node_positions);
    let target_length = attr_length(node, "textLength", LengthAxis::X, state);
    let length_adjust = node
        .attr_ascii_case_insensitive("lengthAdjust")
        .unwrap_or("spacing")
        .trim();
    let multiple_runs = normalized.runs(node).count() > 1;
    // Empty spans with no positioning effect do not interrupt a shaping run.
    let combined = (multiple_runs && text_children_are_nonpositioning_empty(node))
        .then(|| normalized.direct(node));
    let split_runs = multiple_runs && combined.is_none();
    let direct_count = normalized.runs(node).map(|run| run.addressable_len()).sum::<usize>();
    let mut direct_index = 0;
    // Share the existing direct-text length adjustment across run boundaries.
    let split_spacing = if state.font_size > 0.0 && split_runs && direct_count > 1 && target_length.is_some() {
        let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
        let natural = normalized.runs(node)
            .map(|run| canvas.measure_text(&run.text).width)
            .sum();
        text_length_extra_spacing(&normalized.direct(node), natural, target_length)
    } else {
        0.0
    };

    let mut content_state = state.clone();
    let anchor_here = !chunk_anchored
        && combined.is_none()
        && (split_runs || !node.children.is_empty())
        && matches!(svg_physical_anchor(state), TextAlign::Center | TextAlign::Right)
        && !positioned_text_active(positions)
        && text_is_single_chunk(node, normalized);
    if anchor_here {
        let letter = SVG_FIRST_LETTER.with(|pending| pending.borrow().as_ref()
            .filter(|style| svg_first_letter_declares_font_size(style)).cloned());
        let advance = if let Some(letter) = letter {
            measure_sized_letter_chunk(node, normalized, state, ids, styles, ancestors,
                letter, font_system, swash_cache, dom_node)
        } else {
            measure_normalized_text_tree_advance(node, normalized, pixmap, state, styles,
                ancestors, font_system, swash_cache, dom_node)
        };
        cursor.x -= match svg_physical_anchor(state) {
            TextAlign::Center => advance / 2.0,
            TextAlign::Right => advance,
            _ => 0.0,
        };
        // `Left` places the runs at the cursor whatever the direction.
        content_state.text_align = TextAlign::Left;
    }
    if chunk_anchored {
        content_state.text_align = TextAlign::Left;
    }

    ancestors.push(node);
    let mut normalized_runs = normalized.runs(node);
    let mut combined_consumed = false;
    for part in node.content() {
        let (index, child) = match part {
            SvgContent::Text(_) => {
                let run = normalized_runs.next().expect("normalized source run");
                let (text, count) = if let Some(combined) = &combined {
                    if combined_consumed { continue; }
                    combined_consumed = true;
                    (combined.as_ref(), direct_count)
                } else { (run.text.as_str(), run.addressable_len()) };
                if positioned_text_active(positions) || text.chars().any(|ch| stands_upright(&content_state, ch)) {
                    // Per-character positions (or upright cells): the letter is one of the
                    // characters, painted with its own paint.
                    let first_letter = take_svg_first_letter(text, true,
                        dom_node.is_some_and(|dom| dom.style.font.content_dutch)).map(|(range, style)| {
                        let letter = svg_first_letter_font_size(&content_state, &style).map_or_else(
                            || first_letter_paint_state(&content_state, &style),
                            |size| first_letter_state_with_font_size(&content_state, &style, size));
                        (range, letter)
                    });
                    // `textLength` with `spacing` on an element whose
                    // characters are all in this run.
                    let run_length = target_length.filter(|_| combined.is_none() && !split_runs
                        && node.children.is_empty() && length_adjust.eq_ignore_ascii_case("spacing"));
                    let addressable_clusters = || {
                        text.chars().count() == count
                            && unicode_segmentation::UnicodeSegmentation::graphemes(text, true).count() == count
                            && !text.chars().any(is_bidi_control)
                    };
                    let absolute_x_count = positions[0].lists[0].len().min(count);
                    let flat_absolute_x = positions.len() == 1
                        && node.children.is_empty()
                        && !multiple_runs
                        && content_state.text_turn.is_none()
                        && target_length.is_none()
                        && matches!(content_state.direction, Direction::RTL)
                        && positions[0].lists[2].is_empty()
                        && positions[0].lists[3].len().min(count) <= absolute_x_count
                        && (positions[0].lists[3].is_empty() || positions[0].lists[1].len() <= 1)
                        && (positions[0].lists[4].is_empty()
                            || (absolute_x_count == count
                                && matches!(svg_physical_anchor(&content_state), TextAlign::Left)))
                        && absolute_x_count > 1
                        && positions[0].lists[1].len().min(count) <= absolute_x_count
                        && (absolute_x_count == count || first_letter.is_none())
                        && addressable_clusters();
                    if flat_absolute_x {
                        paint_absolute_x_chunks(pixmap, &content_state, transform, &positions[0],
                            text, cursor, first_letter.as_ref(), font_system, swash_cache);
                    } else {
                        // A complete absolute x list starts a separate chunk
                        // for every character, including across a tspan. Bind
                        // x and dx in logical order for left-anchored singletons.
                        let logical_singletons = count > 1
                            && content_state.text_turn.is_none() && target_length.is_none()
                            && matches!(content_state.direction, Direction::RTL)
                            && matches!(svg_physical_anchor(&content_state), TextAlign::Left)
                            && positions.iter().any(|frame| frame.lists[0].len().saturating_sub(frame.index) >= count)
                            && addressable_clusters();
                        paint_positioned_text_onto(pixmap, &content_state, transform, positions,
                            text, cursor, logical_singletons, run_length, first_letter.as_ref(), font_system, swash_cache);
                    }
                } else {
                    let mut run_state = content_state.clone();
                    run_state.letter_spacing += split_spacing;
                    let run_length = if split_runs { None } else { target_length };
                    // css-pseudo-4 §3: a selection covering part of this run.
                    let splittable = combined.is_none() && run_length.is_none()
                        && run_state.letter_spacing == 0.0 && run_state.word_spacing == 0.0
                        && matches!(svg_shaping_text(text, run_state.direction), Cow::Borrowed(_));
                    let selected = splittable
                        .then(|| dom_node.and_then(|dom| svg_text_partially_selected(dom.node_id)))
                        .flatten()
                        .and_then(|bytes| run_selected_output(run, bytes));
                    let first_letter = take_svg_first_letter(text, splittable && selected.is_none(),
                        dom_node.is_some_and(|dom| dom.style.font.content_dutch));
                    let advance = if let Some(selected) = selected {
                        paint_run_with_pseudo_span(pixmap, &run_state, transform, text, cursor.x, cursor.y,
                            selected, RunPseudo::Selection, false, dom_node, font_system, swash_cache)
                    } else if let Some((letter, style)) = first_letter {
                        paint_run_with_pseudo_span(pixmap, &run_state, transform, text, cursor.x, cursor.y,
                            letter, RunPseudo::FirstLetter(style), false, dom_node, font_system, swash_cache)
                    } else {
                        paint_text_onto(
                            pixmap,
                            &run_state,
                            transform,
                            text,
                            cursor.x,
                            cursor.y,
                            run_length,
                            length_adjust,
                            font_system,
                            swash_cache,
                        )
                    };
                    let gaps =
                        count.saturating_sub(usize::from(direct_index + count == direct_count));
                    cursor.x += advance + split_spacing * gaps as f32;
                    for frame in positions.iter_mut() {
                        frame.index += count;
                    }
                }
                direct_index += count;
                continue;
            }
            SvgContent::Element(index, child) => (index, child),
        };
        if combined.is_some() { continue; }
        if !matches!(
            child.kind,
            SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath
        ) {
            continue;
        }
        let child_dom = dom_node.and_then(|dom| svg_dom_child(dom, index));
        let child_state = normalized.state(child);
        if matches!(child.kind, SvgElementKind::TextPath) {
            // The text's first letter may be the path's first character.
            let first_letter = take_text_path_first_letter(&normalized.subtree(child), child_state,
                dom_node.is_some_and(|dom| dom.style.font.content_dutch));
            // The path is measured in SVG user space, independent of
            // the artificial turn used for ordinary vertical text lines.
            cursor.x += paint_text_path(
                child,
                normalized,
                pixmap,
                child_state,
                *user_transform,
                ids,
                styles,
                ancestors,
                first_letter.as_ref(),
                font_system,
                swash_cache,
            );
            let count = normalized.subtree(child).chars().count();
            for frame in positions.iter_mut() {
                frame.index += count;
            }
            continue;
        }
        let old_cursor = TextCursor {
            x: cursor.x,
            y: cursor.y,
        };
        if !positioned_text_active(positions) && !has_text_position_lists(child, child_state) {
            place_in_turned_text(cursor, child_state.text_turn,
                attr_length(child, "x", LengthAxis::X, &child_state), attr_length(child, "y", LengthAxis::Y, &child_state),
                attr_length(child, "dx", LengthAxis::X, &child_state).unwrap_or(0.0),
                attr_length(child, "dy", LengthAxis::Y, &child_state).unwrap_or(0.0));
        }
        paint_text_tree(
            child,
            normalized,
            pixmap,
            child_state,
            transform,
            user_transform,
            ids,
            styles,
            ancestors,
            cursor,
            positions,
            (chunk_anchored || anchor_here)
                && child.attr("x").is_none()
                && child.attr("y").is_none(),
            font_system,
            swash_cache,
            child_dom,
        );
        if child.attr("x").is_some() || child.attr("y").is_some() {
            cursor.y = old_cursor.y;
        }
    }
    ancestors.pop();
    positions.pop();
}

/// The text runs of `node`'s subtree in logical order, each with the paint
/// state of the element holding it, or `None` when a descendant starts a
/// new chunk or adjusts positions or lengths (`x`/`y`/`dx`/`dy`/`rotate`,
/// `textLength`, `textPath`), which the plain chunk painter does not lay out.
fn bidi_chunk_segments<'s, 'fonts>(node: &SvgNode, normalized: &'s text_whitespace::Text<'fonts>,
    state: Option<&'s PaintState<'fonts>>, out: &mut Vec<(&'s str, Option<&'s PaintState<'fonts>>)>) -> Option<()> {
    let mut runs = normalized.runs(node);
    for part in node.content() {
        match part {
            SvgContent::Text(_) => out.push((runs.next()?.text.as_str(), state)),
            SvgContent::Element(_, child) => {
                if !matches!(child.kind, SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath) {
                    continue;
                }
                if matches!(child.kind, SvgElementKind::TextPath)
                    || ["x", "y", "dx", "dy", "rotate", "textLength"].iter()
                        .any(|name| child.attr_ascii_case_insensitive(name).is_some())
                {
                    return None;
                }
                let child_state = normalized.state(child);
                let controls = unicode_bidi_controls(child_state);
                if let Some((open, _)) = controls { out.push((open, None)); }
                bidi_chunk_segments(child, normalized, Some(child_state), out)?;
                if let Some((_, close)) = controls { out.push((close, None)); }
            }
        }
    }
    Some(())
}

/// SVG 2 §11.8.2 (text layout, step "apply the bidi algorithm"): a text
/// chunk is one bidi paragraph whatever elements split it, with the
/// chunk's `direction` as its base direction, so a run of right-to-left
/// characters that crosses a `<tspan>` boundary is reordered as a whole and
/// each piece keeps its own element's paint (WPT
/// `svg/text/reftests/tspan-opacity-mixed-direction`); with a right-to-left
/// base the pieces also run right to left and `text-anchor: start` is the
/// right edge. Handles a single chunk spread over several runs; everything
/// else (`false`) takes the ordinary per-run path, where `paint_text_onto`
/// reorders inside each run (`svg_shaping_text`).
#[allow(clippy::too_many_arguments)]
fn paint_bidi_text_chunk(
    node: &SvgNode,
    normalized: &text_whitespace::Text,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    cursor: &mut TextCursor,
    dutch: bool,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> bool {
    let rtl_base = matches!(state.direction, Direction::RTL);
    if state.font_size <= 0.0
        || node.attr_ascii_case_insensitive("textLength").is_some()
        || has_text_position_lists(node, state)
    {
        return false;
    }
    let mut segments = Vec::new();
    // `None` stands for the chunk's own state (`state`). An element's
    // `unicode-bidi` adds its controls around its content (css-writing-modes-4 §2.4).
    let controls = unicode_bidi_controls(state);
    if let Some((open, _)) = controls { segments.push((open, None)); }
    let sized_letter = state.text_turn.is_none() && SVG_FIRST_LETTER.with(|pending| {
        pending.borrow().as_deref().is_some_and(svg_first_letter_declares_font_size)
    });
    // A single horizontal run also needs resolved levels when first-letter
    // styling changes its metrics. The ordinary one-run routes stay cheaper.
    let min_runs = if sized_letter { 1 } else { 2 };
    if bidi_chunk_segments(node, normalized, None, &mut segments).is_none()
        || segments.iter().filter(|(text, _)| text.chars().any(|ch| !is_bidi_control(ch))).count() < min_runs
    {
        return false;
    }
    if let Some((_, close)) = controls { segments.push((close, None)); }
    let full: String = segments.iter().map(|(text, _)| *text).collect();
    if !rtl_base && full.is_ascii() {
        return false;
    }
    let base = if rtl_base { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let info = unicode_bidi::BidiInfo::new(&full, Some(base));
    if (!rtl_base && !info.has_rtl()) || info.paragraphs.len() != 1 {
        return false;
    }
    // Rule L1 resets trailing whitespace and formatting characters to the
    // base level; `reordered_levels` applies it.
    let para = &info.paragraphs[0];
    let line_levels = info.reordered_levels(para, para.range.clone());
    // Level runs cut at element boundaries: (segment, byte range, level).
    let mut pieces: Vec<(usize, std::ops::Range<usize>, unicode_bidi::Level)> = Vec::new();
    let mut base_offset = 0;
    for (index, (text, _)) in segments.iter().enumerate() {
        for (offset, _) in text.char_indices() {
            let level = line_levels[base_offset + offset];
            match pieces.last_mut() {
                Some((segment, range, last)) if *segment == index && *last == level => range.end = offset,
                _ => pieces.push((index, offset..offset, level)),
            }
        }
        if let Some((segment, range, _)) = pieces.last_mut() && *segment == index {
            range.end = text.len();
        }
        base_offset += text.len();
    }
    // Close each piece at the next piece's start within its segment.
    for i in 0..pieces.len() {
        let next = pieces.get(i + 1).filter(|next| next.0 == pieces[i].0).map(|next| next.1.start);
        if let Some(end) = next { pieces[i].1.end = end; }
    }
    let levels: Vec<_> = pieces.iter().map(|piece| piece.2).collect();
    let order = unicode_bidi::BidiInfo::reorder_visual(&levels);
    // css-pseudo-4 §3.2: the chunk's first letter, in logical order, in
    // whichever segment holds it: (segment, byte range, letter style).
    let mut letter = None;
    for (index, (text, _)) in segments.iter().enumerate() {
        if !svg_first_letter_pending() { break; }
        if text.chars().all(is_bidi_control) { continue; }
        letter = take_svg_first_letter(text, true, dutch).map(|(range, style)| (index, range, style));
    }
    let letter_in_piece = |index: usize, range: &std::ops::Range<usize>| {
        letter.as_ref().filter(|(segment, ..)| *segment == index).and_then(|(_, letter, style)| {
            let (start, end) = (letter.start.max(range.start), letter.end.min(range.end));
            (start < end).then(|| ((start - range.start)..(end - range.start), style))
        })
    };
    let anchor = svg_physical_anchor(state);
    if matches!(anchor, TextAlign::Center | TextAlign::Right) {
        let mut advance = 0.0;
        for (index, range, level) in &pieces {
            let (text, own) = segments[*index];
            let text = &text[range.clone()];
            let piece_letter = letter_in_piece(*index, range);
            advance += match own {
                Some(own) => bidi_piece(own, false, *level, pixmap, transform, text, piece_letter, cursor,
                    font_system, swash_cache),
                None => bidi_piece(state, false, *level, pixmap, transform, text, piece_letter, cursor,
                    font_system, swash_cache),
            };
        }
        cursor.x -= if matches!(anchor, TextAlign::Center) { advance / 2.0 } else { advance };
    }
    for visual in order {
        let (index, range, level) = &pieces[visual];
        let (text, own) = segments[*index];
        let text = &text[range.clone()];
        let piece_letter = letter_in_piece(*index, range);
        cursor.x += match own {
            Some(own) => bidi_piece(own, true, *level, pixmap, transform, text, piece_letter, cursor,
                font_system, swash_cache),
            None => bidi_piece(state, true, *level, pixmap, transform, text, piece_letter, cursor,
                font_system, swash_cache),
        };
    }
    true
}

/// One level-run piece of a bidi chunk, shaped in the direction of its
/// resolved `level` and placed with its left edge at the cursor in its
/// element's `state`: painted when `paint` is set, else only measured.
/// Returns its advance.
#[allow(clippy::too_many_arguments)]
fn bidi_piece(state: &PaintState, paint: bool, level: unicode_bidi::Level, pixmap: &mut Pixmap,
    transform: Transform, text: &str,
    first_letter: Option<(std::ops::Range<usize>, &Arc<crate::types::ComputedStyle>)>,
    cursor: &TextCursor, font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache) -> f32 {
    if let Some((range, style)) = &first_letter
        && let Some(font_size) = svg_first_letter_font_size(state, style)
        && font_size != state.font_size
    {
        let letter = first_letter_state_with_font_size(state, style, font_size);
        let mut parts = [(0..range.start, state), (range.clone(), &letter), (range.end..text.len(), state)];
        if level.is_rtl() { parts.reverse(); }
        let mut position = TextCursor { x: cursor.x, y: cursor.y };
        for (part, style) in parts {
            if part.is_empty() || style.font_size <= 0.0 { continue; }
            // Retain cursive joining context across the changed font size.
            let segment = &text[part.clone()];
            let joined;
            let segment = if segment.is_ascii() { segment } else {
                joined = crate::layout::text::join_context_text(segment.to_owned(), &text[..part.start], &text[part.end..]);
                &joined
            };
            position.x += bidi_piece(style, paint, level, pixmap, transform, segment, None,
                &position, font_system, swash_cache);
        }
        return position.x - cursor.x;
    }
    let mut piece = state.clone();
    piece.text_align = TextAlign::Left;
    // The piece is already one directional run: shape it as such, inside a
    // left-to-right shaping paragraph (`svg_shaping_text`).
    piece.direction = Direction::LTR;
    piece.unicode_bidi = crate::types::UnicodeBidi::Normal;
    let mut shaped = String::with_capacity(text.len() + 8);
    push_directional_run(&mut shaped, text, level.is_rtl());
    if paint && let Some((letter, style)) = first_letter {
        // The letter's bytes in `shaped`: after the mark and the override
        // `push_directional_run` opens with, formatting characters dropped.
        let kept = |end: usize| text[..end].chars().filter(|ch| !is_bidi_control(*ch)).map(char::len_utf8).sum::<usize>();
        let open = '\u{200E}'.len_utf8() + '\u{202E}'.len_utf8();
        let span = open + kept(letter.start)..open + kept(letter.end);
        if span.start < span.end && span.end <= shaped.len() {
            return paint_run_with_pseudo_span(pixmap, &piece, transform, &shaped, cursor.x, cursor.y, span,
                RunPseudo::FirstLetter(style.clone()), level.is_rtl(), None, font_system, swash_cache);
        }
    }
    if paint {
        paint_text_onto(pixmap, &piece, transform, &shaped, cursor.x, cursor.y, None, "spacing",
            font_system, swash_cache)
    } else {
        SvgTextCanvas::new(pixmap, font_system, swash_cache, &piece).measure_text(&shaped).width
    }
}

/// Measure the same descendant order and sized first-letter shaping as the
/// anchored paint, retaining the pending letter for the visible pass.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn measure_sized_letter_chunk<'a>(
    node: &'a SvgNode, normalized: &text_whitespace::Text, state: &PaintState,
    ids: &HashMap<String, &'a SvgNode>, styles: &[CssRule], ancestors: &mut Vec<&'a SvgNode>,
    letter: Arc<crate::types::ComputedStyle>, font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache, dom_node: Option<&WebCore>,
) -> f32 {
    let _letter = enter_svg_first_letter(Some(letter));
    let _pass = enter_text_paint_pass(TextPaintPass::GlyphCells(TextCellCapture {
        bounds: Rc::new(Cell::new(None)), by_node: None,
    }));
    let mut scratch = Pixmap::new(1, 1).expect("one-pixel advance measurement");
    let mut cursor = TextCursor { x: 0.0, y: 0.0 };
    let identity = Transform::identity();
    paint_text_tree(node, normalized, &mut scratch, state, identity, &identity, ids, styles, ancestors,
        &mut cursor, &mut Vec::new(), true, font_system, swash_cache, dom_node);
    cursor.x
}

fn text_is_single_chunk(node: &SvgNode, normalized: &text_whitespace::Text) -> bool {
    node.children
        .iter()
        .filter(|child| {
            matches!(
                child.kind,
                SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath
            )
        })
        .all(|child| {
            !matches!(child.kind, SvgElementKind::TextPath)
                && child.attr("x").is_none()
                && child.attr("y").is_none()
                && !has_text_position_lists(child, normalized.state(child))
                && text_is_single_chunk(child, normalized)
        })
}

fn measure_normalized_text_tree_advance<'a>(
    node: &'a SvgNode,
    normalized: &text_whitespace::Text,
    pixmap: &mut Pixmap,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
    dom_node: Option<&WebCore>,
) -> f32 {
    let direct = if state.font_size > 0.0 {
        let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
        if normalized.runs(node).count() > 1 && text_children_are_nonpositioning_empty(node) {
            canvas.measure_text(&normalized.direct(node)).width
        } else {
            normalized.runs(node).map(|run| canvas.measure_text(&run.text).width).sum()
        }
    } else {
        0.0
    };
    let target_length = attr_length(node, "textLength", LengthAxis::X, state);
    let mut advance = if target_length.is_some() {
        text_length_adjusted_advance(&normalized.direct(node), direct, target_length)
    } else { direct };
    ancestors.push(node);
    for (index, child) in node.children.iter().enumerate() {
        if matches!(child.kind, SvgElementKind::Text | SvgElementKind::Tspan) {
            let child_dom = dom_node.and_then(|dom| svg_dom_child(dom, index));
            let child_state = normalized.state(child);
            advance += attr_length(child, "dx", LengthAxis::X, &child_state).unwrap_or(0.0);
            advance += measure_normalized_text_tree_advance(
                child,
                normalized,
                pixmap,
                child_state,
                styles,
                ancestors,
                font_system,
                swash_cache,
                child_dom,
            );
        }
    }
    ancestors.pop();
    advance
}

#[cfg(test)]
fn measure_text_tree_advance<'a>(
    node: &'a SvgNode, pixmap: &mut Pixmap, state: &PaintState, styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>, font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache, dom_node: Option<&WebCore>,
) -> f32 {
    let normalized = text_whitespace::Text::new(node, state, styles, ancestors, dom_node);
    measure_normalized_text_tree_advance(node, &normalized, pixmap, state, styles,
        ancestors, font_system, swash_cache, dom_node)
}

fn has_text_position_lists(node: &SvgNode, state: &PaintState) -> bool {
    TEXT_POSITION_DISTANCES.iter().any(|&(name, axis)| {
        node.attr_ascii_case_insensitive(name)
            .map(str::trim)
            .is_some_and(|value| {
                value.bytes().any(|byte| byte.is_ascii_whitespace() || matches!(byte, b',' | b'(' | b'/'))
                    && svg_text_distance_list(value, axis, state).len() > 1
            })
    })
}

/// SVG 2 §11.8.2: every absolute x starts an anchored chunk at its
/// logical character. The final chunk includes the rest of the run.
fn paint_absolute_x_chunks<'f>(
    pixmap: &mut Pixmap,
    state: &PaintState<'f>,
    transform: Transform,
    positions: &TextPositions,
    text: &str,
    cursor: &mut TextCursor,
    first_letter: Option<&(std::ops::Range<usize>, PaintState<'f>)>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) {
    let mut starts = text.char_indices().map(|(offset, _)| offset).take(positions.lists[0].len());
    let Some(mut start) = starts.next() else { return; };
    for (index, &x) in positions.lists[0].iter().enumerate() {
        let end = starts.next().unwrap_or(text.len());
        let chunk_state = match first_letter {
            Some((range, letter)) if range.contains(&start) => letter,
            _ => state,
        };
        if let Some(&y) = positions.lists[1].get(index) {
            cursor.y = y;
        }
        cursor.y += positions.lists[3].get(index).copied().unwrap_or_default();
        let rotations = &positions.lists[4];
        let chunk_transform = rotations.get(index).or_else(|| rotations.last()).copied()
            .filter(|rotate| rotate.rem_euclid(360.0) != 0.0)
            .map_or(transform, |rotate| {
                // A physically left-anchored singleton starts at the absolute point.
                transform.pre_concat(Transform::from_rotate_at(rotate, x, cursor.y))
            });
        cursor.x = x + paint_text_onto(pixmap, chunk_state, chunk_transform, &text[start..end],
            x, cursor.y, None, "spacing", font_system, swash_cache);
        if end == text.len() { break; }
        start = end;
    }
}

fn paint_positioned_text_onto<'f>(
    pixmap: &mut Pixmap,
    state: &PaintState<'f>,
    transform: Transform,
    positions: &mut [TextPositions],
    text: &str,
    cursor: &mut TextCursor,
    logical_singletons: bool,
    text_length: Option<f32>,
    first_letter: Option<&(std::ops::Range<usize>, PaintState<'f>)>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> f32 {
    let logical = text;
    let text = if logical_singletons { Cow::Borrowed(text) }
        else { svg_directional_text(text, state.direction) };
    let mut paint_state = state.clone();
    paint_state.text_align = TextAlign::Left;
    // css-pseudo-4 §3.2: the first letter is found in logical order; map
    // each visual character back to its logical offset.
    let first_letter = first_letter.and_then(|(range, letter)| {
        let offsets = match &text {
            Cow::Borrowed(_) => logical.char_indices().map(|(offset, _)| offset).collect(),
            Cow::Owned(_) => svg_visual_char_offsets(logical, true, true, false),
        };
        (offsets.len() == text.chars().count()).then(|| {
            let mut letter = letter.clone();
            letter.text_align = TextAlign::Left;
            (offsets, range.clone(), letter)
        })
    });
    let char_state_at = |offset: usize| match &first_letter {
        Some((offsets, range, letter)) if range.contains(&offsets[offset]) => letter,
        _ => &paint_state,
    };
    // SVG 2 §11.8.2 step "apply textLength", after the characters are
    // positioned: with the element's characters spanning a..b, the i-th
    // is shifted by i·(textLength − (b − a)) / (n − 1), whatever chunks the
    // `x`/`y` lists start (WPT svg `textLength-list-y-spacing`).
    let length_step = text_length.filter(|length| length.is_finite() && *length >= 0.0).and_then(|length| {
        let count = text.chars().count();
        if count < 2 { return None; }
        let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, &paint_state);
        let (mut x, mut start, mut end) = (cursor.x, f32::INFINITY, f32::NEG_INFINITY);
        for (offset, ch) in text.chars().enumerate() {
            let at = |axis: usize| positions.iter().rev()
                .find_map(|frame| frame.lists[axis].get(frame.index + offset).copied());
            if let Some(absolute) = at(0) { x = absolute; }
            x += at(2).unwrap_or(0.0);
            let char_state = char_state_at(offset);
            canvas.size = char_state.font_size * char_state.font_size_adjust_scale;
            let advance = if canvas.size > 0.0 { canvas.measure_text(&ch.to_string()).width } else { 0.0 };
            start = start.min(x);
            end = end.max(x + advance);
            x += advance;
        }
        (end > start).then(|| (length - (end - start)) / (count - 1) as f32)
    }).unwrap_or(0.0);
    let mut total = 0.0;
    for (offset, ch) in text.chars().enumerate() {
        let resolved = [0, 1, 2, 3].map(|axis| {
            positions
                .iter()
                .rev()
                .find_map(|frame| frame.lists[axis].get(frame.index).copied())
        });
        if let Some(x) = resolved[0] {
            cursor.x = x;
        }
        if let Some(y) = resolved[1] {
            cursor.y = y;
        }
        cursor.x += resolved[2].unwrap_or(0.0);
        cursor.y += resolved[3].unwrap_or(0.0);
        // SVG 2 §11.5.3 `rotate`: the innermost element with a list gives
        // the angle; past its end, its last value applies.
        let rotate = positions.iter().rev().find(|frame| !frame.lists[4].is_empty())
            .and_then(|frame| frame.lists[4].get(frame.index).or(frame.lists[4].last()).copied())
            .unwrap_or(0.0);
        let glyph_x = cursor.x + offset as f32 * length_step;
        let glyph_transform = if rotate != 0.0 {
            transform.pre_translate(glyph_x, cursor.y).pre_rotate(rotate).pre_translate(-glyph_x, -cursor.y)
        } else { transform };
        let s = ch.to_string();
        // css-writing-modes-4 §5.1: in a vertical line an upright character
        // (East Asian ones under `text-orientation: mixed`, every one under
        // `upright`) is turned back about its cell's centre. An East Asian
        // cell keeps its (1em) horizontal advance; any other upright
        // character takes a 1em cell (the vertical advance fallback, as no
        // vertical metrics are read), centred in it.
        let char_state = char_state_at(offset);
        let upright_cell = (stands_upright(state, ch) && char_state.font_size > 0.0).then(|| {
            let advance = SvgTextCanvas::new(pixmap, font_system, swash_cache, char_state).measure_text(&s).width;
            (advance, upright_svg_cell_advance(char_state.font_size, ch, advance))
        });
        let glyph_x = upright_cell.map_or(glyph_x, |(advance, cell)| glyph_x + (cell - advance) / 2.0);
        let glyph_transform = if let Some((advance, _)) = upright_cell {
            let centre = glyph_x + advance / 2.0;
            glyph_transform.pre_translate(centre, cursor.y).pre_rotate(-90.0).pre_translate(-centre, -cursor.y)
        } else { glyph_transform };
        let advance = paint_text_onto(
            pixmap,
            char_state,
            glyph_transform,
            &s,
            glyph_x,
            cursor.y,
            None,
            "spacing",
            font_system,
            swash_cache,
        );
        let advance = upright_cell.map_or(advance, |(_, cell)| cell);
        cursor.x += advance;
        total += advance;
        for frame in positions.iter_mut() {
            frame.index += 1;
        }
    }
    total
}

/// Whether `ch` stands upright in the current (vertical) line:
/// css-writing-modes-4 §5.1 `text-orientation: mixed` turns East Asian
/// characters upright, `upright` every typographic character.
fn stands_upright(state: &PaintState, ch: char) -> bool {
    state.vertical_upright && (crate::layout::inline_layout::is_upright_east_asian(ch)
        || (state.vertical_all_upright && !ch.is_whitespace()))
}

fn upright_svg_cell_advance(font_size: f32, character: char, horizontal_advance: f32) -> f32 {
    if crate::layout::inline_layout::is_upright_east_asian(character) { horizontal_advance }
    else { font_size }
}

fn svg_text_distance_list(value: &str, axis: LengthAxis, state: &PaintState) -> Vec<f32> {
    super::geometry::resolve_svg_text_position_list(value, &state.custom_props,
        |token| resolve_svg_length(token, axis, state))
}

fn svg_text_rotate_list(value: &str) -> Vec<f32> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|part| number(part))
        .collect()
}

/// Resolves a text path's visual order and, when requested, keeps each
/// visible character's byte offset in the original normalized text.
fn text_path_bidi_order<'text>(
    logical: &'text str,
    node: &SvgNode,
    normalized: &text_whitespace::Text,
    state: &PaintState,
    ancestors: &[&SvgNode],
    track_offsets: bool,
) -> (Cow<'text, str>, Option<Vec<usize>>) {
    // CSS Writing Modes 4 §5.1: in all-upright text the characters are
    // strong LTR. Formatting controls do not occupy path positions.
    if state.vertical_all_upright {
        if !logical.chars().any(is_bidi_control) {
            return (Cow::Borrowed(logical), None);
        }
        let visible = || logical.char_indices().filter(|&(_, ch)| !is_bidi_control(ch));
        return (Cow::Owned(visible().map(|(_, ch)| ch).collect()),
            track_offsets.then(|| visible().map(|(at, _)| at).collect()));
    }

    let flat_order = || (svg_visual_chars(logical, state.direction), None);
    let outer_controls = ancestors.iter().filter_map(|ancestor|
        normalized.state_if_present(ancestor).and_then(unicode_bidi_controls));
    let controls = unicode_bidi_controls(state);
    if controls.is_none() && outer_controls.clone().next().is_none()
        && !node.content().any(|part| matches!(part, SvgContent::Element(..)))
    {
        return flat_order();
    }
    let mut segments = Vec::new();
    for (open, _) in outer_controls.clone() {
        segments.push((open, None));
    }
    if let Some((open, _)) = controls {
        segments.push((open, None));
    }
    if bidi_chunk_segments(node, normalized, Some(normalized.state(node)), &mut segments).is_none()
        || segments.iter().all(|(_, state)| state.is_some())
    {
        return flat_order();
    }
    if let Some((_, close)) = controls {
        segments.push((close, None));
    }
    for (_, close) in outer_controls.rev() {
        segments.push((close, None));
    }

    let mut scoped = String::with_capacity(logical.len());
    let mut logical_start = 0;
    let mut source_ranges = Vec::new();
    for (text, origin) in segments {
        if origin.is_some() {
            if track_offsets && !text.is_empty() {
                source_ranges.push((scoped.len(), scoped.len() + text.len(), logical_start));
            }
            logical_start += text.len();
        }
        scoped.push_str(text);
    }
    let offsets = track_offsets.then(|| {
        svg_visual_char_offsets(&scoped, matches!(state.direction, Direction::RTL), false, true)
            .into_iter().filter_map(|at| {
                let index = source_ranges.partition_point(|&(start, _, _)| start <= at).checked_sub(1)?;
                let (start, end, logical_start) = source_ranges[index];
                (at < end).then_some(logical_start + at - start)
            }).collect()
    });
    (Cow::Owned(svg_visual_chars(&scoped, state.direction).into_owned()), offsets)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct TextPathShift {
    inline: f32,
    normal: f32,
}

/// Cumulative authored offsets at normalized logical text byte positions.
#[derive(Default)]
struct TextPathRelativeShifts {
    changes: Vec<(usize, TextPathShift)>,
    addressable: usize,
    bytes: usize,
    offset: TextPathShift,
    has_inline_offset: bool,
}

impl TextPathRelativeShifts {
    fn collect(&mut self, node: &SvgNode, normalized: &text_whitespace::Text, vertical: bool,
        scale: f64, lists: &mut Vec<(usize, [Vec<f32>; 2])>) {
        let axes = [("dx", LengthAxis::X), ("dy", LengthAxis::Y)];
        let entries = if matches!(node.kind, SvgElementKind::Text | SvgElementKind::Tspan) {
            let (inline, normal) = if vertical { (axes[1], axes[0]) } else { (axes[0], axes[1]) };
            [(inline, scale), (normal, 1.0)].map(|((name, axis), scale)| {
                node.attr_ascii_case_insensitive(name)
                    .map(|value| text_path_relative_list(value, axis, normalized.state(node), scale))
                    .unwrap_or_default()
            })
        } else { Default::default() };
        let active = entries.iter().any(|list| !list.is_empty());
        if active { lists.push((self.addressable, entries)); }
        let mut runs = normalized.runs(node);
        for part in node.content() {
            match part {
                SvgContent::Text(_) => {
                    let run = runs.next().expect("normalized SVG text run");
                    if lists.is_empty() {
                        self.addressable += run.addressable_len();
                    } else {
                        for character in run.source.iter().filter(|character| !character.output.is_empty()) {
                            let at = |axis: usize| lists.iter().rev().find_map(|(start, entries)| {
                                entries[axis].get(self.addressable - start).copied()
                            }).unwrap_or(0.0);
                            let (inline, normal) = (at(0), at(1));
                            if inline != 0.0 || normal != 0.0 {
                                self.has_inline_offset |= inline != 0.0;
                                self.offset.inline += inline;
                                self.offset.normal += normal;
                                self.changes.push((self.bytes + character.output.start, self.offset));
                            }
                            self.addressable += 1;
                        }
                    }
                    self.bytes += run.text.len();
                }
                SvgContent::Element(_, child) if matches!(child.kind,
                    SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath) => {
                    self.collect(child, normalized, vertical, scale, lists);
                }
                _ => {}
            }
        }
        if active { lists.pop(); }
    }

    fn at(&self, at: usize) -> TextPathShift {
        let end = self.changes.partition_point(|&(byte, _)| byte <= at);
        self.changes[..end].last().map_or(TextPathShift::default(), |&(_, shift)| shift)
    }
}

fn text_path_relative_list(value: &str, axis: LengthAxis, state: &PaintState, scale: f64) -> Vec<f32> {
    if scale == 1.0 { return svg_text_distance_list(value, axis, state); }
    let basis = length_reference(axis, state);
    let resolve = |basis| super::geometry::resolve_svg_text_position_list(value, &state.custom_props,
        |token| resolve_svg_length_with_basis(token, basis, state));
    if scale.is_infinite() {
        return resolve(basis).into_iter().zip(resolve(0.0)).map(|(length, absolute)| {
            if absolute == 0.0 { length } else { absolute.signum() * f32::INFINITY }
        }).collect();
    }
    let mut distances = resolve((f64::from(basis) / scale) as f32);
    for distance in &mut distances { *distance = (f64::from(*distance) * scale) as f32; }
    distances
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TextPathFontSize {
    computed: f32,
    used: f32,
}

impl TextPathFontSize {
    fn of(state: &PaintState) -> Self {
        Self { computed: state.font_size, used: state.font_size * state.font_size_adjust_scale }
    }
}

struct TextPathFontChoice {
    family: String,
    request: crate::fonts::FontRequest,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    shapes: SvgTextShapes,
}

impl TextPathFontChoice {
    fn new(state: &PaintState) -> Self {
        Self { family: state.font_family.clone(), request: state.font_request,
            features: state.font_features.clone(), shapes: HashMap::new() }
    }
}

#[derive(Default)]
struct TextPathFonts {
    choices: Vec<TextPathFontChoice>,
    active: usize,
}

impl TextPathFonts {
    fn index(&mut self, state: &PaintState, path: &PaintState) -> usize {
        self.index_for(&state.font_family, state.font_request, state.font_features.as_ref(), path)
    }

    /// Change the glyph's family while retaining the source run's weight,
    /// style, synthesis and font features.
    fn family_index(&mut self, font: usize, family: &str, path: &PaintState) -> usize {
        let (request, features) = self.choices.get(font).map_or_else(
            || (path.font_request, path.font_features.clone()),
            |choice| (choice.request, choice.features.clone()));
        self.index_for(family, request, features.as_ref(), path)
    }

    fn index_for(&mut self, family: &str, request: crate::fonts::FontRequest,
        features: Option<&Arc<cosmic_text::FontFeatures>>, path: &PaintState) -> usize
    {
        if family == path.font_family && request == path.font_request && features == path.font_features.as_ref() {
            return 0;
        }
        if self.choices.is_empty() { self.choices.push(TextPathFontChoice::new(path)); }
        if let Some(index) = self.choices.iter().position(|choice| choice.family == family
            && choice.request == request && choice.features.as_ref() == features)
        {
            return index;
        }
        let index = self.choices.len();
        self.choices.push(TextPathFontChoice {
            family: family.to_owned(), request, features: features.cloned(), shapes: HashMap::new(),
        });
        index
    }

    fn select(&mut self, canvas: &mut SvgTextCanvas<'_>, index: usize) {
        if self.active == index { return; }
        // The buffers take their font request from the current canvas.
        // Preserve one map per encountered choice, including the path's own.
        std::mem::swap(&mut canvas.shapes, &mut self.choices[self.active].shapes);
        let choice = &mut self.choices[index];
        std::mem::swap(&mut canvas.shapes, &mut choice.shapes);
        canvas.family.clone_from(&choice.family);
        canvas.request = choice.request;
        canvas.features.clone_from(&choice.features);
        self.active = index;
    }
}

#[derive(Clone, Copy, Default)]
struct TextPathRunStyle<'s, 'f> {
    fill: Option<Option<Color>>,
    stroke: Option<&'s PaintState<'f>>,
    size: Option<TextPathFontSize>,
    font: usize,
}

fn text_path_stroke_differs(source: &PaintState, path: &PaintState) -> bool {
    let different_color = match (&source.stroke, &path.stroke) {
        (Some(PaintSource::Url(..)), _) | (_, Some(PaintSource::Url(..))) | (None, None) => return false,
        (Some(PaintSource::Color(a)), Some(PaintSource::Color(b))) => a != b,
        _ => true,
    };
    different_color || source.stroke_width != path.stroke_width
        || source.stroke_linecap != path.stroke_linecap || source.stroke_linejoin != path.stroke_linejoin
        || source.stroke_miterlimit != path.stroke_miterlimit || source.stroke_dasharray != path.stroke_dasharray
        || source.stroke_dashoffset != path.stroke_dashoffset || source.non_scaling_stroke != path.non_scaling_stroke
        || source.paint_order != path.paint_order
}

/// Sparse logical-byte ranges with source-local paint or font choices.
fn text_path_run_styles<'s, 'f>(node: &SvgNode, normalized: &'s text_whitespace::Text<'f>,
    path: &PaintState<'f>, path_fill: Option<Option<Color>>, path_size: TextPathFontSize,
    byte: &mut usize, ranges: &mut Vec<(usize, usize, TextPathRunStyle<'s, 'f>)>, fonts: &mut TextPathFonts) {
    let state = normalized.state(node);
    let fill = path_fill.and_then(|path_fill| match state.fill {
        Some(PaintSource::Color(color)) => Some(Some(color)),
        None => Some(None),
        Some(PaintSource::Url(..)) => None,
    }.filter(|fill| *fill != path_fill));
    let size = TextPathFontSize::of(state);
    let stroke = text_path_stroke_differs(state, path).then_some(state);
    let style = TextPathRunStyle { fill, stroke, size: (size != path_size).then_some(size),
        font: fonts.index(state, path) };
    let differs = style.fill.is_some() || style.stroke.is_some() || style.size.is_some() || style.font != 0;
    let mut runs = normalized.runs(node);
    for part in node.content() {
        match part {
            SvgContent::Text(_) => {
                let end = *byte + runs.next().expect("normalized text path run").text.len();
                if differs && end > *byte {
                    ranges.push((*byte, end, style));
                }
                *byte = end;
            }
            SvgContent::Element(_, child) if matches!(child.kind,
                SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath) => {
                text_path_run_styles(child, normalized, path, path_fill, path_size, byte, ranges, fonts);
            }
            _ => {}
        }
    }
}

fn paint_text_path<'f>(
    node: &SvgNode,
    normalized: &text_whitespace::Text<'f>,
    pixmap: &mut Pixmap,
    state: &PaintState<'f>,
    transform: Transform,
    ids: &HashMap<String, &SvgNode>,
    styles: &[CssRule],
    ancestors: &[&SvgNode],
    first_letter: Option<&TextPathFirstLetter<'f>>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> f32 {
    let logical = normalized.subtree(node);
    if logical.is_empty() {
        return 0.0;
    }
    let Some((path, author_length)) = text_path_geometry(node, ids, styles, state, ancestors) else {
        return 0.0;
    };
    let samples = measure_path(&path);
    let single_closed_subpath = text_path_is_single_closed(&path);
    let side_right = node
        .attr_ascii_case_insensitive("side")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("right"));
    let total_len = samples.length();
    if total_len <= 0.0 {
        return 0.0;
    }

    let scale = path_distance_scale(author_length, || total_len);
    let mut shifts = TextPathRelativeShifts::default();
    let vertical = state.text_turn.is_some();
    if !node.children.is_empty() {
        shifts.collect(node, normalized, vertical, scale, &mut Vec::new());
    }
    let used_direction = if state.vertical_all_upright { Direction::LTR } else { state.direction };
    let mut glyph_styles = Vec::new();
    let mut path_fonts = TextPathFonts::default();
    let path_size = TextPathFontSize::of(state);
    let flat_fill = match state.fill {
        Some(PaintSource::Color(color)) => Some(Some(color)),
        None => Some(None),
        Some(PaintSource::Url(..)) => None,
    };
    if !node.children.is_empty() {
        let mut byte = 0;
        text_path_run_styles(node, normalized, state, flat_fill, path_size, &mut byte, &mut glyph_styles, &mut path_fonts);
    }
    let mixed_sizes = glyph_styles.iter().any(|&(_, _, style)| style.size.is_some())
        || first_letter.and_then(|letter| letter.size).is_some_and(|size| size != path_size);
    let mixed_fonts = glyph_styles.iter().any(|&(_, _, style)| style.font != 0)
        || first_letter.is_some_and(|letter| letter.authored_family && letter.paint.font_family != state.font_family);
    if path_size.used <= 0.0 && !mixed_sizes { return 0.0; }
    let track_offsets = first_letter.is_some() || !shifts.changes.is_empty() || !glyph_styles.is_empty();
    let (text, logical_offsets) = text_path_bidi_order(&logical, node, normalized, state, ancestors, track_offsets);
    let logical_offsets = logical_offsets.or_else(|| {
        (track_offsets && matches!(&text, Cow::Owned(_))).then(|| {
            svg_visual_char_offsets(&logical, matches!(used_direction, Direction::RTL), false, true)
        })
    }).filter(|offsets| offsets.len() == text.chars().count()).map(|offsets| {
        text.char_indices().map(|(at, _)| at).zip(offsets).collect::<Vec<_>>()
    });
    let logical_at = |visual| match &logical_offsets {
        Some(map) => map.binary_search_by_key(&visual, |&(at, _)| at).ok().map(|index| map[index].1),
        None => matches!(&text, Cow::Borrowed(_)).then_some(visual),
    };
    let relative_shift = |visual| logical_at(visual).map_or(TextPathShift::default(), |at| shifts.at(at));
    let letter_at = |source: Option<usize>| first_letter
        .filter(|letter| source.is_some_and(|at| letter.bytes.contains(&at)));
    let glyph_style = |source: Option<usize>| source.and_then(|at| {
        let i = glyph_styles.partition_point(|&(_, end, _)| end <= at);
        glyph_styles.get(i).filter(|&&(start, _, _)| start <= at).map(|&(_, _, style)| style)
    }).unwrap_or_default();

    let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
    canvas.set_global_alpha(state.opacity);
    canvas.set_text_align(TextAlign::Start);
    canvas.set_text_baseline(state.text_baseline);
    let clusters = unicode_segmentation::UnicodeSegmentation::grapheme_indices(&*text, true);
    let has_upright = state.vertical_upright && clusters.clone().any(|(_, cluster)|
        cluster.chars().next().is_some_and(|character| stands_upright(state, character)));
    let upright_cells = has_upright.then(|| TEXT_PAINT_PASS.with(|pass| match &*pass.borrow() {
        TextPaintPass::GlyphCells(capture) => Some(capture.clone()),
        _ => None,
    })).flatten();
    // Upright clusters advance by their vertical cell while their
    // horizontal outline must still be centred at the path midpoint.
    let glyph_metrics = (has_upright || mixed_sizes || mixed_fonts).then(|| clusters.clone().map(|(at, cluster)| {
        let character = cluster.chars().next().unwrap_or(' ');
        let source = logical_at(at);
        let style = if mixed_sizes || mixed_fonts { glyph_style(source) } else { TextPathRunStyle::default() };
        let letter = letter_at(source);
        let size = letter.and_then(|letter| letter.size).or(style.size).unwrap_or(path_size);
        let font = if let Some(letter) = letter.filter(|letter| letter.authored_family) {
            path_fonts.family_index(style.font, &letter.paint.font_family, state)
        } else { style.font };
        if size.used <= 0.0 { return (0.0, 0.0, false, size.used, font); }
        path_fonts.select(&mut canvas, font);
        canvas.size = size.used;
        let width = canvas.measure_text(cluster).width;
        let upright = stands_upright(state, character);
        let advance = if upright { upright_svg_cell_advance(size.computed, character, width) } else { width };
        (width, advance, upright, size.used, font)
    }).collect::<Vec<_>>());
    path_fonts.select(&mut canvas, 0);
    canvas.size = path_size.used;
    let natural_advance = glyph_metrics.as_ref().map_or_else(|| canvas.measure_text(&text).width,
        |metrics| metrics.iter().map(|(_, advance, ..)| *advance).sum());
    let start_offset = text_path_start_offset(node, state, total_len, scale);
    let method_stretch = node
        .attr_ascii_case_insensitive("method")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("stretch"));
    let target_length = attr_length(node, "textLength", LengthAxis::X, state)
        .or_else(|| method_stretch.then_some((total_len - start_offset).max(0.0)));
    let scaled_target_length = target_length.filter(|v| v.is_finite() && *v >= 0.0);
    let length_adjust = node
        .attr_ascii_case_insensitive("lengthAdjust")
        .unwrap_or("spacing")
        .trim();
    let extra_letter_spacing = if scaled_target_length.is_none()
        && (length_adjust.eq_ignore_ascii_case("spacing")
            || length_adjust.eq_ignore_ascii_case("spacingAndGlyphs"))
    {
        text_length_extra_spacing(&text, natural_advance, target_length)
    } else {
        0.0
    };
    let total_letter_spacing = state.letter_spacing + extra_letter_spacing;
    let direction = if single_closed_subpath && matches!(used_direction, Direction::RTL) {
        -1.0
    } else {
        1.0
    };
    let anchored_advance = if single_closed_subpath {
        scaled_target_length.unwrap_or(natural_advance)
    } else {
        natural_advance
    };
    let anchor_shift = match state.text_align {
        TextAlign::Center => -direction * anchored_advance / 2.0,
        TextAlign::End | TextAlign::Right => -direction * anchored_advance,
        TextAlign::Start | TextAlign::Left => 0.0,
    };
    let scale = scaled_target_length.filter(|_| natural_advance > f32::EPSILON)
        .map_or(1.0, |target| target / natural_advance);
    let relative_anchor_shift = if shifts.has_inline_offset
        && (scaled_target_length.is_none() || single_closed_subpath)
    {
        // SVG 2 §11.8.2 anchors the shifted chunk to its starting
        // position. Compare its extent before and after relative shifts.
        let mut nominal_min = f32::INFINITY;
        let mut nominal_max = f32::NEG_INFINITY;
        let mut shifted_min = f32::INFINITY;
        let mut shifted_max = f32::NEG_INFINITY;
        let mut pen = 0.0;
        for (index, (at, cluster)) in clusters.clone().enumerate() {
            let advance = glyph_metrics.as_ref().map_or_else(|| canvas.measure_text(cluster).width,
                |metrics| metrics[index].1);
            let delta = direction * relative_shift(at).inline;
            if delta.is_finite() {
                let start = pen * scale;
                let end = (pen + advance) * scale;
                nominal_min = nominal_min.min(start);
                nominal_max = nominal_max.max(end);
                shifted_min = shifted_min.min(start + delta);
                shifted_max = shifted_max.max(end + delta);
            }
            pen += advance;
            if scaled_target_length.is_none() { pen += total_letter_spacing; }
            if cluster.chars().next().is_some_and(char::is_whitespace) { pen += state.word_spacing; }
        }
        let (left, right) = (shifted_min - nominal_min, shifted_max - nominal_max);
        let change = match state.text_align {
            TextAlign::Center => (left + right) / 2.0,
            TextAlign::End | TextAlign::Right => right,
            TextAlign::Start | TextAlign::Left => left,
        };
        let first_glyph = logical.char_indices().find(|&(_, ch)| !is_bidi_control(ch)).map_or(0, |(at, _)| at);
        let shift = shifts.at(first_glyph).inline - direction * change;
        if shift.is_finite() { shift } else { 0.0 }
    } else { 0.0 };
    let mut distance = start_offset + anchor_shift;
    let mut unscaled_distance = 0.0f32;
    let mut active_stroke = state;

    // SVG 2 §11.8.3 places typographic characters: a base and its
    // combining marks (one grapheme cluster) share one position.
    for (index, (at, s)) in clusters.enumerate() {
        let ch = s.chars().next().unwrap_or(' ');
        let source_offset = if first_letter.is_some() || !glyph_styles.is_empty() { logical_at(at) } else { None };
        let letter = letter_at(source_offset);
        let style = glyph_style(source_offset);
        let stroke_state = if letter.is_none() { style.stroke.unwrap_or(state) } else { state };
        let glyph_state = letter.map_or(stroke_state, |letter| &letter.paint);
        let fill_override = if letter.is_none() {
            style.fill.map(|fill| fill.map(PaintSource::Color))
        } else { None };
        let fill = match &fill_override {
            Some(fill) => fill.as_ref(),
            None => letter.map_or(state, |letter| &letter.paint).fill.as_ref(),
        };
        let (ink_advance, char_advance, upright, glyph_size, glyph_font) = glyph_metrics.as_ref().map_or_else(|| {
            let width = canvas.measure_text(s).width;
            (width, width, false, path_size.used, 0)
        }, |metrics| metrics[index]);
        canvas.size = glyph_size;
        let mid = if scaled_target_length.is_some() {
            start_offset
                + if single_closed_subpath {
                    anchor_shift
                } else {
                    0.0
                }
                + direction * (unscaled_distance + char_advance / 2.0) * scale
        } else {
            distance + direction * char_advance / 2.0
        };
        let offset = if shifts.changes.is_empty() { TextPathShift::default() }
            else { relative_shift(at) };
        let mid = if shifts.has_inline_offset { mid + offset.inline + relative_anchor_shift } else { mid };
        let point = text_path_glyph_distance(
            mid,
            start_offset,
            total_len,
            single_closed_subpath,
            state.text_align,
            used_direction,
        )
        // `side="right"` lays the text on the path reversed (SVG 2 §11.8.4):
        // distance d from the reversed start is total - d, and the tangent
        // turns round.
        .and_then(|distance| samples.point_at_distance(
            if side_right { total_len - distance } else { distance }))
        .map(|(x, y, angle)| (x, y, if side_right { angle + std::f32::consts::PI } else { angle }));
        if let Some((mut x, mut y, angle)) = point.filter(|_| glyph_size > 0.0 && offset.normal.is_finite()) {
            path_fonts.select(&mut canvas, glyph_font);
            // SVG 2 §11.8.2 maps the cross-axis coordinate onto the path
            // normal. The vertical layout normal faces the other way.
            if offset.normal != 0.0 {
                let (sin, cos) = angle.sin_cos();
                let normal = if vertical { -offset.normal } else { offset.normal };
                x -= normal * sin;
                y += normal * cos;
            }
            // The glyph's vertical inline axis should follow the tangent.
            let angle = angle.to_degrees();
            let local = transform.pre_translate(x, y + state.baseline_shift);
            if let Some(bounds) = upright_cells.as_ref().filter(|_| upright) {
                // The upright cell follows the tangent with its vertical advance.
                canvas.set_transform(Matrix::from_tiny_skia(local.pre_rotate(angle)));
                bounds.record(state.geometry_owner, canvas.glyph_cells(s, -char_advance / 2.0, 0.0, Some(char_advance)));
            } else {
                let local = local.pre_rotate(angle - if upright { 90.0 } else { 0.0 })
                    .pre_translate(-ink_advance / 2.0, 0.0);
                canvas.set_transform(Matrix::from_tiny_skia(local));
                if !std::ptr::eq(active_stroke, stroke_state) {
                    canvas.stroke_geometry = SvgTextCanvas::stroke_geometry(stroke_state);
                    active_stroke = stroke_state;
                }
                fill_and_stroke_text_with_fill(&mut canvas, glyph_state, fill, s, 0.0, 0.0);
            }
        }
        unscaled_distance += char_advance;
        if scaled_target_length.is_none() {
            distance += direction * (char_advance + total_letter_spacing);
            if ch.is_whitespace() {
                distance += direction * state.word_spacing;
            }
        } else if ch.is_whitespace() {
            unscaled_distance += state.word_spacing;
        }
    }
    natural_advance
}

/// The path a `<textPath>` follows, with the element whose `pathLength`
/// calibrates `startOffset`: SVG 2 §11.8.3, the `path` attribute takes
/// precedence over `href` (data up to its first error, as for `d`); an
/// empty or wholly invalid `path` falls back to `href`, which may name a
/// `<path>` or a basic shape (SVG 2 §11.8.2; each shape's equivalent path
/// starts where §10 says, e.g. a circle at (cx + r, cy), clockwise).
fn text_path_geometry<'a>(
    node: &'a SvgNode, ids: &HashMap<String, &'a SvgNode>, styles: &[CssRule], state: &PaintState,
    ancestors: &[&'a SvgNode],
) -> Option<(tiny_skia::Path, Option<f32>)> {
    if let Some(path) = node.attr("path").and_then(parse_path_data_up_to_first_error) {
        return Some((path, None));
    }
    let id = href_id(node)?;
    let path_node = ids.get(id).copied()?;
    let path = node_path(path_node, state)?;
    // SVG 2 §10.3/§10.4: a circle's or ellipse's equivalent path is four
    // elliptical arcs from (cx + rx, cy), clockwise; text is laid along
    // those arcs, not along the painter's flattened oval, whose length
    // differs (WPT svg `textpath-shape-001`).
    let path = if matches!(path_node.kind, SvgElementKind::Circle | SvgElementKind::Ellipse) {
        let bounds = path.bounds();
        let (rx, ry) = (bounds.width() / 2.0, bounds.height() / 2.0);
        let (cx, cy) = (bounds.left() + rx, bounds.top() + ry);
        parse_path_data(&format!("M {} {cy} A {rx} {ry} 0 0 1 {cx} {} A {rx} {ry} 0 0 1 {} {cy} \
            A {rx} {ry} 0 0 1 {cx} {} A {rx} {ry} 0 0 1 {} {cy} Z",
            cx + rx, cy + ry, cx - rx, cy - ry, cx + rx)).unwrap_or(path)
    } else { path };
    // SVG 2 §11.8.3: the referenced element's transform is a supplemental
    // transformation into the text's user space: its `transform` attribute
    // or, on projected content, its CSS `transform` with its origin and box
    // (`svg_local_transform_with_bbox`, as a `<use>` target resolves it;
    // WPT `text-path-transformed`, `-002`). `pathLength` still calibrates
    // against the transformed length: both sides of its ratio scale alike.
    let path_dom = state.dom_root.and_then(|root| svg_dom_node_with_id(root, id));
    let path_state = boxed_clip_state(path_node, state, false, styles, &[], path_dom);
    let path = match svg_local_transform_with_bbox(path_node, &path_state, styles, &[], None, path_dom) {
        Some(local) if !local.is_identity() => path.transform(local)?,
        _ => path,
    };
    let authored_in_definition = path_dom.is_none() && (path_node.attr("style").is_some()
        || styles.iter().any(|rule| rule.declarations.contains_key("path-length")
            || rule.important_declarations.contains_key("path-length")));
    let length = if authored_in_definition {
        let (definition, _, _) = resource_definition_state(path_node, state, styles, ancestors);
        calibrated_path_length(&definition)
    } else {
        calibrated_path_length(&path_state)
    };
    Some((path, length))
}

/// SVG 2 path data error handling (SVG 2 §9.5.4, "render up to the last
/// complete segment before the error"): the whole data when it parses,
/// else the longest prefix ending at a token boundary that parses, so the
/// complete implicit repeats before a bad coordinate are kept. Used for
/// `<path>` `d` and `<textPath path>`.
fn parse_path_data_up_to_first_error(data: &str) -> Option<tiny_skia::Path> {
    if let Some(path) = parse_path_data(data) {
        return Some(path);
    }
    // Candidate ends: before a command letter, a separator, or a sign that
    // starts a number (not an exponent's), so a coordinate is never cut in
    // two and an incomplete implicit repeat (`l -9 11 -123`) keeps its
    // complete segments.
    let bytes = data.as_bytes();
    data.char_indices().rev()
        .filter(|&(at, ch)| (ch.is_ascii_alphabetic() && !matches!(ch, 'e' | 'E'))
            || ch.is_ascii_whitespace() || ch == ','
            || (matches!(ch, '+' | '-') && at > 0 && !matches!(bytes[at - 1], b'e' | b'E')))
        .take(256)
        .find_map(|(at, _)| parse_path_data(&data[..at]))
}

fn text_path_is_single_closed(path: &tiny_skia::Path) -> bool {
    let mut subpaths = 0;
    let mut ends_with_close = false;
    for segment in path.segments() {
        if matches!(segment, tiny_skia::PathSegment::MoveTo(_)) {
            subpaths += 1;
        }
        ends_with_close = matches!(segment, tiny_skia::PathSegment::Close);
    }
    subpaths == 1 && ends_with_close
}

fn text_path_glyph_distance(
    mid: f32,
    offset: f32,
    length: f32,
    single_closed: bool,
    anchor: TextAlign,
    direction: Direction,
) -> Option<f32> {
    if !mid.is_finite() || !offset.is_finite() || !length.is_finite() || length <= 0.0 {
        return None;
    }
    if !single_closed {
        return (0.0..=length).contains(&mid).then_some(mid);
    }
    // SVG text positioning: enforce one circuit relative to startOffset before wrapping.
    let relative = (mid - offset)
        * if matches!(direction, Direction::RTL) {
            -1.0
        } else {
            1.0
        };
    let (minimum, maximum) = match anchor {
        TextAlign::Center => (-length / 2.0, length / 2.0),
        TextAlign::End | TextAlign::Right => (-length, 0.0),
        TextAlign::Start | TextAlign::Left => (0.0, length),
    };
    (minimum..=maximum)
        .contains(&relative)
        .then(|| mid.rem_euclid(length))
}

#[cfg(test)]
fn collect_svg_text_raw(node: &SvgNode) -> String {
    let mut text = String::new();
    for part in node.content() {
        match part {
            SvgContent::Text(run) => text.push_str(run),
            SvgContent::Element(_, child)
                if matches!(
                    child.kind,
                    SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath
                ) =>
            {
                text.push_str(&collect_svg_text_raw(child))
            }
            _ => {}
        }
    }
    text
}

fn svg_directional_text(text: &str, direction: Direction) -> Cow<'_, str> {
    if text.is_empty() || matches!(direction, Direction::LTR) {
        return Cow::Borrowed(text);
    }
    let info = unicode_bidi::BidiInfo::new(text, Some(unicode_bidi::Level::rtl()));
    let Some(para) = info.paragraphs.first() else {
        return Cow::Borrowed(text);
    };
    Cow::Owned(info.reorder_line(para, para.range.clone()).into_owned())
}

/// The bidi controls equivalent to an element's `unicode-bidi` and
/// `direction` (css-writing-modes-4 §2.4.2), opening and closing its
/// content; `None` for `normal`.
fn unicode_bidi_controls(state: &PaintState) -> Option<(&'static str, &'static str)> {
    use crate::types::UnicodeBidi;
    let rtl = matches!(state.direction, Direction::RTL);
    Some(match state.unicode_bidi {
        UnicodeBidi::Normal => return None,
        UnicodeBidi::Embed => (if rtl { "\u{202B}" } else { "\u{202A}" }, "\u{202C}"),
        UnicodeBidi::Override => (if rtl { "\u{202E}" } else { "\u{202D}" }, "\u{202C}"),
        UnicodeBidi::Isolate => (if rtl { "\u{2067}" } else { "\u{2066}" }, "\u{2069}"),
        UnicodeBidi::IsolateOverride => (if rtl { "\u{2067}\u{202E}" } else { "\u{2066}\u{202D}" },
            "\u{202C}\u{2069}"),
        UnicodeBidi::Plaintext => ("\u{2068}", "\u{2069}"),
    })
}

/// Unicode bidi formatting characters (UAX #9 explicit embeddings,
/// overrides, isolates and marks): zero-width and invisible.
fn is_bidi_control(ch: char) -> bool {
    matches!(ch, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The physical anchor of `state`'s `text-anchor` (SVG 2 §11.10.1): `start`
/// is the left edge in a left-to-right chunk and the right edge in a
/// right-to-left one. Returns `Left`, `Center` or `Right`.
fn svg_physical_anchor(state: &PaintState) -> TextAlign {
    let rtl = matches!(state.direction, Direction::RTL);
    match state.text_align {
        TextAlign::Center => TextAlign::Center,
        TextAlign::Left => TextAlign::Left,
        TextAlign::Right => TextAlign::Right,
        TextAlign::Start if rtl => TextAlign::Right,
        TextAlign::Start => TextAlign::Left,
        TextAlign::End if rtl => TextAlign::Left,
        TextAlign::End => TextAlign::Right,
    }
}

/// `text` with its bidi level runs in visual order (UAX #9 with the chunk's
/// base `direction`, SVG 2 §11.8.2), each run wrapped in LRO/RLO … PDF so
/// the shaper shapes it in its resolved direction without reordering it
/// again, after an LRM that keeps the shaper's paragraph left-to-right.
/// The text's own formatting characters are dropped (rule X9). Pure
/// left-to-right text is returned unchanged.
fn svg_shaping_text(text: &str, direction: Direction) -> Cow<'_, str> {
    let rtl_base = matches!(direction, Direction::RTL);
    if text.is_empty() || (!rtl_base && text.is_ascii()) {
        return Cow::Borrowed(text);
    }
    let base = if rtl_base { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let info = unicode_bidi::BidiInfo::new(text, Some(base));
    if !rtl_base && !info.has_rtl()
        && !info.original_classes.iter().any(|class| matches!(class,
            unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL))
    {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for run in runs {
            let level = levels[run.start];
            push_directional_run(&mut out, &text[run], level.is_rtl());
        }
    }
    Cow::Owned(out)
}

/// Appends `run` without its formatting characters, wrapped in an override
/// of its resolved direction (nothing when it holds none).
fn push_directional_run(out: &mut String, run: &str, rtl: bool) {
    if !run.chars().any(|ch| !is_bidi_control(ch)) { return; }
    // A level-0 mark before each run keeps the shaper's rule L2 from
    // reversing adjacent override runs as one block.
    out.push('\u{200E}');
    out.push(if rtl { '\u{202E}' } else { '\u{202D}' });
    out.extend(run.chars().filter(|ch| !is_bidi_control(*ch)));
    out.push('\u{202C}');
    // ...and one after it, so rule L1 never moves the run's trailing
    // whitespace to the paragraph level.
    out.push('\u{200E}');
}

/// `text`'s characters in visual order with formatting characters dropped,
/// for painters that place one character at a time (`textPath`): the
/// shaper never sees the whole run, so the order must already be visual.
fn svg_visual_chars(text: &str, direction: Direction) -> Cow<'_, str> {
    let rtl_base = matches!(direction, Direction::RTL);
    if text.is_empty() || (!rtl_base && text.is_ascii()) {
        return Cow::Borrowed(text);
    }
    let base = if rtl_base { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let info = unicode_bidi::BidiInfo::new(text, Some(base));
    let mut out = String::with_capacity(text.len());
    for para in &info.paragraphs {
        out.extend(info.reorder_line(para, para.range.clone()).chars().filter(|ch| !is_bidi_control(*ch)));
    }
    Cow::Owned(out)
}

/// The `pathLength` calibration factor (SVG 2 §9.6.1): the measured
/// length over the author's. Zero is valid and scales by infinity
/// (`resolve_path_distance` keeps a zero distance zero); a negative or
/// unparsable value is an error and leaves distances unscaled.
fn calibrated_path_length(state: &PaintState) -> Option<f32> {
    state.path_length.as_ref().map(|length| length.resolve_vp(
        state.font_size, 0.0, state.root_font_size, state.viewport_width, state.viewport_height).max(0.0))
}

fn path_distance_scale(author: Option<f32>, measured_length: impl FnOnce() -> f32) -> f64 {
    let Some(author) = author else { return 1.0; };
    if author == 0.0 { return f64::INFINITY; }
    Some(f64::from(measured_length()) / f64::from(author))
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(1.0)
}

fn resolve_path_distance(
    value: &crate::types::CssLength,
    state: &PaintState,
    percentage_basis: f32,
    scale: f64,
) -> f64 {
    // Scale absolute components, not percentages. The reciprocal percentage
    // basis preserves that distinction in mixed length/percentage math.
    if scale.is_infinite() {
        // `pathLength="0"`: a zero absolute distance stays zero and any other
        // becomes ±infinity (SVG 2 §9.6.1); percentages stay unscaled.
        let resolve = |basis: f32| f64::from(value.resolve_vp(state.font_size, basis,
            state.root_font_size, state.viewport_width, state.viewport_height));
        let absolute = resolve(0.0);
        let percent = resolve(percentage_basis) - absolute;
        return if absolute == 0.0 { percent } else { absolute.signum() * f64::INFINITY };
    }
    let distance = value.resolve_vp(
        state.font_size, (f64::from(percentage_basis) / scale) as f32,
        state.root_font_size, state.viewport_width, state.viewport_height,
    );
    f64::from(distance) * scale
}

fn text_path_start_offset(
    node: &SvgNode, state: &PaintState, path_len: f32, scale: f64,
) -> f32 {
    let Some(raw) = node.attr_ascii_case_insensitive("startOffset") else {
        return 0.0;
    };
    let Some(value) = crate::css::svg_stroke::parse_distance(raw, false) else {
        return 0.0;
    };
    // A percentage is of the author's path length (`pathLength` when set,
    // SVG 2 §11.8.3), so under `pathLength="0"` it is of zero length
    // (WPT svg/path/distance `pathLength-zero-percentage`).
    let basis = if scale.is_infinite() { 0.0 } else { path_len };
    resolve_path_distance(&value, state, basis, scale) as f32
}

fn paint_text_onto(
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    text: &str,
    x: f32,
    y: f32,
    target_length: Option<f32>,
    length_adjust: &str,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> f32 {
    if state.font_size <= 0.0 {
        return text_length_adjusted_advance(text, 0.0, target_length);
    }
    let wrapped;
    let text = if let Some((open, close)) = unicode_bidi_controls(state) {
        wrapped = format!("{open}{text}{close}");
        wrapped.as_str()
    } else { text };
    let logical = text;
    let text = svg_shaping_text(text, state.direction);
    let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
    canvas.set_transform(Matrix::from_tiny_skia(transform));
    canvas.set_global_alpha(state.opacity);
    canvas.set_text_align(svg_physical_anchor(state));
    canvas.set_text_baseline(state.text_baseline);
    let advance = canvas.measure_text(&text).width;
    let adjusted_advance = text_length_adjusted_advance(&text, advance, target_length);
    let extra_letter_spacing = if length_adjust.eq_ignore_ascii_case("spacing")
        || length_adjust.eq_ignore_ascii_case("spacingAndGlyphs")
    {
        text_length_extra_spacing(&text, advance, target_length)
    } else {
        0.0
    };
    let total_letter_spacing = state.letter_spacing + extra_letter_spacing;
    let y = y + state.baseline_shift;
    if total_letter_spacing != 0.0 || state.word_spacing != 0.0 {
        // One character at a time: the characters go in visual order.
        paint_spaced_text_onto(
            &mut canvas,
            state,
            &svg_visual_chars(logical, state.direction),
            x,
            y,
            adjusted_advance,
            total_letter_spacing,
        );
        return adjusted_advance;
    }
    fill_and_stroke_text(&mut canvas, state, &text, x, y);
    adjusted_advance
}

/// SVG 2 §13.3: a `<text>` filled or stroked with a paint server (a
/// gradient or pattern). The glyph painter draws flat colours only, so each
/// operation that names a server is drawn as a coverage mask (the text in
/// opaque white, that operation alone) through which the server fills the
/// text's object bounding box (grown by half the stroke width for the
/// stroke), exactly as a shape's server paint resolves against its box;
/// flat operations paint as before. Operations keep `paint-order`. Returns
/// whether it painted (false when neither paint is a server).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_text_with_servers<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    clip: Option<&Mask>,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    dom_node: Option<&WebCore>,
) -> bool {
    let server = |paint: &Option<PaintSource>| matches!(paint, Some(PaintSource::Url(..)));
    let stroke_server = server(&state.stroke) && state.stroke_width > 0.0;
    if !server(&state.fill) && !stroke_server { return false; }
    // SVG 2 §11.10, §13.3: each text content element paints with its own
    // `fill`/`stroke`. This pass paints every run with the `<text>`'s, so a
    // `<tspan>` with a paint of its own (a colour, another server, `none`)
    // goes through `paint_text`'s per-run passes instead (FlatOnly, then one
    // coverage pass per server, `text_descendant_servers`).
    if !state.text_coverage && !node.children.is_empty() {
        let same = |a: &Option<PaintSource>, b: &Option<PaintSource>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => same_paint_source(a, b),
            _ => false,
        };
        let mut chain = ancestors.clone();
        let normalized = text_whitespace::Text::new(node, state, styles, &mut chain, dom_node);
        if normalized.states().any(|run| !same(&run.fill, &state.fill) || !same(&run.stroke, &state.stroke)) {
            return false;
        }
    }
    let mut chain = ancestors.clone();
    let bbox = svg_object_bbox(node, state, styles, &mut chain, 0);
    for op in state.paint_order {
        let (paint, is_server) = match op {
            PaintOp::Fill => (&state.fill, server(&state.fill)),
            PaintOp::Stroke => (&state.stroke, stroke_server),
        };
        if paint.is_none() { continue; }
        // This operation alone, in a flat paint.
        let mut alone = state.clone();
        if op == PaintOp::Fill { alone.stroke = None; } else { alone.fill = None; }
        if !is_server {
            paint_text(node, pixmap, &alone, transform, clip, ids, styles, ancestors, dom_node);
            continue;
        }
        let Some(bbox) = bbox else { continue };
        let white = Some(PaintSource::Color(Color::WHITE));
        if op == PaintOp::Fill { alone.fill = white; } else { alone.stroke = white; }
        alone.text_coverage = true;
        let Some(mut coverage) = Pixmap::new(pixmap.width(), pixmap.height()) else { continue };
        paint_text(node, &mut coverage, &alone, transform, None, ids, styles, ancestors, dom_node);
        let mut mask = Mask::from_pixmap(coverage.as_ref(), MaskType::Alpha);
        if let Some(clip) = clip {
            for (value, clip_value) in mask.data_mut().iter_mut().zip(clip.data()) {
                *value = ((u16::from(*value) * u16::from(*clip_value)) / 255) as u8;
            }
        }
        // The stroke's own coverage reaches past the fill box, but its
        // server still maps `objectBoundingBox` to the fill box.
        let grow = if op == PaintOp::Stroke { state.stroke_width.max(0.0) * 2.0 + 1.0 } else { 0.0 };
        let Some(rect) = tiny_skia::Rect::from_ltrb(bbox.left() - grow, bbox.top() - grow,
            bbox.right() + grow, bbox.bottom() + grow) else { continue };
        let area = PathBuilder::from_rect(rect);
        let fill_box = PathBuilder::from_rect(bbox);
        // The server fills the box the way a shape's fill does.
        let mut server_state = state.clone();
        server_state.fill = paint.clone();
        if op == PaintOp::Stroke { server_state.fill_context = state.stroke_context.clone(); }
        paint_area_fill(pixmap, &area, &fill_box, &server_state, server_state.fill.as_ref(), transform,
            ids, styles, ancestors, &mut Vec::new(), None, Some(&mask));
    }
    true
}

/// A text run's fill and stroke, in `paint-order` (SVG 2 §13.7; WPT svg
/// `painting/reftests/paint-order-003`). Markers do not apply to text.
fn fill_and_stroke_text(canvas: &mut SvgTextCanvas<'_>, state: &PaintState, text: &str, x: f32, y: f32) {
    fill_and_stroke_text_with_fill(canvas, state, state.fill.as_ref(), text, x, y);
}

fn fill_and_stroke_text_with_fill(canvas: &mut SvgTextCanvas<'_>, state: &PaintState,
    fill: Option<&PaintSource>, text: &str, x: f32, y: f32) {
    let pass = TEXT_PAINT_PASS.with(|pass| pass.borrow().clone());
    if let TextPaintPass::GlyphCells(capture) = &pass {
        capture.record(state.geometry_owner, canvas.glyph_cells(text, x, y, None));
        return;
    }
    if let TextPaintPass::StrokeBounds(bounds) = &pass {
        if state.stroke.is_some() && state.stroke_width > 0.0 && !state.non_scaling_stroke {
            canvas.set_line_width(state.stroke_width);
            canvas.draw(text, x, y, true, Some(bounds));
        }
        return;
    }
    if !matches!(pass, TextPaintPass::Normal) {
        let mut shown = state.clone();
        shown.fill = fill.cloned();
        for (op, paint) in [(PaintOp::Fill, &mut shown.fill), (PaintOp::Stroke, &mut shown.stroke)] {
            *paint = match (&pass, paint.take()) {
                (TextPaintPass::FlatOnly, Some(PaintSource::Url(..))) => None,
                (TextPaintPass::Coverage(pass_op, server), Some(source))
                    if *pass_op == op && same_paint_source(server, &source) => Some(PaintSource::Color(Color::WHITE)),
                (TextPaintPass::Coverage(..), _) => None,
                (_, paint) => paint,
            };
        }
        let _normal = enter_text_paint_pass(TextPaintPass::Normal);
        fill_and_stroke_text(canvas, &shown, text, x, y);
        return;
    }
    for op in state.paint_order {
        match op {
            PaintOp::Fill => if let Some(color) = fill.and_then(flat_paint_color) {
                canvas.set_fill_color(to_canvas_color(color));
                canvas.fill_text(text, x, y);
            },
            PaintOp::Stroke => if let Some(color) = state.stroke.as_ref().and_then(flat_paint_color)
                && state.stroke_width > 0.0
            {
                canvas.set_stroke_color(to_canvas_color(color));
                canvas.set_line_width(state.stroke_width);
                canvas.stroke_text(text, x, y);
            },
        }
    }
}

fn paint_spaced_text_onto(
    canvas: &mut SvgTextCanvas<'_>,
    state: &PaintState,
    text: &str,
    x: f32,
    y: f32,
    adjusted_advance: f32,
    letter_spacing: f32,
) {
    let mut cursor = match svg_physical_anchor(state) {
        TextAlign::Center => x - adjusted_advance / 2.0,
        TextAlign::End | TextAlign::Right => x - adjusted_advance,
        TextAlign::Start | TextAlign::Left => x,
    };
    canvas.set_text_align(TextAlign::Start);
    let origin = cursor;
    let tab_stop = canvas.tab_stop(state.word_spacing + letter_spacing);
    for ch in text.chars() {
        if let (Some((interval, minimum)), '\t') = (tab_stop, ch) {
            cursor += crate::layout::inline_layout::tab_stop_advance(cursor - origin, interval, minimum);
            continue;
        }
        // Formatting characters (`svg_shaping_text`) take no letter spacing.
        if is_bidi_control(ch) { continue; }
        let s = ch.to_string();
        let char_advance = canvas.measure_text(&s).width;
        fill_and_stroke_text(canvas, state, &s, cursor, y);
        cursor += char_advance + letter_spacing;
        if ch.is_whitespace() {
            cursor += state.word_spacing;
        }
    }
}

fn text_length_adjusted_advance(text: &str, measured: f32, target_length: Option<f32>) -> f32 {
    if text.chars().filter(|ch| !is_bidi_control(*ch)).count() > 1 {
        target_length
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(measured)
    } else {
        measured
    }
}

fn text_length_extra_spacing(text: &str, measured: f32, target_length: Option<f32>) -> f32 {
    // Formatting characters are invisible and take no spacing.
    let count = text.chars().filter(|ch| !is_bidi_control(*ch)).count();
    if count <= 1 {
        return 0.0;
    }
    let Some(target) = target_length.filter(|v| v.is_finite() && *v >= 0.0) else {
        return 0.0;
    };
    (target - measured) / (count - 1) as f32
}

fn has_text_content(node: &SvgNode) -> bool {
    if !node.text.is_empty() {
        return true;
    }
    for child in &node.children {
        if matches!(
            child.kind,
            SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath
        ) && has_text_content(child)
        {
            return true;
        }
    }
    false
}

fn flat_paint_color(source: &PaintSource) -> Option<Color> {
    match source {
        PaintSource::Color(color) => Some(*color),
        PaintSource::Url(_, fallback, _) => *fallback,
    }
}

fn to_canvas_color(color: Color) -> crate::canvas::Color {
    crate::canvas::Color::rgba(color.r, color.g, color.b, color.a)
}

fn paint_foreign_object(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    clip: Option<&Mask>,
    dom_node: Option<&WebCore>,
    ancestors: &[&SvgNode],
) {
    let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
    let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
    let w = attr_length(node, "width", LengthAxis::X, state).unwrap_or(0.0);
    let h = attr_length(node, "height", LengthAxis::Y, state).unwrap_or(0.0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // Its `backdrop-filter` needs the page backdrop the raster lacks: the
    // display-list builder paints it beneath the SVG image.
    if let Some(dom) = dom_node {
        let backdrop_filter = dom.style.rare().backdrop_filter.as_str().trim();
        if !backdrop_filter.is_empty() && !backdrop_filter.eq_ignore_ascii_case("none") {
            FOREIGN_OBJECT_BACKDROPS.with(|records| records.borrow_mut().push(ForeignObjectBackdrop {
                node_id: dom.node_id,
                transform,
                rect: (x, y, w, h),
                opacity: state.opacity.clamp(0.0, 1.0),
            }));
        }
    }
    // In the main tree the foreignObject is a layout root (SVG 2 §12.4):
    // its subtree's display list replays under this CTM, a `<use>`
    // instance's clone replaying its original's by node id
    // (`renderer::foreign_object_lists`). The isolated document below is
    // for SVG images, which have no DOM projection.
    if let Some(dom) = dom_node
        && crate::renderer::foreign_object_lists::installed()
    {
        // Its text replays with the raster's font system (the builder's).
        let mut text = state.text_system.as_ref().and_then(|text| text.try_borrow_mut().ok());
        crate::renderer::foreign_object_lists::paint(dom.node_id, pixmap, transform.pre_translate(x, y),
            state.opacity, clip, text.as_deref_mut().map(|text| &mut *text.fonts));
        return;
    }
    let fragment = foreign_object_html_fragment_in(node, &xhtml_prefixes(ancestors));
    let key = ForeignObjectKey {
        markup: fragment,
        width_bits: w.to_bits(),
        height_bits: h.to_bits(),
    };
    let dynamic = foreign_object_has_animation(node);
    let cached = if dynamic {
        None
    } else {
        FOREIGN_OBJECT_CACHE
            .lock()
            .ok()
            .and_then(|mut cache| cache.get(&key))
    };
    let layer = match cached {
        Some(layer) => layer,
        None => {
            let Some(mut layer) = Pixmap::new(w.ceil().max(1.0) as u32, h.ceil().max(1.0) as u32)
            else {
                return;
            };
            // The foreignObject is the content's containing block, so
            // percentage heights resolve against its height (WPT `mask-clip-5`).
            let html = format!(
                r#"<!doctype html><html><head><style>html,body{{margin:0;padding:0;background:transparent;overflow:hidden;height:100%}}</style></head><body>{}</body></html>"#,
                key.markup
            );
            let mut renderer = crate::Renderer::new();
            renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
            let mut doc = renderer.load_html_vp(&html, w, h);
            doc.scroll_x = 0.0;
            doc.scroll_y = 0.0;
            renderer.render(&mut doc, &mut layer, 1.0);
            let layer = Arc::new(layer);
            if !dynamic && let Ok(mut cache) = FOREIGN_OBJECT_CACHE.lock() {
                cache.insert(key, Arc::clone(&layer));
            }
            layer
        }
    };
    let mut paint = PixmapPaint::default();
    paint.opacity = state.opacity.clamp(0.0, 1.0);
    pixmap.draw_pixmap(
        0,
        0,
        layer.as_ref().as_ref(),
        &paint,
        transform.pre_translate(x, y),
        clip,
    );
}

fn foreign_object_has_animation(node: &SvgNode) -> bool {
    node.animation.is_some()
        || node.attributes.iter().any(|attr| {
            attr.name.eq_ignore_ascii_case("style")
                && (attr.value.contains("animation:") || attr.value.contains("transition:"))
        })
        || node.children.iter().any(foreign_object_has_animation)
}

#[cfg(test)]
fn foreign_object_html_fragment(node: &SvgNode) -> String {
    foreign_object_html_fragment_in(node, &[])
}

/// The prefixes the ancestors bind to the XHTML namespace (`xmlns:html`).
fn xhtml_prefixes(ancestors: &[&SvgNode]) -> Vec<String> {
    ancestors.iter().flat_map(|node| node.attributes.iter())
        .filter(|attr| attr.namespace.as_deref() == Some("xmlns") && attr.value == XHTML_NAMESPACE)
        .map(|attr| attr.name.clone()).collect()
}

const XHTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

fn foreign_object_html_fragment_in(node: &SvgNode, xhtml: &[String]) -> String {
    let mut prefixes = xhtml.to_vec();
    prefixes.extend(xhtml_prefixes(&[node]));
    let mut out = String::new();
    for part in node.content() {
        match part {
            SvgContent::Text(text) => out.push_str(&escape_html_text(text)),
            SvgContent::Element(_, child) => serialize_svg_subtree_as_markup(child, &mut out, &prefixes),
        }
    }
    out
}

/// `node` as HTML markup; an element whose prefix is bound to XHTML (in
/// `xhtml`, or by its own `xmlns:` attribute) is written by its local name
/// (Namespaces in XML 1.0 §6), so the HTML parser builds that element.
fn serialize_svg_subtree_as_markup(node: &SvgNode, out: &mut String, xhtml: &[String]) {
    let own;
    let xhtml = if node.attributes.iter().any(|attr| attr.namespace.as_deref() == Some("xmlns")) {
        own = { let mut all = xhtml.to_vec(); all.extend(xhtml_prefixes(&[node])); all };
        own.as_slice()
    } else { xhtml };
    let tag = svg_tag_name(node);
    let tag = match tag.split_once(':') {
        Some((prefix, local)) if xhtml.iter().any(|bound| bound == prefix) => local,
        _ => tag,
    };
    out.push('<');
    out.push_str(tag);
    for attr in &node.attributes {
        out.push(' ');
        if let Some(namespace) = attr.namespace.as_deref().filter(|ns| !ns.is_empty()) {
            out.push_str(namespace);
            out.push(':');
        }
        out.push_str(&attr.name);
        out.push_str("=\"");
        out.push_str(&escape_html_attr(&attr.value));
        out.push('"');
    }
    out.push('>');
    for part in node.content() {
        match part {
            SvgContent::Text(text) => out.push_str(&escape_html_text(text)),
            SvgContent::Element(_, child) => serialize_svg_subtree_as_markup(child, out, xhtml),
        }
    }
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn escape_html_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_html_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn image_pixels(
    node: &SvgNode, href: &str, state: &PaintState, orientation_none: bool,
) -> Option<(Arc<Vec<u8>>, u32, u32)> {
    if !state.external_images_allowed && !href.starts_with("data:") { return None; }
    let (pixels, use_stored_orientation) = if let Some(resource) = state.image_resources.get(&(node as *const SvgNode as usize)) {
        (resource.pixels()?, orientation_none && resource.allows_orientation_none)
    } else {
        // This cache lookup has pixels and a URL, without an owner origin.
        // Local and data resources can still use their stored orientation.
        (crate::images::paint_image_ready(href, "")?,
            orientation_none && crate::loading::http_origin(href).is_none())
    };
    if use_stored_orientation && let Some(stored) = crate::images::unoriented_raster(&pixels.0) {
        return Some(stored);
    }
    Some(pixels)
}


fn svg_image_specified_size(node: &SvgNode, state: &PaintState) -> (Option<f32>, Option<f32>) {
    (attr_length(node, "width", LengthAxis::X, state),
        attr_length(node, "height", LengthAxis::Y, state))
}

fn svg_raster_image_used_size((width, height): (Option<f32>, Option<f32>),
    (natural_width, natural_height): (f32, f32)) -> (f32, f32) {
    match (width, height) {
        (Some(w), None) if natural_width > 0.0 => (w, w * (natural_height / natural_width)),
        (None, Some(h)) if natural_height > 0.0 => (h * (natural_width / natural_height), h),
        _ => (width.unwrap_or(natural_width), height.unwrap_or(natural_height)),
    }
}

/// Intrinsic metadata from the same available source that painting would use.
fn svg_raster_image_natural_size(node: &SvgNode, href: &str, state: &PaintState) -> Option<(f32, f32)> {
    use crate::html::DecodedImage;
    if !state.external_images_allowed && !href.starts_with("data:") { return None; }
    let cached;
    let (decoded, orientation_none_allowed) = if let Some(resource) =
        state.image_resources.get(&(node as *const SvgNode as usize))
    {
        (resource.decoded.as_ref(), resource.allows_orientation_none)
    } else {
        cached = crate::cached_decoded_image_ready(&crate::images::resolve_url(href, ""))?;
        (&cached, crate::loading::http_origin(href).is_none())
    };
    if state.image_orientation_none && orientation_none_allowed
        && let DecodedImage::Raster(pixels, _, _) = decoded
        && let Some((_, width, height)) = crate::images::unoriented_raster(pixels)
    {
        return Some((width as f32, height as f32));
    }
    match decoded {
        DecodedImage::Raster(_, _, _) | DecodedImage::Animated(_) =>
            Some(crate::images::decoded_natural_size(decoded)),
        _ => None,
    }
}

fn svg_image_query_size(node: &SvgNode, state: &PaintState) -> (f32, f32) {
    let specified = svg_image_specified_size(node, state);
    if let (Some(width), Some(height)) = specified { return (width, height); }
    let Some(href) = node.reference_href() else {
        return svg_raster_image_used_size(specified, (0.0, 0.0));
    };
    if let Some(document) = svg_image_document(node, href, state) {
        return svg_vector_image_used_size(specified, super::geometry::natural_dimensions(&document));
    }
    svg_raster_image_used_size(specified, svg_raster_image_natural_size(node, href, state).unwrap_or((0.0, 0.0)))
}

fn paint_image(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    clip: Option<&Mask>,
) {
    let Some(href) = node.reference_href() else {
        return;
    };
    if let Some(document) = svg_image_document(node, href, state) {
        paint_svg_image(node, href, &document, pixmap, state, transform, clip);
        return;
    }
    // The raster's used orientation supplies both its pixels and its
    // natural dimensions (css-images-3 §5.3).
    let Some((rgba, iw, ih)) = image_pixels(node, href, state, state.image_orientation_none) else {
        return;
    };
    if iw == 0 || ih == 0 {
        return;
    }
    let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
    let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
    let (w, h) = svg_raster_image_used_size(svg_image_specified_size(node, state), (iw as f32, ih as f32));
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut paint = PixmapPaint::default();
    paint.opacity = state.opacity.clamp(0.0, 1.0);
    let image_transform = transform.pre_translate(x, y).pre_concat(view_box_transform(
        SvgViewBox {
            min_x: 0.0,
            min_y: 0.0,
            width: iw as f32,
            height: ih as f32,
        },
        w,
        h,
        parse_preserve_aspect_ratio(node.attr_ascii_case_insensitive("preserveAspectRatio")),
    ));
    let image = crate::renderer::display_list::ImageRef::Shared(rgba, iw, ih)
        .with_rendering(state.image_rendering);
    crate::renderer::image_sampling::draw_image_with_paint(pixmap, &image,
        crate::types::Rect::new(0.0, 0.0, iw as f32, ih as f32), image_transform, clip, paint);
}

/// SVG 2 §12.3 and CSS Images §5.2: resolve the SVG image positioning size.
fn svg_vector_image_used_size((width, height): (Option<f32>, Option<f32>),
    (natural_w, natural_h, natural_ratio): (Option<f32>, Option<f32>, Option<f32>)) -> (f32, f32)
{
    let ratio = natural_ratio.filter(|ratio| ratio.is_finite() && *ratio > 0.0);
    let auto_size = || match (natural_w, natural_h, ratio) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(ratio)) => (w, w / ratio),
        (None, Some(h), Some(ratio)) => (h * ratio, h),
        (Some(w), None, None) => (w, 150.0),
        (None, Some(h), None) => (300.0, h),
        (None, None, Some(ratio)) if 300.0 / ratio <= 150.0 => (300.0, 300.0 / ratio),
        (None, None, Some(ratio)) => (150.0 * ratio, 150.0),
        (None, None, None) => (300.0, 150.0),
    };
    match (width, height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, ratio.map_or_else(|| auto_size().1, |ratio| w / ratio)),
        (None, Some(h)) => (ratio.map_or_else(|| auto_size().0, |ratio| h * ratio), h),
        (None, None) => auto_size(),
    }
}

/// Device pixels an SVG `<image>`'s vector raster may hold (16 MiB RGBA).
const MAX_SVG_IMAGE_PIXELS: f32 = 2048.0 * 2048.0;

/// An `<image>` of an SVG image (SVG 2 §12.3, css-images-3 §5): the
/// document renders as vector content at the device size of its box, not
/// as a natural-size raster that is then stretched. The `<image>`'s
/// `preserveAspectRatio` fits the document's natural box into the
/// `x`/`y`/`width`/`height` viewport; without a natural width and height
/// the whole viewport is the document's, laid out with its own `viewBox`
/// and `preserveAspectRatio` (WPT svg/embedded
/// `image-fractional-width-vertical-fidelity`). `preserveAspectRatio="none"`
/// also overrides the root's, so the content stretches with the box (WPT
/// svg/painting `non-scaling-stroke-non-uniform-scale`; Chrome alike). The
/// raster's device scale is the host space a non-scaling stroke keeps.
#[inline(never)]
fn paint_svg_image(
    node: &SvgNode,
    _href: &str,
    document: &Arc<SvgDocument>,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    clip: Option<&Mask>,
) {
    let natural = super::geometry::natural_dimensions(document);
    let (natural_w, natural_h, _) = natural;
    let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
    let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
    let (w, h) = svg_vector_image_used_size(svg_image_specified_size(node, state), natural);
    if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) { return; }
    let aspect_attr = node.attr_ascii_case_insensitive("preserveAspectRatio");
    let aspect = parse_preserve_aspect_ratio(aspect_attr);
    let stretch = matches!(aspect, super::geometry::PreserveAspectRatio::None);
    // The document's box in the `<image>`'s user space, from its origin.
    let (dx, dy, dw, dh) = match (natural_w, natural_h) {
        (Some(nw), Some(nh)) if !stretch && nw > 0.0 && nh > 0.0 => {
            let fit = view_box_transform(SvgViewBox { min_x: 0.0, min_y: 0.0, width: nw, height: nh },
                w, h, aspect);
            (fit.tx, fit.ty, nw * fit.sx, nh * fit.sy)
        }
        _ => (0.0, 0.0, w, h),
    };
    let Some(viewport) = super::geometry::SvgImageViewport::new(dw, dh) else { return };
    let document = if stretch {
        let mut document = document.clone();
        let root = &mut Arc::make_mut(&mut document).root;
        root.attributes.retain(|attr| !attr.name.eq_ignore_ascii_case("preserveAspectRatio"));
        root.attributes.push(crate::svg::SvgAttribute { namespace: None,
            name: "preserveAspectRatio".into(), value: "none".to_owned() });
        document
    } else { document.clone() };
    let placed = transform.pre_translate(x, y);
    let scale_x = placed.sx.hypot(placed.ky);
    let scale_y = placed.kx.hypot(placed.sy);
    if !(scale_x > 1e-3 && scale_y > 1e-3 && scale_x.is_finite() && scale_y.is_finite()) { return; }
    // One device scale for both axes, so the document's own aspect is kept.
    let mut scale = (scale_x * scale_y).sqrt();
    let area = dw * scale * dh * scale;
    if area > MAX_SVG_IMAGE_PIXELS { scale *= (MAX_SVG_IMAGE_PIXELS / area).sqrt(); }
    let pw = (dw * scale).ceil().max(1.0);
    let ph = (dh * scale).ceil().max(1.0);
    // Rastered at exactly `scale` (a window from the origin), so a
    // fractional box leaves a partial last column instead of resampling.
    let window = SvgRasterWindow { offset_x: 0.0, offset_y: 0.0, scale };
    let Some(data) = rasterize_svg_image_window(&document, pw as u32, ph as u32, viewport, window, None) else { return };
    // The part of the document's box inside the viewport (`slice` overflows
    // it; the `<image>` viewport clips).
    let left = dx.max(0.0);
    let top = dy.max(0.0);
    let right = (dx + dw).min(w);
    let bottom = (dy + dh).min(h);
    if right <= left || bottom <= top { return; }
    let (to_x, to_y) = (scale, scale);
    let region = crate::types::Rect::new((left - dx) * to_x, (top - dy) * to_y,
        (right - left) * to_x, (bottom - top) * to_y);
    let mut paint = PixmapPaint::default();
    paint.opacity = state.opacity.clamp(0.0, 1.0);
    let image = crate::renderer::display_list::ImageRef::Owned(data, pw as u32, ph as u32)
        .with_rendering(state.image_rendering);
    crate::renderer::image_sampling::draw_image_region(pixmap, &image, region,
        crate::types::Rect::new(left, top, right - left, bottom - top), placed, clip, paint);
}

fn paint_use<'a>(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let Some(href) = node.reference_href() else {
        return;
    };
    // SVG 2 §5.6: a reference without a fragment names the other
    // document's root element (WPT svg/struct
    // `use-external-svg-resource-no-fragment-id`).
    let whole_document;
    let href = if !href.contains('#') && !href.trim().is_empty() && ids.contains_key(&format!("{href}#")) {
        whole_document = format!("{href}#");
        whole_document.as_str()
    } else { href };
    let id = href.strip_prefix('#').unwrap_or(href);
    // The fragment is percent-decoded before the ID lookup (URL fragment
    // semantics; WPT svg/struct `use-encoding`).
    let decoded;
    let id = if ids.contains_key(id) { id } else { decoded = decode_fragment(id); &*decoded };
    // SVG 2 §5.6.2: a reference cycle is an error; the instance is not
    // rendered.
    if stack.iter().any(|seen| seen == id) {
        return;
    }
    let Some(target) = ids.get(id).copied() else {
        return;
    };
    // Text content children render only inside their `<text>`: an instance
    // of one has no text element to lay it out (WPT svg/struct
    // `use-no-tspan`; Chrome and Firefox paint nothing).
    if matches!(target.kind, SvgElementKind::Tspan | SvgElementKind::TextPath) {
        return;
    }
    // A referenced SVG is a separate document: its local IDs and stylesheet
    // must not resolve against similarly named definitions in the HTML page.
    let external_root = href.rsplit_once('#')
        .filter(|(source, _)| !source.is_empty())
        .and_then(|(source, _)| Some((source, ids.get(&format!("{source}#")).copied()?)));
    if let Some((source, root)) = external_root {
        paint_external_use(node, id, source, target, root, pixmap, state, transform, ids, stack, clip);
        return;
    }
    // The instance takes the referenced element's own document-cascaded
    // style (SVG 2 §5.6.2: the use-element shadow tree inherits from the
    // referenced element's computed style; WPT selectors `sharing-in-svg-use`
    // styles `rect:nth-of-type()` inside `<defs>`).
    //
    // SVG 2 §5.6.2: the instance is the `<use>`'s shadow tree, styled as
    // its own tree under the `<use>` (`svg::instance`); without one (a
    // paint path that attached none) the referenced element's DOM node
    // stands in, filtered to the values it declares.
    let original = state.dom_root.and_then(|root| svg_dom_node_with_id(root, id));
    let view = state.use_paint.as_ref().and_then(|paint| paint.tree.as_deref())
        .zip(original).and_then(|(tree, original)| crate::svg::instance::instance_view(original, tree));
    let target_dom = view.as_deref().or(original);
    paint_use_instance(node, id, target, target_dom, view.is_some(), pixmap, state, transform, ids, styles,
        ancestors, stack, clip);
}

/// A `<use>` of an element in another SVG document: that document's local
/// IDs, its own external references and its style sheet apply, not the
/// HTML page's (and it has no projected DOM nodes). The resource document
/// is fetched with the reference's fragment, so that element is its
/// `:target` (Selectors 4 §11.3; WPT svg/struct
/// `use-external-resource-target-pseudo-002`; Chrome and Firefox agree).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_external_use<'a>(
    node: &SvgNode,
    id: &str,
    source: &str,
    target: &'a SvgNode,
    root: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let external_ids = external_document_ids(ids, source);
    let external_styles = collect_style_rules(root);
    let mut external_ancestors = vec![root];
    let fragment = id.rsplit_once('#').map_or(id, |(_, fragment)| fragment);
    let external_state = PaintState {
        target_id: Some(Arc::from(fragment)),
        cors_gradient_documents: None,
        ..state.clone()
    };
    paint_use_instance(node, id, target, None, false, pixmap, &external_state, transform, &external_ids,
        &external_styles, &mut external_ancestors, stack, clip);
}

/// The instance of `<use>`'s `target`, translated by its `x`/`y`.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn paint_use_instance<'a>(
    node: &SvgNode,
    id: &str,
    target: &'a SvgNode,
    target_dom: Option<&WebCore>,
    styled: bool,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let transform = transform.pre_translate(
        attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0),
        attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0),
    );
    let mut instance = use_instance_state(state, transform, target, styles, ancestors);
    instance.instance_styled = styled;
    instance.instance_depth = u16::try_from(ancestors.len()).unwrap_or(u16::MAX);
    if matches!(target.kind, SvgElementKind::Svg) {
        instance.use_viewport_size = [attr_length(node, "width", LengthAxis::X, state),
            attr_length(node, "height", LengthAxis::Y, state)];
    }
    let state = &*instance;
    stack.push(id.to_string());
    if matches!(target.kind, SvgElementKind::Symbol) {
        paint_use_symbol(node, target, target_dom, pixmap, state, transform, ids, styles,
            ancestors, stack, clip);
    } else {
        paint_node_ref(target, pixmap, state, transform, ids, styles, ancestors, stack, clip,
            true, target_dom);
    }
    stack.pop();
}

/// The `<use>`'s state with the `<use>` as the instance's context element
/// (SVG 2 §13.4), on the heap. `transform` is the instance's user space.
#[inline(never)]
fn use_instance_state<'a, 'f>(state: &PaintState<'f>, transform: Transform, target: &'a SvgNode,
    styles: &[CssRule], ancestors: &mut Vec<&'a SvgNode>) -> Box<PaintState<'f>>
{
    let (fill, stroke) = context_paints(state, transform, || {
        let target_state = state_for_node(target, state.clone(), styles, ancestors, None);
        svg_object_bbox(target, &target_state, styles, ancestors, 0)
    });
    let mut instance = Box::new(state.clone());
    instance.use_instance = true;
    instance.context_fill = fill;
    instance.context_stroke = stroke;
    instance
}

/// A `<use>` of a `<symbol>`: its children in the symbol's viewport, sized
/// by the `<use>` (SVG 2 §5.5).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_use_symbol<'a>(
    node: &SvgNode,
    target: &'a SvgNode,
    target_dom: Option<&WebCore>,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let use_w = attr_length(node, "width", LengthAxis::X, state)
        .or_else(|| attr_length(target, "width", LengthAxis::X, state))
        .unwrap_or(state.viewport_width);
    let use_h = attr_length(node, "height", LengthAxis::Y, state)
        .or_else(|| attr_length(target, "height", LengthAxis::Y, state))
        .unwrap_or(state.viewport_height);
    // `overflow` does not inherit: the instance starts from the UA
    // `symbol { overflow: hidden }` unless the symbol says otherwise.
    let mut probe = state.clone();
    probe.overflow_visible = false;
    let mut symbol_state = Box::new(state_for_node(target, probe, styles, ancestors, None));
    // The instance's `svg` takes the symbol's `display` (SVG 2 §5.6.2; WPT
    // `use-symbol-display-none`).
    if !symbol_state.visible || !symbol_state.displayed { return; }
    symbol_state.viewport_width = use_w;
    symbol_state.viewport_height = use_h;
    let view_box = target.attr_ascii_case_insensitive("viewBox")
        .and_then(|value| parse_view_box(Some(value)))
        .filter(|vb| vb.width >= 0.0 && vb.height >= 0.0);
    // A zero-sized viewBox disables rendering (SVG 2 §8.6).
    if view_box.is_some_and(|vb| vb.width == 0.0 || vb.height == 0.0) { return; }
    let content = view_box
        .filter(|_| use_w > 0.0 && use_h > 0.0)
        .map(|vb| view_box_transform(vb, use_w, use_h,
            parse_preserve_aspect_ratio(target.attr_ascii_case_insensitive("preserveAspectRatio"))))
        .unwrap_or_else(Transform::identity);
    let symbol_transform = transform.pre_concat(content);
    ancestors.push(target);
    // The instance's viewport clips its content (UA `overflow: hidden`; WPT
    // svg/struct `use-symbol-inline-css-001`). The mask is built only when
    // some child's stroke box leaves the viewport, as for markers: icon
    // sprites draw many instances that stay inside.
    let overflows = !symbol_state.overflow_visible && target.children.iter().any(|child| {
        if matches!(child.kind, SvgElementKind::Title | SvgElementKind::Desc | SvgElementKind::Metadata
            | SvgElementKind::Style | SvgElementKind::Defs) { return false; }
        let mut chain = ancestors.clone();
        let Some(bounds) = svg_stroke_bbox(child, &symbol_state, styles, &mut chain)
            .and_then(|bounds| bounds.transform(content)) else { return false };
        const SLACK: f32 = 0.01;
        bounds.left() < -SLACK || bounds.top() < -SLACK
            || bounds.right() > use_w + SLACK || bounds.bottom() > use_h + SLACK
    });
    let viewport_clip = overflows.then(|| nested_svg_viewport_mask(pixmap.width(), pixmap.height(),
        transform, 0.0, 0.0, use_w, use_h, clip)).flatten();
    let clip = viewport_clip.as_ref().or(clip);
    for (index, child) in target.children.iter().enumerate() {
        if symbol_state.remaining_nodes.get() == 0 {
            break;
        }
        paint_node_ref(
            child,
            pixmap,
            &symbol_state,
            symbol_transform,
            ids,
            styles,
            ancestors,
            stack,
            clip,
            true,
            target_dom.and_then(|dom| svg_dom_child(dom, index)),
        );
    }
    ancestors.pop();
}

/// The projected DOM node of the SVG element with `id`, under `node`.
fn svg_dom_node_with_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.svg_tree_path.is_some() && node.attributes.get("id").is_some_and(|own| own == id) {
        return Some(node);
    }
    node.children.iter().find_map(|child| svg_dom_node_with_id(child, id))
}

/// The markers at a shape's vertices (SVG 2 §11.6.3), each from the
/// shape's `marker-start`/`-mid`/`-end` for its slot, in vertex order.
#[allow(clippy::too_many_arguments)]
fn paint_vertex_markers<'a>(
    node: &SvgNode,
    vertices: &[super::markers::MarkerVertex],
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    use super::markers::MarkerSlot;
    if state.markers.iter().all(Option::is_none) {
        return;
    }
    let mut definitions = Vec::new();
    for vertex in vertices {
        let slot = match vertex.slot { MarkerSlot::Start => 0, MarkerSlot::Mid => 1, MarkerSlot::End => 2 };
        let Some(id) = state.markers[slot].as_deref() else { continue };
        let is_start = vertex.slot == MarkerSlot::Start;
        if let Some((source, fragment)) = id.rsplit_once('#') {
            // A marker in another SVG document: that document's ids and
            // style sheet apply, as for a `<use>` (`paint_external_use`).
            let Some(root) = ids.get(&format!("{source}#")).copied() else { continue };
            paint_external_marker(node, fragment, root, is_start, vertex, pixmap, state, transform, stack, clip);
            continue;
        }
        paint_marker_ref(node, id, is_start, vertex.x, vertex.y, vertex.angle,
            pixmap, state.clone(), transform, ids, styles, ancestors, stack, clip, &mut definitions);
    }
}

/// A `marker-*` reference into another SVG document (SVG 2 §11.6.2, a
/// `url()` to an external resource), loaded with the document's external
/// `<use>` resources (`SvgDocument::external_reference_sources`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn paint_external_marker(
    node: &SvgNode,
    id: &str,
    root: &SvgNode,
    is_start: bool,
    vertex: &super::markers::MarkerVertex,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let mut external_ids = HashMap::new();
    collect_id_nodes(root, &mut external_ids);
    let external_styles = collect_style_rules(root);
    let mut external_ancestors = vec![root];
    let mut definitions = Vec::new();
    let external_state = PaintState {
        cors_gradient_documents: None,
        ..state.clone()
    };
    paint_marker_ref(node, id, is_start, vertex.x, vertex.y, vertex.angle, pixmap, external_state, transform,
        &external_ids, &external_styles, &mut external_ancestors, stack, clip, &mut definitions);
}

#[allow(clippy::too_many_arguments)]
/// A `<marker>`'s own state and ancestor chain, computed once per marked
/// element (`resource_definition_state` walks from the root).
struct MarkerDefinition<'a, 'f> {
    marker: &'a SvgNode,
    state: PaintState<'f>,
    chain: Vec<&'a SvgNode>,
    dom: Option<&'f WebCore>,
}

#[allow(clippy::too_many_arguments)]
fn paint_marker_ref<'a, 'f>(
    owner: &SvgNode,
    id: &str,
    is_start: bool,
    x: f32,
    y: f32,
    angle: f32,
    pixmap: &mut Pixmap,
    state: PaintState<'f>,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    definitions: &mut Vec<MarkerDefinition<'a, 'f>>,
) {
    if stack.iter().any(|seen| seen == id) || !reference_depth_allows(stack) {
        return;
    }
    let Some(marker) = ids.get(id).copied() else {
        return;
    };
    if !matches!(marker.kind, SvgElementKind::Marker) {
        return;
    }
    let marker_w = attr_length(marker, "markerWidth", LengthAxis::X, &state).unwrap_or(3.0);
    let marker_h = attr_length(marker, "markerHeight", LengthAxis::Y, &state).unwrap_or(3.0);
    // SVG 2 §11.6.2: the reference point is in the marker's content
    // coordinates, after its viewBox and preserveAspectRatio, so it scales
    // with the viewBox and with `markerUnits="strokeWidth"`; keywords and
    // percentages name a position on the viewBox (on the marker viewport
    // without one).
    let view_box = marker.attr_ascii_case_insensitive("viewBox")
        .and_then(|value| parse_view_box(Some(value)));
    // A zero-sized viewBox disables rendering of the marker (SVG 2 §8.6; a
    // negative one is ignored by `parse_view_box`).
    if view_box.is_some_and(|vb| vb.width == 0.0 || vb.height == 0.0) {
        return;
    }
    let (origin_x, origin_y, size_w, size_h) = view_box
        .map_or((0.0, 0.0, marker_w, marker_h), |vb| (vb.min_x, vb.min_y, vb.width, vb.height));
    let ref_x = marker_ref_length(marker, "refX", LengthAxis::X, origin_x, size_w, &state).unwrap_or(0.0);
    let ref_y = marker_ref_length(marker, "refY", LengthAxis::Y, origin_y, size_h, &state).unwrap_or(0.0);
    let marker_angle = match marker.attr("orient").unwrap_or("0").trim() {
        "auto" => angle,
        "auto-start-reverse" if is_start => angle + 180.0,
        "auto-start-reverse" => angle,
        // SVG 2 §11.6.2: `<angle> | <number>` (degrees), any angle unit
        // (WPT `paint-context-006`: `0.25turn`).
        other => crate::css::calc::parse_css_angle_deg(other).or_else(|| number(other)).unwrap_or(angle),
    };
    let content = view_box.map_or(Transform::identity(), |vb| view_box_transform(vb, marker_w, marker_h,
        parse_preserve_aspect_ratio(marker.attr_ascii_case_insensitive("preserveAspectRatio"))));
    let mut reference = [tiny_skia::Point::from_xy(ref_x, ref_y)];
    content.map_points(&mut reference);
    let marker_origin = match solid_shape_view_box_mapping(&state, transform, clip) {
        Some(view) => view.rebased_transform.pre_translate(x - view.origin.0, y - view.origin.1),
        None => transform.pre_translate(x, y),
    };
    let mut viewport_transform = marker_origin.pre_rotate(marker_angle);
    if marker.attr("markerUnits").unwrap_or("strokeWidth") == "strokeWidth" {
        // A non-scaling stroke's width is in screen units, and so is the
        // marker scale (WPT `marker-units-strokewidth-non-scaling-stroke`).
        let scale = if state.non_scaling_stroke { state.stroke_width / host_stroke_scale(transform, &state) }
            else { state.stroke_width };
        viewport_transform = viewport_transform.pre_scale(scale, scale);
    }
    let viewport_transform = viewport_transform.pre_translate(-reference[0].x, -reference[0].y);
    let marker_transform = viewport_transform.pre_concat(content);
    // `marker { overflow: hidden }` (UA sheet): the content is clipped to
    // the marker viewport, 0..markerWidth × 0..markerHeight. The mask is
    // built only when some child's stroke box leaves the viewport, since a
    // path can carry a marker at every vertex.
    let viewport_clip;
    let clip = {
        let mut probe = state.clone();
        probe.overflow_visible = false;
        let visible = state_for_node(marker, probe, styles, ancestors, None).overflow_visible;
        let inside = |child: &SvgNode| -> bool {
            if matches!(child.kind, SvgElementKind::Title | SvgElementKind::Desc | SvgElementKind::Metadata
                | SvgElementKind::Style | SvgElementKind::Defs) { return true; }
            let mut chain = ancestors.clone();
            let Some(bounds) = svg_stroke_bbox(child, &state, styles, &mut chain) else { return false };
            let Some(bounds) = bounds.transform(content) else { return false };
            bounds.left() >= -0.01 && bounds.top() >= -0.01
                && bounds.right() <= marker_w + 0.01 && bounds.bottom() <= marker_h + 0.01
        };
        if visible || marker.children.iter().all(|child| inside(child)) {
            clip
        } else {
            viewport_clip = nested_svg_viewport_mask(pixmap.width(), pixmap.height(), viewport_transform,
                0.0, 0.0, marker_w, marker_h, clip);
            match &viewport_clip { Some(mask) => Some(mask), None => return }
        }
    };
    // SVG 2 §11.6.1: properties inherit into the marker's content from
    // the marker's ancestors, not from the marked element (WPT svg
    // `painting/marker-002`).
    let index = match definitions.iter().position(|definition| std::ptr::eq(definition.marker, marker)) {
        Some(index) => index,
        None => {
            let (mut marker_state, chain, dom) = resource_definition_state(marker, &state, styles, ancestors);
            // SVG 2 §13.4: the marked element is the markers' context element.
            let (fill, stroke) = context_paints(&state, transform,
                || node_path(owner, &state).map(|path| path.bounds()));
            marker_state.context_fill = fill;
            marker_state.context_stroke = stroke;
            definitions.push(MarkerDefinition { marker, state: marker_state, chain, dom });
            definitions.len() - 1
        }
    };
    let definition = &mut definitions[index];
    stack.push(id.to_string());
    for (child_index, child) in marker.children.iter().enumerate() {
        let child_dom = definition.dom.and_then(|dom| svg_dom_child(dom, child_index));
        paint_node_ref(
            child,
            pixmap,
            &definition.state,
            marker_transform,
            ids,
            styles,
            &mut definition.chain,
            stack,
            clip,
            true,
            child_dom,
        );
    }
    stack.pop();
}

fn compositing_mask_for_node<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    parent: Option<&Mask>,
) -> Option<Mask> {
    let clip = clip_mask_for_node(
        node, state, width, height, transform, ids, styles, ancestors, stack, parent,
    );
    let mask = svg_mask_for_node(
        node,
        state,
        width,
        height,
        transform,
        ids,
        styles,
        ancestors,
        stack,
        clip.as_ref().or(parent),
    );
    if mask.is_none() && let Some(id) = state.mask.as_deref().and_then(parse_url_id) {
        // A cyclic mask is transparent. A missing or wrong-kind reference is
        // ignored on SVG content (WPT `mask-image-1d`, `mask-invalid-reference`;
        // Chrome and Firefox agree).
        let cyclic = stack.iter().any(|seen| seen == id)
            && ids.get(id).is_some_and(|node| matches!(node.kind, SvgElementKind::Mask));
        if cyclic { return Mask::new(width, height); }
    }
    mask.or(clip)
}

/// css-masking-1 §mask-image on SVG elements: the element's CSS mask layers
/// (bitmap and whole-document SVG images) as a device-space alpha mask.
/// Reference boxes follow §mask-origin/§mask-clip for elements without a
/// CSS layout box: `content-box`/`padding-box`/`fill-box` map to the object
/// bounding box, `border-box`/`margin-box`/`stroke-box` to the stroke
/// bounding box (the initial `border-box` too), and `view-box` to the
/// nearest viewport. `None` when the element has no such layer.
#[allow(clippy::too_many_arguments)]
fn css_mask_layers_for_node<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    dom: &WebCore,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) -> Option<Mask> {
    let style = &dom.style;
    let rare = style.rare();
    let layer_count = rare.additional_mask_images.len() + 1;
    let url = |index: usize| if index == 0 { rare.mask_image_url.as_str() }
        else { rare.additional_mask_images[index - 1].url.as_str() };
    let gradient_of = |index: usize| (if index == 0 { rare.mask_gradient.as_deref() }
        else { rare.additional_mask_images[index - 1].gradient.as_deref() })
        .filter(|gradient| !gradient.is_paint());
    if (0..layer_count).all(|index| url(index).is_empty() && gradient_of(index).is_none()) { return None; }
    let no_images = crate::types::DecodedMaskImages::default();
    let images = dom.mask_images.as_deref().unwrap_or(&no_images);
    // Shapes use their geometry, containers the union of their children.
    let fill_box = svg_bbox(node, state, styles, &mut ancestors.clone(), 0, BBoxKind::Fill, Some(dom))?;
    let stroke_box = svg_bbox(node, state, styles, &mut ancestors.clone(), 0, BBoxKind::Stroke, Some(dom))
        .unwrap_or(fill_box);
    // A `url(#id)` layer naming an SVG `<mask>` (css-masking-1 §mask-image).
    let mask_reference = |index: usize| url(index).trim().strip_prefix('#')
        .and_then(|id| ids.get(id).copied())
        .filter(|mask| matches!(mask.kind, SvgElementKind::Mask));
    // A lone image layer that failed to load (or is still loading) is
    // ignored on SVG content, where several failed layers mask everything
    // (WPT `bad-mask-image-svg`, `-svg-2`, `-svg-3`, `mask-image-svg-loading-error`).
    if layer_count == 1 && !url(0).is_empty() && gradient_of(0).is_none() && mask_reference(0).is_none()
        && style.mask_source_key(0).and_then(|key| dom.mask_images.as_deref()
            .and_then(|images| images.get_for_source(0, key)))
            .is_none_or(|image| image.width == 0 || image.height == 0) {
        return None;
    }
    let view_box = tiny_skia::Rect::from_xywh(0.0, 0.0, state.viewport_width.max(0.0), state.viewport_height.max(0.0))
        .unwrap_or(fill_box);
    let reference = |name: &str| match name.to_ascii_lowercase().as_str() {
        "content-box" | "padding-box" | "fill-box" => fill_box,
        "view-box" => view_box,
        _ => stroke_box,
    };
    let split = crate::css::value_parse::split_top_level_commas;
    let (origins, clips, sizes) = (split(&rare.mask_origin), split(&rare.mask_clip), split(&rare.mask_size));
    let (positions, repeats) = (split(&rare.mask_position), split(&rare.mask_repeat));
    let (modes, composites) = (split(&rare.mask_mode), split(&rare.mask_composite));
    // One reader rule with HTML masks: an unset entry ("") reads as the
    // longhand's initial value.
    let value = |values: &[&str], index: usize, initial: &'static str| -> String {
        crate::css::property_defs::mask_list_value(values, index, initial).to_string()
    };
    let scale = (transform.sx * transform.sx + transform.ky * transform.ky).sqrt().max(0.01);
    let resolve = |length: &crate::types::CssLength, basis: f32| length.resolve_vp(state.font_size, basis,
        state.root_font_size, state.viewport_width, state.viewport_height);
    let mut result: Option<Pixmap> = None;
    // Layers paint bottom (last) to top (first); each composites onto the
    // layers below it with its own `mask-composite`.
    for index in (0..layer_count).rev() {
        let mut layer = Pixmap::new(width, height)?;
        let mut luminance_done = false;
        if let Some(mask_node) = mask_reference(index)
            .filter(|mask| !stack.iter().any(|seen| Some(seen.as_str()) == mask.attr("id"))) {
            // Its own `mask-type` unless `mask-mode` overrides it; the mask
            // region bounds it. A failed definition is transparent.
            if let Some((pixels, mask_type)) = paint_mask_definition(mask_node, Some(fill_box), state,
                width, height, transform, ids, styles, ancestors, stack) {
                let mask_type = match value(&modes, index, "match-source").to_ascii_lowercase().as_str() {
                    "luminance" => MaskType::Luminance,
                    "alpha" => MaskType::Alpha,
                    _ => mask_type,
                };
                let mut coverage = Mask::from_pixmap(pixels.as_ref(), mask_type);
                if let Some(region) = mask_region_for_bounds(mask_node, Some(fill_box), state, width, height, transform) {
                    for (value, region_value) in coverage.data_mut().iter_mut().zip(region.data()) {
                        *value = (*value).min(*region_value);
                    }
                }
                for (pixel, alpha) in layer.pixels_mut().iter_mut().zip(coverage.data()) {
                    *pixel = PremultipliedColorU8::from_rgba(0, 0, 0, *alpha).unwrap();
                }
            }
            luminance_done = true;
        }
        let source_key = style.mask_source_key(index).filter(|_| !luminance_done);
        let image = source_key.and_then(|key| images.get_for_source(index, key));
        if let Some(image) = image.filter(|image| image.width > 0 && image.height > 0) {
            let origin = reference(&value(&origins, index, "border-box"));
            let clip_name = value(&clips, index, "border-box");
            let (size, size_w, size_h) = crate::css::property_defs::parse_background_size_layer(
                &value(&sizes, index, "auto")).unwrap_or((crate::types::BackgroundSize::Auto,
                    crate::types::CssLength::Auto, crate::types::CssLength::Auto));
            let resolution = image.resolution.max(f32::MIN_POSITIVE);
            let vector = images.svg_image(index)
                .filter(|document| super::geometry::svg_image_needs_concrete_raster(document));
            let natural = match vector {
                Some(document) => {
                    let (w, h, ratio) = super::geometry::natural_dimensions(document);
                    (w.map(|w| w / resolution), h.map(|h| h / resolution), ratio)
                }
                None => (Some(image.width as f32 / resolution), Some(image.height as f32 / resolution),
                    Some(image.width as f32 / image.height as f32)),
            };
            let specified = match size {
                crate::types::BackgroundSize::Explicit => (
                    (!size_w.is_auto()).then(|| resolve(&size_w, origin.width())),
                    (!size_h.is_auto()).then(|| resolve(&size_h, origin.height()))),
                _ => (None, None),
            };
            let (tile_w, tile_h) = crate::renderer::display_list_builder::svg_image_concrete_size(
                natural, size, specified, (origin.width(), origin.height()));
            let (repeat_x, repeat_y) = crate::css::property_defs::parse_background_repeat_value(
                &value(&repeats, index, "repeat")).unwrap_or(crate::types::BackgroundRepeat::Repeat).axis_modes();
            // css-backgrounds-3 §background-repeat `round`: a whole number of
            // tiles across the positioning area. A vector image renders at
            // the rounded size; a bitmap is stretched by the replay.
            let round_axis = |draw: f32, extent: f32, mode: u8| if mode == 3 && draw > 0.0 && extent > 0.0 {
                extent / (extent / draw).round().max(1.0)
            } else { draw };
            let (tile_w, tile_h) = if vector.is_some() {
                (round_axis(tile_w, origin.width(), repeat_x), round_axis(tile_h, origin.height(), repeat_y))
            } else { (tile_w, tile_h) };
            let (position_x, position_y) = crate::css::property_defs::parse_background_position_pair(
                &value(&positions, index, "0% 0%")).unwrap_or((crate::types::CssLength::Percent(0.0),
                    crate::types::CssLength::Percent(0.0)));
            let tile_x = origin.left() + resolve(&position_x, origin.width() - tile_w);
            let tile_y = origin.top() + resolve(&position_y, origin.height() - tile_h);
            let data = match vector {
                Some(document) => {
                    let (pw, ph) = ((tile_w * scale).ceil().max(1.0) as u32, (tile_h * scale).ceil().max(1.0) as u32);
                    super::geometry::SvgImageViewport::new(tile_w, tile_h).and_then(|viewport|
                        rasterize_svg_image_in_viewport(document, pw, ph, viewport, None))
                        .map(|data| crate::renderer::display_list::ImageRef::Owned(data, pw, ph))
                }
                None => Some(crate::renderer::display_list::ImageRef::Shared(image.data.clone(), image.width, image.height)),
            };
            if let Some(data) = data.filter(|_| tile_w > 0.0 && tile_h > 0.0) {
                // The CSS mask replay tiles the layer (`repeat`, `space`,
                // `round`, `no-repeat` per axis, css-masking-1 §mask-repeat),
                // in this element's user space, as for HTML boxes.
                let no_clip = clip_name.eq_ignore_ascii_case("no-clip");
                let clip_area = reference(&clip_name);
                let rect = |area: tiny_skia::Rect| crate::types::Rect::new(area.left(), area.top(), area.width(), area.height());
                let luminance = value(&modes, index, "match-source").eq_ignore_ascii_case("luminance");
                use crate::renderer::display_list::{DisplayList, MaskPaintLayer, PaintCmd};
                let mut list = DisplayList::new();
                list.push(PaintCmd::PushTransform { node_id: 0,
                    transform: [transform.sx, transform.ky, transform.kx, transform.sy, transform.tx, transform.ty] });
                list.push(PaintCmd::PushMaskGroup { layers: vec![MaskPaintLayer {
                    rect: rect(clip_area), no_clip, origin: rect(origin),
                    tile: crate::types::Rect::new(tile_x, tile_y, tile_w, tile_h),
                    data: Some(data), gradient: None, luminance,
                    repeat_x_mode: repeat_x, repeat_y_mode: repeat_y, composite: 0,
                }] });
                let everything = if no_clip {
                    tiny_skia::Rect::from_ltrb(view_box.left().min(stroke_box.left()), view_box.top().min(stroke_box.top()),
                        view_box.right().max(stroke_box.right()), view_box.bottom().max(stroke_box.bottom())).unwrap_or(clip_area)
                } else { clip_area };
                list.push(PaintCmd::FillRect { rect: rect(everything), color: Color::BLACK,
                    radius: [0.0; 4], radius_y: [0.0; 4] });
                list.push(PaintCmd::PopMask);
                list.push(PaintCmd::PopTransform);
                crate::renderer::display_list_replay::replay(&list, &mut layer, 1.0);
                luminance_done = true;
            }
        }
        if !luminance_done && image.is_none_or(|image| image.width == 0 || image.height == 0)
            && let Some(gradient) = gradient_of(index) {
            // A generated gradient goes through the CSS mask replay (its
            // sampler, repeat modes and luminance), in this element's user
            // space: one opaque fill masked by the single gradient layer.
            let origin = reference(&value(&origins, index, "border-box"));
            let clip_name = value(&clips, index, "border-box");
            let clip_area = reference(&clip_name);
            let (size, size_w, size_h) = crate::css::property_defs::parse_background_size_layer(
                &value(&sizes, index, "auto")).unwrap_or((crate::types::BackgroundSize::Auto,
                    crate::types::CssLength::Auto, crate::types::CssLength::Auto));
            let specified = match size {
                crate::types::BackgroundSize::Explicit => (
                    (!size_w.is_auto()).then(|| resolve(&size_w, origin.width())),
                    (!size_h.is_auto()).then(|| resolve(&size_h, origin.height()))),
                _ => (None, None),
            };
            let (tile_w, tile_h) = crate::renderer::display_list_builder::svg_image_concrete_size(
                (None, None, None), size, specified, (origin.width(), origin.height()));
            let (position_x, position_y) = crate::css::property_defs::parse_background_position_pair(
                &value(&positions, index, "0% 0%")).unwrap_or((crate::types::CssLength::Percent(0.0),
                    crate::types::CssLength::Percent(0.0)));
            let tile = crate::types::Rect::new(origin.left() + resolve(&position_x, origin.width() - tile_w),
                origin.top() + resolve(&position_y, origin.height() - tile_h), tile_w, tile_h);
            let (repeat_x_mode, repeat_y_mode) = crate::css::property_defs::parse_background_repeat_value(
                &value(&repeats, index, "repeat")).unwrap_or(crate::types::BackgroundRepeat::Repeat).axis_modes();
            let rect = |area: tiny_skia::Rect| crate::types::Rect::new(area.left(), area.top(), area.width(), area.height());
            let context = crate::types::TransformCtx { font_px: state.font_size, root_font_px: state.root_font_size,
                viewport_w: state.viewport_width, viewport_h: state.viewport_height };
            let luminance = value(&modes, index, "match-source").eq_ignore_ascii_case("luminance");
            use crate::renderer::display_list::{DisplayList, MaskPaintLayer, PaintCmd};
            let mut list = DisplayList::new();
            list.push(PaintCmd::PushTransform { node_id: 0,
                transform: [transform.sx, transform.ky, transform.kx, transform.sy, transform.tx, transform.ty] });
            list.push(PaintCmd::PushMaskGroup { layers: vec![MaskPaintLayer {
                rect: rect(clip_area), no_clip: clip_name.eq_ignore_ascii_case("no-clip"), origin: rect(origin), tile,
                data: None,
                gradient: Some(Arc::new(crate::renderer::display_list_builder::prepare_image_gradient(
                    gradient.gradient()?, tile, state.font_size, state.current_color, context))),
                luminance, repeat_x_mode, repeat_y_mode, composite: 0,
            }] });
            let everything = if clip_name.eq_ignore_ascii_case("no-clip") {
                tiny_skia::Rect::from_ltrb(view_box.left().min(stroke_box.left()), view_box.top().min(stroke_box.top()),
                    view_box.right().max(stroke_box.right()), view_box.bottom().max(stroke_box.bottom())).unwrap_or(clip_area)
            } else { clip_area };
            list.push(PaintCmd::FillRect { rect: rect(everything), color: Color::BLACK,
                radius: [0.0; 4], radius_y: [0.0; 4] });
            list.push(PaintCmd::PopMask);
            list.push(PaintCmd::PopTransform);
            crate::renderer::display_list_replay::replay(&list, &mut layer, 1.0);
            luminance_done = true;
        }
        if !luminance_done && value(&modes, index, "match-source").eq_ignore_ascii_case("luminance") {
            for pixel in layer.pixels_mut() {
                // Premultiplied channels already carry alpha.
                let luminance = (0.2125 * pixel.red() as f32 + 0.7154 * pixel.green() as f32
                    + 0.0721 * pixel.blue() as f32).round().clamp(0.0, 255.0) as u8;
                *pixel = PremultipliedColorU8::from_rgba(0, 0, 0, luminance).unwrap();
            }
        }
        result = Some(match result {
            None => layer,
            Some(mut below) => {
                let blend_mode = match value(&composites, index, "add").to_ascii_lowercase().as_str() {
                    "subtract" => tiny_skia::BlendMode::SourceOut,
                    "intersect" => tiny_skia::BlendMode::SourceIn,
                    "exclude" => tiny_skia::BlendMode::Xor,
                    _ => tiny_skia::BlendMode::SourceOver,
                };
                // `subtract`/`intersect` keep only the source's covered area:
                // draw the source over the whole surface, not just its pixels.
                below.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint { blend_mode, ..PixmapPaint::default() },
                    Transform::identity(), None);
                below
            }
        });
    }
    let result = result?;
    Some(Mask::from_pixmap(result.as_ref(), MaskType::Alpha))
}

fn clip_mask_for_node<'a>(
    node: &SvgNode,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    parent: Option<&Mask>,
) -> Option<Mask> {
    let value = state.clip_path.as_deref().or_else(|| node.attr("clip-path"))?;
    clip_mask_for_value(value, node, state, width, height, transform, ids, styles, ancestors, stack, parent)
}

/// The device-space coverage of `clip-path: value` on `node` (drawn with
/// `transform`, its user space), intersected with `parent`. `None` when the
/// value clips nothing here (no reference, a missing or wrong-kind one, or
/// a basic shape on the outermost `<svg>`, which the display list clips).
#[allow(clippy::too_many_arguments)]
fn clip_mask_for_value<'a>(
    value: &str,
    node: &SvgNode,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    parent: Option<&Mask>,
) -> Option<Mask> {
    let Some(id) = parse_url_id(value) else {
        // The outermost `<svg>` is a CSS box: the display list clips it.
        if ancestors.is_empty() { return None; }
        return css_shape_clip_mask(node, state, value, width, height, transform, styles, ancestors, parent);
    };
    let clip_node = ids.get(id).copied()?;
    if !matches!(clip_node.kind, SvgElementKind::ClipPath) {
        return None;
    }
    let mut mask = clip_path_coverage(clip_node, node, state, width, height, transform, ids, styles, ancestors, stack)?;
    if let Some(parent) = parent {
        for (value, parent_value) in mask.data_mut().iter_mut().zip(parent.data()) {
            *value = (*value).min(*parent_value);
        }
    }
    Some(mask)
}

/// css-masking-1 §5.1 `<clipPath>`: the union of the raw geometry of its
/// shape, text and `use` children (a `use` counts when it directly
/// references a shape or text), each clipped by its own `clip-path`, then
/// intersected with the `clipPath`'s own `clip-path`, which is resolved
/// against the referencing element `node` (its bounding box and user
/// space; WPT css-masking `clip-path-svg-content/clip-path-userspaceonuse-001`).
/// A reference that closes a cycle (a clipPath reached again from its own
/// content or `clip-path`) is ignored, as if not specified: SVG 2 calls the
/// cycle an error without saying what renders, and WPT
/// `clip-path-recursion-002` (with Chrome) keeps the element clipped by the
/// rest of the clipPath (`None` here means "no clip").
/// A clipPath's own `clip-path` chain (`a` clipped by `b` clipped by
/// `c` ...) is followed in a loop, not by recursion, so a chain of any
/// length paints at a fixed stack depth (Chrome 155 applies a 400-deep
/// chain; `agent-tools/svgr1/chrome/chain400`).
#[allow(clippy::too_many_arguments)]
fn clip_path_coverage<'a>(
    clip_node: &'a SvgNode,
    node: &SvgNode,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) -> Option<Mask> {
    let pushed = stack.len();
    let mut result: Option<Mask> = None;
    let mut current = clip_node;
    loop {
        let key = current.attr("id").unwrap_or_default();
        if stack.iter().any(|seen| seen == key) {
            break;
        }
        stack.push(key.to_string());
        let Some((mask, own)) = single_clip_path_coverage(current, node, state, width, height, transform, ids,
            styles, ancestors, stack) else { break };
        result = Some(match result {
            None => mask,
            Some(mut chained) => {
                for (value, next) in chained.data_mut().iter_mut().zip(mask.data()) {
                    *value = (*value).min(*next);
                }
                chained
            }
        });
        let Some(own) = own else { break };
        match parse_url_id(&own) {
            Some(id) => match ids.get(id).copied().filter(|next| matches!(next.kind, SvgElementKind::ClipPath)) {
                Some(next) => current = next,
                None => break,
            },
            None => {
                // A basic shape (the outermost `<svg>` is clipped by the
                // display list instead).
                if !ancestors.is_empty()
                    && let Some(shape) = css_shape_clip_mask(node, state, &own, width, height, transform, styles,
                        ancestors, None)
                    && let Some(chained) = result.as_mut()
                {
                    for (value, next) in chained.data_mut().iter_mut().zip(shape.data()) {
                        *value = (*value).min(*next);
                    }
                }
                break;
            }
        }
    }
    stack.truncate(pushed);
    result
}

/// One clipPath's children coverage and its own `clip-path` value, for
/// [`clip_path_coverage`]. The paint states live on the heap
/// ([`boxed_clip_state`]) so the frames of nested child references stay small.
#[allow(clippy::too_many_arguments)]
fn single_clip_path_coverage<'a>(
    clip_node: &'a SvgNode,
    node: &SvgNode,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) -> Option<(Mask, Option<String>)> {
    let units_transform = if clip_node
        .attr("clipPathUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        let mut chain: Vec<&SvgNode> = ancestors.clone();
        let bounds = svg_object_bbox(node, state, styles, &mut chain, 0)?;
        transform
            .pre_translate(bounds.left(), bounds.top())
            .pre_scale(bounds.width(), bounds.height())
    } else {
        transform
    };
    let mut mask = Mask::new(width, height)?;
    // In inline SVG the clipPath and its children are projected DOM
    // elements: their document-cascade `transform` (with origin and box)
    // overrides the attribute, as for painted elements.
    let clip_dom = state.dom_root.is_some()
        .then(|| resource_definition_state(clip_node, state, styles, ancestors).2).flatten();
    let clip_state = boxed_clip_state(clip_node, state, true, styles, ancestors, clip_dom);
    let children = clip_children(clip_node, &clip_state, clip_dom, units_transform, styles, ancestors);
    add_clip_children(&mut mask, clip_node, &children, Transform::identity(), ids, styles, ancestors, stack);
    Some((mask, clip_state.clip_path.clone()))
}

/// One displayed `<clipPath>` child, with its paint state and its transform
/// into the clip's coordinates (the units transform, then the clipPath's own
/// transform, then the child's; the document cascade's `transform` wins over
/// the attribute in inline SVG).
struct ClipChild<'a, 'f> {
    node: &'a SvgNode,
    state: Box<PaintState<'f>>,
    transform: Transform,
    dom: Option<&'f WebCore>,
}

/// The children of `clip_node` (whose state is `clip_state`), shared by the
/// native SVG clip (`single_clip_path_coverage`) and a CSS box's `url()`
/// clip (`rasterize_css_clip_path`), so both read the same geometry.
#[inline(never)]
fn clip_children<'a, 'f>(
    clip_node: &'a SvgNode,
    clip_state: &PaintState<'f>,
    clip_dom: Option<&'f WebCore>,
    units_transform: Transform,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
) -> Vec<ClipChild<'a, 'f>> {
    let clip_transform = svg_local_transform_with_bbox(clip_node, clip_state, styles, ancestors, None, clip_dom)
        .map(|local| units_transform.pre_concat(local))
        .unwrap_or(units_transform);
    ancestors.push(clip_node);
    let mut children = Vec::new();
    for (index, child) in clip_node.children.iter().enumerate() {
        let child_dom = clip_dom.and_then(|dom| svg_dom_child(dom, index));
        let child_state = boxed_clip_state(child, clip_state, false, styles, ancestors, child_dom);
        if !child_state.displayed || !child_state.visible {
            continue;
        }
        let transform = svg_local_transform_with_bbox(child, &child_state, styles, ancestors, None, child_dom)
            .map(|local| clip_transform.pre_concat(local))
            .unwrap_or(clip_transform);
        children.push(ClipChild { node: child, state: child_state, transform, dom: child_dom });
    }
    ancestors.pop();
    children
}

/// Adds `children` of `clip_node` to `mask` (a union) through `raster`, the
/// clip coordinates to mask pixels: shapes with their `clip-rule`, `<text>`
/// glyph coverage, `<use>` references, each clipped by its own `clip-path`.
#[allow(clippy::too_many_arguments)]
fn add_clip_children<'a>(
    mask: &mut Mask,
    clip_node: &'a SvgNode,
    children: &[ClipChild<'a, '_>],
    raster: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) {
    ancestors.push(clip_node);
    for child in children {
        let transform = raster.pre_concat(child.transform);
        if matches!(child.node.kind, SvgElementKind::Use) {
            add_clip_use(mask, child.node, &child.state, transform, ids, styles, ancestors, stack);
        } else {
            add_clip_element(mask, child.node, &child.state, transform, child.dom, ids, styles, ancestors, stack);
        }
    }
    ancestors.pop();
}

/// `state_for_node(child, state.clone(), ..)` on the heap, built in its own
/// frame (recursive callers keep a pointer, not a `PaintState`).
#[inline(never)]
fn boxed_child_state<'f>(
    child: &SvgNode,
    state: &PaintState<'f>,
    styles: &[CssRule],
    ancestors: &[&SvgNode],
    dom: Option<&WebCore>,
) -> Box<PaintState<'f>> {
    Box::new(state_for_node(child, state.clone(), styles, ancestors, dom))
}

/// `state_for_node` into a box, built in its own frame so the caller's
/// frame holds a pointer, not a `PaintState`.
#[inline(never)]
fn boxed_clip_state<'f>(
    node: &SvgNode,
    inherited: &PaintState<'f>,
    clip_content: bool,
    styles: &[CssRule],
    ancestors: &[&SvgNode],
    dom: Option<&'f WebCore>,
) -> Box<PaintState<'f>> {
    let mut inherited = inherited.clone();
    inherited.clip_content |= clip_content;
    Box::new(state_for_node(node, inherited, styles, ancestors, dom))
}

/// Adds one `<clipPath>` child's raw geometry to `into` (a union): a
/// shape's path filled with its `clip-rule`, or `<text>` glyph coverage,
/// clipped by the child's own `clip-path`. Other elements add nothing.
#[allow(clippy::too_many_arguments)]
fn add_clip_element<'a>(
    into: &mut Mask,
    element: &'a SvgNode,
    state: &PaintState,
    transform: Transform,
    dom: Option<&WebCore>,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) {
    let (width, height) = (into.width(), into.height());
    let own_clip = state.clip_path.as_deref();
    let mut coverage = match element.kind {
        SvgElementKind::Text => {
            let Some(mut layer) = Pixmap::new(width, height) else { return };
            paint_text(element, &mut layer, state, transform, None, ids, styles, ancestors, dom);
            Mask::from_pixmap(layer.as_ref(), MaskType::Alpha)
        }
        _ => {
            let Some(path) = node_path(element, state) else { return };
            // Without a clip of its own the shape fills straight into the union.
            if own_clip.is_none() {
                into.guarded_fill_path(&path, state.clip_rule, true, transform);
                return;
            }
            let Some(mut coverage) = Mask::new(width, height) else { return };
            coverage.guarded_fill_path(&path, state.clip_rule, true, transform);
            coverage
        }
    };
    if let Some(own) = own_clip
        && let Some(clip) = clip_mask_for_value(own, element, state, width, height, transform, ids, styles,
            ancestors, stack, None)
    {
        for (value, clip_value) in coverage.data_mut().iter_mut().zip(clip.data()) {
            *value = (*value).min(*clip_value);
        }
    }
    union_clip_coverage(into, &coverage);
}

/// A `<use>` inside `<clipPath>` contributes when it directly references a
/// shape or text (css-masking-1 §5.1), at its `x`/`y` offset, clipped by
/// the referenced element's and then the `use`'s own `clip-path`.
#[allow(clippy::too_many_arguments)]
fn add_clip_use<'a>(
    into: &mut Mask,
    use_node: &'a SvgNode,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) {
    let Some(id) = href_id(use_node) else { return };
    let Some(target) = ids.get(id).copied() else { return };
    if !matches!(target.kind, SvgElementKind::Rect | SvgElementKind::Circle | SvgElementKind::Ellipse
        | SvgElementKind::Line | SvgElementKind::Polyline | SvgElementKind::Polygon | SvgElementKind::Path
        | SvgElementKind::Text) {
        return;
    }
    let target_dom = state.dom_root.and_then(|root| svg_dom_node_with_id(root, id));
    let offset = transform.pre_translate(
        attr_length(use_node, "x", LengthAxis::X, state).unwrap_or(0.0),
        attr_length(use_node, "y", LengthAxis::Y, state).unwrap_or(0.0),
    );
    ancestors.push(use_node);
    let target_state = boxed_clip_state(target, state, false, styles, ancestors, target_dom);
    if target_state.displayed && target_state.visible {
        let target_transform = svg_local_transform_with_bbox(target, &target_state, styles, ancestors, None, target_dom)
            .map(|local| offset.pre_concat(local))
            .unwrap_or(offset);
        match state.clip_path.as_deref() {
            None => add_clip_element(into, target, &target_state, target_transform, target_dom, ids, styles,
                ancestors, stack),
            Some(own) => {
                if let Some(mut coverage) = Mask::new(into.width(), into.height()) {
                    add_clip_element(&mut coverage, target, &target_state, target_transform, target_dom, ids,
                        styles, ancestors, stack);
                    ancestors.pop();
                    if let Some(clip) = clip_mask_for_value(own, use_node, state, into.width(), into.height(),
                        transform, ids, styles, ancestors, stack, None)
                    {
                        for (value, clip_value) in coverage.data_mut().iter_mut().zip(clip.data()) {
                            *value = (*value).min(*clip_value);
                        }
                    }
                    union_clip_coverage(into, &coverage);
                    return;
                }
            }
        }
    }
    ancestors.pop();
}

/// `into ∪ coverage` as source-over coverage (a + b − ab).
fn union_clip_coverage(into: &mut Mask, coverage: &Mask) {
    for (value, other) in into.data_mut().iter_mut().zip(coverage.data()) {
        let (a, b) = (u32::from(*value), u32::from(*other));
        *value = (a + b - (a * b + 127) / 255).min(255) as u8;
    }
}

/// css-masking-1 §5.1: a `<basic-shape>` / geometry-box `clip-path` on an
/// SVG element. Without a CSS layout box, `content-box`/`padding-box` mean
/// `fill-box` and `border-box`/`margin-box` (the default) `stroke-box`;
/// `view-box` is the nearest viewport. Matches Chrome 154 (`$S/paint4/svgcp.html`).
fn css_shape_clip_mask<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    value: &str,
    width: u32,
    height: u32,
    transform: Transform,
    styles: &[CssRule],
    ancestors: &[&'b SvgNode],
    parent: Option<&Mask>,
) -> Option<Mask> {
    let (path, rule) = css_shape_clip_outline(node, state, value, styles, ancestors)?;
    let mut mask = Mask::new(width, height)?;
    mask.guarded_fill_path(&path, rule, true, transform);
    if let Some(parent) = parent {
        for (value, parent_value) in mask.data_mut().iter_mut().zip(parent.data()) {
            *value = (*value).min(*parent_value);
        }
    }
    Some(mask)
}

/// A CSS basic clip shape in the same SVG user space used by the painter.
fn css_shape_clip_outline<'b>(
    node: &'b SvgNode, state: &PaintState, value: &str, styles: &[CssRule],
    ancestors: &[&'b SvgNode],
) -> Option<(Path, FillRule)> {
    use crate::types::ClipPathKind;
    let mut style = crate::types::ComputedStyle::default();
    if !crate::css::property_defs::apply_clip_path_shape(&mut style, value) { return None; }
    let clip = &style.effects.clip_path;
    if clip.kind == ClipPathKind::None { return None; }
    let keyword = crate::css::property_defs::split_top_level_whitespace(value.trim()).into_iter()
        .map(str::to_ascii_lowercase)
        .find(|token| token.ends_with("-box"));
    let reference = match keyword.as_deref() {
        Some("view-box") => tiny_skia::Rect::from_xywh(0.0, 0.0, state.viewport_width, state.viewport_height)?,
        other => {
            let mut chain = ancestors.to_vec();
            if matches!(other, Some("fill-box" | "content-box" | "padding-box")) {
                svg_object_bbox(node, state, styles, &mut chain, 0)?
            } else {
                svg_stroke_bbox(node, state, styles, &mut chain)?
            }
        }
    };
    let rect = crate::types::Rect::new(reference.x(), reference.y(), reference.width(), reference.height());
    let (font, root) = (state.font_size, state.root_font_size);
    let mut rule = FillRule::Winding;
    let path = match clip.kind {
        ClipPathKind::Box => {
            let mut builder = PathBuilder::new();
            builder.push_rect(reference);
            builder.finish()?
        }
        ClipPathKind::Inset => {
            let inset = clip.inset_rect(rect, font, root);
            let (radii_x, radii_y) = clip.inset_round_radii(&style, inset, rect, font, root);
            crate::renderer::display_list_replay::rounded_rect_path_corners_xy(
                inset.x, inset.y, inset.w, inset.h, radii_x, radii_y)?
        }
        ClipPathKind::Circle | ClipPathKind::Ellipse => {
            let oval = if clip.kind == ClipPathKind::Circle { clip.circle_rect(rect, font, root) }
                else { clip.ellipse_rect(rect, font, root) };
            let oval = tiny_skia::Rect::from_xywh(oval.x, oval.y, oval.w, oval.h)?;
            // CSS radial clips use the same coverage outline on SVG and CSS boxes.
            crate::renderer::display_list_replay::rounded_rect_path_corners_xy(
                oval.x(), oval.y(), oval.width(), oval.height(),
                [oval.width() * 0.5; 4], [oval.height() * 0.5; 4],
            )?
        }
        ClipPathKind::Polygon => {
            if clip.polygon_even_odd { rule = FillRule::EvenOdd; }
            let points = clip.polygon_outline(rect, font, root);
            let mut builder = PathBuilder::new();
            for (index, (x, y)) in points.into_iter().enumerate() {
                if index == 0 { builder.move_to(x, y); } else { builder.line_to(x, y); }
            }
            builder.close();
            builder.finish()?
        }
        ClipPathKind::Path => {
            let (path, fill_rule) = style.rare.as_ref()?.clip_path_data.clone()?;
            rule = fill_rule;
            (*path).clone().transform(Transform::from_translate(rect.x, rect.y))?
        }
        ClipPathKind::None => return None,
    };
    Some((path, rule))
}

fn apply_css_transform_declaration(state: &mut PaintState, name: &str, value: &str) {
    let value = resolve_var_references(value, &state.custom_props);
    let style = Arc::make_mut(state.css_transform.get_or_insert_with(Default::default));
    crate::css::apply_property(style, name, &value);
    if name == "transform" && crate::css::parse_css_transform_checked(&value).is_some() {
        state.css_transform_declared = true;
    }
}

/// An SVG element's local transform (css-transforms-1 §transform-rendering,
/// css-transforms-2 §ctm): `translate` · `rotate` · `scale` · (CSS `transform`,
/// else the `transform` presentation attribute), applied about
/// `transform-origin` in the `transform-box` reference box. SVG elements have
/// no CSS layout box, so `content-box` means `fill-box`, `border-box` means
/// `stroke-box`, and `view-box` (initial) is the nearest viewport at the user
/// space origin; the origin's initial value is `0 0`. Matches Chrome 154
/// (`$S/svgtf/a.html`). The outermost `<svg>` keeps its attribute-only transform.
fn svg_local_transform<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &[&'b SvgNode],
) -> Option<Transform> {
    svg_local_transform_with_bbox(node, state, styles, ancestors, None, None)
}

/// [`svg_local_transform`] with the node's already computed bounding box
/// (`(is_stroke_box, box)`), so a container's bbox union does not walk each
/// child's subtree again for a `fill-box`/`stroke-box` child.
fn svg_local_transform_with_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &[&'b SvgNode],
    known: Option<(bool, tiny_skia::Rect)>,
    dom: Option<&WebCore>,
) -> Option<Transform> {
    let attribute = node.attr_ascii_case_insensitive("transform").and_then(parse_transform_list);
    // The outermost `<svg>` is a CSS box whose `transform` the display list
    // applies; a nested one takes CSS transforms like any SVG element
    // (SVG 2 §8.5; Chrome; WPT svg/struct `inner-svg-css-transform`).
    if matches!(node.kind, SvgElementKind::Svg) && ancestors.is_empty() { return attribute; }
    // `transform-origin` is a presentation attribute (css-transforms-1
    // §transform-origin-property); like other SVG attributes it accepts
    // unitless user-space lengths. Author CSS takes precedence.
    let attribute_origin = node.attr_ascii_case_insensitive("transform-origin")
        .and_then(svg_transform_origin_attribute);
    let initial;
    let style = match state.css_transform.as_deref() {
        Some(style) => style,
        None if attribute.is_some() && attribute_origin.is_some() => {
            initial = crate::types::ComputedStyle::default();
            &initial
        }
        None => return attribute,
    };
    let reference = match style.effects.transform_box.as_str() {
        keyword @ ("fill-box" | "content-box" | "stroke-box" | "border-box") => {
            // A container's stroke box is the union of its children's
            // stroke boxes, not its fill box grown by its own stroke.
            let mut chain = ancestors.to_vec();
            let stroke = matches!(keyword, "stroke-box" | "border-box");
            let bounds = match known {
                Some((known_stroke, bounds)) if known_stroke == stroke => Some(bounds),
                _ => svg_bbox(node, state, styles, &mut chain, 0,
                    if stroke { BBoxKind::Stroke } else { BBoxKind::Fill }, dom),
            };
            bounds.map_or(crate::types::Rect::new(0.0, 0.0, 0.0, 0.0),
                |bounds| crate::types::Rect::new(bounds.x(), bounds.y(), bounds.width(), bounds.height()))
        }
        _ => crate::types::Rect::new(0.0, 0.0, state.viewport_width, state.viewport_height),
    };
    let (viewport_w, viewport_h) = state.page_viewport.unwrap_or((state.viewport_width, state.viewport_height));
    let ctx = crate::types::TransformCtx {
        font_px: state.font_size,
        root_font_px: state.root_font_size,
        viewport_w,
        viewport_h,
    };
    Some(svg_css_local_matrix(style, (!state.css_transform_declared).then_some(attribute).flatten(),
        attribute_origin.as_ref(), reference, &ctx))
}

/// The SVG `transform-origin` presentation attribute: unitless lengths are
/// user units.
pub(crate) fn svg_transform_origin_attribute(value: &str) -> Option<crate::types::TransformOrigin> {
    let value = value.split_ascii_whitespace().map(|token|
        if token.parse::<f32>().is_ok_and(|n| n != 0.0) { format!("{token}px") } else { token.to_string() })
        .collect::<Vec<_>>().join(" ");
    crate::css::transform_parse::parse_transform_origin_checked(&value)
}

/// An SVG element's local matrix from its CSS transform properties about
/// its `transform-origin` in `reference` (its `transform-box`):
/// translate · rotate · scale · (CSS `transform`, else `attribute`). Shared
/// by painting and CSSOM geometry (`Document::svg_own_transform`).
pub(crate) fn svg_css_local_matrix(
    style: &crate::types::ComputedStyle,
    attribute: Option<Transform>,
    attribute_origin: Option<&crate::types::TransformOrigin>,
    reference: crate::types::Rect,
    ctx: &crate::types::TransformCtx,
) -> Transform {
    let [a, b, c, d, e, f] = crate::renderer::display_list_builder::compute_transform_matrix_raw(
        style, reference.w, reference.h, ctx);
    let mut matrix = Transform::from_row(a, b, c, d, e, f);
    if let Some(attribute) = attribute { matrix = matrix.pre_concat(attribute); }
    let (ox, oy) = match style.rare().transform_origin.as_deref().or(attribute_origin) {
        Some(origin) => (
            reference.x + origin.x.resolve_vp(ctx.font_px, reference.w, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h),
            reference.y + origin.y.resolve_vp(ctx.font_px, reference.h, ctx.root_font_px, ctx.viewport_w, ctx.viewport_h),
        ),
        None => (reference.x, reference.y),
    };
    Transform::from_translate(ox, oy).pre_concat(matrix).pre_translate(-ox, -oy)
}

/// The object bounding box (fill-box) in `node`'s user space: a shape's
/// geometry, or the union of a container's rendered children.
fn svg_object_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
    depth: usize,
) -> Option<tiny_skia::Rect> {
    svg_bbox(node, state, styles, ancestors, depth, BBoxKind::Fill, None)
}

/// The stroke bounding box (stroke-box) in `node`'s user space: a stroked
/// shape's geometry grown by half its stroke width, or the union of a
/// container's children's stroke boxes (css-masking-1 §stroke-box).
fn svg_stroke_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
) -> Option<tiny_skia::Rect> {
    svg_bbox(node, state, styles, ancestors, 0, BBoxKind::Stroke, None)
}

/// A fill (`stroke == false`) or stroke bounding box. `dom` is `node`'s
/// projected DOM element in inline SVG, so children take the document
/// cascade (their CSS `transform`, `vector-effect`, stroke) as when painted.
/// `svg_bbox` of a shape, image, foreign object or text; `None` when
/// `node` is none of those (or has no box). Out of line, so the container
/// recursion's frame stays small.
/// Which box `svg_bbox` measures: the object bounding box (fill-box), the
/// stroke bounding box (stroke-box: stroked shapes grown by half their
/// stroke width), or the ink bound a raster must hold (the stroke box with
/// miter joins and square caps reaching past half the width).
#[derive(Clone, Copy)]
enum BBoxKind<'a> {
    Fill,
    Stroke,
    Ink,
    Query { fill: bool, stroke: bool, svg: &'a SvgDocument, projected: bool },
}

impl<'a> BBoxKind<'a> {
    fn query(stroke: bool, svg: &'a SvgDocument) -> Self {
        Self::Query { fill: true, stroke, svg, projected: true }
    }

    fn for_instance(self) -> Self {
        match self {
            Self::Query { fill, stroke, svg, .. } => Self::Query { fill, stroke, svg, projected: false },
            kind => kind,
        }
    }

    fn includes_fill(self) -> bool {
        !matches!(self, Self::Query { fill: false, .. })
    }

    fn includes_stroke(self) -> bool {
        matches!(self, Self::Stroke | Self::Ink | Self::Query { stroke: true, .. })
    }

    fn exact_stroke(self) -> bool {
        matches!(self, Self::Stroke | Self::Query { stroke: true, .. })
    }
}

/// How far a stroke's joins and caps can reach from the path, in half
/// stroke widths (SVG 2 §13.5.5 miter: a join of interior angle θ reaches
/// 1/sin(θ/2) while that is within `stroke-miterlimit`; `miter-clip`
/// clips at the limit; a square cap's corner reaches √2). An analytic
/// bound over the path's vertices, with no stroke outline built: 1 for
/// round and bevel joins with butt or round caps.
fn stroke_join_reach(path: &tiny_skia::Path, join: LineJoin, cap: LineCap, miter_limit: f32) -> f32 {
    let mut reach: f32 = if matches!(cap, LineCap::Square) { std::f32::consts::SQRT_2 } else { 1.0 };
    let clip = matches!(join, LineJoin::MiterClip);
    if !matches!(join, LineJoin::Miter | LineJoin::MiterClip) || miter_limit <= 1.0 { return reach; }
    let mut join_at = |incoming: (f32, f32), outgoing: (f32, f32)| {
        let (a, b) = (incoming.0.hypot(incoming.1), outgoing.0.hypot(outgoing.1));
        if !(a > f32::EPSILON && b > f32::EPSILON) { return; }
        // cos θ of the interior angle between the reversed incoming and
        // the outgoing direction; the miter ratio is √(2 / (1 − cos θ)).
        let cos = -(incoming.0 * outgoing.0 + incoming.1 * outgoing.1) / (a * b);
        let ratio = (2.0 / (1.0 - cos).max(f32::EPSILON)).sqrt();
        if ratio <= miter_limit { reach = reach.max(ratio); } else if clip { reach = reach.max(miter_limit); }
    };
    // A segment's direction where it starts and where it ends (a control
    // point on its end point falls back to the next one, then the chord).
    fn ends(from: tiny_skia::Point, enter: tiny_skia::Point, leave: tiny_skia::Point, to: tiny_skia::Point)
        -> Option<((f32, f32), (f32, f32))>
    {
        let dir = |p: tiny_skia::Point, q: tiny_skia::Point| (q.x - p.x, q.y - p.y);
        let nonzero = |d: &(f32, f32)| d.0 != 0.0 || d.1 != 0.0;
        let out = [dir(from, enter), dir(from, leave), dir(from, to)].into_iter().find(nonzero)?;
        let end = [dir(leave, to), dir(enter, to), dir(from, to)].into_iter().find(nonzero)?;
        Some((out, end))
    }
    let (mut current, mut start) = (tiny_skia::Point::zero(), tiny_skia::Point::zero());
    let (mut last_dir, mut first_dir): (Option<(f32, f32)>, Option<(f32, f32)>) = (None, None);
    for segment in path.segments() {
        let (enter, leave, to) = match segment {
            tiny_skia::PathSegment::MoveTo(p) => {
                (current, start, last_dir, first_dir) = (p, p, None, None);
                continue;
            }
            tiny_skia::PathSegment::LineTo(p) => (p, p, p),
            tiny_skia::PathSegment::QuadTo(c, p) => (c, c, p),
            tiny_skia::PathSegment::CubicTo(c1, c2, p) => (c1, c2, p),
            tiny_skia::PathSegment::Close => {
                if current != start && let Some((out, end)) = ends(current, start, start, start) {
                    if let Some(incoming) = last_dir { join_at(incoming, out); }
                    last_dir = Some(end);
                }
                if let (Some(incoming), Some(first)) = (last_dir, first_dir) { join_at(incoming, first); }
                (current, last_dir, first_dir) = (start, None, None);
                continue;
            }
        };
        if let Some((out, end)) = ends(current, enter, leave, to) {
            if let Some(incoming) = last_dir { join_at(incoming, out); }
            if first_dir.is_none() { first_dir = Some(out); }
            last_dir = Some(end);
        }
        current = to;
    }
    reach
}

#[inline(never)]
fn svg_leaf_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
    kind: BBoxKind<'b>,
    dom: Option<&WebCore>,
) -> Option<tiny_skia::Rect> {
    let fill = kind.includes_fill();
    let stroke = kind.includes_stroke();
    if let BBoxKind::Query { projected: true, .. } = kind
        && !state.use_instance && !state.instance_styled
        && let Some(geometry) = state.dom_root.and_then(|root| root.svg_document.as_deref())
            .and_then(|svg| svg.projected_text_geometry.as_deref())
            .and_then(|geometry| dom.and_then(|node| geometry.get(&node.node_id)))
        && let Some(cells) = geometry.cells
    {
        let outline = stroke.then_some(geometry.stroke.flatten()).flatten();
        return match (fill.then_some(cells).flatten(), outline) {
            (Some(cells), Some(outline)) => cells.join(&outline),
            (cells, outline) => cells.or(outline),
        };
    }
    if let Some(path) = node_path(node, state) {
        let bounds = path.bounds();
        // A non-scaling stroke has no stroke box of its own: its used
        // stroke-box is the fill box (css-transforms-1 §transform-box,
        // csswg-drafts#9640; WPT `svgbox-stroke-box-003..005`).
        if stroke && state.stroke.is_some() && state.stroke_width > 0.0 && !state.non_scaling_stroke {
            if matches!(kind, BBoxKind::Query { .. }) {
                let stroke = Stroke { width: state.stroke_width, line_cap: state.stroke_linecap,
                    line_join: state.stroke_linejoin, miter_limit: state.stroke_miterlimit, dash: None };
                let outline = path.stroke(&stroke, 1.0).and_then(|outline| outline.compute_tight_bounds());
                return match (fill.then_some(bounds), outline) {
                    (Some(fill), Some(outline)) => tiny_skia::Rect::from_ltrb(
                        fill.left().min(outline.left()), fill.top().min(outline.top()),
                        fill.right().max(outline.right()), fill.bottom().max(outline.bottom())),
                    (fill, outline) => fill.or(outline),
                };
            }
            let half = state.stroke_width / 2.0;
            // The ink bound (SVG 2 §8.10, the stroke shape): miter joins
            // and square caps reach past half the width (WPT css-borders
            // `border-shape-polygon-miter-limit-ref`: a 20px stroke with
            // `stroke-miterlimit: 1000` mitres ~40 units out).
            let half = if matches!(kind, BBoxKind::Ink) {
                half * stroke_join_reach(&path, state.stroke_linejoin, state.stroke_linecap, state.stroke_miterlimit)
            } else { half };
            // SVG 2 §8.10: the stroke bounding box is the stroke shape's,
            // so butt caps stop at the end points while miters and square
            // caps reach further (Chrome 158 agrees: a 90° miter polyline
            // 100 wide with a 20 stroke has a 114.14 stroke box). Round
            // joins with round caps reach exactly half the width.
            if kind.exact_stroke()
                && !(state.stroke_linejoin == LineJoin::Round && state.stroke_linecap == LineCap::Round)
            {
                let stroke = Stroke { width: state.stroke_width, line_cap: state.stroke_linecap,
                    line_join: state.stroke_linejoin, miter_limit: state.stroke_miterlimit, dash: None };
                if let Some(outline) = path.stroke(&stroke, 1.0).and_then(|outline| outline.compute_tight_bounds()) {
                    return tiny_skia::Rect::from_ltrb(outline.left().min(bounds.left()), outline.top().min(bounds.top()),
                        outline.right().max(bounds.right()), outline.bottom().max(bounds.bottom()));
                }
            }
            return tiny_skia::Rect::from_ltrb(bounds.left() - half, bounds.top() - half,
                bounds.right() + half, bounds.bottom() + half);
        }
        return fill.then_some(bounds);
    }
    // The path builder needs a drawing verb. A zero-length relative line
    // lets the parser report a move-only path's current position as a box.
    if matches!(kind, BBoxKind::Query { fill: true, .. }) && node.kind == SvgElementKind::Path
        && let Some(data) = path_data(node, state)
        && let Some(probe) = parse_path_data(&format!("{data} l0 0"))
        && probe.bounds().width() == 0.0 && probe.bounds().height() == 0.0
    {
        return Some(probe.bounds());
    }
    if node.kind == SvgElementKind::Image {
        let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
        let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
        let (width, height) = svg_image_query_size(node, state);
        return tiny_skia::Rect::from_xywh(x, y, width, height);
    }
    if node.kind == SvgElementKind::ForeignObject {
        let length = |name, axis| attr_length(node, name, axis, state).unwrap_or(0.0);
        return tiny_skia::Rect::from_xywh(length("x", LengthAxis::X), length("y", LengthAxis::Y),
            length("width", LengthAxis::X), length("height", LengthAxis::Y));
    }
    // A `<text>`'s object bounding box is its glyph cells, which layout
    // records on the projected element (the box `getBoundingClientRect`
    // reports): anchored advance by font ascent + descent.
    if matches!(node.kind, SvgElementKind::Text)
        && let Some(text) = dom.and_then(|dom| dom.layout.svg_text_box()) {
        let half = if stroke && state.stroke.is_some() && state.stroke_width > 0.0 && !state.non_scaling_stroke {
            state.stroke_width / 2.0 } else { 0.0 };
        if !fill && half == 0.0 { return None; }
        return tiny_skia::Rect::from_xywh(text.x - half, text.y - half, text.w + 2.0 * half, text.h + 2.0 * half);
    }
    // Standalone SVG (no projected element), or a `<use>` instance (its
    // clones are styled, not laid out, and its font may differ from the
    // original's): the same glyph-cell box from the text's own shaping, in
    // the instance's style, and its font's ascent/descent.
    if matches!(node.kind, SvgElementKind::Text) && (dom.is_none() || state.instance_styled) && state.font_size > 0.0 {
        let mut default_system;
        let mut borrowed_system;
        let (font_system, swash_cache) = if let Some(system) = &state.text_system {
            borrowed_system = system.try_borrow_mut().ok()?;
            let system = &mut *borrowed_system;
            (&mut *system.fonts, &mut system.swash)
        } else {
            default_system = SvgTextSystem::take();
            let (fonts, swash) = default_system.0.as_mut()?;
            (fonts, swash)
        };
        let mut scratch = Pixmap::new(1, 1)?;
        let normalized = text_whitespace::Text::new(node, state, styles, ancestors, None);
        let width = measure_normalized_text_tree_advance(node, &normalized, &mut scratch, state, styles,
            ancestors, font_system, swash_cache, None);
        let (ascent, descent, _) = crate::layout::inline_layout::font_metrics_for_attrs(Some(font_system),
            &state.font_family, state.font_size, state.font_request.weight, state.font_request.style,
            cosmic_text::Stretch::Normal);
        let shift = match svg_physical_anchor(state) {
            TextAlign::Center => width / 2.0,
            TextAlign::End | TextAlign::Right => width,
            _ => 0.0,
        };
        let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
        let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
        let half = if stroke && state.stroke.is_some() && state.stroke_width > 0.0 && !state.non_scaling_stroke {
            state.stroke_width / 2.0 } else { 0.0 };
        if !fill && half == 0.0 { return None; }
        let (x, y, w, h) = match vertical_text_turn(node, None) {
            Some(degrees) => turned_text_line_box(x, y, shift, width.max(0.0), ascent + descent, degrees),
            None => (x - shift, y - ascent, width.max(0.0), ascent + descent),
        };
        return tiny_skia::Rect::from_xywh(x - half, y - half, w + 2.0 * half, h + 2.0 * half);
    }
    None
}

fn svg_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
    depth: usize,
    kind: BBoxKind<'b>,
    dom: Option<&WebCore>,
) -> Option<tiny_skia::Rect> {
    if let Some(bounds) = svg_leaf_bbox(node, state, styles, ancestors, kind, dom) {
        return Some(bounds);
    }
    // Containers nest to the depth every pass shares.
    if depth >= crate::layout::stack_guard::max_tree_depth()
        || !crate::layout::stack_guard::debug_stack_has_room() {
        return None;
    }
    if node.kind == SvgElementKind::Use {
        return use_instance_bbox(node, state, styles, ancestors, depth, kind);
    }
    if !matches!(node.kind, SvgElementKind::Group | SvgElementKind::Anchor | SvgElementKind::Svg) {
        return None;
    }
    svg_children_bbox(node, state, styles, ancestors, depth, kind, dom)
}

/// The union of `node`'s displayed children's boxes, each through its own
/// transform, in `node`'s user space.
fn svg_children_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
    depth: usize,
    kind: BBoxKind<'b>,
    dom: Option<&WebCore>,
) -> Option<tiny_skia::Rect> {
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    ancestors.push(node);
    for (index, child) in node.children.iter().enumerate() {
        let child_dom = dom.and_then(|dom| svg_dom_child(dom, index));
        let child_state = boxed_child_state(child, state, styles, ancestors, child_dom);
        if !child_state.displayed { continue; }
        let Some(child_bounds) = svg_bbox(child, &child_state, styles, ancestors, depth + 1, kind, child_dom)
        else { continue };
        // Children's CSS transforms count, as they do when painted. (An ink
        // bound is not a box `transform-box` names.)
        let local = svg_local_transform_with_bbox(child, &child_state, styles, ancestors,
            matches!(kind, BBoxKind::Fill | BBoxKind::Stroke).then_some((kind.exact_stroke(), child_bounds)), child_dom)
            .unwrap_or_default();
        for (x, y) in [(child_bounds.left(), child_bounds.top()), (child_bounds.right(), child_bounds.top()),
            (child_bounds.left(), child_bounds.bottom()), (child_bounds.right(), child_bounds.bottom())] {
            let mut point = [tiny_skia::Point::from_xy(x, y)];
            local.map_points(&mut point);
            let (px, py) = (point[0].x, point[0].y);
            bounds = Some(match bounds {
                None => (px, py, px, py),
                Some((l, t, r, b)) => (l.min(px), t.min(py), r.max(px), b.max(py)),
            });
        }
    }
    ancestors.pop();
    let (l, t, r, b) = bounds?;
    tiny_skia::Rect::from_ltrb(l, t, r, b)
}

/// SVG 2 §5.10.1: a `<use>`'s box is its instance's, in the `<use>`'s
/// user space (its `x`/`y` included): the referenced element's box through
/// its own transform, or a symbol's (or nested `<svg>`'s) content through
/// its viewBox mapping. The instance is styled as painted: the `<use>`'s
/// shadow tree styles (`svg::instance`) when it has them, as `paint_use`
/// does. A query can also measure an attached external SVG document.
fn use_instance_bbox<'b>(
    node: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
    depth: usize,
    kind: BBoxKind<'b>,
) -> Option<tiny_skia::Rect> {
    let href = node.reference_href()?.trim();
    let kind = kind.for_instance();
    let Some(id) = href.strip_prefix('#') else {
        let BBoxKind::Query { fill, stroke, svg, .. } = kind else { return None; };
        return external_use_instance_bbox(node, href, state, svg, depth, fill, stroke);
    };
    let id = decode_fragment(id);
    let target = bbox_reference_element(ancestors.first().copied()?, &id)?;
    if matches!(target.kind, SvgElementKind::Tspan | SvgElementKind::TextPath)
        || std::ptr::eq(target, node) || ancestors.iter().any(|ancestor| std::ptr::eq(*ancestor, target)) {
        return None;
    }
    let original = state.dom_root.and_then(|root| svg_dom_node_with_id(root, &id));
    let view = state.use_paint.as_ref().and_then(|paint| paint.tree.as_deref())
        .zip(original).and_then(|(tree, original)| crate::svg::instance::instance_view(original, tree));
    let target_dom = view.as_deref().or(original);
    referenced_use_bbox(node, target, state, styles, ancestors, depth, kind, target_dom)
}

fn bbox_reference_element<'a>(root: &'a SvgNode, id: &str) -> Option<&'a SvgNode> {
    let mut search = vec![root];
    while let Some(candidate) = search.pop() {
        if candidate.attr("id") == Some(id) { return Some(candidate); }
        search.extend(candidate.children.iter().rev());
    }
    None
}

#[inline(never)]
fn external_use_instance_bbox(
    node: &SvgNode,
    href: &str,
    state: &PaintState,
    svg: &SvgDocument,
    depth: usize,
    fill: bool,
    stroke: bool,
) -> Option<tiny_skia::Rect> {
    let (source, id) = href.rsplit_once('#').unwrap_or((href, ""));
    let external = svg.external_documents.get(source)?;
    let root = &external.root;
    let decoded = decode_fragment(id);
    let target = if id.is_empty() {
        root
    } else {
        bbox_reference_element(root, id).or_else(|| {
            if decoded == id { None } else { bbox_reference_element(root, &decoded) }
        })?
    };
    if matches!(target.kind, SvgElementKind::Tspan | SvgElementKind::TextPath) { return None; }

    // As in paint_external_use, stylesheet and fragment selectors belong
    // to the referenced document. This subtree has no projected DOM nodes.
    let styles = collect_style_rules(root);
    let mut external_state = Box::new(state.clone());
    external_state.dom_root = None;
    external_state.use_paint = None;
    external_state.target_id = (!id.is_empty()).then(|| Arc::from(target.attr("id").unwrap_or(&decoded)));
    let mut ancestors = vec![root];
    let kind = BBoxKind::Query { fill, stroke, svg: external, projected: false };
    referenced_use_bbox(node, target, &external_state, &styles, &mut ancestors, depth, kind, None)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn referenced_use_bbox<'b>(
    node: &'b SvgNode,
    target: &'b SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'b SvgNode>,
    depth: usize,
    kind: BBoxKind<'b>,
    target_dom: Option<&WebCore>,
) -> Option<tiny_skia::Rect> {
    let offset = Transform::from_translate(
        attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0),
        attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0));
    ancestors.push(node);
    let bounds = if matches!(target.kind, SvgElementKind::Symbol | SvgElementKind::Svg) {
        let target_state = boxed_child_state(target, state, styles, ancestors, target_dom);
        let use_w = attr_length(node, "width", LengthAxis::X, state)
            .or_else(|| attr_length(target, "width", LengthAxis::X, state))
            .unwrap_or(state.viewport_width);
        let use_h = attr_length(node, "height", LengthAxis::Y, state)
            .or_else(|| attr_length(target, "height", LengthAxis::Y, state))
            .unwrap_or(state.viewport_height);
        let content = target.attr_ascii_case_insensitive("viewBox")
            .and_then(|value| parse_view_box(Some(value)))
            .filter(|vb| vb.width > 0.0 && vb.height > 0.0 && use_w > 0.0 && use_h > 0.0)
            .map(|vb| view_box_transform(vb, use_w, use_h,
                parse_preserve_aspect_ratio(target.attr_ascii_case_insensitive("preserveAspectRatio"))))
            .unwrap_or_else(Transform::identity);
        let mut symbol_state = target_state;
        symbol_state.viewport_width = use_w;
        symbol_state.viewport_height = use_h;
        symbol_state.displayed.then(|| svg_children_bbox(target, &symbol_state, styles, ancestors, depth + 1,
            kind, target_dom)).flatten().and_then(|bounds| bounds.transform(content))
    } else {
        let target_state = boxed_child_state(target, state, styles, ancestors, target_dom);
        target_state.displayed.then(|| svg_bbox(target, &target_state, styles, ancestors, depth + 1, kind, target_dom))
            .flatten().and_then(|bounds| {
                let local = svg_local_transform_with_bbox(target, &target_state, styles, ancestors,
                    (kind.includes_fill() && !matches!(kind, BBoxKind::Ink))
                        .then_some((kind.exact_stroke(), bounds)), target_dom)
                    .unwrap_or_default();
                bounds.transform(local)
            })
    };
    ancestors.pop();
    bounds?.transform(offset)
}

fn nested_svg_viewport_mask(
    width: u32,
    height: u32,
    transform: Transform,
    x: f32,
    y: f32,
    viewport_w: f32,
    viewport_h: f32,
    parent: Option<&Mask>,
) -> Option<Mask> {
    if viewport_w <= 0.0 || viewport_h <= 0.0 {
        return None;
    }
    let rect = tiny_skia::Rect::from_xywh(x, y, viewport_w, viewport_h)?;
    let mut path = PathBuilder::new();
    path.push_rect(rect);
    let path = path.finish()?;
    let mut mask = Mask::new(width, height)?;
    mask.guarded_fill_path(&path, FillRule::Winding, true, transform);
    if let Some(parent) = parent {
        for (value, parent_value) in mask.data_mut().iter_mut().zip(parent.data()) {
            *value = (*value).min(*parent_value);
        }
    }
    Some(mask)
}

fn svg_mask_for_node<'a>(
    node: &SvgNode,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    parent: Option<&Mask>,
) -> Option<Mask> {
    let id = state.mask.as_deref().and_then(parse_url_id)?;
    if stack.iter().any(|seen| seen == id) {
        return None;
    }
    let mask_node = ids.get(id).copied()?;
    if !matches!(mask_node.kind, SvgElementKind::Mask) {
        return None;
    }
    // objectBoundingBox units: a container's box is its children's union.
    let mut chain: Vec<&SvgNode> = ancestors.clone();
    let bounds = svg_object_bbox(node, state, styles, &mut chain, 0);
    let (mask_pixmap, mask_type) = paint_mask_definition(mask_node, bounds, state,
        width, height, transform, ids, styles, ancestors, stack)?;
    let mut mask = Mask::from_pixmap(mask_pixmap.as_ref(), mask_type);
    if let Some(region) = mask_region_for_bounds(mask_node, bounds, state, width, height, transform) {
        for (value, region_value) in mask.data_mut().iter_mut().zip(region.data()) {
            *value = (*value).min(*region_value);
        }
    }
    if let Some(parent) = parent {
        for (value, parent_value) in mask.data_mut().iter_mut().zip(parent.data()) {
            *value = (*value).min(*parent_value);
        }
    }
    Some(mask)
}

fn paint_mask_definition<'a>(
    mask_node: &'a SvgNode,
    bounds: Option<tiny_skia::Rect>,
    state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) -> Option<(Pixmap, MaskType)> {
    let mut mask_pixmap = Pixmap::new(width, height)?;
    let (mut mask_state, mut definition_ancestors, mask_dom) =
        resource_definition_state(mask_node, state, styles, ancestors);
    let mask_transform = if mask_node
        .attr("maskContentUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        let bounds = bounds?;
        mask_state.viewport_width = 1.0;
        mask_state.viewport_height = 1.0;
        transform
            .pre_translate(bounds.left(), bounds.top())
            .pre_scale(bounds.width(), bounds.height())
    } else {
        transform
    };
    stack.push(mask_node.attr("id").unwrap_or("").to_string());
    for (index, child) in mask_node.children.iter().enumerate() {
        paint_node_ref(
            child,
            &mut mask_pixmap,
            &mask_state,
            mask_transform,
            ids,
            styles,
            &mut definition_ancestors,
            stack,
            None,
            true,
            mask_dom.and_then(|dom| svg_dom_child(dom, index)),
        );
    }
    stack.pop();
    Some((mask_pixmap, mask_state.mask_type))
}

/// Rasterize a CSS box's SVG mask through the native definition painter.
/// The caller supplies the real reference-box and viewport, never a synthetic SVG.
pub(crate) const MAX_CSS_MASK_RASTER_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct CssMaskRasterContext {
    pub scale: f32,
    pub sample_window: crate::types::Rect,
    pub origin: (f32, f32),
}

pub(crate) fn rasterize_css_mask(
    doc: &SvgDocument,
    fragment: &str,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    size: (f32, f32),
    context: crate::types::TransformCtx,
    raster: CssMaskRasterContext,
    mode: Option<crate::types::SvgMaskType>,
    fonts: Option<&mut cosmic_text::FontSystem>,
) -> Option<(Vec<u8>, u32, u32, crate::types::Rect)> {
    if !raster.scale.is_finite() || raster.scale <= 0.0
        || ![raster.sample_window.x, raster.sample_window.y, raster.sample_window.w,
            raster.sample_window.h, raster.origin.0, raster.origin.1].iter().all(|value| value.is_finite())
        || raster.sample_window.w <= 0.0 || raster.sample_window.h <= 0.0 { return None; }
    let bounds = tiny_skia::Rect::from_xywh(0.0, 0.0, size.0, size.1)?;
    let mut ids = HashMap::new();
    if let Some(document_ids) = document_ids {
        ids.extend(document_ids.iter().map(|(id, node)| (id.clone(), *node)));
    }
    collect_id_nodes(&doc.root, &mut ids);
    collect_external_ids(doc, &mut ids);
    let definition = *ids.get(fragment)?;
    if !matches!(definition.kind, SvgElementKind::Mask) { return None; }
    let styles = collect_style_rules(&doc.root);
    let mut state = PaintState::default();
    state.dom_root = dom_root;
    if dom_root.is_some() {
        state.root_font_size = context.root_font_px;
        state.outer_root_font_size = true;
    }
    state.viewport_width = context.viewport_w;
    state.viewport_height = context.viewport_h;
    state.external_images_allowed = !doc.image_document;
    state.target_id = doc.target_id.clone();
    state.text_lines = Arc::clone(&doc.text_lines);
    state.quirks = doc.quirks;
    let mut images = HashMap::new();
    collect_svg_images(doc, &mut images);
    state.image_resources = Arc::new(images);
    state.text_system = fonts.map(|fonts| Rc::new(RefCell::new(BorrowedSvgText {
        fonts, swash: GlyphRasterCache::new(),
    })));
    if let Some(root) = dom_root {
        state.initial_custom_props = root.style.custom_props.clone();
        state.custom_props = (*root.style.custom_props).clone();
    }
    let (definition_state, _, _) = resource_definition_state(definition, &state, &styles, &[&doc.root]);
    let (region_box, mapping) = mask_region_geometry(definition, Some(bounds), &definition_state,
        Transform::identity())?;
    // Project in f64 before clipping: finite authored bounds can overflow f32
    // after objectBoundingBox scaling, while their visible intersection is small.
    let project = |x: f32, y: f32| (
        f64::from(mapping.sx) * f64::from(x) + f64::from(mapping.kx) * f64::from(y) + f64::from(mapping.tx),
        f64::from(mapping.ky) * f64::from(x) + f64::from(mapping.sy) * f64::from(y) + f64::from(mapping.ty));
    let (region_left, region_top) = project(region_box.left(), region_box.top());
    let (region_right, region_bottom) = project(region_box.right(), region_box.bottom());
    let scale = f64::from(raster.scale);
    let window = raster.sample_window;
    let halo = 1.0 / scale;
    let left = region_left.max(f64::from(window.x) - halo);
    let top = region_top.max(f64::from(window.y) - halo);
    let right = region_right.min(f64::from(window.x) + f64::from(window.w) + halo);
    let bottom = region_bottom.min(f64::from(window.y) + f64::from(window.h) + halo);
    if ![left, top, right, bottom].iter().all(|value| value.is_finite())
        || right <= left || bottom <= top { return None; }
    let ox = f64::from(raster.origin.0);
    let oy = f64::from(raster.origin.1);
    let left_pixel = ((left + ox) * scale).floor();
    let top_pixel = ((top + oy) * scale).floor();
    let width = ((right + ox) * scale).ceil() - left_pixel;
    let height = ((bottom + oy) * scale).ceil() - top_pixel;
    if ![width, height].iter().all(|value| value.is_finite() && *value > 0.0 && *value <= f64::from(u32::MAX)) {
        return None;
    }
    let pixels = (width as u32, height as u32);
    let bytes = u64::from(pixels.0).checked_mul(u64::from(pixels.1))?.checked_mul(4)?;
    if bytes > MAX_CSS_MASK_RASTER_BYTES as u64 { return None; }
    let left = (left_pixel / scale - ox) as f32;
    let top = (top_pixel / scale - oy) as f32;
    let rect = crate::types::Rect::new(left, top, (width / scale) as f32, (height / scale) as f32);
    if ![rect.x, rect.y, rect.w, rect.h].iter().all(|value| value.is_finite()) { return None; }
    let transform = Transform::from_scale(raster.scale, raster.scale).pre_translate(-left, -top);
    let (mut image, preferred) = paint_mask_definition(definition, Some(bounds), &state,
        pixels.0, pixels.1, transform, &ids, &styles, &mut vec![&doc.root], &mut Vec::new())?;
    let clip_left = region_left.max(f64::from(rect.x));
    let clip_top = region_top.max(f64::from(rect.y));
    let clip_right = region_right.min(f64::from(rect.x) + width / scale);
    let clip_bottom = region_bottom.min(f64::from(rect.y) + height / scale);
    let clip = tiny_skia::Rect::from_xywh(
        ((clip_left - f64::from(rect.x)) * scale) as f32,
        ((clip_top - f64::from(rect.y)) * scale) as f32,
        ((clip_right - clip_left) * scale) as f32,
        ((clip_bottom - clip_top) * scale) as f32)?;
    let mut region_path = PathBuilder::new();
    region_path.push_rect(clip);
    let mut region = Mask::new(pixels.0, pixels.1)?;
    region.guarded_fill_path(&region_path.finish()?, FillRule::Winding, true, Transform::identity());
    let luminance = match mode {
        Some(crate::types::SvgMaskType::Alpha) => false,
        Some(crate::types::SvgMaskType::Luminance) => true,
        None => matches!(preferred, MaskType::Luminance),
    };
    for (pixel, coverage) in image.data_mut().chunks_exact_mut(4).zip(region.data()) {
        let value = if luminance {
            (u32::from(pixel[0]) * 2126 + u32::from(pixel[1]) * 7152
                + u32::from(pixel[2]) * 722 + 5000) / 10_000
        } else { u32::from(pixel[3]) };
        let alpha = ((value * u32::from(*coverage) + 127) / 255) as u8;
        pixel.fill(alpha);
    }
    Some((image.take(), pixels.0, pixels.1, rect))
}

/// Filter Effects 1 `filter: <url>` on a CSS box: the referenced `<filter>`
/// with the path of its definition ancestors (each pruned to that path) and the
/// document's `<style>` elements, so the display list can replay it after the
/// document's borrowed tree is gone.
#[derive(Debug)]
struct CssFilterReference {
    root: SvgNode,
    viewport: (f32, f32),
    root_font: f32,
    /// Decoded `feImage` sources of the filter, by `href`; their revision
    /// is part of the content key, so a later decode re-registers.
    images: Vec<(String, super::tree::SvgImageResource)>,
}

static CSS_FILTER_REFERENCES: LazyLock<Mutex<HashMap<u32, (String, Arc<CssFilterReference>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn find_svg_node_path<'a>(root: &'a SvgNode, target: &SvgNode, path: &mut Vec<&'a SvgNode>) -> bool {
    path.push(root);
    if std::ptr::eq(root, target) { return true; }
    for child in &root.children {
        if find_svg_node_path(child, target, path) { return true; }
    }
    path.pop();
    false
}

fn collect_style_nodes(node: &SvgNode, out: &mut Vec<SvgNode>) {
    if matches!(node.kind, SvgElementKind::Style) { out.push(node.clone()); return; }
    for child in &node.children { collect_style_nodes(child, out); }
}

/// Registers `fragment`'s `<filter>` and returns its id: a content key below
/// 2^24, so it travels exactly in a display-list `f32` and equal filters keep
/// equal display lists across rebuilds. `None` when the fragment names no
/// `<filter>` element.
pub(crate) fn register_css_filter_reference(
    doc: &SvgDocument, fragment: &str, context: crate::types::TransformCtx,
) -> Option<u32> {
    let mut ids = HashMap::new();
    collect_id_nodes(&doc.root, &mut ids);
    let filter = *ids.get(fragment)?;
    if !is_svg_filter_node(filter) { return None; }
    let mut path = Vec::new();
    if !find_svg_node_path(&doc.root, filter, &mut path) { return None; }
    let mut node = filter.clone();
    // Chrome computes no style for a `<filter>` under a `display: none`
    // ancestor, so its primitives run in sRGB unless the attribute is
    // written on the path; WPT `backdrop-filter-reference-filter` expects
    // that (Filter Effects 1 says `display` does not apply to `<filter>`, so
    // the initial `linearRGB` would hold). Matched for CSS references only.
    let hidden = path.iter().any(|ancestor| {
        ancestor.attr("display").is_some_and(|value| value.trim().eq_ignore_ascii_case("none"))
            || ancestor.attr("style").is_some_and(|style| style.replace([' ', '\t'], "")
                .to_ascii_lowercase().contains("display:none"))
    });
    if hidden && !path.iter().any(|ancestor| ancestor.attr("color-interpolation-filters").is_some()
        || ancestor.attr("style").is_some_and(|style| style.contains("color-interpolation-filters")))
    {
        node.attributes.push(crate::svg::tree::SvgAttribute { namespace: None,
            name: "color-interpolation-filters".into(), value: "sRGB".into() });
    }
    for ancestor in path.iter().rev().skip(1) {
        node = SvgNode {
            kind: ancestor.kind.clone(),
            attributes: ancestor.attributes.clone(),
            children: vec![node],
            text: String::new(),
            text_runs: Vec::new(),
            animation: None,
        };
    }
    if path.len() > 1 {
        // The path child stays last: replay walks `children.last()` down to the filter.
        let path_child = node.children.pop();
        collect_style_nodes(&doc.root, &mut node.children);
        // Elements an `feImage` names come along, so the copy can render them.
        for primitive in &filter.children {
            if !matches!(primitive.kind, SvgElementKind::FeImage) { continue; }
            let Some(id) = svg_href_value(primitive).and_then(|href| href.trim().strip_prefix('#')) else { continue; };
            if let Some(element) = ids.get(id).copied()
                .filter(|element| !matches!(element.kind, SvgElementKind::Filter)
                    && !find_svg_node_path(element, filter, &mut Vec::new())) {
                node.children.push(element.clone());
            }
        }
        node.children.extend(path_child);
    }
    let mut images: Vec<(String, super::tree::SvgImageResource)> = filter.children.iter()
        .filter(|primitive| matches!(primitive.kind, SvgElementKind::FeImage))
        .filter_map(|primitive| primitive.reference_href())
        .filter_map(|href| doc.external_images.get(href).map(|image| (href.to_string(), image.clone())))
        .collect();
    images.sort_by(|a, b| a.0.cmp(&b.0));
    images.dedup_by(|a, b| a.0 == b.0);
    let reference = CssFilterReference {
        root: node, viewport: (context.viewport_w, context.viewport_h), root_font: context.root_font_px,
        images,
    };
    let key = format!("{reference:?}");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&key, &mut hasher);
    let mut id = (std::hash::Hasher::finish(&hasher) & 0xFF_FFFF) as u32;
    let mut registry = CSS_FILTER_REFERENCES.lock().ok()?;
    // Ids are content keys, so a cleared entry re-registers on the next
    // build; only a list replayed after the clear loses its filter.
    if registry.len() > 4096 { registry.clear(); }
    loop {
        match registry.get(&id) {
            Some((existing, _)) if *existing == key => return Some(id),
            Some(_) => id = (id + 1) & 0xFF_FFFF,
            None => {
                registry.insert(id, (key, Arc::new(reference)));
                return Some(id);
            }
        }
    }
}

/// Runs the registered `<filter>` `id` over `pixmap` (the element's painted
/// layer). `border_box` is the element's border box in the coordinates that
/// `transform` maps to the pixmap: user space has its origin at the border
/// box's top-left corner, and `objectBoundingBox` units span it. Returns
/// false when the filter is no longer registered.
/// `viewport` is the element's own border-box size, which percentages in a
/// `userSpaceOnUse` filter resolve against (WPT
/// `filter-region-html-content-viewport.tentative`, as Chrome does).
pub(crate) fn apply_css_filter_reference(
    pixmap: &mut Pixmap, id: u32, border_box: crate::types::Rect, viewport: Option<(f32, f32)>,
    transform: Transform, source_tainted: bool,
) -> bool {
    let Some(reference) = CSS_FILTER_REFERENCES.lock().ok()
        .and_then(|registry| registry.get(&id).map(|(_, reference)| Arc::clone(reference)))
    else { return false };
    let mut path = Vec::new();
    let mut node = &reference.root;
    loop {
        path.push(node);
        if is_svg_filter_node(node) { break; }
        match node.children.last() { Some(child) => node = child, None => return false }
    }
    let filter = node;
    let styles = collect_style_rules(&reference.root);
    let mut state = PaintState::default();
    // Only a `userSpaceOnUse` region reads the box as its viewport; an
    // `objectBoundingBox` one keeps the page viewport (WPT
    // `filter-region-transformed-child-001`).
    let user_space = filter.attr("filterUnits").is_some_and(|units| units.trim() == "userSpaceOnUse");
    (state.viewport_width, state.viewport_height) =
        viewport.filter(|_| user_space).unwrap_or(reference.viewport);
    state.root_font_size = reference.root_font;
    state.outer_root_font_size = true;
    state.primitive_viewport = viewport.filter(|(width, height)| *width > 0.0 && *height > 0.0);
    if !reference.images.is_empty() {
        let mut images = HashMap::new();
        for primitive in &filter.children {
            if let Some(href) = primitive.reference_href()
                && let Some((_, image)) = reference.images.iter().find(|(source, _)| source == href) {
                images.insert(primitive as *const SvgNode as usize, image.clone());
            }
        }
        state.image_resources = Arc::new(images);
    }
    let attribute = |name: &str, value: f32| crate::svg::tree::SvgAttribute {
        namespace: None, name: name.to_string(), value: value.to_string(),
    };
    let target = SvgNode {
        kind: SvgElementKind::Rect,
        attributes: vec![attribute("x", 0.0), attribute("y", 0.0),
            attribute("width", border_box.w.max(0.0)), attribute("height", border_box.h.max(0.0))],
        children: Vec::new(),
        text: String::new(),
        text_runs: Vec::new(),
        animation: None,
    };
    let transform = transform.pre_translate(border_box.x, border_box.y);
    apply_svg_filter_tainted(pixmap, filter, &target, &state, transform, &styles, &[&reference.root],
        source_tainted);
    true
}

/// css-masking-1 §5.1 `clip-path: <url>` on a CSS box: the referenced
/// `<clipPath>` rasterized as an alpha mask. User space has its origin at the
/// border box's top-left corner; `clipPathUnits="objectBoundingBox"` maps the
/// unit square onto the border box. The raster covers the children's
/// bounds within `raster.sample_window` (all in border-box CSS px) and is
/// pixel-aligned like `rasterize_css_mask`; an empty `<clipPath>` clips
/// everything, so it returns a transparent pixel. `None` means the fragment
/// names no `<clipPath>` (the reference is then ignored).
pub(crate) fn rasterize_css_clip_path(
    doc: &SvgDocument,
    fragment: &str,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    size: (f32, f32),
    context: crate::types::TransformCtx,
    raster: CssMaskRasterContext,
    fonts: Option<&mut cosmic_text::FontSystem>,
) -> Option<(Vec<u8>, u32, u32, crate::types::Rect)> {
    if !raster.scale.is_finite() || raster.scale <= 0.0
        || ![raster.sample_window.x, raster.sample_window.y, raster.sample_window.w,
            raster.sample_window.h, raster.origin.0, raster.origin.1, size.0, size.1]
            .iter().all(|value| value.is_finite()) { return None; }
    let mut ids = HashMap::new();
    if let Some(document_ids) = document_ids {
        ids.extend(document_ids.iter().map(|(id, node)| (id.clone(), *node)));
    }
    collect_id_nodes(&doc.root, &mut ids);
    let clip = *ids.get(fragment)?;
    if !matches!(clip.kind, SvgElementKind::ClipPath) { return None; }
    let styles = collect_style_rules(&doc.root);
    let mut state = PaintState::default();
    // `<text>` in the clipPath shapes with the document's fonts (its
    // `@font-face` and `FontFace` faces), as `rasterize_css_mask` does
    // (WPT css-masking `clip-path-descendant-text-mutated-001`,
    // `clip-path-svg-text-font-loading`).
    state.text_system = fonts.map(|fonts| Rc::new(RefCell::new(BorrowedSvgText {
        fonts, swash: GlyphRasterCache::new(),
    })));
    state.dom_root = dom_root;
    if dom_root.is_some() {
        state.root_font_size = context.root_font_px;
        state.outer_root_font_size = true;
    }
    state.viewport_width = context.viewport_w;
    state.viewport_height = context.viewport_h;
    if let Some(root) = dom_root {
        state.initial_custom_props = root.style.custom_props.clone();
        state.custom_props = (*root.style.custom_props).clone();
    }
    let (mut clip_state, mut ancestors, clip_dom) = resource_definition_state(clip, &state, &styles, &[&doc.root]);
    clip_state.clip_content = true;
    let units = if clip.attr("clipPathUnits").is_some_and(|units| units.trim() == "objectBoundingBox") {
        Transform::from_scale(size.0, size.1)
    } else { Transform::identity() };
    // The same child walk as a native SVG clip (`clip_children`): text,
    // `<use>`, a child's own `clip-path` and the cascaded `transform` of the
    // clipPath and its children count (WPT css-masking
    // `clip-path-descendant-text-mutated-001`, `clip-path-transform-mutated-001`).
    let clip_dom = clip_dom.filter(|_| dom_root.is_some());
    let children = clip_children(clip, &clip_state, clip_dom, units, &styles, &mut ancestors);
    // Shapes bound the raster; text and `<use>` coverage is only known once
    // painted, so with either the raster covers the sample window.
    let mut sized_by_window = false;
    let mut bounds: Option<tiny_skia::Rect> = None;
    for child in &children {
        if matches!(child.node.kind, SvgElementKind::Text | SvgElementKind::Use) {
            sized_by_window = true;
            continue;
        }
        let Some(path) = node_path(child.node, &child.state).and_then(|path| path.transform(child.transform)) else {
            continue;
        };
        let own = path.bounds();
        bounds = Some(bounds.map_or(own, |all| tiny_skia::Rect::from_ltrb(all.left().min(own.left()),
            all.top().min(own.top()), all.right().max(own.right()), all.bottom().max(own.bottom())).unwrap_or(all)));
    }
    if sized_by_window {
        let window = raster.sample_window;
        bounds = tiny_skia::Rect::from_xywh(window.x, window.y, window.w, window.h);
    }
    let transparent = || Some((vec![0; 4], 1, 1, crate::types::Rect::new(0.0, 0.0, 1.0 / raster.scale, 1.0 / raster.scale)));
    let Some(bounds) = bounds else { return transparent() };
    let scale = f64::from(raster.scale);
    let window = raster.sample_window;
    let halo = 1.0 / scale;
    let left = f64::from(bounds.left()).max(f64::from(window.x) - halo);
    let top = f64::from(bounds.top()).max(f64::from(window.y) - halo);
    let right = f64::from(bounds.right()).min(f64::from(window.x) + f64::from(window.w) + halo);
    let bottom = f64::from(bounds.bottom()).min(f64::from(window.y) + f64::from(window.h) + halo);
    if !(right > left && bottom > top) { return transparent(); }
    let (ox, oy) = (f64::from(raster.origin.0), f64::from(raster.origin.1));
    let left_pixel = ((left + ox) * scale).floor();
    let top_pixel = ((top + oy) * scale).floor();
    let width = ((right + ox) * scale).ceil() - left_pixel;
    let height = ((bottom + oy) * scale).ceil() - top_pixel;
    if ![width, height].iter().all(|value| value.is_finite() && *value > 0.0 && *value <= f64::from(u32::MAX)) {
        return None;
    }
    let pixels = (width as u32, height as u32);
    let bytes = u64::from(pixels.0).checked_mul(u64::from(pixels.1))?.checked_mul(4)?;
    if bytes > MAX_CSS_MASK_RASTER_BYTES as u64 { return None; }
    let left = (left_pixel / scale - ox) as f32;
    let top = (top_pixel / scale - oy) as f32;
    let rect = crate::types::Rect::new(left, top, (width / scale) as f32, (height / scale) as f32);
    let transform = Transform::from_scale(raster.scale, raster.scale).pre_translate(-left, -top);
    let mut mask = Mask::new(pixels.0, pixels.1)?;
    add_clip_children(&mut mask, clip, &children, transform, &ids, &styles, &mut ancestors, &mut Vec::new());
    let mut image = Vec::with_capacity(bytes as usize);
    for coverage in mask.data() { image.extend_from_slice(&[*coverage; 4]); }
    Some((image, pixels.0, pixels.1, rect))
}

fn mask_region_for_bounds(
    mask_node: &SvgNode,
    bounds: Option<tiny_skia::Rect>,
    target_state: &PaintState,
    width: u32,
    height: u32,
    transform: Transform,
) -> Option<Mask> {
    let (rect, region_transform) = mask_region_geometry(mask_node, bounds, target_state, transform)?;
    let mut path = PathBuilder::new();
    path.push_rect(rect);
    let path = path.finish()?;
    let mut mask = Mask::new(width, height)?;
    mask.guarded_fill_path(&path, FillRule::Winding, true, region_transform);
    Some(mask)
}

fn mask_region_geometry(
    mask_node: &SvgNode,
    bounds: Option<tiny_skia::Rect>,
    target_state: &PaintState,
    transform: Transform,
) -> Option<(tiny_skia::Rect, Transform)> {
    let uses_object_bbox = !mask_node
        .attr("maskUnits")
        .is_some_and(|value| value == "userSpaceOnUse");
    let (x, y, w, h, region_transform) = if uses_object_bbox {
        let bounds = bounds?;
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return None;
        }
        let mut state = target_state.clone();
        state.viewport_width = 1.0;
        state.viewport_height = 1.0;
        (
            attr_length(mask_node, "x", LengthAxis::X, &state).unwrap_or(-0.1),
            attr_length(mask_node, "y", LengthAxis::Y, &state).unwrap_or(-0.1),
            attr_length(mask_node, "width", LengthAxis::X, &state).unwrap_or(1.2),
            attr_length(mask_node, "height", LengthAxis::Y, &state).unwrap_or(1.2),
            transform
                .pre_translate(bounds.left(), bounds.top())
                .pre_scale(bounds.width(), bounds.height()),
        )
    } else {
        (
            attr_length(mask_node, "x", LengthAxis::X, target_state)
                .unwrap_or(-0.1 * target_state.viewport_width.max(1.0)),
            attr_length(mask_node, "y", LengthAxis::Y, target_state)
                .unwrap_or(-0.1 * target_state.viewport_height.max(1.0)),
            attr_length(mask_node, "width", LengthAxis::X, target_state)
                .unwrap_or(1.2 * target_state.viewport_width.max(1.0)),
            attr_length(mask_node, "height", LengthAxis::Y, target_state)
                .unwrap_or(1.2 * target_state.viewport_height.max(1.0)),
            transform,
        )
    };
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let rect = tiny_skia::Rect::from_xywh(x, y, w, h)?;
    Some((rect, region_transform))
}

fn node_path(node: &SvgNode, state: &PaintState) -> Option<Path> {
    match node.kind {
        SvgElementKind::Rect => rect_path(node, state),
        SvgElementKind::Circle => circle_path(node, state),
        SvgElementKind::Ellipse => ellipse_path(node, state),
        SvgElementKind::Line => line_path(node, state),
        SvgElementKind::Polyline => points_path_from_pairs(&points_list(node, state), false),
        SvgElementKind::Polygon => points_path_from_pairs(&points_list(node, state), true),
        SvgElementKind::Path => path_data(node, state).and_then(parse_path_data),
        _ => None,
    }
}

fn state_for_node<'fonts>(
    node: &SvgNode,
    mut state: PaintState<'fonts>,
    styles: &[CssRule],
    ancestors: &[&SvgNode],
    dom_node: Option<&WebCore>,
) -> PaintState<'fonts> {
    state.unicode_bidi = crate::types::UnicodeBidi::Normal;
    let blend_layer_open = std::mem::take(&mut state.blend_layer_open);
    state.blend_mode = 0;
    state.isolate = false;
    state.inherited_white_space = state.white_space;
    state.inherited_tab_size = state.tab_size.clone();
    state.inherited_font_size = state.font_size;
    state.inherited_font_request = state.font_request;
    state.inherited_font_kerning = state.font_kerning;
    state.inherited_font_explicit_features = state.font_explicit_features.clone();
    state.inherited_image_rendering = state.image_rendering;
    state.inherited_filter_color_space = state.filter_color_space;
    state.inherited_flood_color = state.flood_color.unwrap_or(state.current_color);
    state.inherited_flood_opacity = state.flood_opacity;
    state.inherited_dasharray = state.stroke_dasharray.clone();
    state.inherited_dashoffset = state.stroke_dashoffset.clone();
    state.flood_color = Some(Color::BLACK);
    state.flood_color_current = false;
    state.flood_opacity = 1.0;
    state.inherited_lighting_color = state.lighting_color.unwrap_or(state.current_color);
    state.lighting_color = Some(Color::WHITE);
    state.lighting_color_current = false;
    state.displayed = true;
    // Masks composite the element/group, rather than inheriting onto its children.
    state.mask = None;
    state.clip_path = None;
    state.css_transform = None;
    state.css_transform_declared = false;
    // `vector-effect` is not inherited (SVG 2 §VectorEffects).
    state.non_scaling_stroke = false;
    state.geometry.clear();
    state.geometry_owner = node as *const SvgNode as usize;
    state.inherited_path_length = state.path_length.take();
    state.inherited_mask_type = state.mask_type;
    state.mask_type = MaskType::Luminance;
    if dom_node.is_none() {
        for rule in crate::css::ua_sheet::svg_ua_rules() {
            if rule_matches_svg_node(rule, node, ancestors, state.target_id.as_deref()) {
                apply_declarations(node, &mut state, &rule.declarations, false);
            }
        }
    }
    let mut own_fill = false;
    let mut own_stroke = false;
    // SVG 2 §5.6.2: inside a styled instance, selectors see the shadow
    // tree's own ancestors only.
    let instance_scope = (state.instance_styled && dom_node.is_some())
        .then(|| ancestors.get(usize::from(state.instance_depth)..).unwrap_or(&[]));
    let match_ancestors = instance_scope.unwrap_or(ancestors);
    let mut matches: Vec<(u32, usize, &CssRule)> = styles
        .iter()
        .enumerate()
        .filter(|(_, rule)| instance_scope.is_none() || !rule_names_root(rule))
        .filter_map(|(index, rule)| {
            rule_matches_svg_node(rule, node, match_ancestors, state.target_id.as_deref()).then_some((rule.specificity, index, rule))
        })
        .collect();
    matches.sort_by_key(|(specificity, index, _)| (*specificity, *index));
    let (inline, inline_important) = node.attr("style")
        .map(parse_declarations_important)
        .unwrap_or_default();
    // Custom properties cascade before any paint value resolves var(),
    // independently of the source order of declarations on this element.
    for (_, _, rule) in &matches {
        apply_custom_properties(&mut state, &rule.declarations);
    }
    apply_custom_properties(&mut state, &inline);
    for (_, _, rule) in &matches {
        apply_custom_properties(&mut state, &rule.important_declarations);
    }
    apply_custom_properties(&mut state, &inline_important);
    // `color-scheme` resolves before this element's colors, whatever the
    // declaration order, since `light-dark()` in them depends on it. A
    // projected node takes it from the shared cascade first.
    if let Some(dom) = dom_node {
        state.dark_scheme = crate::css::value_parse::used_dark_scheme(&dom.style.text.color_scheme,
            crate::css::color_scheme_preference());
    }
    for (_, _, rule) in &matches { apply_color_scheme_declaration(&mut state, &rule.declarations); }
    apply_color_scheme_declaration(&mut state, &inline);
    for (_, _, rule) in &matches { apply_color_scheme_declaration(&mut state, &rule.important_declarations); }
    apply_color_scheme_declaration(&mut state, &inline_important);
    // `fill-opacity`/`stroke-opacity` scale the element's own paint, so they
    // apply after `fill`/`stroke` whatever the attribute order
    // (WPT svg/pservers `pattern-opacity-01`).
    let paint_opacity_last = |attr: &&super::tree::SvgAttribute| matches!(attr.name.trim(), "fill-opacity" | "stroke-opacity");
    for attr in node.attributes.iter().filter(|attr| !paint_opacity_last(attr))
        .chain(node.attributes.iter().filter(paint_opacity_last))
    {
        // `color-scheme` is a property, not a presentation attribute.
        if attr.namespace.is_none() && attr.name != "style" && attr.name != "white-space-collapse"
            && attr.name != "tab-size" && attr.name != "text-transform"
            // `marker` is a shorthand property only, not a presentation
            // attribute (SVG 2 §11.6.4; Chrome 155 ignores the attribute).
            && attr.name != "marker"
            && !attr.name.eq_ignore_ascii_case("color-scheme") {
            let name = attr.name.trim();
            own_fill |= name.eq_ignore_ascii_case("fill");
            own_stroke |= name.eq_ignore_ascii_case("stroke");
            // Projected color space comes only from the shared cascade below,
            // including presentation hints, inheritance and layer rollback.
            // `opacity` too: the computed value is its one source.
            if dom_node.is_none() || (name != "color-interpolation-filters" && !name.starts_with("font-synthesis")
                && name != "font-kerning" && name != "font-feature-settings"
                && name != "white-space" && name != "white-space-collapse" && name != "opacity") {
                if name.eq_ignore_ascii_case("pathLength") {
                    state.path_length = crate::css::svg_props::path_length_hint(&attr.value)
                        .map(crate::types::CssLength::Px);
                } else if name.eq_ignore_ascii_case("clip-path") {
                    apply_paint_attr(&mut state, "clip-path", &presentation_shape_lengths(&attr.value));
                } else {
                    apply_paint_attr(&mut state, &attr.name, &attr.value);
                }
            }
        }
    }
    for (_, _, rule) in &matches {
        apply_declarations(node, &mut state, &rule.declarations, dom_node.is_some());
    }
    own_fill |= inline.contains_key("fill") || inline_important.contains_key("fill");
    own_stroke |= inline.contains_key("stroke") || inline_important.contains_key("stroke");
    apply_declarations(node, &mut state, &inline, dom_node.is_some());
    for (_, _, rule) in &matches {
        apply_declarations(node, &mut state, &rule.important_declarations, dom_node.is_some());
    }
    apply_declarations(node, &mut state, &inline_important, dom_node.is_some());
    if let Some(dom) = dom_node {
        apply_dom_computed_style(
            &mut state,
            node,
            dom,
            ancestors.is_empty(),
            own_fill,
            own_stroke,
            node.attr("image-rendering").is_some()
                || inline.contains_key("image-rendering")
                || inline_important.contains_key("image-rendering")
                || matches.iter().any(|(_, _, rule)| rule.declarations.contains_key("image-rendering")
                    || rule.important_declarations.contains_key("image-rendering")),
        );
    }
    apply_animated_paint_attrs(&mut state, node);
    if state.text_selection.is_some() {
        apply_text_selection_paint(&mut state, dom_node);
    }
    if state.clip_content {
        state.fill = Some(PaintSource::Color(Color::BLACK));
        state.stroke = None;
        state.opacity = 1.0;
        state.text_selection = None;
    }
    if ancestors.is_empty() && matches!(node.kind, SvgElementKind::Svg)
        && !state.outer_root_font_size && dom_node.is_none() {
        state.root_font_size = state.font_size;
    }
    let (font, root_font, width, height) = (state.font_size, state.root_font_size,
        state.viewport_width, state.viewport_height);
    crate::css::svg_stroke::compute_distances(&mut state.stroke_dasharray,
        &mut state.stroke_dashoffset, &|length| length.resolve_vp(font, 0.0, root_font, width, height));
    if let Some(length) = &mut state.path_length {
        *length = crate::types::CssLength::Px(length.resolve_vp(font, 0.0, root_font, width, height).max(0.0));
    }
    if blend_layer_open { state.blend_mode = 0; }
    state
}

/// Whether the typed `fill-color`/`stroke-color` channel (when it is the
/// selected source) is `currentcolor`, which a context paint passes on
/// as the keyword (`ContextPaint::current_color`). `None` when the typed
/// channel does not supply the colour.
fn typed_paint_is_current_color(style: &crate::types::ComputedStyle, target: crate::css::fill_stroke::Target)
    -> Option<bool>
{
    use crate::css::fill_stroke::{self, Declaration, PaintColor, Target};
    use crate::css::properties::PropertyId;
    let color_id = match target { Target::Fill => PropertyId::FillColor, Target::Stroke => PropertyId::StrokeColor };
    if !fill_stroke::channel_selected(style, target) || !fill_stroke::source_selected(style, color_id) { return None; }
    let value = fill_stroke::value(style, color_id)?;
    let Declaration::Colors(_, colors) = value.as_ref() else { return None };
    let [color] = colors.as_ref() else { return None };
    Some(*color == PaintColor::CurrentColor)
}

/// `current_color` resolves a `currentcolor` paint: the paint state's
/// color, which inside a `<use>` instance is the `<use>`'s unless the element
/// declares its own (SVG 2 §5.6.2; `apply_dom_computed_style`).
fn apply_typed_svg_paint(
    source: &mut Option<PaintSource>,
    style: &crate::types::ComputedStyle,
    target: crate::css::fill_stroke::Target,
    current_color: Color,
) {
    use crate::css::fill_stroke::{self, Declaration, PaintColor, PaintSource as TypedSource, Target};
    use crate::css::properties::PropertyId;

    if !fill_stroke::channel_selected(style, target) {
        return;
    }
    let (color_id, image_id) = match target {
        Target::Fill => (PropertyId::FillColor, PropertyId::FillImage),
        Target::Stroke => (PropertyId::StrokeColor, PropertyId::StrokeImage),
    };
    // The legacy SVG state supplies the SVG UA black/no-stroke baseline.
    // Image-only declarations must not substitute HTML's initial currentColor.
    let opacity_id = match target {
        Target::Fill => PropertyId::FillOpacity,
        Target::Stroke => PropertyId::StrokeOpacity,
    };
    // `fill-opacity`/`stroke-opacity` scale a paint server's paint as they
    // do a color (SVG 2 §13.3; WPT svg/pservers `pattern-opacity-01`).
    let server_opacity = fill_stroke::value(style, opacity_id).and_then(|opacity| match opacity.as_ref() {
        Declaration::Opacity(_, fill_stroke::PaintOpacity::Number(opacity)) => Some(opacity.clamp(0.0, 1.0)),
        _ => None,
    }).unwrap_or(1.0);
    let color = if fill_stroke::source_selected(style, color_id) {
        let Some(value) = fill_stroke::value(style, color_id) else { return; };
        let Declaration::Colors(_, colors) = value.as_ref() else { return; };
        let [color] = colors.as_ref() else { return; };
        let Some(opacity) = fill_stroke::value(style, opacity_id) else { return; };
        let Declaration::Opacity(_, fill_stroke::PaintOpacity::Number(opacity)) = opacity.as_ref()
            else { return; };
        (*color != PaintColor::None).then(|| with_alpha(color.resolve(current_color), *opacity))
    } else {
        match source.as_ref() {
            Some(PaintSource::Color(color)) => Some(*color),
            Some(PaintSource::Url(_, fallback, _)) => *fallback,
            None => None,
        }
    };
    if fill_stroke::source_selected(style, image_id) {
        let Some(value) = fill_stroke::value(style, image_id) else { return; };
        let Declaration::Images(_, images) = value.as_ref() else { return; };
        match images.as_ref() {
            [TypedSource::None] => *source = color.map(PaintSource::Color),
            [TypedSource::Url(url)] => {
                // Keep paint servers as servers: the color is only a fallback.
                // External images and layered paints still use the legacy path.
                // URL §4.4: leading/trailing spaces inside a quoted url() are
                // stripped (WPT svg/linking `url-processing-whitespace-001`).
                let url = super::tree::trim_url(url);
                if let Some(id) = url.strip_prefix('#') {
                    *source = Some(PaintSource::Url(decode_fragment(id).into_owned(), color, server_opacity));
                } else if url.rsplit_once('#').is_some_and(|(document, fragment)| !document.is_empty() && !fragment.is_empty()) {
                    *source = Some(PaintSource::Url(decode_reference(url), color, server_opacity));
                }
            }
            _ => {}
        }
    } else if let Some(PaintSource::Url(_, fallback, _)) = source.as_mut() {
        *fallback = color;
    } else {
        *source = color.map(PaintSource::Color);
    }
}

/// Every CSS property the native SVG painter reads from a projected
/// element's computed style (`apply_dom_computed_style`, the text, mask,
/// filter and blend paths), each with a non-initial value. The SVG raster
/// cache key must change with each (`svg_raster_cache` test
/// `svg_dom_key_covers_every_property_the_painter_reads`): a property read
/// here and missing from the key paints stale. Add a property here when the
/// painter starts reading it.
pub(crate) const DOM_PAINT_PROPERTIES: &[(&str, &str)] = &[
    ("color", "rgb(1, 2, 3)"), ("fill", "rgb(4, 5, 6)"), ("stroke", "rgb(7, 8, 9)"),
    ("fill-opacity", "0.5"), ("stroke-opacity", "0.5"), ("stroke-width", "7px"),
    ("stroke-dasharray", "2px 4px"), ("stroke-dashoffset", "3px"), ("stroke-linejoin", "round"),
    ("stroke-linecap", "square"), ("stroke-miterlimit", "9"), ("fill-rule", "evenodd"), ("clip-rule", "evenodd"),
    ("paint-order", "stroke"), ("text-anchor", "middle"), ("dominant-baseline", "hanging"),
    ("color-interpolation", "linearRGB"),
    ("marker-start", "url(#m)"), ("marker-mid", "url(#m)"), ("marker-end", "url(#m)"),
    ("path-length", "12px"),
    ("opacity", "0.5"), ("visibility", "hidden"), ("display", "none"),
    ("font-family", "serif"), ("font-size", "31px"), ("font-weight", "700"), ("font-style", "italic"),
    ("letter-spacing", "3px"), ("word-spacing", "5px"), ("direction", "rtl"), ("unicode-bidi", "isolate"),
    ("text-transform", "uppercase"), ("white-space-collapse", "preserve"), ("tab-size", "3"),
    ("font-kerning", "none"), ("font-feature-settings", "\"liga\" 0"), ("font-variant-caps", "small-caps"),
    ("image-rendering", "pixelated"), ("image-orientation", "none"), ("color-scheme", "dark"),
    ("flood-color", "rgb(10, 11, 12)"), ("flood-opacity", "0.5"), ("lighting-color", "rgb(13, 14, 15)"),
    ("stop-color", "rgb(16, 17, 18)"), ("stop-opacity", "0.5"),
    ("color-interpolation-filters", "sRGB"), ("mask-type", "alpha"), ("vector-effect", "non-scaling-stroke"),
    ("clip-path", "circle(5px)"), ("filter", "blur(2px)"), ("transform", "rotate(5deg)"),
    ("translate", "3px"), ("rotate", "7deg"), ("scale", "2"), ("transform-origin", "1px 2px"),
    ("transform-box", "fill-box"), ("overflow", "hidden"), ("mix-blend-mode", "screen"), ("isolation", "isolate"),
    ("text-shadow", "red 1px 2px"), ("mask-image", "linear-gradient(red, blue)"), ("mask-repeat", "no-repeat"),
    ("mask-position", "3px 4px"), ("mask-size", "5px"), ("mask-origin", "fill-box"), ("mask-clip", "fill-box"),
    ("mask-mode", "luminance"), ("mask-composite", "subtract"),
    ("width", "19px"), ("height", "21px"), ("x", "3px"), ("y", "4px"), ("cx", "5px"), ("cy", "6px"),
    ("r", "7px"), ("rx", "8px"), ("ry", "9px"),
    ("outline-style", "dashed"), ("outline-width", "5px"), ("outline-color", "rgb(19, 20, 21)"),
    ("outline-offset", "3px"), ("writing-mode", "vertical-rl"),
    // Not `d`: it reaches the painter from the SVG's own sheets and `style`
    // attributes (`PaintState::geometry`), which the document hash covers.
];

/// css-viewport-1 §5 for SVG: the outer `<svg>`'s effective zoom scales its
/// whole user space (`rasterize_svg_document_overflowing`), so the painter
/// reads every DOM style unzoomed, in user units (`zoom::rezoomed` to 1,
/// which hands an unzoomed style back as the same `Arc`).
fn user_space_style(style: &Arc<crate::types::ComputedStyle>) -> Arc<crate::types::ComputedStyle> {
    crate::css::zoom::rezoomed(style.clone(), 1.0)
}

/// Raster pixels per host CSS pixel (`PaintState::host_zoom`) divide out of
/// `transform`'s scale: what a non-scaling stroke's width is divided by.
fn host_stroke_scale(transform: Transform, state: &PaintState) -> f32 {
    transform_scale(transform) / state.host_zoom
}

fn apply_dom_computed_style(
    state: &mut PaintState,
    svg: &SvgNode,
    node: &WebCore,
    is_root: bool,
    own_fill: bool,
    own_stroke: bool,
    own_image_rendering: bool,
) {
    // An inherited property's DOM value: everywhere but inside a `<use>`
    // instance, where only a value the element owns counts
    // (`svg::instance::instance_owns`, the one rule the animation sampler
    // shares); the rest comes down the paint state from the `<use>` (SVG 2
    // §5.6.2). An animated instance element paints its own sample, taken
    // against its instance style (WPT svg `use-element-animations`).
    // A styled instance clone's computed style is the instance's own
    // (`svg::instance`): every value applies.
    let use_instance = state.use_instance && !state.instance_styled;
    if node.tag == "use" { state.use_paint = node.style.rare().use_instance.clone(); }
    let instance_samples = state.use_paint.as_deref().and_then(|paint| paint.samples.as_deref()).filter(|_| state.use_instance)
        .and_then(|samples| samples.iter().find(|(id, _)| *id == node.node_id)).map(|(_, samples)| samples);
    let user_style = user_space_style(&node.style);
    state.metrics_style = Some(user_style.clone());
    let sampled_style;
    let mut sampled = crate::types::InheritedPropertyMask::EMPTY;
    let style = match instance_samples {
        Some(samples) => {
            let mut instance = user_style.as_ref().clone();
            crate::css::inherit::apply_animation_samples(&mut instance, samples);
            for (prop, _) in samples {
                sampled |= crate::css::property_defs::inherited_property_mask(crate::css::properties::resolve(prop));
            }
            sampled_style = instance;
            &sampled_style
        }
        None => user_style.as_ref(),
    };
    let from_dom = |id: crate::css::properties::PropertyId| is_root || !use_instance
        || crate::svg::instance::instance_owns(style, id)
        || sampled & crate::css::property_defs::inherited_property_mask(id) != 0;
    // SVG 2 geometry: `width`/`height` reach the shared cascade as ordinary
    // CSS properties (the other geometry properties are not cascaded there
    // and only apply from SVG `<style>` sheets and `style` attributes).
    let projected_image = matches!(svg.kind, SvgElementKind::Image) && !state.use_instance;
    let projected_rect = matches!(svg.kind, SvgElementKind::Rect);
    for (name, length, basis) in [("width", &style.box_.width, state.viewport_width),
        ("height", &style.box_.height, state.viewport_height)] {
        if projected_image || (projected_rect && !length.is_auto() && length.intrinsic().is_none()) {
            // Use the projected cascade's winning size. Native SVG-local
            // selector matching cannot replace an instance's styled size.
            state.geometry.retain(|(property, _)| *property != name);
        }
        if projected_image && (length.is_auto() || length.intrinsic().is_some()) {
            // SVG 2 §7.8: image auto wins over an XML presentation hint
            // and keeps the intrinsic fallback.
            if svg.attr_ascii_case_insensitive(name).is_some() {
                state.geometry.push((name, String::from("auto")));
            }
            continue;
        }
        if !length.is_auto() && !state.geometry.iter().any(|(property, _)| *property == name) {
            let root_font = if projected_rect {
                state.computed_root_font_size.unwrap_or(state.root_font_size)
            } else {
                state.root_font_size
            };
            let px = length.resolve_vp(state.font_size, basis, root_font,
                state.viewport_width, state.viewport_height);
            if px.is_finite() { state.geometry.push((name, format!("{px}px"))); }
        }
    }
    // The other geometry properties keep their authored value; percentages
    // resolve against the SVG viewport when the shape reads them.
    for (slot, value) in style.rare().svg_geometry.iter().enumerate() {
        let name = crate::css::property_defs::SVG_GEOMETRY_NAMES[slot];
        if let Some(value) = value
            && let Some(name) = SVG_GEOMETRY_PROPERTIES.iter().find(|property| **property == name)
            && !state.geometry.iter().any(|(property, _)| property == name) {
            state.geometry.push((name, value.to_string()));
        }
    }
    let whitespace_mask = crate::css::property_defs::inherited_property_mask(
        crate::css::properties::PropertyId::WhiteSpaceCollapse);
    if state.css_white_space || style.local_inherited_properties & whitespace_mask != 0
        || style.text.white_space.collapse != crate::types::WhiteSpace::Normal.collapse {
        state.white_space = style.text.white_space;
        state.css_white_space = true;
    }
    if from_dom(crate::css::properties::PropertyId::TabSize) { state.tab_size = style.text.tab_size.clone(); }
    // Document-level `clip-path` rules (an HTML `<style>` sheet) reach SVG
    // content only through the shared cascade; they outrank the presentation
    // attribute (WPT `svg-clip-path-fixed-values`).
    // The outermost `<svg>` is a CSS box, which the display list clips.
    if let Some(source) = style.effects.clip_path.source.as_deref().filter(|_| !is_root) {
        state.clip_path = Some(source.to_string());
    }
    // `vector-effect` from the document cascade (the attribute is a
    // presentation hint there).
    state.non_scaling_stroke = style.rare().svg_non_scaling_stroke;
    state.path_length = crate::css::svg_props::path_length(style).cloned();
    state.mask_type = match style.rare().svg_mask_type {
        crate::types::SvgMaskType::Alpha => MaskType::Alpha,
        crate::types::SvgMaskType::Luminance => MaskType::Luminance,
    };
    state.filter_color_space = style.rare().svg_filter_color_interpolation;
    state.color_interpolation = style.rare().svg_color_interpolation;
    if from_dom(crate::css::properties::PropertyId::FontKerning) { state.font_kerning = style.font.font_kerning; }
    state.font_explicit_features = style.explicit_font_features();
    let variant_key = crate::fonts::variant_feature_key(style);
    state.font_variant_features = (!variant_key.is_empty()).then(||
        crate::fonts::compile_variant_features(variant_key, None).features);
    state.font_features = style.shaping_font_features();
    let font_face = from_dom(crate::css::properties::PropertyId::FontWeight)
        || from_dom(crate::css::properties::PropertyId::FontStyle);
    if font_face { state.font_request = crate::fonts::FontRequest {
        weight: cosmic_text::Weight(style.used_font_weight().value()),
        style: match style.font.font_style {
            crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
            crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
            crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
        },
        synthesis: style.font_synthesis(),
        axes: state.font_features.as_deref().map(crate::fonts::axis_request).unwrap_or_default(),
    }; }
    let font_px = if from_dom(crate::css::properties::PropertyId::FontSize) {
        style.font_size_px(state.inherited_font_size, state.root_font_size)
    } else { state.font_size };
    let specified_svg_paint = style.rare().specified_svg_paint_props;
    // The outer `<svg>` takes its inherited stroke values from the HTML
    // around it (computed values; WPT css-viewport `zoom/stroke`): the
    // native state below it starts from them.
    let inherits_from_html = is_root;
    if inherits_from_html || specified_svg_paint & crate::types::SPECIFIED_SVG_DASHARRAY != 0 {
        state.stroke_dasharray = style.rare().svg_stroke_dasharray.clone();
    }
    if inherits_from_html || specified_svg_paint & crate::types::SPECIFIED_SVG_DASHOFFSET != 0 {
        state.stroke_dashoffset = style.rare().svg_stroke_dashoffset.clone().unwrap_or(crate::types::CssLength::Zero);
    }
    if specified_svg_paint & SPECIFIED_SVG_FLOOD_COLOR != 0 {
        state.flood_color = Some(style.rare().svg_flood_color);
    }
    if specified_svg_paint & SPECIFIED_SVG_FLOOD_OPACITY != 0 {
        state.flood_opacity = style.rare().svg_flood_opacity;
    }
    // `lighting-color` (filter-effects-1 §15) is not inherited, so the
    // projected element's computed value is the whole answer: presentation
    // attribute, author rules, `currentcolor` resolved against the
    // element's own `color`, and a running transition's sample.
    // A `currentcolor` value still taints the primitive (filter-effects-1
    // §tainted-filter-primitives; WPT `tainting-fediffuselighting-*`).
    state.lighting_color = Some(style.rare().svg_lighting_color);
    state.lighting_color_current = state.lighting_color_current
        || style.rare().current_color_props & crate::types::CURRENT_COLOR_SVG_LIGHTING != 0;
    if inherits_from_html || specified_svg_paint & SPECIFIED_SVG_STROKE_WIDTH != 0 {
        // SVG percentages use the normalized diagonal of the current viewport.
        let basis = state.viewport_width.hypot(state.viewport_height) / std::f32::consts::SQRT_2;
        state.stroke_width = style
            .rare()
            .svg_stroke_width
            .as_ref()
            .map(|width| width.resolve(font_px, basis, font_px).max(0.0))
            .unwrap_or(1.0);
    }
    // Stroke geometry and `fill-rule` (fill-stroke-3; SVG 2 §6.6 makes the
    // attributes presentation hints, so the computed value already ranks
    // the element's attribute below author rules and above inheritance).
    // An initial computed value is left to the native state: a `<use>`
    // instance's DOM node inherits from `<defs>`, not from the `<use>`,
    // whose own values the native state carries down.
    {
        use crate::css::fill_stroke::{self as typed, Declaration};
        use crate::css::properties::PropertyId;
        let set = |id: PropertyId| typed::value(style, id)
            .filter(|value| Some(value.as_ref()) != typed::initial(id));
        if let Some(Declaration::LineCap(cap)) = set(PropertyId::StrokeLinecap).as_deref() {
            state.stroke_linecap = match cap {
                typed::LineCap::Butt => LineCap::Butt,
                typed::LineCap::Round => LineCap::Round,
                typed::LineCap::Square => LineCap::Square,
            };
        }
        if let Some(Declaration::LineJoin(join)) = set(PropertyId::StrokeLinejoin).as_deref() {
            state.stroke_linejoin = match (join.shape, join.fallback) {
                (None | Some(typed::JoinShape::Crop), Some(typed::JoinFallback::Round)) => LineJoin::Round,
                (None | Some(typed::JoinShape::Crop), Some(typed::JoinFallback::Bevel)) => LineJoin::Bevel,
                (Some(typed::JoinShape::Miter), Some(typed::JoinFallback::Bevel)) => LineJoin::MiterClip,
                _ => LineJoin::Miter,
            };
        }
        if let Some(Declaration::MiterLimit(limit)) = set(PropertyId::StrokeMiterlimit).as_deref() {
            state.stroke_miterlimit = limit.max(1.0);
        }
        if let Some(Declaration::FillRule(rule)) = set(PropertyId::FillRule).as_deref() {
            state.fill_rule = match rule {
                typed::FillRule::Nonzero => FillRule::Winding,
                typed::FillRule::Evenodd => FillRule::EvenOdd,
            };
        }
    }
    if from_dom(crate::css::properties::PropertyId::Visibility) { state.visible = state.visible && style.text.visibility; }
    // `display: none` from the document cascade on an inner element: it and
    // its subtree are not rendered (SVG 2 §display; WPT selectors
    // `is-default-ns-003`). The outer `<svg>` is a CSS box, handled by layout.
    if !is_root && style.box_.display == crate::types::Display::None { state.displayed = false; }
    // The `display` attribute is a presentation hint in that cascade (SVG 2
    // §6.6), so an author `display` beats it there; the attribute pass above
    // must not hide what the cascade shows. Instance clones keep their own
    // pass (their DOM style is the original's).
    if !is_root && !use_instance && style.box_.display != crate::types::Display::None
        && svg.attr("display").is_some() { state.displayed = true; }
    // An inherited `color` comes down the paint state, whose parent is the
    // `<use>` inside an instance (SVG 2 §5.6.2: the instance inherits from
    // the `<use>`, not from the referenced element's own ancestors); only a
    // `color` declared on this element replaces it.
    if from_dom(crate::css::properties::PropertyId::Color) { state.current_color = style.text.color; }
    state.dark_scheme = crate::css::value_parse::used_dark_scheme(&style.text.color_scheme,
        crate::css::color_scheme_preference());
    let image_rendering_mask = crate::css::property_defs::inherited_property_mask(
        crate::css::properties::PropertyId::ImageRendering);
    if style.local_inherited_properties & image_rendering_mask != 0
        || (is_root && !own_image_rendering)
    {
        state.image_rendering = style.rare().image_rendering;
    }
    let image_orientation_mask = crate::css::property_defs::inherited_property_mask(
        crate::css::properties::PropertyId::ImageOrientation);
    if is_root || style.local_inherited_properties & image_orientation_mask != 0 {
        state.image_orientation_none = style.rare().image_orientation_none;
    }
    // `currentcolor` as declared (the cascade's per-property bit), or a
    // paint string that is the keyword itself.
    let follows = |paint: &Option<String>, bit: u16| style.rare().current_color_props & bit != 0
        || paint.as_deref().is_some_and(|paint| crate::css::syntax::keyword_eq(paint.trim(), "currentcolor")
            || (!paint.trim_start().starts_with("url(") && paint.to_ascii_lowercase().contains("currentcolor")));
    if specified_svg_paint & SPECIFIED_SVG_FILL != 0 {
        state.paint_follows_current_color[0] = follows(&style.rare().svg_fill_paint,
            crate::types::CURRENT_COLOR_SVG_FILL);
        state.fill_context = None;
        if let Some(paint) = &style.rare().svg_fill_paint {
            if !set_context_paint(state, paint, false) {
                state.fill = parse_svg_paint(paint, state.current_color, &style.custom_props);
            }
        } else if let Some(fill) = style.svg_fill {
            state.fill = Some(PaintSource::Color(fill));
        } else {
            state.fill = None;
        }
    } else if is_root && style.svg_fill.is_none() && !own_fill {
        state.fill = None;
    }
    if specified_svg_paint & SPECIFIED_SVG_STROKE != 0 {
        state.paint_follows_current_color[1] = follows(&style.rare().svg_stroke_paint,
            crate::types::CURRENT_COLOR_SVG_STROKE);
        state.stroke_context = None;
        if let Some(paint) = &style.rare().svg_stroke_paint {
            if !set_context_paint(state, paint, true) {
                state.stroke = parse_svg_paint(paint, state.current_color, &style.custom_props);
            }
        } else if let Some(stroke) = style.svg_stroke {
            state.stroke = Some(PaintSource::Color(stroke));
        } else {
            state.stroke = None;
        }
    } else if is_root && style.svg_stroke.is_none() && !own_stroke {
        state.stroke = None;
    }
    // A context paint has no typed fill/stroke value: the typed channels
    // still hold the inherited ones, which must not replace it.
    let context_keyword = |paint: &Option<String>| paint.as_deref().is_some_and(|paint|
        crate::css::syntax::keyword_eq(paint, "context-fill") || crate::css::syntax::keyword_eq(paint, "context-stroke"));
    // The typed channels' provenance is inherited, so inside an instance
    // they too apply only when this element declares the paint.
    if !context_keyword(&style.rare().svg_fill_paint)
        && (from_dom(crate::css::properties::PropertyId::Fill) || specified_svg_paint & SPECIFIED_SVG_FILL != 0) {
        apply_typed_svg_paint(&mut state.fill, style, crate::css::fill_stroke::Target::Fill, state.current_color);
        if let Some(follows) = typed_paint_is_current_color(style, crate::css::fill_stroke::Target::Fill) {
            state.paint_follows_current_color[0] = follows;
        }
    }
    if !context_keyword(&style.rare().svg_stroke_paint)
        && (from_dom(crate::css::properties::PropertyId::Stroke) || specified_svg_paint & SPECIFIED_SVG_STROKE != 0) {
        apply_typed_svg_paint(&mut state.stroke, style, crate::css::fill_stroke::Target::Stroke, state.current_color);
        if let Some(follows) = typed_paint_is_current_color(style, crate::css::fill_stroke::Target::Stroke) {
            state.paint_follows_current_color[1] = follows;
        }
    }
    state.custom_props = (*style.custom_props).clone();
    {
        use crate::css::properties::PropertyId;
        if from_dom(PropertyId::FontFamily) { state.font_family = style.font.font_family.clone(); }
        state.font_size = font_px;
        let adjust = if style.rare().font_size_adjust.is_some() {
            let mut text = state.text_system.as_ref().and_then(|text| text.try_borrow_mut().ok());
            crate::css::font_adjust::font_size_adjust_factor(text.as_deref_mut().map(|text| &mut *text.fonts), style)
        } else { 1.0 };
        state.font_size_adjust_scale = if adjust.is_finite() && adjust > 0.0 { adjust } else { 1.0 };
        if from_dom(PropertyId::FontWeight) {
            state.font_weight = if style.used_font_weight().is_bold() { FontWeight::Bold } else { FontWeight::Normal };
        }
        if from_dom(PropertyId::FontStyle) {
            state.font_style = match style.font.font_style {
                crate::types::FontStyle::Italic | crate::types::FontStyle::Oblique => FontStyle::Italic,
                crate::types::FontStyle::Normal => FontStyle::Normal,
            };
        }
        if from_dom(PropertyId::LetterSpacing) {
            state.letter_spacing = style.font.letter_spacing.resolve(font_px, font_px, state.root_font_size);
        }
        if from_dom(PropertyId::WordSpacing) {
            state.word_spacing = style.font.word_spacing.resolve(font_px, font_px, state.root_font_size);
        }
    }
    // `clip-rule`, `paint-order`, `text-anchor`, `dominant-baseline` and
    // `marker-*` from the shared cascade (`css::svg_props`; their attributes
    // are presentation hints there). As for stroke geometry above, a value
    // left at its initial value and not declared on the element stays with
    // the native state, which carries a `<use>`'s values into its instance.
    // SVG text ignores `text-align`.
    {
        use crate::css::properties::PropertyId;
        use crate::css::svg_props::{DOMINANT_BASELINES, TEXT_ANCHORS};
        let declared = |id: PropertyId| style.local_inherited_properties
            & crate::css::property_defs::inherited_property_mask(id) != 0;
        let rare = style.rare();
        if rare.svg_clip_evenodd || declared(PropertyId::ClipRule) {
            apply_paint_attr(state, "clip-rule", if rare.svg_clip_evenodd { "evenodd" } else { "nonzero" });
        }
        if rare.paint_order.is_some() || declared(PropertyId::PaintOrder) {
            apply_paint_attr(state, "paint-order", &style.paint_order().to_css());
        }
        if rare.svg_text_anchor != 0 || declared(PropertyId::TextAnchor) {
            apply_paint_attr(state, "text-anchor", TEXT_ANCHORS[usize::from(rare.svg_text_anchor).min(2)]);
        }
        if rare.svg_dominant_baseline != 0 || declared(PropertyId::DominantBaseline) {
            apply_paint_attr(state, "dominant-baseline",
                DOMINANT_BASELINES[usize::from(rare.svg_dominant_baseline).min(8)]);
        }
        let markers = rare.svg_path.as_ref().map(|path| &path.markers);
        for (slot, (id, name)) in [(PropertyId::MarkerStart, "marker-start"), (PropertyId::MarkerMid, "marker-mid"),
            (PropertyId::MarkerEnd, "marker-end")].into_iter().enumerate() {
            let value = markers.and_then(|markers| markers[slot].as_deref());
            if value.is_some() || declared(id) { apply_paint_attr(state, name, value.unwrap_or("none")); }
        }
    }
    if from_dom(crate::css::properties::PropertyId::Direction) { state.direction = style.text.direction; }
    state.unicode_bidi = style.box_.unicode_bidi;
    if from_dom(crate::css::properties::PropertyId::TextTransform) {
        state.text_transform = crate::css::case_mapping::TextTransformSpec::of(style);
    }
    // `opacity` has one source on a projected element, its computed value
    // (the attribute is a presentation hint, so a matching page rule beats
    // it). The outermost `<svg>` is a CSS box whose opacity the display list
    // applies.
    if !is_root {
        state.opacity *= style.effects.opacity.clamp(0.0, 1.0);
        state.blend_mode = crate::renderer::display_list_builder::blend_mode_to_u8(style.effects.mix_blend_mode);
        state.isolate = style.effects.isolation;
    }
    // The shared cascade does not map the `transform` attribute: a non-empty
    // CSS list or an explicit `transform: none` replaces it here.
    let effects = &style.effects;
    state.css_transform_declared = !effects.css_transform.ops.is_empty() || effects.transform_none;
    state.css_transform = (state.css_transform_declared || !effects.css_translate.ops.is_empty()
        || !effects.css_rotate.ops.is_empty() || !effects.css_scale.ops.is_empty()
        || style.rare().transform_origin.is_some() || effects.transform_box != "view-box")
        .then(|| user_style.clone());
    state.overflow_visible = matches!(style.box_.overflow_x, Overflow::Visible)
        && matches!(style.box_.overflow_y, Overflow::Visible);
}

fn apply_animated_paint_attrs(state: &mut PaintState, node: &SvgNode) {
    for marker in node.attributes.iter().filter(|attr| {
        attr.namespace.as_deref() == Some(WEBCORE_ANIMATED_ATTR_NS)
            && attr.name.starts_with(WEBCORE_ANIMATED_ATTR_PREFIX)
    }) {
        let name = &marker.name[WEBCORE_ANIMATED_ATTR_PREFIX.len()..];
        if let Some(value) = node.attr(name).map(str::to_string) {
            apply_paint_attr(state, name, &value);
        }
    }
}

#[cfg(test)]
#[path = "../tests/test_svg_dom_resolver.rs"]
mod dom_resolver_tests;

// One immutable child-paint loop. Cache only first preorder path matches inside
// this parent; raw paths/order and element-order fallback remain authoritative.
struct SvgDomChildren<'a> {
    parent: &'a WebCore,
    first: Option<&'a WebCore>,
    pending: Vec<std::slice::Iter<'a, WebCore>>,
    found: Vec<Option<&'a WebCore>>,
    fallback: Vec<&'a WebCore>,
    fallback_scan: usize,
}

impl<'a> SvgDomChildren<'a> {
    fn new(parent: &'a WebCore, child_count: usize) -> Self {
        let projected = parent.svg_tree_path.is_some();
        #[cfg(test)]
        if projected { dom_resolver_tests::record(5); }
        #[cfg(test)]
        dom_resolver_tests::record_many(7, child_count);
        Self {
            parent,
            first: projected.then_some(parent),
            pending: Vec::new(),
            found: vec![None; child_count],
            fallback: Vec::new(), fallback_scan: 0,
        }
    }

    fn next_projected(&mut self) -> Option<&'a WebCore> {
        let node = if let Some(first) = self.first.take() { first } else {
            loop {
                if let Some(node) = self.pending.last_mut()?.next() { break node; }
                self.pending.pop();
            }
        };
        if !node.children.is_empty() {
            #[cfg(test)]
            dom_resolver_tests::record(5);
            self.pending.push(node.children.iter());
        }
        Some(node)
    }

    fn get(&mut self, index: usize) -> Option<&'a WebCore> {
        if index >= self.found.len() { return svg_dom_child(self.parent, index); }
        if let Some(found) = self.found[index] { return Some(found); }
        let parent = self.parent;
        if let Some(prefix) = parent.svg_tree_path.as_deref() {
            while let Some(node) = self.next_projected() {
                #[cfg(test)]
                dom_resolver_tests::record(1);
                if let Some(path) = node.svg_tree_path.as_deref()
                    && path.len() == prefix.len() + 1 && path.starts_with(prefix)
                    && let Some(slot) = self.found.get_mut(path[prefix.len()])
                {
                    if slot.is_none() {
                        #[cfg(test)]
                        dom_resolver_tests::record(6);
                        *slot = Some(node);
                    }
                    if let Some(found) = self.found[index] { return Some(found); }
                }
            }
        }
        while self.fallback.len() <= index && self.fallback_scan < self.parent.children.len() {
            let node = &self.parent.children[self.fallback_scan];
            self.fallback_scan += 1;
            #[cfg(test)]
            dom_resolver_tests::record(3);
            if node.is_element() {
                #[cfg(test)]
                dom_resolver_tests::record(6);
                self.fallback.push(node);
            }
        }
        self.fallback.get(index).copied()
    }
}

fn svg_dom_child(parent: &WebCore, svg_child_index: usize) -> Option<&WebCore> {
    #[cfg(test)]
    if dom_resolver_tests::reference_enabled() {
        return dom_resolver_tests::legacy_child(parent, svg_child_index);
    }
    if let Some(parent_path) = parent.svg_tree_path.as_ref() {
        #[cfg(test)]
        dom_resolver_tests::record(4);
        let mut target = parent_path.clone();
        target.push(svg_child_index);
        if let Some(found) = svg_dom_descendant_by_path(parent, &target) {
            return Some(found);
        }
    }

    // Inline SVG can also arrive as real parsed DOM children rather than the
    // projected helper subtree used by older parser paths. The SVG parser's
    // child list contains element children; text is stored on the parent node,
    // so map by element-child order when no projected path is present.
    parent
        .children
        .iter()
        .filter(|child| {
            #[cfg(test)]
            dom_resolver_tests::record(2);
            child.is_element()
        })
        .nth(svg_child_index)
}

fn svg_dom_descendant_by_path<'a>(node: &'a WebCore, target: &[usize]) -> Option<&'a WebCore> {
    #[cfg(test)]
    dom_resolver_tests::record(0);
    if node
        .svg_tree_path
        .as_ref()
        .is_some_and(|path| path.as_slice() == target)
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| svg_dom_descendant_by_path(child, target))
}

fn apply_custom_properties(state: &mut PaintState, declarations: &Declarations) {
    for (name, value) in declarations {
        if name.starts_with("--") {
            state.custom_props.insert(name.clone(), value.clone());
        }
    }
}

fn apply_color_scheme_declaration(state: &mut PaintState, declarations: &Declarations) {
    if let Some((_, value)) = declarations.iter().rev().find(|(name, _)| name.eq_ignore_ascii_case("color-scheme")) {
        apply_paint_attr(state, "color-scheme", value);
    }
}

fn apply_declarations(node: &SvgNode, state: &mut PaintState, declarations: &Declarations, projected: bool) {
    for (name, value) in declarations {
        if name == "font" {
            if !projected { apply_svg_font_shorthand(state, value); }
            continue;
        }
        // Compositing properties, not presentation attributes: style
        // declarations only (projected nodes take the computed values).
        if matches!(name.as_str(), "mix-blend-mode" | "isolation") {
            if projected { continue; }
            if name == "isolation" {
                state.isolate = crate::css::syntax::keyword_eq(value.trim(), "isolate");
            } else if let Some(mode) = crate::css::property_defs::parse_mix_blend_mode(value.trim()) {
                state.blend_mode = crate::renderer::display_list_builder::blend_mode_to_u8(mode);
            }
            continue;
        }
        if matches!(name.as_str(), "transform" | "translate" | "rotate" | "scale"
            | "transform-origin" | "transform-box")
        {
            // Projected nodes take these from the shared cascade instead.
            if !projected { apply_css_transform_declaration(state, name, value); }
            continue;
        }
        if let Some(geometry) = SVG_GEOMETRY_PROPERTIES.iter().find(|property| **property == name.as_str()) {
            state.geometry.retain(|(property, _)| property != geometry);
            let value = value.trim();
            // SVG 2 §7.8: an image's CSS auto can override its attribute
            // and leave the axis to intrinsic sizing in the image painter.
            let image_size = matches!(node.kind, SvgElementKind::Image)
                && matches!(*geometry, "width" | "height");
            if !value.is_empty() && (image_size || !crate::css::syntax::keyword_eq(value, "auto")) {
                state.geometry.push((*geometry, value.to_string()));
            }
            continue;
        }
        if !name.starts_with("--") && !(projected &&
            (name == "color-interpolation-filters" || name.starts_with("font-synthesis")
                || name == "font-kerning" || name == "font-feature-settings"
                || name == "white-space" || name == "white-space-collapse" || name == "tab-size"
                // `apply_dom_computed_style` multiplies the computed
                // opacity in; applying the declaration too squared it.
                || name == "opacity")) {
            apply_paint_attr(state, name, value);
        }
    }
}

/// CSS Fonts 4 §2.7: native SVG image CSS sets and resets the same font
/// properties as the projected DOM cascade.
#[inline(never)]
fn apply_svg_font_shorthand(state: &mut PaintState, value: &str) {
    use crate::css::font::ParsedFontShorthand;
    let value = resolve_var_references(value, &state.custom_props);
    let Some(ParsedFontShorthand::Explicit(parsed) | ParsedFontShorthand::System(parsed)) =
        crate::css::font::parse_font_shorthand(&value) else { return };
    let mut computed = crate::types::ComputedStyle::default();
    computed.relative_font_weight_base =
        Some(crate::types::FontWeight::Value(state.inherited_font_request.weight.0));
    crate::css::apply::apply_parsed_font_shorthand(&mut computed, parsed);
    let (vw, vh) = state.page_viewport.unwrap_or((state.viewport_width, state.viewport_height));
    let parent_size = state.inherited_font_size;
    let size = computed.font.font_size.resolve_vp(parent_size, parent_size, state.root_font_size, vw, vh);
    if !size.is_finite() { return; }
    state.font_size = size.max(0.0);
    state.font_size_adjust_scale = 1.0;
    state.font_kerning = computed.font.font_kerning;
    state.font_explicit_features = None;
    let variant_key = crate::fonts::variant_feature_key(&computed);
    state.font_variant_features = (!variant_key.is_empty()).then(||
        crate::fonts::compile_variant_features(variant_key, None).features);
    state.font_features = computed.shaping_font_features();
    let weight = computed.used_font_weight();
    state.font_weight = if weight.is_bold() { FontWeight::Bold } else { FontWeight::Normal };
    let style = match computed.font.font_style {
        crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
        crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
        crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
    };
    state.font_style = if style == cosmic_text::Style::Normal { FontStyle::Normal } else { FontStyle::Italic };
    state.font_request.weight = cosmic_text::Weight(weight.value());
    state.font_request.style = style;
    state.font_request.axes = state.font_features.as_deref().map(crate::fonts::axis_request).unwrap_or_default();
    state.font_family = computed.font.font_family.clone();
}

/// Whether any selector of `rule` uses `:root` (at any depth of nesting).
fn rule_names_root(rule: &CssRule) -> bool {
    fn names_root(parts: &[SelectorPart]) -> bool {
        // A functional pseudo-class keeps its argument text (`not(:root)`).
        parts.iter().any(|part| matches!(part, SelectorPart::PseudoClass(name)
            if name.eq_ignore_ascii_case("root") || name.to_ascii_lowercase().contains(":root")))
    }
    rule.selectors.iter().any(|selector| names_root(&selector.parts))
}

fn rule_matches_svg_node(rule: &CssRule, node: &SvgNode, ancestors: &[&SvgNode], target_id: Option<&str>) -> bool {
    // A rule for a pseudo-element (`text::first-letter`, `::selection`)
    // styles that pseudo-element, never its originating element.
    if !matches!(rule.pseudo_element, crate::css::rule::PseudoElement::None)
        || rule.part_names.is_some() || rule.is_slotted {
        return false;
    }
    rule.selectors
        .iter()
        .filter(|selector| selector.valid)
        .any(|selector| selector_matches_svg_selector(selector, node, ancestors, target_id))
}

fn selector_matches_svg_selector(
    selector: &CssSelector,
    node: &SvgNode,
    ancestors: &[&SvgNode],
    target_id: Option<&str>,
) -> bool {
    selector.valid && selector_matches_svg_parts(&selector.parts, node, ancestors, target_id)
}

fn selector_matches_svg_parts(
    parts: &[SelectorPart],
    node: &SvgNode,
    ancestors: &[&SvgNode],
    target_id: Option<&str>,
) -> bool {
    let mut groups: Vec<&[SelectorPart]> = Vec::new();
    let mut combinators: Vec<&Combinator> = Vec::new();
    let mut start = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if let SelectorPart::Combinator(combinator) = part {
            groups.push(&parts[start..i]);
            combinators.push(combinator);
            start = i + 1;
        }
    }
    groups.push(&parts[start..]);
    if groups.is_empty()
        || !simple_selector_group_matches(groups[groups.len() - 1], node, ancestors, target_id)
    {
        return false;
    }

    let mut current = node;
    let mut ancestor_limit = ancestors.len();
    for idx in (0..groups.len().saturating_sub(1)).rev() {
        let combinator = combinators
            .get(idx)
            .copied()
            .unwrap_or(&Combinator::Descendant);
        match combinator {
            Combinator::Child => {
                if ancestor_limit == 0
                    || !simple_selector_group_matches(
                        groups[idx],
                        ancestors[ancestor_limit - 1],
                        &ancestors[..ancestor_limit - 1],
                        target_id,
                    )
                {
                    return false;
                }
                current = ancestors[ancestor_limit - 1];
                ancestor_limit -= 1;
            }
            Combinator::Descendant => {
                let Some(found) = ancestors[..ancestor_limit].iter().rposition(|ancestor| {
                    simple_selector_group_matches(
                        groups[idx],
                        ancestor,
                        &ancestors[..ancestor_limit],
                        target_id,
                    )
                }) else {
                    return false;
                };
                current = ancestors[found];
                ancestor_limit = found;
            }
            Combinator::AdjacentSibling => {
                let Some(parent) = ancestor_limit.checked_sub(1).map(|i| ancestors[i]) else {
                    return false;
                };
                let Some(current_index) = svg_child_index(parent, current) else {
                    return false;
                };
                if current_index == 0 {
                    return false;
                }
                let sibling = &parent.children[current_index - 1];
                if !simple_selector_group_matches(
                    groups[idx],
                    sibling,
                    &ancestors[..ancestor_limit],
                    target_id,
                ) {
                    return false;
                }
                current = sibling;
            }
            Combinator::GeneralSibling => {
                let Some(parent) = ancestor_limit.checked_sub(1).map(|i| ancestors[i]) else {
                    return false;
                };
                let Some(current_index) = svg_child_index(parent, current) else {
                    return false;
                };
                let Some(found) = parent.children[..current_index]
                    .iter()
                    .rposition(|sibling| {
                        simple_selector_group_matches(
                            groups[idx],
                            sibling,
                            &ancestors[..ancestor_limit],
                            target_id,
                        )
                    })
                else {
                    return false;
                };
                current = &parent.children[found];
            }
            Combinator::Column => return false,
        }
    }
    true
}

fn svg_child_index(parent: &SvgNode, child: &SvgNode) -> Option<usize> {
    parent
        .children
        .iter()
        .position(|candidate| std::ptr::eq(candidate, child))
}

fn simple_selector_group_matches(
    parts: &[SelectorPart],
    node: &SvgNode,
    ancestors: &[&SvgNode],
    target_id: Option<&str>,
) -> bool {
    for part in parts {
        match part {
            SelectorPart::Namespace(namespace) => {
                if !crate::css::matching::namespace_constraint_matches(namespace,
                    svg_element_namespace(node, ancestors)) {
                    return false;
                }
            }
            SelectorPart::Tag(tag) => {
                let qualified = svg_tag_name(node);
                let local = qualified.split_once(':').map_or(qualified, |(_, local)| local);
                if local != tag {
                    return false;
                }
            }
            SelectorPart::Id(id) => {
                if node.attr("id") != Some(id.as_str()) {
                    return false;
                }
            }
            SelectorPart::Class(class) => {
                if !node
                    .attr("class")
                    .is_some_and(|classes| classes.split_ascii_whitespace().any(|c| c == class.as_str()))
                {
                    return false;
                }
            }
            SelectorPart::Universal => {}
            SelectorPart::Attribute {
                namespace,
                name,
                op,
                value,
                case_sensitive,
            } => {
                if !attribute_selector_matches(node, ancestors, namespace, name, op, value, *case_sensitive) {
                    return false;
                }
            }
            SelectorPart::Not(inner) => {
                if selector_matches_svg_selector(inner, node, ancestors, target_id) {
                    return false;
                }
            }
            SelectorPart::Is(list) | SelectorPart::Where(list) => {
                if !list
                    .iter()
                    .any(|selector| selector_matches_svg_selector(selector, node, ancestors, target_id))
                {
                    return false;
                }
            }
            SelectorPart::PseudoClass(name) => {
                let matches = if name == "target" {
                    target_id.is_some_and(|id| node.attr("id") == Some(id))
                } else {
                    svg_structural_pseudo_matches(name, node, ancestors)
                };
                if !matches {
                    return false;
                }
            }
            SelectorPart::Nth { a, b, from_end, of_type } => {
                let position = if *of_type {
                    svg_type_child_position(node, ancestors)
                } else { svg_child_position(node, ancestors) };
                let Some((index, count)) = position else { return false; };
                let position = if *from_end { count.saturating_sub(index) } else { index + 1 };
                if !crate::css::matching::nth_position_matches(*a, *b, position) { return false; }
            }
            SelectorPart::NthFiltered { a, b, from_end, selectors } => {
                let Some(parent) = ancestors.last() else { return false; };
                let Some(index) = svg_child_index(parent, node) else { return false; };
                let matches = |child: &SvgNode| selectors.iter().any(|selector|
                    selector_matches_svg_selector(selector, child, ancestors, target_id));
                if !matches(node) { return false; }
                let siblings = if *from_end { &parent.children[index..] } else { &parent.children[..=index] };
                let position = siblings.iter().filter(|child| matches(child)).count();
                if !crate::css::matching::nth_position_matches(*a, *b, position) { return false; }
            }
            _ => return false,
        }
    }
    true
}

fn svg_structural_pseudo_matches(name: &str, node: &SvgNode, ancestors: &[&SvgNode]) -> bool {
    let name = name.trim();
    match name {
        "root" => ancestors.is_empty(),
        "empty" => node.children.is_empty() && node.text.trim().is_empty(),
        "first-child" => svg_child_position(node, ancestors)
            .is_some_and(|(index, count)| count > 0 && index == 0),
        "last-child" => svg_child_position(node, ancestors)
            .is_some_and(|(index, count)| count > 0 && index + 1 == count),
        "only-child" => svg_child_position(node, ancestors).is_some_and(|(_, count)| count == 1),
        "first-of-type" => svg_type_child_position(node, ancestors)
            .is_some_and(|(index, count)| count > 0 && index == 0),
        "last-of-type" => svg_type_child_position(node, ancestors)
            .is_some_and(|(index, count)| count > 0 && index + 1 == count),
        "only-of-type" => {
            svg_type_child_position(node, ancestors).is_some_and(|(_, count)| count == 1)
        }
        _ => svg_nth_pseudo_matches(name, node, ancestors),
    }
}

fn svg_nth_pseudo_matches(name: &str, node: &SvgNode, ancestors: &[&SvgNode]) -> bool {
    let Some((pseudo, formula)) = name.split_once('(') else {
        return false;
    };
    let formula = formula.trim_end_matches(')').trim();
    let Some((index, count)) = (match pseudo.trim() {
        "nth-child" => svg_child_position(node, ancestors),
        "nth-last-child" => svg_child_position(node, ancestors)
            .map(|(index, count)| (count.saturating_sub(index + 1), count)),
        "nth-of-type" => svg_type_child_position(node, ancestors),
        "nth-last-of-type" => svg_type_child_position(node, ancestors)
            .map(|(index, count)| (count.saturating_sub(index + 1), count)),
        _ => None,
    }) else {
        return false;
    };
    count > 0 && nth_formula_matches(formula, index + 1)
}

fn svg_child_position(node: &SvgNode, ancestors: &[&SvgNode]) -> Option<(usize, usize)> {
    let parent = ancestors.last().copied()?;
    let index = svg_child_index(parent, node)?;
    Some((index, parent.children.len()))
}

fn svg_type_child_position(node: &SvgNode, ancestors: &[&SvgNode]) -> Option<(usize, usize)> {
    let parent = ancestors.last().copied()?;
    let tag = svg_tag_name(node);
    let mut index = None;
    let mut count = 0usize;
    for child in &parent.children {
        if svg_tag_name(child).eq_ignore_ascii_case(tag) {
            if std::ptr::eq(child, node) {
                index = Some(count);
            }
            count += 1;
        }
    }
    index.map(|index| (index, count))
}

fn nth_formula_matches(formula: &str, position: usize) -> bool {
    crate::css::matching::nth_matches(formula, position)
}

fn attribute_selector_matches(
    node: &SvgNode,
    ancestors: &[&SvgNode],
    namespace: &crate::css::selector::NamespaceConstraint,
    name: &str,
    op: &AttrOp,
    expected: &str,
    case_sensitive: Option<bool>,
) -> bool {
    node.attributes.iter().any(|attribute| {
        if attribute.name != name { return false; }
        let uri = if let Some(prefix) = &attribute.namespace {
            let Some(uri) = svg_namespace_binding(prefix, node, ancestors) else { return false; };
            Some(uri)
        } else if attribute.name == "xmlns" { Some(SVG_XMLNS_NAMESPACE) }
        else { None };
        crate::css::matching::namespace_constraint_matches(namespace, uri)
            && crate::css::matching::attribute_value_matches(&attribute.value, op, expected, case_sensitive)
    })
}

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const SVG_XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const SVG_XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

fn svg_namespace_binding<'a>(prefix: &str, node: &'a SvgNode,
    ancestors: &[&'a SvgNode]) -> Option<&'a str> {
    std::iter::once(node).chain(ancestors.iter().rev().copied()).find_map(|scope| {
        scope.attributes.iter().find(|attribute| {
            if prefix.is_empty() { attribute.namespace.is_none() && attribute.name == "xmlns" }
            else { attribute.namespace.as_deref() == Some("xmlns") && attribute.name == prefix }
        }).map(|attribute| attribute.value.as_str())
    }).or(match prefix {
        "xml" => Some(SVG_XML_NAMESPACE), "xmlns" => Some(SVG_XMLNS_NAMESPACE), _ => None,
    })
}

fn svg_element_namespace<'a>(node: &'a SvgNode, ancestors: &[&'a SvgNode]) -> Option<&'a str> {
    let qualified = svg_tag_name(node);
    let uri = if let Some((prefix, _)) = qualified.split_once(':') {
        svg_namespace_binding(prefix, node, ancestors)
    } else { Some(svg_namespace_binding("", node, ancestors).unwrap_or(SVG_NAMESPACE)) };
    uri.filter(|uri| !uri.is_empty())
}

fn svg_tag_name(node: &SvgNode) -> &str {
    match &node.kind {
        SvgElementKind::Svg => "svg",
        SvgElementKind::Group => "g",
        SvgElementKind::Defs => "defs",
        SvgElementKind::Symbol => "symbol",
        SvgElementKind::Use => "use",
        SvgElementKind::Path => "path",
        SvgElementKind::Rect => "rect",
        SvgElementKind::Circle => "circle",
        SvgElementKind::Ellipse => "ellipse",
        SvgElementKind::Line => "line",
        SvgElementKind::Polyline => "polyline",
        SvgElementKind::Polygon => "polygon",
        SvgElementKind::Text => "text",
        SvgElementKind::Tspan => "tspan",
        SvgElementKind::TextPath => "textPath",
        SvgElementKind::Title => "title",
        SvgElementKind::Desc => "desc",
        SvgElementKind::Metadata => "metadata",
        SvgElementKind::Anchor => "a",
        SvgElementKind::ForeignObject => "foreignObject",
        SvgElementKind::Image => "image",
        SvgElementKind::LinearGradient => "linearGradient",
        SvgElementKind::RadialGradient => "radialGradient",
        SvgElementKind::ClipPath => "clipPath",
        SvgElementKind::Mask => "mask",
        SvgElementKind::Filter => "filter",
        SvgElementKind::FeGaussianBlur => "feGaussianBlur",
        SvgElementKind::FeOffset => "feOffset",
        SvgElementKind::FeDropShadow => "feDropShadow",
        SvgElementKind::FeFlood => "feFlood",
        SvgElementKind::FeComposite => "feComposite",
        SvgElementKind::FeBlend => "feBlend",
        SvgElementKind::FeColorMatrix => "feColorMatrix",
        SvgElementKind::FeComponentTransfer => "feComponentTransfer",
        SvgElementKind::FeFuncR => "feFuncR",
        SvgElementKind::FeFuncG => "feFuncG",
        SvgElementKind::FeFuncB => "feFuncB",
        SvgElementKind::FeFuncA => "feFuncA",
        SvgElementKind::FeMorphology => "feMorphology",
        SvgElementKind::FeMerge => "feMerge",
        SvgElementKind::FeMergeNode => "feMergeNode",
        SvgElementKind::FeImage => "feImage",
        SvgElementKind::FeTile => "feTile",
        SvgElementKind::FeConvolveMatrix => "feConvolveMatrix",
        SvgElementKind::FeDisplacementMap => "feDisplacementMap",
        SvgElementKind::Pattern => "pattern",
        SvgElementKind::Marker => "marker",
        SvgElementKind::Stop => "stop",
        SvgElementKind::Switch => "switch",
        SvgElementKind::View => "view",
        SvgElementKind::Cursor => "cursor",
        SvgElementKind::Style => "style",
        SvgElementKind::Script => "script",
        SvgElementKind::Animate => "animate",
        SvgElementKind::AnimateColor => "animateColor",
        SvgElementKind::AnimateTransform => "animateTransform",
        SvgElementKind::AnimateMotion => "animateMotion",
        SvgElementKind::MPath => "mpath",
        SvgElementKind::Set => "set",
        SvgElementKind::Unknown(name) => name,
    }
}

fn update_svg_font_features(state: &mut PaintState) {
    let mut computed = crate::types::ComputedStyle::default();
    computed.font.font_kerning = state.font_kerning;
    let key = crate::fonts::variant_feature_key(&computed);
    let mut explicit = cosmic_text::FontFeatures::new();
    let kern = cosmic_text::FeatureTag::new(b"kern");
    let vkrn = cosmic_text::FeatureTag::new(b"vkrn");
    // Keep inherited non-kerning variants, then apply low-level settings last.
    if let Some(variants) = &state.font_variant_features {
        for feature in &variants.features {
            if feature.tag != kern && feature.tag != vkrn {
                explicit.set(feature.tag, feature.value);
            }
        }
    }
    if let Some(settings) = &state.font_explicit_features {
        for feature in &settings.features { explicit.set(feature.tag, feature.value); }
    }
    let explicit = (!explicit.features.is_empty()).then(|| Arc::new(explicit));
    state.font_features = if key.is_empty() { explicit }
        else { Some(crate::fonts::compile_variant_features(key, explicit).features) };
}

/// SVG 2 §presentation attributes: a `<length>` in a presentation attribute
/// may be a unitless number (user units). Gives bare nonzero numbers inside
/// basic-shape functions a `px` unit so the CSS grammar accepts them
/// (`clip-path="circle(25% at 50 50)"`, WPT `clip-path-viewBox-1d`). Strings
/// (`path('…')`, `shape()` commands) are left alone.
fn presentation_shape_lengths(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if !["circle(", "ellipse(", "inset(", "polygon(", "xywh(", "rect("].iter().any(|name| lower.contains(name)) {
        return value.to_string();
    }
    if !value.is_ascii() || lower.contains("path(") || lower.contains("shape(") || value.contains(['\'', '"']) {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 8);
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        let starts_token = index == 0 || matches!(bytes[index - 1], b' ' | b'\t' | b'\n' | b'(' | b',' | b'/');
        if starts_token && (byte.is_ascii_digit() || byte == b'.' || byte == b'-' || byte == b'+') {
            let end = bytes[index..].iter().position(|b| matches!(b, b' ' | b'\t' | b'\n' | b')' | b',' | b'/'))
                .map_or(bytes.len(), |offset| index + offset);
            let token = &value[index..end];
            out.push_str(token);
            if token.parse::<f32>().is_ok_and(|number| number != 0.0) { out.push_str("px"); }
            index = end;
            continue;
        }
        out.push(byte as char);
        index += 1;
    }
    out
}

fn apply_paint_attr(state: &mut PaintState, name: &str, value: &str) {
    let _scheme = crate::css::value_parse::enter_used_color_scheme(state.dark_scheme);
    match name {
        "path-length" => {
            let resolved = resolve_var_references(value, &state.custom_props);
            let keyword = |word| crate::css::syntax::keyword_eq(resolved.trim(), word);
            if keyword("inherit") {
                state.path_length = state.inherited_path_length.clone();
            } else if keyword("initial") || keyword("unset") {
                state.path_length = None;
            } else if let Some(length) = crate::css::svg_props::parse_path_length(&resolved) {
                state.path_length = length;
            }
        }
        "tab-size" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |word| crate::css::syntax::keyword_eq(&value, word);
            if let Some(size) = if keyword("inherit") || keyword("unset") { Some(state.inherited_tab_size.clone()) }
                else if keyword("initial") { Some(crate::types::TabSize::INITIAL) }
                else { crate::css::value_parse::parse_tab_size(&value) } { state.tab_size = size; }
        }
        "white-space" | "white-space-collapse" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |word| crate::css::syntax::keyword_eq(&value, word);
            let whitespace = if keyword("inherit") || keyword("unset") {
                Some(state.inherited_white_space)
            } else if keyword("initial") {
                Some(crate::types::WhiteSpace::Normal)
            } else if name == "white-space" {
                crate::css::rule::parse_white_space_keyword(&value)
            } else {
                crate::css::rule::parse_white_space_collapse(&value).map(|collapse|
                    crate::types::WhiteSpace { collapse, ..state.white_space })
            };
            if let Some(whitespace) = whitespace {
                if name == "white-space-collapse" {
                    state.white_space.collapse = whitespace.collapse;
                } else { state.white_space = whitespace; }
                state.css_white_space = true;
            }
        }
        "font-kerning" => {
            let value = resolve_var_references(value, &state.custom_props);
            if crate::css::syntax::keyword_eq(&value, "inherit") || crate::css::syntax::keyword_eq(&value, "unset") {
                state.font_kerning = state.inherited_font_kerning;
            } else if crate::css::syntax::keyword_eq(&value, "initial") {
                state.font_kerning = webcanvas::canvas::FontKerning::Auto;
            } else {
                let mut computed = crate::types::ComputedStyle::default();
                computed.font.font_kerning = state.font_kerning;
                (crate::css::property_defs::get(crate::css::properties::PropertyId::FontKerning).apply)(
                    &mut computed, &value);
                state.font_kerning = computed.font.font_kerning;
            }
            update_svg_font_features(state);
        }
        "font-feature-settings" => {
            let value = resolve_var_references(value, &state.custom_props);
            if crate::css::syntax::keyword_eq(&value, "inherit") || crate::css::syntax::keyword_eq(&value, "unset") {
                state.font_explicit_features = state.inherited_font_explicit_features.clone();
            } else if crate::css::syntax::keyword_eq(&value, "initial") {
                state.font_explicit_features = None;
            } else {
                let Some(settings) = crate::css::font::parse_feature_settings_checked(&value) else { return; };
                let mut features = cosmic_text::FontFeatures::new();
                for (tag, value) in crate::css::font::computed_font_settings(settings) {
                    let tag: [u8; 4] = tag.as_bytes().try_into().expect("checked OpenType tag");
                    features.set(cosmic_text::FeatureTag::new(&tag), value);
                }
                state.font_explicit_features = (!features.features.is_empty()).then(|| Arc::new(features));
            }
            update_svg_font_features(state);
        }
        "font-synthesis" | "font-synthesis-weight" | "font-synthesis-style"
        | "font-synthesis-small-caps" | "font-synthesis-position" => {
            let value = resolve_var_references(value, &state.custom_props);
            let id = crate::css::properties::resolve(name);
            let mut computed = crate::types::ComputedStyle::default();
            let policy = state.font_request.synthesis;
            computed.font.font_synthesis_weight = policy.weight;
            computed.font.font_synthesis_style = policy.style;
            computed.font.font_synthesis_small_caps = policy.small_caps;
            computed.font.font_synthesis_position = policy.position;
            let inherited = state.inherited_font_request.synthesis;
            let mut source = crate::types::ComputedStyle::default();
            if crate::css::syntax::keyword_eq(&value, "inherit")
                || crate::css::syntax::keyword_eq(&value, "unset")
                || crate::css::syntax::keyword_eq(&value, "revert") {
                source.font.font_synthesis_weight = inherited.weight;
                source.font.font_synthesis_style = inherited.style;
                source.font.font_synthesis_small_caps = inherited.small_caps;
                source.font.font_synthesis_position = inherited.position;
            }
            let definition = crate::css::property_defs::get(id);
            if ["inherit", "unset", "initial", "revert"].iter()
                .any(|keyword| crate::css::syntax::keyword_eq(&value, keyword)) {
                if definition.longhands.is_empty() {
                    (definition.copy)(&mut computed, &source);
                } else {
                    for longhand in definition.longhands {
                        (crate::css::property_defs::get(*longhand).copy)(&mut computed, &source);
                    }
                }
            } else {
                (definition.apply)(&mut computed, &value.to_ascii_lowercase());
            }
            state.font_request.synthesis = computed.font_synthesis();
        }
        "fill" => set_state_paint(state, value, false),
        "color-scheme" => {
            let value = resolve_var_references(value, &state.custom_props);
            // `inherit`/`unset` keep the parent's scheme; `initial` is `normal`.
            if crate::css::syntax::keyword_eq(&value, "initial") {
                state.dark_scheme = false;
            } else if !crate::css::syntax::keyword_eq(&value, "inherit")
                && !crate::css::syntax::keyword_eq(&value, "unset") {
                state.dark_scheme = crate::css::value_parse::used_dark_scheme(&value,
                    crate::css::color_scheme_preference());
            }
        }
        "stroke" => set_state_paint(state, value, true),
        "mask" => state.mask = Some(resolve_var_references(value, &state.custom_props)),
        "clip-path" => state.clip_path = Some(resolve_var_references(value, &state.custom_props)),
        "image-rendering" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("inherit") || keyword("unset") {
                state.image_rendering = state.inherited_image_rendering;
            } else if keyword("initial") {
                state.image_rendering = crate::types::ImageRendering::Auto;
            } else if let Some(mode) = crate::types::ImageRendering::parse(&value) {
                state.image_rendering = mode;
            }
        }
        "color" => {
            if let Some(color) = parse_svg_color(value, &state.custom_props) {
                state.current_color = color;
            }
        }
        "display" => {
            if let crate::types::CssValue::Display(display) = crate::css::rule::pre_parse_value(
                crate::css::properties::PropertyId::Display,
                &resolve_var_references(value, &state.custom_props).trim().to_ascii_lowercase(),
            ) {
                state.displayed = display != crate::types::Display::None;
            }
        }
        "visibility" => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("hidden") || value.eq_ignore_ascii_case("collapse") {
                state.visible = false;
            } else if value.eq_ignore_ascii_case("visible") {
                state.visible = true;
            }
        }
        "overflow" => {
            // SVG 1.1 §14.3.3 (kept by SVG 2): on an SVG viewport element `auto`
            // shows the overflow, as `visible` does; `scroll` clips.
            let value = value.trim();
            state.overflow_visible = value.eq_ignore_ascii_case("visible") || value.eq_ignore_ascii_case("auto");
        }
        "stroke-width" => {
            if let Some(v) = resolve_svg_length(value, LengthAxis::Normalized, state) {
                state.stroke_width = v.max(0.0);
            }
        }
        "stroke-linecap" => {
            state.stroke_linecap = match value.trim() {
                "round" => LineCap::Round,
                "square" => LineCap::Square,
                _ => LineCap::Butt,
            };
        }
        "stroke-linejoin" => {
            state.stroke_linejoin = match value.trim() {
                "round" => LineJoin::Round,
                "bevel" => LineJoin::Bevel,
                "miter-clip" | "miterclip" => LineJoin::MiterClip,
                _ => LineJoin::Miter,
            };
        }
        "stroke-miterlimit" => {
            if let Some(v) = number(value) {
                state.stroke_miterlimit = v.max(1.0);
            }
        }
        "stroke-dasharray" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("inherit") || keyword("unset") {
                state.stroke_dasharray = state.inherited_dasharray.clone();
            } else if keyword("initial") {
                state.stroke_dasharray = None;
            } else if let Some(values) = crate::css::svg_stroke::parse_dasharray(&value) {
                state.stroke_dasharray = (!values.is_empty()).then_some(values);
            }
        }
        "stroke-dashoffset" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("inherit") || keyword("unset") {
                state.stroke_dashoffset = state.inherited_dashoffset.clone();
            } else if keyword("initial") {
                state.stroke_dashoffset = crate::types::CssLength::Zero;
            } else if let Some(v) = crate::css::svg_stroke::parse_distance(&value, false) {
                state.stroke_dashoffset = v;
            }
        }
        "vector-effect" => {
            state.non_scaling_stroke = value.trim().eq_ignore_ascii_case("non-scaling-stroke");
        }
        "fill-rule" => {
            state.fill_rule = if value.trim().eq_ignore_ascii_case("evenodd") {
                FillRule::EvenOdd
            } else {
                FillRule::Winding
            };
        }
        "clip-rule" => {
            state.clip_rule = if value.trim().eq_ignore_ascii_case("evenodd") {
                FillRule::EvenOdd
            } else {
                FillRule::Winding
            };
        }
        "mask-type" => {
            let value = resolve_var_references(value, &state.custom_props);
            if crate::css::syntax::keyword_eq(&value, "inherit") {
                state.mask_type = state.inherited_mask_type;
            } else if crate::css::syntax::keyword_eq(&value, "initial")
                || crate::css::syntax::keyword_eq(&value, "unset") {
                state.mask_type = MaskType::Luminance;
            } else if let Some(value) = crate::types::SvgMaskType::parse(&value) {
                state.mask_type = match value {
                    crate::types::SvgMaskType::Alpha => MaskType::Alpha,
                    crate::types::SvgMaskType::Luminance => MaskType::Luminance,
                };
            }
        }
        "stop-color" => {
            if let Some(color) = parse_svg_color(value, &state.custom_props) {
                state.stop_color = color;
            }
        }
        "stop-opacity" => {
            if let Some(v) = number(value) {
                state.stop_opacity = v.clamp(0.0, 1.0);
            }
        }
        "color-interpolation" => {
            let value = resolve_var_references(value, &state.custom_props);
            if crate::css::syntax::keyword_eq(&value, "initial") {
                state.color_interpolation = crate::types::SvgFilterColorInterpolation::Srgb;
            } else if let Some(value) = crate::types::SvgFilterColorInterpolation::parse(&value) {
                state.color_interpolation = value;
            }
        }
        "color-interpolation-filters" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("inherit") || keyword("unset") {
                state.filter_color_space = state.inherited_filter_color_space;
            } else if keyword("initial") {
                state.filter_color_space = crate::types::SvgFilterColorInterpolation::default();
            } else if let Some(value) = crate::types::SvgFilterColorInterpolation::parse(&value) {
                state.filter_color_space = value;
            }
        }
        "flood-color" => {
            let value = resolve_var_references(value, &state.custom_props);
            state.flood_color_current = value.to_ascii_lowercase().contains("currentcolor");
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("inherit") {
                state.flood_color = Some(state.inherited_flood_color);
            } else if keyword("initial") || keyword("unset") {
                state.flood_color = Some(Color::BLACK);
            } else if keyword("currentcolor") {
                state.flood_color = None;
            } else if let Some(color) = parse_color(&value) {
                state.flood_color = Some(color);
            }
        }
        "lighting-color" => {
            let value = resolve_var_references(value, &state.custom_props);
            state.lighting_color_current = value.to_ascii_lowercase().contains("currentcolor");
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("initial") || keyword("unset") {
                state.lighting_color = Some(Color::WHITE);
            } else if keyword("currentcolor") {
                state.lighting_color = None;
            } else if keyword("inherit") {
                state.lighting_color = Some(state.inherited_lighting_color);
            } else if let Some(color) = parse_color(&value) {
                state.lighting_color = Some(color);
            }
        }
        "flood-opacity" => {
            let value = resolve_var_references(value, &state.custom_props);
            let keyword = |expected| crate::css::syntax::keyword_eq(&value, expected);
            if keyword("inherit") {
                state.flood_opacity = state.inherited_flood_opacity;
            } else if keyword("initial") || keyword("unset") {
                state.flood_opacity = 1.0;
            } else if let Some(alpha) = crate::css::calc::parse_alpha_value(&value) {
                state.flood_opacity = alpha;
            }
        }
        "paint-order" => {
            (state.paint_order, state.markers_at) = parse_paint_order(value);
        }
        // SVG 2 §11.6.4 `marker-start`/`-mid`/`-end` (inherited) and the
        // `marker` shorthand, which sets all three.
        "marker-start" | "marker-mid" | "marker-end" | "marker" => {
            let value = resolve_var_references(value, &state.custom_props);
            let value = value.trim();
            let keyword = |word| crate::css::syntax::keyword_eq(value, word);
            let reference: Option<Option<Arc<str>>> = if keyword("none") || keyword("initial") || keyword("unset") {
                Some(None)
            } else if keyword("inherit") {
                None
            } else {
                parse_url_reference(value).map(|id| Some(Arc::from(id)))
            };
            if let Some(reference) = reference {
                let slots = match name {
                    "marker-start" => 0..1,
                    "marker-mid" => 1..2,
                    "marker-end" => 2..3,
                    _ => 0..3,
                };
                for slot in slots { state.markers[slot] = reference.clone(); }
            }
        }
        "opacity" => {
            if let Some(v) = number(value) {
                state.opacity = v.clamp(0.0, 1.0);
            }
        }
        "fill-opacity" => {
            if let (Some(fill), Some(v)) = (state.fill.take(), number(value)) {
                state.fill = Some(with_source_alpha(fill, v));
            }
        }
        "stroke-opacity" => {
            if let (Some(stroke), Some(v)) = (state.stroke.take(), number(value)) {
                state.stroke = Some(with_source_alpha(stroke, v));
            }
        }
        "font-size" => {
            let substituted;
            let value = if crate::css::apply::contains_var_function(value) {
                substituted = resolve_var_references(value, &state.custom_props);
                substituted.as_str()
            } else { value };
            if crate::css::syntax::keyword_eq(value, "inherit")
                || crate::css::syntax::keyword_eq(value, "unset") {
                state.font_size = state.inherited_font_size;
                return;
            }
            let value = if crate::css::syntax::keyword_eq(value, "initial") { "medium" } else { value };
            let size = crate::css::parse_font_size_checked(value)
                .map(|size| size.resolve_vp(state.inherited_font_size, state.inherited_font_size,
                    state.root_font_size, state.viewport_width, state.viewport_height).max(0.0))
                .or_else(|| value.trim().parse::<f32>().ok());
            if let Some(size) = size.filter(|size| size.is_finite() && *size >= 0.0) {
                state.font_size = size;
            }
        }
        "font-family" => {
            let family = value.trim();
            if !family.is_empty() {
                state.font_family = family.to_string();
            }
        }
        "font-weight" => {
            let value = resolve_var_references(value, &state.custom_props);
            let inherited = crate::types::FontWeight::Value(state.inherited_font_request.weight.0);
            let parsed = if crate::css::syntax::keyword_eq(&value, "bolder") {
                Some(crate::css::font::relative_bolder(inherited))
            } else if crate::css::syntax::keyword_eq(&value, "lighter") {
                Some(crate::css::font::relative_lighter(inherited))
            } else if crate::css::syntax::keyword_eq(&value, "inherit") || crate::css::syntax::keyword_eq(&value, "unset") {
                Some(inherited)
            } else if crate::css::syntax::keyword_eq(&value, "initial") {
                Some(crate::types::FontWeight::Normal)
            } else { crate::css::font::parse_absolute_font_weight(&value) };
            let Some(weight) = parsed else { return; };
            state.font_request.weight = cosmic_text::Weight(weight.value());
            state.font_weight = if weight.is_bold() {
                FontWeight::Bold
            } else {
                FontWeight::Normal
            };
        }
        "font-style" => {
            let value = resolve_var_references(value, &state.custom_props);
            let style = if crate::css::syntax::keyword_eq(&value, "inherit") || crate::css::syntax::keyword_eq(&value, "unset") {
                state.inherited_font_request.style
            } else if crate::css::syntax::keyword_eq(&value, "initial") {
                cosmic_text::Style::Normal
            } else {
                let crate::types::CssValue::FontStyle(style) = crate::css::rule::pre_parse_value(
                    crate::css::properties::PropertyId::FontStyle, &value) else { return; };
                match style {
                    crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
                    crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
                    crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
                }
            };
            state.font_request.style = style;
            state.font_style = if style != cosmic_text::Style::Normal {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            };
        }
        "letter-spacing" => {
            let value = value.trim();
            state.letter_spacing = if value.eq_ignore_ascii_case("normal") {
                0.0
            } else {
                resolve_svg_length(value, LengthAxis::X, state).unwrap_or(state.letter_spacing)
            };
        }
        "word-spacing" => {
            let value = value.trim();
            state.word_spacing = if value.eq_ignore_ascii_case("normal") {
                0.0
            } else {
                resolve_svg_length(value, LengthAxis::X, state).unwrap_or(state.word_spacing)
            };
        }
        "text-anchor" => {
            state.text_align = match value.trim() {
                "middle" => TextAlign::Center,
                "end" => TextAlign::End,
                _ => TextAlign::Start,
            };
        }
        "text-transform" => {
            if let Some((case, extra)) = crate::css::case_mapping::parse_text_transform(value) {
                state.text_transform = crate::css::case_mapping::TextTransformSpec::from_parts(
                    case, extra, crate::css::case_mapping::CaseLanguage::None);
            }
        }
        "direction" => {
            state.direction = match value.trim().to_ascii_lowercase().as_str() {
                "rtl" => Direction::RTL,
                _ => Direction::LTR,
            };
        }
        "dominant-baseline" | "alignment-baseline" => {
            state.text_baseline = match value.trim() {
                "text-before-edge" | "text-top" => TextBaseline::Top,
                "hanging" => TextBaseline::Hanging,
                "middle" | "central" => TextBaseline::Middle,
                "text-after-edge" | "text-bottom" => TextBaseline::Bottom,
                "ideographic" => TextBaseline::Ideographic,
                _ => TextBaseline::Alphabetic,
            };
        }
        "baseline-shift" => {
            let value = value.trim();
            state.baseline_shift = if value.eq_ignore_ascii_case("sub") {
                state.font_size * 0.2
            } else if value.eq_ignore_ascii_case("super") {
                -state.font_size * 0.35
            } else {
                resolve_svg_length(value, LengthAxis::Y, state).unwrap_or(0.0)
            };
        }
        _ => {}
    }
}

/// A `fill` (`stroke == false`) or `stroke` declaration on the state.
fn set_state_paint(state: &mut PaintState, value: &str, stroke: bool) {
    if set_context_paint(state, value, stroke) { return; }
    let paint = parse_svg_paint(value, state.current_color, &state.custom_props);
    state.paint_follows_current_color[stroke as usize] = crate::css::syntax::keyword_eq(value.trim(), "currentcolor");
    if stroke {
        state.stroke = paint;
        state.stroke_context = None;
    } else {
        state.fill = paint;
        state.fill_context = None;
    }
}

/// SVG 2 §13.4: `context-fill`/`context-stroke` take the context element's
/// fill/stroke (`none` without a context element). Returns whether
/// `value` was one of them.
fn set_context_paint(state: &mut PaintState, value: &str, stroke: bool) -> bool {
    let resolved;
    let value = if value.contains("var(") {
        resolved = resolve_var_references(value, &state.custom_props);
        resolved.trim()
    } else { value.trim() };
    let context = if crate::css::syntax::keyword_eq(value, "context-fill") {
        state.context_fill.clone()
    } else if crate::css::syntax::keyword_eq(value, "context-stroke") {
        state.context_stroke.clone()
    } else {
        return false;
    };
    let paint = context.as_ref().and_then(|context| match (&context.paint, context.current_color) {
        (Some(PaintSource::Color(color)), Some(context_color)) => {
            // The context's `currentcolor`, with the opacity its
            // `fill-opacity`/`stroke-opacity` applied, in this element's `color`.
            let opacity = if context_color.a == 0 { 1.0 } else { color.a as f32 / context_color.a as f32 };
            Some(PaintSource::Color(with_alpha(state.current_color, opacity)))
        }
        (paint, _) => paint.clone(),
    });
    state.paint_follows_current_color[stroke as usize] = false;
    if stroke {
        state.stroke = paint;
        state.stroke_context = context;
    } else {
        state.fill = paint;
        state.fill_context = context;
    }
    true
}

/// The context paints for content painted on behalf of a context element
/// (a `<use>`'s instance, a marked shape's markers) with `state`, whose
/// object bounding box is `bbox` (computed only when a paint server needs
/// it) in the user space that `transform` maps to the device.
fn context_paints(state: &PaintState, transform: Transform, bbox: impl FnOnce() -> Option<tiny_skia::Rect>)
    -> (Option<Arc<ContextPaint>>, Option<Arc<ContextPaint>>)
{
    // A context element whose own paint is a context paint (a marked path
    // inside a marker's content, painted with `context-fill`) passes that
    // context on: the server keeps the original element's box and user
    // space (WPT svg `paint-context-006`, a marker in a marker).
    let own_server = |paint: &Option<PaintSource>, context: &Option<Arc<ContextPaint>>|
        matches!(paint, Some(PaintSource::Url(..))) && context.is_none();
    let needs_box = own_server(&state.fill, &state.fill_context) || own_server(&state.stroke, &state.stroke_context);
    let bbox = if needs_box { bbox().map(PathBuilder::from_rect) } else { None };
    let current = |index: usize| state.paint_follows_current_color[index].then_some(state.current_color);
    let fill = state.fill_context.clone().unwrap_or_else(|| Arc::new(ContextPaint {
        paint: state.fill.clone(), bbox: bbox.clone(), transform, current_color: current(0) }));
    let stroke = state.stroke_context.clone().unwrap_or_else(|| Arc::new(ContextPaint {
        paint: state.stroke.clone(), bbox, transform, current_color: current(1) }));
    (Some(fill), Some(stroke))
}

/// A paint resolved from a context paint server: the server is built on the
/// context element's box, and its shader maps from the context element's
/// user space into the painted element's (`transform` is the painted
/// element's user-to-device transform).
fn context_server<'p>(context: Option<&'p Arc<ContextPaint>>, source: &PaintSource, path: &'p Path,
    transform: Transform) -> (&'p Path, Option<Transform>)
{
    match (context, source) {
        (Some(context), PaintSource::Url(..)) => match (&context.bbox, checked_invert(transform)) {
            (Some(bbox), Some(inverse)) => (bbox, Some(context.transform.post_concat(inverse))),
            _ => (path, None),
        },
        _ => (path, None),
    }
}

/// A URL fragment percent-decoded (URL Standard §4.4 percent-decode, as
/// UTF-8); a malformed escape stays literal, invalid UTF-8 keeps the
/// fragment as written.
pub(crate) fn decode_fragment(fragment: &str) -> Cow<'_, str> {
    if !fragment.contains('%') { return Cow::Borrowed(fragment); }
    let bytes = fragment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[at] == b'%' && at + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[at + 1]), hex(bytes[at + 2]))
        {
            out.push((hi * 16 + lo) as u8);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).map_or(Cow::Borrowed(fragment), Cow::Owned)
}

/// A paint `url()` reference as the id index keys it: `id` percent-decoded,
/// or `source#id` with only the fragment decoded (`collect_external_ids`).
fn decode_reference(reference: &str) -> String {
    match reference.rsplit_once('#') {
        Some((source, fragment)) if !source.is_empty() => format!("{source}#{}", decode_fragment(fragment)),
        _ => decode_fragment(reference).into_owned(),
    }
}

fn parse_svg_paint(
    value: &str,
    current_color: Color,
    custom_props: &crate::types::var_map::VarMap,
) -> Option<PaintSource> {
    let resolved;
    let value = if value.contains("var(") {
        resolved = resolve_var_references(value, custom_props);
        resolved.trim()
    } else {
        value.trim()
    };
    if value.eq_ignore_ascii_case("none") {
        None
    } else if value.eq_ignore_ascii_case("currentColor") {
        Some(PaintSource::Color(current_color))
    } else if let Some((id, fallback)) = parse_paint_url(value, current_color, custom_props) {
        // Percent-decoded before the ID lookup (WPT svg/pservers
        // `percent-encoded-fragment-fill-stroke`).
        Some(PaintSource::Url(decode_reference(id), fallback, 1.0))
    } else {
        parse_svg_color(value, custom_props)
            .or_else(|| crate::css::value_parse::parse_color_with_current_color(value, current_color))
            .map(PaintSource::Color)
    }
}

/// The used `background-color` of an SVG image's root element from its
/// style rules and `style` attribute; a `background` shorthand contributes
/// its color component.
fn svg_root_background(
    root: &SvgNode,
    styles: &[CssRule],
    target_id: Option<&str>,
    custom_props: &crate::types::var_map::VarMap,
) -> Option<Color> {
    let mut matches: Vec<(u32, usize, &CssRule)> = styles.iter().enumerate()
        .filter(|(_, rule)| rule_matches_svg_node(rule, root, &[], target_id))
        .map(|(index, rule)| (rule.specificity, index, rule))
        .collect();
    matches.sort_by_key(|(specificity, index, _)| (*specificity, *index));
    let (inline, inline_important) = root.attr("style")
        .map(parse_declarations_important)
        .unwrap_or_default();
    let mut color = None;
    let mut take = |declarations: &Declarations| {
        for (name, value) in declarations {
            let name = name.trim();
            if name.eq_ignore_ascii_case("background-color") {
                color = parse_svg_color(value.trim(), custom_props);
            } else if name.eq_ignore_ascii_case("background") {
                let value = resolve_var_references(value, custom_props);
                let value = value.trim();
                // The color is the final layer's optional component; try the
                // whole value, then each top-level token.
                color = parse_color(value).or_else(|| {
                    let mut depth = 0i32;
                    let mut start = 0;
                    let mut found = None;
                    for (at, ch) in value.char_indices().chain(std::iter::once((value.len(), ' '))) {
                        match ch {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            ch if ch.is_whitespace() && depth == 0 => {
                                let token = &value[start..at];
                                if !token.is_empty() && !token.contains("url(")
                                    && let Some(parsed) = parse_color(token) { found = Some(parsed); }
                                start = at + ch.len_utf8();
                            }
                            _ => {}
                        }
                    }
                    found
                });
            }
        }
    };
    for (_, _, rule) in &matches { take(&rule.declarations); }
    take(&inline);
    for (_, _, rule) in &matches { take(&rule.important_declarations); }
    take(&inline_important);
    color.filter(|color| color.a > 0)
}

fn parse_svg_color(value: &str, custom_props: &crate::types::var_map::VarMap) -> Option<Color> {
    if value.contains("var(") {
        let resolved = resolve_var_references(value, custom_props);
        parse_color(resolved.trim())
    } else {
        parse_color(value)
    }
}

fn is_svg_filter_node(node: &SvgNode) -> bool {
    svg_tag_name(node).eq_ignore_ascii_case("filter")
}

/// The `<filter>` whose primitives `filter` uses: itself, or, when it has
/// none, the filter its `href` names (`href` over `xlink:href`, SVG 2
/// §16.1.4), followed through a chain (SVG 1.1 §15.3 filter `xlink:href`;
/// WPT svg/linking `href-filter-element`).
fn filter_template<'a>(filter: &'a SvgNode, ids: &HashMap<String, &'a SvgNode>) -> &'a SvgNode {
    let mut current = filter;
    for _ in 0..8 {
        if current.children.iter().any(supported_filter_primitive) { break; }
        let Some(next) = href_id(current).and_then(|id| ids.get(id).copied())
            .filter(|next| is_svg_filter_node(next) && !std::ptr::eq(*next, filter)) else { break };
        current = next;
    }
    if current.children.iter().any(supported_filter_primitive) { current } else { filter }
}

fn apply_svg_filter<'a>(
    pixmap: &mut Pixmap,
    filter: &'a SvgNode,
    target_node: &SvgNode,
    state: &PaintState,
    transform: Transform,
    styles: &[CssRule],
    ancestors: &[&'a SvgNode],
) {
    apply_svg_filter_tainted(pixmap, filter, target_node, state, transform, styles, ancestors, false);
}

/// `source_tainted`: SourceGraphic carries tainted pixels (an earlier CSS
/// `drop-shadow()` in the chain used `currentcolor`).
#[allow(clippy::too_many_arguments)]
fn apply_svg_filter_tainted<'a>(
    pixmap: &mut Pixmap,
    filter: &'a SvgNode,
    target_node: &SvgNode,
    state: &PaintState,
    transform: Transform,
    styles: &[CssRule],
    ancestors: &[&'a SvgNode],
    source_tainted: bool,
) {
    let _profile = crate::profile::span(crate::profile::Phase::SvgFilterGraph);
    let (definition, definition_path, definition_dom) =
        resource_definition_state(filter, state, styles, ancestors);
    // `em` in the filter region resolves against the `<filter>`'s own font.
    let filter_region = filter_region_rect(filter, target_node, state, definition.font_size);
    if filter_region.is_none() {
        pixmap.fill(tiny_skia::Color::TRANSPARENT);
        return;
    }
    let source = FilterResult {
        image: Arc::new(FilterImage::Borrowed(pixmap)),
        region: filter_region,
        color_space: FilterColorSpace::Srgb,
        tainted: source_tainted,
    };
    let mut current = source.clone();
    let mut source_alpha = None;
    let mut results: HashMap<&str, FilterResult<'_>> = HashMap::new();
    let last_uses = filter_input_last_uses(filter);
    let mut retire_at = vec![Vec::new(); filter.children.len()];
    for (&name, &index) in &last_uses { retire_at[index].push(name); }
    let primitive_state = filter_primitive_state(filter, target_node, state);

    for (child_index, child) in filter.children.iter().enumerate() {
        if !supported_filter_primitive(child) { continue; }
        let tag = svg_tag_name(child);
        let paint_state = state_for_node(child, definition.clone(), styles, &definition_path,
            definition_dom.and_then(|dom| svg_dom_child(dom, child_index)));
        let turbulence = is_turbulence_primitive(child);
        let mut next = if turbulence || matches!(child.kind, SvgElementKind::FeFlood | SvgElementKind::FeImage | SvgElementKind::FeMerge) {
            current.clone()
        } else {
            filter_input_named(child.attr("in"), &source, &current, &results, &mut source_alpha)
        };
        let mut second = matches!(child.kind, SvgElementKind::FeComposite | SvgElementKind::FeBlend | SvgElementKind::FeDisplacementMap)
            .then(|| filter_input_named(child.attr("in2"), &source, &current, &results, &mut source_alpha));
        let mut merge_inputs: Vec<_> = if matches!(child.kind, SvgElementKind::FeMerge) {
            child.children.iter().filter(|child| matches!(child.kind, SvgElementKind::FeMergeNode))
                .map(|child| filter_input_named(child.attr("in"), &source, &current, &results, &mut source_alpha)).collect()
        } else { Vec::new() };
        let default_region = match child.kind {
            _ if turbulence => filter_region,
            SvgElementKind::FeFlood | SvgElementKind::FeImage | SvgElementKind::FeTile => filter_region,
            SvgElementKind::FeMerge if merge_inputs.is_empty() => filter_region,
            SvgElementKind::FeMerge => merge_inputs.iter().fold(None, |region, input|
                union_filter_regions(region, input.region)),
            _ => union_filter_regions(next.region, second.as_ref().and_then(|input| input.region)),
        };
        let output_region = filter_primitive_region(child, filter, target_node, state, default_region)
            .and_then(|region| intersect_filter_regions(region, filter_region.unwrap()));
        // An unaliased previous result can be mutated in place. Named results
        // needed by later branches keep their immutable buffer through COW.
        drop(current);
        for &name in &retire_at[child_index] {
            results.remove(name);
            if name == "SourceAlpha" { source_alpha = None; }
        }
        // Non-color primitives preserve their input space. Displacement converts
        // only the map (in2), and its output retains the primary input's space.
        let color_space = FilterColorSpace::from(paint_state.filter_color_space);
        if output_region.is_some() {
            if matches!(child.kind, SvgElementKind::FeDisplacementMap) {
                second.as_mut().unwrap().convert_to(color_space);
            } else if !turbulence && !matches!(child.kind, SvgElementKind::FeOffset | SvgElementKind::FeImage
                | SvgElementKind::FeTile | SvgElementKind::FeFlood)
                && !(matches!(child.kind, SvgElementKind::FeGaussianBlur)
                    && filter_std_deviations(child) == (0.0, 0.0)) {
                if !matches!(child.kind, SvgElementKind::FeMerge) { next.convert_to(color_space); }
                if let Some(second) = &mut second { second.convert_to(color_space); }
                for input in &mut merge_inputs { input.convert_to(color_space); }
            }
        }
        if output_region.is_none() {
            if let Some(empty) = Pixmap::new(pixmap.width(), pixmap.height()) { next.replace_image(empty); }
        } else if tag.eq_ignore_ascii_case("feGaussianBlur") {
            // Deviations are in primitive units (fractions of the bounding
            // box under objectBoundingBox), then scaled to device pixels.
            let (mut std_x, mut std_y) = filter_std_deviations(child);
            if filter.attr("primitiveUnits").is_some_and(|units| units.trim() == "objectBoundingBox")
                && let Some(bounds) = filter_target_bbox(target_node, state) {
                std_x *= bounds.width();
                std_y *= bounds.height();
            }
            std_x *= (transform.sx * transform.sx + transform.ky * transform.ky).sqrt();
            std_y *= (transform.kx * transform.kx + transform.sy * transform.sy).sqrt();
            if std_x > 0.0 || std_y > 0.0 {
                super::filter_blur::blur_axes(next.as_pixmap_mut(), std_x, std_y);
            }
        } else if tag.eq_ignore_ascii_case("feOffset") {
            let (dx, dy) = filter_primitive_offset(child, 0.0, filter, target_node, state, &primitive_state, transform);
            if dx != 0.0 || dy != 0.0 {
                if let Some(output) = offset_filter_pixmap(next.as_pixmap(), dx, dy) {
                    next.replace_image(output);
                }
            }
        } else if tag.eq_ignore_ascii_case("feDropShadow") {
            let (dx, dy) = filter_primitive_offset(child, 2.0, filter, target_node, state, &primitive_state, transform);
            let std_dev = filter_std_deviation(child).unwrap_or(2.0) * transform_scale(transform);
            crate::canvas::effects::drop_shadow(
                next.as_pixmap_mut(),
                dx,
                dy,
                std_dev,
                color_space.color_from_srgb(flood_color(&paint_state)),
            );
        } else if tag.eq_ignore_ascii_case("feFlood") {
            next.replace_image(flood_pixmap(pixmap.width(), pixmap.height(), flood_color(&paint_state)));
            next.color_space = FilterColorSpace::Srgb;
        } else if tag.eq_ignore_ascii_case("feComposite") {
            next.replace_image(composite_filter_pixmaps(next.as_pixmap(), second.as_ref().unwrap().as_pixmap(), child));
        } else if tag.eq_ignore_ascii_case("feBlend") {
            next.replace_image(blend_filter_pixmaps(second.as_ref().unwrap().as_pixmap(), next.as_pixmap(), child.attr("mode").unwrap_or("normal")));
        } else if tag.eq_ignore_ascii_case("feDisplacementMap") {
            // §fedisplacemnentmap-restrictions: a tainted displacement map
            // (in2) is not used; the primitive passes `in` through.
            if !second.as_ref().unwrap().tainted {
                next.replace_image(displacement_map_filter_pixmap(next.as_pixmap(), second.as_ref().unwrap().as_pixmap(), child));
            }
        } else if tag.eq_ignore_ascii_case("feColorMatrix") {
            next.replace_image(color_matrix_filter_pixmap(
                next.as_pixmap(),
                child.attr("type").unwrap_or("matrix"),
                child.attr("values").unwrap_or(""),
            ));
        } else if tag.eq_ignore_ascii_case("feConvolveMatrix") {
            next.replace_image(convolve_matrix_filter_pixmap(next.as_pixmap(), child));
        } else if tag.eq_ignore_ascii_case("feComponentTransfer") {
            next.replace_image(component_transfer_filter_pixmap(next.as_pixmap(), child));
        } else if tag.eq_ignore_ascii_case("feMorphology") {
            next.replace_image(morphology_filter_pixmap(next.as_pixmap(), child, &primitive_state));
        } else if tag.eq_ignore_ascii_case("feImage")
            && svg_href_value(child).is_some_and(|href| href.trim().starts_with('#')) {
            let subregion = filter_primitive_region(child, filter, target_node, state, filter_region);
            let image = feimage_element_pixmap(child, filter, state, subregion, transform, styles, ancestors,
                pixmap.width(), pixmap.height())
                .or_else(|| Pixmap::new(pixmap.width(), pixmap.height()));
            if let Some(image) = image { next.replace_image(image); next.color_space = FilterColorSpace::Srgb; }
        } else if tag.eq_ignore_ascii_case("feImage") {
            let image = filter_region.and_then(|region| image_filter_pixmap(
                child, filter, target_node, state, &paint_state, region, transform, pixmap.width(), pixmap.height(),
            ))
                .or_else(|| Pixmap::new(pixmap.width(), pixmap.height()));
            if let Some(image) = image { next.replace_image(image); next.color_space = FilterColorSpace::Srgb; }
        } else if tag.eq_ignore_ascii_case("feTile") {
            next.replace_image(tile_filter_pixmap(next.as_pixmap(), next.region, transform));
        } else if turbulence {
            let image = turbulence_filter_pixmap(child, filter, target_node, state, transform, output_region,
                pixmap.width(), pixmap.height());
            if let Some(image) = image.or_else(|| Pixmap::new(pixmap.width(), pixmap.height())) {
                next.replace_image(image);
            }
            next.color_space = color_space;
        } else if let Some(specular) = lighting_primitive_kind(child) {
            let image = lighting_filter_pixmap(next.as_pixmap(), child, specular, filter, target_node,
                state, &paint_state, transform, output_region, color_space);
            next.replace_image(image);
        } else if tag.eq_ignore_ascii_case("feMerge") {
            let Some(mut merged) = Pixmap::new(pixmap.width(), pixmap.height()) else {
                current = next;
                continue;
            };
            for input in &merge_inputs { composite_source_over(&mut merged, input.as_pixmap()); }
            next.replace_image(merged);
            next.color_space = color_space;
        }

        next.region = output_region;
        if next.region.is_some() { clip_filter_result(&mut next, transform); }
        // A primitive's result is tainted when any input is, or when it
        // paints a `currentcolor` flood (feFlood, feDropShadow).
        next.tainted = match child.kind {
            SvgElementKind::FeFlood => paint_state.flood_color_current,
            SvgElementKind::FeImage => false,
            SvgElementKind::FeMerge => merge_inputs.iter().any(|input| input.tainted),
            SvgElementKind::FeDisplacementMap => next.tainted,
            SvgElementKind::FeDropShadow => next.tainted || paint_state.flood_color_current,
            _ if turbulence => false,
            _ if lighting_primitive_kind(child).is_some() => next.tainted || paint_state.lighting_color_current,
            _ => next.tainted || second.as_ref().is_some_and(|input| input.tainted),
        };

        if let Some(name) = child.attr("result").filter(|name| !name.trim().is_empty()) {
            let name = name.trim();
            if last_uses.get(name).is_some_and(|&index| index > child_index) {
                results.insert(name, next.clone());
            }
        }
        current = next;
    }
    drop(results);
    drop(source_alpha);
    drop(source);
    current.convert_to(FilterColorSpace::Srgb);
    let output = match Arc::try_unwrap(current.image) {
        Ok(FilterImage::Owned(output)) => Some(output),
        Ok(FilterImage::Borrowed(_)) => None,
        Err(image) => Some(copy_filter_pixmap(image.as_pixmap())),
    };
    if let Some(output) = output { *pixmap = output; }
    if let Some(region) = filter_region.and_then(|rect|
        filter_rect_mask(rect, pixmap.width(), pixmap.height(), transform)) {
        apply_alpha_mask_to_pixmap(pixmap, region.data());
    }
}

/// `dx`/`dy` of `feOffset`/`feDropShadow` in device pixels. Under
/// `primitiveUnits="objectBoundingBox"` a plain number is a fraction of the
/// bounding box (WPT `effect-reference-obb-dimensions`); percentages already
/// resolve against it through `primitive_state`.
fn filter_primitive_offset(
    node: &SvgNode,
    default: f32,
    filter: &SvgNode,
    target: &SvgNode,
    state: &PaintState,
    primitive_state: &PaintState,
    transform: Transform,
) -> (f32, f32) {
    let bbox = filter.attr("primitiveUnits").is_some_and(|units| units.trim() == "objectBoundingBox")
        .then(|| filter_target_bbox(target, state)).flatten();
    let resolve = |name: &str, axis: LengthAxis, extent: Option<f32>| {
        let value = node.attr(name);
        match (value.map(str::trim).and_then(|value| value.parse::<f32>().ok()), extent) {
            (Some(fraction), Some(extent)) => fraction * extent,
            _ => attr_length(node, name, axis, primitive_state).unwrap_or(default),
        }
    };
    let dx = resolve("dx", LengthAxis::X, bbox.map(|bounds| bounds.width()));
    let dy = resolve("dy", LengthAxis::Y, bbox.map(|bounds| bounds.height()));
    // Offsets are vectors: the transform's linear part maps them.
    (transform.sx * dx + transform.kx * dy, transform.ky * dx + transform.sy * dy)
}

fn filter_primitive_state<'fonts>(
    filter: &SvgNode,
    target_node: &SvgNode,
    target_state: &PaintState<'fonts>,
) -> PaintState<'fonts> {
    if !filter
        .attr("primitiveUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        let mut state = target_state.clone();
        if let Some((width, height)) = target_state.primitive_viewport {
            state.viewport_width = width;
            state.viewport_height = height;
        }
        return state;
    }
    let Some(bounds) = filter_target_bbox(target_node, target_state) else {
        return target_state.clone();
    };
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return target_state.clone();
    }
    let mut state = target_state.clone();
    state.viewport_width = bounds.width();
    state.viewport_height = bounds.height();
    state
}

/// The filtered element's object bounding box: a shape's geometry, or the
/// union of a container's rendered children (Filter Effects 1 resolves
/// `objectBoundingBox` filter units against it, so a filtered `<g>` gets a
/// region; WPT `fecolormatrix-special-value`).
fn filter_target_bbox(target: &SvgNode, state: &PaintState) -> Option<tiny_skia::Rect> {
    if let Some(path) = node_path(target, state) { return Some(path.bounds()); }
    svg_object_bbox(target, state, &[], &mut Vec::new(), 0)
}

fn filter_region_rect(
    filter: &SvgNode,
    target_node: &SvgNode,
    target_state: &PaintState,
    filter_font_size: f32,
) -> Option<tiny_skia::Rect> {
    let mut filter_state = target_state.clone();
    filter_state.font_size = filter_font_size;
    let uses_object_bbox = !filter
        .attr("filterUnits")
        .is_some_and(|value| value == "userSpaceOnUse");
    let (x, y, w, h) = if uses_object_bbox {
        let bounds = filter_target_bbox(target_node, target_state)?;
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return None;
        }
        let mut unit_state = filter_state.clone();
        unit_state.viewport_width = 1.0;
        unit_state.viewport_height = 1.0;
        (
            bounds.left() + attr_length(filter, "x", LengthAxis::X, &unit_state).unwrap_or(-0.1) * bounds.width(),
            bounds.top() + attr_length(filter, "y", LengthAxis::Y, &unit_state).unwrap_or(-0.1) * bounds.height(),
            attr_length(filter, "width", LengthAxis::X, &unit_state).unwrap_or(1.2) * bounds.width(),
            attr_length(filter, "height", LengthAxis::Y, &unit_state).unwrap_or(1.2) * bounds.height(),
        )
    } else {
        (
            attr_length(filter, "x", LengthAxis::X, &filter_state)
                .unwrap_or(-0.1 * target_state.viewport_width.max(1.0)),
            attr_length(filter, "y", LengthAxis::Y, &filter_state)
                .unwrap_or(-0.1 * target_state.viewport_height.max(1.0)),
            attr_length(filter, "width", LengthAxis::X, &filter_state)
                .unwrap_or(1.2 * target_state.viewport_width.max(1.0)),
            attr_length(filter, "height", LengthAxis::Y, &filter_state)
                .unwrap_or(1.2 * target_state.viewport_height.max(1.0)),
        )
    };
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    tiny_skia::Rect::from_xywh(x, y, w, h)
}

fn filter_rect_mask(rect: tiny_skia::Rect, width: u32, height: u32, transform: Transform) -> Option<Mask> {
    let mut path = PathBuilder::new();
    path.push_rect(rect);
    let path = path.finish()?;
    let mut mask = Mask::new(width, height)?;
    mask.guarded_fill_path(&path, FillRule::Winding, true, transform);
    Some(mask)
}

fn union_filter_regions(a: Option<tiny_skia::Rect>, b: Option<tiny_skia::Rect>) -> Option<tiny_skia::Rect> {
    match (a, b) {
        (Some(a), Some(b)) => tiny_skia::Rect::from_ltrb(
            a.left().min(b.left()), a.top().min(b.top()),
            a.right().max(b.right()), a.bottom().max(b.bottom())),
        (a, b) => a.or(b),
    }
}

fn intersect_filter_regions(a: tiny_skia::Rect, b: tiny_skia::Rect) -> Option<tiny_skia::Rect> {
    tiny_skia::Rect::from_ltrb(a.left().max(b.left()), a.top().max(b.top()),
        a.right().min(b.right()), a.bottom().min(b.bottom()))
}

fn filter_primitive_region(
    primitive: &SvgNode,
    filter: &SvgNode,
    target: &SvgNode,
    state: &PaintState,
    default: Option<tiny_skia::Rect>,
) -> Option<tiny_skia::Rect> {
    let bbox = filter.attr("primitiveUnits").is_some_and(|units| units == "objectBoundingBox")
        .then(|| filter_target_bbox(target, state)).flatten();
    let mut units = state.clone();
    if bbox.is_some() { units.viewport_width = 1.0; units.viewport_height = 1.0; }
    else if let Some((width, height)) = state.primitive_viewport {
        units.viewport_width = width;
        units.viewport_height = height;
    }
    let coordinate = |name, axis, fallback| attr_length(primitive, name, axis, &units)
        .map(|value| bbox.map_or(value, |bounds| match axis {
            LengthAxis::X => bounds.left() + value * bounds.width(),
            _ => bounds.top() + value * bounds.height(),
        })).unwrap_or(fallback);
    let extent = |name, axis, fallback| attr_length(primitive, name, axis, &units)
        .map(|value| bbox.map_or(value, |bounds| match axis {
            LengthAxis::X => value * bounds.width(),
            _ => value * bounds.height(),
        })).unwrap_or(fallback);
    tiny_skia::Rect::from_xywh(
        coordinate("x", LengthAxis::X, default.map_or(0.0, |region| region.left())),
        coordinate("y", LengthAxis::Y, default.map_or(0.0, |region| region.top())),
        extent("width", LengthAxis::X, default.map_or(0.0, |region| region.width())),
        extent("height", LengthAxis::Y, default.map_or(0.0, |region| region.height())),
    )
}

fn clip_filter_result(result: &mut FilterResult, transform: Transform) {
    let Some(region) = result.region else {
        let input = result.as_pixmap();
        if let Some(empty) = Pixmap::new(input.width(), input.height()) { result.replace_image(empty); }
        return;
    };
    if transform.kx == 0.0 && transform.ky == 0.0 {
        let mut corners = [tiny_skia::Point::from_xy(region.left(), region.top()),
            tiny_skia::Point::from_xy(region.right(), region.bottom())];
        transform.map_points(&mut corners);
        let left = corners[0].x.min(corners[1].x);
        let right = corners[0].x.max(corners[1].x);
        let top = corners[0].y.min(corners[1].y);
        let bottom = corners[0].y.max(corners[1].y);
        let input = result.as_pixmap();
        if left <= 0.0 && top <= 0.0 && right >= input.width() as f32 && bottom >= input.height() as f32 {
            return;
        }
        if [left, right, top, bottom].iter().all(|value| value.fract() == 0.0) {
            let width = input.width() as usize;
            let height = input.height() as usize;
            let left = left.clamp(0.0, width as f32) as usize;
            let right = right.clamp(left as f32, width as f32) as usize;
            let top = top.clamp(0.0, height as f32) as usize;
            let bottom = bottom.clamp(top as f32, height as f32) as usize;
            let pixels = result.as_pixmap_mut().pixels_mut();
            let clear = PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap();
            pixels[..top * width].fill(clear);
            pixels[bottom * width..].fill(clear);
            for row in pixels[top * width..bottom * width].chunks_exact_mut(width) {
                row[..left].fill(clear);
                row[right..].fill(clear);
            }
            return;
        }
    }
    // Primitive boundaries are a hard clip, unlike the final compositing mask.
    let input = result.as_pixmap();
    if let Some(mut mask) = Mask::new(input.width(), input.height()) {
        let mut path = PathBuilder::new();
        path.push_rect(region);
        if let Some(path) = path.finish() {
            mask.guarded_fill_path(&path, FillRule::Winding, false, transform);
            apply_alpha_mask_to_pixmap(result.as_pixmap_mut(), mask.data());
        }
    }
}

fn apply_alpha_mask_to_pixmap(pixmap: &mut Pixmap, mask: &[u8]) {
    for (px, mask_alpha) in pixmap.pixels_mut().iter_mut().zip(mask) {
        let alpha = px.alpha() as u32 * *mask_alpha as u32 / 255;
        if alpha == 0 {
            *px = PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap();
            continue;
        }
        let scale = alpha as f32 / px.alpha().max(1) as f32;
        let r = (px.red() as f32 * scale).round().clamp(0.0, 255.0) as u8;
        let g = (px.green() as f32 * scale).round().clamp(0.0, 255.0) as u8;
        let b = (px.blue() as f32 * scale).round().clamp(0.0, 255.0) as u8;
        *px = PremultipliedColorU8::from_rgba(r, g, b, alpha as u8)
            .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap());
    }
}

#[derive(Clone)]
struct FilterResult<'a> {
    image: Arc<FilterImage<'a>>,
    region: Option<tiny_skia::Rect>,
    color_space: FilterColorSpace,
    /// Filter Effects 1 §tainted-filter-primitives: the pixels derive from
    /// `currentcolor` (a flood/shadow color) and may expose visited state.
    tainted: bool,
}

impl FilterResult<'_> {
    fn convert_to(&mut self, color_space: FilterColorSpace) {
        if self.color_space != color_space {
            color_space.convert(self.as_pixmap_mut());
            self.color_space = color_space;
        }
    }

    fn as_pixmap(&self) -> &Pixmap { self.image.as_pixmap() }

    fn as_pixmap_mut(&mut self) -> &mut Pixmap {
        Arc::make_mut(&mut self.image).as_pixmap_mut()
    }

    fn replace_image(&mut self, image: Pixmap) {
        self.image = Arc::new(FilterImage::Owned(image));
    }
}

enum FilterImage<'a> {
    Borrowed(&'a Pixmap),
    Owned(Pixmap),
}

fn copy_filter_pixmap(pixmap: &Pixmap) -> Pixmap {
    let _profile = crate::profile::span(crate::profile::Phase::SvgFilterCopy);
    crate::profile::record_count(crate::profile::Phase::SvgFilterCopiedBytes, pixmap.data().len() as u64);
    #[cfg(test)]
    SVG_FILTER_COPIED_BYTES.with(|bytes| bytes.set(bytes.get() + pixmap.data().len()));
    pixmap.clone()
}

impl Clone for FilterImage<'_> {
    fn clone(&self) -> Self {
        match self {
            Self::Borrowed(pixmap) => Self::Borrowed(pixmap),
            Self::Owned(pixmap) => Self::Owned(copy_filter_pixmap(pixmap)),
        }
    }
}

impl FilterImage<'_> {
    fn as_pixmap(&self) -> &Pixmap {
        match self { Self::Borrowed(pixmap) => pixmap, Self::Owned(pixmap) => pixmap }
    }

    fn as_pixmap_mut(&mut self) -> &mut Pixmap {
        if let Self::Borrowed(pixmap) = self { *self = Self::Owned(copy_filter_pixmap(pixmap)); }
        match self { Self::Owned(pixmap) => pixmap, Self::Borrowed(_) => unreachable!() }
    }
}

fn filter_input_named<'a>(
    name: Option<&str>,
    source: &FilterResult<'a>,
    current: &FilterResult<'a>,
    results: &HashMap<&str, FilterResult<'a>>,
    source_alpha: &mut Option<FilterResult<'a>>,
) -> FilterResult<'a> {
    match name.map(str::trim) {
        Some("SourceGraphic") => source.clone(),
        Some("SourceAlpha") => source_alpha.get_or_insert_with(|| {
            let _profile = crate::profile::span(crate::profile::Phase::SvgFilterAlpha);
            #[cfg(test)]
            SVG_FILTER_ALPHA_BUILDS.with(|count| count.set(count.get() + 1));
            FilterResult {
                image: Arc::new(FilterImage::Owned(source_alpha_pixmap(source.as_pixmap()))),
                region: source.region,
                color_space: source.color_space,
                tainted: source.tainted,
            }
        }).clone(),
        Some(name) => results.get(name).unwrap_or(current).clone(),
        None => current.clone(),
    }
}

fn supported_filter_primitive(node: &SvgNode) -> bool {
    matches!(node.kind, SvgElementKind::FeGaussianBlur | SvgElementKind::FeOffset
        | SvgElementKind::FeDropShadow | SvgElementKind::FeFlood | SvgElementKind::FeComposite
        | SvgElementKind::FeBlend | SvgElementKind::FeDisplacementMap | SvgElementKind::FeColorMatrix
        | SvgElementKind::FeConvolveMatrix | SvgElementKind::FeComponentTransfer
        | SvgElementKind::FeMorphology | SvgElementKind::FeImage | SvgElementKind::FeTile
        | SvgElementKind::FeMerge) || lighting_primitive_kind(node).is_some() || is_turbulence_primitive(node)
}

fn is_turbulence_primitive(node: &SvgNode) -> bool {
    matches!(&node.kind, SvgElementKind::Unknown(tag) if tag.eq_ignore_ascii_case("feTurbulence"))
}

/// `feTurbulence`. A negative `baseFrequency`, or one that is not one or
/// two numbers, falls back to the initial `0` (WPT
/// `filter-turbulence-invalid-001` and Chrome: fractal noise then paints
/// 50% grey at 50% alpha, turbulence transparent black). The noise is sampled in the filtered
/// element's user space (`primitiveUnits="objectBoundingBox"` frequencies
/// are per bounding-box unit), with the result in the primitive's
/// operating colour space.
#[allow(clippy::too_many_arguments)]
fn turbulence_filter_pixmap(
    node: &SvgNode,
    filter: &SvgNode,
    target: &SvgNode,
    state: &PaintState,
    transform: Transform,
    region: Option<tiny_skia::Rect>,
    width: u32,
    height: u32,
) -> Option<Pixmap> {
    let frequencies = node.attr("baseFrequency").map(number_list).unwrap_or_else(|| vec![0.0]);
    let (mut fx, mut fy) = match frequencies.as_slice() {
        [f] => (*f, *f),
        [x, y] => (*x, *y),
        _ => (0.0, 0.0),
    };
    if !(fx.is_finite() && fy.is_finite()) || fx < 0.0 || fy < 0.0 { (fx, fy) = (0.0, 0.0); }
    let octaves = node.attr("numOctaves").and_then(number).unwrap_or(1.0);
    if !octaves.is_finite() || octaves < 0.0 { return None; }
    let bbox = filter.attr("primitiveUnits").is_some_and(|units| units.trim() == "objectBoundingBox")
        .then(|| filter_target_bbox(target, state)).flatten();
    if let Some(bounds) = bbox {
        fx /= bounds.width().max(f32::MIN_POSITIVE);
        fy /= bounds.height().max(f32::MIN_POSITIVE);
    }
    let region = region?;
    let stitch = node.attr("stitchTiles").is_some_and(|value| value.trim() == "stitch");
    let noise = super::turbulence::Turbulence {
        base_frequency: (fx as f64, fy as f64),
        octaves: octaves.min(24.0) as u32,
        seed: node.attr("seed").and_then(number).filter(|seed| seed.is_finite()).unwrap_or(0.0) as f64,
        fractal_noise: node.attr("type").is_some_and(|value| value.trim() == "fractalNoise"),
        stitch_tile: stitch.then(|| (region.left() as f64, region.top() as f64,
            region.width() as f64, region.height() as f64)),
    };
    let user_from_device = checked_invert(transform)?;
    let mut corners = [tiny_skia::Point::from_xy(region.left(), region.top()),
        tiny_skia::Point::from_xy(region.right(), region.bottom()),
        tiny_skia::Point::from_xy(region.left(), region.bottom()),
        tiny_skia::Point::from_xy(region.right(), region.top())];
    transform.map_points(&mut corners);
    let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for corner in corners {
        left = left.min(corner.x); right = right.max(corner.x);
        top = top.min(corner.y); bottom = bottom.max(corner.y);
    }
    let clamp = |value: f32, max: u32| value.clamp(0.0, max as f32) as usize;
    noise.render(width, height, user_from_device, [clamp(left.floor(), width), clamp(top.floor(), height),
        clamp(right.ceil(), width), clamp(bottom.ceil(), height)])
}

/// `Some(false)` for `feDiffuseLighting`, `Some(true)` for `feSpecularLighting`.
fn lighting_primitive_kind(node: &SvgNode) -> Option<bool> {
    let SvgElementKind::Unknown(tag) = &node.kind else { return None; };
    if tag.eq_ignore_ascii_case("feDiffuseLighting") { Some(false) }
    else if tag.eq_ignore_ascii_case("feSpecularLighting") { Some(true) }
    else { None }
}

/// Filter Effects 1 §feDiffuseLighting / §feSpecularLighting. The light
/// source is the primitive's first light-source child; without one, or with
/// a negative constant, the result is transparent black (Chrome; WPT
/// `effect-reference-lighting-no-light.tentative`). `kernelUnitLength` is
/// ignored: the normals use one device pixel, as in Chrome.
#[allow(clippy::too_many_arguments)]
fn lighting_filter_pixmap(
    input: &Pixmap,
    node: &SvgNode,
    specular: bool,
    filter: &SvgNode,
    target: &SvgNode,
    target_state: &PaintState,
    paint_state: &PaintState,
    transform: Transform,
    region: Option<tiny_skia::Rect>,
    color_space: FilterColorSpace,
) -> Pixmap {
    use super::lighting::{LightSource, LightingKind, lighting_pixmap};
    let empty = || Pixmap::new(input.width(), input.height()).expect("valid filter dimensions");
    let attr_number = |node: &SvgNode, name: &str, default: f32|
        node.attr(name).and_then(number).filter(|value| value.is_finite()).unwrap_or(default);
    let surface_scale = attr_number(node, "surfaceScale", 1.0);
    let kind = if specular {
        let constant = attr_number(node, "specularConstant", 1.0);
        let exponent = attr_number(node, "specularExponent", 1.0);
        if constant < 0.0 { return empty(); }
        LightingKind::Specular { constant, exponent: exponent.clamp(1.0, 128.0) }
    } else {
        let constant = attr_number(node, "diffuseConstant", 1.0);
        if constant < 0.0 { return empty(); }
        LightingKind::Diffuse { constant }
    };
    let Some((light_node, light_tag)) = node.children.iter().find_map(|child| match &child.kind {
        SvgElementKind::Unknown(tag) if ["feDistantLight", "fePointLight", "feSpotLight"]
            .iter().any(|name| tag.eq_ignore_ascii_case(name)) => Some((child, tag.to_ascii_lowercase())),
        _ => None,
    }) else { return empty(); };
    // Light positions are in primitive units, then mapped to device pixels.
    let bbox = filter.attr("primitiveUnits").is_some_and(|units| units.trim() == "objectBoundingBox")
        .then(|| filter_target_bbox(target, target_state)).flatten();
    let scale = transform_scale(transform);
    let point = |prefix: &str| -> [f32; 3] {
        let name = |axis: &str| if prefix.is_empty() { axis.to_string() }
            else { format!("{prefix}{}", axis.to_ascii_uppercase()) };
        let (mut x, mut y, mut z) = (attr_number(light_node, &name("x"), 0.0),
            attr_number(light_node, &name("y"), 0.0), attr_number(light_node, &name("z"), 0.0));
        if let Some(bounds) = bbox {
            x = bounds.left() + x * bounds.width();
            y = bounds.top() + y * bounds.height();
            z *= ((bounds.width().powi(2) + bounds.height().powi(2)) / 2.0).sqrt();
        }
        let mut mapped = [tiny_skia::Point::from_xy(x, y)];
        transform.map_points(&mut mapped);
        [mapped[0].x, mapped[0].y, z * scale]
    };
    let light = match light_tag.as_str() {
        "fedistantlight" => LightSource::distant(attr_number(light_node, "azimuth", 0.0),
            attr_number(light_node, "elevation", 0.0)),
        "fepointlight" => LightSource::Point { position: point("") },
        _ => LightSource::spot(point(""), point("pointsAt"),
            attr_number(light_node, "specularExponent", 1.0),
            light_node.attr("limitingConeAngle").and_then(number)),
    };
    let light = match light {
        // A distant light's direction is in user space; device y follows.
        LightSource::Distant { direction } if transform.sy < 0.0 =>
            LightSource::Distant { direction: [direction[0], -direction[1], direction[2]] },
        light => light,
    };
    let color = color_space.color_from_srgb(paint_state.lighting_color.unwrap_or(paint_state.current_color));
    let color = [color.r as f32 / 255.0, color.g as f32 / 255.0, color.b as f32 / 255.0];
    let bounds = region.map(|region| {
        let mut corners = [tiny_skia::Point::from_xy(region.left(), region.top()),
            tiny_skia::Point::from_xy(region.right(), region.bottom()),
            tiny_skia::Point::from_xy(region.left(), region.bottom()),
            tiny_skia::Point::from_xy(region.right(), region.top())];
        transform.map_points(&mut corners);
        let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for corner in corners {
            left = left.min(corner.x); right = right.max(corner.x);
            top = top.min(corner.y); bottom = bottom.max(corner.y);
        }
        let clamp = |value: f32, max: u32| value.clamp(0.0, max as f32) as usize;
        [clamp(left.floor(), input.width()), clamp(top.floor(), input.height()),
            clamp(right.ceil(), input.width()), clamp(bottom.ceil(), input.height())]
    });
    lighting_pixmap(input, kind, &light, surface_scale, color, bounds)
}

fn filter_input_last_uses<'a>(filter: &'a SvgNode) -> HashMap<&'a str, usize> {
    let mut uses = HashMap::new();
    for (index, child) in filter.children.iter().enumerate() {
        if !supported_filter_primitive(child) { continue; }
        let mut record = |name: Option<&'a str>| {
            if let Some(name) = name { uses.insert(name.trim(), index); }
        };
        match child.kind {
            SvgElementKind::FeFlood | SvgElementKind::FeImage => {},
            SvgElementKind::FeMerge => {
                for merge in &child.children {
                    if matches!(merge.kind, SvgElementKind::FeMergeNode) { record(merge.attr("in")); }
                }
            }
            _ => {
                record(child.attr("in"));
                if matches!(child.kind, SvgElementKind::FeComposite | SvgElementKind::FeBlend | SvgElementKind::FeDisplacementMap) {
                    record(child.attr("in2"));
                }
            }
        }
    }
    uses
}

fn flood_color(state: &PaintState) -> Color {
    with_alpha(state.flood_color.unwrap_or(state.current_color), state.flood_opacity)
}

fn flood_pixmap(width: u32, height: u32, color: Color) -> Pixmap {
    let mut pixmap = Pixmap::new(width, height).expect("filter pixmap dimensions are valid");
    pixmap.fill(tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a));
    pixmap
}

fn source_alpha_pixmap(source: &Pixmap) -> Pixmap {
    let mut alpha =
        Pixmap::new(source.width(), source.height()).expect("source dimensions are valid");
    for (dst, src) in alpha.pixels_mut().iter_mut().zip(source.pixels()) {
        let a = src.alpha();
        *dst = PremultipliedColorU8::from_rgba(0, 0, 0, a).unwrap();
    }
    alpha
}

fn composite_source_over(dst: &mut Pixmap, src: &Pixmap) {
    for (d, s) in dst.pixels_mut().iter_mut().zip(src.pixels()) {
        *d = source_over_pixel(*d, *s);
    }
}

fn composite_filter_pixmaps(input: &Pixmap, input2: &Pixmap, node: &SvgNode) -> Pixmap {
    let mut out = Pixmap::new(input.width(), input.height()).expect("filter dimensions are valid");
    let operator = node.attr("operator").unwrap_or("over").trim();
    if operator == "arithmetic" {
        return arithmetic_composite_filter_pixmaps(
            input,
            input2,
            (
                node.attr("k1").and_then(number).unwrap_or(0.0),
                node.attr("k2").and_then(number).unwrap_or(0.0),
                node.attr("k3").and_then(number).unwrap_or(0.0),
                node.attr("k4").and_then(number).unwrap_or(0.0),
            ),
        );
    }
    for ((dst, a), b) in out
        .pixels_mut()
        .iter_mut()
        .zip(input.pixels())
        .zip(input2.pixels())
    {
        let aa = a.alpha() as u32;
        let ba = b.alpha() as u32;
        let inv_aa = 255 - aa;
        let inv_ba = 255 - ba;
        let (r, g, bl, alpha) = match operator {
            "in" => (
                a.red() as u32 * ba / 255,
                a.green() as u32 * ba / 255,
                a.blue() as u32 * ba / 255,
                aa * ba / 255,
            ),
            "out" => (
                a.red() as u32 * inv_ba / 255,
                a.green() as u32 * inv_ba / 255,
                a.blue() as u32 * inv_ba / 255,
                aa * inv_ba / 255,
            ),
            "atop" => (
                a.red() as u32 * ba / 255 + b.red() as u32 * inv_aa / 255,
                a.green() as u32 * ba / 255 + b.green() as u32 * inv_aa / 255,
                a.blue() as u32 * ba / 255 + b.blue() as u32 * inv_aa / 255,
                ba,
            ),
            "xor" => (
                a.red() as u32 * inv_ba / 255 + b.red() as u32 * inv_aa / 255,
                a.green() as u32 * inv_ba / 255 + b.green() as u32 * inv_aa / 255,
                a.blue() as u32 * inv_ba / 255 + b.blue() as u32 * inv_aa / 255,
                aa * inv_ba / 255 + ba * inv_aa / 255,
            ),
            _ => (
                a.red() as u32 + b.red() as u32 * inv_aa / 255,
                a.green() as u32 + b.green() as u32 * inv_aa / 255,
                a.blue() as u32 + b.blue() as u32 * inv_aa / 255,
                aa + ba * inv_aa / 255,
            ),
        };
        *dst = premul_channels_to_pixel(
            r.min(255) as u8,
            g.min(255) as u8,
            bl.min(255) as u8,
            alpha.min(255) as u8,
        );
    }
    out
}

fn arithmetic_composite_filter_pixmaps(
    input: &Pixmap,
    input2: &Pixmap,
    coeffs: (f32, f32, f32, f32),
) -> Pixmap {
    let mut out = Pixmap::new(input.width(), input.height()).expect("filter dimensions are valid");
    let (k1, k2, k3, k4) = coeffs;
    for ((dst, a), b) in out
        .pixels_mut()
        .iter_mut()
        .zip(input.pixels())
        .zip(input2.pixels())
    {
        let (ar, ag, ab, aa) = pixel_unpremul_rgba(*a);
        let (br, bg, bb, ba) = pixel_unpremul_rgba(*b);
        let arithmetic = |ca: u8, cb: u8| -> f32 {
            let ca = ca as f32 / 255.0;
            let cb = cb as f32 / 255.0;
            k1 * ca * cb + k2 * ca + k3 * cb + k4
        };
        *dst = premul_from_unit_rgba(
            arithmetic(ar, br),
            arithmetic(ag, bg),
            arithmetic(ab, bb),
            arithmetic(aa, ba),
        );
    }
    out
}

fn displacement_map_filter_pixmap(input: &Pixmap, map: &Pixmap, node: &SvgNode) -> Pixmap {
    let scale = node.attr("scale").and_then(number).unwrap_or(0.0);
    if scale == 0.0 {
        return input.to_owned();
    }
    let x_channel = node.attr("xChannelSelector").unwrap_or("A").trim();
    let y_channel = node.attr("yChannelSelector").unwrap_or("A").trim();
    let mut out = Pixmap::new(input.width(), input.height()).expect("filter dimensions are valid");
    let width = input.width() as i32;
    let height = input.height() as i32;
    for y in 0..height {
        for x in 0..width {
            let map_px = map
                .pixel(x as u32, y as u32)
                .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap());
            let dx = (filter_channel(map_px, x_channel) - 0.5) * scale;
            let dy = (filter_channel(map_px, y_channel) - 0.5) * scale;
            let sx = (x as f32 + dx).round() as i32;
            let sy = (y as f32 + dy).round() as i32;
            let index = (y as u32 * input.width() + x as u32) as usize;
            out.pixels_mut()[index] = if sx >= 0 && sy >= 0 && sx < width && sy < height {
                input
                    .pixel(sx as u32, sy as u32)
                    .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap())
            } else {
                PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap()
            };
        }
    }
    out
}

fn filter_channel(px: PremultipliedColorU8, channel: &str) -> f32 {
    let (r, g, b, a) = pixel_unpremul_rgba(px);
    let value = match channel {
        "R" | "r" => r,
        "G" | "g" => g,
        "B" | "b" => b,
        _ => a,
    };
    value as f32 / 255.0
}

fn component_transfer_filter_pixmap(input: &Pixmap, node: &SvgNode) -> Pixmap {
    let funcs = component_transfer_funcs(node);
    let mut out = Pixmap::new(input.width(), input.height()).expect("filter dimensions are valid");
    #[cfg(test)]
    let scalar_reference = tests::COMPONENT_TRANSFER_SCALAR_REFERENCE.get();
    #[cfg(not(test))]
    let scalar_reference = false;
    if input.pixels().len() <= 256 || scalar_reference {
        for (dst, src) in out.pixels_mut().iter_mut().zip(input.pixels()) {
            let (r, g, b, a) = pixel_unpremul_rgba(*src);
            let channel = |value: u8, func: Option<&ComponentTransferFunc>| -> f32 {
                let value = value as f32 / 255.0;
                func.map(|func| func.apply(value)).unwrap_or(value)
            };
            *dst = premul_from_unit_rgba(
                channel(r, funcs.r.as_ref()),
                channel(g, funcs.g.as_ref()),
                channel(b, funcs.b.as_ref()),
                channel(a, funcs.a.as_ref()),
            );
        }
        return out;
    }
    // Preserve fractional values until final alpha-dependent premultiplication.
    let tables: [[f32; 256]; 4] = [
        funcs.r.as_ref(),
        funcs.g.as_ref(),
        funcs.b.as_ref(),
        funcs.a.as_ref(),
    ]
    .map(|func| {
        std::array::from_fn(|value| {
            let value = value as f32 / 255.0;
            func.map(|func| func.apply(value)).unwrap_or(value)
        })
    });
    for (dst, src) in out.pixels_mut().iter_mut().zip(input.pixels()) {
        let (r, g, b, a) = pixel_unpremul_rgba(*src);
        *dst = premul_from_unit_rgba(
            tables[0][usize::from(r)],
            tables[1][usize::from(g)],
            tables[2][usize::from(b)],
            tables[3][usize::from(a)],
        );
    }
    out
}

#[derive(Default)]
struct ComponentTransferFuncs {
    r: Option<ComponentTransferFunc>,
    g: Option<ComponentTransferFunc>,
    b: Option<ComponentTransferFunc>,
    a: Option<ComponentTransferFunc>,
}

#[derive(Clone, Debug)]
struct ComponentTransferFunc {
    kind: String,
    table_values: Vec<f32>,
    slope: f32,
    intercept: f32,
    amplitude: f32,
    exponent: f32,
    offset: f32,
}

impl ComponentTransferFunc {
    fn from_node(node: &SvgNode) -> Self {
        Self {
            kind: node
                .attr("type")
                .unwrap_or("identity")
                .trim()
                .to_ascii_lowercase(),
            table_values: node
                .attr("tableValues")
                .map(number_list)
                .unwrap_or_default(),
            slope: node.attr("slope").and_then(number).unwrap_or(1.0),
            intercept: node.attr("intercept").and_then(number).unwrap_or(0.0),
            amplitude: node.attr("amplitude").and_then(number).unwrap_or(1.0),
            exponent: node.attr("exponent").and_then(number).unwrap_or(1.0),
            offset: node.attr("offset").and_then(number).unwrap_or(0.0),
        }
    }

    fn apply(&self, value: f32) -> f32 {
        match self.kind.as_str() {
            "table" => table_transfer(value, &self.table_values, false),
            "discrete" => table_transfer(value, &self.table_values, true),
            "linear" => self.slope * value + self.intercept,
            "gamma" => self.amplitude * value.max(0.0).powf(self.exponent) + self.offset,
            _ => value,
        }
        .clamp(0.0, 1.0)
    }
}

fn component_transfer_funcs(node: &SvgNode) -> ComponentTransferFuncs {
    let mut funcs = ComponentTransferFuncs::default();
    for child in &node.children {
        let func = ComponentTransferFunc::from_node(child);
        match svg_tag_name(child) {
            tag if tag.eq_ignore_ascii_case("feFuncR") => funcs.r = Some(func),
            tag if tag.eq_ignore_ascii_case("feFuncG") => funcs.g = Some(func),
            tag if tag.eq_ignore_ascii_case("feFuncB") => funcs.b = Some(func),
            tag if tag.eq_ignore_ascii_case("feFuncA") => funcs.a = Some(func),
            _ => {}
        }
    }
    funcs
}

fn table_transfer(value: f32, table: &[f32], discrete: bool) -> f32 {
    if table.is_empty() {
        return value;
    }
    if table.len() == 1 {
        return table[0];
    }
    let scaled = value.clamp(0.0, 1.0) * (table.len() - 1) as f32;
    let i = scaled.floor() as usize;
    if discrete {
        return table[i.min(table.len() - 1)];
    }
    if i >= table.len() - 1 {
        return table[table.len() - 1];
    }
    let t = scaled - i as f32;
    table[i] + (table[i + 1] - table[i]) * t
}

fn convolve_matrix_filter_pixmap(input: &Pixmap, node: &SvgNode) -> Pixmap {
    let kernel = node
        .attr("kernelMatrix")
        .map(number_list)
        .unwrap_or_default();
    let Some((order_x, order_y)) = convolve_order(node, kernel.len()) else {
        return input.to_owned();
    };
    if kernel.len() != order_x * order_y {
        return input.to_owned();
    }
    let sum: f32 = kernel.iter().sum();
    let divisor = node
        .attr("divisor")
        .and_then(number)
        .filter(|v| v.is_finite() && *v != 0.0)
        .unwrap_or_else(|| if sum != 0.0 { sum } else { 1.0 });
    let bias = node.attr("bias").and_then(number).unwrap_or(0.0);
    let target_x = node
        .attr("targetX")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value < order_x)
        .unwrap_or(order_x / 2);
    let target_y = node
        .attr("targetY")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value < order_y)
        .unwrap_or(order_y / 2);
    let preserve_alpha = node
        .attr("preserveAlpha")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"));
    let edge_mode = node.attr("edgeMode").unwrap_or("duplicate").trim();
    let mut out = Pixmap::new(input.width(), input.height()).expect("filter dimensions are valid");
    let width = input.width() as i32;
    let height = input.height() as i32;

    for y in 0..height {
        for x in 0..width {
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            let mut a = 0.0f32;
            for ky in 0..order_y {
                for kx in 0..order_x {
                    let sx = x + kx as i32 - target_x as i32;
                    let sy = y + ky as i32 - target_y as i32;
                    let Some(px) = convolve_sample(input, sx, sy, edge_mode) else {
                        continue;
                    };
                    // Without `preserveAlpha` every channel convolves
                    // premultiplied; with it, colour convolves unpremultiplied.
                    let (pr, pg, pb, pa) = if preserve_alpha { pixel_unpremul_rgba(px) }
                        else { (px.red(), px.green(), px.blue(), px.alpha()) };
                    let weight = kernel[ky * order_x + kx];
                    r += pr as f32 * weight;
                    g += pg as f32 * weight;
                    b += pb as f32 * weight;
                    a += pa as f32 * weight;
                }
            }
            let src_alpha = input
                .pixel(x as u32, y as u32)
                .map(|px| px.alpha())
                .unwrap_or(0);
            let alpha = if preserve_alpha {
                src_alpha as f32 / 255.0
            } else {
                a / divisor / 255.0 + bias
            };
            let index = (y as u32 * input.width() + x as u32) as usize;
            if !preserve_alpha {
                // The bias adds to the premultiplied result, as Chrome and
                // WPT `feconvolve-region-001` expect: transparent input with
                // `bias=".5"` is half-transparent white. Colour clamps to alpha.
                let alpha = alpha.clamp(0.0, 1.0);
                let byte = |v: f32| ((v / divisor / 255.0 + bias).clamp(0.0, alpha) * 255.0).round() as u8;
                out.pixels_mut()[index] = PremultipliedColorU8::from_rgba(byte(r), byte(g), byte(b),
                    (alpha * 255.0).round() as u8)
                    .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap());
                continue;
            }
            out.pixels_mut()[index] = premul_from_unit_rgba(
                r / divisor / 255.0 + bias,
                g / divisor / 255.0 + bias,
                b / divisor / 255.0 + bias,
                alpha,
            );
        }
    }
    out
}

fn convolve_order(node: &SvgNode, kernel_len: usize) -> Option<(usize, usize)> {
    if let Some(order) = node.attr("order") {
        let values: Vec<usize> = order
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.trim().is_empty())
            .filter_map(|part| part.trim().parse::<usize>().ok())
            .collect();
        return match values.as_slice() {
            [one] if *one > 0 => Some((*one, *one)),
            [x, y] if *x > 0 && *y > 0 => Some((*x, *y)),
            _ => None,
        };
    }
    let side = (kernel_len as f32).sqrt() as usize;
    if side > 0 && side * side == kernel_len {
        Some((side, side))
    } else {
        None
    }
}

fn convolve_sample(
    input: &Pixmap,
    x: i32,
    y: i32,
    edge_mode: &str,
) -> Option<PremultipliedColorU8> {
    let width = input.width() as i32;
    let height = input.height() as i32;
    let (x, y) = if x >= 0 && y >= 0 && x < width && y < height {
        (x, y)
    } else if edge_mode.eq_ignore_ascii_case("wrap") {
        (x.rem_euclid(width), y.rem_euclid(height))
    } else if edge_mode.eq_ignore_ascii_case("none") {
        return Some(PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap());
    } else {
        (x.clamp(0, width - 1), y.clamp(0, height - 1))
    };
    input.pixel(x as u32, y as u32)
}

fn morphology_filter_pixmap(input: &Pixmap, node: &SvgNode, state: &PaintState) -> Pixmap {
    let radii = node
        .attr("radius")
        .map(|value| svg_filter_radius_list(value, state))
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| vec![0.0]);
    if radii[0] <= 0.0 || radii.get(1).copied().unwrap_or(radii[0]) <= 0.0 {
        return input.to_owned();
    }
    let rx = radii[0].max(0.0).round() as i32;
    let ry = radii.get(1).copied().unwrap_or(radii[0]).max(0.0).round() as i32;
    if rx == 0 && ry == 0 {
        return input.to_owned();
    }
    let dilate = node
        .attr("operator")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("dilate"));
    super::morphology::filter_pixmap(input, rx as usize, ry as usize, dilate)
}

fn svg_filter_radius_list(value: &str, state: &PaintState) -> Vec<f32> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.trim().is_empty())
        .enumerate()
        .filter_map(|(index, part)| {
            let axis = if index == 0 {
                LengthAxis::X
            } else {
                LengthAxis::Y
            };
            resolve_svg_length(part, axis, state).or_else(|| number(part))
        })
        .collect()
}

fn blend_filter_pixmaps(backdrop: &Pixmap, source: &Pixmap, mode: &str) -> Pixmap {
    let mut out =
        Pixmap::new(source.width(), source.height()).expect("filter dimensions are valid");
    for ((dst, b), s) in out
        .pixels_mut()
        .iter_mut()
        .zip(backdrop.pixels())
        .zip(source.pixels())
    {
        let (br, bg, bb, ba) = pixel_unpremul_rgba(*b);
        let (sr, sg, sb, sa) = pixel_unpremul_rgba(*s);
        let blend = |bc: u8, sc: u8| -> u8 {
            let b = bc as u32;
            let s = sc as u32;
            match mode.trim() {
                "multiply" => (b * s / 255) as u8,
                "screen" => (255 - (255 - b) * (255 - s) / 255) as u8,
                "darken" => bc.min(sc),
                "lighten" => bc.max(sc),
                _ => sc,
            }
        };
        let blended = Color::rgba(blend(br, sr), blend(bg, sg), blend(bb, sb), sa);
        let mut src_layer =
            PremultipliedColorU8::from_rgba(blended.r, blended.g, blended.b, blended.a)
                .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap());
        if sa < 255 && ba > 0 {
            src_layer = source_over_pixel(*b, src_layer);
        }
        *dst = src_layer;
    }
    out
}

fn source_over_pixel(dst: PremultipliedColorU8, src: PremultipliedColorU8) -> PremultipliedColorU8 {
    let sa = src.alpha() as u32;
    if sa == 0 {
        return dst;
    }
    let da = dst.alpha() as u32;
    let inv_sa = 255 - sa;
    let r = (src.red() as u32 + dst.red() as u32 * inv_sa / 255).min(255) as u8;
    let g = (src.green() as u32 + dst.green() as u32 * inv_sa / 255).min(255) as u8;
    let b = (src.blue() as u32 + dst.blue() as u32 * inv_sa / 255).min(255) as u8;
    let a = (sa + da * inv_sa / 255).min(255) as u8;
    premul_channels_to_pixel(r, g, b, a)
}

fn color_matrix_filter_pixmap(input: &Pixmap, ty: &str, values: &str) -> Pixmap {
    let mut out = Pixmap::new(input.width(), input.height()).expect("filter dimensions are valid");
    let nums = number_list(values);
    let ty = ty.trim().to_ascii_lowercase();
    for (dst, src) in out.pixels_mut().iter_mut().zip(input.pixels()) {
        let (r, g, b, a) = pixel_unpremul_rgba(*src);
        let (rf, gf, bf, af) = (
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            a as f32 / 255.0,
        );
        let next = match ty.as_str() {
            "saturate" => {
                let s = nums.first().copied().unwrap_or(1.0);
                let ir = 0.213 + 0.787 * s;
                let ig = 0.715 - 0.715 * s;
                let ib = 0.072 - 0.072 * s;
                let jr = 0.213 - 0.213 * s;
                let jg = 0.715 + 0.285 * s;
                let jb = 0.072 - 0.072 * s;
                let kr = 0.213 - 0.213 * s;
                let kg = 0.715 - 0.715 * s;
                let kb = 0.072 + 0.928 * s;
                (
                    ir * rf + ig * gf + ib * bf,
                    jr * rf + jg * gf + jb * bf,
                    kr * rf + kg * gf + kb * bf,
                    af,
                )
            }
            "huerotate" => {
                let angle = nums.first().copied().unwrap_or(0.0).to_radians();
                let cos = angle.cos();
                let sin = angle.sin();
                let ir = 0.213 + cos * 0.787 - sin * 0.213;
                let ig = 0.715 - cos * 0.715 - sin * 0.715;
                let ib = 0.072 - cos * 0.072 + sin * 0.928;
                let jr = 0.213 - cos * 0.213 + sin * 0.143;
                let jg = 0.715 + cos * 0.285 + sin * 0.140;
                let jb = 0.072 - cos * 0.072 - sin * 0.283;
                let kr = 0.213 - cos * 0.213 - sin * 0.787;
                let kg = 0.715 - cos * 0.715 + sin * 0.715;
                let kb = 0.072 + cos * 0.928 + sin * 0.072;
                (
                    ir * rf + ig * gf + ib * bf,
                    jr * rf + jg * gf + jb * bf,
                    kr * rf + kg * gf + kb * bf,
                    af,
                )
            }
            "luminancetoalpha" => (0.0, 0.0, 0.0, 0.2126 * rf + 0.7152 * gf + 0.0722 * bf),
            _ if nums.len() >= 20 => (
                nums[0] * rf + nums[1] * gf + nums[2] * bf + nums[3] * af + nums[4],
                nums[5] * rf + nums[6] * gf + nums[7] * bf + nums[8] * af + nums[9],
                nums[10] * rf + nums[11] * gf + nums[12] * bf + nums[13] * af + nums[14],
                nums[15] * rf + nums[16] * gf + nums[17] * bf + nums[18] * af + nums[19],
            ),
            _ => (rf, gf, bf, af),
        };
        *dst = premul_from_unit_rgba(next.0, next.1, next.2, next.3);
    }
    out
}

fn pixel_unpremul_rgba(px: PremultipliedColorU8) -> (u8, u8, u8, u8) {
    let a = px.alpha();
    if a == 0 {
        return (0, 0, 0, 0);
    }
    let unpremul = |c: u8| -> u8 { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
    (
        unpremul(px.red()),
        unpremul(px.green()),
        unpremul(px.blue()),
        a,
    )
}

fn premul_channels_to_pixel(r: u8, g: u8, b: u8, a: u8) -> PremultipliedColorU8 {
    PremultipliedColorU8::from_rgba(r.min(a), g.min(a), b.min(a), a)
        .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap())
}

fn premul_from_unit_rgba(r: f32, g: f32, b: f32, a: f32) -> PremultipliedColorU8 {
    let alpha = a.clamp(0.0, 1.0);
    let byte = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * alpha * 255.0).round() as u8 };
    let alpha_byte = (alpha * 255.0).round() as u8;
    PremultipliedColorU8::from_rgba(byte(r), byte(g), byte(b), alpha_byte)
        .unwrap_or_else(|| PremultipliedColorU8::from_rgba(0, 0, 0, 0).unwrap())
}

/// `stdDeviation="sx [sy]"`; a negative value disables the blur, and a
/// zero on one axis blurs only along the other (Filter Effects 1).
fn filter_std_deviations(node: &SvgNode) -> (f32, f32) {
    let values = node.attr("stdDeviation").map(number_list).unwrap_or_default();
    let (x, y) = match values.as_slice() {
        [x] => (*x, *x),
        [x, y] => (*x, *y),
        _ => return (0.0, 0.0),
    };
    if !(x.is_finite() && y.is_finite()) || x < 0.0 || y < 0.0 { return (0.0, 0.0); }
    (x, y)
}

fn filter_std_deviation(node: &SvgNode) -> Option<f32> {
    let value = node.attr("stdDeviation")?;
    number_list(value)
        .into_iter()
        .next()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn offset_filter_pixmap(pixmap: &Pixmap, dx: f32, dy: f32) -> Option<Pixmap> {
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let mut out = Pixmap::new(pixmap.width(), pixmap.height())?;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: tiny_skia::BlendMode::SourceOver,
        quality: tiny_skia::FilterQuality::Nearest,
    };
    out.draw_pixmap(
        dx.round() as i32,
        dy.round() as i32,
        pixmap.as_ref(),
        &paint,
        Transform::identity(),
        None,
    );
    Some(out)
}

fn tile_filter_pixmap(input: &Pixmap, region: Option<tiny_skia::Rect>, transform: Transform) -> Pixmap {
    let Some(mut out) = Pixmap::new(input.width(), input.height()) else {
        return input.to_owned();
    };
    let (Some(region), Some(inverse)) = (region, checked_invert(transform)) else { return out; };
    let width = input.width() as usize;
    for (index, pixel) in out.pixels_mut().iter_mut().enumerate() {
        let mut position = tiny_skia::Point::from_xy(
            (index % width) as f32 + 0.5, (index / width) as f32 + 0.5);
        inverse.map_point(&mut position);
        position.x = region.left() + (position.x - region.left()).rem_euclid(region.width());
        position.y = region.top() + (position.y - region.top()).rem_euclid(region.height());
        transform.map_point(&mut position);
        if position.x >= 0.0 && position.y >= 0.0
            && position.x < input.width() as f32 && position.y < input.height() as f32
        {
            *pixel = input.pixels()[position.y.floor() as usize * width + position.x.floor() as usize];
        }
    }
    out
}

fn image_filter_pixmap(
    node: &SvgNode,
    filter: &SvgNode,
    target: &SvgNode,
    state: &PaintState,
    image_state: &PaintState,
    region: tiny_skia::Rect,
    transform: Transform,
    width: u32,
    height: u32,
) -> Option<Pixmap> {
    let href = svg_href_value(node)?;
    if let Some(document) = feimage_svg_document(node, href, image_state) {
        return svg_document_filter_pixmap(node, filter, target, state, &document, region, transform,
            width, height);
    }
    let (rgba, iw, ih) = image_pixels(node, href, image_state, false)?;
    if iw == 0 || ih == 0 {
        return None;
    }
    PixmapRef::from_bytes(&rgba, iw, ih)?;
    let mut out = Pixmap::new(width, height)?;
    let bbox = filter.attr("primitiveUnits").is_some_and(|value| value == "objectBoundingBox")
        .then(|| filter_target_bbox(target, state)).flatten();
    let mut units = state.clone();
    if bbox.is_some() { units.viewport_width = 1.0; units.viewport_height = 1.0; }
    let x = attr_length(node, "x", LengthAxis::X, &units)
        .map(|value| bbox.map_or(value, |bounds| bounds.left() + value * bounds.width())).unwrap_or(region.left());
    let y = attr_length(node, "y", LengthAxis::Y, &units)
        .map(|value| bbox.map_or(value, |bounds| bounds.top() + value * bounds.height())).unwrap_or(region.top());
    let w = attr_length(node, "width", LengthAxis::X, &units)
        .map(|value| bbox.map_or(value, |bounds| value * bounds.width())).unwrap_or(region.width());
    let h = attr_length(node, "height", LengthAxis::Y, &units)
        .map(|value| bbox.map_or(value, |bounds| value * bounds.height())).unwrap_or(region.height());
    if w <= 0.0 || h <= 0.0 {
        return Some(out);
    }
    let mut paint = PixmapPaint::default();
    paint.quality = tiny_skia::FilterQuality::Bilinear;
    paint.opacity = state.opacity.clamp(0.0, 1.0);
    let image_transform = transform.pre_translate(x, y).pre_concat(view_box_transform(
        SvgViewBox {
            min_x: 0.0,
            min_y: 0.0,
            width: iw as f32,
            height: ih as f32,
        },
        w,
        h,
        parse_preserve_aspect_ratio(node.attr_ascii_case_insensitive("preserveAspectRatio")),
    ));
    let clip = filter_rect_mask(tiny_skia::Rect::from_xywh(x, y, w, h)?, width, height, transform)?;
    let image = crate::renderer::display_list::ImageRef::Shared(rgba, iw, ih)
        .with_rendering(image_state.image_rendering);
    crate::renderer::image_sampling::draw_image_with_paint(&mut out, &image,
        crate::types::Rect::new(0.0, 0.0, iw as f32, ih as f32), image_transform, Some(&clip), paint);
    Some(out)
}

/// The vector document of an `feImage` source that must be rasterized at its
/// concrete size: an SVG image without a natural width or height, or with a
/// `viewBox` (`svg_image_needs_concrete_raster`). A `data:` URL's fragment
/// (`#id` after the markup) is dropped.
fn feimage_svg_document(node: &SvgNode, href: &str, state: &PaintState) -> Option<Arc<crate::svg::SvgDocument>> {
    svg_image_document(node, href, state)
        .filter(|document| super::geometry::svg_image_needs_concrete_raster(document))
}

/// The vector document behind an image reference (`<image>`, `feImage`)
/// when it is an SVG image the resource pipeline already decoded.
fn svg_image_document(node: &SvgNode, href: &str, state: &PaintState) -> Option<Arc<crate::svg::SvgDocument>> {
    let href = href.trim();
    if !state.external_images_allowed && !href.starts_with("data:") { return None; }
    let href = match (href.starts_with("data:"), href.rfind('#')) {
        (true, Some(hash)) if !href[hash..].contains('>') => &href[..hash],
        _ => href,
    };
    // Cache-only, as `image_pixels`: the attached resource, else the shared
    // decoded-image cache.
    let attached = state.image_resources.get(&(node as *const SvgNode as usize)).and_then(|resource|
        match resource.decoded.as_ref() {
            crate::html::DecodedImage::SvgDocument(document, _, _) => Some(document.clone()),
            _ => None,
        });
    let document = match attached {
        Some(document) => document,
        None => crate::images::paint_svg_document_ready(href, "")?,
    };
    Some(document)
}

/// `feImage` of an SVG image (Filter Effects 1 §feImage, SVG 2 §image): the
/// document is laid out in the primitive subregion as its viewport, which
/// stands in for missing natural dimensions, and the `feImage`'s own
/// `preserveAspectRatio` replaces the root's (WPT filter-effects
/// `svg-feimage-002/003/005`; Chrome alike).
#[allow(clippy::too_many_arguments)]
fn svg_document_filter_pixmap(
    node: &SvgNode,
    filter: &SvgNode,
    target: &SvgNode,
    state: &PaintState,
    document: &Arc<crate::svg::SvgDocument>,
    region: tiny_skia::Rect,
    transform: Transform,
    width: u32,
    height: u32,
) -> Option<Pixmap> {
    let mut out = Pixmap::new(width, height)?;
    let bbox = filter.attr("primitiveUnits").is_some_and(|value| value == "objectBoundingBox")
        .then(|| filter_target_bbox(target, state)).flatten();
    let mut units = state.clone();
    if bbox.is_some() { units.viewport_width = 1.0; units.viewport_height = 1.0; }
    let x = attr_length(node, "x", LengthAxis::X, &units)
        .map(|value| bbox.map_or(value, |bounds| bounds.left() + value * bounds.width())).unwrap_or(region.left());
    let y = attr_length(node, "y", LengthAxis::Y, &units)
        .map(|value| bbox.map_or(value, |bounds| bounds.top() + value * bounds.height())).unwrap_or(region.top());
    let w = attr_length(node, "width", LengthAxis::X, &units)
        .map(|value| bbox.map_or(value, |bounds| value * bounds.width())).unwrap_or(region.width());
    let h = attr_length(node, "height", LengthAxis::Y, &units)
        .map(|value| bbox.map_or(value, |bounds| value * bounds.height())).unwrap_or(region.height());
    let Some(viewport) = super::geometry::SvgImageViewport::new(w, h) else { return Some(out) };
    let mut document = document.clone();
    {
        let root = &mut Arc::make_mut(&mut document).root;
        root.attributes.retain(|attr| !attr.name.eq_ignore_ascii_case("preserveAspectRatio"));
        if let Some(value) = node.attr_ascii_case_insensitive("preserveAspectRatio") {
            root.attributes.push(crate::svg::SvgAttribute { namespace: None,
                name: "preserveAspectRatio".into(), value: value.to_owned() });
        }
    }
    let scale_x = transform.sx.hypot(transform.ky).max(1e-3);
    let scale_y = transform.kx.hypot(transform.sy).max(1e-3);
    let pw = (w * scale_x).ceil().clamp(1.0, 4096.0) as u32;
    let ph = (h * scale_y).ceil().clamp(1.0, 4096.0) as u32;
    let data = rasterize_svg_image_in_viewport(&document, pw, ph, viewport, None)?;
    let pixels = Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(pw, ph)?)?;
    let clip = filter_rect_mask(tiny_skia::Rect::from_xywh(x, y, w, h)?, width, height, transform)?;
    let mut paint = PixmapPaint::default();
    paint.quality = tiny_skia::FilterQuality::Bilinear;
    paint.opacity = state.opacity.clamp(0.0, 1.0);
    out.draw_pixmap(0, 0, pixels.as_ref(), &paint,
        transform.pre_translate(x, y).pre_scale(w / pw as f32, h / ph as f32), Some(&clip));
    Some(out)
}

/// `feImage` referencing an element of the same document (Filter Effects 1
/// §feImage): the element is rendered like a `use` of it, in the filtered
/// element's user space, inheriting from its own ancestors. As in Chrome
/// and WebKit (WPT `feimage-element-ref-geometry`), the rendering is
/// translated to the primitive subregion's origin, which defaults to the
/// filter region's. A reference to the filter itself or to a missing
/// element is transparent black.
#[allow(clippy::too_many_arguments)]
fn feimage_element_pixmap<'a>(
    node: &SvgNode,
    filter: &'a SvgNode,
    state: &PaintState,
    subregion: Option<tiny_skia::Rect>,
    transform: Transform,
    styles: &[CssRule],
    ancestors: &[&'a SvgNode],
    width: u32,
    height: u32,
) -> Option<Pixmap> {
    let id = svg_href_value(node)?.trim().strip_prefix('#')?;
    let root = *ancestors.first()?;
    let mut ids = HashMap::new();
    collect_id_nodes(root, &mut ids);
    let element = *ids.get(id)?;
    // Text content children (`tspan`, `textPath`) render only inside their
    // `text`, so a reference to one is empty (WPT `svg-feimage-004`).
    if std::ptr::eq(element, filter) || matches!(element.kind, SvgElementKind::Filter
        | SvgElementKind::Tspan | SvgElementKind::TextPath) { return None; }
    // Nor does a `use` of one.
    if matches!(element.kind, SvgElementKind::Use)
        && element.reference_href().and_then(|href| href.trim().strip_prefix('#'))
            .and_then(|id| ids.get(id)).is_some_and(|used|
                matches!(used.kind, SvgElementKind::Tspan | SvgElementKind::TextPath)) {
        return None;
    }
    let (element_state, mut element_ancestors, dom) =
        resource_definition_state(element, state, styles, ancestors);
    element_ancestors.pop();
    // `paint_node` applies the element's own style; start from its parent's.
    let element_state = match element_ancestors.last() {
        Some(&parent) => resource_definition_state(parent, state, styles, ancestors).0,
        None => element_state,
    };
    let mut out = Pixmap::new(width, height)?;
    // The filter's own id guards against the element filtering itself again.
    let mut stack: Vec<String> = filter.attr("id").map(|id| vec![id.trim().to_string()]).unwrap_or_default();
    let (x, y) = subregion.map_or((0.0, 0.0), |region| (region.left(), region.top()));
    paint_node(element, &mut out, element_state, transform.pre_translate(x, y), &ids, styles,
        &mut element_ancestors, &mut stack, None, true, dom);
    Some(out)
}

fn svg_href_value(node: &SvgNode) -> Option<&str> {
    node.attr("href")
        .or_else(|| node.attr("xlink:href"))
        .or_else(|| {
            node.attributes
                .iter()
                .find(|a| a.namespace.as_deref() == Some("xlink") && a.name == "href")
                .map(|a| a.value.as_str())
        })
}

/// A `filter` reference's key in the id map: the fragment of a same-document
/// `url(#id)`, or the whole `url(file.svg#id)`, under which the renderer
/// registers another document's `<filter>`.
fn parse_filter_url_key(value: &str) -> Option<&str> {
    let value = value.trim();
    let inside = value.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let inside = super::tree::trim_url(inside.trim_matches(|c| c == '"' || c == '\''));
    Some(inside.strip_prefix('#').unwrap_or(inside))
}

/// A `url()` naming an element: `id` for `url(#id)`, or `source#id` for
/// an element of another document (`url(file.svg#id)`), whose ids
/// `collect_external_ids` indexes under that key.
fn parse_url_reference(value: &str) -> Option<&str> {
    let value = value.trim();
    let inside = value.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let inside = super::tree::trim_url(inside.trim_matches(|c| c == '"' || c == '\''));
    match inside.strip_prefix('#') {
        Some(id) => Some(id),
        None => inside.rsplit_once('#')
            .filter(|(source, fragment)| !source.is_empty() && !fragment.is_empty())
            .map(|_| inside),
    }
}

fn parse_url_id(value: &str) -> Option<&str> {
    let value = value.trim();
    let inside = value.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let inside = super::tree::trim_url(inside.trim_matches(|c| c == '"' || c == '\''));
    inside.strip_prefix('#')
}

fn parse_paint_url<'a>(
    value: &'a str,
    current_color: Color,
    custom_props: &crate::types::var_map::VarMap,
) -> Option<(&'a str, Option<Color>)> {
    let (inside, fallback) = super::tree::paint_url_token(value)?;
    // `#id`, or `file.svg#id` for a server in another document
    // (`with_paint_source`).
    let id = inside.strip_prefix('#').or_else(|| inside.rsplit_once('#')
        .filter(|(source, fragment)| !source.is_empty() && !fragment.is_empty())
        .map(|_| inside))?;
    let fallback = (!fallback.is_empty())
        .then(|| parse_svg_color(fallback, custom_props))
        .flatten()
        .or_else(|| {
            fallback
                .eq_ignore_ascii_case("currentColor")
                .then_some(current_color)
        });
    Some((id, fallback))
}

/// `paint-order` (SVG 2 §13.5.1): the fill/stroke order and how many of
/// them paint before the markers. Unlisted operations follow in the
/// default order fill, stroke, markers.
fn parse_paint_order(value: &str) -> ([PaintOp; 2], u8) {
    #[derive(Clone, Copy, PartialEq)]
    enum Op { Fill, Stroke, Markers }
    let mut order: Vec<Op> = Vec::with_capacity(3);
    for token in value.split_ascii_whitespace() {
        let op = match token.to_ascii_lowercase().as_str() {
            "normal" => return ([PaintOp::Fill, PaintOp::Stroke], 2),
            "fill" => Op::Fill,
            "stroke" => Op::Stroke,
            "markers" => Op::Markers,
            _ => return ([PaintOp::Fill, PaintOp::Stroke], 2),
        };
        if order.contains(&op) { return ([PaintOp::Fill, PaintOp::Stroke], 2); }
        order.push(op);
    }
    for op in [Op::Fill, Op::Stroke, Op::Markers] {
        if !order.contains(&op) { order.push(op); }
    }
    let markers_at = order.iter().position(|op| *op == Op::Markers).unwrap_or(2) as u8;
    let mut paint = order.iter().filter_map(|op| match op {
        Op::Fill => Some(PaintOp::Fill),
        Op::Stroke => Some(PaintOp::Stroke),
        Op::Markers => None,
    });
    ([paint.next().unwrap_or(PaintOp::Fill), paint.next().unwrap_or(PaintOp::Stroke)], markers_at)
}

fn with_source_alpha(source: PaintSource, alpha: f32) -> PaintSource {
    match source {
        PaintSource::Color(color) => PaintSource::Color(with_alpha(color, alpha)),
        PaintSource::Url(id, fallback, opacity) => PaintSource::Url(id,
            fallback.map(|color| with_alpha(color, alpha)), opacity * alpha.clamp(0.0, 1.0)),
    }
}

fn with_alpha(mut color: Color, alpha: f32) -> Color {
    color.a = ((color.a as f32) * alpha.clamp(0.0, 1.0)).round() as u8;
    color
}

fn paint_path<'a>(
    pixmap: &mut Pixmap,
    path: &Path,
    node: &SvgNode,
    state: &PaintState,
    fill: Option<&PaintSource>,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    paint_path_ops(pixmap, path, node, state, fill, transform, ids, styles, ancestors, stack, clip,
        &state.paint_order);
}

/// Root placement that the shape's solid paint and its markers can share.
fn solid_shape_view_box_mapping<'fonts>(
    state: &PaintState<'fonts>,
    transform: Transform,
    clip: Option<&Mask>,
) -> Option<&'fonts RootViewBoxMapping> {
    state.root_view_box_mapping.filter(|view| {
        let solid_fill = state.fill.as_ref().is_none_or(|source| matches!(source, PaintSource::Color(_)));
        let supported_stroke = state.stroke.as_ref().is_none_or(|source|
            matches!(source, PaintSource::Color(_))
                && state.non_scaling_stroke && !is_similarity(transform));
        // A clipped stroke-only path can retain its established mapping.
        // A marked or filled shape must share placement with its clip.
        let has_no_fill_or_markers = state.fill.is_none() && state.markers.iter().all(Option::is_none);
        view.transform == transform && solid_fill && supported_stroke
            && (clip.is_none() || has_no_fill_or_markers)
    })
}

/// An unclipped fill from a local paint server can share the normalized
/// root viewport when its sampling coordinates can be rebased with the path.
fn local_paint_view_box_mapping<'fonts>(
    state: &PaintState<'fonts>,
    fill: Option<&PaintSource>,
    transform: Transform,
    clip: Option<&Mask>,
    ids: &HashMap<String, &SvgNode>,
) -> Option<&'fonts RootViewBoxMapping> {
    let view = state.root_view_box_mapping?;
    if view.transform != transform || clip.is_some() || state.stroke.is_some()
        || state.fill_context.is_some() || state.markers.iter().any(Option::is_some)
    {
        return None;
    }
    let PaintSource::Url(id, _, _) = fill? else { return None; };
    if id.contains('#') { return None; }
    let server = ids.get(id)?;
    let can_rebase = match server.kind {
        SvgElementKind::LinearGradient | SvgElementKind::RadialGradient => true,
        SvgElementKind::Pattern => {
            // A pattern viewBox makes the rasterized tile independent
            // of its original placement in the user's coordinate space.
            inherited_server_attr(server, "patternUnits", ids).is_some_and(|value| value == "userSpaceOnUse")
                && server_templates(server, ids)
                    .find_map(|template| template.attr_ascii_case_insensitive("viewBox"))
                    .and_then(|value| parse_view_box(Some(value))).is_some()
        }
        _ => false,
    };
    can_rebase.then_some(view)
}

/// The fill and/or stroke of `path`, in the order of `ops`.
#[allow(clippy::too_many_arguments)]
fn paint_path_ops<'a>(
    pixmap: &mut Pixmap,
    path: &Path,
    node: &SvgNode,
    state: &PaintState,
    fill: Option<&PaintSource>,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
    ops: &[PaintOp],
) {
    if ops.is_empty() {
        return;
    }
    let paint_view = local_paint_view_box_mapping(state, fill, transform, clip, ids);
    let mapping = paint_view.or_else(|| solid_shape_view_box_mapping(state, transform, clip));
    let rebased_path;
    let (path, transform) = if let Some(view) = mapping {
        let (x, y) = view.origin;
        let Some(rebased) = path.clone().transform(Transform::from_translate(-x, -y)) else {
            return;
        };
        rebased_path = rebased;
        (&rebased_path, view.rebased_transform)
    } else {
        (path, transform)
    };
    for &op in ops {
        match op {
            PaintOp::Fill => paint_area_fill(
                pixmap, path, path, state, fill, transform, ids, styles, ancestors, stack,
                paint_view.map(|view| view.origin), clip,
            ),
            PaintOp::Stroke => paint_path_stroke(
                pixmap, path, node, state, transform, ids, styles, ancestors, stack, clip,
            ),
        }
    }
}

/// Fill `path` with a paint server resolved against
/// `server_box`'s bounds (its object bounding box) rather than `path`'s own:
/// a text stroke's server paints the stroked area but maps
/// `objectBoundingBox` to the text's fill box (SVG 2 §13.2).
#[allow(clippy::too_many_arguments)]
fn paint_area_fill<'a>(
    pixmap: &mut Pixmap,
    path: &Path,
    server_box: &Path,
    state: &PaintState,
    fill: Option<&PaintSource>,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    paint_origin: Option<(f32, f32)>,
    clip: Option<&Mask>,
) {
    let Some(source) = fill else {
        return;
    };
    let (server_path, context_map) = context_server(state.fill_context.as_ref(), source, server_box, transform);
    with_paint_source(
        source,
        state,
        server_path,
        ids,
        styles,
        ancestors,
        stack,
        paint_origin,
        |paint| {
            let mapped;
            let paint = match context_map {
                Some(map) => { mapped = { let mut p = paint.clone(); p.shader.transform(map); p }; &mapped }
                None => paint,
            };
            if matches!(paint.shader, tiny_skia::Shader::SolidColor(_))
                && let Some(device) = clip_huge_line_path(path, transform, pixmap.width(), pixmap.height())
            {
                if let Some(device) = device {
                    pixmap.guarded_fill_path(&device, paint, state.fill_rule, Transform::identity(), clip);
                }
                return;
            }
            pixmap.guarded_fill_path(path, paint, state.fill_rule, transform, clip);
        },
    );
}

/// tiny-skia scans rows as `i32` with two bits of supersampling, so a fill
/// more than about 2^29 device pixels tall paints nothing at all. An SVG
/// background under `cover` with an extreme `viewBox` (WPT
/// `background-size/vector/*--cover--*`, 1.6e11 px) reaches that, though
/// only a window of it is rasterized. A huge path made of straight lines is
/// therefore clipped in device space to the pixmap (plus a margin) first:
/// Sutherland–Hodgman per contour keeps every winding number inside the clip,
/// so both fill rules are unchanged there. Returns `None` when the path is
/// small enough or has curves, `Some(None)` when nothing is left.
fn clip_huge_line_path(path: &Path, transform: Transform, width: u32, height: u32) -> Option<Option<Path>> {
    const LIMIT: f32 = (1 << 22) as f32;
    let device = path.clone().transform(transform)?;
    let bounds = device.bounds();
    if bounds.left() >= -LIMIT && bounds.top() >= -LIMIT && bounds.right() <= LIMIT && bounds.bottom() <= LIMIT {
        return None;
    }
    let (x0, y0, x1, y1) = (-2.0, -2.0, f64::from(width) + 2.0, f64::from(height) + 2.0);
    fn clip_against(points: &[(f64, f64)], inside: impl Fn((f64, f64)) -> bool,
        cross: impl Fn((f64, f64), (f64, f64)) -> (f64, f64)) -> Vec<(f64, f64)> {
        let mut out = Vec::with_capacity(points.len() + 4);
        for (index, &current) in points.iter().enumerate() {
            let previous = points[(index + points.len() - 1) % points.len()];
            match (inside(previous), inside(current)) {
                (true, true) => out.push(current),
                (true, false) => out.push(cross(previous, current)),
                (false, true) => { out.push(cross(previous, current)); out.push(current); }
                (false, false) => {}
            }
        }
        out
    }
    let at_x = |x: f64| move |a: (f64, f64), b: (f64, f64)| (x, a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0));
    let at_y = |y: f64| move |a: (f64, f64), b: (f64, f64)| (a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1), y);
    let mut builder = PathBuilder::new();
    let flush = |contour: &mut Vec<(f64, f64)>, builder: &mut PathBuilder| {
        let mut points = std::mem::take(contour);
        points = clip_against(&points, |p| p.0 >= x0, at_x(x0));
        points = clip_against(&points, |p| p.0 <= x1, at_x(x1));
        points = clip_against(&points, |p| p.1 >= y0, at_y(y0));
        points = clip_against(&points, |p| p.1 <= y1, at_y(y1));
        if points.len() >= 3 {
            builder.move_to(points[0].0 as f32, points[0].1 as f32);
            for point in &points[1..] { builder.line_to(point.0 as f32, point.1 as f32); }
            builder.close();
        }
    };
    let mut contour = Vec::new();
    for segment in device.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(p) => {
                flush(&mut contour, &mut builder);
                contour.push((f64::from(p.x), f64::from(p.y)));
            }
            tiny_skia::PathSegment::LineTo(p) => contour.push((f64::from(p.x), f64::from(p.y))),
            tiny_skia::PathSegment::QuadTo(..) | tiny_skia::PathSegment::CubicTo(..) => return None,
            tiny_skia::PathSegment::Close => flush(&mut contour, &mut builder),
        }
    }
    flush(&mut contour, &mut builder);
    Some(builder.finish())
}

fn prepare_svg_dash(values: &[crate::types::CssLength], offset: &crate::types::CssLength,
    resolve: impl Fn(&crate::types::CssLength) -> f32) -> Option<StrokeDash> {
    let mut values: Vec<_> = values.iter().map(|value| resolve(value).max(0.0)).collect();
    if values.len() % 2 == 1 { values.extend_from_within(..); }
    if values.iter().any(|value| value.is_infinite()) {
        // `pathLength="0"` scaled a distance to infinity: an infinite first
        // dash covers the whole path (solid, as Chrome draws it whatever the
        // offset); a later infinite dash or gap runs past any path's end.
        if values[0].is_infinite() { return None; }
        const PAST_ANY_PATH: f32 = 1.0e9;
        for value in &mut values { if value.is_infinite() { *value = PAST_ANY_PATH; } }
        let offset = resolve(offset);
        return StrokeDash::new(values, if offset.is_finite() { offset } else { 0.0 });
    }
    StrokeDash::new(values, resolve(offset))
}

fn svg_shape_stroke_geometry(
    path: &Path, state: &PaintState, stroke_scale: f32,
) -> Stroke {
    let dash = state.stroke_dasharray.as_ref().and_then(|dash| {
        let basis = length_reference(LengthAxis::Normalized, state);
        let needs_calibration = |value: &crate::types::CssLength| !matches!(value,
            crate::types::CssLength::Percent(_) | crate::types::CssLength::Zero);
        let scale = if dash.iter().any(needs_calibration)
            || needs_calibration(&state.stroke_dashoffset)
        {
            path_distance_scale(calibrated_path_length(state), || super::path::measured_path_length(path))
        } else { 1.0 };
        let resolve = |value: &crate::types::CssLength| {
            (resolve_path_distance(value, state, basis, scale) / f64::from(stroke_scale)) as f32
        };
        prepare_svg_dash(dash, &state.stroke_dashoffset, resolve)
    });
    Stroke {
        width: state.stroke_width / stroke_scale,
        line_cap: state.stroke_linecap,
        line_join: state.stroke_linejoin,
        miter_limit: state.stroke_miterlimit,
        dash,
    }
}

fn paint_path_stroke<'a>(
    pixmap: &mut Pixmap,
    path: &Path,
    node: &SvgNode,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let Some(source) = &state.stroke else {
        return;
    };
    if state.stroke_width <= 0.0 {
        return;
    }
    // `vector-effect: non-scaling-stroke` (SVG 2 §13.6): the stroke is
    // drawn in the host coordinate space. Under a uniform scale that is the
    // user-space stroke divided by the scale; under a non-uniform scale or a
    // skew the path is mapped to the device first and stroked there (WPT
    // svg/painting `non-scaling-stroke-non-uniform-scale`).
    let device_space = state.non_scaling_stroke && !is_similarity(transform);
    let stroke_scale = if device_space {
        1.0 / state.host_zoom
    } else if state.non_scaling_stroke {
        host_stroke_scale(transform, state)
    } else {
        1.0
    };
    let device_path;
    let (path_to_stroke, stroke_transform) = if device_space {
        match path.clone().transform(transform) {
            Some(mapped) => { device_path = mapped; (&device_path, Transform::identity()) }
            None => return,
        }
    } else { (path, transform) };
    let stroke = svg_shape_stroke_geometry(path, state, stroke_scale);
    let (server_path, context_map) = context_server(state.stroke_context.as_ref(), source, path, transform);
    let frame = (matches!(node.kind, SvgElementKind::Rect) && !device_space)
        .then(|| rect_stroke_frame(path, &stroke, transform)).flatten();
    with_paint_source(
        source,
        state,
        server_path,
        ids,
        styles,
        ancestors,
        stack,
        None,
        |paint| {
            let mapped;
            let paint = match (context_map, device_space) {
                (None, false) => paint,
                (map, _) => {
                    let mut owned = paint.clone();
                    if let Some(map) = map { owned.shader.transform(map); }
                    // The server's user space, mapped to the device as the path was.
                    if device_space { owned.shader.transform(transform); }
                    mapped = owned;
                    &mapped
                }
            };
            match &frame {
                Some(frame) => pixmap.guarded_fill_path(frame, paint, FillRule::EvenOdd, transform, clip),
                None => pixmap.guarded_stroke_path(path_to_stroke, paint, &stroke, stroke_transform, clip),
            }
        },
    );
}

/// The stroke of a square-cornered `<rect>` with mitred corners, under an
/// axis-aligned transform, as the filled frame between the rectangle grown
/// and shrunk by half the stroke width. Same geometry as the stroke (a
/// right-angle miter stays within any miter limit of at least √2), but
/// tiny-skia rasterizes a stroke no wider than one device pixel as a
/// hairline whose corners lose coverage, where Skia's `drawRect` (Chrome)
/// fills the frame (WPT svg `painting/svg-with-outline` reference).
fn rect_stroke_frame(path: &Path, stroke: &Stroke, transform: Transform) -> Option<Path> {
    if stroke.dash.is_some() || stroke.line_join != tiny_skia::LineJoin::Miter
        || stroke.miter_limit < std::f32::consts::SQRT_2 || transform.kx != 0.0 || transform.ky != 0.0
        || !path.segments().all(|segment| matches!(segment,
            tiny_skia::PathSegment::MoveTo(_) | tiny_skia::PathSegment::LineTo(_) | tiny_skia::PathSegment::Close))
        || path.len() > 6
    {
        return None;
    }
    let bounds = path.bounds();
    // Every point is a corner of its bounds: the path is that rectangle.
    let corner = |point: tiny_skia::Point| (point.x == bounds.left() || point.x == bounds.right())
        && (point.y == bounds.top() || point.y == bounds.bottom());
    if !path.points().iter().all(|point| corner(*point)) || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let half = stroke.width / 2.0;
    let outer = tiny_skia::Rect::from_ltrb(bounds.left() - half, bounds.top() - half,
        bounds.right() + half, bounds.bottom() + half)?;
    let mut builder = PathBuilder::new();
    builder.push_rect(outer);
    if let Some(inner) = tiny_skia::Rect::from_ltrb(bounds.left() + half, bounds.top() + half,
        bounds.right() - half, bounds.bottom() - half)
    {
        builder.push_rect(inner);
    }
    builder.finish()
}

/// Accept one closed contour with four nonempty alternating orthogonal edges.
fn is_closed_rectangle(path: &Path) -> bool {
    use tiny_skia::PathSegment::{Close, LineTo, MoveTo};

    let points = path.points();
    let (a, b, c, d) = match points {
        [a, b, c, d] => (*a, *b, *c, *d),
        [a, b, c, d, last] if a == last => (*a, *b, *c, *d),
        _ => return false,
    };
    let mut segments = path.segments();
    if !matches!(segments.next(), Some(MoveTo(_)))
        || !segments.by_ref().take(points.len() - 1).all(|segment| matches!(segment, LineTo(_)))
        || !matches!(segments.next(), Some(Close))
        || segments.next().is_some()
    {
        return false;
    }
    let horizontal = |a: tiny_skia::Point, b: tiny_skia::Point| a.y == b.y && a.x != b.x;
    let vertical = |a: tiny_skia::Point, b: tiny_skia::Point| a.x == b.x && a.y != b.y;
    (horizontal(a, b) && vertical(b, c) && horizontal(c, d) && vertical(d, a))
        || (vertical(a, b) && horizontal(b, c) && vertical(c, d) && horizontal(d, a))
}

/// Whether `transform` scales both axes alike with no skew (a rotation,
/// uniform scale and translation), so a stroke width maps to one width.
fn is_similarity(transform: Transform) -> bool {
    let (a, b, c, d) = (transform.sx, transform.ky, transform.kx, transform.sy);
    let (x_len, y_len) = ((a * a + b * b).sqrt(), (c * c + d * d).sqrt());
    let tolerance = 1e-4 * x_len.max(y_len).max(f32::MIN_POSITIVE);
    (x_len - y_len).abs() <= tolerance && (a * c + b * d).abs() <= tolerance * x_len.max(y_len)
}

fn transform_scale(transform: Transform) -> f32 {
    let sx = (transform.sx * transform.sx + transform.ky * transform.ky).sqrt();
    let sy = (transform.kx * transform.kx + transform.sy * transform.sy).sqrt();
    ((sx + sy) / 2.0).max(0.0001)
}

fn with_paint_source<'a>(
    source: &PaintSource,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    paint_origin: Option<(f32, f32)>,
    draw: impl FnOnce(&Paint),
) {
    // A paint server in another document (`url(file.svg#id)`, SVG 2
    // §13.2): resolved in that document's ids and style sheet. One not
    // loaded (or not allowed) finds nothing below and takes the fallback.
    if let PaintSource::Url(id, fallback, server_opacity) = source
        && let Some((document, fragment)) = id.rsplit_once('#')
        && !document.is_empty()
    {
        if let Some(root) = ids.get(&format!("{document}#")).copied() {
            let external = PaintSource::Url(fragment.to_owned(), *fallback, *server_opacity);
            with_external_paint_source(&external, root, state, path,
                external_document_ids(ids, document), false, stack, draw);
            return;
        }
        if let Some(resource) = state.cors_gradient_documents.as_deref()
            .and_then(|documents| documents.get(document))
        {
            let mut external_ids = HashMap::new();
            collect_id_nodes(&resource.root, &mut external_ids);
            if external_ids.get(fragment).is_some_and(|node| matches!(node.kind,
                SvgElementKind::LinearGradient | SvgElementKind::RadialGradient))
            {
                let external = PaintSource::Url(fragment.to_owned(), *fallback, *server_opacity);
                with_external_paint_source(&external, &resource.root, state, path,
                    external_ids, true, stack, draw);
                return;
            }
        }
    }
    let mut paint = Paint::default();
    match source {
        PaintSource::Color(color) => {
            paint.set_color(apply_opacity(*color, state.opacity).to_tiny_skia());
            draw(&paint);
        }
        PaintSource::Url(id, fallback, server_opacity) => {
            // The server's paint takes the fill/stroke opacity with the
            // element's own.
            let base_opacity = state.opacity;
            let scaled;
            let state = if *server_opacity < 1.0 {
                scaled = PaintState { opacity: state.opacity * server_opacity, ..state.clone() };
                &scaled
            } else { state };
            if let Some(pattern) = ids
                .get(id)
                .copied()
                .filter(|node| matches!(node.kind, SvgElementKind::Pattern))
            {
                let tile = if stack.iter().any(|seen| seen == id)
                    || stack.len() >= crate::layout::stack_guard::max_tree_depth() {
                    None
                } else {
                    stack.push(id.clone());
                    let tile = render_pattern_tile(pattern, state, path, ids, styles, ancestors, stack);
                    stack.pop();
                    tile
                };
                // A non-invertible `patternTransform` leaves no tile space:
                // the paint falls back (WPT `pattern-transform-02`).
                let tile_transform = pattern_transform(pattern, state, path, ids, ancestors, paint_origin);
                let tile = tile.filter(|_| checked_invert(tile_transform).is_some());
                if let Some(tile) = tile {
                    let Some(src) = PixmapRef::from_bytes(tile.data(), tile.width(), tile.height())
                    else {
                        let Some(color) = fallback else {
                            return;
                        };
                        paint.set_color(apply_opacity(*color, base_opacity).to_tiny_skia());
                        draw(&paint);
                        return;
                    };
                    paint.shader = tiny_skia::Pattern::new(
                        src,
                        SpreadMode::Repeat,
                        tiny_skia::FilterQuality::Nearest,
                        state.opacity.clamp(0.0, 1.0),
                        tile_transform,
                    );
                    draw(&paint);
                } else {
                    let Some(color) = fallback else {
                        return;
                    };
                    paint.set_color(apply_opacity(*color, base_opacity).to_tiny_skia());
                    draw(&paint);
                }
            } else if let Some(shader) = ids
                .get(id)
                .and_then(|node| gradient_shader(node, state, path, ids, styles, ancestors, paint_origin))
            {
                paint.shader = shader;
                draw(&paint);
            } else {
                let Some(color) = fallback else {
                    return;
                };
                paint.set_color(apply_opacity(*color, base_opacity).to_tiny_skia());
                draw(&paint);
            }
        }
    }
}

/// `with_paint_source` for a server in the external document `document`
/// (rooted at `root`): its definitions cascade in that document, which has
/// no DOM nodes and none of the page's `:target`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn with_external_paint_source<'a>(
    source: &PaintSource,
    root: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    external_ids: HashMap<String, &'a SvgNode>,
    secure: bool,
    stack: &mut Vec<String>,
    draw: impl FnOnce(&Paint),
) {
    let external_styles = collect_style_rules(root);
    let mut external_ancestors = vec![root];
    let external_state = PaintState {
        dom_root: None,
        target_id: None,
        cors_gradient_documents: None,
        external_images_allowed: !secure && state.external_images_allowed,
        ..state.clone()
    };
    with_paint_source(source, &external_state, path, &external_ids, &external_styles,
        &mut external_ancestors, stack, None, draw);
}

/// The inline-SVG DOM element of `resource`, walking from the document
/// root `root` (whose DOM element is `dom_root`) as
/// `resource_definition_state` does.
fn svg_resource_dom<'d>(resource: &SvgNode, root: &SvgNode, dom_root: Option<&'d WebCore>)
    -> Option<&'d WebCore>
{
    let dom_root = dom_root?;
    let mut traversal = vec![(root, 0usize)];
    while let Some((node, next_child)) = traversal.last_mut() {
        if std::ptr::eq(*node, resource) {
            let mut dom = Some(dom_root);
            for (_, child) in &traversal[..traversal.len() - 1] {
                dom = dom.and_then(|parent| svg_dom_child(parent, child.saturating_sub(1)));
            }
            return dom;
        }
        if let Some(child) = node.children.get(*next_child) {
            *next_child += 1;
            traversal.push((child, 0));
        } else {
            traversal.pop();
        }
    }
    None
}

fn resource_definition_state<'a, 'fonts>(
    resource: &'a SvgNode,
    inherited: &PaintState<'fonts>,
    styles: &[CssRule],
    ancestors: &[&'a SvgNode],
) -> (PaintState<'fonts>, Vec<&'a SvgNode>, Option<&'fonts WebCore>) {
    // Paint servers inherit from their definition tree, not the referencing shape.
    let mut definition_path = Vec::new();
    let mut definition_dom = Vec::new();
    if let Some(root) = ancestors.first().copied() {
        let mut traversal = vec![(root, 0usize)];
        while let Some((node, next_child)) = traversal.last_mut() {
            if std::ptr::eq(*node, resource) {
                definition_path.extend(traversal.iter().map(|(node, _)| *node));
                let mut dom = inherited.dom_root;
                for (index, _) in traversal.iter().enumerate() {
                    definition_dom.push(dom);
                    if let Some((_, child)) = traversal.get(index) {
                        dom = dom.and_then(|parent| svg_dom_child(parent, (*child).saturating_sub(1)));
                    }
                }
                break;
            }
            if let Some(child) = node.children.get(*next_child) {
                *next_child += 1;
                traversal.push((child, 0));
            } else {
                traversal.pop();
            }
        }
    }
    if definition_path.is_empty() {
        definition_path.push(resource);
        definition_dom.push(None);
    }
    let mut resource_state = PaintState::default();
    resource_state.image_resources = Arc::clone(&inherited.image_resources);
    resource_state.external_images_allowed = inherited.external_images_allowed;
    resource_state.text_system = inherited.text_system.clone();
    resource_state.dom_root = inherited.dom_root;
    resource_state.page_viewport = inherited.page_viewport;
    resource_state.remaining_nodes = inherited.remaining_nodes.clone();
    resource_state.initial_custom_props = Arc::clone(&inherited.initial_custom_props);
    resource_state.custom_props = (*inherited.initial_custom_props).clone();
    resource_state.viewport_width = inherited.viewport_width;
    resource_state.viewport_height = inherited.viewport_height;
    resource_state.root_font_size = inherited.root_font_size;
    resource_state.computed_root_font_size = inherited.computed_root_font_size;
    resource_state.outer_root_font_size = inherited.outer_root_font_size;
    let mut definition_ancestors = Vec::new();
    for (definition, dom) in definition_path.into_iter().zip(definition_dom.iter().copied()) {
        resource_state = state_for_node(definition, resource_state, styles, &definition_ancestors, dom);
        definition_ancestors.push(definition);
    }
    (resource_state, definition_ancestors, definition_dom.last().copied().flatten())
}

fn render_pattern_tile<'a>(
    pattern: &'a SvgNode,
    inherited: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
) -> Option<Pixmap> {
    // Attributes and content come down the `href` chain (SVG 2 §14.3.4):
    // the content is the nearest template's with element children, styled
    // in its own document context.
    let content = server_templates(pattern, ids)
        .find(|template| !template.children.is_empty())
        .unwrap_or(pattern);
    let (pattern_state, mut definition_ancestors, pattern_dom) =
        resource_definition_state(content, inherited, styles, ancestors);
    let attr = |name| inherited_server_attr(pattern, name, ids);
    let bounds = path.bounds();
    let pattern_units_bbox = !attr("patternUnits").is_some_and(|value| value == "userSpaceOnUse");
    let mut unit_state = pattern_state.clone();
    if pattern_units_bbox {
        unit_state.viewport_width = 1.0;
        unit_state.viewport_height = 1.0;
    }
    let length = |name, axis| server_attr_node(pattern, name, ids)
        .and_then(|template| attr_length(template, name, axis, &unit_state)).unwrap_or(0.0);
    let mut width = length("width", LengthAxis::X);
    let mut height = length("height", LengthAxis::Y);
    if pattern_units_bbox {
        width *= bounds.width();
        height *= bounds.height();
    }
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let width = width.ceil() as u32;
    let height = height.ceil() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let mut tile = Pixmap::new(width, height)?;
    let mut transform = Transform::identity();
    let view_box = server_templates(pattern, ids)
        .find_map(|template| template.attr_ascii_case_insensitive("viewBox"))
        .and_then(|v| parse_view_box(Some(v)));
    if let Some(vb) = view_box {
        // A zero-sized viewBox disables rendering of the content: the tile
        // stays empty, an empty fill rather than the fallback (SVG 2 §8.6;
        // WPT svg/coordinate-systems `viewBox-zero-disables-rendering-pattern`).
        if vb.width == 0.0 || vb.height == 0.0 { return Some(tile); }
        // `preserveAspectRatio` places the viewBox in the tile (SVG 2 §8.2).
        let aspect = crate::svg::geometry::parse_preserve_aspect_ratio(attr("preserveAspectRatio").as_deref());
        transform = view_box_transform(vb, width as f32, height as f32, aspect);
    } else if attr("patternContentUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        // SVG 2 §14.3.3: content coordinates are fractions of the
        // bounding box, from the tile's origin (WPT `paint-context-004`:
        // a 0.03125 stroke on a 64px box is 2 units wide); a percentage is
        // a fraction too (the viewport is the unit box).
        let mut content_state = pattern_state.clone();
        content_state.viewport_width = 1.0;
        content_state.viewport_height = 1.0;
        let transform = transform.pre_scale(bounds.width(), bounds.height());
        for (index, child) in content.children.iter().enumerate() {
            paint_node(
                child,
                &mut tile,
                content_state.clone(),
                transform,
                ids,
                styles,
                &mut definition_ancestors,
                stack,
                None,
                true,
                pattern_dom.and_then(|dom| svg_dom_child(dom, index)),
            );
        }
        return Some(tile);
    }
    for (index, child) in content.children.iter().enumerate() {
        paint_node(
            child,
            &mut tile,
            pattern_state.clone(),
            transform,
            ids,
            styles,
            &mut definition_ancestors,
            stack,
            None,
            true,
            pattern_dom.and_then(|dom| svg_dom_child(dom, index)),
        );
    }
    Some(tile)
}

fn pattern_transform<'a>(pattern: &'a SvgNode, state: &PaintState, path: &Path,
    ids: &HashMap<String, &'a SvgNode>, ancestors: &[&'a SvgNode],
    origin: Option<(f32, f32)>) -> Transform {
    // Every attribute below may come from an `href` template (SVG 2
    // §14.3.4; WPT svg/pservers `pattern-transform-clear`).
    let mut attribute = inherited_server_attr(pattern, "patternTransform", ids).as_deref()
        .and_then(parse_transform_list)
        .unwrap_or_else(Transform::identity);
    let bounds = path.bounds();
    let pattern_units_bbox = !inherited_server_attr(pattern, "patternUnits", ids)
        .is_some_and(|value| value == "userSpaceOnUse");
    let mut unit_state = state.clone();
    if pattern_units_bbox {
        unit_state.viewport_width = 1.0;
        unit_state.viewport_height = 1.0;
    }
    let length = |name, axis| server_attr_node(pattern, name, ids)
        .and_then(|template| attr_length(template, name, axis, &unit_state)).unwrap_or(0.0);
    let mut x = length("x", LengthAxis::X);
    let mut y = length("y", LengthAxis::Y);
    if pattern_units_bbox {
        let (width, height) = (bounds.width(), bounds.height());
        let (left, top) = (bounds.left(), bounds.top());
        x = left + x * width;
        y = top + y * height;
        if !attribute.is_identity() {
            // SVG 2 §14.3: the presentation matrix acts in pattern units.
            // Convert it to user space before the CSS cascade applies its
            // lengths, since the tile is already rasterized in user space.
            let units = Transform::from_translate(left, top).pre_scale(width, height);
            attribute = unit_box_transform_in_user_space(attribute, units);
        }
    }
    let transform = server_css_transform(pattern, attribute, state, ancestors, None);
    let (origin_x, origin_y) = origin.unwrap_or_default();
    let transform = origin.map_or(transform, |origin| paint_transform_at_origin(transform, origin));
    transform.pre_translate(x - origin_x, y - origin_y)
}

fn gradient_shader<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    origin: Option<(f32, f32)>,
) -> Option<tiny_skia::Shader<'static>> {
    match node.kind {
        SvgElementKind::LinearGradient => {
            linear_gradient_shader(node, state, path, ids, styles, ancestors, origin)
        }
        SvgElementKind::RadialGradient => {
            radial_gradient_shader(node, state, path, ids, styles, ancestors, origin)
        }
        _ => None,
    }
}

fn linear_gradient_shader<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    origin: Option<(f32, f32)>,
) -> Option<tiny_skia::Shader<'static>> {
    let space = gradient_space(node, state, path, ids, ancestors, origin)?;
    let x = space.x;
    let y = space.y;
    let x1 = x.resolve(node, ids, "x1", x.percentage(0.0));
    let y1 = y.resolve(node, ids, "y1", y.percentage(0.0));
    let x2 = x.resolve(node, ids, "x2", x.percentage(1.0));
    let y2 = y.resolve(node, ids, "y2", y.percentage(0.0));
    LinearGradient::new(
        SkPoint::from_xy(x1, y1),
        SkPoint::from_xy(x2, y2),
        gradient_stops(node, state, ids, styles, ancestors),
        gradient_spread(node, ids),
        space.transform,
    )
}

fn radial_gradient_shader<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    origin: Option<(f32, f32)>,
) -> Option<tiny_skia::Shader<'static>> {
    let space = gradient_space(node, state, path, ids, ancestors, origin)?;
    let x = space.x;
    let y = space.y;
    let radius = space.radius;
    let cx = x.resolve(node, ids, "cx", x.percentage(0.5));
    let cy = y.resolve(node, ids, "cy", y.percentage(0.5));
    let fx = x.resolve(node, ids, "fx", cx);
    let fy = y.resolve(node, ids, "fy", cy);
    let r = radius.resolve(node, ids, "r", radius.percentage(0.5));
    // SVG 2 §14.2.2: `fr` is the focal circle's radius (default 0%).
    let fr = radius.resolve(node, ids, "fr", 0.0);
    RadialGradient::new(
        SkPoint::from_xy(fx, fy),
        fr.max(0.0),
        SkPoint::from_xy(cx, cy),
        r.max(0.0),
        gradient_stops(node, state, ids, styles, ancestors),
        gradient_spread(node, ids),
        space.transform,
    )
}

/// SVG 2 §14.2 defines an object-bounding-box gradient in unit-box space.
/// Its authored transform therefore applies before the box's affine map.
struct GradientSpace {
    x: GradientCoordinate,
    y: GradientCoordinate,
    radius: GradientCoordinate,
    transform: Transform,
}

fn gradient_space<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    ancestors: &[&'a SvgNode],
    origin: Option<(f32, f32)>,
) -> Option<GradientSpace> {
    let user_space =
        inherited_server_attr(node, "gradientUnits", ids).is_some_and(|value| value == "userSpaceOnUse");
    let span = |axis| if user_space { viewport_axis_length(axis, state) } else { 1.0 };
    let units = if user_space {
        None
    } else {
        let bounds = path.bounds();
        if bounds.width() == 0.0 || bounds.height() == 0.0 { return None; }
        Some(Transform::from_translate(bounds.left(), bounds.top())
            .pre_scale(bounds.width(), bounds.height()))
    };
    let transform = gradient_transform(node, ids, state, ancestors, units)?;
    let origin = origin.filter(|_| user_space);
    let (x, y) = origin.unwrap_or_default();
    let transform = origin.map_or(transform, |origin| paint_transform_at_origin(transform, origin));
    Some(GradientSpace {
        x: GradientCoordinate { percentage_span: span(LengthAxis::X), origin: x },
        y: GradientCoordinate { percentage_span: span(LengthAxis::Y), origin: y },
        radius: GradientCoordinate { percentage_span: span(LengthAxis::Normalized), origin: 0.0 },
        transform,
    })
}

/// T(-origin) * transform * T(origin), rounding only the resulting
/// translation so a small authored offset survives cancellation.
fn paint_transform_at_origin(mut transform: Transform, (x, y): (f32, f32)) -> Transform {
    let (x, y) = (f64::from(x), f64::from(y));
    transform.tx = (f64::from(transform.tx) + (f64::from(transform.sx) - 1.0) * x
        + f64::from(transform.kx) * y) as f32;
    transform.ty = (f64::from(transform.ty) + f64::from(transform.ky) * x
        + (f64::from(transform.sy) - 1.0) * y) as f32;
    transform
}

fn gradient_spread(node: &SvgNode, ids: &HashMap<String, &SvgNode>) -> SpreadMode {
    match inherited_server_attr(node, "spreadMethod", ids).as_deref() {
        Some("reflect") => SpreadMode::Reflect,
        Some("repeat") => SpreadMode::Repeat,
        _ => SpreadMode::Pad,
    }
}

/// The gradient's `gradientTransform`, `None` when it is not invertible:
/// the gradient then has no user space to map and the paint falls back
/// (as Chrome does; WPT `gradient-transform-01`/`-02`).
/// The gradient's transform (its own CSS transform, else `gradientTransform`
/// along the `href` chain), or None when it is not invertible.
fn gradient_transform<'a>(node: &'a SvgNode, ids: &HashMap<String, &'a SvgNode>, state: &PaintState,
    ancestors: &[&'a SvgNode], units: Option<Transform>) -> Option<Transform>
{
    let attribute = inherited_server_attr(node, "gradientTransform", ids)
        .as_deref()
        .and_then(parse_transform_list)
        .unwrap_or_else(Transform::identity);
    let transform = server_css_transform(node, attribute, state, ancestors, units);
    checked_invert(transform).map(|_| transform)
}

/// A paint server's transform with its own CSS transform properties: in
/// SVG 2 `gradientTransform`/`patternTransform` are the presentation
/// attributes of the `transform` property (§14.2.2, §14.3.2), so a CSS
/// `transform` replaces `attribute` and `translate`/`rotate`/`scale` and
/// `transform-origin` apply about the server's user-space origin (WPT
/// svg/pservers `gradient-transform-03`, `pattern-transform-03`). The CSS
/// values are the element's own: they do not come down an `href` chain.
fn server_css_transform(node: &SvgNode, attribute: Transform, state: &PaintState, ancestors: &[&SvgNode],
    units: Option<Transform>) -> Transform
{
    let Some(dom) = ancestors.first().and_then(|root| svg_resource_dom(node, root, state.dom_root))
        .filter(|dom| dom.style.has_transform() || dom.style.rare().transform_origin.is_some())
    else { return units.map_or(attribute, |units| units.pre_concat(attribute)) };
    let (viewport_w, viewport_h) = state.page_viewport.unwrap_or((state.viewport_width, state.viewport_height));
    let ctx = crate::types::TransformCtx {
        font_px: state.font_size,
        root_font_px: state.root_font_size,
        viewport_w,
        viewport_h,
    };
    let attribute = dom.style.effects.css_transform.ops.is_empty().then(|| {
        units.map_or(attribute, |units| unit_box_transform_in_user_space(attribute, units))
    });
    // CSS lengths resolve in user space. Apply the box map to the
    // gradient coordinates before applying the resulting CSS matrix.
    let css = svg_css_local_matrix(&dom.style, attribute, None,
        crate::types::Rect::new(0.0, 0.0, 0.0, 0.0), &ctx);
    units.map_or(css, |units| css.pre_concat(units))
}

fn unit_box_transform_in_user_space(attribute: Transform, units: Transform) -> Transform {
    if attribute.is_identity() { return attribute; }
    checked_invert(units).map_or(attribute, |inverse| units.pre_concat(attribute).pre_concat(inverse))
}

/// A gradient number is in gradient units, while a percentage references
/// the current viewport axis for user space, or the unit box otherwise.
struct GradientCoordinate {
    percentage_span: f32,
    origin: f32,
}

impl GradientCoordinate {
    fn percentage(&self, ratio: f32) -> f32 {
        (f64::from(ratio) * f64::from(self.percentage_span) - f64::from(self.origin)) as f32
    }

    fn resolve(&self, node: &SvgNode, ids: &HashMap<String, &SvgNode>, name: &str, fallback: f32) -> f32 {
        let Some(raw) = inherited_server_attr(node, name, ids) else { return fallback; };
        let Some(value) = percent_or_number(&raw) else { return fallback; };
        if raw.trim().ends_with('%') { self.percentage(value) } else { value - self.origin }
    }
}

fn percent_or_number(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    if let Some(percent) = trimmed.strip_suffix('%') {
        number(percent).map(|v| v / 100.0)
    } else {
        // `number` reads a leading number and ignores a unit after it.
        absolute_length_px(trimmed).or_else(|| number(trimmed))
    }
}

/// A length in an absolute unit as CSS pixels (css-values-4 §6.2: 1in =
/// 96px). A gradient coordinate keeps that number in its units, so in
/// `objectBoundingBox` `x2="1in"` is `x2="96"` (WPT svg/pservers
/// `gradient-objectBoundingBox-absolute-units`).
fn absolute_length_px(value: &str) -> Option<f32> {
    const UNITS: [(&str, f32); 7] = [("px", 1.0), ("in", 96.0), ("cm", 96.0 / 2.54),
        ("mm", 96.0 / 25.4), ("pt", 96.0 / 72.0), ("pc", 16.0), ("q", 96.0 / 101.6)];
    let lower = value.to_ascii_lowercase();
    UNITS.iter().find_map(|(unit, scale)| lower.strip_suffix(unit)
        .filter(|number| !number.ends_with(|c: char| c.is_ascii_alphabetic()))
        .and_then(|number| number.trim_end().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v * scale))
}

fn gradient_stops<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
) -> Vec<SkGradientStop> {
    let mut stops = Vec::new();
    collect_gradient_stops(
        node,
        state,
        ids,
        styles,
        ancestors,
        &mut stops,
        &mut Vec::new(),
    );
    if stops.len() > 1 && gradient_interpolates_linear_rgb(node, state, styles, ancestors) {
        stops = linear_rgb_gradient_stops(&stops);
    }
    stops.into_iter().map(|(offset, color)| SkGradientStop::new(offset, color)).collect()
}

/// The referencing gradient element's `color-interpolation` is `linearRGB`
/// (SVG 2 §13.4.1: gradients interpolate in that space). Inline SVG reads
/// the element's computed style; a native tree its own declarations.
fn gradient_interpolates_linear_rgb<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
) -> bool {
    use crate::types::SvgFilterColorInterpolation as Space;
    if let Some(dom) = ancestors.first().copied()
        .and_then(|root| svg_resource_dom(node, root, state.dom_root))
        .filter(|dom| dom.tag.eq_ignore_ascii_case("lineargradient") || dom.tag.eq_ignore_ascii_case("radialgradient"))
    {
        return dom.style.rare().svg_color_interpolation == Space::LinearRgb;
    }
    let declared = node.attr("color-interpolation").is_some()
        || node.attr("style").is_some_and(|style| style.contains("color-interpolation"))
        || !styles.is_empty();
    if !declared { return false; }
    let mut inherited = PaintState::default();
    inherited.custom_props = state.custom_props.clone();
    ancestors.push(node);
    let linear = state_for_node(node, inherited, styles, ancestors, None).color_interpolation == Space::LinearRgb;
    ancestors.pop();
    linear
}

/// Stops that make tiny-skia's sRGB interpolation follow linear-light
/// interpolation (SVG 2 §13.4.1 `linearRGB`): each interval is re-sampled
/// at 16 points, interpolated in linear RGB and encoded back to sRGB;
/// alpha interpolates linearly. The per-sample error is under one 8-bit
/// step for typical stops.
fn linear_rgb_gradient_stops(stops: &[(f32, tiny_skia::Color)]) -> Vec<(f32, tiny_skia::Color)> {
    const STEPS: usize = 16;
    fn to_linear(c: f32) -> f32 { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } }
    fn to_srgb(c: f32) -> f32 { if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 } }
    let mut out = Vec::with_capacity(stops.len() * STEPS);
    out.push(stops[0]);
    for pair in stops.windows(2) {
        let ((from, a), (to, b)) = (pair[0], pair[1]);
        if to <= from {
            out.push(pair[1]);
            continue;
        }
        let (la, lb) = ([a.red(), a.green(), a.blue()].map(to_linear), [b.red(), b.green(), b.blue()].map(to_linear));
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let channel = |index: usize| to_srgb(la[index] + (lb[index] - la[index]) * t).clamp(0.0, 1.0);
            let alpha = a.alpha() + (b.alpha() - a.alpha()) * t;
            let color = tiny_skia::Color::from_rgba(channel(0), channel(1), channel(2), alpha.clamp(0.0, 1.0))
                .unwrap_or(b);
            out.push((from + (to - from) * t, color));
        }
    }
    out
}

fn collect_gradient_stops<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stops: &mut Vec<(f32, tiny_skia::Color)>,
    stack: &mut Vec<String>,
) {
    // A gradient without stops takes its `href` template's (SVG 2 §14.2.3),
    // followed in a loop to the end of the chain; a cycle is an error and
    // ends it.
    // The walk is `server_templates`, the one every inherited attribute
    // takes; a template already being painted further out ends it too.
    let (base_ancestors, base_stack) = (ancestors.len(), stack.len());
    for (index, template) in server_templates(node, ids).enumerate() {
        if index > 0 {
            let id = template.attr("id").unwrap_or_default();
            if stack[..base_stack].iter().any(|seen| seen == id) { break; }
            stack.push(id.to_string());
        }
        collect_own_gradient_stops(template, state, styles, ancestors, stops);
        ancestors.push(template);
        if !stops.is_empty() { break; }
    }
    ancestors.truncate(base_ancestors);
    stack.truncate(base_stack);
}

/// The `<stop>` children of one gradient element.
fn collect_own_gradient_stops<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stops: &mut Vec<(f32, tiny_skia::Color)>,
) {
    // Inline SVG: the HTML cascade owns each stop's computed `stop-color`
    // and `stop-opacity`, including running CSS animations and transitions
    // on them (SVG 2 §14.2), so read them from the stop's DOM element.
    let gradient_dom = ancestors.first().copied()
        .and_then(|root| svg_resource_dom(node, root, state.dom_root))
        .filter(|dom| dom.tag.eq_ignore_ascii_case("lineargradient") || dom.tag.eq_ignore_ascii_case("radialgradient"));
    ancestors.push(node);
    let mut inherited = PaintState::default();
    inherited.custom_props = state.custom_props.clone();
    inherited.current_color = state.current_color;
    let gradient_state = state_for_node(node, inherited, styles, ancestors, None);
    for (index, child) in node.children.iter().enumerate() {
        if svg_tag_name(child).eq_ignore_ascii_case("stop") {
            let offset = percent_or_number(child.attr("offset").unwrap_or("0")).unwrap_or(0.0);
            let mut stop_state = state_for_node(child, gradient_state.clone(), styles, ancestors, None);
            if let Some(dom) = gradient_dom.and_then(|gradient| svg_dom_child(gradient, index))
                .filter(|dom| dom.tag.eq_ignore_ascii_case("stop"))
            {
                stop_state.stop_color = dom.style.rare().svg_stop_color;
                stop_state.stop_opacity = dom.style.rare().svg_stop_opacity.clamp(0.0, 1.0);
                // A SMIL animation of `stop-color`/`stop-opacity` overrides
                // the cascaded value (SMIL animation sandwich, SVG 2 §19.2;
                // WPT svg/animations `stop-animation-01`).
                apply_animated_paint_attrs(&mut stop_state, child);
            }
            let color = with_alpha(stop_state.stop_color, stop_state.stop_opacity);
            stops.push((offset, apply_opacity(color, state.opacity).to_tiny_skia()));
        }
    }
    ancestors.pop();
}

/// A paint server and its `href` templates, nearest first: the one walk
/// every inherited paint-server attribute and the pattern content follow
/// (SVG 2 §14.2.3 gradients, §14.3.4 patterns). A gradient's template is
/// any gradient element, a pattern's a pattern; any other target, a
/// missing one or a cycle ends the chain.
struct ServerTemplates<'a, 'm> {
    next: Option<&'a SvgNode>,
    pattern: bool,
    ids: &'m HashMap<String, &'a SvgNode>,
    seen: std::collections::HashSet<&'a str>,
}

fn server_templates<'a, 'm>(node: &'a SvgNode, ids: &'m HashMap<String, &'a SvgNode>) -> ServerTemplates<'a, 'm> {
    let pattern = matches!(node.kind, SvgElementKind::Pattern);
    ServerTemplates { next: Some(node), pattern, ids, seen: node.attr("id").into_iter().collect() }
}

impl<'a> Iterator for ServerTemplates<'a, '_> {
    type Item = &'a SvgNode;
    fn next(&mut self) -> Option<&'a SvgNode> {
        let node = self.next.take()?;
        self.next = href_id(node).filter(|id| self.seen.insert(id))
            .and_then(|id| self.ids.get(id).copied())
            .filter(|target| if self.pattern { matches!(target.kind, SvgElementKind::Pattern) }
                else { matches!(target.kind, SvgElementKind::LinearGradient | SvgElementKind::RadialGradient) });
        Some(node)
    }
}

/// The nearest element along the `href` chain that sets `name`.
fn server_attr_node<'a>(node: &'a SvgNode, name: &str, ids: &HashMap<String, &'a SvgNode>) -> Option<&'a SvgNode> {
    server_templates(node, ids).find(|template| template.attr(name).is_some())
}

fn inherited_server_attr<'a>(
    node: &'a SvgNode,
    name: &str,
    ids: &HashMap<String, &'a SvgNode>,
) -> Option<String> {
    server_attr_node(node, name, ids).and_then(|template| template.attr(name)).map(str::to_string)
}

fn href_id(node: &SvgNode) -> Option<&str> {
    node.reference_href().and_then(|href| href.strip_prefix('#'))
}

fn apply_opacity(mut color: Color, opacity: f32) -> Color {
    color.a = ((color.a as f32) * opacity.clamp(0.0, 1.0)).round() as u8;
    color
}

/// [`viewport_user_size`] of an inline `<svg>` whose effective zoom is
/// `zoom`: without a `viewBox` (or intrinsic size) a user unit is `zoom`
/// raster pixels, so the zoomed raster is `zoom` times the user viewport.
fn zoomed_viewport_user_size(view_box: Option<SvgViewBox>, intrinsic_w: f32, intrinsic_h: f32,
    raster_w: u32, raster_h: u32, zoom: f32) -> (f32, f32) {
    let (w, h) = viewport_user_size(view_box, intrinsic_w, intrinsic_h, raster_w, raster_h);
    if view_box.is_some() { return (w, h); }
    (if intrinsic_w > 0.0 { w } else { w / zoom }, if intrinsic_h > 0.0 { h } else { h / zoom })
}

fn viewport_user_size(
    view_box: Option<SvgViewBox>,
    intrinsic_w: f32,
    intrinsic_h: f32,
    raster_w: u32,
    raster_h: u32,
) -> (f32, f32) {
    if let Some(vb) = view_box {
        return (vb.width.max(0.0), vb.height.max(0.0));
    }
    (
        intrinsic_w.max(raster_w as f32).max(1.0),
        intrinsic_h.max(raster_h as f32).max(1.0),
    )
}

fn svg_viewport_mapping(
    view_box: Option<SvgViewBox>, aspect: Option<&str>, extent: (f32, f32), intrinsic: (f32, f32),
    zoom: f32,
) -> Transform {
    if let Some(view) = view_box {
        return view_box_transform(view, extent.0, extent.1, parse_preserve_aspect_ratio(aspect));
    }
    let sx = if intrinsic.0 > 0.0 { extent.0 / intrinsic.0 } else { zoom };
    let sy = if intrinsic.1 > 0.0 { extent.1 / intrinsic.1 } else { zoom };
    Transform::from_scale(sx, sy)
}

pub(crate) fn view_box_transform(
    vb: SvgViewBox,
    viewport_w: f32,
    viewport_h: f32,
    preserve_aspect_ratio: PreserveAspectRatio,
) -> Transform {
    if vb.width <= 0.0 || vb.height <= 0.0 || viewport_w <= 0.0 || viewport_h <= 0.0 {
        return Transform::identity();
    }
    match preserve_aspect_ratio {
        PreserveAspectRatio::None => {
            let sx = viewport_w / vb.width;
            let sy = viewport_h / vb.height;
            Transform::from_row(sx, 0.0, 0.0, sy, -vb.min_x * sx, -vb.min_y * sy)
        }
        PreserveAspectRatio::Meet { align_x, align_y }
        | PreserveAspectRatio::Slice { align_x, align_y } => {
            let sx = viewport_w / vb.width;
            let sy = viewport_h / vb.height;
            let scale = if matches!(preserve_aspect_ratio, PreserveAspectRatio::Slice { .. }) {
                sx.max(sy)
            } else {
                sx.min(sy)
            };
            let content_w = vb.width * scale;
            let content_h = vb.height * scale;
            let extra_x = viewport_w - content_w;
            let extra_y = viewport_h - content_h;
            let align_dx = match align_x {
                AlignX::Min => 0.0,
                AlignX::Mid => extra_x / 2.0,
                AlignX::Max => extra_x,
            };
            let align_dy = match align_y {
                AlignY::Min => 0.0,
                AlignY::Mid => extra_y / 2.0,
                AlignY::Max => extra_y,
            };
            Transform::from_row(
                scale,
                0.0,
                0.0,
                scale,
                align_dx - vb.min_x * scale,
                align_dy - vb.min_y * scale,
            )
        }
    }
}

#[derive(Clone, Copy)]
enum LengthAxis {
    X,
    Y,
    Normalized,
}

const SVG_GEOMETRY_PROPERTIES: [&str; 10] = ["x", "y", "width", "height", "cx", "cy", "r", "rx", "ry", "d"];

/// A `<path>`'s path data: the CSS `d` property (SVG 2 §9.3.1,
/// `path("…")`, from SVG sheets and `style`) over the `d` attribute.
/// `d: none` has no path.
fn path_data<'s>(node: &'s SvgNode, state: &'s PaintState) -> Option<&'s str> {
    if let Some(value) = css_geometry(node, "d", state) {
        let inner = value.strip_prefix("path(")?.strip_suffix(')')?.trim();
        return inner.strip_prefix('"').and_then(|inner| inner.strip_suffix('"'))
            .or_else(|| inner.strip_prefix('\'').and_then(|inner| inner.strip_suffix('\'')));
    }
    node.attr("d").or_else(|| node.attr("D"))
}

fn attr_length(node: &SvgNode, name: &str, axis: LengthAxis, state: &PaintState) -> Option<f32> {
    if let Some(value) = css_geometry(node, name, state) {
        return resolve_svg_length(value, axis, state);
    }
    let value = node.attr_ascii_case_insensitive(name)?;
    if matches!(name, "x" | "y" | "width" | "height" | "r" | "cx" | "cy" | "rx" | "ry")
        && unitless_var_geometry(value, state) { return None; }
    resolve_svg_length(value, axis, state)
}

/// A geometry attribute holding `var()` is a CSS value of its geometry
/// property (SVG 2 §geometry properties), whose grammar is
/// `<length-percentage>`: after substitution a non-zero bare number is
/// invalid, except under the quirks-mode unitless length rule (quirks §3.3;
/// WPT svg/styling `css-var-on-length-attributes-02/04`, `-quirk`).
/// Without `var()` the attribute keeps SVG's unitless user units.
fn unitless_var_geometry(value: &str, state: &PaintState) -> bool {
    super::geometry::unitless_svg_var_coordinate(value, &state.custom_props, state.quirks)
}

/// SVG 2 §geometry properties: CSS `x`/`y`/`width`/`height`/`r`/`cx`/`cy`/
/// `rx`/`ry` override the attributes of the elements they apply to.
fn css_geometry<'s>(node: &SvgNode, name: &str, state: &'s PaintState) -> Option<&'s str> {
    if state.geometry.is_empty() || state.geometry_owner != node as *const SvgNode as usize { return None; }
    let applies = match node.kind {
        SvgElementKind::Rect => matches!(name, "x" | "y" | "width" | "height" | "rx" | "ry"),
        SvgElementKind::Circle => matches!(name, "cx" | "cy" | "r"),
        SvgElementKind::Ellipse => matches!(name, "cx" | "cy" | "rx" | "ry"),
        SvgElementKind::Image | SvgElementKind::ForeignObject => matches!(name, "x" | "y" | "width" | "height"),
        SvgElementKind::Use => matches!(name, "x" | "y"),
        SvgElementKind::Path => name == "d",
        _ => false,
    };
    if !applies { return None; }
    state.geometry.iter().rev().find(|(property, _)| *property == name).map(|(_, value)| value.as_str())
}

fn marker_ref_length(
    marker: &SvgNode,
    name: &str,
    axis: LengthAxis,
    origin: f32,
    marker_size: f32,
    state: &PaintState,
) -> Option<f32> {
    let value = marker.attr_ascii_case_insensitive(name)?.trim();
    match value {
        "left" | "top" => Some(origin),
        "center" => Some(origin + marker_size / 2.0),
        "right" | "bottom" => Some(origin + marker_size),
        percent if percent.ends_with('%') => number(percent).map(|v| origin + v / 100.0 * marker_size),
        _ => resolve_svg_length(value, axis, state),
    }
}

fn resolve_svg_length(value: &str, axis: LengthAxis, state: &PaintState) -> Option<f32> {
    resolve_svg_length_with_basis(value, length_reference(axis, state), state)
}

fn resolve_svg_length_with_basis(value: &str, basis: f32, state: &PaintState) -> Option<f32> {
    // Viewport units: the page's initial containing block for inline SVG
    // (css-values-4 §6.1.2), the SVG viewport for an SVG image.
    let viewport = state.page_viewport.unwrap_or((state.viewport_width, state.viewport_height));
    super::geometry::resolve_svg_user_length(value, &state.custom_props,
        state.font_size, state.root_font_size, basis, viewport, || svg_font_metrics(state))
}

fn length_reference(axis: LengthAxis, state: &PaintState) -> f32 {
    viewport_axis_length(axis, state).max(1.0)
}

fn viewport_axis_length(axis: LengthAxis, state: &PaintState) -> f32 {
    match axis {
        LengthAxis::X => state.viewport_width,
        LengthAxis::Y => state.viewport_height,
        LengthAxis::Normalized => ((state.viewport_width.powi(2) + state.viewport_height.powi(2)) / 2.0).sqrt(),
    }
}

fn rect_path(node: &SvgNode, state: &PaintState) -> Option<Path> {
    let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
    let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
    let w = attr_length(node, "width", LengthAxis::X, state)?;
    let h = attr_length(node, "height", LengthAxis::Y, state)?;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let mut b = PathBuilder::new();
    // A negative radius is invalid and computes to `auto`, which mirrors
    // the other radius (SVG 2 §10.2; WPT svg/geometry `rect-007`).
    let mut rx = shape_radius(node, "rx", LengthAxis::X, state);
    let mut ry = shape_radius(node, "ry", LengthAxis::Y, state);
    if rx.is_none() {
        rx = ry;
    }
    if ry.is_none() {
        ry = rx;
    }
    let rx = rx.unwrap_or(0.0).min(w / 2.0);
    let ry = ry.unwrap_or(0.0).min(h / 2.0);
    if rx == 0.0 || ry == 0.0 {
        b.push_rect(tiny_skia::Rect::from_xywh(x, y, w, h)?);
    } else {
        rounded_rect_path(&mut b, x, y, w, h, rx, ry);
    }
    b.finish()
}

fn rounded_rect_path(b: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) {
    const K: f32 = 0.552_284_8;
    let right = x + w;
    let bottom = y + h;
    b.move_to(x + rx, y);
    b.line_to(right - rx, y);
    b.cubic_to(
        right - rx + rx * K,
        y,
        right,
        y + ry - ry * K,
        right,
        y + ry,
    );
    b.line_to(right, bottom - ry);
    b.cubic_to(
        right,
        bottom - ry + ry * K,
        right - rx + rx * K,
        bottom,
        right - rx,
        bottom,
    );
    b.line_to(x + rx, bottom);
    b.cubic_to(
        x + rx - rx * K,
        bottom,
        x,
        bottom - ry + ry * K,
        x,
        bottom - ry,
    );
    b.line_to(x, y + ry);
    b.cubic_to(x, y + ry - ry * K, x + rx - rx * K, y, x + rx, y);
    b.close();
}

fn circle_path(node: &SvgNode, state: &PaintState) -> Option<Path> {
    let cx = attr_length(node, "cx", LengthAxis::X, state).unwrap_or(0.0);
    let cy = attr_length(node, "cy", LengthAxis::Y, state).unwrap_or(0.0);
    let r = attr_length(node, "r", LengthAxis::Normalized, state)?;
    // SVG 2 §CircleElement: a zero (or negative) radius disables rendering.
    if !(r > 0.0) { return None; }
    oval_path(cx, cy, r, r)
}

/// An ellipse's path, flattened to quads as finely as one of radius at
/// least [`OVAL_FLATTEN_RADIUS`]. tiny-skia turns each conic quarter into
/// quads against an absolute 0.25-unit tolerance, so a small user-unit
/// oval drawn at a large scale (a `clipPathUnits="objectBoundingBox"`
/// circle of radius 0.25 on a 200px box) kept one quad per quarter and
/// bulged by about a pixel (WPT css-masking `clip-path-shape-circle-001`).
fn oval_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    let k = (OVAL_FLATTEN_RADIUS / rx.min(ry)).max(1.0);
    if !k.is_finite() { return None; }
    let mut b = PathBuilder::new();
    b.push_oval(tiny_skia::Rect::from_xywh((cx - rx) * k, (cy - ry) * k, rx * 2.0 * k, ry * 2.0 * k)?);
    let path = b.finish()?;
    if k == 1.0 { Some(path) } else { path.transform(Transform::from_scale(1.0 / k, 1.0 / k)) }
}

const OVAL_FLATTEN_RADIUS: f32 = 64.0;

fn ellipse_path(node: &SvgNode, state: &PaintState) -> Option<Path> {
    let cx = attr_length(node, "cx", LengthAxis::X, state).unwrap_or(0.0);
    let cy = attr_length(node, "cy", LengthAxis::Y, state).unwrap_or(0.0);
    // SVG 2 §10.4: `rx`/`ry` default to `auto` (as does any value that
    // does not parse); an `auto` radius takes the other's absolute
    // length, and both `auto` disables rendering.
    let (rx, ry) = match (
        shape_radius(node, "rx", LengthAxis::X, state),
        shape_radius(node, "ry", LengthAxis::Y, state),
    ) {
        (Some(rx), Some(ry)) => (rx, ry),
        (Some(rx), None) => (rx, rx),
        (None, Some(ry)) => (ry, ry),
        (None, None) => return None,
    };
    if !(rx > 0.0 && ry > 0.0) { return None; }
    oval_path(cx, cy, rx, ry)
}

/// A `<rect>` or `<ellipse>` `rx`/`ry`, `None` for `auto`: a negative
/// attribute value is invalid and so computes to `auto` (SVG 2 §10.2,
/// §10.4; WPT svg/geometry `ellipse-005`, `rect-007`); a negative `calc()`
/// clamps to zero.
fn shape_radius(node: &SvgNode, name: &str, axis: LengthAxis, state: &PaintState) -> Option<f32> {
    if let Some(value) = css_geometry(node, name, state) {
        return resolve_svg_length(value, axis, state).map(|radius| radius.max(0.0));
    }
    let raw = node.attr_ascii_case_insensitive(name)?;
    if !crate::css::apply::contains_var_function(raw) {
        crate::css::svg_stroke::parse_distance(raw.trim(), true)?;
    } else if unitless_var_geometry(raw, state) {
        return None;
    }
    resolve_svg_length(raw, axis, state).map(|radius| radius.max(0.0))
}

fn line_path(node: &SvgNode, state: &PaintState) -> Option<Path> {
    let mut b = PathBuilder::new();
    b.move_to(
        attr_length(node, "x1", LengthAxis::X, state).unwrap_or(0.0),
        attr_length(node, "y1", LengthAxis::Y, state).unwrap_or(0.0),
    );
    b.line_to(
        attr_length(node, "x2", LengthAxis::X, state).unwrap_or(0.0),
        attr_length(node, "y2", LengthAxis::Y, state).unwrap_or(0.0),
    );
    b.finish()
}

fn points_list(node: &SvgNode, _state: &PaintState) -> Vec<(f32, f32)> {
    let Some(raw) = node.attr("points") else {
        return Vec::new();
    };
    let values = number_list(raw);
    values
        .chunks_exact(2)
        .map(|pair| (pair[0], pair[1]))
        .collect()
}

fn points_path_from_pairs(points: &[(f32, f32)], close: bool) -> Option<Path> {
    if points.len() < 2 {
        return None;
    }
    let mut b = PathBuilder::new();
    b.move_to(points[0].0, points[0].1);
    for (x, y) in &points[1..] {
        b.line_to(*x, *y);
    }
    if close {
        b.close();
    }
    b.finish()
}

#[cfg(test)]
#[path = "../tests/test_svg_typed_solid_paint.rs"]
mod typed_solid_paint_tests;

#[cfg(test)]
mod tests {
    /// SVG 2 §13.4.1 `linearRGB`: the midpoint of black to white is linear
    /// 0.5, sRGB-encoded ~188 (not 128); the native tree and the XHTML
    /// prefix of foreignObject content (svg r17 B5, B14).
    #[test]
    fn linear_rgb_stops_and_xhtml_prefixed_foreign_content() {
        let black = tiny_skia::Color::from_rgba(0.0, 0.0, 0.0, 1.0).unwrap();
        let white = tiny_skia::Color::from_rgba(1.0, 1.0, 1.0, 1.0).unwrap();
        let stops = linear_rgb_gradient_stops(&[(0.0, black), (1.0, white)]);
        assert_eq!(stops.len(), 17);
        let (offset, mid) = stops[8];
        assert!((offset - 0.5).abs() < 1e-6);
        assert!((mid.red() * 255.0 - 188.0).abs() < 1.5, "{}", mid.red() * 255.0);
        let doc = crate::svg::parse_svg_document(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:h="http://www.w3.org/1999/xhtml"><foreignObject width="10" height="10"><h:div style="color:red"/></foreignObject></svg>"#).unwrap();
        let root = &doc.root;
        let markup = foreign_object_html_fragment_in(&root.children[0], &xhtml_prefixes(&[root]));
        assert!(markup.starts_with("<div style=") && markup.ends_with("</div>"), "{markup}");
    }

    fn svg_kerning_width(fonts: &mut cosmic_text::FontSystem, state: &PaintState, scale: f32) -> f32 {
        let mut cache = GlyphRasterCache::new();
        let mut pixels = Pixmap::new(1, 1).unwrap();
        let mut canvas = SvgTextCanvas::new(&mut pixels, fonts, &mut cache, state);
        let shape = canvas.shape("AVAVAV ToToTo", scale);
        let width = shape.buffer.layout_runs().next().unwrap().line_w / scale;
        width
    }

    #[test]
    fn svg_font_kerning_advances_match_shared_compiler_and_explicit_precedence() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut state = synthesis_state(cosmic_text::Weight::NORMAL,
            cosmic_text::Style::Normal, FontSynthesis::default());
        state.font_size = 40.0;
        for scale in [1.0, 2.0] {
            apply_paint_attr(&mut state, "font-feature-settings", "normal");
            apply_paint_attr(&mut state, "font-kerning", "auto");
            let automatic = svg_kerning_width(&mut fonts, &state, scale);
            apply_paint_attr(&mut state, "font-kerning", "normal");
            let normal = svg_kerning_width(&mut fonts, &state, scale);
            apply_paint_attr(&mut state, "font-kerning", "none");
            let none = svg_kerning_width(&mut fonts, &state, scale);
            assert!(none > normal + 1.0, "Roboto fixture must have measurable kerning: {normal} vs {none}");
            assert_eq!(automatic, normal);
            assert!(state.font_features.as_ref().unwrap().features.iter()
                .any(|feature| feature.tag.as_bytes() == b"kern" && feature.value == 0));
            apply_paint_attr(&mut state, "font-feature-settings", "'kern' 1, 'vkrn' 1");
            assert_eq!(svg_kerning_width(&mut fonts, &state, scale), normal,
                "explicit low-level features override kerning none");
            apply_paint_attr(&mut state, "font-feature-settings", "normal");
            assert_eq!(svg_kerning_width(&mut fonts, &state, scale), none);
            apply_paint_attr(&mut state, "font-kerning", "normal");
            apply_paint_attr(&mut state, "font-feature-settings", "'kern' off, 'vkrn' off");
            assert_eq!(svg_kerning_width(&mut fonts, &state, scale), none);
        }
    }

    #[test]
    fn svg_first_letter_with_identical_paint_keeps_kerning_pixels_and_advance() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let mut state = synthesis_state(cosmic_text::Weight::NORMAL,
            cosmic_text::Style::Normal, FontSynthesis::default());
        state.text_align = TextAlign::Center;
        apply_paint_attr(&mut state, "font-kerning", "normal");
        let mut plain = Pixmap::new(220, 100).unwrap();
        let mut actual = plain.clone();
        let mut letter = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut letter, "fill", "black");
        let expected_width = paint_text_onto(&mut plain, &state, Transform::identity(), "AVAV",
            110.25, 40.0, None, "spacing", &mut fonts, &mut cache);
        let actual_width = paint_run_with_pseudo_span(&mut actual, &state, Transform::identity(), "AVAV",
            110.25, 40.0, 0..1, RunPseudo::FirstLetter(Arc::new(letter.clone())), false, None,
            &mut fonts, &mut cache);
        assert_eq!(actual_width, expected_width);
        assert!(actual.data() == plain.data(), "identical pseudo paint keeps the complete glyph coverage");
        crate::css::apply_property(&mut letter, "fill", "red");
        actual.fill(tiny_skia::Color::TRANSPARENT);
        paint_run_with_pseudo_span(&mut actual, &state, Transform::identity(), "AVAV", 110.25, 40.0,
            0..1, RunPseudo::FirstLetter(Arc::new(letter)), false, None, &mut fonts, &mut cache);
        assert!(actual.pixels().iter().any(|pixel| pixel.red() > 0), "different pseudo paint still paints");
    }

    #[test]
    fn svg_first_letter_with_inherited_paint_server_keeps_coverage() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let mut state = synthesis_state(cosmic_text::Weight::NORMAL,
            cosmic_text::Style::Normal, FontSynthesis::default());
        state.text_align = TextAlign::Center;
        let server = PaintSource::Url("inherited".into(), Some(Color::rgb(0, 0, 255)), 0.75);
        state.fill = Some(server.clone());
        let _pass = enter_text_paint_pass(TextPaintPass::Coverage(PaintOp::Fill, server));
        let mut plain = Pixmap::new(220, 100).unwrap();
        let mut actual = plain.clone();
        let style = crate::types::ComputedStyle::default();
        paint_text_onto(&mut plain, &state, Transform::identity(), "AVAV", 110.25, 40.0,
            None, "spacing", &mut fonts, &mut cache);
        paint_run_with_pseudo_span(&mut actual, &state, Transform::identity(), "AVAV", 110.25,
            40.0, 0..1, RunPseudo::FirstLetter(Arc::new(style)), false, None, &mut fonts, &mut cache);
        assert!(plain.pixels().iter().any(|pixel| pixel.alpha() > 0), "pattern coverage is visible");
        assert!(actual.data() == plain.data(), "inherited paint server keeps the same glyph coverage");
    }

    #[test]
    fn svg_font_kerning_inheritance_checked_values_and_feature_settings_are_lossless() {
        let doc = parse_svg_document("<svg style='font-kerning:none;font-feature-settings:\"liga\" 0'><g><text>AV</text><text style='font-kerning:inherit'>AV</text><text style='font-kerning:unset'>AV</text><text style='font-kerning:initial'>AV</text></g></svg>").unwrap();
        let root = state_for_node(&doc.root, PaintState::default(), &[], &[], None);
        let group = state_for_node(&doc.root.children[0], root.clone(), &[], &[&doc.root], None);
        assert!(Arc::ptr_eq(root.font_features.as_ref().unwrap(), group.font_features.as_ref().unwrap()));
        for (index, node) in doc.root.children[0].children.iter().enumerate() {
            let mut state = state_for_node(node, group.clone(), &[],
                &[&doc.root, &doc.root.children[0]], None);
            let expected = if index == 3 { webcanvas::canvas::FontKerning::Auto }
                else { webcanvas::canvas::FontKerning::None };
            assert_eq!(state.font_kerning, expected);
            assert!(state.font_features.as_ref().unwrap().features.iter().any(|feature|
                feature.tag.as_bytes() == b"liga" && feature.value == 0));
            let features = state.font_features.clone();
            apply_paint_attr(&mut state, "font-kerning", "normal garbage");
            apply_paint_attr(&mut state, "font-feature-settings", "'kern' -1");
            assert_eq!(state.font_kerning, expected);
            assert_eq!(state.font_features, features);
            apply_paint_attr(&mut state, "font-feature-settings", "initial");
            assert!(state.font_explicit_features.is_none());
            apply_paint_attr(&mut state, "font-feature-settings", "inherit");
            assert_eq!(state.font_explicit_features, group.font_explicit_features);
        }
    }

    #[test]
    fn svg_font_kerning_request_features_override_css_face_defaults() {
        std::thread::spawn(|| {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let id = fonts.db().faces().next().unwrap().id;
            crate::fonts::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
                family: "Rune Cache Fixture".into(),
                feature_settings: Some("'kern' 0, 'vkrn' 0".into()), ..Default::default() });
            let mut state = synthesis_state(cosmic_text::Weight::NORMAL,
                cosmic_text::Style::Normal, FontSynthesis::default());
            state.font_size = 40.0;
            let face_default = svg_kerning_width(&mut fonts, &state, 1.0);
            apply_paint_attr(&mut state, "font-kerning", "normal");
            let requested = svg_kerning_width(&mut fonts, &state, 1.0);
            assert!(face_default > requested + 1.0);
            apply_paint_attr(&mut state, "font-kerning", "none");
            assert_eq!(svg_kerning_width(&mut fonts, &state, 1.0), face_default);
            apply_paint_attr(&mut state, "font-feature-settings", "'kern' 1, 'vkrn' 1");
            assert_eq!(svg_kerning_width(&mut fonts, &state, 1.0), requested);
        }).join().unwrap();
    }

    #[test]
    fn svg_font_kerning_projected_state_uses_shared_computed_features_once() {
        let mut renderer = crate::Renderer::new();
        let document = renderer.load_html_vp("<style>#host{font-kerning:none;font-variant-ligatures:none;font-feature-settings:'kern' 1,'vkrn' 0}</style><div id=host><svg id=svg width=160 height=80><text style='font-kerning:normal'>AV</text></svg></div>", 320.0, 160.0);
        let dom = document.get_box_by_id(document.get_element_by_id("svg").unwrap()).unwrap();
        let svg = dom.svg_document.as_deref().unwrap();
        let root = state_for_node(&svg.root, PaintState::default(), &[], &[], Some(dom));
        assert_eq!(root.font_kerning, dom.style.font.font_kerning);
        assert_eq!(root.font_features, dom.style.shaping_font_features());
        let child_dom = svg_dom_child(dom, 0).unwrap();
        let child = state_for_node(&svg.root.children[0], root, &[], &[&svg.root], Some(child_dom));
        assert_eq!(child.font_kerning, webcanvas::canvas::FontKerning::Normal);
        assert_eq!(child.font_features, child_dom.style.shaping_font_features());
        for (tag, value) in [(b"kern", 1), (b"vkrn", 0), (b"liga", 0)] {
            assert!(child.font_features.as_ref().unwrap().features.iter().any(|feature|
                feature.tag.as_bytes() == tag && feature.value == value));
        }
    }

    fn synthesis_state(weight: cosmic_text::Weight, style: cosmic_text::Style,
        synthesis: FontSynthesis) -> PaintState<'static> {
        PaintState { font_family: "Rune Cache Fixture".into(), font_size: 32.0,
            font_request: crate::fonts::FontRequest { weight, style, synthesis,
                axes: Default::default() },
            ..Default::default() }
    }

    #[test]
    fn svg_text_stroke_uses_dash_geometry_caps_and_signed_offsets() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let mut state = synthesis_state(cosmic_text::Weight::NORMAL,
            cosmic_text::Style::Normal, FontSynthesis::default());
        state.stroke_width = 3.0;
        let render = |state: &PaintState, fonts: &mut cosmic_text::FontSystem,
            cache: &mut GlyphRasterCache| synthesis_pixels(fonts, cache, state,
                Transform::identity(), true).0;
        let solid = render(&state, &mut fonts, &mut cache);
        apply_paint_attr(&mut state, "stroke-dasharray", "3 5");
        let dashed = render(&state, &mut fonts, &mut cache);
        assert_ne!(solid, dashed);
        apply_paint_attr(&mut state, "stroke-dashoffset", "-3");
        let negative = render(&state, &mut fonts, &mut cache);
        apply_paint_attr(&mut state, "stroke-dashoffset", "5");
        assert_eq!(negative, render(&state, &mut fonts, &mut cache));
        apply_paint_attr(&mut state, "stroke-dasharray", "0 0 0");
        assert_eq!(solid, render(&state, &mut fonts, &mut cache));
        apply_paint_attr(&mut state, "stroke-dasharray", "0 5");
        apply_paint_attr(&mut state, "stroke-linecap", "round");
        let dotted = render(&state, &mut fonts, &mut cache);
        assert_ne!(dotted, solid);
        let mut pixels = Pixmap::new(160, 80).unwrap();
        apply_paint_attr(&mut state, "stroke-linecap", "butt");
        let mut canvas = SvgTextCanvas::new(&mut pixels, &mut fonts, &mut cache, &state);
        canvas.stroke_text("HH", 12.0, 48.0);
        drop(canvas);
        assert!(pixels.pixels().iter().all(|p| p.alpha() == 0));
    }

    fn synthesis_pixels(fonts: &mut cosmic_text::FontSystem, cache: &mut GlyphRasterCache,
        state: &PaintState, transform: Transform, stroke: bool)
        -> (Vec<u8>, Vec<GlyphRasterOptions>, f32) {
        cache.bind_font_resources(webcanvas::fonts::font_resource_signature(fonts));
        let mut pixels = Pixmap::new(160, 80).unwrap();
        let mut canvas = SvgTextCanvas::new(&mut pixels, fonts, cache, state);
        let advance = canvas.measure_text("HH").width;
        canvas.set_transform(Matrix::from_tiny_skia(transform));
        if stroke { canvas.stroke_text("HH", 12.0, 48.0); }
        else { canvas.fill_text("HH", 12.0, 48.0); }
        let options = canvas.shapes.values().flat_map(|shape| shape.options.values().copied())
            .collect::<Vec<_>>();
        drop(canvas);
        assert!(pixels.data().chunks_exact(4).any(|pixel| pixel[3] != 0));
        (pixels.data().to_vec(), options, advance)
    }

    #[test]
    fn svg_synthesis_normal_bold_auto_none_bitmap_and_plain_canvas_baseline() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let auto = FontSynthesis::default();
        let none = FontSynthesis { weight: false, style: webcanvas::fonts::FontSynthesisStyle::None,
            ..auto };
        let plain = synthesis_state(cosmic_text::Weight::NORMAL, cosmic_text::Style::Normal, auto);
        for (transform, stroke) in [(Transform::identity(), false),
            (Transform::from_rotate(8.0), false), (Transform::identity(), true)] {
            let actual = synthesis_pixels(&mut fonts, &mut cache, &plain, transform, stroke).0;
            let mut expected = Pixmap::new(160, 80).unwrap();
            let mut legacy = cosmic_text::SwashCache::new();
            let mut canvas = TinySkiaCanvas::with_text(&mut expected, &mut fonts, &mut legacy);
            canvas.set_font(&Font { family: "Rune Cache Fixture".into(), size: plain.font_size,
                weight: FontWeight::Normal, style: FontStyle::Normal });
            canvas.set_transform(Matrix::from_tiny_skia(transform));
            // The fixture's `H` is a solid block on the baseline, so the
            // painted bitmap must end on row 47 for a baseline at 48.
            // webcanvas's bitmap blit truncates both the line top and this
            // face's fractional `line_y`, which puts its baseline a pixel
            // high; the SVG painter lands it on 48 (`blit_line_top`). The
            // outline paths (rotated, stroked) place it exactly in both.
            // That is a real canvas `fillText` bug (webcanvas
            // `canvas/text.rs blit_with_images`, htmlgaps.md "Canvas
            // `fillText` bitmap glyphs draw 1px high"): when webcanvas lands
            // its baseline on `y`, draw this reference at 48 again.
            let bitmap = !stroke && transform.is_identity();
            if bitmap {
                let last_row = (0..80).rev().find(|y| (0..160).any(|x| actual[(y * 160 + x) * 4 + 3] != 0));
                assert_eq!(last_row, Some(47), "bitmap `HH` ink ends on the row above its baseline");
            }
            let y = if bitmap { 49.0 } else { 48.0 };
            if stroke { canvas.stroke_text("HH", 12.0, y); }
            else { canvas.fill_text("HH", 12.0, y); }
            drop(canvas);
            assert_eq!(actual, expected.data(), "plain legacy baseline stroke={stroke}, transform={transform:?}");
        }
        let normal = synthesis_pixels(&mut fonts, &mut cache, &plain, Transform::identity(), false);
        let bold = synthesis_pixels(&mut fonts, &mut cache,
            &synthesis_state(cosmic_text::Weight::BOLD, cosmic_text::Style::Normal, auto), Transform::identity(), false);
        let denied = synthesis_pixels(&mut fonts, &mut cache,
            &synthesis_state(cosmic_text::Weight::BOLD, cosmic_text::Style::Normal, none), Transform::identity(), false);
        assert_eq!(normal.0, denied.0);
        assert_eq!(normal.2, bold.2);
        assert_eq!(normal.2, denied.2);
        let ink = |pixels: &[u8]| pixels.chunks_exact(4).map(|pixel| u64::from(pixel[3])).sum::<u64>();
        assert!(ink(&bold.0) > ink(&normal.0));
        assert!(bold.1.iter().all(|options| options.synthetic_bold && !options.synthetic_italic));
        assert!(denied.1.iter().all(|options| *options == Default::default()));
    }

    #[test]
    fn svg_synthesis_style_auto_none_and_oblique_only_bitmap_and_outlines() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let auto = FontSynthesis { weight: false, ..Default::default() };
        let none = FontSynthesis { style: webcanvas::fonts::FontSynthesisStyle::None, ..auto };
        let oblique_only = FontSynthesis { style: webcanvas::fonts::FontSynthesisStyle::ObliqueOnly, ..auto };
        for (transform, stroke) in [(Transform::identity(), false),
            (Transform::from_rotate(8.0), false), (Transform::identity(), true)] {
            let plain = synthesis_pixels(&mut fonts, &mut cache,
                &synthesis_state(cosmic_text::Weight::NORMAL, cosmic_text::Style::Normal, auto), transform, stroke).0;
            for style in [cosmic_text::Style::Italic, cosmic_text::Style::Oblique] {
                let permitted = synthesis_pixels(&mut fonts, &mut cache,
                    &synthesis_state(cosmic_text::Weight::NORMAL, style, auto), transform, stroke);
                let denied = synthesis_pixels(&mut fonts, &mut cache,
                    &synthesis_state(cosmic_text::Weight::NORMAL, style, none), transform, stroke);
                let selective = synthesis_pixels(&mut fonts, &mut cache,
                    &synthesis_state(cosmic_text::Weight::NORMAL, style, oblique_only), transform, stroke);
                assert_eq!(plain, denied.0);
                assert_ne!(plain, permitted.0);
                assert!(permitted.1.iter().all(|options| options.synthetic_italic && !options.synthetic_bold));
                if style == cosmic_text::Style::Oblique { assert_eq!(selective.0, permitted.0); }
                else { assert_eq!(selective.0, plain); }
            }
        }
    }

    #[test]
    fn svg_synthesis_css_declared_bold_does_not_fake_bold_raw_regular_file() {
        std::thread::spawn(|| {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let id = fonts.db().faces().next().unwrap().id;
            assert_eq!(fonts.db().face(id).unwrap().weight, cosmic_text::Weight::NORMAL);
            let mut cache = GlyphRasterCache::new();
            let modes = [(Transform::identity(), false),
                (Transform::from_rotate(8.0), false), (Transform::identity(), true)];
            let references: Vec<_> = modes.iter().map(|&(transform, stroke)|
                synthesis_pixels(&mut fonts, &mut cache,
                    &synthesis_state(cosmic_text::Weight::NORMAL, cosmic_text::Style::Normal, FontSynthesis::default()),
                    transform, stroke).0).collect();
            crate::fonts::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
                family: "Rune Cache Fixture".into(), weight: Some("700".into()), ..Default::default() });
            for ((transform, stroke), reference) in modes.into_iter().zip(references) {
                let actual = synthesis_pixels(&mut fonts, &mut cache,
                    &synthesis_state(cosmic_text::Weight::BOLD, cosmic_text::Style::Normal, FontSynthesis::default()),
                    transform, stroke);
                assert_eq!(reference, actual.0);
                assert!(actual.1.iter().all(|options| !options.synthetic_bold));
            }
        }).join().unwrap();
    }

    #[test]
    fn svg_synthesis_cache_alternation_keeps_bitmap_and_outline_policies_independent() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let auto = FontSynthesis::default();
        let none = FontSynthesis { weight: false, style: webcanvas::fonts::FontSynthesisStyle::None, ..auto };
        for (transform, stroke) in [(Transform::identity(), false),
            (Transform::from_rotate(8.0), false), (Transform::identity(), true)] {
            let on = synthesis_state(cosmic_text::Weight::BOLD, cosmic_text::Style::Oblique, auto);
            let off = synthesis_state(cosmic_text::Weight::BOLD, cosmic_text::Style::Oblique, none);
            let first = synthesis_pixels(&mut fonts, &mut cache, &on, transform, stroke);
            let disabled = synthesis_pixels(&mut fonts, &mut cache, &off, transform, stroke);
            assert_ne!(first.0, disabled.0);
            let counts = (cache.image_count(), cache.outline_count());
            let restored = synthesis_pixels(&mut fonts, &mut cache, &on, transform, stroke);
            let denied_again = synthesis_pixels(&mut fonts, &mut cache, &off, transform, stroke);
            assert_eq!(first.0, restored.0);
            assert_eq!(disabled.0, denied_again.0);
            assert_eq!(counts, (cache.image_count(), cache.outline_count()));
        }
        assert!(cache.image_count() > 0 && cache.outline_count() > 0);
    }

    #[test]
    fn svg_synthesis_inherited_none_and_override_cover_positioned_textpath_and_stroke() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let render = |fonts: &mut cosmic_text::FontSystem, body: &str, weight, policy: &str| {
            let doc = parse_svg_document(&format!(
                "<svg width='160' height='80' font-family='Rune Cache Fixture' font-size='32' font-weight='{weight}'><defs><path id='p' d='M12 48 L148 48'/></defs><g style='font-synthesis:{policy}'>{body}</g></svg>"
            )).unwrap();
            rasterize_svg_document_to_rgba_with_fonts(&doc, 160, 80, (160.0, 80.0), Color::BLACK,
                Some(Color::BLACK), None, &crate::types::var_map::VarMap::new(), None, None, Some(fonts), None).unwrap()
        };
        for body in ["<text x='12 40' y='48' style='font-synthesis:inherit'>HH</text>",
            "<text><textPath href='#p'>HH</textPath></text>",
            "<text x='12' y='48' fill='none' stroke='black'>HH</text>",
            "<text x='12' y='48' transform='rotate(8)' style='font-synthesis:unset'>HH</text>"] {
            let reference = render(&mut fonts, body, 400, "none");
            assert!(has_painted_pixel(&reference));
            assert_eq!(reference, render(&mut fonts, body, 700, "none"), "{body}");
            assert_ne!(reference, render(&mut fonts, body, 700, "auto"), "{body}");
        }
        let body = "<text x='12' y='48'><tspan style='font-synthesis:weight style small-caps position'>HH</tspan></text>";
        assert_eq!(render(&mut fonts, body, 700, "none"), render(&mut fonts, body, 700, "auto"));
    }

    #[test]
    fn svg_lengths_share_checked_math_and_distinct_font_contexts() {
        let state = PaintState { font_size: 30.0, inherited_font_size: 30.0,
            root_font_size: 20.0, viewport_width: 200.0, viewport_height: 100.0,
            ..PaintState::default() };
        for (value, expected) in [("1em", 30.0), ("1rem", 20.0),
            ("calc(1em + 1rem + 10%)", 70.0), ("min(1em, 1rem)", 20.0),
            ("clamp(10px, 20%, 100px)", 40.0), ("10vw", 20.0),
            ("10vh", 10.0), ("-2", -2.0), ("1e1", 10.0)] {
            assert_eq!(resolve_svg_length(value, LengthAxis::X, &state), Some(expected), "{value}");
        }
        assert_eq!(resolve_svg_length("10%", LengthAxis::Y, &state), Some(10.0));
        for invalid in ["1em garbage", "NaN", "Infinity", "auto", "10 20"] {
            assert!(resolve_svg_length(invalid, LengthAxis::X, &state).is_none(), "{invalid}");
        }
        let zero = PaintState { font_size: 0.0, ..state };
        assert_eq!(resolve_svg_length("1em", LengthAxis::X, &zero), Some(0.0));
        assert_eq!(resolve_svg_length("1rem", LengthAxis::X, &zero), Some(20.0));
    }

    #[test]
    fn standalone_svg_root_rem_is_not_changed_by_nested_fonts_or_viewports() {
        let render = |body| rasterize_svg_to_rgba(&format!(
            "<svg width='180' height='100' font-size='20'>{body}</svg>"
        ), 180, 100).unwrap();
        let actual = render("<svg font-size='10' width='180' height='100'><rect x='1em' y='1rem' width='calc(2rem + 1em)' height='1rem' fill='green'/></svg>");
        let reference = render("<rect x='10' y='20' width='50' height='20' fill='green'/>");
        assert!(has_painted_pixel(&reference));
        assert_eq!(actual, reference);
        let document = parse_svg_document("<svg font-size='20'><g font-size='10'><text font-size='2rem'>SVG</text></g></svg>").unwrap();
        let root = state_for_node(&document.root, PaintState::default(), &[], &[], None);
        let group = state_for_node(&document.root.children[0], root, &[], &[&document.root], None);
        let text = state_for_node(&document.root.children[0].children[0], group, &[],
            &[&document.root, &document.root.children[0]], None);
        assert_eq!(text.font_size, 40.0);
        assert_eq!(text.root_font_size, 20.0);
    }

    #[test]
    fn svg_font_size_uses_inherited_basis_and_checked_css_grammar() {
        let mut state = PaintState { font_size: 20.0, inherited_font_size: 20.0,
            viewport_width: 500.0, viewport_height: 300.0, ..PaintState::default() };
        for (value, expected) in [("50%", 10.0), ("2em", 40.0),
            ("calc(50% + 2px)", 12.0), ("min(2em, 30px)", 30.0),
            ("0", 0.0), ("24", 24.0), ("calc(1px - 2px)", 0.0),
            ("inherit", 20.0), ("unset", 20.0), ("initial", 16.0)] {
            apply_paint_attr(&mut state, "font-size", value);
            assert_eq!(state.font_size, expected, "{value}");
        }
        for invalid in ["-3", "-2px", "12px garbage", "NaN", "Infinity"] {
            apply_paint_attr(&mut state, "font-size", invalid);
            assert_eq!(state.font_size, 16.0, "{invalid}");
        }
        state.custom_props.insert("--size".into(), "50%".into());
        apply_paint_attr(&mut state, "font-size", "var(--size)");
        assert_eq!(state.font_size, 10.0);
    }

    #[test]
    fn svg_relative_font_sizes_do_not_compound_losing_declarations() {
        let document = parse_svg_document(
            "<svg font-size='20'><text font-size='50%' style='font-size:200%'>SVG</text></svg>"
        ).unwrap();
        let root = state_for_node(&document.root, PaintState::default(), &[], &[], None);
        let child = state_for_node(&document.root.children[0], root, &[], &[&document.root], None);
        assert_eq!(child.font_size, 40.0);
        let render = |size| rasterize_svg_to_rgba(&format!(
            "<svg width='200' height='60' font-size='20'><text x='4' y='40' font-size='{size}' font-family='monospace'>SVG</text></svg>"
        ), 200, 60).unwrap();
        assert_eq!(render("50%"), render("10"));
        assert_eq!(render("calc(50% + 2px)"), render("12"));
    }

    #[test]
    fn svg_zero_font_size_omits_ink_but_preserves_sized_descendants() {
        for body in ["<text x='4' y='30'>SVG</text>",
            "<text x='4 30 60' y='30'>SVG</text>",
            "<defs><path id='p' d='M4 30H190'/></defs><text><textPath href='#p'>SVG</textPath></text>"] {
            let pixels = rasterize_svg_to_rgba(&format!(
                "<svg width='200' height='60' font-size='0'>{body}</svg>"
            ), 200, 60).unwrap();
            assert!(!has_painted_pixel(&pixels), "{body}");
        }
        let render = |body: &str| rasterize_svg_to_rgba(&format!(
            "<svg width='200' height='60' font-size='0' font-family='monospace'>{body}</svg>"
        ), 200, 60).unwrap();
        let expected = render("<text x='4' y='30' font-size='20'>SVG</text>");
        assert!(has_painted_pixel(&expected));
        assert_eq!(render("<text x='4' y='30'>hidden<tspan font-size='20'>SVG</tspan></text>"), expected);
        let path = "<defs><path id='p' d='M4 30H190'/></defs>";
        let expected = render(&format!("{path}<text font-size='20'><textPath href='#p'>SVG</textPath></text>"));
        assert!(has_painted_pixel(&expected));
        assert_eq!(render(&format!("{path}<text><textPath href='#p'>hidden<tspan font-size='20'>SVG</tspan></textPath></text>")), expected);
    }

    #[test]
    fn text_path_offset_uses_referenced_calibration_and_checked_css_distances() {
        let state = PaintState { font_size: 10.0, ..PaintState::default() };
        for (offset, expected) in [
            ("2", 20.0), ("2px", 20.0), (".2em", 20.0),
            ("20%", 20.0), ("calc(1px + 10%)", 20.0),
            ("min(2px, 30%)", 20.0), ("-2", -20.0), ("150%", 150.0),
            ("2px garbage", 0.0), ("auto", 0.0), ("NaN", 0.0),
        ] {
            let doc = parse_svg_document(&format!(
                "<svg><path pathLength='10'/><textPath startOffset='{offset}' pathLength='1'/></svg>"
            )).unwrap();
            let authored = state_for_node(&doc.root.children[0], state.clone(), &[], &[], None);
            let scale = path_distance_scale(calibrated_path_length(&authored), || 100.0);
            assert!((text_path_start_offset(&doc.root.children[1], &state, 100.0, scale)
                - expected).abs() < 0.001, "{offset}");
        }
        for invalid in ["-10", "10px", "NaN", "Infinity", "10 20"] {
            let doc = parse_svg_document(&format!(
                "<svg><path pathLength='{invalid}'/><textPath startOffset='20'/></svg>"
            )).unwrap();
            let authored = state_for_node(&doc.root.children[0], state.clone(), &[], &[], None);
            let scale = path_distance_scale(calibrated_path_length(&authored), || 100.0);
            assert_eq!(text_path_start_offset(&doc.root.children[1], &state, 100.0, scale),
                20.0, "{invalid}");
        }
        assert_eq!(path_distance_scale(None,
            || panic!("uncalibrated paths must not be remeasured")), 1.0);
    }

    #[test]
    fn text_path_relative_arrays_follow_logical_addressable_characters() {
        let state = PaintState { direction: Direction::RTL, ..PaintState::default() };
        for (name, vertical) in [("dx", false), ("dy", true)] {
            let doc = parse_svg_document(&format!(
                "<svg><textPath><tspan {name}='10 20 30 40'>א<tspan {name}='-2'>בג</tspan>ד</tspan></textPath></svg>"
            )).unwrap();
            let path = &doc.root.children[0];
            let normalized = text_whitespace::Text::new(path, &state, &[], &mut Vec::new(), None);
            let logical = normalized.subtree(path);
            let mut shifts = TextPathRelativeShifts::default();
            shifts.collect(path, &normalized, vertical, 1.0, &mut Vec::new());
            let visual = svg_visual_chars(&logical, Direction::RTL);
            assert_eq!(visual, "דגבא");
            let order = svg_visual_char_offsets(&logical, true, false, true);
            let distances = order.into_iter().map(|at| shifts.at(at).inline).collect::<Vec<_>>();
            assert_eq!(distances, [78.0, 38.0, 8.0, 10.0]);
        }
        let doc = parse_svg_document("<svg><textPath><tspan dx='10 20' style='text-transform:uppercase'> ßX</tspan></textPath></svg>").unwrap();
        let path = &doc.root.children[0];
        let normalized = text_whitespace::Text::new(path, &state, &[], &mut Vec::new(), None);
        assert_eq!(normalized.subtree(path), "SSX");
        let mut shifts = TextPathRelativeShifts::default();
        shifts.collect(path, &normalized, false, 1.0, &mut Vec::new());
        assert_eq!([0, 1, 2].map(|at| shifts.at(at).inline), [10.0, 10.0, 30.0]);
    }

    #[test]
    fn text_path_relative_lists_scale_only_the_inline_axis() {
        let state = PaintState::default();
        let doc = parse_svg_document("<svg><textPath><tspan dx='10 20' dy='2 4'>A<tspan dy='7'>B</tspan></tspan></textPath></svg>").unwrap();
        let path = &doc.root.children[0];
        let normalized = text_whitespace::Text::new(path, &state, &[], &mut Vec::new(), None);
        for (vertical, expected) in [(false, [(20.0, 2.0), (60.0, 9.0)]),
            (true, [(4.0, 10.0), (18.0, 30.0)])]
        {
            let mut shifts = TextPathRelativeShifts::default();
            shifts.collect(path, &normalized, vertical, 2.0, &mut Vec::new());
            assert_eq!([0, 1].map(|at| {
                let shift = shifts.at(at);
                (shift.inline, shift.normal)
            }), expected);
        }
    }

    #[test]
    fn text_path_run_styles_follow_normalized_authored_runs() {
        let document = parse_svg_document(
            "<svg><textPath>A<tspan dx='5' fill='red' style='font-size:30px'>B<tspan fill='none'>C</tspan>D</tspan>E</textPath></svg>"
        ).unwrap();
        let node = &document.root.children[0];
        let state = PaintState::default();
        let normalized = text_whitespace::Text::new(node, &state, &[], &mut Vec::new(), None);
        let mut styles = Vec::new();
        let mut byte = 0;
        text_path_run_styles(node, &normalized, &state, Some(Some(Color::BLACK)), TextPathFontSize::of(&state),
            &mut byte, &mut styles, &mut TextPathFonts::default());
        let size = Some(TextPathFontSize { computed: 30.0, used: 30.0 });
        let red = Some(Some(Color::rgb(255, 0, 0)));
        let clear = Some(None);
        assert_eq!(styles.len(), 3);
        for ((start, end, style), expected) in styles.into_iter().zip([
            (1, 2, red), (2, 3, clear), (3, 4, red),
        ]) {
            assert_eq!((start, end, style.fill), expected);
            assert_eq!(style.size, size);
            assert_eq!(style.font, 0);
            assert!(style.stroke.is_none());
        }
    }

    #[test]
    fn text_path_shaped_buffers_track_the_active_font_size() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let mut pixels = Pixmap::new(1, 1).unwrap();
        let state = synthesis_state(cosmic_text::Weight::NORMAL, cosmic_text::Style::Normal,
            FontSynthesis::default());
        let mut canvas = SvgTextCanvas::new(&mut pixels, &mut fonts, &mut cache, &state);
        let small = canvas.measure_text("H").width;
        canvas.size *= 2.0;
        let large = canvas.measure_text("H").width;
        canvas.size *= 0.5;
        assert!(small > 0.0 && (large - 2.0 * small).abs() < 0.001);
        assert_eq!(canvas.measure_text("H").width, small);
    }

    #[test]
    fn text_path_stroke_uses_source_geometry_and_authored_none() {
        let render = |text: &str| rasterize_svg_to_rgba(&format!(
            "<svg width='150' height='90'><defs><path id='p' d='M0 60H145'/></defs>{text}</svg>"), 150, 90).unwrap();
        let authored = render("<text fill='none' stroke='red' stroke-width='2'><textPath href='#p' startOffset='20'><tspan stroke='green' stroke-width='6' stroke-linejoin='round'>H</tspan></textPath></text>");
        let independent = render("<text fill='none' stroke='green' stroke-width='6' stroke-linejoin='round'><textPath href='#p' startOffset='20'>H</textPath></text>");
        assert!(has_painted_pixel(&authored));
        assert_eq!(authored, independent);
        let omitted = render("<text fill='none' stroke='red' stroke-width='2'><textPath href='#p' startOffset='20'><tspan stroke='none'>H</tspan></textPath></text>");
        assert!(!has_painted_pixel(&omitted));
    }

    #[test]
    fn text_path_font_choices_keep_independent_shape_maps() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut cache = GlyphRasterCache::new();
        let mut pixels = Pixmap::new(1, 1).unwrap();
        let regular = synthesis_state(cosmic_text::Weight::NORMAL, cosmic_text::Style::Normal,
            FontSynthesis::default());
        let bold = synthesis_state(cosmic_text::Weight::BOLD, cosmic_text::Style::Normal,
            FontSynthesis::default());
        let mut canvas = SvgTextCanvas::new(&mut pixels, &mut fonts, &mut cache, &regular);
        let regular_width = canvas.measure_text("H").width;
        let mut choices = TextPathFonts::default();
        assert_eq!(choices.index(&regular, &regular), 0);
        assert!(choices.choices.is_empty());
        let index = choices.index(&bold, &regular);
        assert_eq!(choices.index(&bold, &regular), index);
        choices.select(&mut canvas, index);
        assert!(canvas.shapes.is_empty());
        assert_eq!(canvas.request.weight, cosmic_text::Weight::BOLD);
        assert!(canvas.measure_text("H").width > 0.0);
        choices.select(&mut canvas, 0);
        assert_eq!(canvas.request.weight, cosmic_text::Weight::NORMAL);
        assert_eq!(canvas.shapes.len(), 1);
        assert_eq!(canvas.measure_text("H").width, regular_width);
        choices.select(&mut canvas, index);
        assert_eq!(canvas.shapes.len(), 1);
    }

    #[test]
    fn text_path_calibrated_offsets_match_reference_pixels() {
        let render = |calibration: &str, offset: &str| rasterize_svg_to_rgba(&format!(
            "<svg width='160' height='60'><defs><path id='p' d='M10 40H150' {calibration}/></defs><text font-size='20' fill='black'><textPath href='#p' startOffset='{offset}'>SVG</textPath></text></svg>"
        ), 160, 60).unwrap();
        for (offset, reference) in [("2", "20"), ("2px", "20px"),
            ("20%", "20%"), ("calc(1px + 10%)", "24px"), ("-1", "-10")] {
            let expected = render("", reference);
            assert!(painted_bounds(&expected, 160).is_some(), "{reference}");
            assert_eq!(render("pathLength='14'", offset), expected, "{offset}");
        }
    }

    #[test]
    fn text_path_live_calibration_updates_retained_pixels() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0;background:white}text{font:20px sans-serif;fill:black}</style><svg width='160' height='60'><defs><path id='p' d='M10 40H150' pathLength='14'/></defs><text><textPath href='#p' startOffset='4'>SVG</textPath></text></svg>", 160.0, 60.0);
        let id = doc.get_element_by_id("p").unwrap();
        let mut pixels = Pixmap::new(160, 60).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let calibrated = pixels.data().to_vec();
        doc.set_attribute(id, "pathLength", "140");
        renderer.layout_engine().layout(&mut doc, 160.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_ne!(pixels.data(), calibrated.as_slice());
        let uncalibrated = pixels.data().to_vec();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixels.data(), uncalibrated.as_slice());
        doc.set_attribute(id, "pathLength", "14");
        renderer.layout_engine().layout(&mut doc, 160.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixels.data(), calibrated.as_slice());
    }

    #[test]
    fn svg_css_path_length_cascades_and_calibrates_stroke_hit_testing() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(
            r#"<!doctype html>
            <style>
                #track { path-length: 10px }
                #cleared { path-length: none }
                #invalid { path-length: 50% }
            </style>
            <svg width="120" height="100">
                <g stroke="black" stroke-width="4" stroke-dasharray="3 3">
                    <path id="track" pathLength="100" d="M0 15H100"/>
                    <path id="cleared" pathLength="10" d="M0 40H100"/>
                    <path id="invalid" pathLength="10" d="M0 65H100"/>
                </g>
            </svg>"#, 120.0, 100.0);
        for (name, y, computed, expected_hit) in [
            ("track", 15.0, "10px", true),
            ("cleared", 40.0, "none", false),
            ("invalid", 65.0, "10px", true),
        ] {
            let id = doc.get_element_by_id(name).unwrap();
            assert_eq!(doc.computed_style_property_current(id, "path-length"), computed, "{name}");
            assert_eq!(doc.svg_is_point_in_stroke(id, (16.0, y)), Some(expected_hit), "{name}");
        }
    }

    #[test]
    fn svg_path_length_live_attribute_updates_retained_pixels() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0;background:white}</style><svg width='100' height='100'><path id='p' d='M0 50H100' stroke='black' stroke-width='4' stroke-dasharray='1 2' pathLength='10'/></svg>",100.0,100.0);
        let id = doc.get_element_by_id("p").unwrap();
        let mut pixels = Pixmap::new(100,100).unwrap();
        renderer.render(&mut doc,&mut pixels,1.0);
        assert_eq!(pixels.pixel(5,50).unwrap().red(),0);
        doc.set_attribute(id,"pathLength","100");
        renderer.layout_engine().layout(&mut doc,100.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc,&mut pixels,1.0);
        assert_eq!(pixels.pixel(5,50).unwrap().red(),255);
        doc.set_attribute(id,"pathLength","10");
        renderer.layout_engine().layout(&mut doc,100.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc,&mut pixels,1.0);
        assert_eq!(pixels.pixel(5,50).unwrap().red(),0);
        doc.remove_attribute(id,"pathLength");
        renderer.layout_engine().layout(&mut doc,100.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc,&mut pixels,1.0);
        assert_eq!(pixels.pixel(5,50).unwrap().red(),255);
        renderer.render(&mut doc,&mut pixels,1.0);
        assert_eq!(pixels.pixel(5,50).unwrap().red(),255);
    }

    #[test]
    fn svg_path_length_calibrates_absolute_distances_but_not_percentages() {
        let render = |attrs: &str| rasterize_svg_to_rgba(&format!(
            "<svg width='100' height='100'><path d='M0 50H100' stroke='black' stroke-width='4' {attrs}/></svg>"
        ),100,100).unwrap();
        for (attrs, reference) in [
            ("pathLength='10' stroke-dasharray='1 2' stroke-dashoffset='.5'", "stroke-dasharray='10 20' stroke-dashoffset='5'"),
            ("pathLength='10' stroke-dasharray='10% 20%' stroke-dashoffset='5%'", "stroke-dasharray='10 20' stroke-dashoffset='5'"),
            ("pathLength='10' style='stroke-dasharray:calc(1px + 10%) 2px;stroke-dashoffset:calc(.5px + 5%)'", "stroke-dasharray='20 20' stroke-dashoffset='10'"),
            ("pathLength='10' style='stroke-dasharray:min(1px,20%) max(1px,20%)'", "stroke-dasharray='10 20'"),
            ("pathLength='2e1' stroke-dasharray='2 4' stroke-dashoffset='-1'", "stroke-dasharray='10 20' stroke-dashoffset='-5'"),
        ] {
            assert!(render(attrs) == render(reference), "{attrs}/{reference}");
        }
        for invalid in ["-10", "10px", "10 20", "NaN", "inf", "Infinity"] {
            assert!(render(&format!("pathLength='{invalid}' stroke-dasharray='10 20'"))
                == render("stroke-dasharray='10 20'"), "{invalid}");
        }
    }

    #[test]
    fn svg_path_length_applies_to_basic_shapes_and_composes_with_transforms() {
        for shape in ["rect x='10' y='10' width='80' height='80'", "polygon points='10,10 90,10 90,90 10,90'"] {
            let render = |attrs: &str| rasterize_svg_to_rgba(&format!(
                "<svg width='100' height='100'><{shape} fill='none' stroke='black' stroke-width='4' {attrs}/></svg>"
            ),100,100).unwrap();
            assert!(render("pathLength='32' stroke-dasharray='1 2' stroke-dashoffset='.5'")
                == render("stroke-dasharray='10 20' stroke-dashoffset='5'"), "{shape}");
        }
        for effect in ["", "vector-effect='non-scaling-stroke'"] {
            let render = |attrs: &str| rasterize_svg_to_rgba(&format!(
                "<svg width='100' height='100'><g pathLength='1' transform='scale(2)'><path d='M0 25H50' stroke='black' stroke-width='4' {effect} {attrs}/></g></svg>"
            ),100,100).unwrap();
            assert!(render("pathLength='5' stroke-dasharray='1 2'")
                == render("stroke-dasharray='10 20'"), "{effect}");
        }
    }

    #[test]
    fn svg_dash_live_mutation_updates_retained_pixels() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0;background:white}#p{stroke-dasharray:10px 20%;stroke-dashoffset:5px}</style><svg width='100' height='100'><path id='p' d='M0 50H100' stroke='black' stroke-width='4'/></svg>", 100.0, 100.0);
        let id = doc.get_element_by_id("p").unwrap();
        let mut pixels = Pixmap::new(100,100).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(doc.computed_style_property_current(id, "stroke-dasharray"), "10px, 20%");
        assert_eq!(pixels.pixel(15,50).unwrap().red(), 255);
        doc.set_style_property(id, "stroke-dasharray", "none");
        renderer.layout_engine().layout(&mut doc, 100.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixels.pixel(15,50).unwrap().red(), 0);
        assert_eq!(doc.computed_style_property_current(id, "stroke-dasharray"), "none");
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixels.pixel(15,50).unwrap().red(), 0);
    }

    #[test]
    fn svg_dash_units_odd_lists_and_cascade_match_reference_pixels() {
        let render = |parent: &str, path: &str, css: &str| {
            rasterize_svg_to_rgba(&format!(
                "<svg width='100' height='100'><style>{css}</style><g {parent}><path d='M0 50H100' stroke='black' stroke-width='4' {path}/></g></svg>"
            ), 100, 100).unwrap()
        };
        let reference = render("", "stroke-dasharray='10 20' stroke-dashoffset='5'", "");
        for (parent, path, css) in [
            ("", "stroke-dasharray='10px,20%' stroke-dashoffset='5px'", ""),
            ("", "style='font-size:10px;stroke-dasharray:1em 2em;stroke-dashoffset:.5em'", ""),
            ("stroke-dasharray='10 20' stroke-dashoffset='5'", "", ""),
            ("style='font-size:10px;stroke-dasharray:1em 2em;stroke-dashoffset:.5em'", "style='font-size:20px'", ""),
            ("stroke-dasharray='10 20' stroke-dashoffset='5'", "stroke-dasharray='1 1' style='stroke-dasharray:inherit'", ""),
            ("style='--dash:10px 20%;--offset:5px'", "style='stroke-dasharray:var(--dash);stroke-dashoffset:var(--offset)'", ""),
            ("", "stroke-dasharray='1 1'", "path{stroke-dasharray:10px 20%;stroke-dashoffset:5px}"),
        ] {
            assert!(render(parent, path, css) == reference, "{parent}/{path}/{css}");
        }
        assert!(render("", "stroke-dasharray='10 20 30'", "") ==
            render("", "stroke-dasharray='10 20 30 10 20 30'", ""));
        let solid = render("", "", "");
        for path in ["stroke-dasharray='0 0'", "stroke-dasharray='10 20' style='stroke-dasharray:initial'", "stroke-dasharray='10 20' style='stroke-dasharray:none'"] {
            assert!(render("", path, "") == solid, "{path}");
        }
    }

    #[test]
    fn flood_filter_colors_use_definition_cascade_and_premultiplied_alpha() {
        for (filter_style, flood, css, expected) in [
            ("", "flood-color='red' flood-opacity='.25'", "", [64,0,0,64]),
            ("", "style='flood-color:rgba(255,0,0,.5);flood-opacity:25%'", "", [32,0,0,32]),
            ("", "style='flood-color:transparent'", "", [0,0,0,0]),
            ("", "style='flood-color:red;flood-opacity:calc(50% / 2)'", "", [64,0,0,64]),
            ("", "flood-color='red'", "feFlood{flood-color:blue}", [0,0,255,255]),
            ("", "flood-color='red' style='flood-color:lime'", "feFlood{flood-color:blue}", [0,255,0,255]),
            ("", "style='flood-color:lime'", "feFlood{flood-color:blue!important}", [0,0,255,255]),
            ("color:blue;--ink:lime", "style='flood-color:currentColor;color:red'", "", [255,0,0,255]),
            ("color:blue;--ink:lime", "style='flood-color:var(--ink)'", "", [0,255,0,255]),
            ("color:blue", "flood-color='currentColor'", "", [0,0,255,255]),
            ("flood-color:lime;flood-opacity:.25", "", "", [0,0,0,255]),
            ("flood-color:lime;flood-opacity:.25", "style='flood-color:inherit;flood-opacity:inherit'", "", [0,64,0,64]),
            ("flood-color:lime;flood-opacity:.25", "flood-color='red' style='flood-color:initial;flood-opacity:unset'", "", [0,0,0,255]),
            ("", "flood-color='red' style='flood-color:not-a-color;flood-opacity:2px'", "", [255,0,0,255]),
        ] {
            let svg = format!("<svg width='10' height='10'><style>{css}</style><defs><filter id='f' style='{filter_style}' filterUnits='userSpaceOnUse' x='0' y='0' width='10' height='10'><feFlood {flood}/></filter></defs><rect width='10' height='10' color='lime' filter='url(#f)'/></svg>");
            let pixels = rasterize_svg_to_rgba(&svg, 10, 10).unwrap();
            let pixel = &pixels[(5*10+5)*4..(5*10+5)*4+4];
            for (actual, expected) in pixel.iter().zip(expected) {
                assert!((*actual as i32 - expected).abs() <= 1,
                    "{filter_style}/{flood}/{css}: {pixel:?}");
            }
        }
    }

    #[test]
    fn flood_definition_mutations_update_retained_paint() {
        let html = "<!doctype html><style>body{margin:0;background:white}</style><svg width='20' height='20'><defs><filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='20' height='20'><feFlood id='ink' style='flood-color:blue'/></filter></defs><rect width='20' height='20' filter='url(#f)'/></svg>";
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(html, 100.0, 100.0);
        let ink = doc.get_element_by_id("ink").unwrap();
        let mut pixels = Pixmap::new(100, 100).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(10, 10).unwrap();
        assert_eq!([pixel.red(), pixel.green(), pixel.blue()], [0, 0, 255]);

        // Mutations in one turn must paint the newest complete state, not the
        // previously cached SVG or an intermediate declaration.
        doc.set_style_property(ink, "flood-color", "red");
        doc.set_style_property(ink, "flood-color", "lime");
        doc.set_style_property(ink, "flood-opacity", "25%");
        renderer.layout_engine().layout(&mut doc, 100.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(10, 10).unwrap();
        assert_eq!([pixel.red(), pixel.green(), pixel.blue()], [191, 255, 191]);

        doc.set_style_property(ink, "flood-color", "currentColor");
        doc.set_style_property(ink, "color", "red");
        doc.set_style_property(ink, "flood-opacity", "1");
        renderer.layout_engine().layout(&mut doc, 100.0);
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(10, 10).unwrap();
        assert_eq!([pixel.red(), pixel.green(), pixel.blue()], [255, 0, 0]);
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixels.pixel(10, 10), Some(pixel));
    }

    #[test]
    fn inline_filter_flood_colors_use_shared_css_cascade_and_cssom() {
        for (rule, expected) in [
            ("", "rgb(255, 0, 0)"),
            ("#flood{flood-color:currentColor;color:blue;flood-opacity:calc(50% / 2)}", "rgb(0, 0, 255)"),
            ("#flood{flood-color:inherit;flood-opacity:inherit}", "rgb(0, 255, 0)"),
            ("#flood{flood-color:initial;flood-opacity:unset}", "rgb(0, 0, 0)"),
            ("@layer a{#flood{flood-color:red}}@layer b{#flood{flood-color:blue;flood-color:revert-layer}}", "rgb(255, 0, 0)"),
        ] {
            let html = format!("<!doctype html><style>body{{margin:0;background:white}}{rule}</style><svg width='10' height='10'><defs><filter id='f' style='flood-color:lime;flood-opacity:.25' filterUnits='userSpaceOnUse' x='0' y='0' width='10' height='10'><feFlood id='flood' flood-color='red'/></filter></defs><rect width='10' height='10' filter='url(#f)'/></svg>");
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html_vp(&html, 100.0, 100.0);
            let id = doc.get_element_by_id("flood").unwrap();
            assert_eq!(doc.computed_style_property_current(id,"flood-color"), expected, "{rule}");
            let mut pixels = Pixmap::new(100,100).unwrap();
            renderer.render(&mut doc,&mut pixels,1.0);
            let color = crate::css::parse_color(expected).unwrap();
            let alpha: f32 = doc.computed_style_property_current(id, "flood-opacity").parse().unwrap();
            let p = pixels.pixel(5,5).unwrap();
            for (actual, channel) in [(p.red(),color.r),(p.green(),color.g),(p.blue(),color.b)] {
                let expected = channel as f32 * alpha + 255.0 * (1.0-alpha);
                assert!((actual as f32-expected).abs()<=2.0, "{rule}: {p:?}, computed flood opacity {alpha}");
            }
        }
        for value in ["red", "currentColor", "rgba(0,0,255,.25)"] {
            assert!(crate::css::parser::supports_declaration_matches("flood-color", value));
        }
        for value in [".25", "25%", "calc(50% / 2)"] {
            assert!(crate::css::parser::supports_declaration_matches("flood-opacity", value));
        }
        assert!(!crate::css::parser::supports_declaration_matches("flood-opacity", "2px"));
        assert!(!crate::css::parser::supports_declaration_matches("flood-color", "none"));
    }

    fn evaluate_filter_graph(input: &Pixmap, primitives: &str) -> (Pixmap, usize, usize) {
        // These existing tests isolate byte-kernel and buffer-ownership behavior.
        evaluate_filter_graph_in_space(input, "color-interpolation-filters='sRGB'", primitives)
    }

    fn evaluate_filter_graph_in_space(input: &Pixmap, attributes: &str, primitives: &str) -> (Pixmap, usize, usize) {
        let width = input.width();
        let height = input.height();
        let doc = parse_svg_document(&format!(
            "<svg><filter {attributes} filterUnits='userSpaceOnUse' x='0' y='0' width='{width}' height='{height}'>{primitives}</filter><rect width='{width}' height='{height}'/></svg>"
        )).unwrap();
        let mut output = input.clone();
        SVG_FILTER_COPIED_BYTES.set(0);
        SVG_FILTER_ALPHA_BUILDS.set(0);
        apply_svg_filter(&mut output, &doc.root.children[0], &doc.root.children[1],
            &PaintState { viewport_width: width as f32, viewport_height: height as f32,
                ..PaintState::default() }, Transform::identity(), &[], &[&doc.root]);
        (output, SVG_FILTER_COPIED_BYTES.get(), SVG_FILTER_ALPHA_BUILDS.get())
    }

    const HALF_RGB: &str = "<feComponentTransfer><feFuncR type='linear' slope='.5'/><feFuncG type='linear' slope='.5'/><feFuncB type='linear' slope='.5'/></feComponentTransfer>";

    #[test]
    fn filter_color_default_linear_and_explicit_srgb_have_distinct_pixel_oracles() {
        let mut input = Pixmap::new(4, 4).unwrap();
        input.fill(tiny_skia::Color::WHITE);
        for (attributes, expected) in [("", 188), ("color-interpolation-filters='linearRGB'", 188),
            ("color-interpolation-filters='sRGB'", 128), ("color-interpolation-filters='auto'", 188)] {
            let (output, _, _) = evaluate_filter_graph_in_space(&input, attributes, HALF_RGB);
            assert_eq!(output.pixel(1, 1).unwrap(),
                PremultipliedColorU8::from_rgba(expected, expected, expected, 255).unwrap(), "{attributes}");
        }
    }

    #[test]
    fn filter_color_definition_inheritance_cascade_and_css_wide_keywords() {
        for (root, filter, primitive, expected) in [
            ("", "", "", 188),
            ("color-interpolation-filters='sRGB'", "", "", 128),
            ("color-interpolation-filters='sRGB'", "", "style='color-interpolation-filters:unset'", 128),
            ("color-interpolation-filters='sRGB'", "", "style='color-interpolation-filters:initial'", 188),
            ("color-interpolation-filters='sRGB'", "", "style='color-interpolation-filters:invalid'", 128),
            ("", "color-interpolation-filters='sRGB'", "style='color-interpolation-filters:inherit'", 128),
            ("", "style='--space:sRGB; color-interpolation-filters:var(--space)'", "", 128),
            ("", "", "style='color-interpolation-filters:linearRGB'", 188),
            ("", "", "style='color-interpolation-filters:linearRGB !important'", 188),
        ] {
            let css = if primitive.contains("linearRGB") { "feComponentTransfer { color-interpolation-filters:sRGB !important }" } else { "" };
            let expected = if primitive.contains("linearRGB") && !primitive.contains("!important") { 128 } else { expected };
            let svg = format!("<svg width='4' height='4' {root}><style>{css}</style><defs><filter id='f' {filter}><feComponentTransfer {primitive}><feFuncR type='linear' slope='.5'/><feFuncG type='linear' slope='.5'/><feFuncB type='linear' slope='.5'/></feComponentTransfer></filter></defs><rect width='4' height='4' fill='white' color-interpolation-filters='sRGB' filter='url(#f)'/></svg>");
            let output = rasterize_svg_to_rgba(&svg, 4, 4).unwrap();
            assert_eq!(&output[20..24], &[expected, expected, expected, 255], "{svg}");
        }
    }

    #[test]
    fn filter_color_non_color_primitives_preserve_exact_srgb_bytes() {
        let input = filter_graph_input();
        for primitives in ["<feOffset dx='0'/>", "<feTile/>", "<feGaussianBlur stdDeviation='0'/>"] {
            let (output, copied, _) = evaluate_filter_graph_in_space(&input, "", primitives);
            assert_eq!(output.data(), input.data(), "{primitives}");
            assert_eq!(copied, 0);
        }
        let (output, _, _) = evaluate_filter_graph_in_space(&input, "",
            "<feFlood flood-color='rgb(23,77,133)'/>");
        assert_eq!(output.pixel(8, 8).unwrap(), PremultipliedColorU8::from_rgba(23, 77, 133, 255).unwrap());
    }

    #[test]
    fn filter_color_mixed_spaces_convert_named_inputs_without_mutating_branches() {
        let mut input = Pixmap::new(4, 4).unwrap();
        input.fill(tiny_skia::Color::WHITE);
        let primitives = "<feComponentTransfer result='half' color-interpolation-filters='sRGB'><feFuncR type='linear' slope='.5'/></feComponentTransfer><feComponentTransfer in='half' color-interpolation-filters='linearRGB' result='linear'><feFuncR type='linear' slope='.5'/></feComponentTransfer><feComposite in='half' in2='linear' operator='arithmetic' k2='.5' k3='.5' color-interpolation-filters='sRGB'/>";
        let (output, _, _) = evaluate_filter_graph_in_space(&input, "", primitives);
        let pixel = output.pixel(1, 1).unwrap();
        assert_eq!(pixel.red(), 111); // mean of unchanged 128 and linear-half 93
        assert_eq!(pixel.green(), 255);
        assert_eq!(pixel.alpha(), 255);
        assert_eq!(input.pixel(1, 1).unwrap().red(), 255);
    }

    #[test]
    fn filter_color_merge_converts_each_input_to_primitive_space() {
        let input = Pixmap::new(4, 4).unwrap();
        let primitives = "<feFlood flood-color='black' result='black'/><feFlood flood-color='white' flood-opacity='.5' result='white'/><feMerge><feMergeNode in='black'/><feMergeNode in='white'/></feMerge>";
        for (attributes, expected) in [("", 188), ("color-interpolation-filters='sRGB'", 128)] {
            let (output, _, _) = evaluate_filter_graph_in_space(&input, attributes, primitives);
            assert_eq!(output.pixel(1, 1).unwrap().red(), expected);
            assert_eq!(output.pixel(1, 1).unwrap().alpha(), 255);
        }
    }

    #[test]
    fn filter_color_displacement_converts_only_map_and_preserves_primary_bytes() {
        let mut input = Pixmap::new(8, 8).unwrap();
        for y in 0..8 { for x in 0..8 {
            input.pixels_mut()[y * 8 + x] = PremultipliedColorU8::from_rgba(20 + x as u8, 77, 133, 255).unwrap();
        } }
        let primitives = "<feFlood flood-color='rgb(128,128,128)' result='map'/><feDisplacementMap in='SourceGraphic' in2='map' scale='8' xChannelSelector='R' yChannelSelector='G'/>";
        for (attributes, source_x) in [("", 2), ("color-interpolation-filters='sRGB'", 4)] {
            let (output, _, _) = evaluate_filter_graph_in_space(&input, attributes, primitives);
            assert_eq!(output.pixel(4, 4).unwrap(), input.pixel(source_x, source_x).unwrap());
        }
    }

    #[test]
    fn filter_color_conversion_and_rgb_operation_preserve_translucent_alpha() {
        let mut input = Pixmap::new(4, 4).unwrap();
        input.fill(tiny_skia::Color::from_rgba8(255, 255, 255, 128));
        let (output, _, _) = evaluate_filter_graph_in_space(&input, "", HALF_RGB);
        let pixel = output.pixel(1, 1).unwrap();
        assert_eq!(pixel.alpha(), 128);
        assert_eq!(pixel.red(), 94);
    }

    #[test]
    fn filter_color_image_resets_output_to_srgb_independent_of_primitive_property() {
        for space in ["sRGB", "linearRGB"] {
            let source = format!("<svg width='4' height='4'><defs><filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='4' height='4'>{HALF_RGB}<feImage color-interpolation-filters='{space}' href='https://example.test/filter.png' preserveAspectRatio='none'/></filter></defs><rect width='4' height='4' fill='white' filter='url(#f)'/></svg>");
            let mut doc = parse_svg_document(&source).unwrap();
            assert!(doc.attach_external_resource("https://example.test/filter.png", "https://example.test/",
                crate::html::DecodedImage::Raster(Arc::new(vec![23, 77, 133, 255]), 1, 1)));
            let output = rasterize_svg_document_to_rgba(&doc, 4, 4, (4.0, 4.0), Color::BLACK, None, None).unwrap();
            assert_eq!(&output[20..24], &[23, 77, 133, 255], "{space}");
        }
    }

    fn filter_graph_input() -> Pixmap {
        let mut input = Pixmap::new(16, 16).unwrap();
        for y in 4..12 {
            for x in 4..12 {
                input.pixels_mut()[y * 16 + x] =
                    PremultipliedColorU8::from_rgba(120, 60, 30, 160).unwrap();
            }
        }
        input
    }

    #[test]
    fn filter_graph_readonly_chain_does_not_copy_inputs_or_build_alpha() {
        let input = filter_graph_input();
        let expected = color_matrix_filter_pixmap(&input, "saturate", "0");
        let (actual, copied, alpha) = evaluate_filter_graph(&input,
            "<feColorMatrix type='saturate' values='0'/><feComponentTransfer/><feGaussianBlur stdDeviation='0'/><feOffset dx='0' dy='0'/>");
        assert_eq!(actual.data(), expected.data());
        assert_eq!((copied, alpha), (0, 0));
    }

    #[test]
    fn filter_graph_primitive_clip_cannot_be_resurrected_by_later_offsets() {
        let mut input = Pixmap::new(16, 16).unwrap();
        input.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let (actual, copied, _) = evaluate_filter_graph(&input,
            "<feColorMatrix x='4' y='4' width='4' height='4'/><feOffset dx='-4' x='0' y='0' width='16' height='16'/><feOffset dx='4'/>");
        assert_eq!(copied, 0);
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(actual.pixels()[y * 16 + x].alpha(),
                    if (4..8).contains(&x) && (4..8).contains(&y) { 255 } else { 0 });
            }
        }
        assert!(input.pixels().iter().all(|pixel| pixel.alpha() == 255));
    }

    #[test]
    fn filter_graph_default_subregion_unions_named_inputs() {
        let input = filter_graph_input();
        let (actual, _, _) = evaluate_filter_graph(&input,
            "<feFlood x='2' y='2' width='2' height='2' flood-color='red' result='a'/><feFlood x='10' y='2' width='2' height='2' flood-color='blue' result='b'/><feMerge><feMergeNode in='a'/><feMergeNode in='b'/></feMerge><feComponentTransfer><feFuncA type='linear' slope='0' intercept='1'/></feComponentTransfer>");
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(actual.pixels()[y * 16 + x].alpha(),
                    if (2..12).contains(&x) && (2..4).contains(&y) { 255 } else { 0 });
            }
        }
    }

    #[test]
    fn filter_graph_tile_uses_declared_region_including_transparent_padding() {
        let input = filter_graph_input();
        let (actual, _, _) = evaluate_filter_graph(&input,
            "<feFlood x='2' y='2' width='1' height='1' flood-color='red'/><feOffset dx='0' x='2' y='2' width='4' height='4'/><feTile/>");
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(actual.pixels()[y * 16 + x].alpha(),
                    if x % 4 == 2 && y % 4 == 2 { 255 } else { 0 }, "tile at {x},{y}");
            }
        }
    }

    #[test]
    fn filter_graph_empty_regions_disable_primitives_but_explicit_regions_can_restore_a_domain() {
        let input = filter_graph_input();
        for size in ["0", "-1"] {
            let (actual, _, _) = evaluate_filter_graph(&input, &format!(
                "<feFlood width='{size}' flood-color='red'/><feComponentTransfer><feFuncA type='linear' intercept='1'/></feComponentTransfer>"));
            assert!(actual.pixels().iter().all(|pixel| pixel.alpha() == 0));
        }
        let (actual, _, _) = evaluate_filter_graph(&input,
            "<feFlood width='0'/><feComponentTransfer x='2' y='3' width='4' height='5'><feFuncA type='linear' slope='0' intercept='1'/></feComponentTransfer>");
        assert_eq!(actual.pixels()[3 * 16 + 2].alpha(), 255);
        assert_eq!(actual.pixels()[3 * 16 + 1].alpha(), 0);
    }

    #[test]
    fn filter_graph_primitive_regions_respect_object_units_and_transform() {
        let svg = "<svg width='40' height='24'><defs><filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='40' height='24' primitiveUnits='objectBoundingBox'><feFlood x='.25' y='.25' width='.5' height='.5' flood-color='red'/></filter></defs><rect x='4' y='4' width='16' height='8' transform='translate(4 2)' filter='url(#f)'/></svg>";
        let actual = rasterize_svg_to_rgba(svg, 40, 24).unwrap();
        for y in 0..24 {
            for x in 0..40 {
                assert_eq!(alpha_at(&actual, 40, x, y),
                    if (12..20).contains(&x) && (8..12).contains(&y) { 255 } else { 0 }, "region at {x},{y}");
            }
        }
    }

    #[test]
    fn filter_graph_composites_opacity_and_transform_once_after_filtering() {
        for opacity in ["opacity='.5'", "style='opacity:.5'"] {
            for element in [
                format!("<rect x='2' y='2' width='8' height='8' fill='red' {opacity} transform='translate(8 0)' filter='url(#f)'/>"),
                format!("<g {opacity} transform='translate(8 0)' filter='url(#f)'><rect x='2' y='2' width='8' height='8' fill='red'/></g>"),
            ] {
                let pixels = rasterize_svg_to_rgba(&format!(
                    "<svg width='32' height='16'><defs><filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='32' height='16'><feMerge><feMergeNode in='SourceGraphic'/><feMergeNode in='SourceGraphic'/></feMerge></filter></defs>{element}</svg>"
                ), 32, 16).unwrap();
                let center = (6 * 32 + 14) * 4;
                assert!((pixels[center + 3] as i32 - 128).abs() <= 1, "{element}: {:?}", &pixels[center..center + 4]);
                assert_eq!(pixels[(6 * 32 + 22) * 4 + 3], 0, "transform applied twice: {element}");
            }
        }
    }

    #[test]
    fn filter_graph_parent_source_preserves_descendant_filters() {
        let pixels = rasterize_svg_to_rgba(
            "<svg width='32' height='16'><defs><filter id='outer' filterUnits='userSpaceOnUse' x='0' y='0' width='32' height='16'><feColorMatrix/></filter><filter id='inner' filterUnits='userSpaceOnUse' x='2' y='2' width='8' height='8'><feFlood flood-color='blue'/></filter></defs><g opacity='.5' transform='translate(8 0)' filter='url(#outer)'><rect x='2' y='2' width='8' height='8' fill='red' filter='url(#inner)'/></g></svg>",
            32, 16,
        ).unwrap();
        let center = (6 * 32 + 14) * 4;
        assert_eq!(pixels[center], 0);
        assert!(pixels[center + 2] > 0);
        assert!((pixels[center + 3] as i32 - 128).abs() <= 1);
    }

    #[test]
    fn filter_graph_mutating_branch_keeps_named_input_immutable() {
        let input = filter_graph_input();
        let gray = color_matrix_filter_pixmap(&input, "saturate", "0");
        let mut blurred = gray.clone();
        crate::canvas::effects::blur_pixmap(&mut blurred, 1.0);
        let mut expected = Pixmap::new(16, 16).unwrap();
        composite_source_over(&mut expected, &gray);
        composite_source_over(&mut expected, &blurred);
        let (actual, copied, alpha) = evaluate_filter_graph(&input,
            "<feColorMatrix type='saturate' values='0' result='gray'/><feGaussianBlur stdDeviation='1' result='blurred'/><feMerge><feMergeNode in='gray'/><feMergeNode in='blurred'/></feMerge>");
        assert_eq!(actual.data(), expected.data());
        assert_eq!((copied, alpha), (input.data().len(), 0));
    }

    #[test]
    fn filter_graph_last_named_consumer_reuses_buffer_and_preserves_source() {
        let input = filter_graph_input();
        let mut expected = color_matrix_filter_pixmap(&input, "saturate", "0");
        crate::canvas::effects::blur_pixmap(&mut expected, 1.0);
        let (actual, copied, alpha) = evaluate_filter_graph(&input,
            "<feColorMatrix type='saturate' values='0' result='gray'/><feGaussianBlur in='gray' stdDeviation='1'/>");
        assert_eq!(actual.data(), expected.data());
        assert_eq!((copied, alpha), (0, 0));
        let (actual, copied, alpha) = evaluate_filter_graph(&input,
            "<feGaussianBlur stdDeviation='1'/><feMerge><feMergeNode in='SourceGraphic'/></feMerge>");
        assert_eq!(actual.data(), input.data());
        assert_eq!((copied, alpha), (input.data().len(), 0));
    }

    #[test]
    fn filter_graph_alpha_is_lazy_shared_and_immutable_across_branches() {
        let input = filter_graph_input();
        let alpha = source_alpha_pixmap(&input);
        let mut blurred = alpha.clone();
        crate::canvas::effects::blur_pixmap(&mut blurred, 1.0);
        let mut expected = Pixmap::new(16, 16).unwrap();
        composite_source_over(&mut expected, &alpha);
        composite_source_over(&mut expected, &blurred);
        let (actual, copied, builds) = evaluate_filter_graph(&input,
            "<feGaussianBlur in='SourceAlpha' stdDeviation='1' result='blurred'/><feMerge><feMergeNode in='SourceAlpha'/><feMergeNode in='blurred'/></feMerge>");
        assert_eq!(actual.data(), expected.data());
        assert_eq!((copied, builds), (input.data().len(), 1));
    }

    #[test]
    fn filter_graph_default_secondary_inputs_and_named_resolution_use_previous_result() {
        let input = filter_graph_input();
        for primitives in [
            "<feFlood flood-color='blue'/><feMerge><feMergeNode/></feMerge>",
            "<feFlood flood-color='blue'/><feColorMatrix in='future'/>",
            "<feFlood flood-color='red' result='same'/><feFlood flood-color='blue' result='same'/><feMerge><feMergeNode in='same'/></feMerge>",
        ] {
            let (actual, copied, alpha) = evaluate_filter_graph(&input, primitives);
            let expected = flood_pixmap(16, 16, Color::rgb(0, 0, 255));
            assert_eq!(actual.data(), expected.data(), "{primitives}");
            assert_eq!((copied, alpha), (0, 0));
        }
        for primitives in ["<feFlood flood-color='blue'/><feComposite operator='out'/>", "<feMerge/>"] {
            let (actual, copied, alpha) = evaluate_filter_graph(&input, primitives);
            assert!(actual.data().iter().all(|byte| *byte == 0), "{primitives}");
            assert_eq!((copied, alpha), (0, 0));
        }
    }

    use super::*;

    fn zero_opacity_container_render(
        doc: &SvgDocument, width: u32, height: u32, disabled: bool,
    ) -> (Vec<u8>, (usize, usize)) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                SVG_ZERO_OPACITY_ELISION_DISABLED.with(|flag| flag.set(self.0));
            }
        }
        let _restore = Restore(SVG_ZERO_OPACITY_ELISION_DISABLED.with(|flag| flag.replace(disabled)));
        SVG_CONTAINER_PAINT_OPERATIONS.with(|count| count.set((0, 0)));
        let pixels = rasterize_svg_document_to_rgba(doc, width, height,
            (32.0, 24.0), Color::BLACK, Some(Color::BLACK), None).unwrap();
        (pixels, SVG_CONTAINER_PAINT_OPERATIONS.with(Cell::get))
    }

    #[test]
    fn zero_opacity_container_elision_removes_layers_and_descendant_paints() {
        let groups = (0..64).map(|_| {
            "<g opacity='0'><path d='M0 0 C8 24 24 0 32 24' stroke='red'/>\
             <rect width='32' height='24' fill='red'/><g opacity='1'>\
             <rect width='32' height='24' fill='lime'/></g></g>"
        }).collect::<String>();
        let doc = parse_svg_document(&format!(
            "<svg width='32' height='24'><rect width='32' height='24' fill='blue'/>{groups}</svg>"
        )).unwrap();
        let (actual, operations) = zero_opacity_container_render(&doc, 32, 24, false);
        let (reference, reference_operations) = zero_opacity_container_render(&doc, 32, 24, true);
        assert_eq!(actual, reference);
        assert!(actual.chunks_exact(4).all(|pixel| pixel == [0, 0, 255, 255]));
        assert_eq!(operations, (66, 0));
        assert_eq!(reference_operations, (322, 64));
    }

    #[test]
    fn zero_opacity_container_elision_preserves_definitions_references_and_filters() {
        for container in ["g", "a", "switch", "svg", "unknown-container"] {
            let doc = parse_svg_document(&format!(r##"<svg width="32" height="24">
                <rect width="32" height="24" fill="blue"/>
                <{container} style="opacity:0"><rect width="32" height="24" fill="red" opacity="1"/>
                    <foreignObject width="8" height="8"><div xmlns="http://www.w3.org/1999/xhtml"
                        style="width:8px;height:8px;background:red;opacity:1"></div></foreignObject>
                </{container}></svg>"##)).unwrap();
            let (actual, operations) = zero_opacity_container_render(&doc, 32, 24, false);
            let (reference, reference_operations) = zero_opacity_container_render(&doc, 32, 24, true);
            assert_eq!(actual, reference, "{container}");
            assert!(operations.0 < reference_operations.0, "{container}");
            assert!(operations.1 < reference_operations.1, "{container}");
        }
        let doc = parse_svg_document(r##"<svg width="32" height="24">
            <g opacity="0"><defs opacity="1">
                <linearGradient id="gradient"><stop stop-color="lime"/></linearGradient>
                <clipPath id="clip"><rect width="16" height="24"/></clipPath>
                <mask id="mask" style="mask-type:alpha" maskUnits="userSpaceOnUse"
                    x="0" y="0" width="32" height="24"><rect width="32" height="24" fill="white"/></mask>
                <filter id="flood" filterUnits="userSpaceOnUse" x="0" y="0" width="32" height="24">
                    <feFlood flood-color="red"/></filter>
                <g id="referenced" opacity="1"><rect width="4" height="4" fill="red"/></g>
            </defs><rect width="32" height="24" fill="black"/></g>
            <rect width="32" height="24" fill="url(#gradient)" clip-path="url(#clip)" mask="url(#mask)"/>
            <use href="#referenced" x="20" y="4"/>
        </svg>"##).unwrap();
        let (actual, operations) = zero_opacity_container_render(&doc, 32, 24, false);
        let (reference, reference_operations) = zero_opacity_container_render(&doc, 32, 24, true);
        assert_eq!(actual, reference);
        assert_eq!(&actual[(6 * 32 + 22) * 4..][..4], &[255, 0, 0, 255]);
        assert_eq!(&actual[(8 * 32 + 8) * 4..][..4], &[0, 255, 0, 255]);
        assert!(operations.0 < reference_operations.0);
        assert!(operations.1 < reference_operations.1);

        // Element opacity composites after filtering, including primitives
        // that create opaque pixels independently of SourceGraphic.
        let doc = parse_svg_document(r##"<svg width="32" height="24"><defs>
            <filter id="flood" filterUnits="userSpaceOnUse" x="0" y="0" width="32" height="24">
                <feFlood flood-color="red"/></filter></defs>
            <g opacity="0" filter="url(#flood)"><rect width="32" height="24"/></g>
        </svg>"##).unwrap();
        let (actual, operations) = zero_opacity_container_render(&doc, 32, 24, false);
        let (reference, reference_operations) = zero_opacity_container_render(&doc, 32, 24, true);
        assert_eq!(actual, reference);
        assert!(actual.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
        assert!(operations.0 < reference_operations.0);
        assert!(operations.1 < reference_operations.1);
    }

    #[test]
    fn zero_opacity_container_elision_preserves_resize_and_opacity_mutation() {
        let mut doc = parse_svg_document(r##"<svg width="32" height="24" viewBox="0 0 32 24">
            <rect width="32" height="24" fill="blue"/>
            <g opacity="0"><rect width="32" height="24" fill="red" opacity="1"/></g>
        </svg>"##).unwrap();
        for (width, height, opacity) in [(32, 24, "0"), (32, 24, "0.000001"), (48, 36, "0.5"),
            (16, 12, "1"), (32, 24, "0")] {
            doc.root.children[1].attributes.iter_mut().find(|attr| attr.name == "opacity")
                .unwrap().value = opacity.into();
            let (actual, operations) = zero_opacity_container_render(&doc, width, height, false);
            let (reference, reference_operations) = zero_opacity_container_render(&doc, width, height, true);
            assert_eq!(actual, reference, "{width}x{height} opacity={opacity}");
            if opacity == "0" {
                assert!(operations.0 < reference_operations.0);
                assert!(operations.1 < reference_operations.1);
                assert!(actual.chunks_exact(4).all(|pixel| pixel == [0, 0, 255, 255]));
            } else {
                assert_eq!(operations, reference_operations);
                if opacity != "0.000001" {
                    assert!(actual.chunks_exact(4).any(|pixel| pixel[0] != 0));
                }
            }
        }
    }

    #[test]
    fn direct_svg_resource_definitions_do_not_paint_their_children() {
        for definition in [
            "<mask id='m'><rect width='24' height='24' fill='red'/></mask>",
            "<clipPath id='c'><rect width='24' height='24' fill='red'/></clipPath>",
            "<pattern id='p' width='24' height='24'><rect width='24' height='24' fill='red'/></pattern>",
            "<marker id='m' markerWidth='24' markerHeight='24'><rect width='24' height='24' fill='red'/></marker>",
        ] {
            let source = format!("<svg width='24' height='24'>{definition}</svg>");
            let pixels = rasterize_svg_to_rgba(&source, 24, 24).unwrap();
            assert!(pixels.chunks_exact(4).all(|pixel| pixel[3] == 0), "{definition}");
        }
    }

    #[test]
    fn alpha_mask_definition_is_not_a_background_for_variable_filled_checkmark() {
        let source = r##"<svg width="24" height="24" viewBox="0 0 24 24" fill="none"
            style="--border-default:#ddd;--text-black-fixed:#000">
            <mask id="m" style="mask-type:alpha" maskUnits="userSpaceOnUse"
                x="0" y="0" width="24" height="24">
                <rect width="24" height="24" fill="var(--border-default)"/>
            </mask><g mask="url(#m)"><path fill="var(--text-black-fixed)"
                d="M9.5503 17.3078L4.58105 12.3386L5.29455 11.6251L9.5503 15.8808L18.7061 6.7251L19.4196 7.4386L9.5503 17.3078Z"/>
            </g></svg>"##;
        let pixels = rasterize_svg_to_rgba(source, 24, 24).unwrap();
        assert_eq!(pixels[(24 + 1) * 4 + 3], 0);
        assert!(pixels.chunks_exact(4).any(|pixel|
            pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0 && pixel[3] > 128));
    }

    #[test]
    fn mask_inherits_variables_from_definition_not_referencing_element() {
        for (definition, reference, expected) in [
            ("white", "transparent", [255, 0, 0, 255]),
            ("transparent", "white", [0, 0, 0, 0]),
        ] {
            let source = format!(r##"<svg width="24" height="24" style="--mask-fill:{definition}">
            <mask id="m" style="mask-type:alpha" maskUnits="userSpaceOnUse"
                x="0" y="0" width="24" height="24">
                <rect width="24" height="24" fill="var(--mask-fill)"/>
            </mask>
            <rect width="24" height="24" fill="red" mask="url(#m)"
                style="--mask-fill:{reference}"/>
        </svg>"##);
            let pixels = rasterize_svg_to_rgba(&source, 24, 24).unwrap();
            let center = (12 * 24 + 12) * 4;
            assert_eq!(&pixels[center..center + 4], &expected);
        }
    }

    #[test]
    fn svg_inline_paint_uses_final_custom_property_cascade() {
        for style in [
            "fill:var(--paint);--paint:red",
            "--paint:blue;fill:var(--paint);--paint:red !important",
            "--paint:red !important;fill:var(--paint);--paint:blue",
        ] {
            let source = format!("<svg width='4' height='4'><style>rect {{ fill:blue !important }}</style><rect width='4' height='4' style='{style};fill:var(--paint) !important'/></svg>");
            let pixels = rasterize_svg_to_rgba(&source, 4, 4).unwrap();
            assert_eq!(&pixels[(2 * 4 + 2) * 4..][..4], &[255, 0, 0, 255], "{style}");
        }
    }

    #[test]
    fn pattern_inherits_definition_styles_not_referencing_paint() {
        for display in ["", "style='display:none'"] {
            let source = format!("<svg width='8' height='8' fill='red'><defs fill='blue' {display}><pattern id='p' patternUnits='userSpaceOnUse' width='4' height='4'><rect width='4' height='4'/></pattern></defs><rect width='8' height='8' fill='url(#p)'/></svg>");
            let pixels = rasterize_svg_to_rgba(&source, 8, 8).unwrap();
            assert_eq!(&pixels[(2 * 8 + 2) * 4..][..4], &[0, 0, 255, 255]);
        }
    }

    #[test]
    fn pattern_reference_cycles_use_fallback_and_restore_reference_stack() {
        for definition in [
            "<pattern id='p' patternUnits='userSpaceOnUse' width='4' height='4'><rect width='4' height='4' fill='url(#p) red'/></pattern>",
            "<pattern id='p' patternUnits='userSpaceOnUse' width='4' height='4'><rect width='4' height='4' fill='url(#q)'/></pattern><pattern id='q' patternUnits='userSpaceOnUse' width='4' height='4'><rect width='4' height='4' fill='url(#p) red'/></pattern>",
        ] {
            let source = format!("<svg width='8' height='4'><defs>{definition}</defs><rect width='4' height='4' fill='url(#p)'/><rect x='4' width='4' height='4' fill='url(#p)'/></svg>");
            let pixels = rasterize_svg_to_rgba(&source, 8, 4).unwrap();
            for x in [1, 5] {
                assert_eq!(&pixels[(8 + x) * 4..][..4], &[255, 0, 0, 255]);
            }
        }
    }

    #[test]
    fn pattern_uses_projected_definition_cascade_and_custom_properties() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp("<style>body{margin:0}svg{display:block;--ink:green}.definition path{fill:var(--ink)}#target{--ink:red}</style><svg width=8 height=8><defs><pattern class=definition id=p width=4 height=4 patternUnits=userSpaceOnUse><path d='M0 0H4V4H0Z'/></pattern></defs><rect id=target width=8 height=8 fill='url(#p)'/></svg>", 8.0, 8.0);
        let mut pixels = Pixmap::new(8, 8).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(2, 2).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()), (0, 128, 0, 255));
    }

    #[test]
    fn remote_svg_image_and_filter_wait_for_published_pixels_without_network() {
        for markup in [
            "<svg width='4' height='4'><image href='https://unavailable.invalid/image.png' width='4' height='4'/></svg>",
            "<svg width='4' height='4'><filter id='f' x='0' y='0' width='1' height='1'><feImage href='https://unavailable.invalid/image.png'/></filter><rect width='4' height='4' filter='url(#f)'/></svg>",
        ] {
            let mut doc = parse_svg_document(markup).unwrap();
            let paint = |doc: &SvgDocument| rasterize_svg_document_to_rgba(doc, 4, 4, (4.0, 4.0), Color::BLACK, None, None).unwrap();
            assert!(paint(&doc).chunks_exact(4).all(|pixel| pixel[3] == 0));
            assert!(doc.attach_external_resource("https://unavailable.invalid/image.png", "https://example.test/",
                crate::html::DecodedImage::Raster(Arc::new(vec![255, 0, 0, 255]), 1, 1)));
            assert!(paint(&doc).chunks_exact(4).any(|pixel| pixel == [255, 0, 0, 255]));
        }
    }

    #[test]
    fn svg_image_keeps_metadata_orientation_for_cross_origin_pixels() {
        let owner = "https://svg-orientation.test/document.svg";
        let same_origin = "https://svg-orientation.test/orientation.png";
        let other_origin = "https://other-orientation.test/orientation.png";
        let other_port = "https://svg-orientation.test:444/orientation.png";
        // A two-color raster with an EXIF 90-degree rotation. Its 2×1
        // stored pixels become a 1×2 image for aspect-ratio fitting.
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let tiff = [b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12,
            0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0];
        let mut bytes = Vec::new();
        {
            let mut info = png::Info::with_size(2, 1);
            info.color_type = png::ColorType::Rgba;
            info.exif_metadata = Some(std::borrow::Cow::Borrowed(&tiff));
            let encoder = png::Encoder::with_info(&mut bytes, info).unwrap();
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[red, green].concat()).unwrap();
        }
        assert_eq!(crate::images::exif_orientation(&bytes), 6);
        use base64::Engine as _;
        let data_source = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
        let decoded = crate::images::decode_image_bytes_ex(&bytes).unwrap();
        let render = |source, orientation_none, dimensions| {
            let mut doc = parse_svg_document(&format!(
                "<svg width='20' height='10'><image href='{source}' {dimensions}/></svg>"
            )).unwrap();
            assert!(doc.attach_external_resource(source, owner, decoded.clone()));
            let mut state = initial_paint_state(&doc, false, None, None, None, None,
                (Color::BLACK, None, None), &crate::types::var_map::VarMap::new(), (20.0, 10.0));
            state.image_orientation_none = orientation_none;
            let mut pixmap = Pixmap::new(20, 10).unwrap();
            paint_image(&doc.root.children[0], &mut pixmap, &state, Transform::identity(), None);
            pixmap
        };
        let pixel = |pixmap: &Pixmap, x: usize, y: usize| {
            <[u8; 4]>::try_from(&pixmap.data()[(y * 20 + x) * 4..][..4]).unwrap()
        };
        let assert_rotated = |pixmap: Pixmap, label: &str| {
            let transparent = [0, 0, 0, 0];
            assert_eq!((pixel(&pixmap, 3, 5), pixel(&pixmap, 16, 5)),
                (transparent, transparent), "{label}: narrow image is centered");
            assert_eq!((pixel(&pixmap, 10, 1), pixel(&pixmap, 10, 8)),
                (red, green), "{label}: metadata turns the color order vertical");
        };
        let viewport = "width='20' height='10'";
        assert_rotated(render(same_origin, false, viewport), "same-origin from-image");
        assert_rotated(render(other_origin, false, viewport), "different-origin from-image");
        let stored = render(same_origin, true, viewport);
        assert_eq!((pixel(&stored, 3, 5), pixel(&stored, 16, 5)),
            (red, green), "same-origin none fits the stored landscape raster");
        let inline = render(data_source.as_str(), true, viewport);
        assert_eq!((pixel(&inline, 3, 5), pixel(&inline, 16, 5)),
            (red, green), "data-image none fits the stored landscape raster");
        assert_rotated(render(other_origin, true, viewport), "different-origin none");
        assert_rotated(render(other_port, true, viewport), "different-port none");

        let stored = render(same_origin, true, "");
        assert_eq!((pixel(&stored, 0, 0), pixel(&stored, 1, 0), pixel(&stored, 0, 1)),
            (red, green, [0; 4]), "stored raster has natural size 2×1");
        let rotated = render(other_origin, true, "");
        assert_eq!((pixel(&rotated, 0, 0), pixel(&rotated, 0, 1), pixel(&rotated, 1, 0)),
            (red, green, [0; 4]), "metadata-oriented raster has natural size 1×2");
    }

    #[test]
    fn external_use_geometry_follows_attached_document_and_its_styles() {
        let base = "https://example.test/";
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_with_base(r##"<style>body{margin:0}svg{display:block}</style>
            <svg id="sheet" width="50" height="50">
                <rect id="shape" width="1" height="1"/>
                <use id="icon" x="4" y="7" href="/icons.svg#icon"/>
                <use id="whole" href="/icons.svg"/>
            </svg>"##, base, 50.0, 50.0);
        let sheet = doc.get_element_by_id("sheet").unwrap();
        let icon = doc.get_element_by_id("icon").unwrap();
        let whole = doc.get_element_by_id("whole").unwrap();
        assert_eq!(element_object_bbox(&doc, icon), None);
        let sprite = Arc::new(parse_svg_document(r##"<svg width="20" height="20">
            <style>.sprite_shape { width: 10px; height: 6px; }</style>
            <defs><rect id="shape" class="sprite_shape"/></defs>
            <g id="icon" transform="translate(2 3)"><use href="#shape"/></g>
            </svg>"##).unwrap());
        assert!(doc.find_webcore_mut(sheet).unwrap().svg_document.as_deref_mut().unwrap()
            .attach_external_use("https://example.test/icons.svg", base, sprite));
        assert_eq!(element_object_bbox(&doc, icon), tiny_skia::Rect::from_xywh(6.0, 10.0, 10.0, 6.0));
        assert_eq!(doc.get_bounding_client_rect(icon), Some(crate::types::Rect::new(6.0, 10.0, 10.0, 6.0)));
        assert_eq!(element_object_bbox(&doc, whole), tiny_skia::Rect::from_xywh(2.0, 3.0, 10.0, 6.0));
    }

    #[test]
    fn external_use_waits_for_resource_and_isolates_sprite_definitions() {
        let mut doc = parse_svg_document(r##"<svg width="24" height="24" viewBox="0 0 24 24">
            <defs><rect id="shape" width="24" height="24" fill="red"/></defs>
            <use href="/icons.svg#earth"/></svg>"##).unwrap();
        let render = |doc: &SvgDocument| rasterize_svg_document_to_rgba(
            doc, 24, 24, (24.0, 24.0), Color::BLACK, Some(Color::BLACK), None,
        ).unwrap();
        assert!(render(&doc).chunks_exact(4).all(|pixel| pixel[3] == 0));
        let sprite = std::sync::Arc::new(parse_svg_document(r##"<svg>
            <style>.icon { fill: blue; }</style>
            <rect id="shape" class="icon" width="24" height="24"/>
            <symbol id="earth" viewBox="0 0 24 24"><use href="#shape"/></symbol>
            </svg>"##).unwrap());
        assert!(!doc.attach_external_use("https://example.test/other.svg", "https://example.test/", sprite.clone()));
        assert!(doc.attach_external_use("https://example.test/icons.svg", "https://example.test/", sprite.clone()));
        assert!(std::sync::Arc::ptr_eq(&doc.external_documents["/icons.svg"], &sprite));
        let pixels = render(&doc);
        assert_eq!(&pixels[(12 * 24 + 12) * 4..][..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn native_rasterizer_bounds_acyclic_use_reference_depth() {
        for (depth, visible) in [(8, true), (2_000, false)] {
            let mut source = String::from("<svg width='1' height='1'><defs>");
            for index in 0..depth {
                source.push_str(&format!(
                    "<g id='n{index}'><use href='#n{}'/></g>",
                    index + 1
                ));
            }
            source.push_str(&format!("<rect id='n{depth}' width='1' height='1' fill='red'/></defs><use href='#n0'/></svg>"));
            let pixels = rasterize_svg_to_rgba(&source, 1, 1).unwrap();
            assert_eq!(pixels[3] > 0, visible, "reference depth={depth}");
        }
    }

    #[test]
    fn native_rasterizer_shares_use_work_budget_and_resets_each_raster() {
        let mut source = String::from(
            "<svg width='1' height='1'><defs><rect id='n0' width='1' height='1' fill='red'/>",
        );
        for index in 1..24 {
            source.push_str(&format!(
                "<g id='n{index}'><use href='#n{}'/><use href='#n{}'/></g>",
                index - 1,
                index - 1
            ));
        }
        source.push_str("</defs><use href='#n23'/></svg>");
        let doc = parse_svg_document(&source).unwrap();
        let mut ids = HashMap::new();
        collect_id_nodes(&doc.root, &mut ids);
        for masked in [false, true] {
            let mut state = PaintState::default();
            state.viewport_width = 1.0;
            state.viewport_height = 1.0;
            state.remaining_nodes.set(128);
            if masked {
                // A mask gets independent styling but must retain the caller's work budget.
                let mask_doc = parse_svg_document(
                    "<svg><mask id='m'><use href='#n23'/></mask><rect width='1' height='1'/></svg>",
                )
                .unwrap();
                let mut mask_ids = ids.clone();
                collect_id_nodes(&mask_doc.root, &mut mask_ids);
                state.mask = Some("url(#m)".into());
                svg_mask_for_node(
                    &mask_doc.root.children[1],
                    &state,
                    1,
                    1,
                    Transform::identity(),
                    &mask_ids,
                    &[],
                    &mut Vec::new(),
                    &mut Vec::new(),
                    None,
                );
                assert_eq!(state.remaining_nodes.get(), 0);
            } else {
                let mut pixmap = Pixmap::new(1, 1).unwrap();
                paint_node(
                    &doc.root,
                    &mut pixmap,
                    state.clone(),
                    Transform::identity(),
                    &ids,
                    &[],
                    &mut Vec::new(),
                    &mut Vec::new(),
                    None,
                    true,
                    None,
                );
                assert_eq!(state.remaining_nodes.get(), 0);
                assert!(pixmap.data()[3] > 0);
            }
        }
        let first = rasterize_svg_to_rgba(&source, 1, 1).unwrap();
        assert!(first[3] > 0);
        assert_eq!(rasterize_svg_to_rgba(&source, 1, 1).unwrap(), first);
    }

    #[test]
    fn gradient_inheritance_bounds_cycles_and_long_acyclic_chains() {
        let doc = parse_svg_document(
            "<svg><linearGradient id='a' href='#b'/><linearGradient id='b' href='#a'/></svg>",
        )
        .unwrap();
        let mut ids = HashMap::new();
        collect_id_nodes(&doc.root, &mut ids);
        assert_eq!(
            inherited_server_attr(&doc.root.children[0], "x1", &ids),
            None
        );
        let mut source = String::from("<svg>");
        for index in 0..2_000 {
            source.push_str(&format!(
                "<linearGradient id='g{index}' href='#g{}'/>",
                index + 1
            ));
        }
        source.push_str("<linearGradient id='g2000' x1='25%'><stop offset='0' stop-color='red'/></linearGradient></svg>");
        let doc = parse_svg_document(&source).unwrap();
        let mut ids = HashMap::new();
        collect_id_nodes(&doc.root, &mut ids);
        // An acyclic `href` chain is followed to its end, however long
        // (SVG 2 §14.2.3; only a cycle is an error).
        assert_eq!(
            inherited_server_attr(&doc.root.children[0], "x1", &ids),
            Some("25%".into())
        );
        assert_eq!(
            inherited_server_attr(&doc.root.children[1_999], "x1", &ids),
            Some("25%".into())
        );
        assert_eq!(
            gradient_stops(
                &doc.root.children[0],
                &PaintState::default(),
                &ids,
                &[],
                &mut Vec::new()
            )
            .len(),
            1
        );
        assert_eq!(
            gradient_stops(
                &doc.root.children[1_999],
                &PaintState::default(),
                &ids,
                &[],
                &mut Vec::new()
            )
            .len(),
            1
        );
    }

    /// The gradient `href` walk is a loop with a visited set: a 10000-link
    /// chain paints its last template's stops on a 2 MiB thread.
    #[test]
    fn gradient_href_chain_of_10000_links_paints_on_a_2_mib_thread() {
        let mut source = String::from("<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><defs>");
        for index in 0..10_000 {
            source.push_str(&format!("<linearGradient id='g{index}' href='#g{}'/>", index + 1));
        }
        source.push_str("<linearGradient id='g10000'><stop offset='0' stop-color='lime'/>\
            <stop offset='1' stop-color='lime'/></linearGradient></defs>\
            <rect width='4' height='4' fill='url(#g0)'/></svg>");
        let pixels = std::thread::Builder::new().stack_size(2 << 20)
            .spawn(move || rasterize_svg_to_rgba(&source, 4, 4).unwrap())
            .unwrap().join().expect("no stack overflow");
        assert_eq!(&pixels[..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn intrinsic_raster_matches_explicit_size_for_fractional_dimensions() {
        let svg = r#"<svg width="2.5" height="1.5" xmlns="http://www.w3.org/2000/svg"><rect width="1.5" height="1" fill="red"/></svg>"#;
        let (intrinsic, width, height) = rasterize_svg_intrinsic(svg).expect("intrinsic raster");
        assert_eq!((width, height), (3, 2));
        assert_eq!(
            intrinsic,
            rasterize_svg_to_rgba(svg, width, height).expect("explicit raster")
        );
    }

    fn has_painted_pixel(data: &[u8]) -> bool {
        data.chunks_exact(4).any(|p| p[3] != 0)
    }

    fn painted_at(data: &[u8], width: usize, x: usize, y: usize) -> bool {
        let i = (y * width + x) * 4;
        data.get(i + 3).copied().unwrap_or(0) != 0
    }

    fn alpha_at(data: &[u8], width: usize, x: usize, y: usize) -> u8 {
        let i = (y * width + x) * 4;
        data.get(i + 3).copied().unwrap_or(0)
    }

    fn rgba_at(data: &[u8], width: usize, x: usize, y: usize) -> (u8, u8, u8, u8) {
        let i = (y * width + x) * 4;
        (
            data.get(i).copied().unwrap_or(0),
            data.get(i + 1).copied().unwrap_or(0),
            data.get(i + 2).copied().unwrap_or(0),
            data.get(i + 3).copied().unwrap_or(0),
        )
    }

    fn painted_in(data: &[u8], width: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
        for y in y0..y1 {
            for x in x0..x1 {
                if painted_at(data, width, x, y) {
                    return true;
                }
            }
        }
        false
    }

    fn painted_bounds(data: &[u8], width: usize) -> Option<(usize, usize, usize, usize)> {
        let height = data.len() / 4 / width;
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for y in 0..height {
            for x in 0..width {
                if painted_at(data, width, x, y) {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        (min_x != usize::MAX).then_some((min_x, min_y, max_x, max_y))
    }

    #[test]
    fn svg_bidi_helpers_apply_overrides_and_the_base_direction() {
        // textPath places characters one by one: RLO reverses them even in
        // a left-to-right chunk, and the control itself is dropped (WPT
        // svg/text/reftests/rtl-text-path).
        assert_eq!(svg_visual_chars("\u{202e}abc", Direction::LTR), "cba");
        assert_eq!(svg_visual_chars("abc", Direction::LTR), "abc");
        // The shaper gets level runs in visual order, each forced to its
        // direction: running UAX #9 again (as the shaper does, paragraph
        // level from the text) keeps that order (WPT
        // svg/text/reftests/text-bidi-controls-anchors-1/-2 strings).
        assert_eq!(svg_shaping_text("abc", Direction::LTR), "abc");
        let reshaped = |text: &str, direction: Direction| {
            let shaped = svg_shaping_text(text, direction).into_owned();
            let info = unicode_bidi::BidiInfo::new(&shaped, None);
            let para = &info.paragraphs[0];
            info.reorder_line(para, para.range.clone()).chars().filter(|ch| !is_bidi_control(*ch)).collect::<String>()
        };
        for direction in [Direction::LTR, Direction::RTL] {
            for text in ["Start Anchor", "\u{202b}Start Anchor\u{202c}", "\u{202b}Start\u{202c} Anchor",
                "Start \u{202b}Anchor\u{202c}", "\u{202e}Start Anchor\u{202c}", "\u{202e}Start\u{202c} Anchor",
                "Start \u{202e}Anchor\u{202c}", "a\u{5d0}\u{5d1} 12 b", "\u{5d0} abc \u{5d1}"] {
                assert_eq!(reshaped(text, direction), svg_visual_chars(text, direction), "{text:?} {direction:?}");
            }
        }
        assert_eq!(svg_visual_chars("Start \u{202e}Anchor\u{202c}", Direction::LTR), "Start rohcnA");
        assert_eq!(svg_visual_chars("\u{202b}Start\u{202c} Anchor", Direction::RTL), "Anchor Start");
        assert_eq!(svg_visual_chars("\u{202e}Start\u{202c} Anchor", Direction::RTL), "Anchor tratS");
        assert_eq!(text_length_extra_spacing("\u{202e}ab\u{202c}", 10.0, Some(20.0)), 10.0);
    }

    #[test]
    fn non_invertible_gradient_transform_has_no_shader() {
        let doc = parse_svg_document(r#"<svg><linearGradient id="g" gradientTransform="scale(0)"><stop stop-color="red"/><stop offset="1" stop-color="red"/></linearGradient></svg>"#).unwrap();
        let mut ids = HashMap::new();
        collect_id_nodes(&doc.root, &mut ids);
        assert!(gradient_transform(&doc.root.children[0], &ids, &PaintState::default(), &[], None).is_none());
        let data = rasterize_svg_to_rgba(r#"<svg width="20" height="20"><linearGradient id="g" gradientTransform="scale(0)"><stop stop-color="red"/><stop offset="1" stop-color="red"/></linearGradient><rect width="20" height="20" fill="url(#g) rgb(0, 128, 0)"/></svg>"#, 20, 20).unwrap();
        let (r, g, _, _) = rgba_at(&data, 20, 10, 10);
        assert!(r < 40 && g > 100, "native path falls back: {r},{g}");
    }

    #[test]
    fn stroke_join_reach_bounds_miters_within_the_limit() {
        let mut square = PathBuilder::new();
        square.push_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, 10.0, 10.0).unwrap());
        let square = square.finish().unwrap();
        let reach = stroke_join_reach(&square, LineJoin::Miter, LineCap::Butt, 4.0);
        assert!((reach - std::f32::consts::SQRT_2).abs() < 1e-4, "right angles: {reach}");
        assert_eq!(stroke_join_reach(&square, LineJoin::Round, LineCap::Butt, 4.0), 1.0);
        assert_eq!(stroke_join_reach(&square, LineJoin::Miter, LineCap::Butt, 1.2), 1.0, "bevelled past the limit");
        let mut spike = PathBuilder::new();
        spike.move_to(0.0, 0.0);
        spike.line_to(100.0, 10.0);
        spike.line_to(0.0, 20.0);
        let spike = spike.finish().unwrap();
        let reach = stroke_join_reach(&spike, LineJoin::Miter, LineCap::Butt, 1000.0);
        assert!(reach > 9.0 && reach < 11.0, "a ~11.4° spike mitres ~10 half widths out: {reach}");
        assert_eq!(stroke_join_reach(&spike, LineJoin::MiterClip, LineCap::Butt, 4.0), 4.0, "clipped at the limit");
    }

    #[test]
    fn svg_directional_text_reorders_rtl_runs() {
        let text = "abc אבג";
        let ltr = svg_directional_text(text, Direction::LTR);
        let rtl = svg_directional_text(text, Direction::RTL);
        assert_eq!(ltr.as_ref(), text);
        assert_ne!(rtl.as_ref(), text);
        assert_eq!(rtl.chars().count(), text.chars().count());
    }

    #[test]
    fn native_rasterizer_paints_rect() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#,
            10,
            10,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_paints_basic_path() {
        let data = rasterize_svg_to_rgba(
            r##"<svg viewBox="0 0 10 10"><path d="M1 1 L9 1 L9 9 Z" fill="#00ff00"/></svg>"##,
            10,
            10,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_preserves_viewbox_empty_space_for_inline_icon() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="20" viewBox="0 0 20 20"><path d="M7.16016 13.825L10.9768 10L7.16016 6.175L8.33516 5L13.3352 10L8.33516 15L7.16016 13.825Z"/></svg>"#,
            18,
            18,
        )
        .unwrap();
        let mut left_alpha = 0u32;
        let mut right_alpha = 0u32;
        for y in 0..18usize {
            for x in 0..6usize {
                left_alpha += data[(y * 18 + x) * 4 + 3] as u32;
            }
            for x in 7..18usize {
                right_alpha += data[(y * 18 + x) * 4 + 3] as u32;
            }
        }
        assert_eq!(left_alpha, 0, "viewBox left bearing was cropped away");
        assert!(right_alpha > 0, "chevron path did not paint");
    }

    #[test]
    fn native_rasterizer_paints_filled_child_under_group_clip_when_root_fill_none() {
        let data = rasterize_svg_to_rgba(
            r##"<svg fill="none" viewBox="0 0 20 10">
                <g clip-path="url(#a)">
                    <path fill="#000" d="M0 0h20v10H0z"/>
                </g>
                <defs><clipPath id="a"><path fill="#fff" d="M0 0h20v10H0z"/></clipPath></defs>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_applies_group_transform() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="10"><g transform="translate(10,0)"><rect width="5" height="5"/></g></svg>"#,
            20,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 20, 2, 2));
        assert!(painted_at(&data, 20, 12, 2));
    }

    #[test]
    fn native_rasterizer_composites_group_opacity_as_one_layer() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="10"><g opacity="0.5"><rect x="2" y="2" width="8" height="6" fill="black"/><rect x="6" y="2" width="8" height="6" fill="black"/></g></svg>"#,
            20,
            10,
        )
        .unwrap();
        assert!((110..=145).contains(&alpha_at(&data, 20, 7, 5)));
    }

    #[test]
    fn native_rasterizer_resolves_percentage_shape_lengths_against_viewport() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="10"><rect width="50%" height="100%" fill="black"/></svg>"#,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 5, 5));
        assert!(!painted_at(&data, 20, 15, 5));
    }

    #[test]
    fn native_rasterizer_applies_nested_svg_viewport_and_viewbox() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="30" height="10"><svg x="10" y="0" width="10" height="10" viewBox="0 0 20 20"><rect width="40" height="20" fill="black"/></svg></svg>"#,
            30,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 30, 5, 5));
        assert!(painted_at(&data, 30, 12, 5));
        assert!(!painted_at(&data, 30, 22, 5));
    }

    #[test]
    fn native_rasterizer_honors_nested_svg_overflow_visible() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="30" height="10"><svg x="10" y="0" width="10" height="10" overflow="visible"><rect width="20" height="10" fill="black"/></svg></svg>"#,
            30,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 30, 5, 5));
        assert!(painted_at(&data, 30, 12, 5));
        assert!(painted_at(&data, 30, 22, 5));
    }

    #[test]
    fn native_rasterizer_paints_smooth_curves_and_arcs() {
        let data = rasterize_svg_to_rgba(
            r#"<svg viewBox="0 0 20 20"><path d="M2 10 C4 2 8 2 10 10 S16 18 18 10 M2 18 A4 4 0 0 1 10 18" fill="none" stroke="black" stroke-width="1"/></svg>"#,
            20,
            20,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_accepts_stroke_presentation_attributes() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="20"><path d="M2 2 L18 2 L18 18" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" stroke-dasharray="2 2"/></svg>"#,
            20,
            20,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn non_scaling_stroke_is_invariant_to_large_view_box_origins() {
        let raster = |origin, path_x| {
            rasterize_svg_to_rgba(&format!(
                "<svg width='618' height='344' viewBox='{origin} 0 90 0.375' preserveAspectRatio='none'>\
                    <path fill='none' stroke='black' vector-effect='non-scaling-stroke' d='M {path_x} .1 v .15'/>\
                </svg>"
            ), 618, 344).unwrap()
        };
        let normalized = raster(0, 72);
        assert!(painted_at(&normalized, 618, 494, 140));
        assert!(raster(2_172_660, 2_172_732) == normalized, "positive viewBox origin");
        assert!(raster(-2_172_660, -2_172_588) == normalized, "negative viewBox origin");
    }

    #[test]
    fn solid_path_fill_and_device_stroke_preserve_large_view_box_placement() {
        let raster = |origin, stroke| {
            let left = origin + 68;
            rasterize_svg_to_rgba(&format!(
                "<svg width='618' height='344' viewBox='{origin} 0 90 0.375' preserveAspectRatio='none'>\
                    <path fill='lime' {stroke} d='M {left} .03 h 9 v .05 h -9 Z'/>\
                </svg>"
            ), 618, 344).unwrap()
        };
        let fill_only = raster(0, "");
        assert!(painted_at(&fill_only, 618, 510, 44));
        assert!(!painted_at(&fill_only, 618, 450, 44));
        for stroke in [
            "",
            "stroke='green' stroke-width='2' vector-effect='non-scaling-stroke'",
            "stroke='green' stroke-width='2' vector-effect='non-scaling-stroke' paint-order='stroke'",
        ] {
            let normalized = raster(0, stroke);
            assert_eq!(normalized == fill_only, stroke.is_empty(), "{stroke}");
            for origin in [-2_172_660, 2_172_660] {
                assert!(raster(origin, stroke) == normalized, "viewBox x {origin} with {stroke}");
            }
        }
    }

    #[test]
    fn markers_share_large_view_box_placement_with_solid_paths() {
        let raster = |origin, stroke, marker_fill, paint_order| {
            let x = origin + 72;
            rasterize_svg_to_rgba(&format!(
                "<svg width='618' height='344' viewBox='{origin} 0 90 0.375' preserveAspectRatio='none'>\
                    <defs><marker id='end' markerUnits='userSpaceOnUse' markerWidth='2' markerHeight='.02' refX='1' refY='.01'>\
                        <rect width='2' height='.02' fill='{marker_fill}'/>\
                    </marker></defs>\
                    <path fill='none' stroke='{stroke}' stroke-width='2' vector-effect='non-scaling-stroke'\
                        d='M {x} .03 v .06' marker-end='url(#end)' paint-order='{paint_order}'/>\
                </svg>"
            ), 618, 344).unwrap()
        };
        for (stroke, marker_fill, paint_order) in [
            ("none", "blue", "normal"),
            ("green", "blue", "normal"),
            ("purple", "context-stroke", "normal"),
            ("green", "blue", "markers"),
        ] {
            let normalized = raster(0, stroke, marker_fill, paint_order);
            assert!(painted_at(&normalized, 618, 493, 82));
            for origin in [-2_172_660, 2_172_660] {
                assert!(raster(origin, stroke, marker_fill, paint_order) == normalized,
                    "viewBox x {origin}, stroke {stroke}, marker {marker_fill}, order {paint_order}");
            }
        }
    }

    #[test]
    fn native_rasterizer_honors_non_scaling_stroke() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="100" height="100" viewBox="0 0 10 10"><line x1="1" y1="5" x2="9" y2="5" stroke="black" stroke-width="2" vector-effect="non-scaling-stroke"/></svg>"#,
            100,
            100,
        )
        .unwrap();
        assert!(painted_at(&data, 100, 50, 50));
        assert!(!painted_at(&data, 100, 50, 42));
    }

    #[test]
    fn native_rasterizer_resolves_defs_use_references() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><rect id="r" width="5" height="5" fill="#000"/></defs><use href="#r" x="10"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 20, 2, 2));
        assert!(painted_at(&data, 20, 12, 2));
    }

    #[test]
    fn native_rasterizer_scales_symbol_use_viewbox_to_use_viewport() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><symbol id="s" viewBox="0 0 100 50"><rect width="100" height="50" fill="black"/></symbol></defs><use href="#s" x="5" y="2" width="10" height="5"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 20, 3, 4));
        assert!(painted_at(&data, 20, 10, 4));
        assert!(!painted_at(&data, 20, 17, 4));
    }

    #[test]
    fn wrapped_mixed_svg_orientation_groups_graphemes_and_keeps_bidi_fallback() {
        let state = PaintState { vertical_upright: true, ..PaintState::default() };
        assert_eq!(wrapped_mixed_orientation_runs("漢\u{fe00}AV\u{0301}字", &state).unwrap(),
            [("漢\u{fe00}", true), ("AV\u{0301}", false), ("字", true)]);
        for text in ["漢字", "AV", "漢אב字", "漢\u{202e}AV字"] {
            assert!(wrapped_mixed_orientation_runs(text, &state).is_none(), "{text}");
        }
    }

    #[test]
    fn wrapped_mixed_orientation_uses_projected_document_line() {
        let markup = "<!doctype html><style>text { font: 32px FreeSans, sans-serif; writing-mode: vertical-rl; inline-size: 200px; font-kerning: normal }</style><svg id='svg' width='230' height='200'><text id='sample' x='65' y='20'>漢AVAV字</text></svg>";
        let mut renderer = crate::Renderer::new();
        let document = renderer.load_html_vp(markup, 800.0, 600.0);
        let id = document.get_element_by_id("sample").unwrap();
        let dom = document.get_box_by_id(document.get_element_by_id("svg").unwrap()).unwrap();
        let svg = dom.svg_document.as_deref().unwrap();
        let line = svg.text_lines.get(&id).expect("projected mixed SVG line");
        assert_eq!(line.lines.len(), 1);
        assert_eq!(line.lines[0].segments, [(id, String::from("漢AVAV字"))]);
        let text = &line.lines[0].segments[0].1;
        with_element_paint_state(&document, id, |node, state, _, _, dom, _| {
            let mut state = state.clone();
            state.vertical_upright = vertical_text_upright(node, dom);
            state.vertical_all_upright = state.vertical_upright && dom
                .is_some_and(|dom| dom.style.text.text_orientation == crate::types::TextOrientation::Upright);
            assert_eq!(state.font_kerning, webcanvas::canvas::FontKerning::Normal);
            assert_eq!(wrapped_mixed_orientation_runs(text, &state).expect("projected sideways shaping runs"),
                [("漢", true), ("AVAV", false), ("字", true)]);
            let kern = cosmic_text::FeatureTag::new(b"kern");
            let vkrn = cosmic_text::FeatureTag::new(b"vkrn");
            let feature = |state: &PaintState, tag| state.font_features.as_deref().and_then(|features|
                features.features.iter().find(|feature| feature.tag == tag).map(|feature| feature.value));
            let mut sideways = wrapped_sideways_kerning_state(&state).expect("explicit normal kerning");
            assert_eq!((feature(&state, kern), feature(&state, vkrn)), (Some(0), Some(1)));
            assert_eq!((feature(&sideways, kern), feature(&sideways, vkrn)), (Some(1), None));

            // The native font fixture has measurable horizontal pair adjustment.
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            state.font_family = "Rune Cache Fixture".into();
            sideways.font_family = state.font_family.clone();
            let upright = svg_kerning_width(&mut fonts, &state, 1.0);
            let horizontal = svg_kerning_width(&mut fonts, &sideways, 1.0);
            assert!(horizontal + 1.0 < upright, "{horizontal} vs {upright}");

            apply_paint_attr(&mut state, "font-feature-settings", "'kern' 0, 'liga' 1");
            let sideways = wrapped_sideways_kerning_state(&state).unwrap();
            assert_eq!((feature(&sideways, kern), feature(&sideways, vkrn)), (Some(0), None));
            assert_eq!(feature(&sideways, cosmic_text::FeatureTag::new(b"liga")), Some(1));
            Some(())
        }).expect("paint state for projected mixed SVG line");
    }

    #[test]
    fn svg_image_css_auto_suppresses_only_the_specified_numeric_axis() {
        let document = parse_svg_document("<svg><style>.intrinsic { width:auto; height:auto }</style><image id='sheet' class='intrinsic' width='128' height='128'/><image id='inline' width='128' height='128' style='height:AuTo'/><image id='plain' width='128' height='128'/></svg>").unwrap();
        let mut ids = HashMap::new();
        collect_id_nodes(&document.root, &mut ids);
        let styles = collect_style_rules(&document.root);
        for (id, dimensions) in [("sheet", (None, None)), ("inline", (Some(128.0), None)),
            ("plain", (Some(128.0), Some(128.0)))]
        {
            let image = ids[id];
            let state = state_for_node(image, PaintState::default(), &styles, &[&document.root], None);
            assert_eq!((attr_length(image, "width", LengthAxis::X, &state),
                attr_length(image, "height", LengthAxis::Y, &state)), dimensions, "{id}");
        }
    }

    #[test]
    fn svg_vector_auto_image_uses_natural_dimensions_and_viewbox_ratio() {
        let cases = [
            ("viewBox='0 0 400 100'", (300.0, 75.0)),
            ("width='200' viewBox='0 0 400 100'", (200.0, 50.0)),
            ("height='100' viewBox='0 0 400 100'", (400.0, 100.0)),
            ("width='200' height='100' viewBox='0 0 400 100'", (200.0, 100.0)),
        ];
        for (attributes, dimensions) in cases {
            let svg = parse_svg_document(&format!("<svg {attributes}/>")).unwrap();
            let natural = super::super::geometry::natural_dimensions(&svg);
            assert_eq!(svg_vector_image_used_size((None, None), natural), dimensions, "{attributes}");
        }
    }

    #[test]
    fn native_rasterizer_preserves_image_aspect_ratio_by_default() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="20"><image width="20" height="20" href="data:image/svg+xml;base64,PHN2ZyB3aWR0aD0iMiIgaGVpZ2h0PSIxIj48cmVjdCB3aWR0aD0iMiIgaGVpZ2h0PSIxIiBmaWxsPSJibGFjayIvPjwvc3ZnPg=="/></svg>"##,
            20,
            20,
        )
        .unwrap();
        assert_eq!(alpha_at(&data, 20, 10, 2), 0);
        assert!(painted_at(&data, 20, 10, 10));
        assert_eq!(alpha_at(&data, 20, 10, 18), 0);
    }

    #[test]
    fn inline_dom_preserves_masked_gradient_paint() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(
            r##"<style>
            body { margin:0; background:white; --accent:#21a839 }
            svg { display:block }
            </style><svg width="20" height="10"><defs>
            <linearGradient id="g"><stop stop-color="var(--accent)"/>
            <stop offset="1" stop-color="var(--accent)"/></linearGradient>
            <mask id="m"><rect width="10" height="10" fill="white"/></mask>
            </defs><rect width="20" height="10" style="fill:url(#g);mask:url(#m)"/>
            </svg>"##,
            20.0,
            10.0,
        );
        let mut pixmap = Pixmap::new(20, 10).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let left = pixmap.pixel(5, 5).unwrap();
        assert!(
            left.green() > 140 && left.red() < 80 && left.blue() < 90,
            "DOM gradient pixel was {left:?}"
        );
        assert_eq!(
            pixmap.pixel(15, 5).unwrap(),
            PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap()
        );
    }

    #[test]
    fn native_rasterizer_masks_gradient_sparkline_with_inherited_variables() {
        let source = r##"<svg width="155" height="30"><defs>
            <linearGradient id="g" x1="0" x2="0" y1="1" y2="0">
              <stop offset="0%" stop-color="var(--low)"/>
              <stop offset="50%" stop-color="var(--high)"/>
            </linearGradient>
            <mask id="m" x="0" y="0" width="155" height="28">
              <polyline transform="translate(0,28) scale(1,-1)"
                points="0,1 30,2 60,19 90,11 120,8 153,12"
                fill="transparent" stroke="#8cc665" stroke-width="2"/>
            </mask></defs><g transform="translate(0,-2)">
            <rect y="-2" width="155" height="30"
              style="stroke:none;fill:url(#g);mask:url(#m)"/>
            </g></svg>"##;
        let props = crate::types::var_map::VarMap::from([
            ("--low".into(), "#9be9a8".into()),
            ("--high".into(), "#216e39".into()),
        ]);
        let doc = parse_svg_document(source).unwrap();
        let data = rasterize_svg_document_to_rgba_with_vars(
            &doc,
            155,
            30,
            (155.0, 30.0),
            Color::BLACK,
            None,
            None,
            &props,
        )
        .unwrap();
        let painted: Vec<_> = data.chunks_exact(4).filter(|pixel| pixel[3] > 0).collect();
        assert!(painted.len() > 100, "sparkline must remain visible");
        assert!(
            painted.len() < 1000,
            "mask must not paint a solid rectangle"
        );
        assert!(
            painted
                .iter()
                .all(|pixel| pixel[1] > pixel[0] && pixel[1] > pixel[2]),
            "gradient must resolve inherited green colors, not default black"
        );
        let attributes = source.replace(
            "style=\"stroke:none;fill:url(#g);mask:url(#m)\"",
            "stroke=\"none\" fill=\"url(#g)\" mask=\"url(#m)\"",
        );
        let doc = parse_svg_document(&attributes).unwrap();
        let equivalent = rasterize_svg_document_to_rgba_with_vars(
            &doc,
            155,
            30,
            (155.0, 30.0),
            Color::BLACK,
            None,
            None,
            &props,
        )
        .unwrap();
        assert_eq!(data, equivalent);
    }

    #[test]
    fn native_rasterizer_source_alpha_has_black_rgb_and_preserves_alpha() {
        let mut input = Pixmap::new(256, 1).unwrap();
        for (alpha, pixel) in input.pixels_mut().iter_mut().enumerate() {
            *pixel = PremultipliedColorU8::from_rgba(alpha as u8, 0, 0, alpha as u8).unwrap();
        }
        let source_alpha = source_alpha_pixmap(&input);
        for (alpha, pixel) in source_alpha.pixels().iter().enumerate() {
            assert_eq!(
                *pixel,
                PremultipliedColorU8::from_rgba(0, 0, 0, alpha as u8).unwrap()
            );
        }
        let data = rasterize_svg_to_rgba(
            r##"<svg width="10" height="10">
            <defs><filter id="f"><feOffset in="SourceAlpha"/></filter></defs>
            <rect width="10" height="10" fill="red" filter="url(#f)"/></svg>"##,
            10,
            10,
        )
        .unwrap();
        assert_eq!(rgba_at(&data, 10, 5, 5), (0, 0, 0, 255));
    }

    #[test]
    fn native_rasterizer_morphology_defaults_to_erode_not_dilate() {
        let mut input = Pixmap::new(5, 5).unwrap();
        for y in 1..4 {
            for x in 1..4 {
                input.pixels_mut()[y * 5 + x] =
                    PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap();
            }
        }
        let render = |operator| {
            let source = format!("<svg><feMorphology radius='1' {operator}/></svg>");
            let doc = parse_svg_document(&source).unwrap();
            morphology_filter_pixmap(&input, &doc.root.children[0], &PaintState::default())
        };
        let default = render("");
        assert_eq!(default.data(), render("operator='erode'").data());
        assert_eq!(default.pixel(2, 2).unwrap().alpha(), 255);
        assert_eq!(default.pixel(1, 1).unwrap().alpha(), 0);
        assert_eq!(
            render("operator='dilate'").pixel(0, 0).unwrap().alpha(),
            255
        );
    }

    #[test]
    fn morphology_nonpositive_radius_on_either_axis_preserves_exact_input() {
        let mut input = Pixmap::new(7, 5).unwrap();
        for (index, pixel) in input.pixels_mut().iter_mut().enumerate() {
            let alpha = (index * 47 % 256) as u8;
            *pixel =
                PremultipliedColorU8::from_rgba(alpha / 2, alpha / 3, alpha / 4, alpha).unwrap();
        }
        for radius in ["0 3", "3 0", "-1 3", "3 -1"] {
            for operator in ["erode", "dilate"] {
                let source =
                    format!("<svg><feMorphology radius='{radius}' operator='{operator}'/></svg>");
                let doc = parse_svg_document(&source).unwrap();
                let result =
                    morphology_filter_pixmap(&input, &doc.root.children[0], &PaintState::default());
                assert_eq!(
                    result.data(),
                    input.data(),
                    "radius={radius} operator={operator}"
                );
            }
        }
    }

    #[test]
    fn css_gradient_transform_translation_uses_css_pixel_lengths() {
        let render = |css, gradient| {
            let mut renderer = crate::Renderer::new();
            let html = format!(
                "<!doctype html><style>body {{ margin: 0 }} {css}</style>
                <svg width='125' height='85'>
                    <defs><linearGradient id='g' {gradient}>
                        <stop stop-color='red'/><stop offset='1' stop-color='blue'/>
                    </linearGradient></defs>
                    <rect y='10' width='100' height='60' fill='url(#g)'/>
                </svg>"
            );
            let mut doc = renderer.load_html_vp(&html, 125.0, 85.0);
            let mut pixmap = Pixmap::new(125, 85).unwrap();
            renderer.render(&mut doc, &mut pixmap, 1.0);
            pixmap
        };
        let actual = render("#g { transform: translate(-25px, 0) scale(2, 1) }", "");
        let expected = render("", "gradientUnits='userSpaceOnUse' x2='1'
            gradientTransform='translate(-25 0) scale(200 60)'");
        assert!(expected.pixel(20, 40).unwrap().red() > expected.pixel(95, 40).unwrap().red());
        assert!(actual.data() == expected.data(), "CSS translation must keep its CSS-pixel distance");
    }

    #[test]
    fn gradient_fills_keep_their_author_coordinates_at_large_view_box_origins() {
        let raster = |origin| {
            let x = origin + 68;
            let end = x + 9;
            let center = x + 4;
            let translation = -9.5 - 0.125 * f64::from(origin);
            let stops = "<stop stop-color='red'/><stop offset='1' stop-color='blue'/>";
            rasterize_svg_to_rgba(&format!(
                "<svg width='618' height='344' viewBox='{origin} 0 90 .375' preserveAspectRatio='none'>
                    <defs>
                        <linearGradient id='box' gradientTransform='translate(.125 0)'>{stops}</linearGradient>
                        <linearGradient id='user' gradientUnits='userSpaceOnUse' x1='{x}' x2='{end}'
                            y1='0' y2='0'>{stops}</linearGradient>
                        <linearGradient id='mapped' gradientUnits='userSpaceOnUse' x1='{x}' x2='{end}'
                            y1='0' y2='0' gradientTransform='matrix(1.125 0 0 1 {translation} 0)'>{stops}</linearGradient>
                        <radialGradient id='radial' gradientUnits='userSpaceOnUse'
                            cx='{center}' cy='.335' r='5'>{stops}</radialGradient>
                    </defs>
                    <path d='M {x} .03 h 9 v .05 h -9 Z' fill='url(#box)'/>
                    <path d='M {x} .13 h 9 v .05 h -9 Z' fill='url(#user)'/>
                    <path d='M {x} .23 h 9 v .05 h -9 Z' fill='url(#mapped)'/>
                    <path d='M {x} .31 h 9 v .05 h -9 Z' fill='url(#radial)'/>
                </svg>"
            ), 618, 344).unwrap()
        };
        let normalized = raster(0);
        for y in [50, 140, 235, 307] {
            assert!(painted_at(&normalized, 618, 495, y));
        }
        let transformed_row = 235 * 618 * 4;
        assert_ne!(normalized[transformed_row + 475 * 4], normalized[transformed_row + 515 * 4]);
        for origin in [-2_172_660, 2_172_660] {
            assert!(raster(origin) == normalized, "gradient registration at root x {origin}");
        }
    }

    #[test]
    fn bounding_box_gradient_transforms_and_focus_match_user_space() {
        let render = |gradient| rasterize_svg_to_rgba(&format!(
            "<svg width='240' height='120'>
                <defs>{gradient}</defs>
                <rect x='20' y='20' width='200' height='80' fill='url(#g)'/>
            </svg>"
        ), 240, 120).unwrap();
        let stops = "<stop stop-color='red'/><stop offset='1' stop-color='blue'/>";
        let linear = |attrs| format!("<linearGradient id='g' {attrs}>{stops}</linearGradient>");
        let radial = |attrs| format!("<radialGradient id='g' {attrs}>{stops}</radialGradient>");
        let bbox_linear = render(linear("gradientTransform='translate(.25 0)'"));
        let user_linear = render(linear(
            "gradientUnits='userSpaceOnUse' x2='1' gradientTransform='translate(70 20) scale(200 80)'",
        ));
        assert!(painted_at(&user_linear, 240, 120, 60));
        assert!(bbox_linear == user_linear, "the transform acts in normalized box space");

        let bbox_radial = render(radial("cx='.75' cy='.5'"));
        let user_radial = render(radial(
            "gradientUnits='userSpaceOnUse' cx='.75' cy='.5' fx='.75' fy='.5' r='.5'
             gradientTransform='translate(20 20) scale(200 80)'",
        ));
        assert!(painted_at(&user_radial, 240, 120, 60));
        assert!(bbox_radial == user_radial, "the radial circle maps to an ellipse with the same focal point");
    }

    #[test]
    fn user_space_gradient_percentages_and_defaults_follow_viewport_axes() {
        let cases = [
            ("0 0 0.5 0.25", "linearGradient", "", "x2='0.5'"),
            ("0 0 20 140", "radialGradient", "fx='20%' fy='30%' fr='10%'",
                "cx='10' cy='70' r='50' fx='4' fy='42' fr='10'"),
            ("0 0 20 140", "radialGradient", "cx='25%' cy='25%' r='40%'",
                "cx='5' cy='35' r='40' fx='5' fy='35'"),
        ];
        for (viewbox, tag, authored, absolute) in cases {
            let paint = |attributes| {
                let svg = format!(r#"<svg width="40" height="40" viewBox="{viewbox}" preserveAspectRatio="none">
                    <{tag} id="g" gradientUnits="userSpaceOnUse" {attributes}>
                        <stop stop-color="green"/><stop offset="1" stop-color="blue"/>
                    </{tag}><rect width="100%" height="100%" fill="url(#g)"/></svg>"#);
                rasterize_svg_to_rgba(&svg, 40, 40).unwrap()
            };
            let actual = paint(authored);
            let reference = paint(absolute);
            assert_eq!(actual, reference, "{tag} {viewbox} {authored}");
            assert!(actual.chunks_exact(4).any(|pixel| pixel[3] == 255));
        }
    }

    #[test]
    fn native_rasterizer_resolves_linear_gradient_paint() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><linearGradient id="g"><stop offset="0%" stop-color="red"/><stop offset="100%" stop-color="blue"/></linearGradient></defs><rect width="20" height="10" fill="url(#g)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_applies_stylesheet_rules_to_gradient_stops() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <style>.hot { stop-color: rgb(255, 0, 0); stop-opacity: 1 }</style>
                <defs><linearGradient id="g"><stop class="hot" offset="0%"/><stop offset="100%" stop-color="blue"/></linearGradient></defs>
                <rect width="20" height="10" fill="url(#g)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 1, 5);
        assert!(
            r > 150 && g < 80 && b < 120 && a > 200,
            "gradient stop pixel was {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_resolves_radial_gradient_paint() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="20"><defs><radialGradient id="g"><stop offset="0%" stop-color="white"/><stop offset="100%" stop-color="black"/></radialGradient></defs><circle cx="10" cy="10" r="8" fill="url(#g)"/></svg>"##,
            20,
            20,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_applies_internal_style_rules() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="10" height="10"><style>.hot { fill: red; }</style><rect class="hot" width="10" height="10"/></svg>"#,
            10,
            10,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_matches_svg_functional_selector_pseudos() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="30" height="10"><style>rect:not(.skip){fill:black}:is(circle,.target){fill:black}</style><rect class="skip" width="10" height="10" fill="none"/><rect x="10" width="10" height="10" fill="none"/><circle class="target" cx="25" cy="5" r="5" fill="none"/></svg>"#,
            30,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 30, 5, 5));
        assert!(painted_at(&data, 30, 15, 5));
        assert!(painted_at(&data, 30, 25, 5));
    }

    #[test]
    fn native_rasterizer_matches_svg_sibling_selectors() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="40" height="10"><style>.start + rect{fill:black}.start ~ circle{fill:black}</style><rect class="start" width="10" height="10" fill="none"/><rect x="10" width="10" height="10" fill="none"/><rect x="20" width="10" height="10" fill="none"/><circle cx="35" cy="5" r="5" fill="none"/></svg>"#,
            40,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 40, 5, 5));
        assert!(painted_at(&data, 40, 15, 5));
        assert!(!painted_at(&data, 40, 25, 5));
        assert!(painted_at(&data, 40, 35, 5));
    }

    #[test]
    fn native_rasterizer_matches_svg_structural_pseudos() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="60" height="10"><style>rect:first-of-type{fill:black}rect:nth-child(4){fill:black}circle:last-of-type{fill:black}</style><rect width="10" height="10" fill="none"/><circle cx="15" cy="5" r="5" fill="none"/><rect x="20" width="10" height="10" fill="none"/><circle cx="35" cy="5" r="5" fill="none"/><rect x="40" width="10" height="10" fill="none"/></svg>"#,
            60,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 60, 5, 5));
        assert!(!painted_at(&data, 60, 15, 5));
        assert!(painted_at(&data, 60, 25, 5));
        assert!(painted_at(&data, 60, 35, 5));
        assert!(!painted_at(&data, 60, 45, 5));
    }

    #[test]
    fn inline_svg_borrows_loaded_html_font_for_measurement_and_paint() {
        let mut renderer = crate::Renderer::new();
        let text = "\u{f101}\u{f102}\u{f103}";
        let html = format!(
            "<style>@font-face{{font-family:BorrowedSvgFace;src:local('webcore-test-missing')}}h2{{font-family:BorrowedSvgFace,monospace;font-size:32px;font-weight:400}}</style><h2><span>{text}</span><svg id=heading viewBox='0 0 160 48'><text x='4' y='36'>{text}</text></svg></h2>"
        );
        let document = renderer.load_html_vp(&html, 640.0, 200.0);
        let engine = renderer.layout_engine();
        assert!(engine.load_font_face_bytes(
            &crate::css::FontFaceDecl {
                family: "BorrowedSvgFace".into(),
                ..Default::default()
            },
            include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
        ));
        let html_width = engine.measure_text_cached(
            text,
            32.0,
            crate::types::FontWeight::Normal,
            crate::types::FontStyle::Normal,
            "BorrowedSvgFace,monospace",
        );
        let fonts = unsafe { &mut *engine.font_system.unwrap() };
        let dom = document
            .get_box_by_id(document.get_element_by_id("heading").unwrap())
            .unwrap();
        let svg = dom.svg_document.as_deref().unwrap();
        let styles = collect_style_rules(&svg.root);
        let root_state = state_for_node(&svg.root, PaintState::default(), &styles, &[], Some(dom));
        let text_dom = svg_dom_child(dom, 0).unwrap();
        let state = state_for_node(
            &svg.root.children[0],
            root_state,
            &styles,
            &[&svg.root],
            Some(text_dom),
        );
        let mut measurement = Pixmap::new(160, 48).unwrap();
        let mut swash = GlyphRasterCache::new();
        let svg_width = measure_text_tree_advance(
            &svg.root.children[0],
            &mut measurement,
            &state,
            &styles,
            &mut vec![&svg.root],
            fonts,
            &mut swash,
            Some(text_dom),
        );
        assert!(
            (svg_width - html_width).abs() < 0.01,
            "SVG advance {svg_width}, HTML advance {html_width}"
        );
        let actual = rasterize_svg_document_to_rgba_with_fonts(
            svg,
            160,
            48,
            (160.0, 48.0),
            Color::BLACK,
            Some(Color::BLACK),
            None,
            &dom.style.custom_props,
            Some(dom),
            None,
            Some(fonts),
            None,
        )
        .unwrap();
        let font = canvas_text_font(&state, fonts);
        let mut expected = Pixmap::new(160, 48).unwrap();
        let mut legacy = cosmic_text::SwashCache::new();
        let mut canvas = TinySkiaCanvas::with_text(&mut expected, fonts, &mut legacy);
        canvas.set_font(&font);
        canvas.set_text_baseline(TextBaseline::Alphabetic);
        canvas.set_fill_color(to_canvas_color(Color::BLACK));
        // At a whole-pixel baseline the canvas's truncated top and the SVG
        // painter's rounded baseline (`blit_line_top`) agree.
        canvas.fill_text(text, 4.0, 36.0);
        drop(canvas);
        let mismatch = actual.iter().zip(expected.data()).position(|(a, b)| a != b);
        let ink = |data: &[u8]| {
            let rows: Vec<usize> = (0..48).filter(|y| (0..160).any(|x| data[(y * 160 + x) * 4 + 3] != 0)).collect();
            let cols: Vec<usize> = (0..160).filter(|x| (0..48).any(|y| data[(y * 160 + x) * 4 + 3] != 0)).collect();
            (rows.first().copied(), rows.last().copied(), cols.first().copied(), cols.last().copied())
        };
        assert!(
            mismatch.is_none(),
            "first borrowed-font raster mismatch: {mismatch:?}; ink (top, bottom, left, right) actual {:?} expected {:?}",
            ink(&actual), ink(expected.data())
        );
        assert!(has_painted_pixel(&actual));
    }

    #[test]
    fn inline_heading_svg_inherits_font_without_changing_viewbox_scale() {
        for (width, height, baseline, label) in [
            (220, 20, 20, "Latest Articles"),
            (175, 35, 30, "Quick Hits"),
        ] {
            let mut renderer = crate::Renderer::new();
            let html = format!(
                "<style>html{{font-size:16px}}h2.h3{{font-family:'webcore-missing-svg-font-93821',monospace;font-size:2rem;font-weight:800;letter-spacing:0.03rem}}</style><h2 class=h3><svg id=heading width='{width}' height='{height}' viewBox='0 0 {width} {height}'><text fill='white' x='0' y='{baseline}'>{label}</text></svg></h2>"
            );
            let document = renderer.load_html_vp(&html, 1280.0, 820.0);
            let id = document.get_element_by_id("heading").unwrap();
            let dom = document.get_box_by_id(id).unwrap();
            let svg = dom.svg_document.as_deref().unwrap();
            assert_eq!(dom.layout.content_rect.w, width as f32);
            assert_eq!(dom.layout.content_rect.h, height as f32);
            let styles = collect_style_rules(&svg.root);
            let root_state =
                state_for_node(&svg.root, PaintState::default(), &styles, &[], Some(dom));
            let text_dom = svg_dom_child(dom, 0).unwrap();
            let text_state = state_for_node(
                &svg.root.children[0],
                root_state,
                &styles,
                &[&svg.root],
                Some(text_dom),
            );
            assert_eq!(text_state.font_size, 32.0);
            assert_eq!(text_state.font_family, dom.style.font.font_family);
            assert_eq!(text_state.letter_spacing, 0.48);
            let actual = rasterize_svg_document_to_rgba_with_dom(
                svg,
                width,
                height,
                (width as f32, height as f32),
                Color::WHITE,
                Some(Color::BLACK),
                None,
                &dom.style.custom_props,
                Some(dom),
                None,
            )
            .unwrap();
            let explicit = format!(
                "<svg width='{width}' height='{height}' viewBox='0 0 {width} {height}' font-family='monospace' font-size='32' font-weight='800' letter-spacing='0.48'><text fill='white' x='0' y='{baseline}'>{label}</text></svg>"
            );
            let expected = rasterize_svg_to_rgba(&explicit, width, height).unwrap();
            assert!(has_painted_pixel(&expected));
            let mismatch = actual.iter().zip(&expected).position(|(a, b)| a != b);
            assert!(
                mismatch.is_none(),
                "{label}: first mismatch {:?}",
                mismatch.map(|index| (
                    (index / 4) % width as usize,
                    (index / 4) / width as usize,
                    index % 4,
                    actual[index],
                    expected[index]
                ))
            );
        }
    }

    #[test]
    fn svg_text_family_stack_matches_resolved_generic_in_paint_and_measurement() {
        for body in [
            "<text x='4' y='30'>Wide iii WWW</text>",
            "<text x='120' y='30' text-anchor='middle' textLength='150'>A<tspan>B</tspan>C</text>",
            "<defs><path id='line' d='M4 30H236'/></defs><text><textPath href='#line'>Wide iii WWW</textPath></text>",
        ] {
            let render = |family| {
                rasterize_svg_to_rgba(&format!(
                "<svg width='240' height='48' font-size='24' font-family=\"{family}\">{body}</svg>"
            ), 240, 48).unwrap()
            };
            let expected = render("monospace");
            let actual = render("'webcore-missing-svg-font-93821', monospace");
            assert!(has_painted_pixel(&expected));
            let mismatch = actual
                .iter()
                .zip(&expected)
                .position(|(actual, expected)| actual != expected);
            assert!(
                mismatch.is_none(),
                "{body}: first mismatch {:?}",
                mismatch.map(|index| (
                    (index / 4) % 240,
                    (index / 4) / 240,
                    index % 4,
                    actual[index],
                    expected[index]
                ))
            );
        }
    }

    #[test]
    fn native_rasterizer_paints_text_with_svg_font_attrs() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="80" height="30"><text x="4" y="22" fill="black" font-size="20" font-weight="700">SVG</text></svg>"#,
            80,
            30,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_positions_nested_tspan_text() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="80" height="24"><style>tspan.hot{fill:black}</style><text x="2" y="16" fill="black" font-size="14">A<tspan class="hot" x="42" dy="0">B</tspan></text></svg>"#,
            80,
            24,
        )
        .unwrap();
        assert!(painted_in(&data, 80, 1, 4, 18, 20));
        assert!(!painted_in(&data, 80, 24, 4, 36, 20));
        assert!(painted_in(&data, 80, 40, 4, 58, 20));
    }

    #[test]
    fn mixed_text_collection_and_foreign_object_serialization_preserve_order() {
        let doc = parse_svg_document(
            r#"<svg><text>A<tspan>B<tspan>C</tspan>D</tspan>E</text><foreignObject>A<b>B</b>C<i>D</i>E</foreignObject></svg>"#,
        ).unwrap();
        assert_eq!(collect_svg_text_raw(&doc.root.children[0]), "ABCDE");
        assert_eq!(
            foreign_object_html_fragment(&doc.root.children[1]),
            "A<b>B</b>C<i>D</i>E"
        );
        let changed =
            parse_svg_document(r#"<svg><foreignObject>AC<b>B</b><i>D</i>E</foreignObject></svg>"#)
                .unwrap();
        assert_ne!(
            foreign_object_html_fragment(&doc.root.children[1]),
            foreign_object_html_fragment(&changed.root.children[0])
        );
    }

    #[test]
    fn native_rasterizer_keeps_position_indices_across_mixed_text_and_descendants() {
        let render = |content: &str| {
            rasterize_svg_to_rgba(&format!(
            r#"<svg width="160" height="36"><text x="4 44 84 124" y="28" font-family="monospace" font-size="22" fill="black">{content}</text></svg>"#,
        ), 160, 36).unwrap()
        };
        let flat = render("ABCD");
        assert_eq!(render("A<tspan>B<tspan>C</tspan></tspan>D"), flat);
        assert_eq!(render("<tspan>A</tspan>B<tspan>C</tspan>D"), flat);
        let override_position = render(r#"A<tspan x="54">B</tspan>CD"#);
        assert!(painted_in(&override_position, 160, 52, 8, 70, 30));
        assert!(painted_in(&override_position, 160, 82, 8, 102, 30));
        assert!(painted_in(&override_position, 160, 122, 8, 142, 30));
    }

    #[test]
    fn native_rasterizer_keeps_mixed_text_length_adjustment_shared() {
        let render = |content: &str| {
            rasterize_svg_to_rgba(&format!(
            r#"<svg width="160" height="36"><text x="4" y="28" textLength="90" font-family="monospace" font-size="22" fill="black">{content}</text></svg>"#,
        ), 160, 36).unwrap()
        };
        let flat = painted_bounds(&render("ABC"), 160).unwrap();
        let split = painted_bounds(&render("A<tspan/>B<tspan/>C"), 160).unwrap();
        assert!(
            flat.2.abs_diff(split.2) <= 1,
            "flat={flat:?} split={split:?}"
        );
        assert!(
            split.2 < 110,
            "textLength must not restart per run: {split:?}"
        );
    }

    #[test]
    fn native_rasterizer_anchors_mixed_text_as_one_unpositioned_chunk() {
        for anchor in ["start", "middle", "end"] {
            let render = |content: &str| {
                rasterize_svg_to_rgba(&format!(
                r#"<svg width="200" height="36"><text x="100" y="28" text-anchor="{anchor}" font-family="monospace" font-size="22" fill="black">{content}</text></svg>"#,
            ), 200, 36).unwrap()
            };
            let flat = painted_bounds(&render("AAAA"), 200).unwrap();
            for content in ["AA<tspan/>AA", "A<tspan>AA</tspan>A"] {
                let split = painted_bounds(&render(content), 200).unwrap();
                assert!(
                    flat.0.abs_diff(split.0) <= 1 && flat.2.abs_diff(split.2) <= 1,
                    "anchor={anchor} content={content} flat={flat:?} split={split:?}"
                );
            }
        }
    }

    #[test]
    fn nested_position_list_does_not_repeat_already_applied_scalar_offset() {
        let render = |body: &str| {
            rasterize_svg_to_rgba(&format!(
            r#"<svg width="100" height="64"><text font-family="monospace" font-size="22" fill="black">{body}</text></svg>"#,
        ), 100, 64).unwrap()
        };
        let nested = render(r#"<tspan dx="5"><tspan y="24 54">AB</tspan></tspan>"#);
        let reference = render(r#"<tspan x="5" y="24 54">AB</tspan>"#);
        assert_eq!(nested, reference);
    }

    #[test]
    fn text_path_collection_preserves_interleaved_span_order() {
        let render = |content: &str| {
            rasterize_svg_to_rgba(&format!(
            r##"<svg width="160" height="36"><defs><path id="p" d="M4 28H154"/></defs><text font-family="monospace" font-size="22" fill="black"><textPath href="#p">{content}</textPath></text></svg>"##,
        ), 160, 36).unwrap()
        };
        assert_eq!(render("A<tspan>B</tspan>C"), render("ABC"));
    }

    #[test]
    fn svg_images_with_the_same_embedded_family_keep_separate_fonts() {
        use base64::Engine as _;
        let decode = |face: Option<(&str, &[u8])>| {
            let rule = face.map_or_else(String::new, |(mime, bytes)| {
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                format!("@font-face{{font-family:ImageFace;src:url('data:{mime};base64,{encoded}')}}")
            });
            let markup = format!(
                "<svg width='160' height='48'><style>{rule}</style><text x='2' y='37' font-family='ImageFace' font-size='30'>WMi</text></svg>");
            crate::images::decode_image_bytes_ex(markup.as_bytes()).unwrap()
        };
        let paint = |document: &crate::html::DecodedImage| {
            crate::images::decoded_image_pixels(document.clone()).unwrap().0
        };
        let vera = decode(Some(("font/ttf", include_bytes!("../tests/fixtures/fonts/VeraMono.ttf"))));
        let roboto = decode(Some(("application/vnd.ms-fontobject",
            include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot"))));
        let fallback = decode(None);
        let before = paint(&fallback);
        let first = paint(&vera);
        let second = paint(&roboto);
        assert!(has_painted_pixel(&first) && has_painted_pixel(&second));
        assert_ne!(first, before);
        assert_ne!(second, before);
        assert_ne!(first, second);
        assert_eq!(first, paint(&vera));
        assert_eq!(second, paint(&roboto));
        assert_eq!(before, paint(&fallback));
    }

    #[test]
    fn native_svg_font_shorthand_matches_longhands() {
        let render = |style| rasterize_svg_to_rgba(&format!(
            "<svg width='180' height='48' font-size='16'><text x='4' y='36' style='{style}'>SVG</text></svg>"),
            180, 48,
        ).unwrap();
        let shorthand = render("font: italic bold 150%/1 monospace");
        let longhands = render("font-style: italic; font-weight: bold; font-size: 150%; font-family: monospace");
        assert!(has_painted_pixel(&shorthand));
        assert_eq!(shorthand, longhands);
    }

    #[test]
    fn native_rasterizer_applies_tspan_baseline_shift() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="80" height="36"><text x="4" y="30" fill="black" font-size="20">A<tspan x="42" baseline-shift="-14">B</tspan></text></svg>"#,
            80,
            36,
        )
        .unwrap();
        assert!(painted_in(&data, 80, 4, 16, 24, 35));
        assert!(painted_in(&data, 80, 42, 2, 62, 20));
    }

    #[test]
    fn native_rasterizer_applies_text_length_spacing() {
        let normal = rasterize_svg_to_rgba(
            r#"<svg width="120" height="34"><text x="4" y="26" fill="black" font-size="24">II</text></svg>"#,
            120,
            34,
        )
        .unwrap();
        let adjusted = rasterize_svg_to_rgba(
            r#"<svg width="120" height="34"><text x="4" y="26" fill="black" font-size="24" textLength="70">II</text></svg>"#,
            120,
            34,
        )
        .unwrap();
        let normal_bounds = painted_bounds(&normal, 120).expect("normal text bounds");
        let adjusted_bounds = painted_bounds(&adjusted, 120).expect("textLength text bounds");
        assert!(
            adjusted_bounds.2 > normal_bounds.2 + 30,
            "textLength spacing should widen painted text, normal={normal_bounds:?} adjusted={adjusted_bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_applies_svg_letter_spacing() {
        let normal = rasterize_svg_to_rgba(
            r#"<svg width="90" height="34"><text x="4" y="26" fill="black" font-size="24">II</text></svg>"#,
            90,
            34,
        )
        .unwrap();
        let spaced = rasterize_svg_to_rgba(
            r#"<svg width="90" height="34"><text x="4" y="26" fill="black" font-size="24" letter-spacing="18">II</text></svg>"#,
            90,
            34,
        )
        .unwrap();
        let normal_bounds = painted_bounds(&normal, 90).expect("normal text bounds");
        let spaced_bounds = painted_bounds(&spaced, 90).expect("spaced text bounds");
        assert!(
            spaced_bounds.2 > normal_bounds.2 + 10,
            "letter-spacing should widen painted text, normal={normal_bounds:?} spaced={spaced_bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_uses_paint_server_fallback_color() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="10" height="10"><rect width="10" height="10" fill="url(#missing) rgb(255, 0, 0)"/></svg>"##,
            10,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 10, 5, 5);
        assert!(r > 200 && g < 50 && b < 50 && a > 200);
    }

    #[test]
    fn native_rasterizer_invalid_paint_servers_only_use_explicit_fallbacks() {
        for reference in ["missing", "not-a-server"] {
            for property in ["fill", "stroke"] {
                for fallback in ["", " none", " red", " currentColor"] {
                    let source = format!(
                        r##"<svg width="10" height="10" color="red"><defs><rect id="not-a-server"/></defs><rect x="2" y="2" width="6" height="6" fill="none" stroke-width="2" style="{property}:url(#{reference}){fallback}"/></svg>"##
                    );
                    let data = rasterize_svg_to_rgba(&source, 10, 10).unwrap();
                    if fallback.is_empty() || fallback == " none" {
                        assert!(
                            data.chunks_exact(4).all(|pixel| pixel[3] == 0),
                            "unexpected paint: {property} {reference}{fallback}"
                        );
                    } else {
                        let painted: Vec<_> =
                            data.chunks_exact(4).filter(|pixel| pixel[3] != 0).collect();
                        assert!(!painted.is_empty(), "missing fallback: {source}");
                        assert!(
                            painted.iter().all(|pixel| pixel[0] == pixel[3]
                                && pixel[1] == 0
                                && pixel[2] == 0)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn native_rasterizer_switch_paints_first_supported_child() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="20">
                <switch>
                    <rect width="20" height="20" fill="red" requiredExtensions="https://example.invalid/svg-ext"/>
                    <rect width="20" height="20" fill="rgb(0, 180, 0)"/>
                    <rect width="20" height="20" fill="blue"/>
                </switch>
            </svg>"#,
            20,
            20,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 10, 10);
        assert!(
            r < 60 && g > 120 && b < 80 && a > 200,
            "switch should skip unsupported child and paint first supported child, got {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_switch_honors_system_language() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="20">
                <switch>
                    <rect width="20" height="20" fill="red" systemLanguage="fr"/>
                    <rect width="20" height="20" fill="black" systemLanguage="en-US"/>
                </switch>
            </svg>"#,
            20,
            20,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 10, 10);
        assert!(
            r < 30 && g < 30 && b < 30 && a > 200,
            "switch should choose matching language child, got {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_does_not_paint_view_elements() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="20" height="20">
                <view id="detail" viewBox="0 0 10 10">
                    <rect width="20" height="20" fill="black"/>
                </view>
                <cursor id="cursor-resource">
                    <rect width="20" height="20" fill="black"/>
                </cursor>
            </svg>"#,
            20,
            20,
        )
        .unwrap();
        assert!(!painted_at(&data, 20, 10, 10));
    }

    #[test]
    fn native_rasterizer_paints_foreign_object_html() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="30" height="20">
                <foreignObject x="5" y="4" width="20" height="10">
                    <div xmlns="http://www.w3.org/1999/xhtml" style="width:20px;height:10px;background:#000"></div>
                </foreignObject>
            </svg>"#,
            30,
            20,
        )
        .unwrap();
        assert!(!painted_at(&data, 30, 2, 5));
        assert!(painted_at(&data, 30, 10, 8));
        assert!(!painted_at(&data, 30, 27, 8));
    }

    #[test]
    fn foreign_object_transparent_canvas_preserves_alpha_and_cached_compositing() {
        let empty = rasterize_svg_to_rgba(
            "<svg width='30' height='20'><foreignObject x='5' y='4' width='20' height='10'><div style='width:20px;height:10px'></div></foreignObject></svg>", 30, 20,
        ).unwrap();
        assert!(empty.iter().all(|channel| *channel == 0));
        for background in ["", "<rect width='30' height='20' fill='blue'/>"] {
            for opacity in ["1", ".5"] {
                let markup = format!("<svg width='30' height='20'>{background}<foreignObject x='5' y='4' width='20' height='10' opacity='{opacity}'><div style='width:8px;height:6px;background:rgba(255,0,0,.5)'></div></foreignObject></svg>");
                let actual = rasterize_svg_to_rgba(&markup, 30, 20).unwrap();
                let reference = rasterize_svg_to_rgba(&format!("<svg width='30' height='20'>{background}<g opacity='{opacity}'><rect x='5' y='4' width='8' height='6' fill='red' fill-opacity='.5'/></g></svg>"), 30, 20).unwrap();
                assert_eq!(actual, reference, "background={background} opacity={opacity}");
                assert_eq!(rasterize_svg_to_rgba(&markup, 30, 20).unwrap(), actual,
                    "cached foreignObject must retain transparent pixels");
            }
        }
    }

    #[test]
    fn foreign_object_cache_uses_markup_and_layout_size() {
        let mut cache = ForeignObjectCache::default();
        let key = ForeignObjectKey {
            markup: "<div>first</div>".to_string(),
            width_bits: 20.0f32.to_bits(),
            height_bits: 10.0f32.to_bits(),
        };
        let image = Arc::new(Pixmap::new(20, 10).unwrap());
        cache.insert(key.clone(), Arc::clone(&image));
        assert!(Arc::ptr_eq(&cache.get(&key).unwrap(), &image));
        assert!(
            cache
                .get(&ForeignObjectKey {
                    markup: "<div>second</div>".to_string(),
                    ..key.clone()
                })
                .is_none()
        );
        assert!(
            cache
                .get(&ForeignObjectKey {
                    width_bits: 21.0f32.to_bits(),
                    ..key.clone()
                })
                .is_none()
        );
        for _ in 0..100 {
            cache.get(&key);
        }
        assert!(cache.order.len() <= 36);
    }

    #[test]
    fn native_rasterizer_paints_anchor_children_but_not_metadata() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="30" height="10">
                <title><rect width="10" height="10" fill="red"/></title>
                <desc><rect width="10" height="10" fill="red"/></desc>
                <metadata><rect width="10" height="10" fill="red"/></metadata>
                <a href="#target"><rect x="12" width="10" height="10" fill="black"/></a>
            </svg>"##,
            30,
            10,
        )
        .unwrap();
        assert!(!painted_at(&data, 30, 5, 5));
        assert!(painted_at(&data, 30, 16, 5));
    }

    #[test]
    fn native_rasterizer_applies_paint_order_for_fill_and_stroke() {
        let normal = rasterize_svg_to_rgba(
            r#"<svg width="40" height="40"><rect x="10" y="10" width="20" height="20" fill="blue" stroke="red" stroke-width="12"/></svg>"#,
            40,
            40,
        )
        .unwrap();
        let stroke_under_fill = rasterize_svg_to_rgba(
            r#"<svg width="40" height="40"><rect x="10" y="10" width="20" height="20" fill="blue" stroke="red" stroke-width="12" paint-order="stroke fill"/></svg>"#,
            40,
            40,
        )
        .unwrap();
        let (nr, ng, nb, _) = rgba_at(&normal, 40, 11, 20);
        let (or, og, ob, _) = rgba_at(&stroke_under_fill, 40, 11, 20);
        assert!(
            nr > 150 && ng < 80 && nb < 120,
            "normal pixel was {nr},{ng},{nb}"
        );
        assert!(
            ob > 150 && or < 120 && og < 120,
            "ordered pixel was {or},{og},{ob}"
        );
    }

    #[test]
    fn native_rasterizer_paints_path_without_viewbox_using_default_fill() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="24" height="24">
                <path d="M9.021 1.811l-.525.525c.938.938 1.5 2.25 1.5 3.675s-.563 2.738-1.5 3.675l.525.525c1.05-1.087 1.725-2.55 1.725-4.2s-.675-3.112-1.725-4.2z"/>
                <path d="M10.596.199l-.525.562c1.35 1.35 2.175 3.225 2.175 5.25s-.825 3.9-2.175 5.25l.525.525c1.5-1.462 2.4-3.525 2.4-5.775s-.9-4.312-2.4-5.812zM6.996 1.511l-2.25 2.25H.996v4.5h3.75l2.25 2.25z"/>
              </svg>"#,
            24,
            24,
        )
        .expect("speaker SVG should rasterize");
        let painted = data
            .chunks_exact(4)
            .filter(|px| px[3] > 0 && px[0] < 80 && px[1] < 80 && px[2] < 80)
            .count();
        assert!(painted > 20, "speaker path should produce dark pixels");
    }

    #[test]
    fn native_rasterizer_rotates_path_text_glyphs_to_the_tangent() {
        for paint in [
            "fill='black'",
            "fill='none' stroke='black' stroke-width='1'",
        ] {
            let render = |path: &str| {
                let svg = format!(
                    "<svg width='200' height='200'><defs><path id='p' d='{path}'/></defs><text font-family='Arial' font-size='48' {paint}><textPath href='#p' startOffset='50'>F</textPath></text></svg>"
                );
                let pixels = rasterize_svg_to_rgba(&svg, 200, 200).unwrap();
                let (left, top, right, bottom) = painted_bounds(&pixels, 200).unwrap();
                ((right - left + 1) as f32, (bottom - top + 1) as f32)
            };
            let horizontal = render("M10 100 H190");
            let vertical = render("M100 10 V190");
            assert!(
                horizontal.1 > horizontal.0 * 1.1,
                "upright F bounds={horizontal:?}, {paint}"
            );
            assert!(
                vertical.0 > vertical.1 * 1.1,
                "vertical path must rotate F, bounds={vertical:?}, {paint}"
            );
        }
    }

    #[test]
    fn native_rasterizer_paints_text_path() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="120" height="40">
                <defs><path id="baseline" d="M10 28 H110"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline" startOffset="10">SVG</textPath></text>
            </svg>"##,
            120,
            40,
        )
        .unwrap();
        assert!(painted_in(&data, 120, 15, 10, 75, 34));
        assert!(!painted_in(&data, 120, 15, 0, 75, 8));
    }

    #[test]
    fn native_rasterizer_omits_open_text_path_off_path_midpoints() {
        for offset in ["150%", "-150%"] {
            let svg = format!(
                r##"<svg width="160" height="40">
                <defs><path id="baseline" d="M30 28 H130"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline" startOffset="{offset}">II</textPath></text>
            </svg>"##
            );
            let data = rasterize_svg_to_rgba(&svg, 160, 40).unwrap();
            assert!(painted_bounds(&data, 160).is_none(), "offset={offset}");
        }
    }

    #[test]
    fn native_rasterizer_omits_only_overflowing_open_text_path_glyphs() {
        let render = |text: &str| {
            let svg = format!(
                r##"<svg width="160" height="40">
                <defs><path id="baseline" d="M30 28 H130"/></defs>
                <text fill="black" font-size="20" font-family="monospace"><textPath href="#baseline" startOffset="90">{text}</textPath></text>
            </svg>"##
            );
            rasterize_svg_to_rgba(&svg, 160, 40).unwrap()
        };
        let single = render("I");
        assert!(painted_bounds(&single, 160).is_some());
        assert_eq!(render("II"), single);
    }

    #[test]
    fn text_path_closed_visibility_is_one_anchor_relative_circuit() {
        for direction in [Direction::LTR, Direction::RTL] {
            let sign = if matches!(direction, Direction::RTL) {
                -1.0
            } else {
                1.0
            };
            for (anchor, low, high) in [
                (TextAlign::Start, 0.0, 100.0),
                (TextAlign::Center, -50.0, 50.0),
                (TextAlign::End, -100.0, 0.0),
            ] {
                for offset in [-225.0, 75.0, 375.0] {
                    for relative in [low, (low + high) / 2.0, high] {
                        let mid = offset + sign * relative;
                        assert_eq!(
                            text_path_glyph_distance(mid, offset, 100.0, true, anchor, direction),
                            Some(mid.rem_euclid(100.0))
                        );
                    }
                    for relative in [low - 0.25, high + 0.25] {
                        assert_eq!(
                            text_path_glyph_distance(
                                offset + sign * relative,
                                offset,
                                100.0,
                                true,
                                anchor,
                                direction
                            ),
                            None
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn text_path_wrapping_requires_exactly_one_closed_subpath() {
        for (data, expected) in [
            ("M0 0 H20 V20 H0 Z", true),
            ("M0 0 H20", false),
            ("M0 0 H20 Z M40 0 H60", false),
            ("M0 0 H20 Z M40 0 H60 Z", false),
        ] {
            let path = parse_path_data(data).unwrap();
            assert_eq!(text_path_is_single_closed(&path), expected, "{data}");
        }
        assert_eq!(
            text_path_glyph_distance(101.0, 0.0, 100.0, false, TextAlign::Start, Direction::LTR),
            None
        );
        assert_eq!(
            text_path_glyph_distance(-1.0, 0.0, 100.0, false, TextAlign::Start, Direction::LTR),
            None
        );
    }

    #[test]
    fn native_rasterizer_wraps_closed_text_path_offsets_without_extra_circuits() {
        let render = |offset: &str, text: &str, text_length: usize| {
            let svg = format!(
                r##"<svg width="100" height="100">
                <defs><path id="baseline" d="M30 30 H54 V54 H30 Z"/></defs>
                <text fill="black" font-size="10" font-family="monospace"><textPath href="#baseline" startOffset="{offset}" textLength="{text_length}">{text}</textPath></text>
            </svg>"##
            );
            rasterize_svg_to_rgba(&svg, 100, 100).unwrap()
        };
        let reference = render("75%", "IIIIIIII", 96);
        assert!(painted_bounds(&reference, 100).is_some());
        for offset in ["-25%", "175%"] {
            assert_eq!(render(offset, "IIIIIIII", 96), reference, "offset={offset}");
        }
        assert_eq!(render("75%", "IIIIIIIIIIIIIIII", 192), reference);
    }

    #[test]
    fn native_rasterizer_does_not_wrap_mixed_text_path_subpaths() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="160" height="100">
                <defs><path id="baseline" d="M30 30 H54 V54 H30 Z M90 30 H130"/></defs>
                <text fill="black" font-size="10"><textPath href="#baseline" startOffset="150%">II</textPath></text>
            </svg>"##, 160, 100).unwrap();
        assert!(painted_bounds(&data, 160).is_none());
    }

    #[test]
    fn native_rasterizer_collapses_indented_text_path_whitespace() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="160" height="40">
                <defs><path id="baseline" d="M10 28 H150"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline">
                    X
                </textPath></text>
            </svg>"##,
            160,
            40,
        )
        .unwrap();
        let bounds = painted_bounds(&data, 160).expect("indented textPath should paint");
        assert!(
            bounds.0 < 40,
            "default SVG text whitespace should collapse before textPath layout, bounds={bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_applies_text_path_side_right() {
        let left = rasterize_svg_to_rgba(
            r##"<svg width="130" height="70">
                <defs><path id="baseline" d="M10 28 H120"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline">I</textPath></text>
            </svg>"##,
            130,
            70,
        )
        .unwrap();
        let right = rasterize_svg_to_rgba(
            r##"<svg width="130" height="70">
                <defs><path id="baseline" d="M10 28 H120"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline" side="right">I</textPath></text>
            </svg>"##,
            130,
            70,
        )
        .unwrap();
        let left_bounds = painted_bounds(&left, 130).expect("left textPath bounds");
        let right_bounds = painted_bounds(&right, 130).expect("right textPath bounds");
        assert!(
            right_bounds.1 > left_bounds.1 + 12,
            "side=right should move text to the right side of the path, left={left_bounds:?} right={right_bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_applies_text_path_text_length_spacing() {
        let normal = rasterize_svg_to_rgba(
            r##"<svg width="130" height="40">
                <defs><path id="baseline" d="M10 28 H120"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline">II</textPath></text>
            </svg>"##,
            130,
            40,
        )
        .unwrap();
        let adjusted = rasterize_svg_to_rgba(
            r##"<svg width="130" height="40">
                <defs><path id="baseline" d="M10 28 H120"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline" textLength="80">II</textPath></text>
            </svg>"##,
            130,
            40,
        )
        .unwrap();
        let normal_bounds = painted_bounds(&normal, 130).expect("normal textPath bounds");
        let adjusted_bounds = painted_bounds(&adjusted, 130).expect("adjusted textPath bounds");
        assert!(
            adjusted_bounds.2 > normal_bounds.2 + 30,
            "textPath textLength should widen painted text, normal={normal_bounds:?} adjusted={adjusted_bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_distributes_mdn_style_text_path_tspans() {
        let repeated = (0..48).map(|_| "/<tspan>/</tspan>").collect::<String>();
        let svg = format!(
            r##"<svg width="560" height="560" viewBox="50 50 575 575" fill="none">
                <defs>
                    <path id="circle1" d="M337.5,337.5 m-320,0 a320,320 0 1,1 640,0 a320,320 0 1,1 -640,0"/>
                </defs>
                <text dy="70" textLength="2010" fill="white" font-size="24">
                    <textPath textLength="2010" href="#circle1">{repeated}</textPath>
                </text>
            </svg>"##
        );
        let data = rasterize_svg_to_rgba(&svg, 560, 560).unwrap();
        let bounds = painted_bounds(&data, 560).expect("MDN-like textPath should paint");
        assert!(
            bounds.0 < 80 && bounds.2 > 470 && bounds.1 < 120 && bounds.3 > 430,
            "MDN-like textPath glyphs should be distributed around the circle, bounds={bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_distributes_mdn_homepage_mandala_rings() {
        let slashes = (0..42)
            .map(|_| "/      <tspan>\n/      </tspan>\n")
            .collect::<String>();
        let pluses = (0..21)
            .map(|_| "+      <tspan>\n+      </tspan>\n")
            .collect::<String>();
        let braces = (0..12)
            .map(|_| "{      <tspan>\n}      </tspan>\n")
            .collect::<String>();
        let tags = (0..16)
            .map(|_| "<tspan>\n&lt;&gt;      </tspan>\n&lt;/&gt;      ")
            .collect::<String>();
        let svg = format!(
            r##"<svg viewbox="50 50 575 575" fill="none" xmlns="http://www.w3.org/2000/svg" class="mandala">
                <defs>
                    <path d="M337.5,337.5 m-320,0 a320,320 0 1,1 640,0 a320,320 0 1,1 -640,0" id="circle1"/>
                    <path d="M337.5,337.5 m-280,0 a280,280 0 1,1 560,0 a280,280 0 1,1 -560,0" id="circle2"/>
                    <path d="M337.5,337.5 m-240,0 a240,240 0 1,1 480,0 a240,240 0 1,1 -480,0" id="circle3"/>
                    <path d="M337.5,337.5 m-200,0 a200,200 0 1,1 400,0 a200,200 0 1,1 -400,0" id="circle4"/>
                    <path d="M337.5,337.5 m-160,0 a160,160 0 1,1 320,0 a160,160 0 1,1 -320,0" id="circle5"/>
                </defs>
                <text dy="70" textlength="2010" fill="white" font-size="24"><textpath textlength="2010" href="#circle1">{slashes}</textpath></text>
                <text dy="70" textlength="1760" fill="white" font-size="20.8"><textpath textlength="1760" href="#circle2">{pluses}</textpath></text>
                <text dy="70" textlength="1507" fill="white" font-size="19.2"><textpath textlength="1507" href="#circle3">{braces}</textpath></text>
                <text dy="70" textlength="1257" fill="white" font-size="17.6"><textpath textlength="1257" href="#circle4">../../    ../../    ../../    ../../    ../../    ../../    ../../</textpath></text>
                <text dy="70" textlength="1005" fill="white" font-size="16"><textpath textlength="1005" href="#circle5">{tags}</textpath></text>
            </svg>"##
        );
        let data = rasterize_svg_to_rgba(&svg, 560, 560).unwrap();
        let bounds = painted_bounds(&data, 560).expect("MDN mandala rings should paint");
        assert!(
            bounds.0 < 80 && bounds.2 > 470 && bounds.1 < 120 && bounds.3 > 430,
            "MDN mandala rings should be distributed around the circles, bounds={bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_applies_text_path_method_stretch() {
        let normal = rasterize_svg_to_rgba(
            r##"<svg width="130" height="40">
                <defs><path id="baseline" d="M10 28 H120"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline">II</textPath></text>
            </svg>"##,
            130,
            40,
        )
        .unwrap();
        let stretched = rasterize_svg_to_rgba(
            r##"<svg width="130" height="40">
                <defs><path id="baseline" d="M10 28 H120"/></defs>
                <text fill="black" font-size="20"><textPath href="#baseline" method="stretch">II</textPath></text>
            </svg>"##,
            130,
            40,
        )
        .unwrap();
        let normal_bounds = painted_bounds(&normal, 130).expect("normal textPath bounds");
        let stretched_bounds = painted_bounds(&stretched, 130).expect("stretched textPath bounds");
        assert!(
            stretched_bounds.2 > normal_bounds.2 + 50,
            "method=stretch should distribute text over the path, normal={normal_bounds:?} stretched={stretched_bounds:?}"
        );
    }

    #[test]
    fn native_rasterizer_applies_per_character_text_position_lists() {
        let data = rasterize_svg_to_rgba(
            r#"<svg width="100" height="30"><text x="4 50" y="24 24" fill="black" font-size="20">AB</text></svg>"#,
            100,
            30,
        )
        .unwrap();
        assert!(painted_in(&data, 100, 2, 8, 25, 29));
        assert!(!painted_in(&data, 100, 28, 8, 45, 29));
        assert!(painted_in(&data, 100, 48, 8, 75, 29));
    }

    #[test]
    fn absolute_x_binds_rtl_characters_in_logical_order() {
        for anchor in ["start", "end"] {
            let render = |body: &str| {
                rasterize_svg_to_rgba(
                    &format!("<svg width='220' height='70' font-size='32' direction='rtl' text-anchor='{anchor}'>{body}</svg>"),
                    220,
                    70,
                ).unwrap()
            };
            let positioned = render("<text x='160 80' y='50'>אב</text>");
            let independent = render("<text x='160' y='50'>א</text><text x='80' y='50'>ב</text>");
            assert!(painted_in(&independent, 220, 40, 15, 120, 60));
            assert!(painted_in(&independent, 220, 120, 15, 200, 60));
            assert_eq!(positioned, independent, "RTL text-anchor: {anchor}");

            let partial = render("<text x='160 80' y='50'>אבג</text>");
            let chunks = render("<text x='160' y='50'>א</text><text x='80' y='50'>בג</text>");
            assert_eq!(partial, chunks, "trailing RTL chunk with text-anchor: {anchor}");
        }
    }

    #[test]
    fn native_rasterizer_resolves_svg_var_fallback_paint() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10" fill="none"><path d="M0 0H20V10H0Z" fill="var(--brand, #7D2EFF)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 5, 5));
    }

    #[test]
    fn native_rasterizer_resolves_inherited_gradient_stops() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><linearGradient id="base"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient><linearGradient id="child" href="#base" x1="0" x2="100%" gradientTransform="translate(0 0)" spreadMethod="repeat"/></defs><rect width="20" height="10" fill="url(#child)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(has_painted_pixel(&data));
    }

    #[test]
    fn native_rasterizer_applies_clip_path() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><clipPath id="c"><rect width="5" height="10"/></clipPath></defs><rect width="20" height="10" clip-path="url(#c)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 2, 2));
        assert!(!painted_at(&data, 20, 12, 2));
    }

    #[test]
    fn native_rasterizer_applies_evenodd_clip_rule() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="20">
                <defs><clipPath id="c"><path clip-rule="evenodd" d="M1 1 H19 V19 H1 Z M6 6 H14 V14 H6 Z"/></clipPath></defs>
                <rect width="20" height="20" fill="black" clip-path="url(#c)"/>
            </svg>"##,
            20,
            20,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 3, 3));
        assert_eq!(alpha_at(&data, 20, 10, 10), 0);
    }

    #[test]
    fn native_rasterizer_transforms_clip_containers_and_shapes() {
        for scale in [1, 2] {
            let width = 40 * scale;
            let data = rasterize_svg_to_rgba(
                r##"<svg width="40" height="20" viewBox="0 0 40 20">
                  <defs><clipPath id="c" transform="translate(4 2)">
                    <rect width="10" height="6" transform="translate(8 4)"/>
                  </clipPath></defs>
                  <rect width="40" height="20" fill="red" clip-path="url(#c)"/>
                </svg>"##, width as u32, (20 * scale) as u32,
            ).unwrap();
            assert!(painted_at(&data, width, 15 * scale, 9 * scale));
            assert!(!painted_at(&data, width, 3 * scale, 3 * scale));
            assert!(!painted_at(&data, width, 25 * scale, 9 * scale));
        }
    }

    #[test]
    fn native_rasterizer_applies_object_bounding_box_clip_path_units() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><clipPath id="c" clipPathUnits="objectBoundingBox">
                    <rect x="0" y="0" width="0.5" height="1"/>
                </clipPath></defs>
                <rect x="4" y="2" width="12" height="8" fill="black" clip-path="url(#c)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 7, 6));
        assert!(!painted_at(&data, 24, 13, 6));
    }

    #[test]
    fn native_rasterizer_applies_luminance_mask() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><mask id="m"><rect width="5" height="10" fill="white"/></mask></defs><rect width="20" height="10" mask="url(#m)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 2, 2));
        assert!(!painted_at(&data, 20, 12, 2));
    }

    #[test]
    fn native_rasterizer_applies_alpha_mask_type() {
        let alpha_mask = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><mask id="m" mask-type="alpha"><rect width="10" height="10" fill="black"/></mask></defs><rect width="20" height="10" fill="red" mask="url(#m)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        let luminance_mask = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><mask id="m"><rect width="10" height="10" fill="black"/></mask></defs><rect width="20" height="10" fill="red" mask="url(#m)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&alpha_mask, 20, 5, 5));
        assert_eq!(alpha_at(&luminance_mask, 20, 5, 5), 0);
    }

    #[test]
    fn native_rasterizer_applies_object_bounding_box_mask_content_units() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><mask id="m" maskContentUnits="objectBoundingBox">
                    <rect x="0" y="0" width="50%" height="100%" fill="white"/>
                </mask></defs>
                <rect x="4" y="2" width="12" height="8" fill="black" mask="url(#m)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 7, 6));
        assert!(!painted_at(&data, 24, 13, 6));
    }

    #[test]
    fn native_rasterizer_clips_mask_to_user_space_region() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><mask id="m" maskUnits="userSpaceOnUse" x="4" y="2" width="6" height="8">
                    <rect width="24" height="12" fill="white"/>
                </mask></defs>
                <rect width="24" height="12" fill="black" mask="url(#m)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 7, 6));
        assert!(!painted_at(&data, 24, 13, 6));
    }

    #[test]
    fn native_rasterizer_clips_mask_to_object_bounding_box_region() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><mask id="m" x="0" y="0" width="50%" height="100%">
                    <rect width="24" height="12" fill="white"/>
                </mask></defs>
                <rect x="4" y="2" width="12" height="8" fill="black" mask="url(#m)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 7, 6));
        assert!(!painted_at(&data, 24, 13, 6));
    }

    #[test]
    fn native_rasterizer_paints_line_marker_end() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><marker id="m" markerWidth="4" markerHeight="4" refX="0" refY="2"><rect width="4" height="4" fill="black"/></marker></defs><line x1="1" y1="5" x2="12" y2="5" stroke="black" marker-end="url(#m)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 13, 5));
    }

    #[test]
    fn native_rasterizer_paints_line_marker_start() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><marker id="m" markerWidth="4" markerHeight="4" refX="4" refY="2"><rect width="4" height="4" fill="black"/></marker></defs><line x1="8" y1="5" x2="16" y2="5" stroke="black" marker-start="url(#m)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 5, 5));
    }

    #[test]
    fn native_rasterizer_reverses_auto_start_reverse_marker_start() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="10">
                <defs><marker id="m" markerWidth="4" markerHeight="4" refX="0" refY="2" orient="auto-start-reverse" markerUnits="userSpaceOnUse">
                    <path d="M0 0 L4 2 L0 4 Z" fill="black"/>
                </marker></defs>
                <line x1="10" y1="5" x2="18" y2="5" stroke="none" marker-start="url(#m)"/>
            </svg>"##,
            24,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 7, 5));
        assert!(!painted_at(&data, 24, 13, 5));
    }

    #[test]
    fn native_rasterizer_defaults_marker_units_to_stroke_width() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><marker id="m" refX="0" refY="1">
                    <rect width="2" height="2" fill="black"/>
                </marker></defs>
                <line x1="4" y1="6" x2="12" y2="6" stroke="none" stroke-width="3" marker-end="url(#m)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 16, 6));
    }

    #[test]
    fn native_rasterizer_paints_polyline_marker_mid() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="16"><defs><marker id="m" markerWidth="4" markerHeight="4" refX="2" refY="2"><rect width="4" height="4" fill="black"/></marker></defs><polyline points="3,12 12,4 21,12" fill="none" stroke="black" marker-mid="url(#m)"/></svg>"##,
            24,
            16,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 12, 4));
    }

    #[test]
    fn marker_mid_angle_average_handles_180_wraparound() {
        let angle = crate::svg::markers::bisect(170.0, -170.0).abs();
        assert!(
            angle > 170.0,
            "mid marker angle should follow the long-axis bisector, got {angle}"
        );
    }

    #[test]
    fn native_rasterizer_paints_path_marker_end() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10"><defs><marker id="m" markerWidth="4" markerHeight="4" refX="0" refY="2"><rect width="4" height="4" fill="black"/></marker></defs><path d="M1 5 C4 2 8 2 12 5" fill="none" stroke="black" marker-end="url(#m)"/></svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 13, 5));
    }

    #[test]
    fn native_rasterizer_paints_marker_end_only_at_the_last_vertex_and_mid_at_subpath_ends() {
        // SVG 2 §11.6.3: one marker per vertex; the end of an earlier
        // subpath and the start of a later one are `marker-mid` vertices.
        let source = |property: &str| format!(r##"<svg width="24" height="12">
                <defs><marker id="m" markerWidth="2" markerHeight="2" refX="1" refY="1" markerUnits="userSpaceOnUse"><rect width="2" height="2" fill="black"/></marker></defs>
                <path d="M2 3 L6 3 M18 3 L22 3" fill="none" stroke="none" {property}="url(#m)"/>
            </svg>"##);
        let end = rasterize_svg_to_rgba(&source("marker-end"), 24, 12).unwrap();
        assert!(!painted_at(&end, 24, 6, 3));
        assert!(painted_at(&end, 24, 22, 3));
        let mid = rasterize_svg_to_rgba(&source("marker-mid"), 24, 12).unwrap();
        assert!(painted_at(&mid, 24, 6, 3) && painted_at(&mid, 24, 18, 3));
        assert!(!painted_at(&mid, 24, 2, 3) && !painted_at(&mid, 24, 22, 3));
    }

    #[test]
    fn native_rasterizer_resolves_marker_ref_keyword_positions() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="14" height="8">
                <defs><marker id="m" markerWidth="6" markerHeight="4" refX="center" refY="center" markerUnits="userSpaceOnUse">
                    <rect width="6" height="4" fill="black"/>
                </marker></defs>
                <line x1="8" y1="4" x2="8" y2="4" stroke="none" marker-end="url(#m)"/>
            </svg>"##,
            14,
            8,
        )
        .unwrap();
        assert!(painted_at(&data, 14, 5, 3));
        assert!(painted_at(&data, 14, 10, 5));
        assert!(!painted_at(&data, 14, 11, 6));
    }

    #[test]
    fn native_rasterizer_resolves_marker_ref_percentages_against_marker_viewport() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="40" height="20">
                <defs><marker id="m" markerWidth="10" markerHeight="10" refX="50%" refY="50%" markerUnits="userSpaceOnUse">
                    <rect width="10" height="10" fill="black"/>
                </marker></defs>
                <line x1="20" y1="10" x2="20" y2="10" stroke="none" marker-end="url(#m)"/>
            </svg>"##,
            40,
            20,
        )
        .unwrap();
        assert!(painted_at(&data, 40, 15, 5));
        assert!(painted_at(&data, 40, 24, 14));
        assert!(!painted_at(&data, 40, 9, 10));
        assert!(!painted_at(&data, 40, 31, 10));
    }

    #[test]
    fn native_rasterizer_resolves_pattern_paint_server() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="12" height="6"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="4" height="4"><rect width="2" height="4" fill="black"/></pattern></defs><rect width="12" height="6" fill="url(#p)"/></svg>"##,
            12,
            6,
        )
        .unwrap();
        assert!(painted_at(&data, 12, 0, 2));
        assert!(!painted_at(&data, 12, 3, 2));
        assert!(painted_at(&data, 12, 4, 2));
    }

    #[test]
    fn user_space_patterns_keep_tile_phase_at_large_view_box_origins() {
        let raster = |origin| {
            let x = origin + 68;
            let tile_x = origin + 67;
            let tx = -8.5 - 0.125 * f64::from(origin);
            rasterize_svg_to_rgba(&format!(
                "<svg width='618' height='344' viewBox='{origin} 0 90 .375' preserveAspectRatio='none'>
                    <defs>
                        <pattern id='tiles' x='{tile_x}' y='.06' width='8' height='.12' patternUnits='userSpaceOnUse'
                            viewBox='0 0 8 .12' preserveAspectRatio='none'>
                            <rect width='3' height='.12' fill='red'/>
                            <rect x='3' width='5' height='.12' fill='blue'/>
                        </pattern>
                        <pattern id='mapped' href='#tiles' y='.22' patternTransform='matrix(1.125 0 0 1 {tx} 0)'/>
                    </defs>
                    <path d='M {x} .08 h 19 v .08 h -19 Z' fill='url(#tiles)'/>
                    <path d='M {x} .24 h 19 v .08 h -19 Z' fill='url(#mapped)'/>
                </svg>"
            ), 618, 344).unwrap()
        };
        let normalized = raster(0);
        for y in [100, 255] {
            assert!(painted_at(&normalized, 618, 475, y));
            assert!(painted_at(&normalized, 618, 500, y));
            assert_ne!(normalized[(y * 618 + 475) * 4], normalized[(y * 618 + 500) * 4]);
        }
        for origin in [-2_172_660, 2_172_660] {
            assert!(raster(origin) == normalized, "pattern tile registration at root x {origin}");
        }
    }

    #[test]
    fn transformed_bounding_box_pattern_matches_user_space_tile_origin() {
        let raster = |attributes| rasterize_svg_to_rgba(&format!(
            "<svg width='220' height='145'>
                <defs>
                    <pattern id='p' {attributes} viewBox='0 0 2 1' preserveAspectRatio='none'>
                        <rect width='1' height='1' fill='red'/>
                        <rect x='1' width='1' height='1' fill='blue'/>
                    </pattern>
                </defs>
                <rect x='20' y='20' width='160' height='80' fill='url(#p)'/>
            </svg>"
        ), 220, 145).unwrap();
        let authored = raster("width='.25' height='.5' patternTransform='translate(.125 0)'");
        let physical = raster("x='40' y='20' width='40' height='40' patternUnits='userSpaceOnUse'");
        assert!(painted_at(&physical, 220, 40, 50));
        assert!(authored == physical, "an eighth of the box width shifts the tile by 20 pixels");
    }

    #[test]
    fn native_rasterizer_resolves_object_bounding_box_pattern_units() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><pattern id="p" patternUnits="objectBoundingBox" patternContentUnits="objectBoundingBox" width="50%" height="100%">
                    <rect width="25%" height="100%" fill="black"/>
                </pattern></defs>
                <rect x="4" y="2" width="12" height="8" fill="url(#p)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 5, 6));
        assert!(!painted_at(&data, 24, 8, 6));
        assert!(painted_at(&data, 24, 11, 6));
    }

    #[test]
    fn native_rasterizer_applies_basic_svg_blur_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="30" height="20"><defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="30" height="20"><feGaussianBlur stdDeviation="2"/></filter></defs><rect x="12" y="7" width="4" height="4" fill="black" filter="url(#f)"/></svg>"##,
            30,
            20,
        )
        .unwrap();
        assert!(painted_at(&data, 30, 13, 8));
        assert!(painted_at(&data, 30, 9, 8));
    }

    #[test]
    fn svg_text_shadow_preserves_the_two_device_axes_of_an_unequal_scale() {
        let mut source = Pixmap::new(160, 100).unwrap();
        let glyph_coverage = tiny_skia::Rect::from_xywh(60.0, 20.0, 60.0, 20.0).unwrap();
        source.fill_rect(glyph_coverage, &Paint::default(), Transform::identity(), None);
        let shadow = crate::types::TextShadow {
            offset_x: 0.0,
            offset_y: 25.0,
            blur: 5.0,
            color: Color::BLACK,
            current_color: false,
        };
        let cases = [
            ("unequal scales", Transform::from_scale(3.0, 1.0), 7.5, 2.5, 25.0),
            ("reflection", Transform::from_scale(-3.0, 1.0), 7.5, 2.5, 25.0),
            ("uniform scale", Transform::from_scale(2.0, 2.0), 5.0, 5.0, 50.0),
            ("shear", Transform::from_row(2.0, 1.0, 0.0, 2.0, 0.0, 0.0), 5.0, 5.0, 50.0),
            ("singular scale", Transform::from_scale(0.0, 1.0), 0.0, 0.0, 25.0),
        ];
        for (name, transform, sigma_x, sigma_y, offset_y) in cases {
            let actual = text_with_shadows(source.clone(), std::slice::from_ref(&shadow), Color::BLACK, transform);
            let mut expected_shadow = source.clone();
            crate::svg::filter_blur::blur_axes(&mut expected_shadow, sigma_x, sigma_y);
            let mut expected = Pixmap::new(160, 100).unwrap();
            expected.draw_pixmap(0, 0, expected_shadow.as_ref(), &PixmapPaint::default(),
                Transform::from_translate(0.0, offset_y), None);
            expected.draw_pixmap(0, 0, source.as_ref(), &PixmapPaint::default(),
                Transform::identity(), None);
            assert!(actual.data() == expected.data(), "{name}");
        }
    }

    #[test]
    fn native_rasterizer_applies_basic_svg_drop_shadow_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="30" height="20"><defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="30" height="20"><feDropShadow dx="8" dy="0" stdDeviation="0" flood-color="black"/></filter></defs><rect x="4" y="6" width="6" height="6" fill="red" filter="url(#f)"/></svg>"##,
            30,
            20,
        )
        .unwrap();
        assert!(painted_at(&data, 30, 6, 8));
        assert!(painted_at(&data, 30, 14, 8));
    }

    #[test]
    fn native_rasterizer_clips_filter_to_user_space_region() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="10" height="12">
                    <feFlood flood-color="black"/>
                </filter></defs>
                <rect width="24" height="12" fill="red" filter="url(#f)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 5, 6));
        assert!(!painted_at(&data, 24, 15, 6));
    }

    #[test]
    fn native_rasterizer_clips_filter_to_object_bounding_box_region() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><filter id="f" x="0" y="0" width="50%" height="100%">
                    <feFlood flood-color="black"/>
                </filter></defs>
                <rect x="4" y="2" width="12" height="8" fill="red" filter="url(#f)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 7, 6));
        assert!(!painted_at(&data, 24, 13, 6));
    }

    #[test]
    fn native_rasterizer_resolves_object_bounding_box_filter_primitive_units() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="24" height="12" primitiveUnits="objectBoundingBox">
                    <feOffset dx="50%" dy="0"/>
                </filter></defs>
                <rect x="2" y="3" width="8" height="4" fill="black" filter="url(#f)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(!painted_at(&data, 24, 3, 5));
        assert!(painted_at(&data, 24, 7, 5));
        assert!(!painted_at(&data, 24, 14, 5));
    }

    #[test]
    fn native_rasterizer_evaluates_svg_flood_and_composite_filter_results() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feFlood flood-color="red" result="paint"/>
                    <feComposite in="paint" in2="SourceGraphic" operator="in"/>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="blue" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r > 150 && g < 80 && b < 80 && a > 150,
            "composited pixel was {r},{g},{b},{a}"
        );
        assert_eq!(alpha_at(&data, 20, 15, 5), 0);
    }

    #[test]
    fn native_rasterizer_evaluates_svg_arithmetic_composite_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feFlood flood-color="rgb(0, 0, 255)" result="blue"/>
                    <feComposite in="SourceGraphic" in2="blue" operator="arithmetic" k2="0.5" k3="0.5"/>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="rgb(255, 0, 0)" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert_eq!((r, g, b, a), (188, 0, 188, 255),
            "default-linear arithmetic composite pixel was {r},{g},{b},{a}");
    }

    #[test]
    fn native_rasterizer_evaluates_svg_merge_filter_nodes() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feFlood flood-color="red" result="paint"/>
                    <feMerge>
                        <feMergeNode in="paint"/>
                        <feMergeNode in="SourceGraphic"/>
                    </feMerge>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="blue" fill-opacity="0.5" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, _, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r > 40 && b > 100 && a > 120,
            "merged rect pixel was {r},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_evaluates_svg_tile_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="12" height="8">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="12" height="8">
                    <feOffset dx="0" dy="0" x="2" y="2" width="3" height="2"/>
                    <feTile/>
                </filter></defs>
                <rect x="2" y="2" width="3" height="2" fill="black" filter="url(#f)"/>
            </svg>"##,
            12,
            8,
        )
        .unwrap();
        assert!(painted_at(&data, 12, 2, 2));
        assert!(painted_at(&data, 12, 7, 3));
        assert!(painted_at(&data, 12, 10, 5));
    }

    #[test]
    fn image_filter_uses_filter_subregion_and_svg_transform() {
        for (primitive_units, attrs, group_transform, expected) in [
            ("userSpaceOnUse", "", "", (20, 10, 120, 60)),
            ("userSpaceOnUse", "", "translate(7 3)", (34, 16, 134, 66)),
            ("userSpaceOnUse", "x='15' y='10' width='20' height='10'", "", (30, 20, 70, 40)),
            ("objectBoundingBox", "x='25%' y='50%' width='.5' height='.25'", "", (50, 40, 70, 50)),
        ] {
            let source = format!("<svg width='160' height='100' viewBox='0 0 80 50'><defs><filter id='f' filterUnits='userSpaceOnUse' x='10' y='5' width='50' height='25' primitiveUnits='{primitive_units}'><feImage {attrs} preserveAspectRatio='none' href='https://example.test/image.png'/></filter></defs><g transform='{group_transform}'><rect x='20' y='10' width='20' height='20' filter='url(#f)'/></g></svg>");
            let mut doc = parse_svg_document(&source).unwrap();
            assert!(doc.attach_external_resource("https://example.test/image.png", "https://example.test/",
                crate::html::DecodedImage::Raster(Arc::new(vec![255, 0, 0, 255]), 1, 1)));
            for dpr in [1, 2] {
                let data = rasterize_svg_document_to_rgba(&doc, 160 * dpr, 100 * dpr, (160.0, 100.0), Color::BLACK, None, None).unwrap();
                let (left, top, right, bottom) = expected;
                let (left, top, right, bottom) = (left * dpr as usize, top * dpr as usize, right * dpr as usize, bottom * dpr as usize);
                let width = 160 * dpr as usize;
                assert_eq!(alpha_at(&data, width, left - 1, top + 1), 0, "{primitive_units} {attrs}");
                assert_eq!(alpha_at(&data, width, left + 1, top + 1), 255, "{primitive_units} {attrs}");
                assert_eq!(alpha_at(&data, width, right - 1, bottom - 1), 255, "{primitive_units} {attrs}");
                assert_eq!(alpha_at(&data, width, right, bottom - 1), 0, "{primitive_units} {attrs}");
            }
        }
    }

    #[test]
    fn image_filter_sampling_uses_definition_ancestry_and_own_cascade() {
        for (defs, image, css, crisp) in [
            ("", "", "", false),
            ("style='image-rendering:crisp-edges'", "", "", true),
            ("style='image-rendering:crisp-edges'", "style='image-rendering:initial'", "", false),
            ("style='image-rendering:crisp-edges'", "style='image-rendering:inherit'", "", true),
            ("style='image-rendering:crisp-edges'", "style='image-rendering:unset'", "", true),
            ("", "style='image-rendering:auto'", "feImage{image-rendering:crisp-edges!important}", true),
            ("style='--quality:crisp-edges'", "style='image-rendering:var(--quality)'", "", true),
            ("", "image-rendering='optimizeSpeed'", "", true),
            ("", "image-rendering='optimizeQuality'", "", false),
        ] {
            let source = format!("<svg width='10' height='4'><style>{css}</style><defs {defs}><filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='10' height='4'><feImage {image} href='https://example.test/image.png' preserveAspectRatio='none'/></filter></defs><rect width='10' height='4' style='image-rendering:crisp-edges' filter='url(#f)'/></svg>");
            let mut doc = parse_svg_document(&source).unwrap();
            assert!(doc.attach_external_resource("https://example.test/image.png", "https://example.test/",
                crate::html::DecodedImage::Raster(Arc::new(vec![255,0,0,255,0,0,255,255]),2,1)));
            let pixels = rasterize_svg_document_to_rgba(&doc,10,4,(10.0,4.0),Color::BLACK,None,None).unwrap();
            let pixel = &pixels[(2*10+4)*4..(2*10+4)*4+4];
            assert_eq!(pixel[3],255,"{defs}/{image}/{css}: streamed image must remain available");
            if crisp {
                assert_eq!(pixel,&[255,0,0,255],"{defs}/{image}/{css}");
            } else {
                assert!(pixel[0]>0 && pixel[2]>0,"{defs}/{image}/{css}: expected smoothing, got {pixel:?}");
            }
        }
    }

    #[test]
    fn native_rasterizer_evaluates_svg_image_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="14" height="8">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="14" height="8">
                    <feImage x="6" y="3" width="4" height="2" href="data:image/svg+xml;base64,PHN2ZyB3aWR0aD0iMiIgaGVpZ2h0PSIxIj48cmVjdCB3aWR0aD0iMiIgaGVpZ2h0PSIxIiBmaWxsPSJibGFjayIvPjwvc3ZnPg=="/>
                </filter></defs>
                <rect x="1" y="1" width="2" height="2" fill="red" filter="url(#f)"/>
            </svg>"##,
            14,
            8,
        )
        .unwrap();
        assert_eq!(alpha_at(&data, 14, 2, 2), 0);
        assert!(painted_at(&data, 14, 7, 4));
    }

    #[test]
    fn native_rasterizer_evaluates_svg_convolve_matrix_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="9" height="7">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="9" height="7">
                    <feConvolveMatrix order="3" kernelMatrix="1 1 1 1 1 1 1 1 1" divisor="9"/>
                </filter></defs>
                <rect x="4" y="3" width="1" height="1" fill="black" filter="url(#f)"/>
            </svg>"##,
            9,
            7,
        )
        .unwrap();
        assert!(alpha_at(&data, 9, 4, 3) > 20);
        assert!(alpha_at(&data, 9, 3, 3) > 20);
        assert_eq!(alpha_at(&data, 9, 1, 1), 0);
    }

    #[test]
    fn native_rasterizer_evaluates_svg_blend_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feFlood flood-color="rgb(0, 0, 255)" result="blue"/>
                    <feBlend in="SourceGraphic" in2="blue" mode="multiply"/>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="rgb(255, 0, 0)" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r < 80 && g < 80 && b < 80 && a > 200,
            "multiply blend pixel was {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_evaluates_svg_displacement_map_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="10" height="7">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="10" height="7">
                    <feFlood flood-color="rgb(255, 128, 128)" result="map"/>
                    <feDisplacementMap in="SourceGraphic" in2="map" scale="2" xChannelSelector="R" yChannelSelector="G"/>
                </filter></defs>
                <rect x="4" y="3" width="2" height="1" fill="black" filter="url(#f)"/>
            </svg>"##,
            10,
            7,
        )
        .unwrap();
        // Default linearRGB turns the map's green 128 into 55. At scale 2,
        // dy rounds to -1, so the output moves down one row and left one column.
        assert!(painted_at(&data, 10, 3, 4));
        assert!(painted_at(&data, 10, 4, 4));
        assert!(!painted_at(&data, 10, 3, 3));
        assert!(!painted_at(&data, 10, 5, 4));
    }

    #[test]
    fn native_rasterizer_evaluates_svg_color_matrix_filter() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feColorMatrix type="matrix" values="0 0 1 0 0  0 1 0 0 0  1 0 0 0 0  0 0 0 1 0"/>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="rgb(255, 0, 0)" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r < 80 && g < 80 && b > 150 && a > 200,
            "color-matrix pixel was {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_evaluates_svg_color_matrix_hue_rotate() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feColorMatrix type="hueRotate" values="120"/>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="rgb(255, 0, 0)" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r < 120 && g > 80 && b < 120 && a > 200,
            "hue-rotate pixel was {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_evaluates_svg_color_matrix_luminance_to_alpha() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feColorMatrix type="luminanceToAlpha"/>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="rgb(255, 255, 255)" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r < 20 && g < 20 && b < 20 && a > 200,
            "luminance-to-alpha pixel was {r},{g},{b},{a}"
        );
    }

    #[test]
    fn native_rasterizer_evaluates_svg_component_transfer_linear() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feComponentTransfer>
                        <feFuncR type="linear" slope="0" intercept="0"/>
                        <feFuncB type="linear" slope="0" intercept="1"/>
                    </feComponentTransfer>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="rgb(255, 0, 0)" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (r, g, b, a) = rgba_at(&data, 20, 5, 5);
        assert!(
            r < 80 && g < 80 && b > 150 && a > 200,
            "component-transfer pixel was {r},{g},{b},{a}"
        );
    }

    fn component_transfer_scalar_oracle(input: &Pixmap, node: &SvgNode) -> Pixmap {
        let funcs = component_transfer_funcs(node);
        let mut out = Pixmap::new(input.width(), input.height()).unwrap();
        for (dst, src) in out.pixels_mut().iter_mut().zip(input.pixels()) {
            let (r, g, b, a) = pixel_unpremul_rgba(*src);
            let channel = |value: u8, func: Option<&ComponentTransferFunc>| -> f32 {
                let value = value as f32 / 255.0;
                func.map(|func| func.apply(value)).unwrap_or(value)
            };
            *dst = premul_from_unit_rgba(
                channel(r, funcs.r.as_ref()),
                channel(g, funcs.g.as_ref()),
                channel(b, funcs.b.as_ref()),
                channel(a, funcs.a.as_ref()),
            );
        }
        out
    }

    thread_local! {
        pub(super) static COMPONENT_TRANSFER_SCALAR_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn component_transfer_lut_cases() -> [&'static str; 9] {
        [
            "",
            r#"<feFuncR type="identity"/><feFuncG type="identity"/><feFuncB type="identity"/><feFuncA type="identity"/>"#,
            r#"<feFuncR type="gamma" amplitude="1.2" exponent="2.4" offset="-0.1"/><feFuncG type="gamma" amplitude="0.7" exponent="0.5" offset="0.2"/><feFuncB type="gamma" amplitude="-0.8" exponent="-0.5" offset="1.1"/><feFuncA type="gamma" amplitude="0.9" exponent="0.75" offset="0.05"/>"#,
            r#"<feFuncR type="gamma" amplitude="0" exponent="-1" offset="0.3"/><feFuncG type="gamma" exponent="100"/><feFuncB type="gamma" exponent="0"/><feFuncA type="gamma" exponent="-1"/>"#,
            r#"<feFuncR type="table" tableValues="-0.1 0.25 1.2 0.3"/><feFuncG type="table" tableValues="1 0"/><feFuncB type="table" tableValues="0.137 0.913"/><feFuncA type="table" tableValues="0 0.333 0.667 1"/>"#,
            r#"<feFuncR type="table" tableValues=""/><feFuncG type="table" tableValues="0.125"/><feFuncB type="discrete" tableValues=""/><feFuncA type="table" tableValues="0.371"/>"#,
            r#"<feFuncR type="discrete" tableValues="0 0.2 0.9 1"/><feFuncG type="discrete" tableValues="1 0.5 0"/><feFuncB type="discrete" tableValues="-1 2"/><feFuncA type="discrete" tableValues="0 0.1 0.333 0.9 1"/>"#,
            r#"<feFuncR type="linear" slope="2.3" intercept="-0.2"/><feFuncG type="linear" slope="-0.7" intercept="1.1"/><feFuncB type="linear" slope="0" intercept="0.137"/><feFuncA type="linear" slope="0.73" intercept="0.111"/>"#,
            r#"<feFuncR type="linear" slope="0" intercept="0"/><feFuncR type="gamma" exponent="1.7"/><feFuncB type="unknown"/><feFuncA type="linear" slope="0" intercept="0"/>"#,
        ]
    }

    #[test]
    fn component_transfer_lut_exhaustive_byte_inputs_and_alphas() {
        let mut input = Pixmap::new(256, 256).unwrap();
        for alpha in 0..=255u16 {
            for value in 0..=255u16 {
                input.pixels_mut()[usize::from(alpha) * 256 + usize::from(value)] =
                    PremultipliedColorU8::from_rgba(
                        value.min(alpha) as u8,
                        (255 - value).min(alpha) as u8,
                        ((value * 73) & 255).min(alpha) as u8,
                        alpha as u8,
                    )
                    .unwrap();
            }
        }
        for (case, functions) in component_transfer_lut_cases().iter().enumerate() {
            let source =
                format!("<svg><feComponentTransfer>{functions}</feComponentTransfer></svg>");
            let document = parse_svg_document(&source).unwrap();
            let node = document
                .root
                .children
                .iter()
                .find(|node| svg_tag_name(node).eq_ignore_ascii_case("feComponentTransfer"))
                .unwrap();
            let expected = component_transfer_scalar_oracle(&input, node);
            let actual = component_transfer_filter_pixmap(&input, node);
            for (index, (actual, expected)) in actual
                .data()
                .chunks_exact(4)
                .zip(expected.data().chunks_exact(4))
                .enumerate()
            {
                assert_eq!(
                    actual,
                    expected,
                    "case={case} alpha={} component={}",
                    index / 256,
                    index % 256
                );
            }
        }
    }

    #[test]
    fn component_transfer_small_image_exhaustive_byte_inputs_and_alphas() {
        assert!(!COMPONENT_TRANSFER_SCALAR_REFERENCE.get());
        let mut input = Pixmap::new(256, 1).unwrap();
        for (case, functions) in component_transfer_lut_cases().iter().enumerate() {
            let source =
                format!("<svg><feComponentTransfer>{functions}</feComponentTransfer></svg>");
            let document = parse_svg_document(&source).unwrap();
            let node = document
                .root
                .children
                .iter()
                .find(|node| svg_tag_name(node).eq_ignore_ascii_case("feComponentTransfer"))
                .unwrap();
            for alpha in 0..=255u16 {
                for value in 0..=255u16 {
                    input.pixels_mut()[usize::from(value)] = PremultipliedColorU8::from_rgba(
                        value.min(alpha) as u8,
                        (255 - value).min(alpha) as u8,
                        ((value * 73) & 255).min(alpha) as u8,
                        alpha as u8,
                    )
                    .unwrap();
                }
                let expected = component_transfer_scalar_oracle(&input, node);
                let actual = component_transfer_filter_pixmap(&input, node);
                assert!(
                    actual.data() == expected.data(),
                    "case={case} alpha={alpha}"
                );
            }
        }
    }

    #[test]
    fn component_transfer_lut_threshold_dimensions_match_scalar() {
        assert!(!COMPONENT_TRANSFER_SCALAR_REFERENCE.get());
        for (w, h) in [
            (1, 1),
            (7, 1),
            (20, 10),
            (255, 1),
            (16, 16),
            (257, 1),
            (17, 17),
        ] {
            let mut input = Pixmap::new(w, h).unwrap();
            for (i, pixel) in input.pixels_mut().iter_mut().enumerate() {
                let a = (i & 255) as u8;
                *pixel = PremultipliedColorU8::from_rgba(
                    ((i * 19) & 255).min(usize::from(a)) as u8,
                    ((i * 73) & 255).min(usize::from(a)) as u8,
                    ((i * 137) & 255).min(usize::from(a)) as u8,
                    a,
                )
                .unwrap();
            }
            for (case, functions) in component_transfer_lut_cases().iter().enumerate() {
                let source =
                    format!("<svg><feComponentTransfer>{functions}</feComponentTransfer></svg>");
                let document = parse_svg_document(&source).unwrap();
                let node = document
                    .root
                    .children
                    .iter()
                    .find(|node| svg_tag_name(node).eq_ignore_ascii_case("feComponentTransfer"))
                    .unwrap();
                let expected = component_transfer_scalar_oracle(&input, node);
                let actual = component_transfer_filter_pixmap(&input, node);
                assert!(actual.data() == expected.data(), "{w}x{h} case={case}");
            }
        }
    }

    #[test]
    #[ignore = "manual warmed scalar/LUT primitive and whole-filter ABBA; exclusive CPU slot"]
    fn component_transfer_lut_warmed_whole_filter_abba() {
        use std::time::Instant;
        fn cpu_ns() -> Option<u64> {
            #[cfg(target_os = "macos")]
            {
                unsafe extern "C" {
                    fn clock_gettime_nsec_np(clock_id: i32) -> u64;
                }
                Some(unsafe { clock_gettime_nsec_np(16) })
            }
            #[cfg(not(target_os = "macos"))]
            {
                None
            }
        }
        let repeats = std::env::var("SVG_COMPONENT_TRANSFER_BENCH_REPEATS")
            .ok()
            .map_or(12, |value| value.parse::<usize>().unwrap());
        assert!(repeats >= 4 && repeats % 2 == 0);
        let cases = component_transfer_lut_cases();
        for size in [32u32, 256, 1024] {
            let mut input = Pixmap::new(size, size).unwrap();
            for (i, pixel) in input.pixels_mut().iter_mut().enumerate() {
                let a = ((i * 37 + i / size as usize * 13) & 255) as u8;
                *pixel = PremultipliedColorU8::from_rgba(
                    ((i * 19) & 255).min(usize::from(a)) as u8,
                    ((i * 73) & 255).min(usize::from(a)) as u8,
                    ((i * 137) & 255).min(usize::from(a)) as u8,
                    a,
                )
                .unwrap();
            }
            for (case, functions) in [
                ("gamma", cases[2]),
                ("linear", cases[7]),
                ("identity", cases[1]),
            ] {
                let source = format!(
                    "<svg><filter filterUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{size}\" height=\"{size}\"><feComponentTransfer>{functions}</feComponentTransfer></filter><rect width=\"{size}\" height=\"{size}\"/></svg>"
                );
                let document = parse_svg_document(&source).unwrap();
                let filter = document
                    .root
                    .children
                    .iter()
                    .find(|node| svg_tag_name(node) == "filter")
                    .unwrap();
                let primitive = filter
                    .children
                    .iter()
                    .find(|node| svg_tag_name(node) == "feComponentTransfer")
                    .unwrap();
                let target = document
                    .root
                    .children
                    .iter()
                    .find(|node| svg_tag_name(node) == "rect")
                    .unwrap();
                let state = PaintState {
                    viewport_width: size as f32,
                    viewport_height: size as f32,
                    ..PaintState::default()
                };
                for whole in [false, true] {
                    let mut expected: Option<Vec<u8>> = None;
                    let mut cpu: [Vec<f64>; 2] = Default::default();
                    let mut wall: [Vec<f64>; 2] = Default::default();
                    for trial in 0..4 + repeats * 2 {
                        let scalar = [true, false, false, true][trial % 4];
                        COMPONENT_TRANSFER_SCALAR_REFERENCE.set(scalar);
                        let mut layer = whole.then(|| input.clone());
                        let wall_start = Instant::now();
                        let cpu_start = cpu_ns();
                        let actual = if whole {
                            apply_svg_filter(
                                layer.as_mut().unwrap(),
                                filter,
                                target,
                                &state,
                                Transform::identity(),
                                &[],
                                &[&document.root],
                            );
                            layer.unwrap()
                        } else {
                            component_transfer_filter_pixmap(
                                std::hint::black_box(&input),
                                primitive,
                            )
                        };
                        let cpu_elapsed = cpu_ns()
                            .zip(cpu_start)
                            .map(|(end, start)| (end - start) as f64 / 1_000_000.0);
                        let wall_elapsed = wall_start.elapsed().as_secs_f64() * 1000.0;
                        COMPONENT_TRANSFER_SCALAR_REFERENCE.set(false);
                        if let Some(expected) = &expected {
                            assert!(
                                actual.data() == expected.as_slice(),
                                "{size} case={case} whole={whole}"
                            );
                        } else {
                            expected = Some(actual.data().to_vec());
                        }
                        if trial >= 4 {
                            let mode = usize::from(scalar);
                            if let Some(elapsed) = cpu_elapsed {
                                cpu[mode].push(elapsed);
                            }
                            wall[mode].push(wall_elapsed);
                        }
                        std::hint::black_box(actual);
                    }
                    for mode in 0..2 {
                        cpu[mode].sort_by(f64::total_cmp);
                        wall[mode].sort_by(f64::total_cmp);
                        let cpu_median = (!cpu[mode].is_empty()).then(|| cpu[mode][repeats / 2]);
                        eprintln!(
                            "SVG_COMPONENT_ABBA size={size} case={case} whole={whole} scalar={} repeats={repeats} cpu_ms={cpu_median:.3?} wall_ms={:.3}",
                            mode == 1,
                            wall[mode][repeats / 2]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn native_rasterizer_evaluates_svg_component_transfer_table_alpha() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f">
                    <feComponentTransfer>
                        <feFuncA type="table" tableValues="0 0.5"/>
                    </feComponentTransfer>
                </filter></defs>
                <rect x="2" y="2" width="8" height="6" fill="black" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        let (_, _, _, a) = rgba_at(&data, 20, 5, 5);
        assert!((90..170).contains(&a), "alpha was {a}");
    }

    #[test]
    fn native_rasterizer_evaluates_svg_morphology_dilate() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="20" height="10"><feMorphology operator="dilate" radius="2"/></filter></defs>
                <rect x="8" y="4" width="2" height="2" fill="black" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        assert!(painted_at(&data, 20, 8, 4));
        assert!(painted_at(&data, 20, 6, 4));
        assert!(painted_at(&data, 20, 10, 4));
    }

    #[test]
    fn native_rasterizer_evaluates_svg_morphology_erode() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="20" height="10">
                <defs><filter id="f"><feMorphology operator="erode" radius="1"/></filter></defs>
                <rect x="6" y="2" width="8" height="6" fill="black" filter="url(#f)"/>
            </svg>"##,
            20,
            10,
        )
        .unwrap();
        assert_eq!(alpha_at(&data, 20, 6, 4), 0);
        assert!(painted_at(&data, 20, 8, 4));
    }

    #[test]
    fn native_rasterizer_paints_external_wordmark_svg_shape() {
        let data = rasterize_svg_to_rgba(
            r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" viewBox="0 0 140 22">
                <g clip-path="url(#a)">
                    <path fill="#0e65c0" d="M118 0h18v18h-18z"/>
                    <path fill="#000" d="M0 .5h18v17H0zM24 .5h18v17H24zM48 .5h18v17H48zM72 .5h18v17H72zM96 .5h18v17H96z"/>
                </g>
                <defs><clipPath id="a"><path fill="#fff" d="M0 0h140v21.42H0z"/></clipPath></defs>
            </svg>"##,
            140,
            22,
        )
        .unwrap();
        assert!(painted_at(&data, 140, 8, 8), "black wordmark path missing");
        let (r, g, b, a) = rgba_at(&data, 140, 125, 8);
        assert!(
            r < 40 && g > 70 && b > 140 && a > 200,
            "blue wordmark path was {r},{g},{b},{a}"
        );
    }
}
