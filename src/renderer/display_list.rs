//! Display list — recorded paint commands for cached rendering.
//!
//! Instead of painting directly to a pixmap, the renderer builds a display list
//! of paint commands. The list can be cached per stacking context and only
//! rebuilt when dirty. Replaying a cached list is much faster than re-traversing
//! the box tree and re-computing geometry.
//!
//! This is an intermediate representation between the layout tree and the final
//! rasterized output. It enables:
//! - Cached stacking contexts (only repaint what changed)
//! - Hit testing by walking the list in reverse
//! - Debug/inspector visualization
//! - Future: GPU acceleration, layer compositing

use crate::types::{Color, GradientDirection, Rect, TextTransform, TextUnderlinePosition};

/// A zero-radius backdrop blur leaves the destination untouched. Keep the
/// command (and its stacking semantics), but do not sample or composite pixels.
pub(super) fn backdrop_filters_are_noop(filters: &[(u8, f32, f32, f32, Color)]) -> bool {
    filters.iter().all(|&(kind, radius, _, _, _)| kind == 0 && radius == 0.0)
}

#[cfg(test)]
#[path = "../tests/test_font_synthesis_transport.rs"]
mod font_synthesis_transport_tests;

#[cfg(test)]
#[path = "../tests/test_control_text_paint_transport.rs"]
mod control_text_paint_transport_tests;

/// The resolved box of a file input's `::file-selector-button` (css-pseudo-4
/// §3.6): its padding and border (top, right, bottom, left, in px), border
/// colours, corner radius and inline-end margin. `native` keeps the platform
/// button look: the button still has the UA background and border, which
/// Chrome 155 likewise drops once an author restyles either.
#[derive(Clone, Debug, PartialEq)]
pub struct FileButtonBox {
    pub padding: [f32; 4],
    pub border: [f32; 4],
    pub border_colors: [Color; 4],
    /// Per-side border styles, encoded as for `PaintCmd::Border`.
    pub border_styles: [u8; 4],
    /// Per-corner `border-radius` (top-left, top-right, bottom-right,
    /// bottom-left), horizontal and vertical.
    pub radii: [f32; 4],
    pub radii_y: [f32; 4],
    pub margin_inline_end: f32,
    pub native: bool,
}

impl Default for FileButtonBox {
    /// The UA box: `padding: 1px 6px; border: 2px outset; margin-inline-end: 4px`.
    fn default() -> Self {
        Self {
            padding: [1.0, 6.0, 1.0, 6.0],
            border: [2.0; 4],
            border_colors: [Color::BLACK; 4],
            border_styles: [8; 4],
            radii: [0.0; 4],
            radii_y: [0.0; 4],
            margin_inline_end: 4.0,
            native: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaceholderTypography {
    pub font_synthesis: webcanvas::fonts::FontSynthesis,
    pub font_features: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
    pub opacity: f32,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_style: u8,
    pub font_family: String,
    pub font_stretch: f32,
    pub normal_line_height: bool,
    pub line_height: f32,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub text_transform: TextTransform,
    /// Paint-only overrides; absent colors use the control/pseudo currentColor.
    pub text_fill_color: Option<Color>,
    pub text_stroke_width: f32,
    pub text_stroke_color: Option<Color>,
    pub paint_order: crate::types::PaintOrder,
    pub glyph_paint: Option<std::sync::Arc<GlyphPaint>>,
    pub decoration: TextDecoration,
    pub shadow: std::sync::Arc<[crate::types::TextShadow]>,
    /// Boxed: kept out of `PaintCmd::FormElement`'s inline placeholder
    /// typography (`PaintCmd` size pin, `test_paint_r1`).
    pub layout: Option<Box<TextareaLayout>>,
}

/// The text properties a `textarea`'s value is laid out with
/// (`renderer::textarea_lines`, inline engine), copied from the control's
/// computed style at layout size. It rides in
/// the control's boxed typography.
#[derive(Clone, Debug, PartialEq)]
pub struct TextareaLayout {
    /// Content-box width the lines wrap in, in CSS px.
    pub width: f32,
    /// Ordinary vertical inline text commands in the control's local content box.
    pub vertical_ink: Option<std::sync::Arc<[PaintCmd]>>,
    pub white_space: crate::types::WhiteSpace,
    pub text_align: crate::types::TextAlign,
    pub text_align_last: Option<crate::types::TextAlign>,
    pub direction: crate::types::Direction,
    pub word_break: crate::types::WordBreak,
    pub overflow_wrap: crate::types::OverflowWrap,
    pub line_break: crate::types::LineBreak,
    pub hyphens: crate::types::Hyphens,
    pub hanging_punctuation: u8,
    pub text_wrap_style: crate::types::TextWrapStyle,
    /// Resolved `text-indent` in px and its keyword flags.
    pub text_indent: f32,
    pub text_indent_flags: u8,
    /// `tab-size` as a length in px, or else as a number of spaces.
    pub tab_size_px: Option<f32>,
    pub tab_size_spaces: f32,
}

impl Default for TextareaLayout {
    fn default() -> Self {
        Self {
            width: 0.0,
            vertical_ink: None,
            white_space: crate::types::WhiteSpace::PreWrap,
            text_align: crate::types::TextAlign::Start,
            text_align_last: None,
            direction: crate::types::Direction::LTR,
            word_break: crate::types::WordBreak::Normal,
            overflow_wrap: crate::types::OverflowWrap::Normal,
            line_break: crate::types::LineBreak::Auto,
            hyphens: crate::types::Hyphens::Manual,
            hanging_punctuation: 0,
            text_wrap_style: crate::types::TextWrapStyle::default(),
            text_indent: 0.0,
            text_indent_flags: 0,
            tab_size_px: None,
            tab_size_spaces: 8.0,
        }
    }
}

impl TextareaLayout {
    pub(crate) fn hash_into(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        use std::mem::discriminant;
        for value in [self.width, self.text_indent, self.tab_size_px.unwrap_or(-1.0), self.tab_size_spaces] {
            value.to_bits().hash(hasher);
        }
        self.white_space.hash(hasher);
        discriminant(&self.text_align).hash(hasher);
        self.text_align_last.map(|align| discriminant(&align)).hash(hasher);
        discriminant(&self.direction).hash(hasher);
        discriminant(&self.word_break).hash(hasher);
        discriminant(&self.overflow_wrap).hash(hasher);
        discriminant(&self.line_break).hash(hasher);
        discriminant(&self.hyphens).hash(hasher);
        self.hanging_punctuation.hash(hasher);
        self.text_wrap_style.hash(hasher);
        self.text_indent_flags.hash(hasher);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlTextSelection {
    /// Character offsets in the displayed (transformed or password-masked) value.
    pub range: std::ops::Range<usize>,
    pub background: Color,
    pub foreground: Color,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NormalTextSelection {
    /// Selection areas in the text command's untransformed document coordinates.
    pub rects: std::sync::Arc<[Rect]>,
    pub background: Color,
    pub foreground: Color,
    /// Which side of the selection this command paints.
    pub phase: SelectionPhase,
}

/// css-pseudo-4 §3.6: the selection overlay's own shadows and underlines
/// paint above the originating text and below the selected glyphs. A text
/// command under such layers paints in two phases around them: its
/// unselected side (background, decorations, stroke and the glyph pixels
/// outside the selection rectangles), then, after the layers, a copy
/// painting only the glyph pixels inside them. Each glyph pixel is assigned
/// to one side by its centre, so a cluster split by the selection boundary
/// (a ligature) paints once. Text without such layers paints `Both` at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionPhase {
    #[default]
    Both,
    Unselected,
    Selected,
}

impl PlaceholderTypography {
    pub(crate) fn used_line_height(
        &self,
        fonts: &mut cosmic_text::FontSystem,
        minimum_normal: bool,
    ) -> f32 {
        let normal = crate::layout::inline_layout::font_metrics_for_attrs(
            Some(fonts),
            &self.font_family,
            self.font_size,
            cosmic_text::Weight(self.font_weight),
            match self.font_style {
                1 => cosmic_text::Style::Italic,
                2 => cosmic_text::Style::Oblique,
                _ => cosmic_text::Style::Normal,
            },
            crate::layout::inline_layout::stretch_from_percent(self.font_stretch),
        )
        .2;
        if self.normal_line_height {
            normal
        } else if minimum_normal {
            self.line_height.max(normal)
        } else {
            self.line_height
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GradientPaint {
    pub rect: Rect,
    pub gradient_type: u8,
    pub angle: f32,
    pub direction: GradientDirection,
    pub radial_center_x: f32,
    pub radial_center_y: f32,
    pub radial_radius_x: f32,
    pub radial_radius_y: f32,
    pub stops: Vec<(Color, f32)>,
}

/// Immutable used glyph paint. Channel ownership is independent of whether
/// that channel currently contributes visible pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphPaint {
    pub fill: Option<Color>,
    pub fill_opacity: f32,
    pub strokes: Option<std::sync::Arc<[GlyphStroke]>>,
    pub stroke_opacity: f32,
    pub order: crate::types::PaintOrder,
    pub pending_fill: bool,
    pub pending_stroke: bool,
    /// UTF-8 source visibility, applied after shaping without changing context.
    pub text_visibility: Option<std::sync::Arc<TextVisibility>>,
}

impl Default for GlyphPaint {
    fn default() -> Self {
        Self { fill: None, fill_opacity: 1.0, strokes: None, stroke_opacity: 1.0,
            order: crate::types::PaintOrder::default(), pending_fill: false,
            pending_stroke: false, text_visibility: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextVisibleRange {
    pub range: std::ops::Range<usize>,
    pub allow_partial_cluster: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextVisibility {
    pub(crate) ranges: Box<[TextVisibleRange]>,
}

impl TextVisibility {
    pub fn ranges(&self) -> &[TextVisibleRange] { &self.ranges }
    pub fn new(text: &str, mut ranges: Vec<TextVisibleRange>) -> Option<Self> {
        if ranges.iter().any(|item| item.range.start > item.range.end
            || !text.is_char_boundary(item.range.start) || !text.is_char_boundary(item.range.end)) {
            return None;
        }
        ranges.retain(|item| !item.range.is_empty());
        ranges.sort_unstable_by_key(|item| (item.range.start, item.range.end));
        let mut count = 0;
        for index in 0..ranges.len() {
            if count != 0 && ranges[index].range.start < ranges[count - 1].range.end {
                return None;
            }
            if count != 0 && ranges[index].range.start == ranges[count - 1].range.end
                && ranges[index].allow_partial_cluster == ranges[count - 1].allow_partial_cluster {
                ranges[count - 1].range.end = ranges[index].range.end;
            } else {
                ranges.swap(count, index);
                count += 1;
            }
        }
        ranges.truncate(count);
        Some(Self { ranges: ranges.into_boxed_slice() })
    }

    pub fn includes(&self, start: usize, end: usize) -> bool {
        if start >= end { return false; }
        let first = self.ranges.partition_point(|item| item.range.end <= start);
        self.ranges[first..].iter().take_while(|item| item.range.start < end).any(|item|
            item.allow_partial_cluster || (item.range.start <= start && end <= item.range.end))
    }

    pub fn covers_text(&self, length: usize) -> bool {
        let mut end = 0;
        for item in &self.ranges {
            if item.range.start != end { return false; }
            end = item.range.end;
        }
        end == length
    }

    pub fn fragment(&self, text: &str, offset: usize) -> Option<Self> {
        let end = offset.checked_add(text.len())?;
        let first = self.ranges.partition_point(|item| item.range.end <= offset);
        let ranges = self.ranges[first..].iter().take_while(|item| item.range.start < end)
            .map(|item| TextVisibleRange {
                range: item.range.start.max(offset) - offset..item.range.end.min(end) - offset,
                allow_partial_cluster: item.allow_partial_cluster,
            }).collect();
        Self::new(text, ranges)
    }
}

#[cfg(test)]
mod text_visibility_tests {
    use super::*;

    #[test]
    fn checked_visibility_masks_preserve_utf8_and_merge_only_equal_policies() {
        let text = "\u{00e9}abcd";
        let range = |range, allow_partial_cluster| TextVisibleRange { range, allow_partial_cluster };
        assert!(TextVisibility::new(text, vec![range(0..1, false)]).is_none());
        assert!(TextVisibility::new(text, vec![range(5..4, false)]).is_none());
        assert!(TextVisibility::new(text, vec![range(0..4, false), range(2..6, false)]).is_none());
        let full = TextVisibility::new(text, vec![range(4..6, false), range(0..2, false), range(2..4, false)]).unwrap();
        assert_eq!(full.ranges().len(), 1);
        assert!(full.covers_text(text.len()));
        assert!(full.includes(0, text.len()));
        let partial = TextVisibility::new(text, vec![range(0..2, true), range(2..4, false)]).unwrap();
        assert_eq!(partial.ranges().len(), 2);
        assert!(partial.includes(0, 5), "the first-item exception may retain its whole shaped cluster");
        assert!(!partial.includes(2, 5), "later clusters cannot straddle elided source");
        let fragment = partial.fragment("ab", 2).unwrap();
        assert!(fragment.covers_text(2));
        assert!(!fragment.ranges()[0].allow_partial_cluster);
        let empty = TextVisibility::new(text, Vec::new()).unwrap();
        assert!(!empty.includes(0, 2));
        assert!(!empty.covers_text(text.len()));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphStroke {
    pub geometry: std::sync::Arc<tiny_skia::Stroke>,
    pub dash: Option<std::sync::Arc<GlyphDash>>,
    pub color: Color,
}

/// Prepared once in CSS coordinates and shared by every stroke layer.
#[derive(Debug, PartialEq)]
pub struct GlyphDash {
    pub(super) pattern: tiny_skia::StrokeDash,
    interval_bytes: usize,
}

impl GlyphDash {
    pub fn new(intervals: Vec<f32>, offset: f32) -> Option<Self> {
        let interval_bytes = intervals.capacity().saturating_mul(std::mem::size_of::<f32>());
        Some(Self { pattern: tiny_skia::StrokeDash::new(intervals, offset)?, interval_bytes })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BorderImageSource {
    Raster(ImageRef),
    Gradient(std::sync::Arc<GradientPaint>),
}

impl From<ImageRef> for BorderImageSource {
    fn from(image: ImageRef) -> Self {
        Self::Raster(image)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MaskPaintLayer {
    pub rect: Rect,
    pub no_clip: bool,
    pub origin: Rect,
    pub tile: Rect,
    pub data: Option<ImageRef>,
    pub gradient: Option<std::sync::Arc<GradientPaint>>,
    pub luminance: bool,
    pub repeat_x_mode: u8,
    pub repeat_y_mode: u8,
    /// Operator applied to this layer over the composite of layers below it.
    pub composite: u8,
}

/// Coordinate space for background image sampling, independent of clipping.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BackgroundPaintSpace {
    #[default]
    Scroll,
    Viewport,
    Local { node_id: u32, scroll_x: f32, scroll_y: f32 },
}

/// A single paint command in the display list.
#[derive(Clone, Debug, PartialEq)]
pub enum PaintCmd {
    /// Fill a rectangle with a solid color.
    FillRect {
        rect: Rect,
        color: Color,
        radius: [f32; 4],
        radius_y: [f32; 4],
    },

    /// A local background color whose painting area moves with its scroll owner.
    BackgroundColor {
        rect: Rect,
        color: Color,
        radius: [f32; 4],
        radius_y: [f32; 4],
        space: BackgroundPaintSpace,
    },

    /// Draw a border on a rectangle.
    Border {
        rect: Rect,
        widths: [f32; 4], // top, right, bottom, left
        colors: [Color; 4],
        styles: [u8; 4], // 0=none, 1=solid, 2=dashed, 3=dotted, 4=double, etc.
        radii: [f32; 4], // top-left, top-right, bottom-right, bottom-left
        radii_y: [f32; 4],
        opacity: f32,
    },

    /// Draw a CSS image source through its nine border-image regions.
    BorderImage {
        rect: Rect,
        widths: [f32; 4],
        slices: [f32; 4],
        repeat_x_mode: u8, // 0=stretch, 1=repeat, 2=space, 3=round
        repeat_y_mode: u8, // 0=stretch, 1=repeat, 2=space, 3=round
        fill_center: bool,
        data: BorderImageSource,
    },

    /// Draw a text run at a position.
    Text {
        font_synthesis: webcanvas::fonts::FontSynthesis,
        font_features: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
        selection: Option<NormalTextSelection>,
        x: f32,
        y: f32,
        text: String,
        font_family: String,
        font_size: f32,
        font_weight: u16,
        font_style: u8,    // 0=normal, 1=italic, 2=oblique
        font_stretch: f32, // percentage (100.0 = normal)
        line_height: f32,
        color: Color,
        decoration: TextDecoration,
        letter_spacing: f32,
        word_spacing: f32,
        small_caps: bool,
    },

    /// A CSS gradient painted through descendant text glyphs.
    PushTextGradient {
        space: BackgroundPaintSpace,
        rect: Rect,
        /// Physical owner coverage, independent of image attachment/position.
        clip: Rect,
        background_color: Color,
        gradient_type: u8,
        angle: f32,
        direction: GradientDirection,
        radial_center_x: f32,
        radial_center_y: f32,
        radial_radius_x: f32,
        radial_radius_y: f32,
        stops: Vec<(Color, f32)>,
        /// css-backgrounds-4 `background-clip: text` with image layers or
        /// blending: the element's whole background stack (text-clipped
        /// layers painted to their box), in this command's coordinate space.
        /// Replay rasterizes it once into an isolated surface and glyphs
        /// sample that instead of the gradient fields (`gradient_type` 255).
        layers: Option<std::sync::Arc<[PaintCmd]>>,
    },
    PopTextGradient,

    /// Glyph outline paint, scoped independently from decoration and fill.
    PushTextStroke { width: f32, color: Color, stroke_first: bool },
    PopTextStroke,
    PushGlyphPaint { paint: std::sync::Arc<GlyphPaint> },
    PopGlyphPaint,

    /// Draw an image (RGBA data) at a position.
    Image {
        rect: Rect,
        data: ImageRef,
    },

    /// Push a clip rectangle — all subsequent commands are clipped to this rect.
    PushClip {
        rect: Rect,
        radius: [f32; 4],
        radius_y: [f32; 4],
    },

    /// Push an arbitrary polygon clip in document coordinates.
    PushClipPath {
        points: Vec<(f32, f32)>,
        even_odd: bool,
    },

    /// Push a parsed CSS path clip at the reference-box origin.
    PushClipSvgPath {
        path: std::sync::Arc<tiny_skia::Path>,
        fill_rule: tiny_skia::FillRule,
        origin: (f32, f32),
    },

    /// Pop the current clip.
    PopClip,

    /// Push a CSS transform.
    PushTransform {
        node_id: u32,
        transform: [f32; 6],
    }, // 2D affine: [a, b, c, d, e, f]

    /// Pop the current transform.
    PopTransform,

    /// Push opacity — all subsequent commands are rendered with this alpha.
    PushOpacity {
        alpha: f32,
    },

    /// Pop opacity.
    PopOpacity,

    /// Push a CSS filter — content rendered into a layer, filter applied on pop.
    PushFilter {
        filters: Vec<(u8, f32, f32, f32, crate::types::Color)>,
    },
    // filter type: 0=blur, 1=brightness, 2=contrast, 3=grayscale, 4=hue-rotate,
    //              5=invert, 6=opacity, 7=saturate, 8=sepia, 9=drop-shadow
    /// Pop filter layer.
    PopFilter,

    /// Filter the already-painted backdrop within the element's border box.
    BackdropFilter {
        /// Offscreen layers the element itself opened before this command
        /// (opacity, filter, mask). The backdrop is read beneath them, from the
        /// element's backdrop root, and the result paints into the innermost
        /// layer so the element's own effects still apply to it.
        source_depth: u8,
        rect: Rect,
        radii: [f32; 4],
        radii_y: [f32; 4],
        filters: Vec<(u8, f32, f32, f32, crate::types::Color)>,
    },

    /// Push a CSS mask layer. Subsequent element content is rendered offscreen,
    /// then composited through the mask image on pop.
    PushMask {
        /// Painting area after `mask-clip`.
        rect: Rect,
        no_clip: bool,
        /// Box used by `mask-position`, `mask-size`, and `mask-repeat`.
        origin: Rect,
        /// First mask tile, before repetition.
        tile: Rect,
        data: ImageRef,
        luminance: bool,
        repeat_x_mode: u8,
        repeat_y_mode: u8,
    },

    /// Multiple CSS mask images form one isolated mask before masking content.
    PushMaskGroup {
        layers: Vec<MaskPaintLayer>,
    },

    /// Pop the current CSS mask layer.
    PopMask,

    /// Push a blend mode layer — subsequent content is composited with this
    /// mode (`BLEND_MODE_PLUS` for the additive `plus`).
    PushBlendMode {
        mode: u8,
    }, // 0=normal, 1=multiply, 2=screen, 3=overlay, etc.

    /// Pop blend mode.
    PopBlendMode,

    /// Draw a box shadow.
    BoxShadow {
        rect: Rect,
        color: Color,
        offset_x: f32,
        offset_y: f32,
        /// Gaussian standard deviation in CSS px: half the CSS blur radius.
        blur: f32,
        spread: f32,
        inset: bool,
        radii: [f32; 4],
        radii_y: [f32; 4],
    },

    /// Draw a linear or radial gradient.
    Gradient {
        space: BackgroundPaintSpace,
        /// One positioned gradient image tile, after background-size/position.
        rect: Rect,
        /// Background positioning area used for space/round tile distribution.
        container: Rect,
        /// The background PAINTING area — `background-clip`, initially the
        /// border box. Only the part of the gradient inside this rect is drawn,
        /// which is a different box from `rect` whenever the two properties
        /// disagree (css-backgrounds-3 §3.6, §3.7).
        clip: Rect,
        /// `background-repeat`, resolved per axis. A repeating gradient tiles
        /// its positioning area across the painting area.
        repeat_x_mode: u8, // 0=no-repeat, 1=repeat, 2=space, 3=round
        repeat_y_mode: u8, // 0=no-repeat, 1=repeat, 2=space, 3=round
        gradient_type: u8, // 1=linear, 2=radial, 3=repeating-linear, 4=repeating-radial
        angle: f32,
        direction: GradientDirection,
        radial_center_x: f32,
        radial_center_y: f32,
        radial_radius_x: f32,
        radial_radius_y: f32,
        stops: Vec<(Color, f32)>, // (color, position 0..1)
        radii: [f32; 4],
        radii_y: [f32; 4],
        opacity: f32,
        blend_mode: u8,
    },

    /// Draw an outline within its outer ink bounds; offset is already
    /// included in rect/radii and retained for diagnostics.
    Outline {
        rect: Rect,
        width: f32,
        color: Color,
        style: u8, // same encoding as border styles
        offset: f32,
        radii: [f32; 4],
        radii_y: [f32; 4],
    },

    /// Draw the native resize affordance for CSS `resize`.
    ResizeGrip {
        rect: Rect,
        color: Color,
        mode: u8, // 1=both, 2=horizontal, 3=vertical
        from_left: bool,
    },

    /// Draw a horizontal line (for <hr>).
    HorizontalRule {
        x1: f32,
        y1: f32,
        x2: f32,
    },

    /// List marker: 0=disc, 1=circle, 2=square, 3=text, 4=image URL in `text`.
    ListMarker {
        font_synthesis: webcanvas::fonts::FontSynthesis,
        font_features: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
        marker_type: u8,
        text_align: crate::types::TextAlign,
        x: f32,
        y: f32,
        size: f32,
        color: Color,
        text: String, // for numbered markers
        image: Option<ImageRef>,
        font_family: String,
        font_size: f32,
        font_weight: u16,
        font_style: u8,
        line_height: f32,
    },

    /// Form element placeholder — the replay function handles rendering.
    FormElement {
        progress_animation: Option<crate::types::native_progress::ProgressAnimationSample>,
        font_synthesis: webcanvas::fonts::FontSynthesis,
        tag: String,
        input_type: String,
        rect: Rect,
        node_id: u32,
        attributes: Vec<(String, String)>,
        font_size: f32,
        font_weight: u16,
        font_family: String,
        color: Color,
        text_indent: f32,
        accent_color: Option<Color>,
        text_align: crate::types::TextAlign,
        direction: crate::types::Direction,
        placeholder_color: Color,
        value_typography: Option<Box<PlaceholderTypography>>,
        placeholder_typography: Option<PlaceholderTypography>,
        file_button_typography: Option<Box<PlaceholderTypography>>,
        file_button_color: Color,
        file_button_background: Color,
        file_button_box: Option<Box<FileButtonBox>>,
        file_button_font_size: f32,
        file_button_font_weight: u16,
        file_button_font_family: String,
        file_button_font_features: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
        file_button_font_synthesis: webcanvas::fonts::FontSynthesis,
        checked: bool,
        value: String,
        placeholder: String,
        input_cursor: usize,
        text_selection: Option<ControlTextSelection>,
        appearance_none: bool,
        slider_orientation: crate::types::SliderOrientation,
        /// The control's writing mode is VERTICAL (`vertical-rl`/`vertical-lr`).
        ///
        /// A form control is laid out along its INLINE axis, and a vertical
        /// writing mode turns that axis on its side — which is how CSS says
        /// "this slider runs up and down" without a second element or a
        /// non-standard `orient` attribute. Resolved here, where the computed
        /// style is, rather than sniffed out of the `style` attribute in the
        /// painter: a stylesheet rule sets it just as well as an inline one.
        vertical: bool,
        /// A `<select>`'s option LABELS, in tree order. Empty for every other
        /// control.
        ///
        /// A list box draws its options itself — it is not a closed control
        /// with one visible value — so the labels have to reach the painter.
        /// The closed dropdown needs only `value`, which is why this was not
        /// here before.
        options: Vec<String>,
        /// The index of the FIRST selected option, or `-1` for none — which is
        /// the normal resting state of a list box, whose options HTML does not
        /// auto-select.
        selected: i32,
        /// The selectedness of every option, parallel to `options`. A
        /// `multiple` list box paints all of them, so one index is not enough.
        selected_all: Vec<bool>,
        /// Native value content scrolls without moving the control's border or scrollbar.
        content_scroll: (f32, f32),
        /// css-fonts-4 §4.9: the control's text uses a face in its
        /// `font-display` block period, so replay draws none of it (the
        /// control chrome and fallback measurements stay).
        text_blocked: bool,
    },

    /// Draw a text shadow (separate from main text for layering).
    TextShadow {
        font_synthesis: webcanvas::fonts::FontSynthesis,
        font_features: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
        x: f32,
        y: f32,
        text: String,
        font_family: String,
        font_size: f32,
        font_weight: u16,
        font_style: u8,
        font_stretch: f32,
        line_height: f32,
        color: Color,
        blur: f32,
        letter_spacing: f32,
        word_spacing: f32,
        small_caps: bool,
    },

    /// Background image with positioning/sizing metadata.
    BackgroundImage {
        space: BackgroundPaintSpace,
        /// The background POSITIONING area — `background-origin`, initially the
        /// padding box. The builder has already resolved `pos_x`/`pos_y` and
        /// `draw_w`/`draw_h` against it, so the painter reads it only for
        /// diagnostics.
        container: Rect,
        /// The background PAINTING area — `background-clip`, initially the
        /// border box. Tiles fill it and nothing is drawn outside it
        /// (css-backgrounds-3 §3.6, §3.7).
        clip: Rect,
        data: ImageRef,
        size_mode: u8, // 0=auto, 1=cover, 2=contain, 3=explicit
        draw_w: f32,
        draw_h: f32,
        pos_x: f32,
        pos_y: f32,
        repeat_x_mode: u8, // 0=no-repeat, 1=repeat, 2=space, 3=round
        repeat_y_mode: u8, // 0=no-repeat, 1=repeat, 2=space, 3=round
        radii: [f32; 4],
        radii_y: [f32; 4],
        blend_mode: u8,
    },

    /// Marker: start of a stacking context.
    BeginStackingContext {
        node_id: u32,
        z_index: i32,
    },

    /// Marker: end of a stacking context.
    EndStackingContext,
    /// Paint the enclosed fixed-position box in viewport coordinates while
    /// preserving its place in the surrounding stacking order.
    BeginFixedPosition,
    EndFixedPosition,
}

/// Text decoration info for a text run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DecorationThicknessSource {
    #[default]
    Length,
    FirstAvailableFont,
    OwnerFont,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextDecoration {
    pub underline: bool,
    pub overline: bool,
    pub strikethrough: bool,
    pub color: Color,
    pub style: u8, // 0=solid, 1=double, 2=dotted, 3=dashed, 4=wavy
    pub thickness: f32,
    /// The numeric width is the auto fallback until the selected face is available.
    pub thickness_source: DecorationThicknessSource,
    /// None is the UA's automatic offset; explicit zero and negative lengths are retained.
    pub underline_offset: Option<f32>,
    pub underline_position: TextUnderlinePosition,
    pub skip_ink: bool,
    /// `text-decoration-skip-ink: all`: ink skipping also covers East Asian
    /// wide glyphs, which `auto` crosses (css-text-decor-4 §2.6).
    pub skip_ink_all: bool,
    /// css-text-decor-4 `spelling-error` / `grammar-error` lines, painted in
    /// the UA's platform style regardless of the decoration's colour, style,
    /// thickness, offset and skip-ink.
    pub spelling_error: bool,
    pub grammar_error: bool,
    /// css-text-decor-4 §2.7: the run is in vertical typographic mode and is
    /// painted on a line turned for vertical flow. Underlines and overlines
    /// then sit just outside the em box (centred on the line's central
    /// baseline) instead of being placed from the alphabetic baseline.
    pub vertical_typographic: bool,
    /// With `vertical_typographic`: the used `text-underline-position` side is
    /// `right`, the line-over side in both `vertical-rl` and `vertical-lr`, so
    /// the underline is drawn over the text and an overline switches to the
    /// line-under side.
    pub underline_over: bool,
    /// css-text-decor-3 §2.1 with several decorating boxes: each box's lines
    /// with its own colour, style and thickness, outermost first. When set,
    /// these replace this value's own lines, colour, style and thickness;
    /// the other fields (position, offset, skip-ink, vertical sides) apply
    /// to every layer.
    pub layers: Option<std::sync::Arc<[TextDecoration]>>,
    /// How far below the text's baseline this layer's decorating box has
    /// its baseline (css-text-decor-3 §2.1: a box outside a `vertical-align`
    /// shift keeps its lines on its own baseline).
    pub baseline_offset: f32,
    /// css-text-decor-4 `text-decoration-inset`: how far this layer's lines
    /// are cut back (positive) or extended (negative) at the left and right
    /// ends of the run's measured text, in CSS px. The builder resolves the
    /// decorating box's insets onto each of its runs (`resolve_decoration_insets`).
    pub inset_trim: (f32, f32),
    /// fill-stroke-3 §5 `text-decoration-stroke`: the colour and width (CSS
    /// px) this layer's lines are outlined with, and whether `paint-order`
    /// draws the outline below the fill (default: over it).
    pub stroke: Option<(Color, f32, bool)>,
}

impl TextDecoration {
    /// Whether the run draws any decoration line.
    pub fn has_lines(&self) -> bool {
        self.layers.as_deref().map_or_else(|| self.own_lines(),
            |layers| layers.iter().any(Self::own_lines))
    }

    fn own_lines(&self) -> bool {
        self.underline || self.overline || self.strikethrough || self.spelling_error || self.grammar_error
    }

    /// The decorations painted, outermost decorating box first.
    pub(crate) fn painted_layers(&self) -> &[TextDecoration] {
        self.layers.as_deref().unwrap_or(std::slice::from_ref(self))
    }

    /// Whether some layer draws an underline or overline (the lines
    /// `text-decoration-skip-ink` interrupts).
    pub(crate) fn has_skippable_lines(&self) -> bool {
        self.painted_layers().iter().any(|layer| layer.underline || layer.overline)
    }

    /// The paint style code of a `text-decoration-style`.
    pub(crate) fn style_code(style: crate::types::TextDecorationStyle) -> u8 {
        use crate::types::TextDecorationStyle;
        match style {
            TextDecorationStyle::Double => 1,
            TextDecorationStyle::Dotted => 2,
            TextDecorationStyle::Dashed => 3,
            TextDecorationStyle::Wavy => 4,
            _ => 0,
        }
    }

    /// Splits this decoration into one layer per decorating box when `style`
    /// carries several (`RareStyle::decoration_origins`). `resolve` turns an
    /// origin's thickness into pixels (0 for `auto`).
    pub(crate) fn with_origins(mut self, style: &crate::types::ComputedStyle, font_px: f32, line_h: f32,
        resolve: impl Fn(&crate::types::CssLength) -> f32) -> Self {
        let Some(origins) = style.rare().decoration_origins.as_deref() else { return self };
        let base = self.clone();
        // How far the run's own `vertical-align` raised its baseline
        // (`inline_layout::shifted_inline_metrics`).
        let shift = crate::layout::inline_layout::vertical_align_shift(&style.box_.vertical_align, font_px, line_h);
        let raise = if style.box_.vertical_align == crate::types::VerticalAlign::Sub { -shift } else { shift };
        self.layers = Some(origins.iter().map(|origin| {
            let thickness = resolve(&origin.thickness);
            TextDecoration {
                underline: origin.lines.underline,
                overline: origin.lines.overline,
                strikethrough: origin.lines.strikethrough,
                spelling_error: origin.lines.spelling_error,
                grammar_error: origin.lines.grammar_error,
                color: origin.color,
                style: Self::style_code(origin.style),
                thickness: if thickness > 0.0 { thickness } else { (font_px / 12.0).max(1.0) },
                thickness_source: if !origin.from_font { DecorationThicknessSource::Length }
                    else if origin.thickness.is_auto() { DecorationThicknessSource::FirstAvailableFont }
                    else { DecorationThicknessSource::OwnerFont },
                layers: None,
                baseline_offset: if origin.outside_shift { raise } else { 0.0 },
                underline_offset: (!origin.underline_offset.is_auto()).then(|| resolve(&origin.underline_offset)),
                stroke: origin.stroke,
                ..base.clone()
            }
        }).collect());
        self
    }

    pub(crate) fn thickness_source(style: &crate::types::ComputedStyle) -> DecorationThicknessSource {
        if !style.rare().text_decoration_from_font { DecorationThicknessSource::Length }
        else if style.box_.text_decoration_thickness.is_auto() { DecorationThicknessSource::FirstAvailableFont }
        else { DecorationThicknessSource::OwnerFont }
    }
    /// The `(vertical_typographic, underline_over)` pair for a run painted on a
    /// line turned for vertical flow. `sideways-*` writing modes and
    /// `text-orientation: sideways` use horizontal typographic mode, where
    /// `left`/`right` have no effect (Chrome 154 agrees).
    pub(crate) fn vertical_sides(style: &crate::types::ComputedStyle, turned_line: bool, text: &str) -> (bool, bool) {
        use crate::types::{CjkLocale, TextOrientation, TextUnderlinePosition, WritingMode};
        let vertical = turned_line
            && matches!(style.text.writing_mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
            && style.text.text_orientation != TextOrientation::Sideways;
        // css-text-decor-4 §2.3: `auto` follows the content language in a
        // vertical typographic mode: Japanese underlines on the right (JIS
        // X 4051; Chrome 156 and Firefox; WPT `text-underline-position-
        // vertical-ja`), so do Korean and Mongolian (WPT
        // `text-underline-position-auto-001`: `zh` left, `ja`/`ko`/`mn`
        // right); other languages on the left. Mongolian has no locale here,
        // so its script decides.
        let right = matches!(style.text.text_underline_position, TextUnderlinePosition::Right
            | TextUnderlinePosition::UnderRight | TextUnderlinePosition::FromFontRight)
            || style.text.text_underline_position == TextUnderlinePosition::Auto
                && (matches!(style.font.content_locale, CjkLocale::Japanese | CjkLocale::Korean)
                    || text.chars().any(|ch| matches!(ch, '\u{1800}'..='\u{18af}' | '\u{11660}'..='\u{1167f}')));
        (vertical, vertical && right)
    }
    pub(crate) fn resolve_underline_offset(
        value: &crate::types::CssLength,
        font_px: f32,
        context: crate::types::TransformCtx,
    ) -> Option<f32> {
        // Container units name the painted box's query container, not the
        // viewport (css-conditional-5 §container-lengths).
        Self::resolve_underline_offset_query(value, font_px, context,
            crate::renderer::display_list_builder::paint_query_sizes())
    }
    /// `resolve_underline_offset` against the given query container sizes
    /// (a highlight pseudo-element's are its originating element's own, WPT
    /// `container-units-selection-pseudo`).
    pub(crate) fn resolve_underline_offset_query(
        value: &crate::types::CssLength,
        font_px: f32,
        context: crate::types::TransformCtx,
        query: crate::types::length::QueryContainerSizes,
    ) -> Option<f32> {
        (!value.is_auto()).then(|| value.resolve_query_vp(font_px, font_px, context.root_font_px,
            context.viewport_w, context.viewport_h, query))
    }
}

/// Reference to image data — avoids cloning large pixel buffers.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageRef {
    /// Inline RGBA data (for small images or when we need ownership).
    Owned(Vec<u8>, u32, u32), // (rgba_data, width, height)
    /// Shared reference via Arc (for large images).
    Shared(std::sync::Arc<Vec<u8>>, u32, u32),
    /// A view transition snapshot samples its rotated image boundary with coverage.
    ViewTransitionSnapshot(std::sync::Arc<Vec<u8>>, u32, u32),
    /// Sampling policy is retained with the payload across tiles and paint fragments.
    Sampling { image: Box<ImageRef>, rendering: crate::types::ImageRendering },
}

/// `PaintCmd::PushBlendMode` code for Porter-Duff `plus` (the layer is
/// added to what is below it), which `cross-fade()` composites its inputs
/// with. Codes 0..=15 are the CSS `<blend-mode>` keywords in spec order.
pub const BLEND_MODE_PLUS: u8 = 16;

impl ImageRef {
    pub fn parts(&self) -> (&[u8], u32, u32) {
        match self {
            Self::Owned(bytes, width, height) => (bytes, *width, *height),
            Self::Shared(bytes, width, height) | Self::ViewTransitionSnapshot(bytes, width, height) =>
                (bytes, *width, *height),
            Self::Sampling { image, .. } => image.parts(),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        let (_, width, height) = self.parts();
        (width, height)
    }

    pub(crate) fn shared_parts(&self) -> Option<(&std::sync::Arc<Vec<u8>>, u32, u32)> {
        match self {
            Self::Shared(bytes, width, height) | Self::ViewTransitionSnapshot(bytes, width, height) =>
                Some((bytes, *width, *height)),
            Self::Owned(..) => None,
            Self::Sampling { image, .. } => image.shared_parts(),
        }
    }

    pub(crate) fn shared_parts_mut(&mut self) -> Option<(&mut std::sync::Arc<Vec<u8>>, &mut u32, &mut u32)> {
        match self {
            Self::Shared(bytes, width, height) | Self::ViewTransitionSnapshot(bytes, width, height) =>
                Some((bytes, width, height)),
            Self::Owned(..) => None,
            Self::Sampling { image, .. } => image.shared_parts_mut(),
        }
    }

    pub fn rendering(&self) -> crate::types::ImageRendering {
        match self {
            Self::Sampling { rendering, .. } => *rendering,
            _ => crate::types::ImageRendering::Auto,
        }
    }

    pub fn with_rendering(self, rendering: crate::types::ImageRendering) -> Self {
        let image = match self {
            Self::Sampling { image, .. } => *image,
            image => image,
        };
        if rendering == crate::types::ImageRendering::Auto { image }
        else { Self::Sampling { image: Box::new(image), rendering } }
    }
}

/// A display list — ordered sequence of paint commands.
#[derive(Clone, Debug, Default)]
pub struct DisplayList {
    pub commands: Vec<PaintCmd>,
    /// True when `commands` contains a `position: sticky` element whose
    /// recorded position depends on the current scroll offset.
    pub has_scroll_dependent_sticky: bool,
    /// Legacy viewport overlay commands. CSS fixed boxes now remain in
    /// `commands` at their stacking position, between Begin/EndFixedPosition.
    /// The replay switch keeps them anchored while the document scrolls.
    pub fixed_commands: Vec<PaintCmd>,
    /// Viewport-scrolled sticky subtrees whose scroll dependence is a single
    /// translation; a scroll replaces that translation instead of re-recording.
    pub sticky_patches: Vec<StickyPatch>,
}

/// A viewport-scrolled sticky subtree recorded at zero displacement, wrapped in
/// a `PushTransform { node_id: 0 }` at `command` whose translation is the
/// displacement at the current scroll. Commands in `command..end` are in that
/// box-relative frame; add `sticky_offset_at` to reach document coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct StickyPatch {
    pub command: usize,
    pub end: Option<usize>,
    pub node_id: u32,
    /// Sticky displacement when the subtree was recorded.
    pub recorded: (f32, f32),
    /// Inputs of the recording-time sticky position, reused for a new scroll.
    pub paint_offset: (f32, f32),
    pub containing_block: Option<Rect>,
    pub root_font_px: f32,
    pub viewport: (f32, f32),
}

impl DisplayList {
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            has_scroll_dependent_sticky: false,
            fixed_commands: Vec::new(),
            sticky_patches: Vec::new(),
        }
    }

    pub fn push(&mut self, cmd: PaintCmd) {
        self.commands.push(cmd);
    }

    /// `rect` of command `index` in document coordinates.
    #[cfg(test)]
    pub(crate) fn document_rect(&self, index: usize, rect: Rect) -> Rect {
        let (x, y) = self.sticky_offset_at(index).unwrap_or((0.0, 0.0));
        Rect::new(rect.x + x, rect.y + y, rect.w, rect.h)
    }

    /// The document offset of the box-relative frame that `index` is recorded
    /// in, when it lies inside a sticky patch.
    pub fn sticky_offset_at(&self, index: usize) -> Option<(f32, f32)> {
        let patch = self.sticky_patches.iter()
            .find(|patch| patch.command < index && patch.end.is_none_or(|end| index < end))?;
        match self.commands.get(patch.command)? {
            PaintCmd::PushTransform { transform, .. } => Some((transform[4], transform[5])),
            _ => None,
        }
    }

    pub fn clear(&mut self) {
        self.commands.clear();
        self.has_scroll_dependent_sticky = false;
        self.sticky_patches.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn memory_estimate(&self) -> DisplayListMemoryEstimate {
        let commands = self.commands.len() + self.fixed_commands.len();
        let mut estimate = DisplayListMemoryEstimate {
            commands,
            inline_command_bytes: commands.saturating_mul(std::mem::size_of::<PaintCmd>()),
            ..Default::default()
        };
        let mut seen_shared_images = std::collections::HashSet::<usize>::new();
        for cmd in self.commands.iter().chain(self.fixed_commands.iter()) {
            estimate.add_command(cmd, &mut seen_shared_images);
        }
        estimate
    }

    /// Hit test: find the deepest node_id at a point by walking the display
    /// list in reverse (last painted = topmost visual).
    pub fn hit_test(&self, x: f32, y: f32) -> Option<u32> {
        let _clip_stack: Vec<Rect> = Vec::new();
        let mut stacking_ids: Vec<u32> = Vec::new();

        // Walk forward to build clip context, then check each rect
        for cmd in self.commands.iter().rev() {
            match cmd {
                PaintCmd::EndStackingContext => {
                    // Entering a stacking context (reverse order)
                }
                PaintCmd::BeginStackingContext { node_id, .. } => {
                    stacking_ids.push(*node_id);
                }
                PaintCmd::FillRect { rect, .. } | PaintCmd::BackgroundColor { rect, .. } => {
                    if rect.contains(x, y) {
                        // Return the most recent stacking context node_id
                        if let Some(&id) = stacking_ids.last() {
                            if id != 0 {
                                return Some(id);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DisplayListMemoryEstimate {
    pub commands: usize,
    pub inline_command_bytes: usize,
    pub heap_bytes: usize,
    pub text_bytes: usize,
    pub image_bytes: usize,
    pub vector_bytes: usize,
}

impl DisplayListMemoryEstimate {
    pub(super) fn for_commands(commands: &[PaintCmd]) -> Self {
        let mut estimate = Self {
            commands: commands.len(),
            inline_command_bytes: commands.len().saturating_mul(std::mem::size_of::<PaintCmd>()),
            ..Default::default()
        };
        let mut seen = std::collections::HashSet::new();
        for command in commands {
            estimate.add_command(command, &mut seen);
        }
        estimate
    }

    pub fn total_bytes(self) -> usize {
        self.inline_command_bytes.saturating_add(self.heap_bytes)
    }

    fn add_command(
        &mut self,
        cmd: &PaintCmd,
        seen_shared_images: &mut std::collections::HashSet<usize>,
    ) {
        match cmd {
            PaintCmd::PushGlyphPaint { paint } => self.add_glyph_paint(paint, seen_shared_images),
            PaintCmd::Text {
                text, font_family, ..
            }
            | PaintCmd::TextShadow {
                text, font_family, ..
            } => {
                self.add_string(text);
                self.add_string(font_family);
            }
            PaintCmd::Image { data, .. }
            | PaintCmd::PushMask { data, .. }
            | PaintCmd::BackgroundImage { data, .. } => self.add_image(data, seen_shared_images),
            PaintCmd::BorderImage { data, .. } => match data {
                BorderImageSource::Raster(image) => self.add_image(image, seen_shared_images),
                BorderImageSource::Gradient(gradient) => {
                    self.heap_bytes = self.heap_bytes.saturating_add(std::mem::size_of::<GradientPaint>());
                    self.add_vec_bytes(gradient.stops.capacity()
                        .saturating_mul(std::mem::size_of::<(Color, f32)>()));
                }
            },
            PaintCmd::PushMaskGroup { layers } => {
                self.add_vec_bytes(
                    layers
                        .capacity()
                        .saturating_mul(std::mem::size_of::<MaskPaintLayer>()),
                );
                for layer in layers {
                    if let Some(data) = &layer.data {
                        self.add_image(data, seen_shared_images);
                    }
                    if let Some(gradient) = &layer.gradient {
                        self.heap_bytes = self
                            .heap_bytes
                            .saturating_add(std::mem::size_of::<GradientPaint>());
                        self.add_vec_bytes(
                            gradient
                                .stops
                                .capacity()
                                .saturating_mul(std::mem::size_of::<(Color, f32)>()),
                        );
                    }
                }
            }
            PaintCmd::ListMarker {
                text,
                image,
                font_family,
                ..
            } => {
                self.add_string(text);
                self.add_string(font_family);
                if let Some(image) = image {
                    self.add_image(image, seen_shared_images);
                }
            }
            PaintCmd::PushClipPath { points, .. } => {
                self.add_vec_bytes(
                    points
                        .capacity()
                        .saturating_mul(std::mem::size_of::<(f32, f32)>()),
                );
            }
            PaintCmd::PushClipSvgPath { path, .. } => {
                self.add_vec_bytes(
                    path.verbs().len()
                        + path.points().len() * std::mem::size_of::<tiny_skia::Point>(),
                );
            }
            PaintCmd::PushFilter { filters } | PaintCmd::BackdropFilter { filters, .. } => {
                self.add_vec_bytes(filters.capacity().saturating_mul(std::mem::size_of::<(
                    u8,
                    f32,
                    f32,
                    f32,
                    crate::types::Color,
                )>()));
            }
            PaintCmd::Gradient { stops, .. } | PaintCmd::PushTextGradient { stops, .. } => {
                self.add_vec_bytes(
                    stops
                        .capacity()
                        .saturating_mul(std::mem::size_of::<(Color, f32)>()),
                );
            }
            PaintCmd::FormElement {
                tag,
                input_type,
                attributes,
                font_family,
                value_typography,
                placeholder_typography,
                file_button_typography,
                file_button_font_family,
                value,
                placeholder,
                options,
                selected_all,
                ..
            } => {
                self.add_string(tag);
                self.add_string(input_type);
                self.add_string(font_family);
                if let Some(typography) = value_typography {
                    self.heap_bytes = self
                        .heap_bytes
                        .saturating_add(std::mem::size_of::<PlaceholderTypography>());
                    self.add_control_typography(typography, seen_shared_images);
                }
                if let Some(typography) = placeholder_typography {
                    self.add_control_typography(typography, seen_shared_images);
                }
                if let Some(typography) = file_button_typography {
                    self.heap_bytes = self.heap_bytes
                        .saturating_add(std::mem::size_of::<PlaceholderTypography>());
                    self.add_control_typography(typography, seen_shared_images);
                }
                self.add_string(file_button_font_family);
                self.add_string(value);
                self.add_string(placeholder);
                self.add_vec_bytes(
                    attributes
                        .capacity()
                        .saturating_mul(std::mem::size_of::<(String, String)>()),
                );
                for (name, value) in attributes {
                    self.add_string(name);
                    self.add_string(value);
                }
                self.add_vec_bytes(
                    options
                        .capacity()
                        .saturating_mul(std::mem::size_of::<String>()),
                );
                for option in options {
                    self.add_string(option);
                }
                self.add_vec_bytes(
                    selected_all
                        .capacity()
                        .saturating_mul(std::mem::size_of::<bool>()),
                );
            }
            _ => {}
        }
    }

    fn add_control_typography(
        &mut self,
        typography: &PlaceholderTypography,
        seen_shared_images: &mut std::collections::HashSet<usize>,
    ) {
        self.add_string(&typography.font_family);
        if let Some(paint) = &typography.glyph_paint {
            self.add_glyph_paint(paint, seen_shared_images);
        }
        if let Some(layout) = typography.layout.as_deref() {
            self.add_vec_bytes(std::mem::size_of::<TextareaLayout>());
            if let Some(commands) = layout.vertical_ink.as_deref()
                && seen_shared_images.insert(commands.as_ptr() as usize)
            {
                self.add_vec_bytes(std::mem::size_of_val(commands));
                for command in commands {
                    self.add_command(command, seen_shared_images);
                }
            }
        }
    }

    fn add_string(&mut self, value: &String) {
        self.text_bytes = self.text_bytes.saturating_add(value.capacity());
        self.heap_bytes = self.heap_bytes.saturating_add(value.capacity());
    }

    fn add_vec_bytes(&mut self, bytes: usize) {
        self.vector_bytes = self.vector_bytes.saturating_add(bytes);
        self.heap_bytes = self.heap_bytes.saturating_add(bytes);
    }

    fn add_glyph_paint(&mut self, paint: &std::sync::Arc<GlyphPaint>,
        seen: &mut std::collections::HashSet<usize>) {
        if !seen.insert(std::sync::Arc::as_ptr(paint) as usize) { return; }
        self.heap_bytes = self.heap_bytes.saturating_add(std::mem::size_of::<GlyphPaint>());
        if let Some(visibility) = &paint.text_visibility
            && seen.insert(std::sync::Arc::as_ptr(visibility) as usize) {
            self.add_vec_bytes(std::mem::size_of::<TextVisibility>()
                .saturating_add(std::mem::size_of_val(visibility.ranges.as_ref())));
        }
        if let Some(layers) = &paint.strokes {
            if !seen.insert(layers.as_ptr() as usize) { return; }
            self.add_vec_bytes(std::mem::size_of_val(layers.as_ref()));
            for layer in layers.iter() {
                if seen.insert(std::sync::Arc::as_ptr(&layer.geometry) as usize) {
                    self.heap_bytes = self.heap_bytes.saturating_add(std::mem::size_of::<tiny_skia::Stroke>());
                }
                if let Some(dash) = &layer.dash {
                    if seen.insert(std::sync::Arc::as_ptr(dash) as usize) {
                        self.add_vec_bytes(std::mem::size_of::<GlyphDash>()
                            .saturating_add(dash.interval_bytes));
                    }
                }
            }
        }
    }

    fn add_image(
        &mut self,
        image: &ImageRef,
        seen_shared_images: &mut std::collections::HashSet<usize>,
    ) {
        let bytes = match image {
            ImageRef::Sampling { image, .. } => {
                self.add_vec_bytes(std::mem::size_of::<ImageRef>());
                self.add_image(image, seen_shared_images);
                return;
            }
            ImageRef::Owned(data, _, _) => data.capacity(),
            ImageRef::Shared(data, _, _) | ImageRef::ViewTransitionSnapshot(data, _, _) => {
                let ptr = std::sync::Arc::as_ptr(data) as usize;
                if !seen_shared_images.insert(ptr) {
                    return;
                }
                data.capacity()
            }
        };
        self.image_bytes = self.image_bytes.saturating_add(bytes);
        self.heap_bytes = self.heap_bytes.saturating_add(bytes);
    }
}

/// A cached stacking context — contains a display list and dirty flag.
#[derive(Clone, Debug)]
pub struct StackingContextCache {
    pub node_id: u32,
    pub z_index: i32,
    pub list: DisplayList,
    pub dirty: bool,
}

impl StackingContextCache {
    pub fn new(node_id: u32, z_index: i32) -> Self {
        Self {
            node_id,
            z_index,
            list: DisplayList::new(),
            dirty: true,
        }
    }
}
