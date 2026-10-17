//! `ComputedStyle` — the resolved property set for one element.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[cfg(test)]
#[path = "../tests/test_font_synthesis.rs"]
mod font_synthesis_tests;

#[derive(Clone, Debug, PartialEq)]
pub enum GeneratedContentPart {
    Text(String),
    Image(String),
    CounterImage(String),
    Quote { open: bool, emit: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SvgFilterColorInterpolation {
    Auto,
    Srgb,
    #[default]
    LinearRgb,
}

impl SvgFilterColorInterpolation {
    pub fn parse(value: &str) -> Option<Self> {
        if crate::css::syntax::keyword_eq(value, "auto") { Some(Self::Auto) }
        else if crate::css::syntax::keyword_eq(value, "sRGB") { Some(Self::Srgb) }
        else if crate::css::syntax::keyword_eq(value, "linearRGB") { Some(Self::LinearRgb) }
        else { None }
    }

    pub fn as_css(self) -> &'static str {
        match self { Self::Auto => "auto", Self::Srgb => "srgb", Self::LinearRgb => "linearrgb" }
    }
}

// ─── Computed Style ───────────────────────────────────────────────────────────

pub(crate) struct OutlineGeometry {
    pub rect: Rect,
    pub width: f32,
    pub offset: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CounterReset {
    pub name: String,
    pub value: Option<i32>,
    pub reversed: bool,
    /// HTML's default reversed-list start counts owned items, not CSS counter operations.
    pub html_list_start: bool,
}

impl CounterReset {
    pub fn normal(name: impl Into<String>, value: i32) -> Self {
        Self {
            name: name.into(),
            value: Some(value),
            reversed: false,
            html_list_start: false,
        }
    }
}

/// The rarely-set half of a computed style, kept behind a `Box`.
///
/// Every field is `Vec` or `String`, so the empty value is `const` — which is
/// what lets `ComputedStyle::rare()` hand out a shared static instead of
/// allocating for the 99.3% of elements that set none of them.
pub const CURRENT_COLOR_BORDER_TOP: u16 = 1 << 0;
pub const CURRENT_COLOR_BORDER_RIGHT: u16 = 1 << 1;
pub const CURRENT_COLOR_BORDER_BOTTOM: u16 = 1 << 2;
pub const CURRENT_COLOR_BORDER_LEFT: u16 = 1 << 3;
pub const CURRENT_COLOR_OUTLINE: u16 = 1 << 4;
pub const CURRENT_COLOR_BACKGROUND: u16 = 1 << 5;
pub const CURRENT_COLOR_TEXT_DECOR: u16 = 1 << 6;
pub const CURRENT_COLOR_CARET: u16 = 1 << 7;
pub const CURRENT_COLOR_SVG_FILL: u16 = 1 << 8;
pub const CURRENT_COLOR_SVG_STROKE: u16 = 1 << 9;
pub const CURRENT_COLOR_SVG_FLOOD: u16 = 1 << 10;
pub const SPECIFIED_SVG_FILL: u16 = 1 << 0;
pub const SPECIFIED_SVG_STROKE: u16 = 1 << 1;
pub const SPECIFIED_SVG_STROKE_WIDTH: u16 = 1 << 2;
pub const SPECIFIED_SVG_FLOOD_COLOR: u16 = 1 << 3;
pub const SPECIFIED_SVG_FLOOD_OPACITY: u16 = 1 << 4;
pub const SPECIFIED_SVG_DASHARRAY: u16 = 1 << 5;
pub const SPECIFIED_SVG_DASHOFFSET: u16 = 1 << 6;

#[derive(Clone, Debug, PartialEq)]
pub struct RareStyle {
    /// Conservative authored viewport dependencies of eagerly computed values.
    /// Bit 0 is width, bit 1 height; the computed values themselves stay numeric.
    pub(crate) viewport_style_axes: u8,
    pub(crate) calculated_order: Option<Arc<CalcNode>>,
    pub(crate) calculated_z_index: Option<Arc<CalcNode>>,
    pub(crate) calculated_opacity: Option<(Arc<CalcNode>, bool)>,
    pub slider_orientation: SliderOrientation,
    pub image_rendering: ImageRendering,
    pub box_decoration_break: BoxDecorationBreak,
    pub svg_mask_type: SvgMaskType,
    /// CSS ratios retain both computed components, including degenerate ratios.
    pub aspect_ratio_components: Option<(f32, f32)>,
    /// Remaining entries after the common first implicit track size.
    pub grid_auto_columns_tail: Vec<GridTrackSize>,
    pub grid_auto_rows_tail: Vec<GridTrackSize>,
    /// Specified alignment components lost by the compact layout enums.
    pub(crate) box_alignment: Option<Box<[Option<crate::css::box_alignment::AlignmentValue>; 6]>>,
    /// None retains the UA's native-control accent (`auto`).
    pub accent_color: Option<Color>,
    /// Keep inherited currentColor symbolic; accent_color is its resolved paint value.
    pub accent_current_color: bool,
    /// Parsed stacking-only will-change hints; kept out of the common style.
    pub will_change_stacking: bool,
    /// Filter hints establish positioned containing blocks before the effect exists.
    pub will_change_filter_containing_block: bool,
    pub tab_size: TabSize,
    /// None is the inherited `text-align-last: auto` initial value.
    pub text_align_last: Option<TextAlign>,
    pub text_stroke_width: CssLength,
    /// None preserves currentColor through inheritance until text paint.
    pub text_stroke_color: Option<Color>,
    pub text_fill_color: Option<Color>,
    /// Typed unprefixed paint. Separate from compatibility text and legacy SVG.
    pub(crate) fill_stroke: Option<Arc<crate::css::fill_stroke::ComputedPaint>>,
    pub(crate) table_spacing_owner: Option<Arc<crate::css::table_spacing::TableSpacingOwner>>,
    /// Effective source ownership: fill color/image, then stroke color/image.
    /// Unlike local inheritance bits, explicit inherited defaults remain set.
    pub(crate) fill_stroke_provenance: u8,
    pub paint_order: Option<PaintOrder>,
    pub text_decoration_from_font: bool,
    /// Preserve symbolic currentColor after its paint colour is finalized.
    pub text_decoration_current_color: bool,
    pub clip_path_data: Option<(Arc<tiny_skia::Path>, tiny_skia::FillRule)>,
    pub clip_path_inset_round: Option<([CssLength; 4], [CssLength; 4])>,
    /// Which colour properties were declared as `currentColor`, as a bitmask
    /// over `CURRENT_COLOR_*`.
    ///
    /// ⛔ RECORDED, NOT RESOLVED, at declaration time. `currentColor` computes
    /// to the element's own `color` (css-color-4 §6.2), and `color` may be
    /// declared *after* the property that references it — so resolving it as
    /// the declaration is applied reads a stale value. The cascade resolves the
    /// mask once, at the end, in `finalize_current_color`.
    pub current_color_props: u16,
    /// Which SVG paint properties were specified on this element by the
    /// cascade, not merely inherited from an ancestor. The native SVG bridge
    /// needs this to avoid overwriting presentation attributes with inherited
    /// DOM computed paint.
    pub specified_svg_paint_props: u16,
    /// SVG paint-server references cannot be represented by `svg_fill`'s color.
    pub svg_fill_paint: Option<String>,
    pub svg_stroke_paint: Option<String>,
    pub svg_stroke_width: Option<CssLength>,
    pub svg_stroke_dasharray: Option<Arc<[CssLength]>>,
    pub svg_stroke_dashoffset: Option<CssLength>,
    pub svg_flood_color: Color,
    pub svg_flood_opacity: f32,
    pub svg_filter_color_interpolation: SvgFilterColorInterpolation,
    pub grid_template_columns: Vec<GridTrackSize>,
    pub grid_template_rows: Vec<GridTrackSize>,
    pub grid_template_areas: Vec<Vec<String>>,
    pub auto_repeat_columns: Vec<GridTrackSize>,
    pub auto_fit_columns: bool,
    pub gradient_stops: Vec<GradientStop>,
    pub gradient_interpolation: Option<crate::css::color_interpolation::ColorInterpolationMethod>,
    pub animations: Vec<ParsedAnimation>,
    pub animation_longhands: Option<Box<AnimationLonghands>>,
    pub transitions: Vec<ParsedTransition>,
    pub transition_longhands: Option<Box<TransitionLonghands>>,
    pub font_variation_settings: Vec<(String, f32)>,
    pub font_feature_settings: Vec<(String, u32)>,
    pub compiled_font_feature_settings: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
    pub(crate) compiled_variant_features: Option<std::sync::Arc<crate::fonts::CompiledVariantFeatures>>,
    /// Specified quote system, independently of its used language binding.
    pub quotes: CssQuotes,
    pub content: String,
    pub content_value: Option<std::sync::Arc<CssContentValue>>,
    /// Parsed counter and quote operations retained for document-order updates.
    pub content_template: Vec<GeneratedContentPart>,
    /// Resolved mixed counter content, retained only when image symbols occur.
    pub resolved_counter_parts: Vec<GeneratedContentPart>,
    /// Canonical authored containment keywords; empty is the initial `none`.
    pub contain: String,
    pub contain_intrinsic_width_auto: bool,
    pub contain_intrinsic_height_auto: bool,
    pub filter: String,
    pub backdrop_filter: String,
    pub box_shadow_values: Option<Arc<[crate::css::ShadowValue]>>,
    pub text_shadow_values: Option<Arc<[crate::css::ShadowValue]>>,
    pub mask_image_url: String,
    pub mask_image_set_source: Option<String>,
    pub mask_gradient: Option<Arc<MaskGradient>>,
    pub border_image_gradient: Option<Arc<GradientImage>>,
    pub additional_mask_images: Vec<MaskImageSource>,
    pub mask_mode: String,
    pub mask_repeat: String,
    pub mask_position: String,
    pub mask_size: String,
    pub mask_clip: String,
    pub mask_origin: String,
    pub mask_composite: String,
    /// Authored first-layer image-set(), retained for DPR-aware resource selection.
    pub background_image_set_source: Option<String>,
    /// Flow-relative box properties as DECLARED, resolved to physical sides
    /// only once the cascade has finished — see `finalize_logical`.
    ///
    /// ⛔ Not mapped when applied. The mapping depends on the element's
    /// COMPUTED `direction` and `writing-mode` (css-logical-1 §4,
    /// css-writing-modes-4 §6.4), so mapping at declaration time makes the
    /// result depend on where in the block `direction` happened to be written
    /// — `{ inset-inline-start: 10px; direction: rtl }` and the same two
    /// declarations in the other order disagreed. Same class as
    /// `current_color_props`.
    pub logical_declarations: Vec<LogicalDeclaration>,
    /// `transform-origin`, as offsets from the reference box's top-left corner
    /// — a percentage is a fraction of the box, a length is absolute.
    ///
    /// Kept in rare storage so ordinary elements do not pay for three lengths.
    /// `None` represents the initial `50% 50% 0`.
    pub transform_origin: Option<Arc<TransformOrigin>>,
    /// Parsed perspective origin; absent means the initial centered position.
    pub perspective_origin: Option<Arc<[CssLength; 2]>>,
    /// Additional background layers (2nd, 3rd, etc.) for multi-layer backgrounds.
    pub additional_background_layers: Vec<BackgroundLayer>,
    /// Image-list length, independent of slots created by other background lists.
    pub background_image_count: usize,
    /// Authored list lengths for size, position-x/y, repeat, clip, origin,
    /// attachment, and blend mode. Needed when an image list grows later.
    pub background_list_lengths: [u16; 8],
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: CssLength,
    pub y: CssLength,
    pub z: CssLength,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaskImageSource {
    pub url: String,
    pub image_set_source: Option<String>,
    pub gradient: Option<Arc<MaskGradient>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GradientImage {
    pub source: String,
    pub image: BackgroundLayer,
}

pub type MaskGradient = GradientImage;

impl MaskImageSource {
    pub(crate) fn url_for_dpr(&self, dpr: f32) -> String {
        self.image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.url.clone())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundLayer {
    pub image_url: String,
    pub image_set_source: Option<String>,
    pub gradient_type: GradientType,
    pub gradient_angle: f32,
    pub gradient_direction: GradientDirection,
    pub gradient_radial_shape: GradientRadialShape,
    pub gradient_radial_size: GradientRadialSize,
    pub gradient_radial_radius_x: CssLength,
    pub gradient_radial_radius_y: CssLength,
    pub gradient_radial_position_x: CssLength,
    pub gradient_radial_position_y: CssLength,
    pub gradient_stops: Vec<GradientStop>,
    pub gradient_interpolation: Option<crate::css::color_interpolation::ColorInterpolationMethod>,
    pub position_x: CssLength,
    pub position_y: CssLength,
    pub size: BackgroundSize,
    pub size_w: CssLength,
    pub size_h: CssLength,
    pub repeat: BackgroundRepeat,
    pub attachment: BackgroundAttachment,
    pub origin: BackgroundClip,
    pub clip: BackgroundClip,
    pub blend_mode: String,
}

impl BackgroundLayer {
    pub(crate) fn image_url_for_dpr(&self, dpr: f32) -> String {
        self.image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.image_url.clone())
    }
}

impl RareStyle {
    pub const EMPTY: RareStyle = RareStyle {
        viewport_style_axes: 0,
        calculated_order: None,
        calculated_z_index: None,
        calculated_opacity: None,
        slider_orientation: SliderOrientation::Auto,
        image_rendering: ImageRendering::Auto,
        box_decoration_break: BoxDecorationBreak::Slice,
        svg_mask_type: SvgMaskType::Luminance,
        aspect_ratio_components: None,
        grid_auto_columns_tail: Vec::new(),
        grid_auto_rows_tail: Vec::new(),
        box_alignment: None,
        accent_color: None,
        accent_current_color: false,
        will_change_stacking: false,
        will_change_filter_containing_block: false,
        tab_size: TabSize::INITIAL,
        text_align_last: None,
        text_stroke_width: CssLength::Zero,
        text_stroke_color: None,
        text_fill_color: None,
        fill_stroke: None,
        table_spacing_owner: None,
        fill_stroke_provenance: 0,
        paint_order: None,
        text_decoration_from_font: false,
        text_decoration_current_color: true,
        clip_path_data: None,
        clip_path_inset_round: None,
        current_color_props: 0,
        specified_svg_paint_props: 0,
        svg_fill_paint: None,
        svg_stroke_paint: None,
        svg_stroke_width: None,
        svg_stroke_dasharray: None,
        svg_stroke_dashoffset: None,
        svg_flood_color: Color::BLACK,
        svg_flood_opacity: 1.0,
        svg_filter_color_interpolation: SvgFilterColorInterpolation::LinearRgb,
        logical_declarations: Vec::new(),
        transform_origin: None,
        perspective_origin: None,
        additional_background_layers: Vec::new(),
        background_list_lengths: [1; 8],
        background_image_count: 1,
        grid_template_columns: Vec::new(),
        grid_template_rows: Vec::new(),
        grid_template_areas: Vec::new(),
        auto_repeat_columns: Vec::new(),
        auto_fit_columns: false,
        gradient_stops: Vec::new(),
        gradient_interpolation: None,
        animations: Vec::new(),
        animation_longhands: None,
        transitions: Vec::new(),
        transition_longhands: None,
        font_variation_settings: Vec::new(),
        font_feature_settings: Vec::new(),
        compiled_font_feature_settings: None,
        compiled_variant_features: None,
        quotes: CssQuotes::Auto,
        content: String::new(),
        content_value: None,
        content_template: Vec::new(),
        resolved_counter_parts: Vec::new(),
        contain: String::new(),
        contain_intrinsic_width_auto: false,
        contain_intrinsic_height_auto: false,
        filter: String::new(),
        backdrop_filter: String::new(),
        box_shadow_values: None,
        text_shadow_values: None,
        mask_image_url: String::new(),
        mask_image_set_source: None,
        mask_gradient: None,
        border_image_gradient: None,
        additional_mask_images: Vec::new(),
        mask_mode: String::new(),
        mask_repeat: String::new(),
        mask_position: String::new(),
        mask_size: String::new(),
        mask_clip: String::new(),
        mask_origin: String::new(),
        mask_composite: String::new(),
        background_image_set_source: None,
    };
}

impl Default for RareStyle {
    fn default() -> Self {
        Self {
            // Preserve the public storage defaults independently of CSS defaults.
            svg_flood_color: Color::default(),
            svg_flood_opacity: 0.0,
            background_list_lengths: [0; 8],
            background_image_count: 0,
            ..Self::EMPTY
        }
    }
}

impl ComputedStyle {
    pub fn font_synthesis(&self) -> webcanvas::fonts::FontSynthesis {
        webcanvas::fonts::FontSynthesis {
            weight: self.font_synthesis_weight,
            style: self.font_synthesis_style,
            small_caps: self.font_synthesis_small_caps,
            position: self.font_synthesis_position,
        }
    }

    pub(crate) fn shaping_font_features(&self) -> Option<std::sync::Arc<cosmic_text::FontFeatures>> {
        let explicit = self.explicit_font_features();
        let key = crate::fonts::variant_feature_key(self);
        if key.is_empty() {
            return explicit;
        }
        if let Some(compiled) = self.rare().compiled_variant_features.as_ref()
            && compiled.key == key && compiled.explicit == explicit
        {
            return Some(compiled.features.clone());
        }
        Some(crate::fonts::compile_variant_features(key, explicit).features)
    }

    pub(crate) fn prepare_shaping_font_features(&mut self) {
        let key = crate::fonts::variant_feature_key(self);
        if key.is_empty() {
            if self.rare().compiled_variant_features.is_some() {
                self.rare_mut().compiled_variant_features = None;
            }
            return;
        }
        let explicit = self.explicit_font_features();
        if self.rare().compiled_variant_features.as_ref()
            .is_some_and(|compiled| compiled.key == key && compiled.explicit == explicit)
        {
            return;
        }
        self.rare_mut().compiled_variant_features = Some(std::sync::Arc::new(crate::fonts::compile_variant_features(key, explicit)));
    }

    pub(crate) fn explicit_font_features(&self) -> Option<std::sync::Arc<cosmic_text::FontFeatures>> {
        let rare = self.rare();
        if rare.font_feature_settings.is_empty() {
            return None;
        }
        if let Some(features) = &rare.compiled_font_feature_settings
            && features.features.len() == rare.font_feature_settings.len()
            && features.features.iter().zip(&rare.font_feature_settings).all(|(feature, (tag, value))|
                feature.tag.as_bytes().as_slice() == tag.as_bytes() && feature.value == *value)
        {
            return Some(features.clone());
        }
        // Directly constructed styles remain valid without producer metadata.
        let mut features = cosmic_text::FontFeatures::new();
        for (tag, value) in &rare.font_feature_settings {
            if let Ok(bytes) = <&[u8; 4]>::try_from(tag.as_bytes()) {
                features.set(cosmic_text::FeatureTag::new(bytes), *value);
            }
        }
        Some(std::sync::Arc::new(features))
    }

    pub(crate) fn used_font_weight(&self) -> FontWeight {
        self.font_weight.with_weight_axis(&self.rare().font_variation_settings)
    }

    pub(crate) fn grid_auto_column_track(&self, offset: isize) -> &GridTrackSize {
        let tail = &self.rare().grid_auto_columns_tail;
        let index = offset.rem_euclid((tail.len() + 1) as isize) as usize;
        if index == 0 { &self.grid_auto_columns } else { &tail[index - 1] }
    }

    pub(crate) fn grid_auto_row_track(&self, offset: isize) -> &GridTrackSize {
        let tail = &self.rare().grid_auto_rows_tail;
        let index = offset.rem_euclid((tail.len() + 1) as isize) as usize;
        if index == 0 { &self.grid_auto_rows } else { &tail[index - 1] }
    }

    pub(crate) fn mask_source_key(&self, index: usize) -> Option<&str> {
        let rare = self.rare();
        if index == 0 {
            Some(
                rare.mask_image_set_source
                    .as_deref()
                    .unwrap_or(&rare.mask_image_url),
            )
        } else {
            let layer = rare.additional_mask_images.get(index - 1)?;
            Some(layer.image_set_source.as_deref().unwrap_or(&layer.url))
        }
    }

    pub(crate) fn mask_image_url_for_dpr(&self, dpr: f32) -> String {
        self.rare()
            .mask_image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.rare().mask_image_url.clone())
    }

    pub(crate) fn background_image_url_for_dpr(&self, dpr: f32) -> String {
        self.rare()
            .background_image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.background_image_url.clone())
    }

    /// Conservative paint-only comparison. Unlisted properties, including
    /// typography and generated content, still require geometry/inline runs.
    pub(crate) fn reuses_geometry_from(&self, old: &Self) -> bool {
        self.reuses_geometry_impl(old, false)
    }

    /// The caller must preserve container style-query reevaluation before
    /// opting into inherited color-only reuse. Other callers stay conservative.
    pub(crate) fn reuses_geometry_from_with_paint_color(&self, old: &Self) -> bool {
        self.reuses_geometry_impl(old, true)
    }

    pub(crate) fn rounded_corners_affect_geometry(&self) -> bool {
        self.float != Float::None && !self.shape_outside.trim().eq_ignore_ascii_case("none")
    }

    fn reuses_geometry_impl(&self, old: &Self, paint_color: bool) -> bool {
        if self == old {
            return true;
        }
        if self.rare.is_none() && old.rare.is_some() {
            // The comparison below already normalizes allocated defaults on
            // entry. Use that same path on exit, including paint-only background
            // bookkeeping, without allocating rare storage on either live style.
            let mut defaults = RareStyle::EMPTY;
            defaults.background_list_lengths = old.rare().background_list_lengths;
            defaults.background_image_count = old.rare().background_image_count;
            defaults.image_rendering = old.rare().image_rendering;
            defaults.svg_filter_color_interpolation = old.rare().svg_filter_color_interpolation;
            defaults.slider_orientation = old.rare().slider_orientation;
            if old.rare() == &defaults {
                return old.reuses_geometry_impl(self, paint_color);
            }
        }
        let mut comparable = self.clone();
        let image_rendering = crate::css::property_defs::inherited_property_mask(
            crate::css::properties::PropertyId::ImageRendering);
        let paint_inheritance = image_rendering | crate::css::property_defs::inherited_property_mask(
            crate::css::properties::PropertyId::ColorInterpolationFilters);
        comparable.local_inherited_properties =
            (comparable.local_inherited_properties & !paint_inheritance)
                | (old.local_inherited_properties & paint_inheritance);
        if paint_color {
            comparable.color = old.color;
            // Color ownership affects later inheritance, not measured geometry.
            // Preserve it on the live style; normalize only this comparison copy.
            let color = crate::css::property_defs::inherited_property_mask(
                crate::css::properties::PropertyId::Color);
            comparable.local_inherited_properties =
                (comparable.local_inherited_properties & !color)
                    | (old.local_inherited_properties & color);
            let current = self.rare().current_color_props & old.rare().current_color_props;
            if current & CURRENT_COLOR_SVG_FILL != 0
                && self.svg_fill == Some(self.color) && old.svg_fill == Some(old.color)
            { comparable.svg_fill = old.svg_fill; }
            if current & CURRENT_COLOR_SVG_STROKE != 0
                && self.svg_stroke == Some(self.color) && old.svg_stroke == Some(old.color)
            { comparable.svg_stroke = old.svg_stroke; }
            if current & CURRENT_COLOR_TEXT_DECOR != 0
                && self.text_decoration_color == Some(self.color)
                && old.text_decoration_color == Some(old.color)
            { comparable.text_decoration_color = old.text_decoration_color; }
            if self.rare().accent_current_color && old.rare().accent_current_color
                && self.rare().accent_color == Some(self.color)
                && old.rare().accent_color == Some(old.color)
            { comparable.rare_mut().accent_color = old.rare().accent_color; }
            macro_rules! normalize_pseudo_paint {
                ($($field:ident),+ $(,)?) => {
                    $(if let (Some(new), Some(previous)) = (&self.$field, &old.$field) {
                        if new.reuses_geometry_impl(previous, true) {
                            comparable.$field = old.$field.clone();
                        }
                    })+
                };
            }
            normalize_pseudo_paint!(before_style, after_style, selection_style,
                placeholder_style, marker_style, backdrop_style, file_selector_button_style,
                details_content_style, spelling_error_style, grammar_error_style,
                first_line_style, first_letter_style);
        }
        comparable.background_color = old.background_color;
        comparable.box_shadow = old.box_shadow.clone();
        comparable.z_index = old.z_index;
        comparable.z_index_is_auto = old.z_index_is_auto;
        comparable.opacity = old.opacity;
        comparable.cursor = old.cursor;
        comparable.border_top_color = old.border_top_color;
        comparable.border_right_color = old.border_right_color;
        comparable.border_bottom_color = old.border_bottom_color;
        comparable.border_left_color = old.border_left_color;
        // Shape exclusions can use these corners to change adjacent line widths.
        if !self.rounded_corners_affect_geometry() && !old.rounded_corners_affect_geometry() {
            comparable.border_radius = old.border_radius.clone();
            comparable.border_top_left_radius = old.border_top_left_radius.clone();
            comparable.border_top_right_radius = old.border_top_right_radius.clone();
            comparable.border_bottom_left_radius = old.border_bottom_left_radius.clone();
            comparable.border_bottom_right_radius = old.border_bottom_right_radius.clone();
            comparable.border_top_left_radius_y = old.border_top_left_radius_y.clone();
            comparable.border_top_right_radius_y = old.border_top_right_radius_y.clone();
            comparable.border_bottom_left_radius_y = old.border_bottom_left_radius_y.clone();
            comparable.border_bottom_right_radius_y = old.border_bottom_right_radius_y.clone();
        }
        // Outlines contribute ink overflow, not box geometry (CSS UI).
        comparable.outline_width = old.outline_width.clone();
        comparable.outline_style = old.outline_style;
        comparable.outline_color = old.outline_color;
        comparable.outline_offset = old.outline_offset.clone();
        comparable.hover_style = old.hover_style.clone();
        comparable.active_style = old.active_style.clone();
        comparable.visited_style = old.visited_style.clone();
        if comparable.rare.is_some() || old.rare.is_some() {
            let rare = comparable.rare_mut();
            rare.background_list_lengths = old.rare().background_list_lengths;
            rare.background_image_count = old.rare().background_image_count;
            rare.image_rendering = old.rare().image_rendering;
            rare.svg_filter_color_interpolation = old.rare().svg_filter_color_interpolation;
            rare.slider_orientation = old.rare().slider_orientation;
            rare.box_shadow_values = old.rare().box_shadow_values.clone();
            // Layout compares the quotient and auto flag, not CSSOM pair spelling.
            rare.aspect_ratio_components = old.rare().aspect_ratio_components;
        }
        if comparable.rare.as_deref() == Some(&RareStyle::EMPTY) && old.rare.is_none() {
            comparable.rare = None;
        }
        comparable == *old
    }

    /// CSS UI: negative offsets shrink independently on each axis, while
    /// the outer shape remains at least twice the outline width.
    pub(crate) fn outline_geometry(&self, border: Rect, context: TransformCtx) -> OutlineGeometry {
        let resolve = |value: &CssLength| value.resolve_vp(context.font_px, 0.0,
            context.root_font_px, context.viewport_w, context.viewport_h);
        let width = resolve(&self.outline_width).max(0.0);
        let offset = resolve(&self.outline_offset);
        let x_extent = offset.max(-border.w / 2.0) + width;
        let y_extent = offset.max(-border.h / 2.0) + width;
        OutlineGeometry { width, offset, rect: Rect::new(border.x - x_extent, border.y - y_extent,
            border.w + 2.0 * x_extent, border.h + 2.0 * y_extent) }
    }

    pub fn has_transform(&self) -> bool {
        !self.css_transform.ops.is_empty()
            || !self.css_translate.ops.is_empty()
            || !self.css_rotate.ops.is_empty()
            || !self.css_scale.ops.is_empty()
    }

    /// Effective painting order; reading the default never allocates.
    pub fn paint_order(&self) -> PaintOrder { self.rare().paint_order.unwrap_or_default() }

    /// Whether effective unprefixed paint owns the glyph fill channel.
    pub fn uses_unprefixed_fill(&self) -> bool {
        crate::css::fill_stroke::channel_selected(self, crate::css::fill_stroke::Target::Fill)
    }

    /// Whether effective unprefixed paint owns the glyph stroke channel.
    pub fn uses_unprefixed_stroke(&self) -> bool {
        crate::css::fill_stroke::channel_selected(self, crate::css::fill_stroke::Target::Stroke)
    }

    /// Read the rare properties. Never allocates.
    pub fn rare(&self) -> &RareStyle {
        static EMPTY: RareStyle = RareStyle::EMPTY;
        self.rare.as_deref().unwrap_or(&EMPTY)
    }

    /// Write the rare properties, allocating the box on first use.
    pub fn rare_mut(&mut self) -> &mut RareStyle {
        self.rare
            .get_or_insert_with(|| Box::new(RareStyle::EMPTY.clone()))
    }

    pub fn scrollbar_width_px(&self) -> f32 {
        match self.scrollbar_width.as_str() {
            "none" => 0.0,
            "thin" => 6.0,
            _ => 10.0,
        }
    }

    /// Gutters occupied at the physical left and right edges. This UA places
    /// its classic vertical scrollbar on the right.
    pub(crate) fn scrollbar_gutter_edges(&self, show_vertical: bool) -> (bool, bool) {
        if self.scrollbar_width_px() <= 0.0 {
            return (false, false);
        }
        let stable = self
            .scrollbar_gutter
            .split_whitespace()
            .any(|token| token == "stable");
        let right = show_vertical
            || (stable
                && matches!(
                    self.overflow_y,
                    Overflow::Hidden | Overflow::Scroll | Overflow::Auto
                ));
        let left = right
            && stable
            && self
                .scrollbar_gutter
                .split_whitespace()
                .any(|token| token == "both-edges");
        (left, right)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    /// Inherited properties whose winning value is local, not inherited.
    pub local_inherited_properties: u128,
    /// The properties almost nothing sets — `arenaplan.md` item 2.
    ///
    /// ⛔ MEASURED before building: 8 of 1,132 elements on demo.html set any of
    /// them (0.7%), and they cost 312 B in every `ComputedStyle` regardless.
    /// Boxing them is about 10% of tree memory.
    pub rare: Option<Box<RareStyle>>,

    // Display & layout model
    pub display: Display,
    /// Static positioning uses the hypothetical in-flow display, before
    /// absolute positioning or floating blockifies its computed display.
    pub(crate) normal_flow_display: Option<Display>,
    pub position: Position,
    pub float: Float,
    pub clear: Clear,
    pub z_index: i32,
    pub z_index_is_auto: bool,
    /// In-flow flex/grid items use z-index even with position: static.
    pub(crate) is_flex_or_grid_item: bool,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,

    // Box model
    pub box_sizing: BoxSizing,
    pub width: CssLength,
    pub height: CssLength,
    pub min_width: CssLength,
    pub max_width: CssLength,
    pub min_height: CssLength,
    pub max_height: CssLength,

    pub margin_top: CssLength,
    pub margin_right: CssLength,
    pub margin_bottom: CssLength,
    pub margin_left: CssLength,

    pub padding_top: CssLength,
    pub padding_right: CssLength,
    pub padding_bottom: CssLength,
    pub padding_left: CssLength,

    pub border_top_width: CssLength,
    pub border_right_width: CssLength,
    pub border_bottom_width: CssLength,
    pub border_left_width: CssLength,

    pub border_top_style: BorderStyle,
    pub border_right_style: BorderStyle,
    pub border_bottom_style: BorderStyle,
    pub border_left_style: BorderStyle,

    pub border_top_color: Color,
    pub border_right_color: Color,
    pub border_bottom_color: Color,
    pub border_left_color: Color,

    pub border_radius: CssLength,

    // Positioning
    pub top: CssLength,
    pub right: CssLength,
    pub bottom: CssLength,
    pub left: CssLength,

    // Typography
    pub color: Color,
    pub background_color: Color,
    pub svg_fill: Option<Color>,
    pub svg_stroke: Option<Color>,
    pub font_family: String,
    pub font_size: CssLength,
    pub font_weight: FontWeight,
    pub relative_font_weight_base: Option<FontWeight>,
    pub font_style: FontStyle,
    pub line_height: CssLength,
    pub letter_spacing: CssLength,
    pub word_spacing: CssLength,
    pub text_align: TextAlign,
    pub vertical_align: VerticalAlign,
    pub text_decoration: TextDecoration,
    pub text_indent: CssLength,
    pub white_space: WhiteSpace,
    pub text_transform: TextTransform,
    pub word_break: WordBreak,
    pub overflow_wrap: OverflowWrap,
    pub direction: Direction,

    // List
    pub list_style_type: ListStyleType,
    /// Custom counter-style name, or decoded literal when the type is `String`.
    pub custom_list_style_type: String,
    pub list_style_position: ListStylePosition,
    pub list_index: i32,

    // Flexbox
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub align_content: AlignContent,
    /// `safe` / `unsafe` overflow-position bits (Box Alignment §4.4).
    /// bit 0 `justify-content`, 1 `align-content`, 2 `align-items`,
    /// 3 `align-self`. `safe` makes an alignment fall back to start rather
    /// than overflow the container's start edge; the default is `unsafe`,
    /// which is what a bare `center` / `flex-end` means.
    pub align_safety: u8,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: CssLength,
    pub order: i32,
    pub gap: CssLength,
    pub row_gap: CssLength,
    pub column_gap: CssLength,

    pub grid_auto_columns: GridTrackSize,
    pub grid_auto_rows: GridTrackSize,
    /// Named grid column lines: name → list of 0-based line indices
    pub grid_col_line_names: std::collections::HashMap<String, Vec<usize>>,
    /// Named grid row lines: name → list of 0-based line indices
    pub grid_row_line_names: std::collections::HashMap<String, Vec<usize>>,
    pub subgrid_columns: bool,
    pub subgrid_rows: bool,
    pub grid_column_start: i32, // 0=auto, >0=line number (1-based), <0=span, <=-10000=span(encoded)
    pub grid_column_end: i32,
    pub grid_row_start: i32,
    pub grid_row_end: i32,
    pub grid_column_start_name: String, // Named line reference (e.g. "content-start")
    pub grid_column_end_name: String,
    pub grid_row_start_name: String,
    pub grid_row_end_name: String,
    pub grid_area: String,
    pub grid_auto_flow: GridAutoFlow,
    pub justify_items: AlignItems,
    pub justify_self: AlignSelf,

    // Visual
    pub opacity: f32,
    pub visibility: bool, // true = visible
    pub box_shadow: Vec<BoxShadow>,

    // Gradient background
    pub gradient_type: GradientType,
    pub gradient_angle: f32,
    pub gradient_direction: GradientDirection,
    pub gradient_radial_shape: GradientRadialShape,
    pub gradient_radial_size: GradientRadialSize,
    pub gradient_radial_radius_x: CssLength,
    pub gradient_radial_radius_y: CssLength,
    pub gradient_radial_position_x: CssLength,
    pub gradient_radial_position_y: CssLength,

    // Background image / position / repeat / size
    pub background_size: BackgroundSize,
    pub background_size_w: CssLength,
    pub background_size_h: CssLength,
    pub background_position_x: CssLength,
    pub background_position_y: CssLength,
    pub background_repeat: BackgroundRepeat,

    // Outline
    pub outline_width: CssLength,
    pub outline_style: BorderStyle,
    pub outline_color: Color,
    pub outline_offset: CssLength,

    // Text effects
    pub text_overflow: TextOverflow,
    pub text_shadow: Arc<[TextShadow]>,
    pub small_caps: bool,
    pub font_variant_alternates: String,
    pub font_variant_caps: String,
    pub font_variant_east_asian: String,
    pub font_variant_emoji: String,
    pub font_variant_ligatures: String,
    pub font_kerning: webcanvas::canvas::FontKerning,
    pub font_variant_numeric: String,
    pub font_variant_position: String,

    // Object fit for replaced elements
    pub object_fit: ObjectFit,

    // Pseudo-element content and style
    pub before_content: String,
    pub after_content: String,
    pub marker_content: String,
    /// Full computed style for ::before (inherits from element, has its own declarations applied).
    pub before_style: Option<Box<ComputedStyle>>,
    /// Full computed style for ::after.
    pub after_style: Option<Box<ComputedStyle>>,
    /// Style for ::selection (background-color / color for selected text).
    pub selection_style: Option<Box<ComputedStyle>>,
    /// Style for ::placeholder.
    pub placeholder_style: Option<Box<ComputedStyle>>,
    /// Style for ::marker (color / font / content for list markers).
    pub marker_style: Option<Box<ComputedStyle>>,
    /// Style for ::backdrop (modal/top-layer backdrop paint).
    pub backdrop_style: Option<Box<ComputedStyle>>,
    /// Style for the native button part of `<input type=file>`.
    pub file_selector_button_style: Option<Box<ComputedStyle>>,
    /// Style for the anonymous contents box of `<details>`.
    pub details_content_style: Option<Box<ComputedStyle>>,
    /// Style for spelling-error highlights.
    pub spelling_error_style: Option<Box<ComputedStyle>>,
    /// Style for grammar-error highlights.
    pub grammar_error_style: Option<Box<ComputedStyle>>,
    /// Style for the first formatted line pseudo-element.
    pub first_line_style: Option<Box<ComputedStyle>>,
    /// Style for the first formatted letter pseudo-element.
    pub first_letter_style: Option<Box<ComputedStyle>>,

    // Caret and scrollbar theming
    pub caret_color: Option<Color>,
    pub scrollbar_thumb_color: Option<Color>,
    pub scrollbar_track_color: Option<Color>,

    // Table extras
    pub border_collapse: bool,
    pub border_spacing_h: CssLength,
    pub border_spacing_v: CssLength,
    pub border_image_source: String,
    pub border_image_slice: String,
    pub border_image_width: String,
    pub border_image_outset: String,
    pub border_image_repeat: String,
    pub caption_side: CaptionSide,
    pub empty_cells_hide: bool,
    pub table_layout_fixed: bool,
    pub cell_padding: CssLength,

    // Per-corner border radius
    pub border_top_left_radius: CssLength,
    pub border_top_right_radius: CssLength,
    pub border_bottom_left_radius: CssLength,
    pub border_bottom_right_radius: CssLength,
    pub border_top_left_radius_y: CssLength,
    pub border_top_right_radius_y: CssLength,
    pub border_bottom_right_radius_y: CssLength,
    pub border_bottom_left_radius_y: CssLength,

    // Background image URL
    pub background_image_url: String,

    // Bidi & writing
    pub unicode_bidi: UnicodeBidi,
    pub writing_mode: WritingMode,
    pub text_orientation: TextOrientation,
    pub text_combine_upright: String,

    // Cursor
    pub cursor: CSSCursor,

    // Page breaks
    pub break_before: BreakValue,
    pub break_after: BreakValue,
    pub break_inside: BreakInside,

    // Text extras
    pub hyphens: Hyphens,
    pub widows: i32,
    pub orphans: i32,

    // Clip-path
    pub clip_path: ClipPath,
    // Legacy clip: rect(top, right, bottom, left) — absolute offsets from the element's border box.
    // Stored as [top, right, bottom, left] in px. Only applies to position:absolute/fixed.
    pub clip_rect: Option<[f32; 4]>,

    // Pointer events
    pub pointer_events: PointerEvents,

    // Container queries
    pub container_name: String,
    pub container_type: ContainerType,

    // State styles — full computed-style overlays applied at render time (not layout time).
    // None means the element has no rule for that state.
    pub hover_style: Option<Box<ComputedStyle>>,
    pub active_style: Option<Box<ComputedStyle>>,
    pub visited_style: Option<Box<ComputedStyle>>,

    // List style image
    pub list_style_image: String,

    // Object position (for replaced elements / images)
    pub object_position_x: CssLength,
    pub object_position_y: CssLength,

    // Aspect ratio (width / height)
    pub aspect_ratio: Option<f32>,
    // `auto <ratio>` prefers a replaced element's natural ratio when available.
    pub aspect_ratio_auto: bool,

    // Text decoration extras
    pub text_decoration_color: Option<Color>,
    pub text_decoration_style: TextDecorationStyle,
    pub text_decoration_thickness: CssLength,
    pub text_decoration_skip_ink: String,
    pub text_emphasis_style: String,
    pub text_emphasis_color: Option<Color>,
    pub text_emphasis_position: String,
    pub text_underline_position: TextUnderlinePosition,
    pub text_wrap: String,
    pub background_blend_mode: String,
    pub overflow_anchor: String,
    pub overflow_clip_margin: String,
    pub anchor_name: String,
    pub position_anchor: String,
    pub view_transition_name: String,
    pub animation_timeline: String,
    pub scroll_timeline: String,
    pub offset_path: String,
    pub scrollbar_width: String,
    pub scrollbar_gutter: String,
    pub appearance: String,
    pub field_sizing: String,
    pub interpolate_size: String,
    pub margin_trim: String,
    pub forced_color_adjust: String,

    // Scroll snap
    pub scroll_snap_type: ScrollSnapType,
    pub scroll_snap_align: ScrollSnapAlign,
    pub scroll_snap_stop: String,

    // Overscroll chaining
    pub overscroll_behavior_x: OverscrollBehavior,
    pub overscroll_behavior_y: OverscrollBehavior,

    // Containment
    pub contain_layout: bool,
    pub contain_paint: bool,
    pub contain_size: bool,
    pub contain_inline_size: bool,
    pub contain_style: bool,
    pub content_visibility: ContentVisibility,
    pub contain_intrinsic_width: CssLength,
    pub contain_intrinsic_height: CssLength,

    // Will-change hints
    pub will_change_transform: bool,

    // Scroll padding
    pub scroll_padding_top: CssLength,
    pub scroll_padding_right: CssLength,
    pub scroll_padding_bottom: CssLength,
    pub scroll_padding_left: CssLength,
    pub scroll_margin_top: CssLength,
    pub scroll_margin_right: CssLength,
    pub scroll_margin_bottom: CssLength,
    pub scroll_margin_left: CssLength,

    // User interaction
    pub user_select: UserSelect,
    pub resize: Resize,

    // Shapes
    pub shape_outside: String,
    pub shape_margin: CssLength,

    // Background extras
    pub background_clip: BackgroundClip,
    pub background_origin: BackgroundClip,
    pub background_attachment: BackgroundAttachment,

    // Multi-column layout
    pub column_count: Option<i32>,
    pub column_width: CssLength,
    pub column_rule_width: CssLength,
    pub column_rule_style: BorderStyle,
    pub column_rule_color: Color,
    pub column_fill: bool,     // true = balance, false = auto
    pub column_span_all: bool, // true = span all columns
    pub line_clamp: Option<u32>,

    // Transform / filter (stored raw; actual matrix math not implemented)
    pub transform: String,

    // Parsed transform / filter (for rendering)
    pub css_translate: CssTransform,
    pub css_rotate: CssTransform,
    pub css_scale: CssTransform,
    pub css_transform: CssTransform,
    pub transform_box: String,
    pub transform_style_3d: String,
    pub perspective: String,
    pub backface_visibility: String,
    pub css_filter: CssFilters,

    // Text underline offset
    pub text_underline_offset: CssLength,

    pub will_change: String,

    // Misc
    pub scroll_behavior: ScrollBehavior,
    pub isolation: bool, // true = isolate stacking context
    pub mix_blend_mode: MixBlendMode,
    pub color_scheme: String,

    // Counters
    pub counter_reset: Vec<CounterReset>,
    pub counter_increment: Vec<(String, i32)>,
    pub counter_set: Vec<(String, i32)>,

    // Font extras
    pub font_stretch: f32, // percentage 100.0 = normal
    pub font_synthesis_weight: bool,
    pub font_synthesis_style: webcanvas::fonts::FontSynthesisStyle,
    pub font_synthesis_small_caps: bool,
    pub font_synthesis_position: bool,

    // Custom properties (CSS variables)
    pub custom_props: Arc<HashMap<String, String>>,

    /// Link URL (inherited from `<a>` tags)
    pub href: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContentVisibility {
    Visible,
    Auto,
    Hidden,
}
impl Default for ContentVisibility {
    fn default() -> Self {
        Self::Visible
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub inset: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientType {
    None,
    Linear,
    Radial,
    RepeatingLinear,
    RepeatingRadial,
    Conic,
    RepeatingConic,
}
impl GradientType {
    pub(crate) fn is_conic(self) -> bool {
        matches!(self, Self::Conic | Self::RepeatingConic)
    }
    pub(crate) fn is_radial(self) -> bool {
        matches!(self, Self::Radial | Self::RepeatingRadial)
    }

    pub(crate) fn paint_kind(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Linear => 1,
            Self::Radial => 2,
            Self::RepeatingLinear => 3,
            Self::RepeatingRadial => 4,
            Self::Conic => 5,
            Self::RepeatingConic => 6,
        }
    }
}
impl Default for GradientType {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientDirection {
    Angle(f32),
    Corner { x: i8, y: i8 },
}
impl Default for GradientDirection {
    fn default() -> Self {
        Self::Angle(180.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientRadialShape {
    Circle,
    Ellipse,
}
impl Default for GradientRadialShape {
    fn default() -> Self {
        Self::Ellipse
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientRadialSize {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
}
impl Default for GradientRadialSize {
    fn default() -> Self {
        Self::FarthestCorner
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GradientStopPosition {
    LengthPercentage(CssLength),
    Angle(f32), // degrees
}

impl From<CssLength> for GradientStopPosition {
    fn from(value: CssLength) -> Self {
        Self::LengthPercentage(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GradientStop {
    pub color: Color,
    pub position: f32, // normalized; may lie outside the nominal gradient line
    pub authored_position: Option<GradientStopPosition>,
    pub current_color: bool,
    pub interpolation_hint: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextOverflow {
    Clip,
    Ellipsis,
    String(String),
    /// Two-value syntax names the physical left and right edges.
    Pair(Box<[TextOverflow; 2]>),
}
impl TextOverflow {
    pub(crate) fn marker_at_edge(&self, right: bool, direction: Direction) -> Option<&str> {
        match self {
            Self::Pair(edges) => edges[usize::from(right)].marker(),
            _ if right == (direction == Direction::LTR) => self.marker(),
            _ => None,
        }
    }

    fn marker(&self) -> Option<&str> {
        match self {
            Self::Ellipsis => Some("…"),
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::String(text) => text.capacity(),
            Self::Pair(edges) => {
                std::mem::size_of_val(&**edges) + edges.iter().map(Self::heap_bytes).sum::<usize>()
            }
            _ => 0,
        }
    }
}
impl Default for TextOverflow {
    fn default() -> Self {
        Self::Clip
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub color: Color,
}

pub(crate) fn empty_text_shadows() -> Arc<[TextShadow]> {
    static EMPTY: std::sync::LazyLock<Arc<[TextShadow]>> =
        std::sync::LazyLock::new(|| Arc::from([]));
    EMPTY.clone()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundSize {
    Auto,
    Cover,
    Contain,
    Explicit,
}
impl Default for BackgroundSize {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundRepeat {
    Repeat,
    RepeatX,
    RepeatY,
    NoRepeat,
    Space,
    Round,
    TwoValue(BackgroundRepeatAxis, BackgroundRepeatAxis),
}
impl Default for BackgroundRepeat {
    fn default() -> Self {
        Self::Repeat
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundRepeatAxis {
    Repeat,
    NoRepeat,
    Space,
    Round,
}

impl BackgroundRepeat {
    pub fn axis_modes(self) -> (u8, u8) {
        fn mode(axis: BackgroundRepeatAxis) -> u8 {
            match axis {
                BackgroundRepeatAxis::NoRepeat => 0,
                BackgroundRepeatAxis::Repeat => 1,
                BackgroundRepeatAxis::Space => 2,
                BackgroundRepeatAxis::Round => 3,
            }
        }
        match self {
            BackgroundRepeat::NoRepeat => (0, 0),
            BackgroundRepeat::Repeat => (1, 1),
            BackgroundRepeat::RepeatX => (1, 0),
            BackgroundRepeat::RepeatY => (0, 1),
            BackgroundRepeat::Space => (2, 2),
            BackgroundRepeat::Round => (3, 3),
            BackgroundRepeat::TwoValue(x, y) => (mode(x), mode(y)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectFit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}
impl Default for ObjectFit {
    fn default() -> Self {
        Self::Fill
    }
}

#[cfg(test)]
mod rare_geometry_representation_tests {
    use super::*;

    #[test]
    fn lazy_rare_allocation_preserves_every_implicit_default() {
        let implicit = ComputedStyle::default();
        let defaults = implicit.rare().clone();
        let public_defaults = RareStyle::default();
        let mut allocated = implicit.clone();
        assert_eq!(&*allocated.rare_mut(), &defaults);
        assert!(implicit.rare.is_none());
        assert!(allocated.rare.is_some());
        assert_eq!(implicit.rare(), allocated.rare());
        assert_eq!(&*allocated.rare_mut(), &RareStyle::EMPTY);
        assert_eq!(RareStyle::default(), public_defaults);
        assert_eq!(public_defaults.svg_flood_opacity, 0.0);
        assert_eq!(defaults.svg_flood_opacity, 1.0);
        for paint_color in [false, true] {
            assert!(implicit.reuses_geometry_impl(&allocated, paint_color));
            assert!(allocated.reuses_geometry_impl(&implicit, paint_color));
        }
        allocated.rare_mut().content = "owned mutation".into();
        assert_eq!(implicit.rare(), &defaults);
        let mut expected = defaults;
        expected.content = "owned mutation".into();
        assert_eq!(allocated.rare(), &expected);
    }

    #[test]
    fn image_rendering_is_checked_and_paint_only_in_both_directions() {
        let plain = ComputedStyle::default();
        let mut styled = plain.clone();
        crate::css::apply_property(&mut styled, "image-rendering", "auto");
        assert!(styled.rare.is_none(), "default sampling does not allocate rare state");
        crate::css::apply_property(&mut styled, "image-rendering", "p\\69 xelated");
        assert_eq!(styled.rare().image_rendering, ImageRendering::Pixelated);
        crate::css::apply_property(&mut styled, "image-rendering", "smooth junk");
        assert_eq!(styled.rare().image_rendering, ImageRendering::Pixelated);
        for paint_color in [false, true] {
            assert!(styled.reuses_geometry_impl(&plain, paint_color));
            assert!(plain.reuses_geometry_impl(&styled, paint_color));
        }
        assert!(!crate::types::animation_runtime::animation_property_affects_layout("image-rendering"));
        for (value, expected) in [("optimizeSpeed", ImageRendering::OptimizeSpeed),
            ("OPTIMIZEQUALITY", ImageRendering::OptimizeQuality)] {
            crate::css::apply_property(&mut styled, "image-rendering", value);
            assert_eq!(styled.rare().image_rendering,expected);
            assert!(crate::css::parser::supports_condition_matches(&format!("(image-rendering:{value})")));
        }
    }

    #[test]
    fn slider_orientation_reuses_geometry_without_normalizing_live_storage() {
        let plain = ComputedStyle::default();
        for value in ["left-to-right", "right-to-left", "top-to-bottom", "bottom-to-top"] {
            let mut oriented = plain.clone();
            crate::css::apply_property(&mut oriented, "slider-orientation", value);
            let orientation = oriented.rare().slider_orientation;
            for paint_color in [false, true] {
                assert!(plain.reuses_geometry_impl(&oriented, paint_color));
                assert!(oriented.reuses_geometry_impl(&plain, paint_color));
            }
            assert!(plain.rare.is_none());
            assert_eq!(oriented.rare().slider_orientation, orientation);
            crate::css::apply_property(&mut oriented, "width", "120px");
            assert!(!oriented.reuses_geometry_from(&plain));
        }
        assert!(!crate::types::animation_runtime::animation_property_affects_layout("slider-orientation"));
    }

    #[test]
    fn empty_rare_geometry_comparison_is_symmetric() {
        let plain = ComputedStyle::default();
        let mut allocated = plain.clone();
        allocated.rare = Some(Box::new(RareStyle::EMPTY));
        for paint_color in [false, true] {
            assert!(plain.reuses_geometry_impl(&allocated, paint_color));
            assert!(allocated.reuses_geometry_impl(&plain, paint_color));
        }
        assert!(plain.rare.is_none());
        assert!(allocated.rare.is_some());
    }

    #[test]
    fn background_bookkeeping_does_not_reflow_on_hover_exit() {
        let plain = ComputedStyle::default();
        let mut hovered = plain.clone();
        crate::css::apply_property(&mut hovered, "background", "red");
        crate::css::apply_property(&mut hovered, "box-shadow", "0 1px 3px black");
        crate::css::apply_property(&mut hovered, "z-index", "2");
        assert!(hovered.rare.is_some());
        for paint_color in [false, true] {
            assert!(hovered.reuses_geometry_impl(&plain, paint_color), "hover entry");
            assert!(plain.reuses_geometry_impl(&hovered, paint_color), "hover exit");
        }
        assert!(plain.rare.is_none());
        let mut sized = hovered.clone();
        sized.width = CssLength::Px(12.0);
        assert!(!plain.reuses_geometry_from(&sized));
        assert!(!sized.reuses_geometry_from(&plain));
    }

    #[test]
    fn nondefault_rare_mask_and_quote_fields_still_reject_reuse() {
        let plain = ComputedStyle::default();
        for quotes in [false, true] {
            let mut changed = plain.clone();
            if quotes {
                changed.rare_mut().quotes = CssQuotes::None;
            } else {
                changed.rare_mut().mask_image_url = "mask.png".into();
            }
            for paint_color in [false, true] {
                assert!(!plain.reuses_geometry_impl(&changed, paint_color));
                assert!(!changed.reuses_geometry_impl(&plain, paint_color));
            }
        }
    }
}
