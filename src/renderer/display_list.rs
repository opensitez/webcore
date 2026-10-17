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

#[cfg(test)]
#[path = "../tests/test_font_synthesis_transport.rs"]
mod font_synthesis_transport_tests;

#[cfg(test)]
#[path = "../tests/test_control_text_paint_transport.rs"]
mod control_text_paint_transport_tests;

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
    pub layout: Option<ControlTextLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlTextLayout {
    pub width: f32,
    pub wrap: cosmic_text::Wrap,
    pub align: cosmic_text::Align,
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

    /// Push a blend mode layer — subsequent content is composited with this mode.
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
}

impl TextDecoration {
    pub(crate) fn thickness_source(style: &crate::types::ComputedStyle) -> DecorationThicknessSource {
        if !style.rare().text_decoration_from_font { DecorationThicknessSource::Length }
        else if style.text_decoration_thickness.is_auto() { DecorationThicknessSource::FirstAvailableFont }
        else { DecorationThicknessSource::OwnerFont }
    }
    pub(crate) fn resolve_underline_offset(
        value: &crate::types::CssLength,
        font_px: f32,
        context: crate::types::TransformCtx,
    ) -> Option<f32> {
        (!value.is_auto()).then(|| value.resolve_vp(font_px, font_px, context.root_font_px,
            context.viewport_w, context.viewport_h))
    }
}

/// Reference to image data — avoids cloning large pixel buffers.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageRef {
    /// Inline RGBA data (for small images or when we need ownership).
    Owned(Vec<u8>, u32, u32), // (rgba_data, width, height)
    /// Shared reference via Arc (for large images).
    Shared(std::sync::Arc<Vec<u8>>, u32, u32),
    /// Sampling policy is retained with the payload across tiles and paint fragments.
    Sampling { image: Box<ImageRef>, rendering: crate::types::ImageRendering },
}

impl ImageRef {
    pub fn parts(&self) -> (&[u8], u32, u32) {
        match self {
            Self::Owned(bytes, width, height) => (bytes, *width, *height),
            Self::Shared(bytes, width, height) => (bytes, *width, *height),
            Self::Sampling { image, .. } => image.parts(),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        let (_, width, height) = self.parts();
        (width, height)
    }

    pub(crate) fn shared_parts(&self) -> Option<(&std::sync::Arc<Vec<u8>>, u32, u32)> {
        match self {
            Self::Shared(bytes, width, height) => Some((bytes, *width, *height)),
            Self::Owned(..) => None,
            Self::Sampling { image, .. } => image.shared_parts(),
        }
    }

    pub(crate) fn shared_parts_mut(&mut self) -> Option<(&mut std::sync::Arc<Vec<u8>>, &mut u32, &mut u32)> {
        match self {
            Self::Shared(bytes, width, height) => Some((bytes, width, height)),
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
}

impl DisplayList {
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            has_scroll_dependent_sticky: false,
            fixed_commands: Vec::new(),
        }
    }

    pub fn push(&mut self, cmd: PaintCmd) {
        self.commands.push(cmd);
    }

    pub fn clear(&mut self) {
        self.commands.clear();
        self.has_scroll_dependent_sticky = false;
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
                    self.add_string(&typography.font_family);
                    if let Some(paint) = &typography.glyph_paint { self.add_glyph_paint(paint, seen_shared_images); }
                }
                if let Some(typography) = placeholder_typography {
                    self.add_string(&typography.font_family);
                    if let Some(paint) = &typography.glyph_paint { self.add_glyph_paint(paint, seen_shared_images); }
                }
                if let Some(typography) = file_button_typography {
                    self.heap_bytes = self.heap_bytes
                        .saturating_add(std::mem::size_of::<PlaceholderTypography>());
                    self.add_string(&typography.font_family);
                    if let Some(paint) = &typography.glyph_paint { self.add_glyph_paint(paint, seen_shared_images); }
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
            ImageRef::Shared(data, _, _) => {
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
