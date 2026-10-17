//! Native SVG rasterization.

use super::filter_color::FilterColorSpace;
use super::geometry::{
    AlignX, AlignY, PreserveAspectRatio, SvgViewBox, intrinsic_size,
    parse_preserve_aspect_ratio, parse_view_box,
};
use super::path::{
    measure_path, number, number_list, parse_path_data, parse_transform_list, path_marker_subpaths,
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
    parse_stylesheet, resolve_var_references,
};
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
    shapes: HashMap<(String, u32), SvgShapedText>,
    transform: Transform,
    alpha: f32,
    align: TextAlign,
    baseline: TextBaseline,
    fill: crate::canvas::Color,
    stroke: crate::canvas::Color,
    stroke_geometry: Stroke,
}

impl<'a> SvgTextCanvas<'a> {
    fn new(pixmap: &'a mut Pixmap, fonts: &'a mut cosmic_text::FontSystem,
        cache: &'a mut GlyphRasterCache, state: &PaintState) -> Self {
        Self { pixmap, fonts, cache, request: state.font_request,
            features: state.font_features.clone(),
            family: state.font_family.clone(), size: state.font_size, shapes: HashMap::new(),
            transform: Transform::identity(), alpha: 1.0, align: TextAlign::Start,
            baseline: TextBaseline::Alphabetic, fill: to_canvas_color(Color::BLACK),
            stroke: to_canvas_color(Color::BLACK),
            stroke_geometry: Stroke {
                width: state.stroke_width, line_cap: state.stroke_linecap,
                line_join: state.stroke_linejoin, miter_limit: state.stroke_miterlimit,
                dash: state.stroke_dasharray.as_ref().and_then(|values| {
                    let basis = length_reference(LengthAxis::Normalized, state);
                    prepare_svg_dash(values, &state.stroke_dashoffset,
                        |value| resolve_path_distance(value, state, basis, 1.0) as f32)
                }),
            } }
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
        buffer.set_rich_text(self.fonts,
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
        self.shapes.remove(&(text.to_string(), scale.to_bits()))
            .unwrap_or_else(|| self.shape(text, scale))
    }

    fn measure_text(&mut self, text: &str) -> crate::canvas::TextMetrics {
        let shaped = self.take_shape(text, 1.0);
        let width = shaped.buffer.layout_runs().next().map_or(0.0, |run| run.line_w);
        self.shapes.insert((text.to_string(), 1.0_f32.to_bits()), shaped);
        crate::canvas::TextMetrics { width, ..Default::default() }
    }

    fn fill_text(&mut self, text: &str, x: f32, y: f32) { self.draw(text, x, y, false); }
    fn stroke_text(&mut self, text: &str, x: f32, y: f32) { self.draw(text, x, y, true); }

    fn draw(&mut self, text: &str, x: f32, y: f32, stroked: bool) {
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
        let y = y * scale - match self.baseline {
            TextBaseline::Top | TextBaseline::Hanging => 0.0,
            TextBaseline::Middle => self.size * SVG_CANVAS_LINE_HEIGHT_FACTOR * scale / 2.0,
            TextBaseline::Alphabetic => baseline,
            TextBaseline::Ideographic | TextBaseline::Bottom => self.size * SVG_CANVAS_LINE_HEIGHT_FACTOR * scale,
        };
        let color = if stroked { self.stroke } else { self.fill };
        let alpha = (f32::from(color.a) * self.alpha).round() as u8;
        if bitmap {
            crate::canvas::text::blit_shaped_buffer_resolved(self.pixmap, self.fonts, self.cache,
                &mut |_, key| shaped.options.get(&key.font_id).copied().unwrap_or_default(),
                &mut shaped.buffer, x + self.transform.tx, y + self.transform.ty,
                cosmic_text::Color::rgba(color.r, color.g, color.b, alpha), None);
        } else {
            let mut path = PathBuilder::new();
            let mut bitmaps = Vec::new();
            for run in shaped.buffer.layout_runs() {
                for glyph in run.glyphs {
                    let physical = glyph.physical((0.0, run.line_y), 1.0);
                    let options = shaped.options.get(&glyph.font_id).copied().unwrap_or_default();
                    let color_bitmap = !stroked && self.cache.image(self.fonts, physical.cache_key, options)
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
                    } else if !stroked {
                        if let Some(image) = self.cache.image(self.fonts, physical.cache_key, options).as_ref() {
                            bitmaps.push((physical, image.clone()));
                        }
                    }
                }
            }
            let mut paint = Paint::default();
            paint.set_color_rgba8(color.r, color.g, color.b, alpha);
            if let Some(path) = path.finish() {
                if stroked {
                    self.pixmap.stroke_path(&path, &paint, &self.stroke_geometry, self.transform, None);
                } else {
                    self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, None);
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
        self.shapes.insert((text.to_string(), scale.to_bits()), shaped);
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
        size: state.font_size,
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

#[derive(Clone)]
enum PaintSource {
    Color(Color),
    Url(String, Option<Color>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaintOp {
    Fill,
    Stroke,
}

#[derive(Clone)]
struct PaintState<'fonts> {
    target_id: Option<Arc<str>>,
    image_resources: Arc<HashMap<usize, super::tree::SvgImageResource>>,
    external_images_allowed: bool,
    image_rendering: crate::types::ImageRendering,
    inherited_image_rendering: crate::types::ImageRendering,
    filter_color_space: crate::types::SvgFilterColorInterpolation,
    inherited_filter_color_space: crate::types::SvgFilterColorInterpolation,
    text_system: Option<Rc<RefCell<BorrowedSvgText<'fonts>>>>,
    dom_root: Option<&'fonts WebCore>,
    remaining_nodes: Rc<Cell<usize>>,
    displayed: bool,
    visible: bool,
    current_color: Color,
    fill: Option<PaintSource>,
    stroke: Option<PaintSource>,
    custom_props: HashMap<String, String>,
    initial_custom_props: Arc<HashMap<String, String>>,
    font_family: String,
    font_size: f32,
    inherited_font_size: f32,
    root_font_size: f32,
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
    text_align: TextAlign,
    text_baseline: TextBaseline,
    direction: Direction,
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
    fill_rule: FillRule,
    clip_rule: FillRule,
    mask_type: MaskType,
    inherited_mask_type: MaskType,
    mask: Option<String>,
    stop_color: Color,
    stop_opacity: f32,
    flood_color: Option<Color>,
    flood_opacity: f32,
    inherited_flood_color: Color,
    inherited_flood_opacity: f32,
    paint_order: [PaintOp; 2],
    opacity: f32,
}

impl Default for PaintState<'_> {
    fn default() -> Self {
        let font_size = 16.0;
        Self {
            target_id: None,
            image_resources: Default::default(),
            external_images_allowed: true,
            image_rendering: crate::types::ImageRendering::Auto,
            inherited_image_rendering: crate::types::ImageRendering::Auto,
            filter_color_space: crate::types::SvgFilterColorInterpolation::default(),
            inherited_filter_color_space: crate::types::SvgFilterColorInterpolation::default(),
            text_system: None,
            dom_root: None,
            remaining_nodes: Rc::new(Cell::new(65_536)),
            displayed: true,
            visible: true,
            current_color: Color::BLACK,
            fill: Some(PaintSource::Color(Color::BLACK)),
            stroke: None,
            custom_props: HashMap::new(),
            initial_custom_props: Arc::new(HashMap::new()),
            font_family: "sans-serif".to_string(),
            font_size,
            inherited_font_size: font_size,
            root_font_size: font_size,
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
            text_align: TextAlign::Start,
            text_baseline: TextBaseline::Alphabetic,
            direction: Direction::LTR,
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
            fill_rule: FillRule::Winding,
            clip_rule: FillRule::Winding,
            mask_type: MaskType::Luminance,
            inherited_mask_type: MaskType::Luminance,
            mask: None,
            stop_color: Color::BLACK,
            stop_opacity: 1.0,
            flood_color: Some(Color::BLACK),
            flood_opacity: 1.0,
            inherited_flood_color: Color::BLACK,
            inherited_flood_opacity: 1.0,
            paint_order: [PaintOp::Fill, PaintOp::Stroke],
            opacity: 1.0,
        }
    }
}

pub fn rasterize_svg_to_rgba(svg: &str, width: u32, height: u32) -> Option<Vec<u8>> {
    let doc = parse_svg_document(svg).ok()?;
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
        &HashMap::new(),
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
    custom_props: &HashMap<String, String>,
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
    custom_props: &HashMap<String, String>,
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
    custom_props: &HashMap<String, String>,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<f32>,
) -> Option<Vec<u8>> {
    rasterize_svg_document_with_viewport(doc, width, height, intrinsic_size, current_color,
        fill, stroke, custom_props, dom_root, document_ids, fonts, root_font_size, None)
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
        &HashMap::new(), None, None, fonts, None, Some(viewport))
}

fn rasterize_svg_document_with_viewport(
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic_size: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    custom_props: &HashMap<String, String>,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    root_font_size: Option<f32>,
    viewport: Option<super::geometry::SvgImageViewport>,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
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
    let vb = doc
        .root
        .attr_ascii_case_insensitive("viewBox")
        .and_then(|v| parse_view_box(Some(v)));
    let (viewport_w, viewport_h) = viewport.map_or((width as f32, height as f32),
        |viewport| (viewport.width, viewport.height));
    let transform = if let Some(vb) = vb {
        view_box_transform(
            vb,
            viewport_w,
            viewport_h,
            parse_preserve_aspect_ratio(
                doc.root.attr_ascii_case_insensitive("preserveAspectRatio"),
            ),
        )
    } else if viewport.is_some() {
        Transform::identity()
    } else {
        let sx = if iw > 0.0 { width as f32 / iw } else { 1.0 };
        let sy = if ih > 0.0 { height as f32 / ih } else { 1.0 };
        Transform::from_row(sx, 0.0, 0.0, sy, 0.0, 0.0)
    };
    let transform = if viewport.is_some() {
        transform.post_scale(width as f32 / viewport_w, height as f32 / viewport_h)
    } else { transform };
    let mut id_map = HashMap::new();
    if let Some(ids) = document_ids {
        id_map.extend(ids.iter().map(|(id, node)| (id.clone(), *node)));
    }
    collect_id_nodes(&doc.root, &mut id_map);
    collect_external_ids(doc, &mut id_map);
    let styles = collect_style_rules(&doc.root);
    let mut initial_state = PaintState::default();
    if let Some(size) = root_font_size.filter(|size| size.is_finite() && *size >= 0.0) {
        initial_state.root_font_size = size;
        initial_state.outer_root_font_size = true;
    }
    initial_state.target_id = doc.target_id.clone();
    initial_state.external_images_allowed = !doc.image_document && viewport.is_none();
    let mut images = HashMap::new();
    collect_svg_images(doc, &mut images);
    initial_state.image_resources = Arc::new(images);
    initial_state.dom_root = dom_root;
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
    let (viewport_width, viewport_height) = if viewport.is_some() && vb.is_none() {
        (viewport_w, viewport_h)
    } else { viewport_user_size(vb, iw, ih, width, height) };
    initial_state.viewport_width = viewport_width;
    initial_state.viewport_height = viewport_height;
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
    Some(pixmap.take())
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

fn collect_external_ids<'a>(doc: &'a SvgDocument, ids: &mut HashMap<String, &'a SvgNode>) {
    for (source, external) in doc.external_documents.iter() {
        ids.insert(format!("{source}#"), &external.root);
        let mut local = HashMap::new();
        collect_id_nodes(&external.root, &mut local);
        for (id, node) in local {
            ids.insert(format!("{source}#{id}"), node);
        }
    }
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
    let mut ids = HashMap::new();
    let mut masks = HashMap::new();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        if node.tag == "svg" {
            if let Some(doc) = node.svg_document.as_ref() {
                collect_external_ids(doc, &mut ids);
                let mut svg_nodes = vec![&doc.root];
                while let Some(svg) = svg_nodes.pop() {
                    if let Some(id) = svg.attr("id") {
                        ids.entry(id.to_string()).or_insert(svg);
                        if matches!(svg.kind, SvgElementKind::Mask) {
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
    paint_node_impl(node, pixmap, inherited, transform, ids, styles, ancestors,
        stack, clip, allow_filter, dom_node, false);
}

fn paint_node_impl<'a>(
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
    filter_source: bool,
) {
    // Reference expansion can be exponentially larger than the parsed tree.
    let remaining = inherited.remaining_nodes.get();
    if remaining == 0 || stack.len() >= 64 || ancestors.len() >= 256 {
        return;
    }
    inherited.remaining_nodes.set(remaining - 1);
    #[cfg(test)]
    SVG_CONTAINER_PAINT_OPERATIONS.with(|count| {
        let (nodes, layers) = count.get();
        count.set((nodes + 1, layers));
    });
    let mut state = if filter_source { inherited }
        else { state_for_node(node, inherited, styles, ancestors, dom_node) };
    if !state.displayed || !state.visible || elide_zero_opacity_container(state.opacity) {
        return;
    }
    let mut transform = if filter_source { transform } else { node
        .attr_ascii_case_insensitive("transform")
        .and_then(parse_transform_list)
        .map(|local| transform.pre_concat(local))
        .unwrap_or(transform) };
    let mut nested_viewport_clip = None;
    if !filter_source && matches!(node.kind, SvgElementKind::Svg) && !ancestors.is_empty() {
        let viewport_transform = transform;
        let viewport_w = attr_length(node, "width", LengthAxis::X, &state)
            .unwrap_or(state.viewport_width)
            .max(0.0);
        let viewport_h = attr_length(node, "height", LengthAxis::Y, &state)
            .unwrap_or(state.viewport_height)
            .max(0.0);
        let x = attr_length(node, "x", LengthAxis::X, &state).unwrap_or(0.0);
        let y = attr_length(node, "y", LengthAxis::Y, &state).unwrap_or(0.0);
        state.viewport_width = viewport_w;
        state.viewport_height = viewport_h;
        if !state.overflow_visible {
            nested_viewport_clip = nested_svg_viewport_mask(
                pixmap.width(),
                pixmap.height(),
                viewport_transform,
                x,
                y,
                viewport_w,
                viewport_h,
                clip,
            );
        }
        transform = transform.pre_translate(x, y);
        if let Some(vb) = node
            .attr_ascii_case_insensitive("viewBox")
            .and_then(|value| parse_view_box(Some(value)))
        {
            transform = transform.pre_concat(view_box_transform(
                vb,
                viewport_w,
                viewport_h,
                parse_preserve_aspect_ratio(
                    node.attr_ascii_case_insensitive("preserveAspectRatio"),
                ),
            ));
        }
    }
    let local_mask = if filter_source { None } else { compositing_mask_for_node(
        node,
        &state,
        pixmap.width(),
        pixmap.height(),
        transform,
        ids,
        styles,
        ancestors,
        stack,
        nested_viewport_clip.as_ref().or(clip),
    ) };
    let active_clip = local_mask
        .as_ref()
        .or(nested_viewport_clip.as_ref())
        .or(clip);
    if allow_filter && !filter_source {
        if let Some(id) = node.attr("filter").and_then(parse_url_id) {
            if !stack.iter().any(|seen| seen == id) {
                if let Some(filter_node) =
                    ids.get(id).copied().filter(|node| is_svg_filter_node(node))
                {
                    let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
                        return;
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
                    paint_node_impl(
                        node,
                        &mut layer,
                        source_state,
                        transform,
                        ids,
                        styles,
                        ancestors,
                        stack,
                        None,
                        true,
                        dom_node,
                        true,
                    );
                    stack.pop();
                    apply_svg_filter(&mut layer, filter_node, node, &state, transform, styles, ancestors);
                    let paint = PixmapPaint { opacity: state.opacity.clamp(0.0, 1.0),
                        ..PixmapPaint::default() };
                    pixmap.draw_pixmap(
                        0,
                        0,
                        layer.as_ref(),
                        &paint,
                        Transform::identity(),
                        active_clip,
                    );
                    return;
                }
            }
        }
    }
    if matches!(node.kind, SvgElementKind::Switch) {
        if state.opacity < 0.999 {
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
            let mut child_state = state.clone();
            child_state.opacity = 1.0;
            paint_switch_child(
                node,
                &mut layer,
                child_state,
                transform,
                ids,
                styles,
                ancestors,
                stack,
                active_clip,
                allow_filter,
                dom_node,
            );
            let paint = PixmapPaint {
                opacity: state.opacity.clamp(0.0, 1.0),
                blend_mode: tiny_skia::BlendMode::SourceOver,
                quality: tiny_skia::FilterQuality::Nearest,
            };
            pixmap.draw_pixmap(
                0,
                0,
                layer.as_ref(),
                &paint,
                Transform::identity(),
                active_clip,
            );
        } else {
            paint_switch_child(
                node,
                pixmap,
                state,
                transform,
                ids,
                styles,
                ancestors,
                stack,
                active_clip,
                allow_filter,
                dom_node,
            );
        }
        return;
    }
    if matches!(
        node.kind,
        SvgElementKind::Svg
            | SvgElementKind::Group
            | SvgElementKind::Anchor
            | SvgElementKind::Stop
            | SvgElementKind::Unknown(_)
    ) && state.opacity < 0.999
    {
        // This branch composites the complete child layer with group opacity.
        // Filters above retain their existing ordering; ID collection is separate.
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
        let mut child_state = state.clone();
        child_state.opacity = 1.0;
        paint_children(
            node,
            &mut layer,
            child_state,
            transform,
            ids,
            styles,
            ancestors,
            stack,
            active_clip,
            allow_filter,
            dom_node,
        );
        let paint = PixmapPaint {
            opacity: state.opacity.clamp(0.0, 1.0),
            blend_mode: tiny_skia::BlendMode::SourceOver,
            quality: tiny_skia::FilterQuality::Nearest,
        };
        pixmap.draw_pixmap(
            0,
            0,
            layer.as_ref(),
            &paint,
            Transform::identity(),
            active_clip,
        );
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
            paint_use(
                node,
                pixmap,
                state.clone(),
                transform,
                ids,
                styles,
                ancestors,
                stack,
                active_clip,
            );
            return;
        }
        SvgElementKind::Rect => {
            if let Some(path) = rect_path(node, &state) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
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
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
        }
        SvgElementKind::Line => {
            if let Some(path) = line_path(node, &state) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
            paint_line_markers(
                node,
                pixmap,
                state.clone(),
                transform,
                ids,
                styles,
                ancestors,
                stack,
                active_clip,
            );
        }
        SvgElementKind::Polyline => {
            let points = points_list(node, &state);
            if let Some(path) = points_path_from_pairs(&points, false) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
            paint_poly_markers(
                node,
                &points,
                false,
                pixmap,
                state.clone(),
                transform,
                ids,
                styles,
                ancestors,
                stack,
                active_clip,
            );
        }
        SvgElementKind::Polygon => {
            let points = points_list(node, &state);
            if let Some(path) = points_path_from_pairs(&points, true) {
                paint_path(
                    pixmap,
                    &path,
                    node,
                    &state,
                    transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    active_clip,
                );
            }
            paint_poly_markers(
                node,
                &points,
                true,
                pixmap,
                state.clone(),
                transform,
                ids,
                styles,
                ancestors,
                stack,
                active_clip,
            );
        }
        SvgElementKind::Path => {
            if let Some(d) = node.attr("d").or_else(|| node.attr("D")) {
                if let Some(path) = parse_path_data(d) {
                    paint_path(
                        pixmap,
                        &path,
                        node,
                        &state,
                        transform,
                        ids,
                        styles,
                        ancestors,
                        stack,
                        active_clip,
                    );
                }
                for subpath in path_marker_subpaths(d) {
                    paint_poly_markers(
                        node,
                        &subpath.points,
                        subpath.closed,
                        pixmap,
                        state.clone(),
                        transform,
                        ids,
                        styles,
                        ancestors,
                        stack,
                        active_clip,
                    );
                }
            }
        }
        SvgElementKind::ForeignObject => {
            paint_foreign_object(node, pixmap, &state, transform, active_clip);
        }
        SvgElementKind::Image => {
            paint_image(node, pixmap, &state, transform, active_clip);
        }
        SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath => {
            paint_text(
                node,
                pixmap,
                &state,
                transform,
                active_clip,
                ids,
                styles,
                ancestors,
                dom_node,
            );
            return;
        }
        _ => {}
    }
    paint_children(
        node,
        pixmap,
        state,
        transform,
        ids,
        styles,
        ancestors,
        stack,
        active_clip,
        allow_filter,
        dom_node,
    );
}

fn paint_children<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: PaintState,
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
        paint_node(
            child,
            pixmap,
            state.clone(),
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
    state: PaintState,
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
        paint_node(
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
    let mut cursor = TextCursor {
        x: attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0),
        y: attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0),
    };
    if !has_text_position_lists(node) {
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
    if let Some(clip) = clip {
        let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
            return;
        };
        paint_text_tree(
            node,
            &mut layer,
            state,
            transform,
            ids,
            styles,
            ancestors,
            &mut cursor,
            &mut Vec::new(),
            false,
            font_system,
            swash_cache,
            dom_node,
        );
        let pp = PixmapPaint::default();
        pixmap.draw_pixmap(0, 0, layer.as_ref(), &pp, Transform::identity(), Some(clip));
    } else {
        paint_text_tree(
            node,
            pixmap,
            state,
            transform,
            ids,
            styles,
            ancestors,
            &mut cursor,
            &mut Vec::new(),
            false,
            font_system,
            swash_cache,
            dom_node,
        );
    }
}

struct TextCursor {
    x: f32,
    y: f32,
}

struct TextPositions {
    lists: [Vec<f32>; 4],
    index: usize,
}

impl TextPositions {
    fn for_node(node: &SvgNode) -> Self {
        Self {
            lists: ["x", "y", "dx", "dy"].map(|name| {
                node.attr_ascii_case_insensitive(name)
                    .map(svg_text_length_list)
                    .unwrap_or_default()
            }),
            index: 0,
        }
    }
}

fn positioned_text_active(positions: &[TextPositions]) -> bool {
    positions
        .iter()
        .any(|frame| frame.lists.iter().any(|list| list.len() > 1))
}

fn paint_text_tree<'a>(
    node: &'a SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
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
    let mut node_positions = TextPositions::for_node(node);
    if !positioned_text_active(positions) && !has_text_position_lists(node) {
        // Scalar positions were applied when entering this ordinary text run.
        // A deeper list must not apply those offsets a second time.
        for list in &mut node_positions.lists {
            list.clear();
        }
    }
    positions.push(node_positions);
    let target_length = attr_length(node, "textLength", LengthAxis::X, state);
    let length_adjust = node
        .attr_ascii_case_insensitive("lengthAdjust")
        .unwrap_or("spacing")
        .trim();
    let direct_runs = node.content().filter_map(|part| match part {
        SvgContent::Text(text) => Some(text),
        _ => None,
    });
    let split_runs = node
        .content()
        .filter(|part| matches!(part, SvgContent::Text(_)))
        .count()
        > 1;
    let direct_count = node.text.chars().count();
    let mut direct_index = 0;
    // Share the existing direct-text length adjustment across run boundaries.
    let split_spacing = if state.font_size > 0.0 && split_runs && direct_count > 1 && target_length.is_some() {
        let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
        let natural = direct_runs
            .map(|text| canvas.measure_text(text).width)
            .sum();
        text_length_extra_spacing(&node.text, natural, target_length)
    } else {
        0.0
    };

    let mut content_state = state.clone();
    let anchor_here = !chunk_anchored
        && split_runs
        && matches!(
            state.text_align,
            TextAlign::Center | TextAlign::End | TextAlign::Right
        )
        && !positioned_text_active(positions)
        && text_is_single_chunk(node);
    if anchor_here {
        let advance = measure_text_tree_advance(
            node,
            pixmap,
            state,
            styles,
            ancestors,
            font_system,
            swash_cache,
            dom_node,
        );
        cursor.x -= match state.text_align {
            TextAlign::Center => advance / 2.0,
            TextAlign::End | TextAlign::Right => advance,
            _ => 0.0,
        };
        content_state.text_align = TextAlign::Start;
    }
    if chunk_anchored {
        content_state.text_align = TextAlign::Start;
    }

    ancestors.push(node);
    for part in node.content() {
        let (index, child) = match part {
            SvgContent::Text(text) => {
                if positioned_text_active(positions) {
                    let _ = paint_positioned_text_onto(
                        pixmap,
                        &content_state,
                        transform,
                        positions,
                        text,
                        cursor,
                        font_system,
                        swash_cache,
                    );
                } else {
                    let mut run_state = content_state.clone();
                    run_state.letter_spacing += split_spacing;
                    let advance = paint_text_onto(
                        pixmap,
                        &run_state,
                        transform,
                        text,
                        cursor.x,
                        cursor.y,
                        if split_runs { None } else { target_length },
                        length_adjust,
                        font_system,
                        swash_cache,
                    );
                    let count = text.chars().count();
                    let gaps =
                        count.saturating_sub(usize::from(direct_index + count == direct_count));
                    cursor.x += advance + split_spacing * gaps as f32;
                    for frame in positions.iter_mut() {
                        frame.index += count;
                    }
                }
                direct_index += text.chars().count();
                continue;
            }
            SvgContent::Element(index, child) => (index, child),
        };
        if !matches!(
            child.kind,
            SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath
        ) {
            continue;
        }
        let child_dom = dom_node.and_then(|dom| svg_dom_child(dom, index));
        let child_state =
            state_for_node(child, content_state.clone(), styles, ancestors, child_dom);
        if matches!(child.kind, SvgElementKind::TextPath) {
            cursor.x += paint_text_path(
                child,
                pixmap,
                &child_state,
                transform,
                ids,
                font_system,
                swash_cache,
            );
            let count = collect_svg_text(child).chars().count();
            for frame in positions.iter_mut() {
                frame.index += count;
            }
            continue;
        }
        let old_cursor = TextCursor {
            x: cursor.x,
            y: cursor.y,
        };
        if !positioned_text_active(positions) && !has_text_position_lists(child) {
            if let Some(x) = attr_length(child, "x", LengthAxis::X, &child_state) {
                cursor.x = x;
            }
            if let Some(y) = attr_length(child, "y", LengthAxis::Y, &child_state) {
                cursor.y = y;
            }
            cursor.x += attr_length(child, "dx", LengthAxis::X, &child_state).unwrap_or(0.0);
            cursor.y += attr_length(child, "dy", LengthAxis::Y, &child_state).unwrap_or(0.0);
        }
        paint_text_tree(
            child,
            pixmap,
            &child_state,
            transform,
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

fn text_is_single_chunk(node: &SvgNode) -> bool {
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
                && !has_text_position_lists(child)
                && text_is_single_chunk(child)
        })
}

fn measure_text_tree_advance<'a>(
    node: &'a SvgNode,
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
        node.content().filter_map(|part| match part {
            SvgContent::Text(text) => Some(canvas.measure_text(text).width),
            _ => None,
        }).sum()
    } else {
        0.0
    };
    let mut advance = text_length_adjusted_advance(
        &node.text,
        direct,
        attr_length(node, "textLength", LengthAxis::X, state),
    );
    ancestors.push(node);
    for (index, child) in node.children.iter().enumerate() {
        if matches!(child.kind, SvgElementKind::Text | SvgElementKind::Tspan) {
            let child_dom = dom_node.and_then(|dom| svg_dom_child(dom, index));
            let child_state = state_for_node(child, state.clone(), styles, ancestors, child_dom);
            advance += attr_length(child, "dx", LengthAxis::X, &child_state).unwrap_or(0.0);
            advance += measure_text_tree_advance(
                child,
                pixmap,
                &child_state,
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

fn has_text_position_lists(node: &SvgNode) -> bool {
    ["x", "y", "dx", "dy"].iter().any(|name| {
        node.attr_ascii_case_insensitive(name).is_some_and(|value| {
            value
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(number)
                .nth(1)
                .is_some()
        })
    })
}

fn paint_positioned_text_onto(
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    positions: &mut [TextPositions],
    text: &str,
    cursor: &mut TextCursor,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> f32 {
    let text = svg_directional_text(text, state.direction);
    let mut paint_state = state.clone();
    paint_state.text_align = TextAlign::Start;
    let mut total = 0.0;
    for ch in text.chars() {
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
        let s = ch.to_string();
        let advance = paint_text_onto(
            pixmap,
            &paint_state,
            transform,
            &s,
            cursor.x,
            cursor.y,
            None,
            "spacing",
            font_system,
            swash_cache,
        );
        cursor.x += advance;
        total += advance;
        for frame in positions.iter_mut() {
            frame.index += 1;
        }
    }
    total
}

fn svg_text_length_list(value: &str) -> Vec<f32> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|part| number(part))
        .collect()
}

fn paint_text_path(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &SvgNode>,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut GlyphRasterCache,
) -> f32 {
    let text = collect_svg_text(node);
    if text.is_empty() || state.font_size <= 0.0 {
        return 0.0;
    }
    let text = svg_directional_text(&text, state.direction);
    let Some(id) = href_id(node) else {
        return 0.0;
    };
    let Some(path_node) = ids.get(id).copied() else {
        return 0.0;
    };
    let Some(data) = path_node.attr("d").or_else(|| path_node.attr("D")) else {
        return 0.0;
    };
    let Some(path) = parse_path_data(data) else {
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

    let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
    canvas.set_global_alpha(state.opacity);
    canvas.set_text_align(TextAlign::Start);
    canvas.set_text_baseline(state.text_baseline);
    let natural_advance = canvas.measure_text(&text).width;
    let start_offset = text_path_start_offset(node, path_node, state, total_len);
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
    let direction = if single_closed_subpath && matches!(state.direction, Direction::RTL) {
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
    let mut distance = start_offset + anchor_shift;
    let mut unscaled_distance = 0.0f32;

    for ch in text.chars() {
        let s = ch.to_string();
        let char_advance = canvas.measure_text(&s).width;
        let mid = if let Some(target) = scaled_target_length {
            let scale = if natural_advance > f32::EPSILON {
                target / natural_advance
            } else {
                1.0
            };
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
        let point = text_path_glyph_distance(
            mid,
            start_offset,
            total_len,
            single_closed_subpath,
            state.text_align,
            state.direction,
        )
        .and_then(|distance| samples.point_at_distance(distance));
        if let Some((mut x, mut y, angle)) = point {
            if side_right {
                let offset = state.font_size.max(1.0);
                x += -angle.sin() * offset;
                y += angle.cos() * offset;
            }
            let local = transform
                .pre_translate(x, y + state.baseline_shift)
                .pre_rotate(angle.to_degrees())
                .pre_translate(-char_advance / 2.0, 0.0);
            canvas.set_transform(Matrix::from_tiny_skia(local));
            if let Some(color) = state.fill.as_ref().and_then(flat_paint_color) {
                canvas.set_fill_color(to_canvas_color(color));
                canvas.fill_text(&s, 0.0, 0.0);
            }
            if let Some(color) = state.stroke.as_ref().and_then(flat_paint_color) {
                if state.stroke_width > 0.0 {
                    canvas.set_stroke_color(to_canvas_color(color));
                    canvas.set_line_width(state.stroke_width);
                    canvas.stroke_text(&s, 0.0, 0.0);
                }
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

fn collect_svg_text(node: &SvgNode) -> String {
    let text = collect_svg_text_raw(node);
    if svg_text_preserves_space(node) {
        text
    } else {
        collapse_svg_text_whitespace(&text)
    }
}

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

fn svg_text_preserves_space(node: &SvgNode) -> bool {
    node.attr_ascii_case_insensitive("xml:space")
        .or_else(|| node.attr_ascii_case_insensitive("space"))
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("preserve"))
}

fn collapse_svg_text_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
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

fn path_distance_scale(node: &SvgNode, measured_length: impl FnOnce() -> f32) -> f64 {
    node.attr_ascii_case_insensitive("pathLength")
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|length| length.is_finite() && *length > 0.0)
        .map(|author| f64::from(measured_length()) / author)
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
    let distance = value.resolve_vp(
        state.font_size, (f64::from(percentage_basis) / scale) as f32,
        state.root_font_size, state.viewport_width, state.viewport_height,
    );
    f64::from(distance) * scale
}

fn text_path_start_offset(
    node: &SvgNode, path_node: &SvgNode, state: &PaintState, path_len: f32,
) -> f32 {
    let Some(raw) = node.attr_ascii_case_insensitive("startOffset") else {
        return 0.0;
    };
    let Some(value) = crate::css::svg_stroke::parse_distance(raw, false) else {
        return 0.0;
    };
    resolve_path_distance(&value, state, path_len,
        path_distance_scale(path_node, || path_len)) as f32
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
    let text = svg_directional_text(text, state.direction);
    let mut canvas = SvgTextCanvas::new(pixmap, font_system, swash_cache, state);
    canvas.set_transform(Matrix::from_tiny_skia(transform));
    canvas.set_global_alpha(state.opacity);
    canvas.set_text_align(state.text_align);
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
        paint_spaced_text_onto(
            &mut canvas,
            state,
            &text,
            x,
            y,
            adjusted_advance,
            total_letter_spacing,
        );
        return adjusted_advance;
    }
    if let Some(color) = state.fill.as_ref().and_then(flat_paint_color) {
        canvas.set_fill_color(to_canvas_color(color));
        canvas.fill_text(&text, x, y);
    }
    if let Some(color) = state.stroke.as_ref().and_then(flat_paint_color) {
        if state.stroke_width > 0.0 {
            canvas.set_stroke_color(to_canvas_color(color));
            canvas.set_line_width(state.stroke_width);
            canvas.stroke_text(&text, x, y);
        }
    }
    adjusted_advance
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
    let mut cursor = match state.text_align {
        TextAlign::Center => x - adjusted_advance / 2.0,
        TextAlign::End | TextAlign::Right => x - adjusted_advance,
        TextAlign::Start | TextAlign::Left => x,
    };
    canvas.set_text_align(TextAlign::Start);
    for ch in text.chars() {
        let s = ch.to_string();
        let char_advance = canvas.measure_text(&s).width;
        if let Some(color) = state.fill.as_ref().and_then(flat_paint_color) {
            canvas.set_fill_color(to_canvas_color(color));
            canvas.fill_text(&s, cursor, y);
        }
        if let Some(color) = state.stroke.as_ref().and_then(flat_paint_color) {
            if state.stroke_width > 0.0 {
                canvas.set_stroke_color(to_canvas_color(color));
                canvas.set_line_width(state.stroke_width);
                canvas.stroke_text(&s, cursor, y);
            }
        }
        cursor += char_advance + letter_spacing;
        if ch.is_whitespace() {
            cursor += state.word_spacing;
        }
    }
}

fn text_length_adjusted_advance(text: &str, measured: f32, target_length: Option<f32>) -> f32 {
    if text.chars().count() > 1 {
        target_length
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(measured)
    } else {
        measured
    }
}

fn text_length_extra_spacing(text: &str, measured: f32, target_length: Option<f32>) -> f32 {
    let count = text.chars().count();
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
        PaintSource::Url(_, fallback) => *fallback,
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
) {
    let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
    let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
    let w = attr_length(node, "width", LengthAxis::X, state).unwrap_or(0.0);
    let h = attr_length(node, "height", LengthAxis::Y, state).unwrap_or(0.0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let fragment = foreign_object_html_fragment(node);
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
            let html = format!(
                r#"<!doctype html><html><head><style>html,body{{margin:0;padding:0;background:transparent;overflow:hidden;}}</style></head><body>{}</body></html>"#,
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

fn foreign_object_html_fragment(node: &SvgNode) -> String {
    let mut out = String::new();
    for part in node.content() {
        match part {
            SvgContent::Text(text) => out.push_str(&escape_html_text(text)),
            SvgContent::Element(_, child) => serialize_svg_subtree_as_markup(child, &mut out),
        }
    }
    out
}

fn serialize_svg_subtree_as_markup(node: &SvgNode, out: &mut String) {
    let tag = svg_tag_name(node);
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
            SvgContent::Element(_, child) => serialize_svg_subtree_as_markup(child, out),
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

fn image_pixels(node: &SvgNode, href: &str, state: &PaintState) -> Option<(Arc<Vec<u8>>, u32, u32)> {
    if !state.external_images_allowed && !href.starts_with("data:") { return None; }
    if let Some(resource) = state.image_resources.get(&(node as *const SvgNode as usize)) {
        return resource.pixels();
    }
    // Remote references are published by the resource loader, never fetched by paint.
    if href.starts_with("http://") || href.starts_with("https://") || href.starts_with("//") {
        return None;
    }
    crate::images::load_paint_image_from_src(href, "")
}

fn paint_image(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: &PaintState,
    transform: Transform,
    clip: Option<&Mask>,
) {
    let href = node
        .attr("href")
        .or_else(|| node.attr("xlink:href"))
        .or_else(|| {
            node.attributes
                .iter()
                .find(|a| a.namespace.as_deref() == Some("xlink") && a.name == "href")
                .map(|a| a.value.as_str())
        });
    let Some(href) = href else {
        return;
    };
    let Some((rgba, iw, ih)) = image_pixels(node, href, state) else {
        return;
    };
    if iw == 0 || ih == 0 {
        return;
    }
    let x = attr_length(node, "x", LengthAxis::X, state).unwrap_or(0.0);
    let y = attr_length(node, "y", LengthAxis::Y, state).unwrap_or(0.0);
    let w = attr_length(node, "width", LengthAxis::X, state).unwrap_or(iw as f32);
    let h = attr_length(node, "height", LengthAxis::Y, state).unwrap_or(ih as f32);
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

fn paint_use<'a>(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let href = node
        .attr("href")
        .or_else(|| node.attr("xlink:href"))
        .or_else(|| {
            node.attributes
                .iter()
                .find(|a| a.namespace.as_deref() == Some("xlink") && a.name == "href")
                .map(|a| a.value.as_str())
        });
    let Some(href) = href else {
        return;
    };
    let id = href.strip_prefix('#').unwrap_or(href);
    if stack.iter().any(|seen| seen == id) {
        return;
    }
    let Some(target) = ids.get(id).copied() else {
        return;
    };
    // A referenced SVG is a separate document: its local IDs and stylesheet
    // must not resolve against similarly named definitions in the HTML page.
    let external_root = href.rsplit_once('#')
        .filter(|(source, _)| !source.is_empty())
        .and_then(|(source, _)| ids.get(&format!("{source}#")).copied());
    let mut external_ids = HashMap::new();
    let external_styles;
    let (ids, styles) = if let Some(root) = external_root {
        collect_id_nodes(root, &mut external_ids);
        external_styles = collect_style_rules(root);
        (&external_ids, external_styles.as_slice())
    } else { (ids, styles) };
    let mut external_ancestors = Vec::new();
    let ancestors = if let Some(root) = external_root {
        external_ancestors.push(root);
        &mut external_ancestors
    } else { ancestors };
    let transform = transform.pre_translate(
        attr_length(node, "x", LengthAxis::X, &state).unwrap_or(0.0),
        attr_length(node, "y", LengthAxis::Y, &state).unwrap_or(0.0),
    );
    stack.push(id.to_string());
    match target.kind {
        SvgElementKind::Symbol => {
            let use_w = attr_length(node, "width", LengthAxis::X, &state)
                .or_else(|| attr_length(target, "width", LengthAxis::X, &state))
                .unwrap_or(state.viewport_width);
            let use_h = attr_length(node, "height", LengthAxis::Y, &state)
                .or_else(|| attr_length(target, "height", LengthAxis::Y, &state))
                .unwrap_or(state.viewport_height);
            let mut symbol_state = state_for_node(target, state.clone(), styles, ancestors, None);
            if !symbol_state.visible { stack.pop(); return; }
            symbol_state.viewport_width = use_w;
            symbol_state.viewport_height = use_h;
            let symbol_transform = target
                .attr_ascii_case_insensitive("viewBox")
                .and_then(|value| parse_view_box(Some(value)))
                .filter(|_| use_w > 0.0 && use_h > 0.0)
                .map(|vb| {
                    transform.pre_concat(view_box_transform(
                        vb,
                        use_w,
                        use_h,
                        parse_preserve_aspect_ratio(
                            target.attr_ascii_case_insensitive("preserveAspectRatio"),
                        ),
                    ))
                })
                .unwrap_or(transform);
            ancestors.push(target);
            for child in &target.children {
                if symbol_state.remaining_nodes.get() == 0 {
                    break;
                }
                paint_node(
                    child,
                    pixmap,
                    symbol_state.clone(),
                    symbol_transform,
                    ids,
                    styles,
                    ancestors,
                    stack,
                    clip,
                    true,
                    None,
                );
            }
            ancestors.pop();
        }
        _ => paint_node(
            target, pixmap, state, transform, ids, styles, ancestors, stack, clip, true, None,
        ),
    }
    stack.pop();
}

fn paint_line_markers<'a>(
    node: &SvgNode,
    pixmap: &mut Pixmap,
    state: PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let x1 = attr_length(node, "x1", LengthAxis::X, &state).unwrap_or(0.0);
    let y1 = attr_length(node, "y1", LengthAxis::Y, &state).unwrap_or(0.0);
    let x2 = attr_length(node, "x2", LengthAxis::X, &state).unwrap_or(0.0);
    let y2 = attr_length(node, "y2", LengthAxis::Y, &state).unwrap_or(0.0);
    let angle = (y2 - y1).atan2(x2 - x1).to_degrees();
    paint_marker_ref(
        node,
        "marker-start",
        x1,
        y1,
        angle,
        pixmap,
        state.clone(),
        transform,
        ids,
        styles,
        ancestors,
        stack,
        clip,
    );
    paint_marker_ref(
        node,
        "marker-end",
        x2,
        y2,
        angle,
        pixmap,
        state,
        transform,
        ids,
        styles,
        ancestors,
        stack,
        clip,
    );
}

fn paint_poly_markers<'a>(
    node: &SvgNode,
    points: &[(f32, f32)],
    closed: bool,
    pixmap: &mut Pixmap,
    state: PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    if points.len() < 2 {
        return;
    }
    let first_angle = segment_angle(points[0], points[1]);
    paint_marker_ref(
        node,
        "marker-start",
        points[0].0,
        points[0].1,
        first_angle,
        pixmap,
        state.clone(),
        transform,
        ids,
        styles,
        ancestors,
        stack,
        clip,
    );
    for i in 1..points.len() - 1 {
        let in_angle = segment_angle(points[i - 1], points[i]);
        let out_angle = segment_angle(points[i], points[i + 1]);
        paint_marker_ref(
            node,
            "marker-mid",
            points[i].0,
            points[i].1,
            average_marker_angle(in_angle, out_angle),
            pixmap,
            state.clone(),
            transform,
            ids,
            styles,
            ancestors,
            stack,
            clip,
        );
    }
    let last = points.len() - 1;
    let end_angle = if closed {
        segment_angle(points[last], points[0])
    } else {
        segment_angle(points[last - 1], points[last])
    };
    paint_marker_ref(
        node,
        "marker-end",
        points[last].0,
        points[last].1,
        end_angle,
        pixmap,
        state,
        transform,
        ids,
        styles,
        ancestors,
        stack,
        clip,
    );
}

fn segment_angle(from: (f32, f32), to: (f32, f32)) -> f32 {
    (to.1 - from.1).atan2(to.0 - from.0).to_degrees()
}

fn average_marker_angle(a: f32, b: f32) -> f32 {
    let ar = a.to_radians();
    let br = b.to_radians();
    let x = ar.cos() + br.cos();
    let y = ar.sin() + br.sin();
    if x.abs() < f32::EPSILON && y.abs() < f32::EPSILON {
        b
    } else {
        y.atan2(x).to_degrees()
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_marker_ref<'a>(
    owner: &SvgNode,
    attr: &str,
    x: f32,
    y: f32,
    angle: f32,
    pixmap: &mut Pixmap,
    state: PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let href = owner
        .attr(attr)
        .or_else(|| owner.attr("marker"))
        .and_then(parse_url_id);
    let Some(id) = href else {
        return;
    };
    if stack.iter().any(|seen| seen == id) {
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
    let ref_x = marker_ref_length(marker, "refX", LengthAxis::X, marker_w, &state).unwrap_or(0.0);
    let ref_y = marker_ref_length(marker, "refY", LengthAxis::Y, marker_h, &state).unwrap_or(0.0);
    let marker_angle = match marker.attr("orient").unwrap_or("0").trim() {
        "auto" => angle,
        "auto-start-reverse" if attr == "marker-start" => angle + 180.0,
        "auto-start-reverse" => angle,
        other => number(other).unwrap_or(angle),
    };
    let mut marker_transform = transform
        .pre_translate(x, y)
        .pre_rotate(marker_angle)
        .pre_translate(-ref_x, -ref_y);
    if marker.attr("markerUnits").unwrap_or("strokeWidth") == "strokeWidth" {
        marker_transform = marker_transform.pre_scale(state.stroke_width, state.stroke_width);
    }
    if let Some(vb) = marker
        .attr_ascii_case_insensitive("viewBox")
        .and_then(|v| parse_view_box(Some(v)))
    {
        marker_transform = marker_transform
            .pre_scale(marker_w / vb.width, marker_h / vb.height)
            .pre_translate(-vb.min_x, -vb.min_y);
    }
    stack.push(id.to_string());
    for child in &marker.children {
        paint_node(
            child,
            pixmap,
            state.clone(),
            marker_transform,
            ids,
            styles,
            ancestors,
            stack,
            clip,
            true,
            None,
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
        node, state, width, height, transform, ids, styles, ancestors, parent,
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
    if mask.is_none() && state.mask.as_deref().and_then(parse_url_id).is_some() {
        // A missing, wrong-kind or cyclic mask is transparent, not an absent mask.
        return Mask::new(width, height);
    }
    mask.or(clip)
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
    parent: Option<&Mask>,
) -> Option<Mask> {
    let id = node.attr("clip-path").and_then(parse_url_id)?;
    let clip_node = ids.get(id).copied()?;
    if !matches!(clip_node.kind, SvgElementKind::ClipPath) {
        return None;
    }
    let mut mask = Mask::new(width, height)?;
    let clip_transform = if clip_node
        .attr("clipPathUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        let target_path = node_path(node, state)?;
        let bounds = target_path.bounds();
        transform
            .pre_translate(bounds.left(), bounds.top())
            .pre_scale(bounds.width(), bounds.height())
    } else {
        transform
    };
    let clip_transform = clip_node
        .attr_ascii_case_insensitive("transform")
        .and_then(parse_transform_list)
        .map(|local| clip_transform.pre_concat(local))
        .unwrap_or(clip_transform);
    let clip_state = state_for_node(clip_node, state.clone(), styles, ancestors, None);
    ancestors.push(clip_node);
    for child in &clip_node.children {
        let child_state = state_for_node(child, clip_state.clone(), styles, ancestors, None);
        if !child_state.visible {
            continue;
        }
        if let Some(path) = node_path(child, &child_state) {
            let child_transform = child
                .attr_ascii_case_insensitive("transform")
                .and_then(parse_transform_list)
                .map(|local| clip_transform.pre_concat(local))
                .unwrap_or(clip_transform);
            mask.fill_path(&path, child_state.clip_rule, true, child_transform);
        }
    }
    ancestors.pop();
    if let Some(parent) = parent {
        for (value, parent_value) in mask.data_mut().iter_mut().zip(parent.data()) {
            *value = (*value).min(*parent_value);
        }
    }
    Some(mask)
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
    mask.fill_path(&path, FillRule::Winding, true, transform);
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
    let bounds = node_path(node, state).map(|path| path.bounds());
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
        paint_node(
            child,
            &mut mask_pixmap,
            mask_state.clone(),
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
    region.fill_path(&region_path.finish()?, FillRule::Winding, true, Transform::identity());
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
    mask.fill_path(&path, FillRule::Winding, true, region_transform);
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
        SvgElementKind::Path => node
            .attr("d")
            .or_else(|| node.attr("D"))
            .and_then(parse_path_data),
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
    state.flood_opacity = 1.0;
    state.displayed = true;
    // Masks composite the element/group, rather than inheriting onto its children.
    state.mask = None;
    state.inherited_mask_type = state.mask_type;
    state.mask_type = MaskType::Luminance;
    let mut own_fill = false;
    let mut own_stroke = false;
    let mut matches: Vec<(u32, usize, &CssRule)> = styles
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            rule_matches_svg_node(rule, node, ancestors, state.target_id.as_deref()).then_some((rule.specificity, index, rule))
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
    for attr in &node.attributes {
        if attr.namespace.is_none() && attr.name != "style" {
            let name = attr.name.trim();
            own_fill |= name.eq_ignore_ascii_case("fill");
            own_stroke |= name.eq_ignore_ascii_case("stroke");
            // Projected color space comes only from the shared cascade below,
            // including presentation hints, inheritance and layer rollback.
            if dom_node.is_none() || (name != "color-interpolation-filters" && !name.starts_with("font-synthesis")
                && name != "font-kerning" && name != "font-feature-settings") {
                apply_paint_attr(&mut state, &attr.name, &attr.value);
            }
        }
    }
    for (_, _, rule) in &matches {
        apply_declarations(&mut state, &rule.declarations, dom_node.is_some());
    }
    own_fill |= inline.contains_key("fill") || inline_important.contains_key("fill");
    own_stroke |= inline.contains_key("stroke") || inline_important.contains_key("stroke");
    apply_declarations(&mut state, &inline, dom_node.is_some());
    for (_, _, rule) in &matches {
        apply_declarations(&mut state, &rule.important_declarations, dom_node.is_some());
    }
    apply_declarations(&mut state, &inline_important, dom_node.is_some());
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
    if ancestors.is_empty() && matches!(node.kind, SvgElementKind::Svg)
        && !state.outer_root_font_size && dom_node.is_none() {
        state.root_font_size = state.font_size;
    }
    let (font, root_font, width, height) = (state.font_size, state.root_font_size,
        state.viewport_width, state.viewport_height);
    crate::css::svg_stroke::compute_distances(&mut state.stroke_dasharray,
        &mut state.stroke_dashoffset, &|length| length.resolve_vp(font, 0.0, root_font, width, height));
    state
}

fn apply_typed_svg_paint(
    source: &mut Option<PaintSource>,
    style: &crate::types::ComputedStyle,
    target: crate::css::fill_stroke::Target,
) {
    use crate::css::fill_stroke::{self, Declaration, PaintSource as TypedSource, Target};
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
    let color = if fill_stroke::source_selected(style, color_id) {
        let Some(value) = fill_stroke::value(style, color_id) else { return; };
        let Declaration::Colors(_, colors) = value.as_ref() else { return; };
        let [color] = colors.as_ref() else { return; };
        let opacity_id = match target {
            Target::Fill => PropertyId::FillOpacity,
            Target::Stroke => PropertyId::StrokeOpacity,
        };
        let Some(opacity) = fill_stroke::value(style, opacity_id) else { return; };
        let Declaration::Opacity(_, fill_stroke::PaintOpacity::Number(opacity)) = opacity.as_ref()
            else { return; };
        Some(with_alpha(color.resolve(style.color), *opacity))
    } else {
        match source.as_ref() {
            Some(PaintSource::Color(color)) => Some(*color),
            Some(PaintSource::Url(_, fallback)) => *fallback,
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
                if let Some(id) = url.strip_prefix('#') {
                    *source = Some(PaintSource::Url(id.to_owned(), color));
                }
            }
            _ => {}
        }
    } else if let Some(PaintSource::Url(_, fallback)) = source.as_mut() {
        *fallback = color;
    } else {
        *source = color.map(PaintSource::Color);
    }
}

fn apply_dom_computed_style(
    state: &mut PaintState,
    _svg: &SvgNode,
    node: &WebCore,
    is_root: bool,
    own_fill: bool,
    own_stroke: bool,
    own_image_rendering: bool,
) {
    let style = node.style.as_ref();
    state.mask_type = match style.rare().svg_mask_type {
        crate::types::SvgMaskType::Alpha => MaskType::Alpha,
        crate::types::SvgMaskType::Luminance => MaskType::Luminance,
    };
    state.filter_color_space = style.rare().svg_filter_color_interpolation;
    state.font_kerning = style.font_kerning;
    state.font_explicit_features = style.explicit_font_features();
    let variant_key = crate::fonts::variant_feature_key(style);
    state.font_variant_features = (!variant_key.is_empty()).then(||
        crate::fonts::compile_variant_features(variant_key, None).features);
    state.font_features = style.shaping_font_features();
    state.font_request = crate::fonts::FontRequest {
        weight: cosmic_text::Weight(style.used_font_weight().value()),
        style: match style.font_style {
            crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
            crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
            crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
        },
        synthesis: style.font_synthesis(),
    };
    let font_px = style.font_size_px(state.inherited_font_size, state.root_font_size);
    let specified_svg_paint = style.rare().specified_svg_paint_props;
    if specified_svg_paint & crate::types::SPECIFIED_SVG_DASHARRAY != 0 {
        state.stroke_dasharray = style.rare().svg_stroke_dasharray.clone();
    }
    if specified_svg_paint & crate::types::SPECIFIED_SVG_DASHOFFSET != 0 {
        state.stroke_dashoffset = style.rare().svg_stroke_dashoffset.clone().unwrap_or(crate::types::CssLength::Zero);
    }
    if specified_svg_paint & SPECIFIED_SVG_FLOOD_COLOR != 0 {
        state.flood_color = Some(style.rare().svg_flood_color);
    }
    if specified_svg_paint & SPECIFIED_SVG_FLOOD_OPACITY != 0 {
        state.flood_opacity = style.rare().svg_flood_opacity;
    }
    if specified_svg_paint & SPECIFIED_SVG_STROKE_WIDTH != 0 {
        // SVG percentages use the normalized diagonal of the current viewport.
        let basis = state.viewport_width.hypot(state.viewport_height) / std::f32::consts::SQRT_2;
        state.stroke_width = style
            .rare()
            .svg_stroke_width
            .as_ref()
            .map(|width| width.resolve(font_px, basis, font_px).max(0.0))
            .unwrap_or(1.0);
    }
    state.visible = state.visible && style.visibility;
    state.current_color = style.color;
    let image_rendering_mask = crate::css::property_defs::inherited_property_mask(
        crate::css::properties::PropertyId::ImageRendering);
    if style.local_inherited_properties & image_rendering_mask != 0
        || (is_root && !own_image_rendering)
    {
        state.image_rendering = style.rare().image_rendering;
    }
    if specified_svg_paint & SPECIFIED_SVG_FILL != 0 {
        if let Some(paint) = &style.rare().svg_fill_paint {
            state.fill = parse_svg_paint(paint, style.color, &style.custom_props);
        } else if let Some(fill) = style.svg_fill {
            state.fill = Some(PaintSource::Color(fill));
        } else {
            state.fill = None;
        }
    } else if is_root && style.svg_fill.is_none() && !own_fill {
        state.fill = None;
    }
    if specified_svg_paint & SPECIFIED_SVG_STROKE != 0 {
        if let Some(paint) = &style.rare().svg_stroke_paint {
            state.stroke = parse_svg_paint(paint, style.color, &style.custom_props);
        } else if let Some(stroke) = style.svg_stroke {
            state.stroke = Some(PaintSource::Color(stroke));
        } else {
            state.stroke = None;
        }
    } else if is_root && style.svg_stroke.is_none() && !own_stroke {
        state.stroke = None;
    }
    apply_typed_svg_paint(&mut state.fill, style, crate::css::fill_stroke::Target::Fill);
    apply_typed_svg_paint(&mut state.stroke, style, crate::css::fill_stroke::Target::Stroke);
    state.custom_props = (*style.custom_props).clone();
    state.font_family = style.font_family.clone();
    state.font_size = font_px;
    state.font_weight = if style.used_font_weight().is_bold() {
        FontWeight::Bold
    } else {
        FontWeight::Normal
    };
    state.font_style = match style.font_style {
        crate::types::FontStyle::Italic | crate::types::FontStyle::Oblique => FontStyle::Italic,
        crate::types::FontStyle::Normal => FontStyle::Normal,
    };
    state.letter_spacing = style.letter_spacing.resolve(font_px, font_px, state.root_font_size);
    state.word_spacing = style.word_spacing.resolve(font_px, font_px, state.root_font_size);
    state.text_align = match style.text_align {
        crate::types::TextAlign::Left => TextAlign::Left,
        crate::types::TextAlign::Right => TextAlign::Right,
        crate::types::TextAlign::Center => TextAlign::Center,
        crate::types::TextAlign::End => TextAlign::End,
        crate::types::TextAlign::Justify | crate::types::TextAlign::Start => TextAlign::Start,
    };
    state.direction = style.direction;
    state.opacity *= style.opacity.clamp(0.0, 1.0);
    state.overflow_visible = matches!(style.overflow_x, Overflow::Visible)
        && matches!(style.overflow_y, Overflow::Visible);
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

fn apply_declarations(state: &mut PaintState, declarations: &Declarations, projected: bool) {
    for (name, value) in declarations {
        if !name.starts_with("--") && !(projected &&
            (name == "color-interpolation-filters" || name.starts_with("font-synthesis")
                || name == "font-kerning" || name == "font-feature-settings")) {
            apply_paint_attr(state, name, value);
        }
    }
}

fn rule_matches_svg_node(rule: &CssRule, node: &SvgNode, ancestors: &[&SvgNode], target_id: Option<&str>) -> bool {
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
            SelectorPart::Tag(tag) => {
                if tag != "*" && !svg_tag_name(node).eq_ignore_ascii_case(tag) {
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
                    .is_some_and(|classes| classes.split_ascii_whitespace().any(|c| c == class))
                {
                    return false;
                }
            }
            SelectorPart::Universal => {}
            SelectorPart::Attribute {
                name,
                op,
                value,
                case_sensitive,
            } => {
                if !attribute_selector_matches(node, name, op, value, *case_sensitive) {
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
    name: &str,
    op: &AttrOp,
    expected: &str,
    case_sensitive: Option<bool>,
) -> bool {
    let Some(actual) = node.attr(name) else {
        return false;
    };
    let insensitive = case_sensitive == Some(false);
    let actual_owned;
    let expected_owned;
    let (actual, expected) = if insensitive {
        actual_owned = actual.to_ascii_lowercase();
        expected_owned = expected.to_ascii_lowercase();
        (actual_owned.as_str(), expected_owned.as_str())
    } else {
        (actual, expected)
    };
    match op {
        AttrOp::Exists => true,
        AttrOp::Eq => actual == expected,
        AttrOp::Contains => actual.contains(expected),
        AttrOp::StartsWith => actual.starts_with(expected),
        AttrOp::EndsWith => actual.ends_with(expected),
        AttrOp::Includes => actual.split_ascii_whitespace().any(|part| part == expected),
        AttrOp::DashMatch => {
            actual == expected
                || actual
                    .strip_prefix(expected)
                    .is_some_and(|rest| rest.starts_with('-'))
        }
    }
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
    computed.font_kerning = state.font_kerning;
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

fn apply_paint_attr(state: &mut PaintState, name: &str, value: &str) {
    match name {
        "font-kerning" => {
            let value = resolve_var_references(value, &state.custom_props);
            if crate::css::syntax::keyword_eq(&value, "inherit") || crate::css::syntax::keyword_eq(&value, "unset") {
                state.font_kerning = state.inherited_font_kerning;
            } else if crate::css::syntax::keyword_eq(&value, "initial") {
                state.font_kerning = webcanvas::canvas::FontKerning::Auto;
            } else {
                let mut computed = crate::types::ComputedStyle::default();
                computed.font_kerning = state.font_kerning;
                (crate::css::property_defs::get(crate::css::properties::PropertyId::FontKerning).apply)(
                    &mut computed, &value);
                state.font_kerning = computed.font_kerning;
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
            computed.font_synthesis_weight = policy.weight;
            computed.font_synthesis_style = policy.style;
            computed.font_synthesis_small_caps = policy.small_caps;
            computed.font_synthesis_position = policy.position;
            let inherited = state.inherited_font_request.synthesis;
            let mut source = crate::types::ComputedStyle::default();
            if crate::css::syntax::keyword_eq(&value, "inherit")
                || crate::css::syntax::keyword_eq(&value, "unset")
                || crate::css::syntax::keyword_eq(&value, "revert") {
                source.font_synthesis_weight = inherited.weight;
                source.font_synthesis_style = inherited.style;
                source.font_synthesis_small_caps = inherited.small_caps;
                source.font_synthesis_position = inherited.position;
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
        "fill" => {
            state.fill = parse_svg_paint(value, state.current_color, &state.custom_props);
        }
        "stroke" => state.stroke = parse_svg_paint(value, state.current_color, &state.custom_props),
        "mask" => state.mask = Some(resolve_var_references(value, &state.custom_props)),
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
            state.overflow_visible = value.trim().eq_ignore_ascii_case("visible");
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
            state.paint_order = parse_paint_order(value);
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
        "direction" => {
            state.direction = match value.trim().to_ascii_lowercase().as_str() {
                "rtl" => Direction::RTL,
                _ => Direction::LTR,
            };
        }
        "dominant-baseline" | "alignment-baseline" => {
            state.text_baseline = match value.trim() {
                "text-before-edge" | "hanging" => TextBaseline::Hanging,
                "middle" | "central" => TextBaseline::Middle,
                "text-after-edge" | "ideographic" => TextBaseline::Ideographic,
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

fn parse_svg_paint(
    value: &str,
    current_color: Color,
    custom_props: &HashMap<String, String>,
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
        Some(PaintSource::Url(id.to_string(), fallback))
    } else {
        parse_svg_color(value, custom_props).map(PaintSource::Color)
    }
}

fn parse_svg_color(value: &str, custom_props: &HashMap<String, String>) -> Option<Color> {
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

fn apply_svg_filter<'a>(
    pixmap: &mut Pixmap,
    filter: &'a SvgNode,
    target_node: &SvgNode,
    state: &PaintState,
    transform: Transform,
    styles: &[CssRule],
    ancestors: &[&'a SvgNode],
) {
    let _profile = crate::profile::span(crate::profile::Phase::SvgFilterGraph);
    let filter_region = filter_region_rect(filter, target_node, state);
    if filter_region.is_none() {
        pixmap.fill(tiny_skia::Color::TRANSPARENT);
        return;
    }
    let source = FilterResult {
        image: Arc::new(FilterImage::Borrowed(pixmap)),
        region: filter_region,
        color_space: FilterColorSpace::Srgb,
    };
    let mut current = source.clone();
    let mut source_alpha = None;
    let mut results: HashMap<&str, FilterResult<'_>> = HashMap::new();
    let last_uses = filter_input_last_uses(filter);
    let mut retire_at = vec![Vec::new(); filter.children.len()];
    for (&name, &index) in &last_uses { retire_at[index].push(name); }
    let primitive_state = filter_primitive_state(filter, target_node, state);
    let (definition, definition_path, definition_dom) =
        resource_definition_state(filter, state, styles, ancestors);

    for (child_index, child) in filter.children.iter().enumerate() {
        if !supported_filter_primitive(child) { continue; }
        let tag = svg_tag_name(child);
        let paint_state = state_for_node(child, definition.clone(), styles, &definition_path,
            definition_dom.and_then(|dom| svg_dom_child(dom, child_index)));
        let mut next = if matches!(child.kind, SvgElementKind::FeFlood | SvgElementKind::FeImage | SvgElementKind::FeMerge) {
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
            } else if !matches!(child.kind, SvgElementKind::FeOffset | SvgElementKind::FeImage
                | SvgElementKind::FeTile | SvgElementKind::FeFlood)
                && !(matches!(child.kind, SvgElementKind::FeGaussianBlur)
                    && filter_std_deviation(child).unwrap_or(0.0) <= 0.0) {
                if !matches!(child.kind, SvgElementKind::FeMerge) { next.convert_to(color_space); }
                if let Some(second) = &mut second { second.convert_to(color_space); }
                for input in &mut merge_inputs { input.convert_to(color_space); }
            }
        }
        if output_region.is_none() {
            if let Some(empty) = Pixmap::new(pixmap.width(), pixmap.height()) { next.replace_image(empty); }
        } else if tag.eq_ignore_ascii_case("feGaussianBlur") {
            let std_dev = filter_std_deviation(child).unwrap_or(0.0);
            if std_dev > 0.0 {
                crate::canvas::effects::blur_pixmap(next.as_pixmap_mut(), std_dev);
            }
        } else if tag.eq_ignore_ascii_case("feOffset") {
            let dx = attr_length(child, "dx", LengthAxis::X, &primitive_state).unwrap_or(0.0);
            let dy = attr_length(child, "dy", LengthAxis::Y, &primitive_state).unwrap_or(0.0);
            if dx != 0.0 || dy != 0.0 {
                if let Some(output) = offset_filter_pixmap(next.as_pixmap(), dx, dy) {
                    next.replace_image(output);
                }
            }
        } else if tag.eq_ignore_ascii_case("feDropShadow") {
            let dx = attr_length(child, "dx", LengthAxis::X, &primitive_state).unwrap_or(2.0);
            let dy = attr_length(child, "dy", LengthAxis::Y, &primitive_state).unwrap_or(2.0);
            let std_dev = filter_std_deviation(child).unwrap_or(2.0);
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
            next.replace_image(displacement_map_filter_pixmap(next.as_pixmap(), second.as_ref().unwrap().as_pixmap(), child));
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
        } else if tag.eq_ignore_ascii_case("feImage") {
            let image = filter_region.and_then(|region| image_filter_pixmap(
                child, filter, target_node, state, &paint_state, region, transform, pixmap.width(), pixmap.height(),
            ))
                .or_else(|| Pixmap::new(pixmap.width(), pixmap.height()));
            if let Some(image) = image { next.replace_image(image); next.color_space = FilterColorSpace::Srgb; }
        } else if tag.eq_ignore_ascii_case("feTile") {
            next.replace_image(tile_filter_pixmap(next.as_pixmap(), next.region, transform));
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

fn filter_primitive_state<'fonts>(
    filter: &SvgNode,
    target_node: &SvgNode,
    target_state: &PaintState<'fonts>,
) -> PaintState<'fonts> {
    if !filter
        .attr("primitiveUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        return target_state.clone();
    }
    let Some(target_path) = node_path(target_node, target_state) else {
        return target_state.clone();
    };
    let bounds = target_path.bounds();
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return target_state.clone();
    }
    let mut state = target_state.clone();
    state.viewport_width = bounds.width();
    state.viewport_height = bounds.height();
    state
}

fn filter_region_rect(
    filter: &SvgNode,
    target_node: &SvgNode,
    target_state: &PaintState,
) -> Option<tiny_skia::Rect> {
    let uses_object_bbox = !filter
        .attr("filterUnits")
        .is_some_and(|value| value == "userSpaceOnUse");
    let (x, y, w, h) = if uses_object_bbox {
        let target_path = node_path(target_node, target_state)?;
        let bounds = target_path.bounds();
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return None;
        }
        let mut unit_state = target_state.clone();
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
            attr_length(filter, "x", LengthAxis::X, target_state)
                .unwrap_or(-0.1 * target_state.viewport_width.max(1.0)),
            attr_length(filter, "y", LengthAxis::Y, target_state)
                .unwrap_or(-0.1 * target_state.viewport_height.max(1.0)),
            attr_length(filter, "width", LengthAxis::X, target_state)
                .unwrap_or(1.2 * target_state.viewport_width.max(1.0)),
            attr_length(filter, "height", LengthAxis::Y, target_state)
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
    mask.fill_path(&path, FillRule::Winding, true, transform);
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
        .then(|| node_path(target, state).map(|path| path.bounds())).flatten();
    let mut units = state.clone();
    if bbox.is_some() { units.viewport_width = 1.0; units.viewport_height = 1.0; }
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
            mask.fill_path(&path, FillRule::Winding, false, transform);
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
        | SvgElementKind::FeMerge)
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
                    let (pr, pg, pb, pa) = pixel_unpremul_rgba(px);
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
    let (Some(region), Some(inverse)) = (region, transform.invert()) else { return out; };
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
    let (rgba, iw, ih) = image_pixels(node, href, image_state)?;
    if iw == 0 || ih == 0 {
        return None;
    }
    PixmapRef::from_bytes(&rgba, iw, ih)?;
    let mut out = Pixmap::new(width, height)?;
    let bbox = filter.attr("primitiveUnits").is_some_and(|value| value == "objectBoundingBox")
        .then(|| node_path(target, state).map(|path| path.bounds())).flatten();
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

fn parse_url_id(value: &str) -> Option<&str> {
    let value = value.trim();
    let inside = value.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let inside = inside.trim_matches(|c| c == '"' || c == '\'');
    inside.strip_prefix('#')
}

fn parse_paint_url<'a>(
    value: &'a str,
    current_color: Color,
    custom_props: &HashMap<String, String>,
) -> Option<(&'a str, Option<Color>)> {
    let value = value.trim();
    let rest = value.strip_prefix("url(")?;
    let close = rest.find(')')?;
    let inside = rest[..close].trim().trim_matches(|c| c == '"' || c == '\'');
    let id = inside.strip_prefix('#')?;
    let fallback = rest[close + 1..].trim();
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

fn parse_paint_order(value: &str) -> [PaintOp; 2] {
    let mut order = [PaintOp::Fill, PaintOp::Stroke];
    let mut seen_fill = false;
    let mut seen_stroke = false;
    let mut next = 0usize;
    for token in value.split_ascii_whitespace() {
        match token {
            "normal" => return [PaintOp::Fill, PaintOp::Stroke],
            "fill" if !seen_fill && next < 2 => {
                order[next] = PaintOp::Fill;
                seen_fill = true;
                next += 1;
            }
            "stroke" if !seen_stroke && next < 2 => {
                order[next] = PaintOp::Stroke;
                seen_stroke = true;
                next += 1;
            }
            "markers" => {}
            _ => {}
        }
    }
    if !seen_fill && next < 2 {
        order[next] = PaintOp::Fill;
        next += 1;
    }
    if !seen_stroke && next < 2 {
        order[next] = PaintOp::Stroke;
    }
    order
}

fn with_source_alpha(source: PaintSource, alpha: f32) -> PaintSource {
    match source {
        PaintSource::Color(color) => PaintSource::Color(with_alpha(color, alpha)),
        PaintSource::Url(id, fallback) => {
            PaintSource::Url(id, fallback.map(|color| with_alpha(color, alpha)))
        }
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
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    for op in state.paint_order {
        match op {
            PaintOp::Fill => paint_path_fill(
                pixmap, path, state, transform, ids, styles, ancestors, stack, clip,
            ),
            PaintOp::Stroke => paint_path_stroke(
                pixmap, path, node, state, transform, ids, styles, ancestors, stack, clip,
            ),
        }
    }
}

fn paint_path_fill<'a>(
    pixmap: &mut Pixmap,
    path: &Path,
    state: &PaintState,
    transform: Transform,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stack: &mut Vec<String>,
    clip: Option<&Mask>,
) {
    let Some(source) = &state.fill else {
        return;
    };
    with_paint_source(
        source,
        state,
        path,
        ids,
        styles,
        ancestors,
        stack,
        |paint| {
            pixmap.fill_path(path, paint, state.fill_rule, transform, clip);
        },
    );
}

fn prepare_svg_dash(values: &[crate::types::CssLength], offset: &crate::types::CssLength,
    resolve: impl Fn(&crate::types::CssLength) -> f32) -> Option<StrokeDash> {
    let mut values: Vec<_> = values.iter().map(|value| resolve(value).max(0.0)).collect();
    if values.len() % 2 == 1 { values.extend_from_within(..); }
    StrokeDash::new(values, resolve(offset))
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
    let stroke_scale = if state.non_scaling_stroke {
        transform_scale(transform)
    } else {
        1.0
    };
    let mut stroke = Stroke::default();
    stroke.width = state.stroke_width / stroke_scale;
    stroke.line_cap = state.stroke_linecap;
    stroke.line_join = state.stroke_linejoin;
    stroke.miter_limit = state.stroke_miterlimit;
    stroke.dash = state.stroke_dasharray.as_ref().and_then(|dash| {
        let basis = length_reference(LengthAxis::Normalized, state);
        let needs_calibration = |value: &crate::types::CssLength| !matches!(value,
            crate::types::CssLength::Percent(_) | crate::types::CssLength::Zero);
        let scale = if dash.iter().any(needs_calibration)
            || needs_calibration(&state.stroke_dashoffset)
        {
            path_distance_scale(node, || super::path::measured_path_length(path))
        } else { 1.0 };
        let resolve = |value: &crate::types::CssLength| {
            (resolve_path_distance(value, state, basis, scale) / f64::from(stroke_scale)) as f32
        };
        prepare_svg_dash(dash, &state.stroke_dashoffset, resolve)
    });
    with_paint_source(
        source,
        state,
        path,
        ids,
        styles,
        ancestors,
        stack,
        |paint| {
            pixmap.stroke_path(path, paint, &stroke, transform, clip);
        },
    );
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
    draw: impl FnOnce(&Paint),
) {
    let mut paint = Paint::default();
    match source {
        PaintSource::Color(color) => {
            paint.set_color(apply_opacity(*color, state.opacity).to_tiny_skia());
            draw(&paint);
        }
        PaintSource::Url(id, fallback) => {
            if let Some(pattern) = ids
                .get(id)
                .copied()
                .filter(|node| matches!(node.kind, SvgElementKind::Pattern))
            {
                let tile = if stack.iter().any(|seen| seen == id) || stack.len() >= 64 {
                    None
                } else {
                    stack.push(id.clone());
                    let tile = render_pattern_tile(pattern, state, path, ids, styles, ancestors, stack);
                    stack.pop();
                    tile
                };
                if let Some(tile) = tile {
                    let Some(src) = PixmapRef::from_bytes(tile.data(), tile.width(), tile.height())
                    else {
                        let Some(color) = fallback else {
                            return;
                        };
                        paint.set_color(apply_opacity(*color, state.opacity).to_tiny_skia());
                        draw(&paint);
                        return;
                    };
                    paint.shader = tiny_skia::Pattern::new(
                        src,
                        SpreadMode::Repeat,
                        tiny_skia::FilterQuality::Nearest,
                        state.opacity.clamp(0.0, 1.0),
                        pattern_transform(pattern, state, path),
                    );
                    draw(&paint);
                } else {
                    let Some(color) = fallback else {
                        return;
                    };
                    paint.set_color(apply_opacity(*color, state.opacity).to_tiny_skia());
                    draw(&paint);
                }
            } else if let Some(shader) = ids
                .get(id)
                .and_then(|node| gradient_shader(node, state, path, ids, styles, ancestors))
            {
                paint.shader = shader;
                draw(&paint);
            } else {
                let Some(color) = fallback else {
                    return;
                };
                paint.set_color(apply_opacity(*color, state.opacity).to_tiny_skia());
                draw(&paint);
            }
        }
    }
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
    resource_state.remaining_nodes = inherited.remaining_nodes.clone();
    resource_state.initial_custom_props = Arc::clone(&inherited.initial_custom_props);
    resource_state.custom_props = (*inherited.initial_custom_props).clone();
    resource_state.viewport_width = inherited.viewport_width;
    resource_state.viewport_height = inherited.viewport_height;
    resource_state.root_font_size = inherited.root_font_size;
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
    let (pattern_state, mut definition_ancestors, pattern_dom) =
        resource_definition_state(pattern, inherited, styles, ancestors);
    let bounds = path.bounds();
    let pattern_units_bbox = !pattern
        .attr("patternUnits")
        .is_some_and(|value| value == "userSpaceOnUse");
    let mut unit_state = pattern_state.clone();
    if pattern_units_bbox {
        unit_state.viewport_width = 1.0;
        unit_state.viewport_height = 1.0;
    }
    let mut width = attr_length(pattern, "width", LengthAxis::X, &unit_state).unwrap_or(0.0);
    let mut height = attr_length(pattern, "height", LengthAxis::Y, &unit_state).unwrap_or(0.0);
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
    if let Some(vb) = pattern
        .attr_ascii_case_insensitive("viewBox")
        .and_then(|v| parse_view_box(Some(v)))
    {
        transform = transform
            .pre_scale(width as f32 / vb.width, height as f32 / vb.height)
            .pre_translate(-vb.min_x, -vb.min_y);
    } else if pattern
        .attr("patternContentUnits")
        .is_some_and(|value| value == "objectBoundingBox")
    {
        let mut content_state = pattern_state.clone();
        content_state.viewport_width = bounds.width();
        content_state.viewport_height = bounds.height();
        for (index, child) in pattern.children.iter().enumerate() {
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
    for (index, child) in pattern.children.iter().enumerate() {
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

fn pattern_transform(pattern: &SvgNode, state: &PaintState, path: &Path) -> Transform {
    let local = pattern
        .attr("patternTransform")
        .and_then(parse_transform_list)
        .unwrap_or_else(Transform::identity);
    let bounds = path.bounds();
    let pattern_units_bbox = !pattern
        .attr("patternUnits")
        .is_some_and(|value| value == "userSpaceOnUse");
    let mut unit_state = state.clone();
    if pattern_units_bbox {
        unit_state.viewport_width = 1.0;
        unit_state.viewport_height = 1.0;
    }
    let mut x = attr_length(pattern, "x", LengthAxis::X, &unit_state).unwrap_or(0.0);
    let mut y = attr_length(pattern, "y", LengthAxis::Y, &unit_state).unwrap_or(0.0);
    if pattern_units_bbox {
        x = bounds.left() + x * bounds.width();
        y = bounds.top() + y * bounds.height();
    }
    local.pre_translate(x, y)
}

fn gradient_shader<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
) -> Option<tiny_skia::Shader<'static>> {
    match node.kind {
        SvgElementKind::LinearGradient => {
            linear_gradient_shader(node, state, path, ids, styles, ancestors)
        }
        SvgElementKind::RadialGradient => {
            radial_gradient_shader(node, state, path, ids, styles, ancestors)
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
) -> Option<tiny_skia::Shader<'static>> {
    let bounds = path.bounds();
    let user_space =
        inherited_gradient_attr(node, "gradientUnits", ids).is_some_and(|v| v == "userSpaceOnUse");
    let x1 = gradient_coord(
        node,
        ids,
        "x1",
        if user_space { 0.0 } else { bounds.left() },
        bounds.width(),
        user_space,
        0.0,
    );
    let y1 = gradient_coord(
        node,
        ids,
        "y1",
        if user_space { 0.0 } else { bounds.top() },
        bounds.height(),
        user_space,
        0.0,
    );
    let x2 = gradient_coord(
        node,
        ids,
        "x2",
        if user_space { 0.0 } else { bounds.left() },
        bounds.width(),
        user_space,
        if user_space { 0.0 } else { 1.0 },
    );
    let y2 = gradient_coord(
        node,
        ids,
        "y2",
        if user_space { 0.0 } else { bounds.top() },
        bounds.height(),
        user_space,
        0.0,
    );
    LinearGradient::new(
        SkPoint::from_xy(x1, y1),
        SkPoint::from_xy(x2, y2),
        gradient_stops(node, state, ids, styles, ancestors),
        gradient_spread(node, ids),
        gradient_transform(node, ids),
    )
}

fn radial_gradient_shader<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    path: &Path,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
) -> Option<tiny_skia::Shader<'static>> {
    let bounds = path.bounds();
    let user_space =
        inherited_gradient_attr(node, "gradientUnits", ids).is_some_and(|v| v == "userSpaceOnUse");
    let cx = gradient_coord(
        node,
        ids,
        "cx",
        if user_space { 0.0 } else { bounds.left() },
        bounds.width(),
        user_space,
        0.5,
    );
    let cy = gradient_coord(
        node,
        ids,
        "cy",
        if user_space { 0.0 } else { bounds.top() },
        bounds.height(),
        user_space,
        0.5,
    );
    let fx = gradient_coord(
        node,
        ids,
        "fx",
        if user_space { 0.0 } else { bounds.left() },
        bounds.width(),
        user_space,
        if user_space { cx } else { 0.5 },
    );
    let fy = gradient_coord(
        node,
        ids,
        "fy",
        if user_space { 0.0 } else { bounds.top() },
        bounds.height(),
        user_space,
        if user_space { cy } else { 0.5 },
    );
    let r = gradient_length(
        node,
        ids,
        "r",
        bounds.width().max(bounds.height()),
        user_space,
        if user_space { 0.0 } else { 0.5 },
    );
    RadialGradient::new(
        SkPoint::from_xy(fx, fy),
        0.0,
        SkPoint::from_xy(cx, cy),
        r.max(0.0),
        gradient_stops(node, state, ids, styles, ancestors),
        gradient_spread(node, ids),
        gradient_transform(node, ids),
    )
}

fn gradient_spread(node: &SvgNode, ids: &HashMap<String, &SvgNode>) -> SpreadMode {
    match inherited_gradient_attr(node, "spreadMethod", ids).as_deref() {
        Some("reflect") => SpreadMode::Reflect,
        Some("repeat") => SpreadMode::Repeat,
        _ => SpreadMode::Pad,
    }
}

fn gradient_transform(node: &SvgNode, ids: &HashMap<String, &SvgNode>) -> Transform {
    inherited_gradient_attr(node, "gradientTransform", ids)
        .as_deref()
        .and_then(parse_transform_list)
        .unwrap_or_else(Transform::identity)
}

fn gradient_coord(
    node: &SvgNode,
    ids: &HashMap<String, &SvgNode>,
    name: &str,
    base: f32,
    span: f32,
    user_space: bool,
    default: f32,
) -> f32 {
    let value = inherited_gradient_attr(node, name, ids)
        .as_deref()
        .and_then(percent_or_number)
        .unwrap_or(default);
    if user_space {
        value
    } else {
        base + value * span
    }
}

fn gradient_length(
    node: &SvgNode,
    ids: &HashMap<String, &SvgNode>,
    name: &str,
    span: f32,
    user_space: bool,
    default: f32,
) -> f32 {
    let value = inherited_gradient_attr(node, name, ids)
        .as_deref()
        .and_then(percent_or_number)
        .unwrap_or(default);
    if user_space { value } else { value * span }
}

fn percent_or_number(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    if let Some(percent) = trimmed.strip_suffix('%') {
        number(percent).map(|v| v / 100.0)
    } else {
        number(trimmed)
    }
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
    stops
}

fn collect_gradient_stops<'a>(
    node: &'a SvgNode,
    state: &PaintState,
    ids: &HashMap<String, &'a SvgNode>,
    styles: &[CssRule],
    ancestors: &mut Vec<&'a SvgNode>,
    stops: &mut Vec<SkGradientStop>,
    stack: &mut Vec<String>,
) {
    if stack.len() >= 64 {
        return;
    }
    ancestors.push(node);
    let mut inherited = PaintState::default();
    inherited.custom_props = state.custom_props.clone();
    inherited.current_color = state.current_color;
    let gradient_state = state_for_node(node, inherited, styles, ancestors, None);
    for child in &node.children {
        if svg_tag_name(child).eq_ignore_ascii_case("stop") {
            let offset = percent_or_number(child.attr("offset").unwrap_or("0")).unwrap_or(0.0);
            let stop_state = state_for_node(child, gradient_state.clone(), styles, ancestors, None);
            let color = with_alpha(stop_state.stop_color, stop_state.stop_opacity);
            stops.push(SkGradientStop::new(
                offset,
                apply_opacity(color, state.opacity).to_tiny_skia(),
            ));
        }
    }
    if !stops.is_empty() {
        ancestors.pop();
        return;
    }
    let Some(id) = href_id(node) else {
        ancestors.pop();
        return;
    };
    if stack.iter().any(|seen| seen == id) {
        ancestors.pop();
        return;
    }
    let Some(parent) = ids.get(id).copied() else {
        ancestors.pop();
        return;
    };
    stack.push(id.to_string());
    collect_gradient_stops(parent, state, ids, styles, ancestors, stops, stack);
    stack.pop();
    ancestors.pop();
}

fn inherited_gradient_attr<'a>(
    mut node: &'a SvgNode,
    name: &str,
    ids: &HashMap<String, &'a SvgNode>,
) -> Option<String> {
    let mut seen = Vec::new();
    for _ in 0..64 {
        if let Some(value) = node.attr(name) {
            return Some(value.to_string());
        }
        let id = href_id(node)?;
        if seen.contains(&id) {
            return None;
        }
        seen.push(id);
        node = ids.get(id).copied()?;
    }
    None
}

fn href_id(node: &SvgNode) -> Option<&str> {
    node.attr("href")
        .or_else(|| node.attr("xlink:href"))
        .or_else(|| {
            node.attributes
                .iter()
                .find(|a| a.namespace.as_deref() == Some("xlink") && a.name == "href")
                .map(|a| a.value.as_str())
        })
        .and_then(|href| href.strip_prefix('#'))
}

fn apply_opacity(mut color: Color, opacity: f32) -> Color {
    color.a = ((color.a as f32) * opacity.clamp(0.0, 1.0)).round() as u8;
    color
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

fn view_box_transform(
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

fn attr_length(node: &SvgNode, name: &str, axis: LengthAxis, state: &PaintState) -> Option<f32> {
    node.attr_ascii_case_insensitive(name)
        .and_then(|value| resolve_svg_length(value, axis, state))
}

fn marker_ref_length(
    marker: &SvgNode,
    name: &str,
    axis: LengthAxis,
    marker_size: f32,
    state: &PaintState,
) -> Option<f32> {
    let value = marker.attr_ascii_case_insensitive(name)?.trim();
    match value {
        "left" | "top" => Some(0.0),
        "center" => Some(marker_size / 2.0),
        "right" | "bottom" => Some(marker_size),
        percent if percent.ends_with('%') => number(percent).map(|v| v / 100.0 * marker_size),
        _ => resolve_svg_length(value, axis, state),
    }
}

fn resolve_svg_length(value: &str, axis: LengthAxis, state: &PaintState) -> Option<f32> {
    let substituted;
    let value = if crate::css::apply::contains_var_function(value) {
        substituted = resolve_var_references(value, &state.custom_props);
        substituted.as_str()
    } else { value };
    let length = crate::css::svg_stroke::parse_distance(value, false)?;
    let resolved = length.resolve_vp(state.font_size, length_reference(axis, state),
        state.root_font_size, state.viewport_width, state.viewport_height);
    resolved.is_finite().then_some(resolved)
}

fn length_reference(axis: LengthAxis, state: &PaintState) -> f32 {
    match axis {
        LengthAxis::X => state.viewport_width.max(1.0),
        LengthAxis::Y => state.viewport_height.max(1.0),
        LengthAxis::Normalized => ((state.viewport_width.powi(2) + state.viewport_height.powi(2))
            / 2.0)
            .sqrt()
            .max(1.0),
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
    let mut rx = attr_length(node, "rx", LengthAxis::X, state);
    let mut ry = attr_length(node, "ry", LengthAxis::Y, state);
    if rx.is_none() {
        rx = ry;
    }
    if ry.is_none() {
        ry = rx;
    }
    let rx = rx.unwrap_or(0.0).abs().min(w / 2.0);
    let ry = ry.unwrap_or(0.0).abs().min(h / 2.0);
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
    let mut b = PathBuilder::new();
    b.push_circle(cx, cy, r);
    b.finish()
}

fn ellipse_path(node: &SvgNode, state: &PaintState) -> Option<Path> {
    let cx = attr_length(node, "cx", LengthAxis::X, state).unwrap_or(0.0);
    let cy = attr_length(node, "cy", LengthAxis::Y, state).unwrap_or(0.0);
    let rx = attr_length(node, "rx", LengthAxis::X, state)?;
    let ry = attr_length(node, "ry", LengthAxis::Y, state)?;
    let mut b = PathBuilder::new();
    b.push_oval(tiny_skia::Rect::from_xywh(
        cx - rx,
        cy - ry,
        rx * 2.0,
        ry * 2.0,
    )?);
    b.finish()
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
            for tag in [b"kern", b"vkrn"] {
                assert!(state.font_features.as_ref().unwrap().features.iter()
                    .any(|feature| feature.tag.as_bytes() == tag && feature.value == 0));
            }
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
        let svg = dom.svg_document.as_ref().unwrap();
        let root = state_for_node(&svg.root, PaintState::default(), &[], &[], Some(dom));
        assert_eq!(root.font_kerning, dom.style.font_kerning);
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
            font_request: crate::fonts::FontRequest { weight, style, synthesis },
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
            if stroke { canvas.stroke_text("HH", 12.0, 48.0); }
            else { canvas.fill_text("HH", 12.0, 48.0); }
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
                Some(Color::BLACK), None, &HashMap::new(), None, None, Some(fonts), None).unwrap()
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
        let body = "<text x='12' y='48'><tspan style='font-synthesis:auto'>HH</tspan></text>";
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
        let render = |body| rasterize_svg_to_rgba(&format!(
            "<svg width='200' height='60' font-size='0' font-family='monospace'>{body}</svg>"
        ), 200, 60).unwrap();
        let expected = render("<text x='4' y='30' font-size='20'>SVG</text>");
        assert!(has_painted_pixel(&expected));
        assert_eq!(render("<text x='4' y='30'>hidden<tspan font-size='20'>SVG</tspan></text>"), expected);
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
            assert!((text_path_start_offset(&doc.root.children[1], &doc.root.children[0],
                &state, 100.0) - expected).abs() < 0.001, "{offset}");
        }
        for invalid in ["-10", "10px", "NaN", "Infinity", "10 20"] {
            let doc = parse_svg_document(&format!(
                "<svg><path pathLength='{invalid}'/><textPath startOffset='20'/></svg>"
            )).unwrap();
            assert_eq!(text_path_start_offset(&doc.root.children[1], &doc.root.children[0],
                &state, 100.0), 20.0, "{invalid}");
        }
        assert_eq!(path_distance_scale(&parse_svg_document("<svg/>").unwrap().root,
            || panic!("uncalibrated paths must not be remeasured")), 1.0);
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
            inherited_gradient_attr(&doc.root.children[0], "x1", &ids),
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
        assert_eq!(
            inherited_gradient_attr(&doc.root.children[0], "x1", &ids),
            None
        );
        assert_eq!(
            inherited_gradient_attr(&doc.root.children[1_999], "x1", &ids),
            Some("25%".into())
        );
        assert!(
            gradient_stops(
                &doc.root.children[0],
                &PaintState::default(),
                &ids,
                &[],
                &mut Vec::new()
            )
            .is_empty()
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
        let props = HashMap::from([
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
        let svg = dom.svg_document.as_ref().unwrap();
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
        canvas.fill_text(text, 4.0, 36.0);
        drop(canvas);
        let mismatch = actual.iter().zip(expected.data()).position(|(a, b)| a != b);
        assert!(
            mismatch.is_none(),
            "first borrowed-font raster mismatch: {mismatch:?}"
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
            let svg = dom.svg_document.as_ref().unwrap();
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
            assert_eq!(text_state.font_family, dom.style.font_family);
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
        let angle = average_marker_angle(170.0, -170.0).abs();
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
    fn native_rasterizer_keeps_path_markers_inside_each_subpath() {
        let data = rasterize_svg_to_rgba(
            r##"<svg width="24" height="12">
                <defs><marker id="m" markerWidth="2" markerHeight="2" refX="1" refY="1" markerUnits="userSpaceOnUse"><rect width="2" height="2" fill="black"/></marker></defs>
                <path d="M2 3 L6 3 M18 3 L22 3" fill="none" stroke="none" marker-end="url(#m)"/>
            </svg>"##,
            24,
            12,
        )
        .unwrap();
        assert!(painted_at(&data, 24, 6, 3));
        assert!(painted_at(&data, 24, 22, 3));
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
