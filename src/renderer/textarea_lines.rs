//! Textarea text through the inline engine (text r11, 2026-11-21).
//!
//! HTML §4.10.11 renders a `textarea`'s value as the control's text, and
//! css-text-3 applies to it like any other block of text: `white-space`
//! (including `normal` and `break-spaces`), `text-align` start/end and
//! `justify`, `word-break`, `overflow-wrap`, `line-break`, `text-indent` and
//! hanging trailing spaces (§4.1.3). One helper lays the value out with the
//! ordinary inline engine, and every textarea site reads the same lines:
//! paint (value and placeholder), caret, hit testing, selection, vertical
//! caret motion, scroll extent and `field-sizing: content`. Paint draws each
//! line's text through the ordinary per-run text path, like body text; no
//! wrapping text buffer is kept.
//!
//! Lines are laid out at CSS px (layout size); paint rasterizes them at the
//! replay scale, as body text does.
//!
//! Cost: when the value preserves segment breaks (`pre`, `pre-wrap`,
//! `pre-line`, `break-spaces`, the textarea default), each `\n` paragraph is
//! laid out on its own and cached by (paragraph text, width, typography), so
//! a keystroke re-lays out only the paragraph it changed. The cache is
//! per thread, bounded by [`TEXTAREA_PARAGRAPH_CACHE_BYTES`], and evicts the
//! least recently used paragraphs, so a live textarea stays resident across
//! frames (the old zero-font control cache emptied itself every 128 entries).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use cosmic_text::FontSystem;

use crate::types::{InlineRun, LayoutLine, Rect};

use super::super::display_list::{PlaceholderTypography, TextareaLayout};

/// Byte budget of the per-thread textarea paragraph cache. A 2,000-line
/// textarea of 50-character lines takes about 7 MB (each paragraph keeps its
/// lines and runs, whose style copy dominates), so 32 MB holds several large
/// textareas at once; past the budget the least recently used quarter goes.
pub(crate) const TEXTAREA_PARAGRAPH_CACHE_BYTES: usize = 32 << 20;

/// One laid-out paragraph of a textarea value.
pub(crate) struct TextareaParagraph {
    pub lines: Vec<LayoutLine>,
    pub runs: Vec<InlineRun>,
    pub height: f32,
    bytes: usize,
}

/// A paragraph placed in the value: its byte start and its top.
pub(crate) struct PlacedParagraph<'a> {
    pub start: usize,
    pub text: &'a str,
    pub y: f32,
    pub layout: Rc<TextareaParagraph>,
}

/// The laid-out lines of a whole textarea value.
pub(crate) struct TextareaLines<'a> {
    pub paragraphs: Vec<PlacedParagraph<'a>>,
}

#[derive(Default)]
struct ParagraphCache {
    scope: Option<crate::layout::inline_layout::FontCacheScope>,
    entries: HashMap<u64, (Rc<TextareaParagraph>, u64)>,
    bytes: usize,
    clock: u64,
    /// The last few values laid out, whole: a frame asks for the same
    /// value several times (paint, caret, extent, hit), so those calls
    /// compare the text instead of hashing every paragraph again.
    recent: Vec<(u64, String, Vec<Rc<TextareaParagraph>>)>,
}

const RECENT_VALUES: usize = 4;
/// Larger values are not kept whole (their paragraphs still are).
const RECENT_VALUE_BYTES: usize = 4 << 20;

thread_local! {
    static PARAGRAPHS: RefCell<ParagraphCache> = RefCell::new(ParagraphCache::default());
}

/// The layout used for a single-line control with no textarea layout (an
/// `input` whose font size is zero): unwrapped, left aligned.
fn single_line_layout() -> TextareaLayout {
    TextareaLayout {
        width: 1_000_000.0,
        white_space: crate::types::WhiteSpace::Pre,
        ..TextareaLayout::default()
    }
}

fn typography_fingerprint(typography: &PlaceholderTypography, layout: &TextareaLayout, line_height: f32) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    typography.font_family.hash(&mut hasher);
    for value in [typography.font_size, typography.font_stretch, typography.letter_spacing,
        typography.word_spacing, line_height]
    {
        value.to_bits().hash(&mut hasher);
    }
    typography.font_weight.hash(&mut hasher);
    typography.font_style.hash(&mut hasher);
    if let Some(features) = typography.font_features.as_deref() {
        for feature in &features.features {
            feature.tag.as_bytes().hash(&mut hasher);
            feature.value.hash(&mut hasher);
        }
    }
    let synthesis = &typography.font_synthesis;
    synthesis.weight.hash(&mut hasher);
    (synthesis.style as u8).hash(&mut hasher);
    layout.hash_into(&mut hasher);
    hasher.finish()
}

fn paragraph_key(fingerprint: u64, text: &str, first: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    fingerprint.hash(&mut hasher);
    first.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
struct TimingGuard(std::time::Instant, bool);

#[cfg(test)]
impl Drop for TimingGuard {
    fn drop(&mut self) {
        let spent = self.0.elapsed().as_secs_f64();
        let call = self.1;
        CALL_TIMING.with(|timing| {
            let (calls, lines, pieces) = timing.get();
            timing.set(if call { (calls + 1, lines + spent, pieces) } else { (calls, lines, pieces + spent) });
        });
    }
}

#[cfg(test)]
thread_local! {
    /// Paragraph layouts run on this thread (tests read it).
    pub(crate) static PARAGRAPH_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// `textarea_lines` calls and their time, and `paint_pieces` time, in
    /// seconds (the typing timing test's breakdown).
    pub(crate) static CALL_TIMING: std::cell::Cell<(usize, f64, f64)> = const { std::cell::Cell::new((0, 0.0, 0.0)) };
}

fn layout_paragraph(
    engine: &mut Option<crate::layout::LayoutEngine>,
    fonts: &mut FontSystem,
    text: &str,
    typography: &PlaceholderTypography,
    layout: &TextareaLayout,
    line_height: f32,
    first: bool,
) -> TextareaParagraph {
    use crate::types::CssLength;
    #[cfg(test)]
    PARAGRAPH_LAYOUTS.with(|count| count.set(count.get() + 1));
    let mut node = crate::types::WebCore::new("div");
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.box_.display = crate::types::Display::Block;
    style.font.font_size = CssLength::Px(typography.font_size.max(0.0));
    style.font.line_height = CssLength::Px(line_height);
    style.font.font_family = typography.font_family.clone();
    style.font.font_weight = crate::types::FontWeight::Value(typography.font_weight);
    style.font.font_style = match typography.font_style {
        1 => crate::types::FontStyle::Italic,
        2 => crate::types::FontStyle::Oblique,
        _ => crate::types::FontStyle::Normal,
    };
    style.font.font_stretch = typography.font_stretch;
    style.font.letter_spacing = CssLength::Px(typography.letter_spacing);
    style.font.word_spacing = CssLength::Px(typography.word_spacing);
    style.font.font_synthesis_weight = typography.font_synthesis.weight;
    style.font.font_synthesis_style = typography.font_synthesis.style;
    style.font.font_synthesis_small_caps = typography.font_synthesis.small_caps;
    style.font.font_synthesis_position = typography.font_synthesis.position;
    // The control's shaping features (font-feature-settings and the
    // font-variant-* features compiled into them) as explicit settings.
    if let Some(features) = typography.font_features.as_ref() {
        let rare = style.rare_mut();
        rare.font_feature_settings = features.features.iter()
            .map(|feature| (String::from_utf8_lossy(feature.tag.as_bytes()).into_owned(), feature.value))
            .collect();
        rare.compiled_font_feature_settings = Some(features.clone());
    }
    style.text.white_space = layout.white_space;
    style.text.text_align = layout.text_align;
    style.text.direction = layout.direction;
    style.text.word_break = layout.word_break;
    style.text.overflow_wrap = layout.overflow_wrap;
    style.text.line_break = layout.line_break;
    style.text.hyphens = layout.hyphens;
    style.text.hanging_punctuation = layout.hanging_punctuation;
    style.text.text_wrap_style = layout.text_wrap_style;
    style.text.tab_size = match layout.tab_size_px {
        Some(px) => crate::types::TabSize::Length(CssLength::Px(px)),
        None => crate::types::TabSize::Number(layout.tab_size_spaces),
    };
    // css-text-3 §7.1: the indent applies to the first line of the block, and
    // with `each-line` also after each forced line break.
    let indented = first || layout.text_indent_flags & crate::css::property_defs::TEXT_INDENT_EACH_LINE != 0;
    style.text.text_indent = CssLength::Px(if indented { layout.text_indent } else { 0.0 });
    style.text.text_indent_flags = layout.text_indent_flags;
    if layout.text_align_last.is_some() {
        style.rare_mut().text_align_last = layout.text_align_last;
    }
    let mut child = crate::types::WebCore::new("#text");
    child.text = text.to_string();
    child.style = node.style.clone();
    std::sync::Arc::make_mut(&mut child.style).box_.display = crate::types::Display::Inline;
    node.children.push(child);
    let engine = engine.get_or_insert_with(|| {
        let mut engine = crate::layout::LayoutEngine::new();
        engine.scale = 1.0;
        engine
    });
    engine.font_system = Some(fonts as *mut _);
    engine.layout_inline(&mut node, layout.width.max(0.0), 0.0, 0.0, 0.0, 16.0);
    engine.font_system = None;
    let mut lines = std::mem::take(&mut node.layout.line_cache);
    let runs = std::mem::take(&mut node.layout.inline_runs);
    if lines.is_empty() {
        // An empty paragraph still has a line: the caret sits on it, at the
        // start edge given by text-align.
        let rtl = layout.direction == crate::types::Direction::RTL;
        let fraction = match layout.text_align {
            crate::types::TextAlign::Center => 0.5,
            crate::types::TextAlign::Right => 1.0,
            crate::types::TextAlign::Start | crate::types::TextAlign::Justify if rtl => 1.0,
            crate::types::TextAlign::End if !rtl => 1.0,
            _ => 0.0,
        };
        let indent = if indented { layout.text_indent } else { 0.0 } * if rtl { -1.0 } else { 1.0 };
        lines.push(LayoutLine {
            x: (layout.width.max(0.0) * fraction + indent).clamp(0.0, layout.width.max(0.0)),
            height: line_height,
            ..LayoutLine::default()
        });
    }
    let height = lines.iter().map(|line| line.y + line.height).fold(line_height, f32::max);
    let bytes = std::mem::size_of::<TextareaParagraph>() + text.len()
        + lines.iter().map(|line| std::mem::size_of::<LayoutLine>() + line.char_x.len() * 4
            + line.visual_segments.len() * std::mem::size_of::<crate::types::VisualSegment>()).sum::<usize>()
        + runs.iter().map(|run| std::mem::size_of::<InlineRun>() + run.path.len() * 8).sum::<usize>();
    TextareaParagraph { lines, runs, height, bytes }
}

pub(in crate::renderer) struct VerticalControlGeometry {
    layout: crate::types::LayoutBox,
    displayed: String,
    // One display-byte boundary per source character, plus the end.
    source_boundaries: Vec<usize>,
}

impl VerticalControlGeometry {
    pub(in crate::renderer) fn new(
        layout: crate::types::LayoutBox,
        displayed: String,
        source_boundaries: Vec<usize>,
    ) -> Self {
        Self { layout, displayed, source_boundaries }
    }

    pub(in crate::renderer) fn display_value(
        source: &str,
        spec: crate::css::case_mapping::TextTransformSpec,
    ) -> (String, Vec<usize>) {
        use crate::css::case_mapping::{TextTransformSpec, transform_pieces};

        if spec == TextTransformSpec::default() {
            let boundaries = source.char_indices().map(|(at, _)| at)
                .chain(std::iter::once(source.len())).collect();
            return (source.to_owned(), boundaries);
        }

        let mut displayed = String::with_capacity(source.len());
        let mut boundaries = vec![0];
        transform_pieces(source, spec, None, |_, piece| {
            displayed.push_str(piece);
            boundaries.push(displayed.len());
        });
        (displayed, boundaries)
    }

    pub(in crate::renderer) fn hit(&self, x: f32, y: f32) -> usize {
        let Some(flow) = self.layout.inline_flow_geometry() else { return 0 };
        let distance = |line: &LayoutLine| {
            let rect = self.layout.physical_line_rect(line);
            (rect.x - x).max(0.0).max(x - rect.right())
        };
        let Some(line) = self.layout.line_cache.iter()
            .min_by(|left, right| distance(left).total_cmp(&distance(right)))
        else { return 0 };
        let logical_line = Rect::new(line.x, line.y, line.width, line.height);
        let (inline, _) = flow.logical_point_in_line(self.layout.content_rect, logical_line, x, y);
        let display_byte = crate::layout::hit_test::get_offset_from_x(
            &self.displayed, &self.layout.inline_runs, line, inline,
        );
        self.source_boundaries.partition_point(|&offset| offset < display_byte)
            .min(self.source_boundaries.len() - 1)
    }
}

pub(in crate::renderer) struct VerticalControlCaret {
    pub segment: [(f32, f32); 2],
    pub next: Option<(f32, f32)>,
    pub ascent: f32,
    pub extent: f32,
}

impl VerticalControlGeometry {
    pub(in crate::renderer) fn caret(
        &self,
        cursor: usize,
        fallback_advance: Option<f32>,
    ) -> Option<VerticalControlCaret> {
        use crate::layout::hit_test::{caret_line_for_offset, get_caret_x};

        let offset = self.source_boundaries[cursor.min(self.source_boundaries.len() - 1)];
        let line = caret_line_for_offset(&self.layout.line_cache, offset)?;
        let caret_x = |offset| {
            get_caret_x(&self.displayed, &self.layout.inline_runs, line, offset)
        };
        let inline = caret_x(offset);
        let next = fallback_advance.map(|fallback| {
            let line_end = line.text_start + line.text_length;
            let next = crate::css::caret::next_grapheme_end(&self.displayed, offset)
                .filter(|&next| next <= line_end && !self.displayed[offset..next].contains('\n'))
                .map(caret_x)
                .filter(|next| (next - inline).abs() > 0.25)
                .unwrap_or(inline + fallback);
            self.layout.caret_segment(line, next, line.height)[0]
        });
        Some(VerticalControlCaret {
            segment: self.layout.caret_segment(line, inline, line.height),
            next,
            ascent: line.ascent,
            extent: line.height,
        })
    }
}

/// The native editor value body before its paint dimensions are assigned.
pub(crate) fn vertical_value_node(
    text: &str,
    control: &crate::types::ComputedStyle,
    text_style: &crate::types::ComputedStyle,
    typography: &PlaceholderTypography,
    layout: &TextareaLayout,
    line_height: f32,
    size: Option<(f32, f32)>,
    color: crate::types::Color,
) -> crate::types::WebCore {
    use crate::types::{ComputedStyle, CssLength, Display, TextTransform, WebCore};
    use std::sync::Arc;

    let mut body = WebCore::new("div");
    body.node_id = 1;
    let mut style = ComputedStyle::default();
    style.font = text_style.font.clone();
    style.font.font_size = CssLength::Px(typography.font_size);
    style.font.line_height = CssLength::Px(line_height);
    style.font.letter_spacing = CssLength::Px(typography.letter_spacing);
    style.font.word_spacing = CssLength::Px(typography.word_spacing);
    style.text = control.text.clone();
    style.text.white_space = layout.white_space;
    style.text.color = color;
    style.text.text_transform = TextTransform::None;
    style.text.text_indent = CssLength::Px(layout.text_indent);
    style.text.tab_size = match layout.tab_size_px {
        Some(px) => crate::types::TabSize::Length(CssLength::Px(px)),
        None => crate::types::TabSize::Number(layout.tab_size_spaces),
    };
    style.text.text_underline_offset = typography.decoration.underline_offset
        .map_or(CssLength::Auto, CssLength::Px);
    style.box_.display = Display::Block;
    if let Some((width, height)) = size {
        style.box_.width = CssLength::Px(width);
        style.box_.height = CssLength::Px(height);
    }
    style.box_.text_decoration = text_style.box_.text_decoration;
    style.box_.text_decoration_color = Some(typography.decoration.color);
    style.box_.text_decoration_style = text_style.box_.text_decoration_style;
    style.box_.text_decoration_thickness = match typography.decoration.thickness_source {
        super::super::display_list::DecorationThicknessSource::Length =>
            CssLength::Px(typography.decoration.thickness),
        _ => text_style.box_.text_decoration_thickness.clone(),
    };
    style.text_shadow = typography.shadow.clone();
    style.selection_style = control.selection_style.clone();
    let rare = style.rare_mut();
    rare.text_align_last = layout.text_align_last;
    rare.text_stroke_width = CssLength::Px(typography.text_stroke_width);
    rare.text_stroke_color = typography.text_stroke_color;
    rare.text_fill_color = typography.text_fill_color;
    rare.fill_stroke = text_style.rare().fill_stroke.clone();
    rare.fill_stroke_provenance = text_style.rare().fill_stroke_provenance;
    rare.paint_order = Some(typography.paint_order);
    rare.font_feature_settings = text_style.rare().font_feature_settings.clone();
    rare.compiled_font_feature_settings = text_style.rare().compiled_font_feature_settings.clone();
    rare.compiled_variant_features = text_style.rare().compiled_variant_features.clone();
    rare.text_decoration_from_font = text_style.rare().text_decoration_from_font;
    body.style = Arc::new(style);

    if text.is_empty() {
        // A caret in an empty value uses the ordinary empty editing strut.
        body.attributes.insert("contenteditable", "true");
    } else {
        let mut child = WebCore::new("#text");
        child.text = text.to_owned();
        child.style = body.style.clone();
        Arc::make_mut(&mut child.style).box_.display = Display::Inline;
        body.children.push(child);
    }
    body
}

/// Lay out native value text using the ordinary vertical inline flow.
/// The value text has already gone through the control's case transformation.
pub(in crate::renderer) fn layout_vertical_value(
    fonts: &mut FontSystem,
    text: &str,
    control: &crate::types::ComputedStyle,
    text_style: &crate::types::ComputedStyle,
    typography: &PlaceholderTypography,
    layout: &TextareaLayout,
    size: (f32, f32),
    single_line: bool,
    color: crate::types::Color,
) -> crate::types::WebCore {
    let line_height = typography.used_line_height(fonts, single_line);
    let (width, x) = if single_line {
        (line_height, (size.0 - line_height) / 2.0)
    } else {
        (size.0, 0.0)
    };
    let mut body = vertical_value_node(
        text, control, text_style, typography, layout, line_height,
        Some((width, size.1)), color,
    );

    let mut engine = crate::layout::LayoutEngine::new();
    engine.font_system = Some(fonts as *mut _);
    engine.layout_box(&mut body, &crate::layout::Constraints::with_height(
        size.0, size.1, x, 0.0, 0.0, 16.0,
    ));
    body
}

/// Lay out `text` (the displayed value: transformed or masked) with the
/// control's typography. `line_height` is the control's used line height.
pub(crate) fn textarea_lines<'a>(
    fonts: &mut FontSystem,
    text: &'a str,
    typography: &PlaceholderTypography,
    line_height: f32,
) -> TextareaLines<'a> {
    #[cfg(test)]
    let started = std::time::Instant::now();
    #[cfg(test)]
    let _timing = TimingGuard(started, true);
    let fallback;
    let layout = match typography.layout.as_deref() {
        Some(layout) => layout,
        None => { fallback = single_line_layout(); &fallback }
    };
    let fingerprint = typography_fingerprint(typography, layout, line_height);
    let scope = crate::layout::inline_layout::font_cache_scope(fonts);
    let mut pieces: Vec<(usize, &'a str)> = Vec::new();
    if layout.white_space.preserves_breaks() {
        let mut start = 0;
        for paragraph in text.split('\n') {
            pieces.push((start, paragraph));
            start += paragraph.len() + 1;
        }
    } else {
        pieces.push((0, text));
    }
    let mut engine = None;
    PARAGRAPHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.scope != Some(scope) {
            cache.scope = Some(scope);
            cache.entries.clear();
            cache.recent.clear();
            cache.bytes = 0;
        }
        if let Some(at) = cache.recent.iter().position(|(key, value, _)| *key == fingerprint && value == text) {
            let entry = cache.recent.remove(at);
            let mut y = 0.0;
            let paragraphs = pieces.into_iter().zip(entry.2.iter())
                .map(|((start, paragraph), laid)| {
                    let placed = PlacedParagraph { start, text: paragraph, y, layout: laid.clone() };
                    y += laid.height;
                    placed
                }).collect();
            cache.recent.push(entry);
            return TextareaLines { paragraphs };
        }
        cache.clock += 1;
        let clock = cache.clock;
        let mut y = 0.0;
        let mut paragraphs = Vec::with_capacity(pieces.len());
        for (index, (start, paragraph)) in pieces.into_iter().enumerate() {
            let key = paragraph_key(fingerprint, paragraph, index == 0);
            let laid = if let Some((laid, used)) = cache.entries.get_mut(&key) {
                *used = clock;
                laid.clone()
            } else {
                let laid = Rc::new(layout_paragraph(&mut engine, fonts, paragraph, typography,
                    layout, line_height, index == 0));
                cache.bytes += laid.bytes;
                cache.entries.insert(key, (laid.clone(), clock));
                laid
            };
            let height = laid.height;
            paragraphs.push(PlacedParagraph { start, text: paragraph, y, layout: laid });
            y += height;
        }
        if engine.is_some() {
            // Laying out may load faces and so move the font scope; what was
            // laid out here is valid under the new one, so keep it.
            cache.scope = Some(crate::layout::inline_layout::font_cache_scope(fonts));
        }
        if text.len() <= RECENT_VALUE_BYTES {
            // The kept values count against the same budget as the paragraphs
            // (at most RECENT_VALUES × RECENT_VALUE_BYTES of it).
            if cache.recent.len() >= RECENT_VALUES {
                let dropped = cache.recent.remove(0);
                cache.bytes -= dropped.1.len();
            }
            cache.bytes += text.len();
            let laid = paragraphs.iter().map(|paragraph: &PlacedParagraph<'_>| paragraph.layout.clone()).collect();
            cache.recent.push((fingerprint, text.to_string(), laid));
        }
        if cache.bytes > TEXTAREA_PARAGRAPH_CACHE_BYTES {
            // Drop the least recently used entries down to three quarters of
            // the budget; this call's paragraphs (used at `clock`) stay.
            let mut ages: Vec<(u64, u64, usize)> = cache.entries.iter()
                .filter(|(_, (_, used))| *used != clock)
                .map(|(key, (laid, used))| (*used, *key, laid.bytes)).collect();
            ages.sort_unstable();
            for (_, key, bytes) in ages {
                if cache.bytes <= TEXTAREA_PARAGRAPH_CACHE_BYTES / 4 * 3 { break; }
                cache.entries.remove(&key);
                cache.bytes -= bytes;
            }
        }
        TextareaLines { paragraphs }
    })
}

#[cfg(test)]
pub(crate) fn textarea_cache_stats() -> (usize, usize) {
    PARAGRAPHS.with(|cache| { let cache = cache.borrow(); (cache.entries.len(), cache.bytes) })
}

impl<'a> TextareaLines<'a> {
    fn paragraph_at(&self, byte: usize) -> &PlacedParagraph<'a> {
        let index = self.paragraphs.partition_point(|paragraph| paragraph.start <= byte).saturating_sub(1);
        &self.paragraphs[index]
    }

    fn paragraph_at_y(&self, y: f32) -> &PlacedParagraph<'a> {
        let index = self.paragraphs.partition_point(|paragraph| paragraph.y <= y).saturating_sub(1);
        &self.paragraphs[index]
    }

    /// The line holding a caret at `local` (paragraph byte offset): the line
    /// it starts or is inside of, so a caret at a soft wrap sits at the start
    /// of the next line.
    fn line_index_at(paragraph: &TextareaParagraph, local: usize) -> usize {
        paragraph.lines.iter().position(|line| line.text_start <= local && local < line.text_start + line.text_length)
            .or_else(|| paragraph.lines.iter().rposition(|line| line.text_start <= local))
            .unwrap_or(0)
    }

    fn caret_x(paragraph: &PlacedParagraph<'_>, line: &LayoutLine, local: usize) -> f32 {
        if paragraph.layout.runs.is_empty() || line.text_length == 0 && line.char_x.is_empty() {
            return line.x;
        }
        crate::layout::hit_test::get_caret_x(paragraph.text, &paragraph.layout.runs, line, local)
    }

    /// Height of all lines and width of the widest one.
    pub fn extent(&self, line_height: f32) -> (f32, f32) {
        let mut width = 0.0_f32;
        for paragraph in &self.paragraphs {
            for line in &paragraph.layout.lines {
                width = width.max(line.width);
            }
        }
        let height = self.paragraphs.last().map_or(line_height, |paragraph| paragraph.y + paragraph.layout.height);
        (width, height.max(line_height))
    }

    /// The caret at byte offset `byte` of the value: (x, line top).
    pub fn caret(&self, byte: usize) -> (f32, f32) {
        let paragraph = self.paragraph_at(byte);
        let local = byte - paragraph.start;
        let line = &paragraph.layout.lines[Self::line_index_at(&paragraph.layout, local)];
        (Self::caret_x(paragraph, line, local), paragraph.y + line.y)
    }

    /// The line top and height of the caret at `byte`.
    pub fn caret_line(&self, byte: usize) -> (f32, f32) {
        let paragraph = self.paragraph_at(byte);
        let line = &paragraph.layout.lines[Self::line_index_at(&paragraph.layout, byte - paragraph.start)];
        (paragraph.y + line.y, line.height)
    }

    fn offset_on_line(paragraph: &PlacedParagraph<'_>, line: &LayoutLine, x: f32) -> usize {
        if paragraph.layout.runs.is_empty() {
            return paragraph.start + line.text_start;
        }
        let local = crate::layout::hit_test::get_offset_from_x(paragraph.text, &paragraph.layout.runs, line, x);
        paragraph.start + local.min(paragraph.text.len())
    }

    /// The byte offset under (x, y).
    pub fn hit(&self, x: f32, y: f32) -> usize {
        let paragraph = self.paragraph_at_y(y);
        let local_y = y - paragraph.y;
        let lines = &paragraph.layout.lines;
        let index = lines.partition_point(|line| line.y <= local_y).saturating_sub(1);
        Self::offset_on_line(paragraph, &lines[index], x)
    }

    /// The caret one line up or down from `byte`, at `goal_x`. Past the last
    /// line it goes to the end of the value, above the first to its start
    /// (as Chrome's textarea does).
    pub fn vertical(&self, byte: usize, goal_x: f32, down: bool) -> Option<usize> {
        let end = self.paragraphs.last().map_or(0, |paragraph| paragraph.start + paragraph.text.len());
        Some(self.vertical_line(byte, goal_x, down).unwrap_or(if down { end } else { 0 }))
    }

    fn vertical_line(&self, byte: usize, goal_x: f32, down: bool) -> Option<usize> {
        let index = self.paragraphs.partition_point(|paragraph| paragraph.start <= byte).saturating_sub(1);
        let paragraph = &self.paragraphs[index];
        let line = Self::line_index_at(&paragraph.layout, byte - paragraph.start);
        let (target, line) = if down {
            if line + 1 < paragraph.layout.lines.len() {
                (paragraph, line + 1)
            } else {
                (self.paragraphs.get(index + 1)?, 0)
            }
        } else if line > 0 {
            (paragraph, line - 1)
        } else {
            let previous = self.paragraphs.get(index.checked_sub(1)?)?;
            (previous, previous.layout.lines.len() - 1)
        };
        Some(Self::offset_on_line(target, &target.layout.lines[line], goal_x))
    }

    /// Selection areas of the byte range `range`, one per line it touches.
    pub fn selection(&self, range: std::ops::Range<usize>) -> Vec<Rect> {
        let mut rects = Vec::new();
        for paragraph in &self.paragraphs {
            let end = paragraph.start + paragraph.text.len();
            if end < range.start || paragraph.start > range.end { continue; }
            for line in &paragraph.layout.lines {
                let line_start = paragraph.start + line.text_start;
                let line_end = line_start + line.text_length;
                let first = range.start.max(line_start);
                let last = range.end.min(line_end);
                if first >= last { continue; }
                let a = crate::layout::hit_test::get_caret_x_leaning(paragraph.text, &paragraph.layout.runs,
                    line, first - paragraph.start, Some(true));
                let b = crate::layout::hit_test::get_caret_x_leaning(paragraph.text, &paragraph.layout.runs,
                    line, last - paragraph.start, Some(false));
                if (b - a).abs() > 0.0 {
                    rects.push(Rect::new(a.min(b), paragraph.y + line.y, (b - a).abs(), line.height));
                }
            }
        }
        rects
    }

    /// The pieces paint draws: byte ranges of the value with their left edge
    /// and line top. A line splits at its bidi segments, and at white space
    /// when spaces collapse, the line is justified or it holds a tab, so each
    /// piece starts where layout put it.
    ///
    /// `visible` (top, bottom, in the value's coordinates) limits the pieces
    /// to the lines that can reach the painted area, so a long value costs
    /// only what shows.
    pub fn paint_pieces(&self, collapse: bool, visible: Option<(f32, f32)>) -> Vec<(std::ops::Range<usize>, f32, f32)> {
        #[cfg(test)]
        let _timing = TimingGuard(std::time::Instant::now(), false);
        let mut pieces = Vec::new();
        let (top, bottom) = visible.unwrap_or((f32::NEG_INFINITY, f32::INFINITY));
        let first = self.paragraphs.partition_point(|paragraph| paragraph.y + paragraph.layout.height < top);
        for paragraph in &self.paragraphs[first..] {
            if paragraph.y > bottom { break; }
            let text = paragraph.text;
            for line in &paragraph.layout.lines {
                let line_end = (line.text_start + line.text_length).min(text.len());
                if line.text_start >= line_end { continue; }
                let y = paragraph.y + line.y;
                if y + line.height < top || y > bottom { continue; }
                let mut segments: Vec<(usize, usize)> = line.visual_segments.iter()
                    .map(|segment| (segment.logical_start.max(line.text_start),
                        (segment.logical_start + segment.length).min(line_end)))
                    .filter(|(start, end)| start < end)
                    .collect();
                if segments.is_empty() { segments.push((line.text_start, line_end)); }
                let line_text = &text[line.text_start..line_end];
                let split = collapse || line.extra_space_per_word != 0.0 || line.extra_space_per_char != 0.0
                    || line_text.contains('\t');
                for (start, end) in segments {
                    let mut push = |from: usize, to: usize| {
                        let a = crate::layout::hit_test::get_caret_x_leaning(text, &paragraph.layout.runs,
                            line, from, Some(true));
                        let b = crate::layout::hit_test::get_caret_x_leaning(text, &paragraph.layout.runs,
                            line, to, Some(false));
                        pieces.push((paragraph.start + from..paragraph.start + to, a.min(b), y));
                    };
                    if !split {
                        push(start, end);
                        continue;
                    }
                    // Inter-character justification spreads every character;
                    // otherwise words are placed and the space between them
                    // (collapsed, justified or a tab stop) is left to layout.
                    let each_char = line.extra_space_per_char != 0.0;
                    let mut word_start = None;
                    for (at, ch) in text[start..end].char_indices().map(|(at, ch)| (start + at, ch)) {
                        let space = matches!(ch, ' ' | '\t' | '\n');
                        if space || each_char {
                            if let Some(from) = word_start.take() { push(from, at); }
                            if !space { push(at, at + ch.len_utf8()); }
                        } else if word_start.is_none() {
                            word_start = Some(at);
                        }
                    }
                    if let Some(from) = word_start { push(from, end); }
                }
            }
        }
        pieces
    }
}
