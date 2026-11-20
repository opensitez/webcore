//! Data-driven CSS property definitions.
//!
//! Each CSS property is defined as a `PropertyDef` with:
//! - Identity (PropertyId, name)
//! - Metadata (inherited, shorthand longhands)
//! - Behavior (apply function, copy function)
//!
//! This replaces the giant match in apply_property_by_id with table lookup.
//! Adding a new property = one entry in `get()`.

use super::properties::PropertyId;
use crate::types::ComputedStyle;
use std::sync::Arc;
use webcanvas::fonts::FontSynthesisStyle;

/// Function that applies a CSS value string to a ComputedStyle field.
pub type ApplyFn = fn(style: &mut ComputedStyle, value: &str);

/// Function that copies a property from one ComputedStyle to another (for inheritance).
pub type CopyFn = fn(dst: &mut ComputedStyle, src: &ComputedStyle);

/// Definition of a single CSS property.
pub struct PropertyDef {
    pub id: PropertyId,
    pub name: &'static str,
    pub inherited: bool,
    pub apply: ApplyFn,
    pub copy: CopyFn,
    /// For shorthands: the longhand properties this expands to.
    pub longhands: &'static [PropertyId],
}

/// The properties whose grammar takes an `<image>` (css-images-3 §2), so
/// css-typed-om-1 §5.5 reifies a `url()` component of their value as a
/// `CSSImageValue`. `mask-border-source` and the `-webkit-mask-box-image`
/// longhands would belong here once they are parsed properties.
pub(crate) fn accepts_image(id: PropertyId) -> bool {
    use PropertyId::*;
    matches!(id, BackgroundImage | BorderImageSource | ListStyleImage | MaskImage | ShapeOutside
        | Content | Cursor)
}

// ── No-op defaults ──────────────────────────────────────────────────────────

fn apply_noop(_: &mut ComputedStyle, _: &str) {}
fn copy_noop(_: &mut ComputedStyle, _: &ComputedStyle) {}

fn apply_content(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::content_value_for_source(v) else { return; };
    s.rare_mut().content = value.source.to_string();
    s.rare_mut().content_value = Some(value);
}

fn copy_content(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().content = s.rare().content.clone();
    d.rare_mut().content_value = s.rare().content_value.clone();
}

// ── Unknown default ─────────────────────────────────────────────────────────

static UNKNOWN_DEF: PropertyDef = PropertyDef {
    id: PropertyId::Unknown,
    name: "",
    inherited: false,
    apply: apply_noop,
    copy: copy_noop,
    longhands: &[],
};

// ── Table lookup ────────────────────────────────────────────────────────────

/// Get the property definition for a PropertyId: one indexed load from a
/// table built once from `define`.
pub fn get(id: PropertyId) -> &'static PropertyDef {
    const COUNT: usize = PropertyId::Unknown as usize + 1;
    static DEFS: std::sync::LazyLock<[&'static PropertyDef; COUNT]> = std::sync::LazyLock::new(|| {
        let mut defs = [define(PropertyId::Unknown); COUNT];
        for &id in super::properties::PROPERTY_IDS { defs[id as usize] = define(id); }
        defs
    });
    DEFS[id as usize]
}

fn define(id: PropertyId) -> &'static PropertyDef {
    if let Some(def) = super::fill_stroke::property_def(id) { return def; }
    if let Some(def) = super::corner_shape::property_def(id) { return def; }
    if let Some(def) = super::svg_props::property_def(id) { return def; }
    if let Some(def) = super::zoom::property_def(id) { return def; }
    use PropertyId::*;
    match id {
        PaintOrder => &PropertyDef {
            id: PaintOrder, name: "paint-order", inherited: true,
            apply: super::paint_order::apply, copy: super::paint_order::copy, longhands: &[],
        },
        All => {
            // css-logical-1 §4: shorthands spanning both sets set their
            // physical longhands last, so `all: inherit` leaves the physical
            // margins inheriting from their physical counterparts.
            static LONGHANDS: std::sync::LazyLock<Vec<PropertyId>> = std::sync::LazyLock::new(|| {
                let mut longhands: Vec<PropertyId> = super::properties::PROPERTY_IDS.iter().copied().filter(|id| {
                    !matches!(id, PropertyId::All | PropertyId::Unknown | PropertyId::Direction | PropertyId::UnicodeBidi)
                        && define(*id).longhands.is_empty()
                }).collect();
                longhands.sort_by_key(|&id| super::properties::physical_longhand(id,
                    crate::types::WritingMode::HorizontalTB, crate::types::Direction::LTR) == id);
                longhands
            });
            static DEF: std::sync::LazyLock<PropertyDef> = std::sync::LazyLock::new(|| PropertyDef {
                id: PropertyId::All, name: "all", inherited: false,
                apply: apply_noop, copy: copy_noop, longhands: LONGHANDS.as_slice(),
            });
            &DEF
        }
        // ── Sizing ──
        Width => &PropertyDef {
            id: Width,
            name: "width",
            inherited: false,
            apply: apply_width,
            copy: copy_width,
            longhands: &[],
        },
        Height => &PropertyDef {
            id: Height,
            name: "height",
            inherited: false,
            apply: apply_height,
            copy: copy_height,
            longhands: &[],
        },
        MinWidth => &PropertyDef {
            id: MinWidth,
            name: "min-width",
            inherited: false,
            apply: apply_min_width,
            copy: copy_min_width,
            longhands: &[],
        },
        MinHeight => &PropertyDef {
            id: MinHeight,
            name: "min-height",
            inherited: false,
            apply: apply_min_height,
            copy: copy_min_height,
            longhands: &[],
        },
        MaxWidth => &PropertyDef {
            id: MaxWidth,
            name: "max-width",
            inherited: false,
            apply: apply_max_width,
            copy: copy_max_width,
            longhands: &[],
        },
        MaxHeight => &PropertyDef {
            id: MaxHeight,
            name: "max-height",
            inherited: false,
            apply: apply_max_height,
            copy: copy_max_height,
            longhands: &[],
        },

        // ── Margin ──
        MarginTop => &PropertyDef {
            id: MarginTop,
            name: "margin-top",
            inherited: false,
            apply: apply_margin_top,
            copy: copy_margin_top,
            longhands: &[],
        },
        MarginRight => &PropertyDef {
            id: MarginRight,
            name: "margin-right",
            inherited: false,
            apply: apply_margin_right,
            copy: copy_margin_right,
            longhands: &[],
        },
        MarginBottom => &PropertyDef {
            id: MarginBottom,
            name: "margin-bottom",
            inherited: false,
            apply: apply_margin_bottom,
            copy: copy_margin_bottom,
            longhands: &[],
        },
        MarginLeft => &PropertyDef {
            id: MarginLeft,
            name: "margin-left",
            inherited: false,
            apply: apply_margin_left,
            copy: copy_margin_left,
            longhands: &[],
        },
        Margin => &PropertyDef {
            id: Margin,
            name: "margin",
            inherited: false,
            apply: apply_margin,
            copy: copy_noop,
            longhands: &[MarginTop, MarginRight, MarginBottom, MarginLeft],
        },

        // ── Padding ──
        PaddingTop => &PropertyDef {
            id: PaddingTop,
            name: "padding-top",
            inherited: false,
            apply: apply_padding_top,
            copy: copy_padding_top,
            longhands: &[],
        },
        PaddingRight => &PropertyDef {
            id: PaddingRight,
            name: "padding-right",
            inherited: false,
            apply: apply_padding_right,
            copy: copy_padding_right,
            longhands: &[],
        },
        PaddingBottom => &PropertyDef {
            id: PaddingBottom,
            name: "padding-bottom",
            inherited: false,
            apply: apply_padding_bottom,
            copy: copy_padding_bottom,
            longhands: &[],
        },
        PaddingLeft => &PropertyDef {
            id: PaddingLeft,
            name: "padding-left",
            inherited: false,
            apply: apply_padding_left,
            copy: copy_padding_left,
            longhands: &[],
        },
        Padding => &PropertyDef {
            id: Padding,
            name: "padding",
            inherited: false,
            apply: apply_padding,
            copy: copy_noop,
            longhands: &[PaddingTop, PaddingRight, PaddingBottom, PaddingLeft],
        },

        // ── Color ──
        Color => &PropertyDef {
            id: Color,
            name: "color",
            inherited: true,
            apply: apply_color,
            copy: copy_color,
            longhands: &[],
        },
        BackgroundColor => &PropertyDef {
            id: BackgroundColor,
            name: "background-color",
            inherited: false,
            apply: apply_background_color,
            copy: copy_background_color,
            longhands: &[],
        },
        Fill => &PropertyDef {
            id: Fill,
            name: "fill",
            inherited: true,
            apply: apply_svg_fill,
            copy: copy_svg_fill,
            longhands: &[],
        },
        Stroke => &PropertyDef {
            id: Stroke,
            name: "stroke",
            inherited: true,
            apply: apply_svg_stroke,
            copy: copy_svg_stroke,
            longhands: &[],
        },
        StrokeWidth => &PropertyDef {
            id: StrokeWidth,
            name: "stroke-width",
            inherited: true,
            apply: apply_svg_stroke_width,
            copy: copy_svg_stroke_width,
            longhands: &[],
        },
        StrokeDasharray => &PropertyDef {
            id: StrokeDasharray,
            name: "stroke-dasharray",
            inherited: true,
            apply: apply_svg_dasharray,
            copy: copy_svg_dasharray,
            longhands: &[],
        },
        StrokeDashoffset => &PropertyDef {
            id: StrokeDashoffset,
            name: "stroke-dashoffset",
            inherited: true,
            apply: apply_svg_dashoffset,
            copy: copy_svg_dashoffset,
            longhands: &[],
        },
        FloodColor => &PropertyDef {
            id: FloodColor,
            name: "flood-color",
            inherited: false,
            apply: apply_flood_color,
            copy: copy_flood_color,
            longhands: &[],
        },
        FloodOpacity => &PropertyDef {
            id: FloodOpacity,
            name: "flood-opacity",
            inherited: false,
            apply: apply_flood_opacity,
            copy: copy_flood_opacity,
            longhands: &[],
        },
        StopColor => &PropertyDef {
            id: StopColor,
            name: "stop-color",
            inherited: false,
            apply: apply_stop_color,
            copy: copy_stop_color,
            longhands: &[],
        },
        StopOpacity => &PropertyDef {
            id: StopOpacity,
            name: "stop-opacity",
            inherited: false,
            apply: apply_stop_opacity,
            copy: copy_stop_opacity,
            longhands: &[],
        },
        LightingColor => &PropertyDef {
            id: LightingColor,
            name: "lighting-color",
            inherited: false,
            apply: apply_lighting_color,
            copy: copy_lighting_color,
            longhands: &[],
        },
        ColorInterpolationFilters => &PropertyDef {
            id: ColorInterpolationFilters,
            name: "color-interpolation-filters",
            inherited: true,
            apply: apply_filter_color_interpolation,
            copy: copy_filter_color_interpolation,
            longhands: &[],
        },
        Opacity => &PropertyDef {
            id: Opacity,
            name: "opacity",
            inherited: false,
            apply: apply_opacity,
            copy: copy_opacity,
            longhands: &[],
        },

        // ── Font (inherited) ──
        FontSize => &PropertyDef {
            id: FontSize,
            name: "font-size",
            inherited: true,
            apply: apply_font_size,
            copy: copy_font_size,
            longhands: &[],
        },
        MathDepth => &PropertyDef {
            id: MathDepth,
            name: "math-depth",
            inherited: true,
            apply: apply_math_depth,
            copy: copy_math_depth,
            longhands: &[],
        },
        MathStyle => &PropertyDef {
            id: MathStyle,
            name: "math-style",
            inherited: true,
            apply: apply_math_style,
            copy: copy_math_style,
            longhands: &[],
        },
        FontFamily => &PropertyDef {
            id: FontFamily,
            name: "font-family",
            inherited: true,
            apply: apply_font_family,
            copy: copy_font_family,
            longhands: &[],
        },
        FontWeight => &PropertyDef {
            id: FontWeight,
            name: "font-weight",
            inherited: true,
            apply: apply_font_weight,
            copy: copy_font_weight,
            longhands: &[],
        },
        FontStyle => &PropertyDef {
            id: FontStyle,
            name: "font-style",
            inherited: true,
            apply: apply_font_style,
            copy: copy_font_style,
            longhands: &[],
        },
        Font => &PropertyDef {
            id: Font,
            name: "font",
            inherited: true,
            apply: apply_font,
            copy: copy_noop,
            longhands: &[
                FontFamily, FontSize, FontWeight, FontStyle, FontStretch, LineHeight,
                FontVariantAlternates, FontVariantCaps, FontVariantEastAsian,
                FontVariantEmoji, FontVariantLigatures, FontVariantNumeric,
                FontVariantPosition, FontFeatureSettings, FontVariationSettings, FontKerning,
                FontSizeAdjust, FontOpticalSizing, FontLanguageOverride,
            ],
        },
        FontVariationSettings => &PropertyDef {
            id: FontVariationSettings,
            name: "font-variation-settings",
            inherited: true,
            apply: apply_font_variation_settings,
            copy: copy_font_variation_settings,
            longhands: &[],
        },
        FontFeatureSettings => &PropertyDef {
            id: FontFeatureSettings,
            name: "font-feature-settings",
            inherited: true,
            apply: apply_font_feature_settings,
            copy: copy_font_feature_settings,
            longhands: &[],
        },
        FontVariant => &PropertyDef {
            id: FontVariant,
            name: "font-variant",
            inherited: true,
            apply: apply_font_variant,
            copy: copy_font_variant,
            longhands: &[
                FontVariantAlternates,
                FontVariantCaps,
                FontVariantEastAsian,
                FontVariantEmoji,
                FontVariantLigatures,
                FontVariantNumeric,
                FontVariantPosition,
            ],
        },
        FontVariantAlternates => &PropertyDef {
            id: FontVariantAlternates,
            name: "font-variant-alternates",
            inherited: true,
            apply: apply_font_variant_alternates,
            copy: copy_font_variant_alternates,
            longhands: &[],
        },
        FontVariantCaps => &PropertyDef {
            id: FontVariantCaps,
            name: "font-variant-caps",
            inherited: true,
            apply: apply_font_variant_caps,
            copy: copy_font_variant_caps,
            longhands: &[],
        },
        FontVariantEastAsian => &PropertyDef {
            id: FontVariantEastAsian,
            name: "font-variant-east-asian",
            inherited: true,
            apply: apply_font_variant_east_asian,
            copy: copy_font_variant_east_asian,
            longhands: &[],
        },
        FontVariantEmoji => &PropertyDef {
            id: FontVariantEmoji,
            name: "font-variant-emoji",
            inherited: true,
            apply: apply_font_variant_emoji,
            copy: copy_font_variant_emoji,
            longhands: &[],
        },
        FontPalette => &PropertyDef {
            id: FontPalette,
            name: "font-palette",
            inherited: true,
            apply: apply_font_palette,
            copy: copy_font_palette,
            longhands: &[],
        },
        FontVariantLigatures => &PropertyDef {
            id: FontVariantLigatures,
            name: "font-variant-ligatures",
            inherited: true,
            apply: apply_font_variant_ligatures,
            copy: copy_font_variant_ligatures,
            longhands: &[],
        },
        FontKerning => &PropertyDef {
            id: FontKerning,
            name: "font-kerning",
            inherited: true,
            apply: apply_font_kerning,
            copy: copy_font_kerning,
            longhands: &[],
        },
        FontSizeAdjust => &PropertyDef {
            id: FontSizeAdjust,
            name: "font-size-adjust",
            inherited: true,
            apply: super::font_adjust::apply_font_size_adjust,
            copy: super::font_adjust::copy_font_size_adjust,
            longhands: &[],
        },
        FontOpticalSizing => &PropertyDef {
            id: FontOpticalSizing,
            name: "font-optical-sizing",
            inherited: true,
            apply: super::font_adjust::apply_font_optical_sizing,
            copy: super::font_adjust::copy_font_optical_sizing,
            longhands: &[],
        },
        FontLanguageOverride => &PropertyDef {
            id: FontLanguageOverride,
            name: "font-language-override",
            inherited: true,
            apply: super::font_adjust::apply_font_language_override,
            copy: super::font_adjust::copy_font_language_override,
            longhands: &[],
        },
        FontVariantNumeric => &PropertyDef {
            id: FontVariantNumeric,
            name: "font-variant-numeric",
            inherited: true,
            apply: apply_font_variant_numeric,
            copy: copy_font_variant_numeric,
            longhands: &[],
        },
        FontVariantPosition => &PropertyDef {
            id: FontVariantPosition,
            name: "font-variant-position",
            inherited: true,
            apply: apply_font_variant_position,
            copy: copy_font_variant_position,
            longhands: &[],
        },
        FontStretch => &PropertyDef {
            id: FontStretch,
            name: "font-stretch",
            inherited: true,
            apply: apply_font_stretch,
            copy: copy_font_stretch,
            longhands: &[],
        },
        FontSynthesis => &PropertyDef {
            id: FontSynthesis,
            name: "font-synthesis",
            inherited: true,
            apply: apply_font_synthesis,
            copy: copy_noop,
            longhands: &[
                FontSynthesisWeight,
                FontSynthesisStyle,
                FontSynthesisSmallCaps,
                FontSynthesisPosition,
            ],
        },
        FontSynthesisWeight => &PropertyDef {
            id: FontSynthesisWeight,
            name: "font-synthesis-weight",
            inherited: true,
            apply: apply_font_synthesis_weight,
            copy: copy_font_synthesis_weight,
            longhands: &[],
        },
        FontSynthesisStyle => &PropertyDef {
            id: FontSynthesisStyle,
            name: "font-synthesis-style",
            inherited: true,
            apply: apply_font_synthesis_style,
            copy: copy_font_synthesis_style,
            longhands: &[],
        },
        FontSynthesisSmallCaps => &PropertyDef {
            id: FontSynthesisSmallCaps,
            name: "font-synthesis-small-caps",
            inherited: true,
            apply: apply_font_synthesis_small_caps,
            copy: copy_font_synthesis_small_caps,
            longhands: &[],
        },
        FontSynthesisPosition => &PropertyDef {
            id: FontSynthesisPosition,
            name: "font-synthesis-position",
            inherited: true,
            apply: apply_font_synthesis_position,
            copy: copy_font_synthesis_position,
            longhands: &[],
        },
        LineHeight => &PropertyDef {
            id: LineHeight,
            name: "line-height",
            inherited: true,
            apply: apply_line_height,
            copy: copy_line_height,
            longhands: &[],
        },

        // ── Text (inherited) ──
        TextAlign => &PropertyDef {
            id: TextAlign,
            name: "text-align",
            inherited: true,
            apply: apply_text_align,
            copy: copy_text_align,
            longhands: &[],
        },
        TextAlignLast => &PropertyDef {
            id: TextAlignLast,
            name: "text-align-last",
            inherited: true,
            apply: apply_text_align_last,
            copy: copy_text_align_last,
            longhands: &[],
        },
        TextTransform => &PropertyDef {
            id: TextTransform,
            name: "text-transform",
            inherited: true,
            apply: apply_text_transform,
            copy: copy_text_transform,
            longhands: &[],
        },
        TextIndent => &PropertyDef {
            id: TextIndent,
            name: "text-indent",
            inherited: true,
            apply: apply_text_indent,
            copy: copy_text_indent,
            longhands: &[],
        },
        LetterSpacing => &PropertyDef {
            id: LetterSpacing,
            name: "letter-spacing",
            inherited: true,
            apply: apply_letter_spacing,
            copy: copy_letter_spacing,
            longhands: &[],
        },
        WordSpacing => &PropertyDef {
            id: WordSpacing,
            name: "word-spacing",
            inherited: true,
            apply: apply_word_spacing,
            copy: copy_word_spacing,
            longhands: &[],
        },
        WhiteSpace => &PropertyDef {
            id: WhiteSpace,
            name: "white-space",
            inherited: true,
            apply: apply_white_space,
            copy: copy_white_space,
            longhands: &[WhiteSpaceCollapse, TextWrapMode],
        },
        WhiteSpaceCollapse => &PropertyDef {
            id: WhiteSpaceCollapse,
            name: "white-space-collapse",
            inherited: true,
            apply: apply_white_space_collapse,
            copy: copy_white_space_collapse,
            longhands: &[],
        },
        Direction => &PropertyDef {
            id: Direction,
            name: "direction",
            inherited: true,
            apply: apply_direction,
            copy: copy_direction,
            longhands: &[],
        },
        Visibility => &PropertyDef {
            id: Visibility,
            name: "visibility",
            inherited: true,
            apply: apply_visibility,
            copy: copy_visibility,
            longhands: &[],
        },
        Cursor => &PropertyDef {
            id: Cursor,
            name: "cursor",
            inherited: true,
            apply: apply_cursor,
            copy: copy_cursor,
            longhands: &[],
        },

        // ── Display & Layout ──
        Display => &PropertyDef {
            id: Display,
            name: "display",
            inherited: false,
            apply: apply_display,
            copy: copy_display,
            longhands: &[],
        },
        Position => &PropertyDef {
            id: Position,
            name: "position",
            inherited: false,
            apply: apply_position,
            copy: copy_position,
            longhands: &[],
        },
        ZIndex => &PropertyDef {
            id: ZIndex,
            name: "z-index",
            inherited: false,
            apply: apply_z_index,
            copy: copy_z_index,
            longhands: &[],
        },
        Float => &PropertyDef {
            id: Float,
            name: "float",
            inherited: false,
            apply: apply_float,
            copy: copy_float,
            longhands: &[],
        },
        Clear => &PropertyDef {
            id: Clear,
            name: "clear",
            inherited: false,
            apply: apply_clear,
            copy: copy_clear,
            longhands: &[],
        },
        BoxSizing => &PropertyDef {
            id: BoxSizing,
            name: "box-sizing",
            inherited: false,
            apply: apply_box_sizing,
            copy: copy_box_sizing,
            longhands: &[],
        },
        OverflowX => &PropertyDef {
            id: OverflowX,
            name: "overflow-x",
            inherited: false,
            apply: apply_overflow_x,
            copy: copy_overflow_x,
            longhands: &[],
        },
        OverflowY => &PropertyDef {
            id: OverflowY,
            name: "overflow-y",
            inherited: false,
            apply: apply_overflow_y,
            copy: copy_overflow_y,
            longhands: &[],
        },
        Overflow => &PropertyDef {
            id: Overflow,
            name: "overflow",
            inherited: false,
            apply: apply_overflow,
            copy: copy_noop,
            longhands: &[OverflowX, OverflowY],
        },

        // ── Position offsets ──
        Top => &PropertyDef {
            id: Top,
            name: "top",
            inherited: false,
            apply: apply_top,
            copy: copy_top,
            longhands: &[],
        },
        Right => &PropertyDef {
            id: Right,
            name: "right",
            inherited: false,
            apply: apply_right,
            copy: copy_right,
            longhands: &[],
        },
        Bottom => &PropertyDef {
            id: Bottom,
            name: "bottom",
            inherited: false,
            apply: apply_bottom,
            copy: copy_bottom,
            longhands: &[],
        },
        Left => &PropertyDef {
            id: Left,
            name: "left",
            inherited: false,
            apply: apply_left,
            copy: copy_left,
            longhands: &[],
        },

        // ── Border ──
        Border => &PropertyDef {
            id: Border,
            name: "border",
            inherited: false,
            apply: apply_border,
            copy: copy_noop,
            longhands: &[
                BorderTopWidth,
                BorderRightWidth,
                BorderBottomWidth,
                BorderLeftWidth,
                BorderTopStyle,
                BorderRightStyle,
                BorderBottomStyle,
                BorderLeftStyle,
                BorderTopColor,
                BorderRightColor,
                BorderBottomColor,
                BorderLeftColor,
                BorderImageSource,
                BorderImageSlice,
                BorderImageWidth,
                BorderImageOutset,
                BorderImageRepeat,
            ],
        },
        BorderWidth => &PropertyDef {
            id: BorderWidth,
            name: "border-width",
            inherited: false,
            apply: apply_border_width,
            copy: copy_noop,
            longhands: &[
                BorderTopWidth,
                BorderRightWidth,
                BorderBottomWidth,
                BorderLeftWidth,
            ],
        },
        BorderStyle => &PropertyDef {
            id: BorderStyle,
            name: "border-style",
            inherited: false,
            apply: apply_border_style_sh,
            copy: copy_noop,
            longhands: &[
                BorderTopStyle,
                BorderRightStyle,
                BorderBottomStyle,
                BorderLeftStyle,
            ],
        },
        BorderColor => &PropertyDef {
            id: BorderColor,
            name: "border-color",
            inherited: false,
            apply: apply_border_color_sh,
            copy: copy_noop,
            longhands: &[
                BorderTopColor,
                BorderRightColor,
                BorderBottomColor,
                BorderLeftColor,
            ],
        },
        BorderTopWidth => &PropertyDef {
            id: BorderTopWidth,
            name: "border-top-width",
            inherited: false,
            apply: apply_border_top_width,
            copy: copy_border_top_width,
            longhands: &[],
        },
        BorderRightWidth => &PropertyDef {
            id: BorderRightWidth,
            name: "border-right-width",
            inherited: false,
            apply: apply_border_right_width,
            copy: copy_border_right_width,
            longhands: &[],
        },
        BorderBottomWidth => &PropertyDef {
            id: BorderBottomWidth,
            name: "border-bottom-width",
            inherited: false,
            apply: apply_border_bottom_width,
            copy: copy_border_bottom_width,
            longhands: &[],
        },
        BorderLeftWidth => &PropertyDef {
            id: BorderLeftWidth,
            name: "border-left-width",
            inherited: false,
            apply: apply_border_left_width,
            copy: copy_border_left_width,
            longhands: &[],
        },
        BorderTopStyle => &PropertyDef {
            id: BorderTopStyle,
            name: "border-top-style",
            inherited: false,
            apply: apply_border_top_style,
            copy: copy_border_top_style,
            longhands: &[],
        },
        BorderRightStyle => &PropertyDef {
            id: BorderRightStyle,
            name: "border-right-style",
            inherited: false,
            apply: apply_border_right_style,
            copy: copy_border_right_style,
            longhands: &[],
        },
        BorderBottomStyle => &PropertyDef {
            id: BorderBottomStyle,
            name: "border-bottom-style",
            inherited: false,
            apply: apply_border_bottom_style,
            copy: copy_border_bottom_style,
            longhands: &[],
        },
        BorderLeftStyle => &PropertyDef {
            id: BorderLeftStyle,
            name: "border-left-style",
            inherited: false,
            apply: apply_border_left_style,
            copy: copy_border_left_style,
            longhands: &[],
        },
        BorderTopColor => &PropertyDef {
            id: BorderTopColor,
            name: "border-top-color",
            inherited: false,
            apply: apply_border_top_color,
            copy: copy_border_top_color,
            longhands: &[],
        },
        BorderRightColor => &PropertyDef {
            id: BorderRightColor,
            name: "border-right-color",
            inherited: false,
            apply: apply_border_right_color,
            copy: copy_border_right_color,
            longhands: &[],
        },
        BorderBottomColor => &PropertyDef {
            id: BorderBottomColor,
            name: "border-bottom-color",
            inherited: false,
            apply: apply_border_bottom_color,
            copy: copy_border_bottom_color,
            longhands: &[],
        },
        BorderLeftColor => &PropertyDef {
            id: BorderLeftColor,
            name: "border-left-color",
            inherited: false,
            apply: apply_border_left_color,
            copy: copy_border_left_color,
            longhands: &[],
        },
        BorderTop => &PropertyDef {
            id: BorderTop,
            name: "border-top",
            inherited: false,
            apply: apply_border_top_sh,
            copy: copy_noop,
            longhands: &[BorderTopWidth, BorderTopStyle, BorderTopColor],
        },
        BorderRight => &PropertyDef {
            id: BorderRight,
            name: "border-right",
            inherited: false,
            apply: apply_border_right_sh,
            copy: copy_noop,
            longhands: &[BorderRightWidth, BorderRightStyle, BorderRightColor],
        },
        BorderBottom => &PropertyDef {
            id: BorderBottom,
            name: "border-bottom",
            inherited: false,
            apply: apply_border_bottom_sh,
            copy: copy_noop,
            longhands: &[BorderBottomWidth, BorderBottomStyle, BorderBottomColor],
        },
        BorderLeft => &PropertyDef {
            id: BorderLeft,
            name: "border-left",
            inherited: false,
            apply: apply_border_left_sh,
            copy: copy_noop,
            longhands: &[BorderLeftWidth, BorderLeftStyle, BorderLeftColor],
        },

        // ── Border radius ──
        BorderRadius => &PropertyDef {
            id: BorderRadius,
            name: "border-radius",
            inherited: false,
            apply: apply_border_radius,
            copy: copy_noop,
            longhands: &[
                BorderTopLeftRadius,
                BorderTopRightRadius,
                BorderBottomRightRadius,
                BorderBottomLeftRadius,
            ],
        },
        BorderTopLeftRadius => &PropertyDef {
            id: BorderTopLeftRadius,
            name: "border-top-left-radius",
            inherited: false,
            apply: apply_border_top_left_radius,
            copy: copy_border_top_left_radius,
            longhands: &[],
        },
        BorderTopRightRadius => &PropertyDef {
            id: BorderTopRightRadius,
            name: "border-top-right-radius",
            inherited: false,
            apply: apply_border_top_right_radius,
            copy: copy_border_top_right_radius,
            longhands: &[],
        },
        BorderBottomLeftRadius => &PropertyDef {
            id: BorderBottomLeftRadius,
            name: "border-bottom-left-radius",
            inherited: false,
            apply: apply_border_bottom_left_radius,
            copy: copy_border_bottom_left_radius,
            longhands: &[],
        },
        BorderBottomRightRadius => &PropertyDef {
            id: BorderBottomRightRadius,
            name: "border-bottom-right-radius",
            inherited: false,
            apply: apply_border_bottom_right_radius,
            copy: copy_border_bottom_right_radius,
            longhands: &[],
        },
        BorderStartStartRadius => &PropertyDef {
            id: BorderStartStartRadius,
            name: "border-start-start-radius",
            inherited: false,
            apply: apply_border_start_start_radius,
            copy: copy_noop,
            longhands: &[],
        },
        BorderStartEndRadius => &PropertyDef {
            id: BorderStartEndRadius,
            name: "border-start-end-radius",
            inherited: false,
            apply: apply_border_start_end_radius,
            copy: copy_noop,
            longhands: &[],
        },
        BorderEndStartRadius => &PropertyDef {
            id: BorderEndStartRadius,
            name: "border-end-start-radius",
            inherited: false,
            apply: apply_border_end_start_radius,
            copy: copy_noop,
            longhands: &[],
        },
        BorderEndEndRadius => &PropertyDef {
            id: BorderEndEndRadius,
            name: "border-end-end-radius",
            inherited: false,
            apply: apply_border_end_end_radius,
            copy: copy_noop,
            longhands: &[],
        },

        BorderImage => &PropertyDef {
            id: BorderImage,
            name: "border-image",
            inherited: false,
            apply: apply_border_image,
            copy: copy_noop,
            longhands: &[
                BorderImageSource,
                BorderImageSlice,
                BorderImageWidth,
                BorderImageOutset,
                BorderImageRepeat,
            ],
        },
        BorderImageSource => &PropertyDef {
            id: BorderImageSource,
            name: "border-image-source",
            inherited: false,
            apply: apply_border_image_source,
            copy: copy_border_image_source,
            longhands: &[],
        },
        BorderImageSlice => &PropertyDef {
            id: BorderImageSlice,
            name: "border-image-slice",
            inherited: false,
            apply: apply_border_image_slice,
            copy: copy_border_image_slice,
            longhands: &[],
        },
        BorderImageWidth => &PropertyDef {
            id: BorderImageWidth,
            name: "border-image-width",
            inherited: false,
            apply: apply_border_image_width,
            copy: copy_border_image_width,
            longhands: &[],
        },
        BorderImageOutset => &PropertyDef {
            id: BorderImageOutset,
            name: "border-image-outset",
            inherited: false,
            apply: apply_border_image_outset,
            copy: copy_border_image_outset,
            longhands: &[],
        },
        BorderImageRepeat => &PropertyDef {
            id: BorderImageRepeat,
            name: "border-image-repeat",
            inherited: false,
            apply: apply_border_image_repeat,
            copy: copy_border_image_repeat,
            longhands: &[],
        },

        // ── Table ──
        BorderCollapse => &PropertyDef {
            id: BorderCollapse,
            name: "border-collapse",
            inherited: true,
            apply: apply_border_collapse,
            copy: copy_border_collapse,
            longhands: &[],
        },
        BorderSpacing => &PropertyDef {
            id: BorderSpacing,
            name: "border-spacing",
            inherited: true,
            apply: apply_border_spacing,
            copy: copy_border_spacing,
            longhands: &[],
        },
        CaptionSide => &PropertyDef {
            id: CaptionSide,
            name: "caption-side",
            inherited: true,
            apply: apply_caption_side,
            copy: copy_caption_side,
            longhands: &[],
        },
        EmptyCells => &PropertyDef {
            id: EmptyCells,
            name: "empty-cells",
            inherited: true,
            apply: apply_empty_cells,
            copy: copy_empty_cells,
            longhands: &[],
        },
        TableLayout => &PropertyDef {
            id: TableLayout,
            name: "table-layout",
            inherited: false,
            apply: apply_table_layout,
            copy: copy_table_layout,
            longhands: &[],
        },

        // ── Vertical align ──
        VerticalAlign => &PropertyDef {
            id: VerticalAlign,
            name: "vertical-align",
            inherited: false,
            apply: apply_vertical_align,
            copy: copy_vertical_align,
            longhands: &[],
        },

        // ── Text decoration ──
        TextDecoration => &PropertyDef {
            id: TextDecoration,
            name: "text-decoration",
            inherited: false,
            apply: apply_text_decoration,
            copy: copy_text_decoration,
            longhands: &[TextDecorationLine, TextDecorationStyle, TextDecorationColor, TextDecorationThickness],
        },
        TextDecorationLine => &PropertyDef {
            id: TextDecorationLine,
            name: "text-decoration-line",
            inherited: false,
            apply: apply_text_decoration_line,
            copy: copy_text_decoration_line,
            longhands: &[],
        },
        TextDecorationColor => &PropertyDef {
            id: TextDecorationColor,
            name: "text-decoration-color",
            inherited: false,
            apply: apply_text_decoration_color,
            copy: copy_text_decoration_color,
            longhands: &[],
        },
        TextDecorationStyle => &PropertyDef {
            id: TextDecorationStyle,
            name: "text-decoration-style",
            inherited: false,
            apply: apply_text_decoration_style_fn,
            copy: copy_text_decoration_style,
            longhands: &[],
        },
        TextDecorationThickness => &PropertyDef {
            id: TextDecorationThickness,
            name: "text-decoration-thickness",
            inherited: false,
            apply: apply_text_decoration_thickness,
            copy: copy_text_decoration_thickness,
            longhands: &[],
        },
        TextBoxTrim => &PropertyDef {
            id: TextBoxTrim,
            name: "text-box-trim",
            inherited: false,
            apply: super::text_box::apply_trim,
            copy: super::text_box::copy_trim,
            longhands: &[],
        },
        TextBoxEdge => &PropertyDef {
            id: TextBoxEdge,
            name: "text-box-edge",
            inherited: true,
            apply: super::text_box::apply_edge,
            copy: super::text_box::copy_edge,
            longhands: &[],
        },
        TextBox => &PropertyDef {
            id: TextBox,
            name: "text-box",
            inherited: false,
            apply: super::text_box::apply_shorthand,
            copy: copy_noop,
            longhands: &[TextBoxTrim, TextBoxEdge],
        },
        TextDecorationSkipSpaces => &PropertyDef {
            id: TextDecorationSkipSpaces,
            name: "text-decoration-skip-spaces",
            inherited: true,
            apply: apply_text_decoration_skip_spaces,
            copy: copy_text_decoration_skip_spaces,
            longhands: &[],
        },
        TextDecorationInset => &PropertyDef {
            id: TextDecorationInset,
            name: "text-decoration-inset",
            inherited: false,
            apply: apply_text_decoration_inset,
            copy: copy_text_decoration_inset,
            longhands: &[],
        },
        TextGroupAlign => &PropertyDef {
            id: TextGroupAlign,
            name: "text-group-align",
            inherited: false,
            apply: apply_text_group_align,
            copy: copy_text_group_align,
            longhands: &[],
        },
        TextDecorationSkipInk => &PropertyDef {
            id: TextDecorationSkipInk,
            name: "text-decoration-skip-ink",
            inherited: true,
            apply: apply_text_decoration_skip_ink,
            copy: copy_text_decoration_skip_ink,
            longhands: &[],
        },
        TextDecorationFill => &PropertyDef {
            id: TextDecorationFill,
            name: "text-decoration-fill",
            inherited: false,
            apply: apply_text_decoration_fill,
            copy: copy_text_decoration_fill,
            longhands: &[],
        },
        TextDecorationStroke => &PropertyDef {
            id: TextDecorationStroke,
            name: "text-decoration-stroke",
            inherited: false,
            apply: apply_text_decoration_stroke,
            copy: copy_text_decoration_stroke,
            longhands: &[],
        },
        TextEmphasis => &PropertyDef {
            id: TextEmphasis,
            name: "text-emphasis",
            inherited: true,
            apply: apply_text_emphasis,
            copy: copy_noop,
            longhands: &[TextEmphasisStyle, TextEmphasisColor],
        },
        TextEmphasisStyle => &PropertyDef {
            id: TextEmphasisStyle,
            name: "text-emphasis-style",
            inherited: true,
            apply: apply_text_emphasis_style,
            copy: copy_text_emphasis_style,
            longhands: &[],
        },
        TextEmphasisColor => &PropertyDef {
            id: TextEmphasisColor,
            name: "text-emphasis-color",
            inherited: true,
            apply: apply_text_emphasis_color,
            copy: copy_text_emphasis_color,
            longhands: &[],
        },
        WebkitTextStroke => &PropertyDef {
            id: WebkitTextStroke,
            name: "-webkit-text-stroke",
            inherited: true,
            apply: super::text_stroke::apply_stroke,
            copy: copy_noop,
            longhands: &[WebkitTextStrokeWidth, WebkitTextStrokeColor],
        },
        WebkitTextStrokeWidth => &PropertyDef {
            id: WebkitTextStrokeWidth,
            name: "-webkit-text-stroke-width",
            inherited: true,
            apply: super::text_stroke::apply_width,
            copy: super::text_stroke::copy_width,
            longhands: &[],
        },
        WebkitTextStrokeColor => &PropertyDef {
            id: WebkitTextStrokeColor,
            name: "-webkit-text-stroke-color",
            inherited: true,
            apply: super::text_stroke::apply_stroke_color,
            copy: super::text_stroke::copy_stroke_color,
            longhands: &[],
        },
        WebkitTextFillColor => &PropertyDef {
            id: WebkitTextFillColor,
            name: "-webkit-text-fill-color",
            inherited: true,
            apply: super::text_stroke::apply_fill_color,
            copy: super::text_stroke::copy_fill_color,
            longhands: &[],
        },
        TextEmphasisPosition => &PropertyDef {
            id: TextEmphasisPosition,
            name: "text-emphasis-position",
            inherited: true,
            apply: apply_text_emphasis_position,
            copy: copy_text_emphasis_position,
            longhands: &[],
        },
        RubyPosition => &PropertyDef {
            id: RubyPosition,
            name: "ruby-position",
            inherited: true,
            apply: apply_ruby_position,
            copy: copy_ruby_position,
            longhands: &[],
        },
        RubyAlign => &PropertyDef {
            id: RubyAlign,
            name: "ruby-align",
            inherited: true,
            apply: apply_ruby_align,
            copy: copy_ruby_align,
            longhands: &[],
        },
        RubyOverhang => &PropertyDef {
            id: RubyOverhang,
            name: "ruby-overhang",
            inherited: true,
            apply: apply_ruby_overhang,
            copy: copy_ruby_overhang,
            longhands: &[],
        },
        TextJustify => &PropertyDef {
            id: TextJustify,
            name: "text-justify",
            inherited: true,
            apply: apply_text_justify,
            copy: copy_text_justify,
            longhands: &[],
        },
        LineBreak => &PropertyDef {
            id: LineBreak,
            name: "line-break",
            inherited: true,
            apply: apply_line_break,
            copy: copy_line_break,
            longhands: &[],
        },
        TextRendering => &PropertyDef {
            id: TextRendering,
            name: "text-rendering",
            inherited: true,
            apply: apply_text_rendering,
            copy: copy_text_rendering,
            longhands: &[],
        },
        TextAutospace => &PropertyDef {
            id: TextAutospace,
            name: "text-autospace",
            inherited: true,
            apply: apply_text_autospace,
            copy: copy_text_autospace,
            longhands: &[],
        },
        TextSpacingTrim => &PropertyDef {
            id: TextSpacingTrim,
            name: "text-spacing-trim",
            inherited: true,
            apply: apply_text_spacing_trim,
            copy: copy_text_spacing_trim,
            longhands: &[],
        },
        HyphenateCharacter => &PropertyDef {
            id: HyphenateCharacter,
            name: "hyphenate-character",
            inherited: true,
            apply: apply_hyphenate_character,
            copy: copy_hyphenate_character,
            longhands: &[],
        },
        HyphenateLimitChars => &PropertyDef {
            id: HyphenateLimitChars,
            name: "hyphenate-limit-chars",
            inherited: true,
            apply: apply_hyphenate_limit_chars,
            copy: copy_hyphenate_limit_chars,
            longhands: &[],
        },
        HangingPunctuation => &PropertyDef {
            id: HangingPunctuation,
            name: "hanging-punctuation",
            inherited: true,
            apply: apply_hanging_punctuation,
            copy: copy_hanging_punctuation,
            longhands: &[],
        },
        WordSpaceTransform => &PropertyDef {
            id: WordSpaceTransform,
            name: "word-space-transform",
            inherited: true,
            apply: apply_word_space_transform,
            copy: copy_word_space_transform,
            longhands: &[],
        },
        TextFit => &PropertyDef {
            id: TextFit,
            name: "text-fit",
            inherited: true,
            apply: apply_text_fit,
            copy: copy_text_fit,
            longhands: &[],
        },
        TextUnderlineOffset => &PropertyDef {
            id: TextUnderlineOffset,
            name: "text-underline-offset",
            inherited: true,
            apply: apply_text_underline_offset,
            copy: copy_text_underline_offset,
            longhands: &[],
        },
        TextUnderlinePosition => &PropertyDef {
            id: TextUnderlinePosition,
            name: "text-underline-position",
            inherited: true,
            apply: apply_text_underline_position,
            copy: copy_text_underline_position,
            longhands: &[],
        },
        TextWrap => &PropertyDef {
            id: TextWrap,
            name: "text-wrap",
            inherited: true,
            apply: apply_text_wrap,
            copy: copy_text_wrap,
            longhands: &[TextWrapMode, TextWrapStyle],
        },
        TextWrapMode => &PropertyDef {
            id: TextWrapMode,
            name: "text-wrap-mode",
            inherited: true,
            apply: apply_text_wrap_mode,
            copy: copy_text_wrap_mode,
            longhands: &[],
        },
        TextWrapStyle => &PropertyDef {
            id: TextWrapStyle,
            name: "text-wrap-style",
            inherited: true,
            apply: apply_text_wrap_style,
            copy: copy_text_wrap_style,
            longhands: &[],
        },
        TextOverflow => &PropertyDef {
            id: TextOverflow,
            name: "text-overflow",
            inherited: false,
            apply: apply_text_overflow,
            copy: copy_text_overflow,
            longhands: &[],
        },
        TextShadow => &PropertyDef {
            id: TextShadow,
            name: "text-shadow",
            inherited: true,
            apply: apply_text_shadow,
            copy: copy_text_shadow,
            longhands: &[],
        },

        // ── Word / overflow-wrap ──
        WordBreak => &PropertyDef {
            id: WordBreak,
            name: "word-break",
            inherited: true,
            apply: apply_word_break,
            copy: copy_word_break,
            longhands: &[],
        },
        OverflowWrap => &PropertyDef {
            id: OverflowWrap,
            name: "overflow-wrap",
            inherited: true,
            apply: apply_overflow_wrap,
            copy: copy_overflow_wrap,
            longhands: &[],
        },
        WordWrap => &PropertyDef {
            id: WordWrap,
            name: "word-wrap",
            inherited: true,
            apply: apply_overflow_wrap,
            copy: copy_overflow_wrap,
            // Legacy alias shares one cascade/transition leaf, not two states.
            longhands: &[OverflowWrap],
        },

        // ── List style ──
        ListStyleType => &PropertyDef {
            id: ListStyleType,
            name: "list-style-type",
            inherited: true,
            apply: apply_list_style_type,
            copy: copy_list_style_type,
            longhands: &[],
        },
        ListStylePosition => &PropertyDef {
            id: ListStylePosition,
            name: "list-style-position",
            inherited: true,
            apply: apply_list_style_position,
            copy: copy_list_style_position,
            longhands: &[],
        },
        ListStyleImage => &PropertyDef {
            id: ListStyleImage,
            name: "list-style-image",
            inherited: true,
            apply: apply_list_style_image,
            copy: copy_list_style_image,
            longhands: &[],
        },
        ListStyle => &PropertyDef {
            id: ListStyle,
            name: "list-style",
            inherited: true,
            apply: apply_list_style,
            copy: copy_noop,
            longhands: &[ListStyleType, ListStylePosition, ListStyleImage],
        },

        // ── Flexbox ──
        FlexDirection => &PropertyDef {
            id: FlexDirection,
            name: "flex-direction",
            inherited: false,
            apply: apply_flex_direction,
            copy: copy_flex_direction,
            longhands: &[],
        },
        FlexWrap => &PropertyDef {
            id: FlexWrap,
            name: "flex-wrap",
            inherited: false,
            apply: apply_flex_wrap,
            copy: copy_flex_wrap,
            longhands: &[],
        },
        FlexGrow => &PropertyDef {
            id: FlexGrow,
            name: "flex-grow",
            inherited: false,
            apply: apply_flex_grow,
            copy: copy_flex_grow,
            longhands: &[],
        },
        FlexShrink => &PropertyDef {
            id: FlexShrink,
            name: "flex-shrink",
            inherited: false,
            apply: apply_flex_shrink,
            copy: copy_flex_shrink,
            longhands: &[],
        },
        FlexBasis => &PropertyDef {
            id: FlexBasis,
            name: "flex-basis",
            inherited: false,
            apply: apply_flex_basis,
            copy: copy_flex_basis,
            longhands: &[],
        },
        Flex => &PropertyDef {
            id: Flex,
            name: "flex",
            inherited: false,
            apply: apply_flex,
            copy: copy_noop,
            longhands: &[FlexGrow, FlexShrink, FlexBasis],
        },
        FlexFlow => &PropertyDef {
            id: FlexFlow,
            name: "flex-flow",
            inherited: false,
            apply: apply_flex_flow,
            copy: copy_noop,
            longhands: &[FlexDirection, FlexWrap],
        },
        FlexLineCount => &PropertyDef {
            id: FlexLineCount,
            name: "flex-line-count",
            inherited: false,
            apply: apply_flex_line_count,
            copy: copy_flex_line_count,
            longhands: &[],
        },
        Order => &PropertyDef {
            id: Order,
            name: "order",
            inherited: false,
            apply: apply_order,
            copy: copy_order,
            longhands: &[],
        },
        JustifyContent => &PropertyDef {
            id: JustifyContent,
            name: "justify-content",
            inherited: false,
            apply: apply_justify_content,
            copy: copy_justify_content,
            longhands: &[],
        },
        AlignItems => &PropertyDef {
            id: AlignItems,
            name: "align-items",
            inherited: false,
            apply: apply_align_items,
            copy: copy_align_items,
            longhands: &[],
        },
        AlignSelf => &PropertyDef {
            id: AlignSelf,
            name: "align-self",
            inherited: false,
            apply: apply_align_self,
            copy: copy_align_self,
            longhands: &[],
        },
        AlignContent => &PropertyDef {
            id: AlignContent,
            name: "align-content",
            inherited: false,
            apply: apply_align_content,
            copy: copy_align_content,
            longhands: &[],
        },
        JustifyItems => &PropertyDef {
            id: JustifyItems,
            name: "justify-items",
            inherited: false,
            apply: apply_justify_items,
            copy: copy_justify_items,
            longhands: &[],
        },
        JustifySelf => &PropertyDef {
            id: JustifySelf,
            name: "justify-self",
            inherited: false,
            apply: apply_justify_self,
            copy: copy_justify_self,
            longhands: &[],
        },
        Gap => &PropertyDef {
            id: Gap,
            name: "gap",
            inherited: false,
            apply: apply_gap,
            copy: copy_noop,
            longhands: &[RowGap, ColumnGap],
        },
        RowGap => &PropertyDef {
            id: RowGap,
            name: "row-gap",
            inherited: false,
            apply: apply_row_gap,
            copy: copy_row_gap,
            longhands: &[],
        },
        ColumnGap => &PropertyDef {
            id: ColumnGap,
            name: "column-gap",
            inherited: false,
            apply: apply_column_gap,
            copy: copy_column_gap,
            longhands: &[],
        },

        // ── Grid ──
        GridTemplateColumns => &PropertyDef {
            id: GridTemplateColumns,
            name: "grid-template-columns",
            inherited: false,
            apply: apply_grid_template_columns,
            copy: copy_grid_template_columns,
            longhands: &[],
        },
        GridTemplateRows => &PropertyDef {
            id: GridTemplateRows,
            name: "grid-template-rows",
            inherited: false,
            apply: apply_grid_template_rows,
            copy: copy_grid_template_rows,
            longhands: &[],
        },
        GridTemplateAreas => &PropertyDef {
            id: GridTemplateAreas,
            name: "grid-template-areas",
            inherited: false,
            apply: apply_grid_template_areas,
            copy: copy_grid_template_areas,
            longhands: &[],
        },
        GridAutoColumns => &PropertyDef {
            id: GridAutoColumns,
            name: "grid-auto-columns",
            inherited: false,
            apply: apply_grid_auto_columns,
            copy: copy_grid_auto_columns,
            longhands: &[],
        },
        GridAutoRows => &PropertyDef {
            id: GridAutoRows,
            name: "grid-auto-rows",
            inherited: false,
            apply: apply_grid_auto_rows,
            copy: copy_grid_auto_rows,
            longhands: &[],
        },
        GridAutoFlow => &PropertyDef {
            id: GridAutoFlow,
            name: "grid-auto-flow",
            inherited: false,
            apply: apply_grid_auto_flow,
            copy: copy_grid_auto_flow,
            longhands: &[],
        },
        GridColumn => &PropertyDef {
            id: GridColumn,
            name: "grid-column",
            inherited: false,
            apply: apply_grid_column,
            copy: copy_noop,
            longhands: &[GridColumnStart, GridColumnEnd],
        },
        GridRow => &PropertyDef {
            id: GridRow,
            name: "grid-row",
            inherited: false,
            apply: apply_grid_row,
            copy: copy_noop,
            longhands: &[GridRowStart, GridRowEnd],
        },
        GridColumnStart => &PropertyDef {
            id: GridColumnStart,
            name: "grid-column-start",
            inherited: false,
            apply: apply_grid_column_start,
            copy: copy_grid_column_start,
            longhands: &[],
        },
        GridColumnEnd => &PropertyDef {
            id: GridColumnEnd,
            name: "grid-column-end",
            inherited: false,
            apply: apply_grid_column_end,
            copy: copy_grid_column_end,
            longhands: &[],
        },
        GridRowStart => &PropertyDef {
            id: GridRowStart,
            name: "grid-row-start",
            inherited: false,
            apply: apply_grid_row_start,
            copy: copy_grid_row_start,
            longhands: &[],
        },
        GridRowEnd => &PropertyDef {
            id: GridRowEnd,
            name: "grid-row-end",
            inherited: false,
            apply: apply_grid_row_end,
            copy: copy_grid_row_end,
            longhands: &[],
        },
        GridArea => &PropertyDef {
            id: GridArea,
            name: "grid-area",
            inherited: false,
            apply: apply_grid_area,
            copy: copy_noop,
            longhands: &[GridRowStart, GridColumnStart, GridRowEnd, GridColumnEnd],
        },
        GridTemplate => &PropertyDef {
            id: GridTemplate,
            name: "grid-template",
            inherited: false,
            apply: apply_grid_template,
            copy: copy_noop,
            longhands: &[GridTemplateRows, GridTemplateColumns, GridTemplateAreas],
        },
        Grid => &PropertyDef {
            id: Grid,
            name: "grid",
            inherited: false,
            apply: apply_grid,
            copy: copy_noop,
            longhands: &[GridTemplateRows, GridTemplateColumns, GridTemplateAreas,
                GridAutoRows, GridAutoColumns, GridAutoFlow],
        },

        FlowTolerance => &PropertyDef {
            id: FlowTolerance,
            name: "flow-tolerance",
            inherited: false,
            apply: apply_flow_tolerance,
            copy: copy_flow_tolerance,
            longhands: &[],
        },
        BlockStepSize => &PropertyDef {
            id: BlockStepSize,
            name: "block-step-size",
            inherited: false,
            apply: super::rhythm::apply_size,
            copy: super::rhythm::copy_size,
            longhands: &[],
        },
        BlockStepInsert => &PropertyDef {
            id: BlockStepInsert,
            name: "block-step-insert",
            inherited: false,
            apply: super::rhythm::apply_insert,
            copy: super::rhythm::copy_insert,
            longhands: &[],
        },
        BlockStepAlign => &PropertyDef {
            id: BlockStepAlign,
            name: "block-step-align",
            inherited: false,
            apply: super::rhythm::apply_align,
            copy: super::rhythm::copy_align,
            longhands: &[],
        },
        BlockStepRound => &PropertyDef {
            id: BlockStepRound,
            name: "block-step-round",
            inherited: false,
            apply: super::rhythm::apply_round,
            copy: super::rhythm::copy_round,
            longhands: &[],
        },
        BlockStep => &PropertyDef {
            id: BlockStep,
            name: "block-step",
            inherited: false,
            apply: super::rhythm::apply_shorthand,
            copy: copy_noop,
            longhands: &[BlockStepSize, BlockStepInsert, BlockStepAlign, BlockStepRound],
        },
        GridLanesDirection => &PropertyDef {
            id: GridLanesDirection,
            name: "grid-lanes-direction",
            inherited: false,
            apply: apply_grid_lanes_direction,
            copy: copy_grid_lanes_direction,
            longhands: &[],
        },
        GridLanesPack => &PropertyDef {
            id: GridLanesPack,
            name: "grid-lanes-pack",
            inherited: false,
            apply: apply_grid_lanes_pack,
            copy: copy_grid_lanes_pack,
            longhands: &[],
        },

        // ── Background ──
        Background => &PropertyDef {
            id: Background,
            name: "background",
            inherited: false,
            apply: apply_background,
            copy: copy_noop,
            longhands: &[
                BackgroundColor,
                BackgroundImage,
                BackgroundPosition,
                BackgroundSize,
                BackgroundRepeat,
                BackgroundAttachment,
                BackgroundOrigin,
                BackgroundClip,
            ],
        },
        BackgroundImage => &PropertyDef {
            id: BackgroundImage,
            name: "background-image",
            inherited: false,
            apply: apply_background_image,
            copy: copy_background_image,
            longhands: &[],
        },
        BackgroundSize => &PropertyDef {
            id: BackgroundSize,
            name: "background-size",
            inherited: false,
            apply: apply_background_size,
            copy: copy_background_size,
            longhands: &[],
        },
        BackgroundPosition => &PropertyDef {
            id: BackgroundPosition,
            name: "background-position",
            inherited: false,
            apply: apply_background_position,
            copy: copy_background_position,
            longhands: &[BackgroundPositionX, BackgroundPositionY],
        },
        BackgroundPositionX => &PropertyDef {
            id: BackgroundPositionX,
            name: "background-position-x",
            inherited: false,
            apply: apply_background_position_x,
            copy: copy_background_position,
            longhands: &[],
        },
        BackgroundPositionY => &PropertyDef {
            id: BackgroundPositionY,
            name: "background-position-y",
            inherited: false,
            apply: apply_background_position_y,
            copy: copy_background_position,
            longhands: &[],
        },
        BackgroundRepeat => &PropertyDef {
            id: BackgroundRepeat,
            name: "background-repeat",
            inherited: false,
            apply: apply_background_repeat,
            copy: copy_background_repeat,
            longhands: &[],
        },
        BackgroundClip => &PropertyDef {
            id: BackgroundClip,
            name: "background-clip",
            inherited: false,
            apply: apply_background_clip,
            copy: copy_background_clip,
            longhands: &[],
        },
        BackgroundOrigin => &PropertyDef {
            id: BackgroundOrigin,
            name: "background-origin",
            inherited: false,
            apply: apply_background_origin,
            copy: copy_background_origin,
            longhands: &[],
        },
        BackgroundAttachment => &PropertyDef {
            id: BackgroundAttachment,
            name: "background-attachment",
            inherited: false,
            apply: apply_background_attachment,
            copy: copy_background_attachment,
            longhands: &[],
        },
        BackgroundBlendMode => &PropertyDef {
            id: BackgroundBlendMode,
            name: "background-blend-mode",
            inherited: false,
            apply: apply_background_blend_mode,
            copy: copy_background_blend_mode,
            longhands: &[],
        },

        // ── Mask ──
        Mask => &PropertyDef {
            id: Mask,
            name: "mask",
            inherited: false,
            apply: apply_mask,
            copy: copy_noop,
            longhands: &[
                MaskImage,
                MaskMode,
                MaskRepeat,
                MaskPosition,
                MaskSize,
                MaskClip,
                MaskOrigin,
                MaskComposite,
            ],
        },
        MaskImage => &PropertyDef {
            id: MaskImage,
            name: "mask-image",
            inherited: false,
            apply: apply_mask_image,
            copy: copy_mask_image,
            longhands: &[],
        },
        SvgX => &PropertyDef {
            id: SvgX,
            name: "x",
            inherited: false,
            apply: apply_svg_geometry_x,
            copy: copy_svg_geometry_x,
            longhands: &[],
        },
        SvgY => &PropertyDef {
            id: SvgY,
            name: "y",
            inherited: false,
            apply: apply_svg_geometry_y,
            copy: copy_svg_geometry_y,
            longhands: &[],
        },
        SvgCx => &PropertyDef {
            id: SvgCx,
            name: "cx",
            inherited: false,
            apply: apply_svg_geometry_cx,
            copy: copy_svg_geometry_cx,
            longhands: &[],
        },
        SvgCy => &PropertyDef {
            id: SvgCy,
            name: "cy",
            inherited: false,
            apply: apply_svg_geometry_cy,
            copy: copy_svg_geometry_cy,
            longhands: &[],
        },
        SvgR => &PropertyDef {
            id: SvgR,
            name: "r",
            inherited: false,
            apply: apply_svg_geometry_r,
            copy: copy_svg_geometry_r,
            longhands: &[],
        },
        SvgRx => &PropertyDef {
            id: SvgRx,
            name: "rx",
            inherited: false,
            apply: apply_svg_geometry_rx,
            copy: copy_svg_geometry_rx,
            longhands: &[],
        },
        SvgRy => &PropertyDef {
            id: SvgRy,
            name: "ry",
            inherited: false,
            apply: apply_svg_geometry_ry,
            copy: copy_svg_geometry_ry,
            longhands: &[],
        },
        MaskMode => &PropertyDef {
            id: MaskMode,
            name: "mask-mode",
            inherited: false,
            apply: apply_mask_mode,
            copy: copy_mask_mode,
            longhands: &[],
        },
        MaskRepeat => &PropertyDef {
            id: MaskRepeat,
            name: "mask-repeat",
            inherited: false,
            apply: apply_mask_repeat,
            copy: copy_mask_repeat,
            longhands: &[],
        },
        MaskPosition => &PropertyDef {
            id: MaskPosition,
            name: "mask-position",
            inherited: false,
            apply: apply_mask_position,
            copy: copy_mask_position,
            longhands: &[],
        },
        MaskSize => &PropertyDef {
            id: MaskSize,
            name: "mask-size",
            inherited: false,
            apply: apply_mask_size,
            copy: copy_mask_size,
            longhands: &[],
        },
        MaskClip => &PropertyDef {
            id: MaskClip,
            name: "mask-clip",
            inherited: false,
            apply: apply_mask_clip,
            copy: copy_mask_clip,
            longhands: &[],
        },
        MaskOrigin => &PropertyDef {
            id: MaskOrigin,
            name: "mask-origin",
            inherited: false,
            apply: apply_mask_origin,
            copy: copy_mask_origin,
            longhands: &[],
        },
        MaskComposite => &PropertyDef {
            id: MaskComposite,
            name: "mask-composite",
            inherited: false,
            apply: apply_mask_composite,
            copy: copy_mask_composite,
            longhands: &[],
        },

        // ── Outline ──
        Outline => &PropertyDef {
            id: Outline,
            name: "outline",
            inherited: false,
            apply: apply_outline,
            copy: copy_noop,
            longhands: &[OutlineWidth, OutlineStyle, OutlineColor],
        },
        OutlineStyle => &PropertyDef {
            id: OutlineStyle,
            name: "outline-style",
            inherited: false,
            apply: apply_outline_style,
            copy: copy_outline_style,
            longhands: &[],
        },
        OutlineColor => &PropertyDef {
            id: OutlineColor,
            name: "outline-color",
            inherited: false,
            apply: apply_outline_color,
            copy: copy_outline_color,
            longhands: &[],
        },
        OutlineWidth => &PropertyDef {
            id: OutlineWidth,
            name: "outline-width",
            inherited: false,
            apply: apply_outline_width,
            copy: copy_outline_width,
            longhands: &[],
        },
        OutlineOffset => &PropertyDef {
            id: OutlineOffset,
            name: "outline-offset",
            inherited: false,
            apply: apply_outline_offset,
            copy: copy_outline_offset,
            longhands: &[],
        },

        // ── Box shadow ──
        BoxShadow => &PropertyDef {
            id: BoxShadow,
            name: "box-shadow",
            inherited: false,
            apply: apply_box_shadow,
            copy: copy_box_shadow,
            longhands: &[],
        },

        // ── Pointer events ──
        PointerEvents => &PropertyDef {
            id: PointerEvents,
            name: "pointer-events",
            inherited: true,
            apply: apply_pointer_events,
            copy: copy_pointer_events,
            longhands: &[],
        },

        // ── User interaction ──
        UserSelect => &PropertyDef {
            id: UserSelect,
            name: "user-select",
            inherited: false,
            apply: apply_user_select,
            copy: copy_user_select,
            longhands: &[],
        },
        Resize => &PropertyDef {
            id: Resize,
            name: "resize",
            inherited: false,
            apply: apply_resize,
            copy: copy_resize,
            longhands: &[],
        },

        // ── Object fit/position ──
        ObjectFit => &PropertyDef {
            id: ObjectFit,
            name: "object-fit",
            inherited: false,
            apply: apply_object_fit,
            copy: copy_object_fit,
            longhands: &[],
        },
        ObjectPosition => &PropertyDef {
            id: ObjectPosition,
            name: "object-position",
            inherited: false,
            apply: apply_object_position,
            copy: copy_object_position,
            longhands: &[],
        },
        ObjectViewBox => &PropertyDef {
            id: ObjectViewBox,
            name: "object-view-box",
            inherited: false,
            apply: apply_object_view_box,
            copy: copy_object_view_box,
            longhands: &[],
        },
        LinkParameters => &PropertyDef {
            id: LinkParameters,
            name: "link-parameters",
            inherited: false,
            apply: apply_link_parameters,
            copy: copy_link_parameters,
            longhands: &[],
        },
        AspectRatio => &PropertyDef {
            id: AspectRatio,
            name: "aspect-ratio",
            inherited: false,
            apply: apply_aspect_ratio,
            copy: copy_aspect_ratio,
            longhands: &[],
        },

        // ── Transform / filter ──
        Transform => &PropertyDef {
            id: Transform,
            name: "transform",
            inherited: false,
            apply: apply_transform,
            copy: copy_transform,
            longhands: &[],
        },
        TransformBox => &PropertyDef {
            id: TransformBox,
            name: "transform-box",
            inherited: false,
            apply: apply_transform_box,
            copy: copy_transform_box,
            longhands: &[],
        },
        TransformOrigin => &PropertyDef {
            id: TransformOrigin,
            name: "transform-origin",
            inherited: false,
            apply: apply_transform_origin,
            copy: copy_transform_origin,
            longhands: &[],
        },
        Filter => &PropertyDef {
            id: Filter,
            name: "filter",
            inherited: false,
            apply: apply_filter,
            copy: copy_filter,
            longhands: &[],
        },
        BackdropFilter => &PropertyDef {
            id: BackdropFilter,
            name: "backdrop-filter",
            inherited: false,
            apply: apply_backdrop_filter,
            copy: copy_backdrop_filter,
            longhands: &[],
        },
        // Accepted but not implemented
        TransformStyle => &PropertyDef {
            id: TransformStyle,
            name: "transform-style",
            inherited: false,
            apply: apply_transform_style_3d,
            copy: copy_transform_style_3d,
            longhands: &[],
        },
        Perspective => &PropertyDef {
            id: Perspective,
            name: "perspective",
            inherited: false,
            apply: apply_perspective,
            copy: copy_perspective,
            longhands: &[],
        },
        PerspectiveOrigin => &PropertyDef {
            id: PerspectiveOrigin,
            name: "perspective-origin",
            inherited: false,
            apply: apply_perspective_origin,
            copy: copy_perspective_origin,
            longhands: &[],
        },
        BackfaceVisibility => &PropertyDef {
            id: BackfaceVisibility,
            name: "backface-visibility",
            inherited: false,
            apply: apply_backface_visibility,
            copy: copy_backface_visibility,
            longhands: &[],
        },

        // ── Transition / animation ──
        Transition => &PropertyDef {
            id: Transition,
            name: "transition",
            inherited: false,
            apply: apply_transition,
            copy: copy_transition,
            longhands: &[],
        },
        TransitionProperty => &PropertyDef {
            id: TransitionProperty,
            name: "transition-property",
            inherited: false,
            apply: apply_transition_property,
            copy: copy_transition_property,
            longhands: &[],
        },
        TransitionDuration => &PropertyDef {
            id: TransitionDuration,
            name: "transition-duration",
            inherited: false,
            apply: apply_transition_duration,
            copy: copy_transition_duration,
            longhands: &[],
        },
        TransitionTimingFunction => &PropertyDef {
            id: TransitionTimingFunction,
            name: "transition-timing-function",
            inherited: false,
            apply: apply_transition_timing_function,
            copy: copy_transition_timing_function,
            longhands: &[],
        },
        TransitionDelay => &PropertyDef {
            id: TransitionDelay,
            name: "transition-delay",
            inherited: false,
            apply: apply_transition_delay,
            copy: copy_transition_delay,
            longhands: &[],
        },
        TransitionBehavior => &PropertyDef {
            id: TransitionBehavior,
            name: "transition-behavior",
            inherited: false,
            apply: apply_transition_behavior,
            copy: copy_transition_behavior,
            longhands: &[],
        },
        Animation => &PropertyDef {
            id: Animation,
            name: "animation",
            inherited: false,
            apply: apply_animation,
            copy: copy_animation,
            longhands: &[],
        },
        AnimationName => &PropertyDef {
            id: AnimationName,
            name: "animation-name",
            inherited: false,
            apply: apply_animation_name,
            copy: copy_animation_name,
            longhands: &[],
        },
        AnimationDuration => &PropertyDef {
            id: AnimationDuration,
            name: "animation-duration",
            inherited: false,
            apply: apply_animation_duration,
            copy: copy_animation_duration,
            longhands: &[],
        },
        AnimationTimingFunction => &PropertyDef {
            id: AnimationTimingFunction,
            name: "animation-timing-function",
            inherited: false,
            apply: apply_animation_timing_function,
            copy: copy_animation_timing_function,
            longhands: &[],
        },
        AnimationDelay => &PropertyDef {
            id: AnimationDelay,
            name: "animation-delay",
            inherited: false,
            apply: apply_animation_delay,
            copy: copy_animation_delay,
            longhands: &[],
        },
        AnimationIterationCount => &PropertyDef {
            id: AnimationIterationCount,
            name: "animation-iteration-count",
            inherited: false,
            apply: apply_animation_iteration_count,
            copy: copy_animation_iteration_count,
            longhands: &[],
        },
        AnimationDirection => &PropertyDef {
            id: AnimationDirection,
            name: "animation-direction",
            inherited: false,
            apply: apply_animation_direction,
            copy: copy_animation_direction,
            longhands: &[],
        },
        AnimationFillMode => &PropertyDef {
            id: AnimationFillMode,
            name: "animation-fill-mode",
            inherited: false,
            apply: apply_animation_fill_mode,
            copy: copy_animation_fill_mode,
            longhands: &[],
        },
        AnimationPlayState => &PropertyDef {
            id: AnimationPlayState,
            name: "animation-play-state",
            inherited: false,
            apply: apply_animation_play_state,
            copy: copy_animation_play_state,
            longhands: &[],
        },
        AnimationComposition => &PropertyDef {
            id: AnimationComposition,
            name: "animation-composition",
            inherited: false,
            apply: apply_animation_composition,
            copy: copy_animation_composition,
            longhands: &[],
        },
        AnimationTimeline => &PropertyDef {
            id: AnimationTimeline,
            name: "animation-timeline",
            inherited: false,
            apply: apply_animation_timeline,
            copy: copy_animation_timeline,
            longhands: &[],
        },
        WillChange => &PropertyDef {
            id: WillChange,
            name: "will-change",
            inherited: false,
            apply: apply_will_change,
            copy: copy_will_change,
            longhands: &[],
        },

        // ── Unicode-bidi & writing ──
        UnicodeBidi => &PropertyDef {
            id: UnicodeBidi,
            name: "unicode-bidi",
            inherited: false,
            apply: apply_unicode_bidi,
            copy: copy_unicode_bidi,
            longhands: &[],
        },
        WritingMode => &PropertyDef {
            id: WritingMode,
            name: "writing-mode",
            inherited: true,
            apply: apply_writing_mode,
            copy: copy_writing_mode,
            longhands: &[],
        },
        TextOrientation => &PropertyDef {
            id: TextOrientation,
            name: "text-orientation",
            inherited: true,
            apply: apply_text_orientation,
            copy: copy_text_orientation,
            longhands: &[],
        },
        TextCombineUpright => &PropertyDef {
            id: TextCombineUpright,
            name: "text-combine-upright",
            inherited: true,
            apply: apply_text_combine_upright,
            copy: copy_text_combine_upright,
            longhands: &[],
        },

        // ── Hyphens / tab-size / text extras ──
        TabSize => &PropertyDef {
            id: TabSize,
            name: "tab-size",
            inherited: true,
            apply: apply_tab_size,
            copy: copy_tab_size,
            longhands: &[],
        },
        Hyphens => &PropertyDef {
            id: Hyphens,
            name: "hyphens",
            inherited: true,
            apply: apply_hyphens,
            copy: copy_hyphens,
            longhands: &[],
        },
        Widows => &PropertyDef {
            id: Widows,
            name: "widows",
            inherited: true,
            apply: apply_widows,
            copy: copy_widows,
            longhands: &[],
        },
        Orphans => &PropertyDef {
            id: Orphans,
            name: "orphans",
            inherited: true,
            apply: apply_orphans,
            copy: copy_orphans,
            longhands: &[],
        },

        // ── Scrollbar & caret ──
        ScrollbarColor => &PropertyDef {
            id: ScrollbarColor,
            name: "scrollbar-color",
            // css-scrollbars-1 §2: inherited (WPT `scrollbar-color-008..011`).
            inherited: true,
            apply: apply_scrollbar_color,
            copy: copy_scrollbar_color,
            longhands: &[],
        },
        ScrollbarWidth => &PropertyDef {
            id: ScrollbarWidth,
            name: "scrollbar-width",
            inherited: false,
            apply: apply_scrollbar_width,
            copy: copy_scrollbar_width,
            longhands: &[],
        },
        ScrollbarGutter => &PropertyDef {
            id: ScrollbarGutter,
            name: "scrollbar-gutter",
            inherited: false,
            apply: apply_scrollbar_gutter,
            copy: copy_scrollbar_gutter,
            longhands: &[],
        },
        ScrollTimeline => &PropertyDef {
            id: ScrollTimeline,
            name: "scroll-timeline",
            inherited: false,
            apply: apply_scroll_timeline,
            copy: copy_scroll_timeline,
            longhands: &[],
        },
        AnimationRange => &PropertyDef {
            id: AnimationRange,
            name: "animation-range",
            inherited: false,
            apply: apply_animation_range,
            copy: copy_animation_range,
            longhands: &[AnimationRangeStart, AnimationRangeEnd],
        },
        AnimationRangeStart => &PropertyDef {
            id: AnimationRangeStart,
            name: "animation-range-start",
            inherited: false,
            apply: apply_animation_range_start,
            copy: copy_animation_range_start,
            longhands: &[],
        },
        AnimationRangeEnd => &PropertyDef {
            id: AnimationRangeEnd,
            name: "animation-range-end",
            inherited: false,
            apply: apply_animation_range_end,
            copy: copy_animation_range_end,
            longhands: &[],
        },
        ScrollTimelineName => &PropertyDef {
            id: ScrollTimelineName,
            name: "scroll-timeline-name",
            inherited: false,
            apply: apply_scroll_timeline_name,
            copy: copy_scroll_timeline_name,
            longhands: &[],
        },
        ScrollTimelineAxis => &PropertyDef {
            id: ScrollTimelineAxis,
            name: "scroll-timeline-axis",
            inherited: false,
            apply: apply_scroll_timeline_axis,
            copy: copy_scroll_timeline_axis,
            longhands: &[],
        },
        ViewTimeline => &PropertyDef {
            id: ViewTimeline,
            name: "view-timeline",
            inherited: false,
            apply: apply_view_timeline,
            copy: copy_view_timeline,
            longhands: &[ViewTimelineName, ViewTimelineAxis, ViewTimelineInset],
        },
        ViewTimelineName => &PropertyDef {
            id: ViewTimelineName,
            name: "view-timeline-name",
            inherited: false,
            apply: apply_view_timeline_name,
            copy: copy_view_timeline_name,
            longhands: &[],
        },
        ViewTimelineAxis => &PropertyDef {
            id: ViewTimelineAxis,
            name: "view-timeline-axis",
            inherited: false,
            apply: apply_view_timeline_axis,
            copy: copy_view_timeline_axis,
            longhands: &[],
        },
        ViewTimelineInset => &PropertyDef {
            id: ViewTimelineInset,
            name: "view-timeline-inset",
            inherited: false,
            apply: apply_view_timeline_inset,
            copy: copy_view_timeline_inset,
            longhands: &[],
        },
        TimelineScope => &PropertyDef {
            id: TimelineScope,
            name: "timeline-scope",
            inherited: false,
            apply: apply_timeline_scope,
            copy: copy_timeline_scope,
            longhands: &[],
        },
        CaretColor => &PropertyDef {
            id: CaretColor,
            name: "caret-color",
            inherited: true,
            apply: super::caret::apply_color,
            copy: super::caret::copy_color,
            longhands: &[],
        },
        CaretShape => &PropertyDef {
            id: CaretShape,
            name: "caret-shape",
            inherited: true,
            apply: super::caret::apply_shape,
            copy: super::caret::copy_shape,
            longhands: &[],
        },
        CaretAnimation => &PropertyDef {
            id: CaretAnimation,
            name: "caret-animation",
            inherited: true,
            apply: super::caret::apply_animation,
            copy: super::caret::copy_animation,
            longhands: &[],
        },
        Caret => &PropertyDef {
            id: Caret,
            name: "caret",
            inherited: true,
            apply: super::caret::apply_shorthand,
            copy: copy_noop,
            longhands: &[CaretColor, CaretAnimation, CaretShape],
        },

        // ── Quotes ──
        Quotes => &PropertyDef {
            id: Quotes,
            name: "quotes",
            inherited: true,
            apply: apply_quotes,
            copy: copy_quotes,
            longhands: &[],
        },

        // ── Container queries ──
        ContainerType => &PropertyDef {
            id: ContainerType,
            name: "container-type",
            inherited: false,
            apply: apply_container_type,
            copy: copy_container_type,
            longhands: &[],
        },
        ContainerName => &PropertyDef {
            id: ContainerName,
            name: "container-name",
            inherited: false,
            apply: apply_container_name,
            copy: copy_container_name,
            longhands: &[],
        },
        Container => &PropertyDef {
            id: Container,
            name: "container",
            inherited: false,
            apply: apply_container,
            copy: copy_noop,
            longhands: &[ContainerType, ContainerName],
        },
        AnchorName => &PropertyDef {
            id: AnchorName,
            name: "anchor-name",
            inherited: false,
            apply: apply_anchor_name,
            copy: copy_anchor_name,
            longhands: &[],
        },
        AnchorScope => &PropertyDef {
            id: AnchorScope,
            name: "anchor-scope",
            inherited: false,
            apply: apply_anchor_scope,
            copy: copy_anchor_scope,
            longhands: &[],
        },
        PositionAnchor => &PropertyDef {
            id: PositionAnchor,
            name: "position-anchor",
            inherited: false,
            apply: apply_position_anchor,
            copy: copy_position_anchor,
            longhands: &[],
        },
        PositionArea => &PropertyDef {
            id: PositionArea,
            name: "position-area",
            inherited: false,
            apply: apply_position_area,
            copy: copy_position_area,
            longhands: &[],
        },
        PositionTry => &PropertyDef {
            id: PositionTry,
            name: "position-try",
            inherited: false,
            apply: apply_position_try,
            copy: copy_noop,
            longhands: &[PositionTryOrder, PositionTryFallbacks],
        },
        PositionTryFallbacks => &PropertyDef {
            id: PositionTryFallbacks,
            name: "position-try-fallbacks",
            inherited: false,
            apply: apply_position_try_fallbacks,
            copy: copy_position_try_fallbacks,
            longhands: &[],
        },
        PositionTryOrder => &PropertyDef {
            id: PositionTryOrder,
            name: "position-try-order",
            inherited: false,
            apply: apply_position_try_order,
            copy: copy_position_try_order,
            longhands: &[],
        },
        PositionVisibility => &PropertyDef {
            id: PositionVisibility,
            name: "position-visibility",
            inherited: false,
            apply: apply_position_visibility,
            copy: copy_position_visibility,
            longhands: &[],
        },
        ViewTransitionName => &PropertyDef {
            id: ViewTransitionName,
            name: "view-transition-name",
            inherited: false,
            apply: apply_view_transition_name,
            copy: copy_view_transition_name,
            longhands: &[],
        },
        ViewTransitionClass => &PropertyDef {
            id: ViewTransitionClass,
            name: "view-transition-class",
            inherited: false,
            apply: apply_view_transition_class,
            copy: copy_view_transition_class,
            longhands: &[],
        },
        ViewTransitionScope => &PropertyDef {
            id: ViewTransitionScope,
            name: "view-transition-scope",
            inherited: false,
            apply: apply_view_transition_scope,
            copy: copy_view_transition_scope,
            longhands: &[],
        },
        ViewTransitionGroup => &PropertyDef {
            id: ViewTransitionGroup,
            name: "view-transition-group",
            inherited: false,
            apply: apply_view_transition_group,
            copy: copy_view_transition_group,
            longhands: &[],
        },

        // ── Clip ──
        Clip => &PropertyDef {
            id: Clip,
            name: "clip",
            inherited: false,
            apply: apply_clip,
            copy: copy_clip,
            longhands: &[],
        },
        ClipPath => &PropertyDef {
            id: ClipPath,
            name: "clip-path",
            inherited: false,
            apply: apply_clip_path,
            copy: copy_clip_path,
            longhands: &[],
        },
        ShapeOutside => &PropertyDef {
            id: ShapeOutside,
            name: "shape-outside",
            inherited: false,
            apply: apply_shape_outside,
            copy: copy_shape_outside,
            longhands: &[],
        },
        ShapeMargin => &PropertyDef {
            id: ShapeMargin,
            name: "shape-margin",
            inherited: false,
            apply: apply_shape_margin,
            copy: copy_shape_margin,
            longhands: &[],
        },
        ShapeImageThreshold => &PropertyDef {
            id: ShapeImageThreshold,
            name: "shape-image-threshold",
            inherited: false,
            apply: apply_shape_image_threshold,
            copy: copy_shape_image_threshold,
            longhands: &[],
        },
        OffsetPath => &PropertyDef {
            id: OffsetPath,
            name: "offset-path",
            inherited: false,
            apply: apply_offset_path,
            copy: copy_offset_path,
            longhands: &[],
        },
        OffsetDistance => &PropertyDef {
            id: OffsetDistance,
            name: "offset-distance",
            inherited: false,
            apply: apply_offset_distance,
            copy: copy_offset_distance,
            longhands: &[],
        },
        OffsetRotate => &PropertyDef {
            id: OffsetRotate,
            name: "offset-rotate",
            inherited: false,
            apply: apply_offset_rotate,
            copy: copy_offset_rotate,
            longhands: &[],
        },
        OffsetAnchor => &PropertyDef {
            id: OffsetAnchor,
            name: "offset-anchor",
            inherited: false,
            apply: apply_offset_anchor,
            copy: copy_offset_anchor,
            longhands: &[],
        },
        OffsetPosition => &PropertyDef {
            id: OffsetPosition,
            name: "offset-position",
            inherited: false,
            apply: apply_offset_position,
            copy: copy_offset_position,
            longhands: &[],
        },
        Offset => &PropertyDef {
            id: Offset,
            name: "offset",
            inherited: false,
            apply: apply_offset,
            copy: copy_offset,
            longhands: &[OffsetPosition, OffsetPath, OffsetDistance, OffsetRotate, OffsetAnchor],
        },

        // ── Break / page-break ──
        Page => &PropertyDef {
            id: Page,
            name: "page",
            inherited: false,
            apply: apply_page,
            copy: copy_page,
            longhands: &[],
        },
        BreakBefore => &PropertyDef {
            id: BreakBefore,
            name: "break-before",
            inherited: false,
            apply: apply_break_before,
            copy: copy_break_before,
            longhands: &[],
        },
        BreakAfter => &PropertyDef {
            id: BreakAfter,
            name: "break-after",
            inherited: false,
            apply: apply_break_after,
            copy: copy_break_after,
            longhands: &[],
        },
        BreakInside => &PropertyDef {
            id: BreakInside,
            name: "break-inside",
            inherited: false,
            apply: apply_break_inside,
            copy: copy_break_inside,
            longhands: &[],
        },
        LineClamp => &PropertyDef {
            id: LineClamp,
            name: "line-clamp",
            inherited: false,
            apply: apply_line_clamp,
            copy: copy_line_clamp,
            longhands: &[MaxLines, BlockEllipsis, Continue],
        },
        WebkitLineClamp => &PropertyDef {
            id: WebkitLineClamp,
            name: "-webkit-line-clamp",
            inherited: false,
            apply: apply_webkit_line_clamp,
            copy: copy_line_clamp,
            longhands: &[MaxLines, BlockEllipsis, Continue],
        },
        WebkitBoxOrient => &PropertyDef {
            id: WebkitBoxOrient,
            name: "-webkit-box-orient",
            inherited: false,
            apply: apply_webkit_box_orient,
            copy: copy_webkit_box_orient,
            longhands: &[],
        },
        WebkitBoxAlign => &PropertyDef {
            id: WebkitBoxAlign,
            name: "-webkit-box-align",
            inherited: false,
            apply: apply_webkit_box_align,
            copy: copy_webkit_box_align,
            longhands: &[],
        },
        WebkitBoxPack => &PropertyDef {
            id: WebkitBoxPack,
            name: "-webkit-box-pack",
            inherited: false,
            apply: apply_webkit_box_pack,
            copy: copy_webkit_box_pack,
            longhands: &[],
        },
        WebkitBoxDirection => &PropertyDef {
            id: WebkitBoxDirection,
            name: "-webkit-box-direction",
            inherited: false,
            apply: apply_webkit_box_direction,
            copy: copy_webkit_box_direction,
            longhands: &[],
        },
        WebkitBoxFlex => &PropertyDef {
            id: WebkitBoxFlex,
            name: "-webkit-box-flex",
            inherited: false,
            apply: apply_webkit_box_flex,
            copy: copy_webkit_box_flex,
            longhands: &[],
        },
        MaxLines => &PropertyDef {
            id: MaxLines,
            name: "max-lines",
            inherited: false,
            apply: apply_max_lines,
            copy: copy_max_lines,
            longhands: &[],
        },
        BlockEllipsis => &PropertyDef {
            id: BlockEllipsis,
            name: "block-ellipsis",
            inherited: true,
            apply: apply_block_ellipsis,
            copy: copy_block_ellipsis,
            longhands: &[],
        },
        Continue => &PropertyDef {
            id: Continue,
            name: "continue",
            inherited: false,
            apply: apply_continue,
            copy: copy_continue,
            longhands: &[],
        },
        PageBreakBefore => &PropertyDef {
            id: PageBreakBefore,
            name: "page-break-before",
            inherited: false,
            apply: apply_page_break_before,
            copy: copy_break_before,
            longhands: &[BreakBefore],
        },
        PageBreakAfter => &PropertyDef {
            id: PageBreakAfter,
            name: "page-break-after",
            inherited: false,
            apply: apply_page_break_after,
            copy: copy_break_after,
            longhands: &[BreakAfter],
        },
        PageBreakInside => &PropertyDef {
            id: PageBreakInside,
            name: "page-break-inside",
            inherited: false,
            apply: apply_page_break_inside,
            copy: copy_break_inside,
            longhands: &[BreakInside],
        },

        // ── Multi-column ──
        ColumnCount => &PropertyDef {
            id: ColumnCount,
            name: "column-count",
            inherited: false,
            apply: apply_column_count,
            copy: copy_column_count,
            longhands: &[],
        },
        ColumnWidth => &PropertyDef {
            id: ColumnWidth,
            name: "column-width",
            inherited: false,
            apply: apply_column_width,
            copy: copy_column_width,
            longhands: &[],
        },
        Columns => &PropertyDef {
            id: Columns,
            name: "columns",
            inherited: false,
            apply: apply_columns,
            copy: copy_noop,
            longhands: &[ColumnCount, ColumnWidth, ColumnHeight, ColumnWrap],
        },
        ColumnRule => &PropertyDef {
            id: ColumnRule,
            name: "column-rule",
            inherited: false,
            apply: apply_column_rule,
            copy: copy_noop,
            longhands: &[ColumnRuleWidth, ColumnRuleStyle, ColumnRuleColor],
        },
        ColumnRuleWidth => &PropertyDef {
            id: ColumnRuleWidth,
            name: "column-rule-width",
            inherited: false,
            apply: apply_column_rule_width,
            copy: copy_column_rule_width,
            longhands: &[],
        },
        ColumnRuleStyle => &PropertyDef {
            id: ColumnRuleStyle,
            name: "column-rule-style",
            inherited: false,
            apply: apply_column_rule_style,
            copy: copy_column_rule_style,
            longhands: &[],
        },
        ColumnRuleColor => &PropertyDef {
            id: ColumnRuleColor,
            name: "column-rule-color",
            inherited: false,
            apply: apply_column_rule_color,
            copy: copy_column_rule_color,
            longhands: &[],
        },
        RowRule => &PropertyDef {
            id: RowRule, name: "row-rule", inherited: false,
            apply: apply_row_rule, copy: copy_noop,
            longhands: &[RowRuleWidth, RowRuleStyle, RowRuleColor],
        },
        RowRuleWidth => &PropertyDef {
            id: RowRuleWidth, name: "row-rule-width", inherited: false,
            apply: apply_row_rule_width, copy: copy_row_rule_width, longhands: &[],
        },
        RowRuleStyle => &PropertyDef {
            id: RowRuleStyle, name: "row-rule-style", inherited: false,
            apply: apply_row_rule_style, copy: copy_row_rule_style, longhands: &[],
        },
        RowRuleColor => &PropertyDef {
            id: RowRuleColor, name: "row-rule-color", inherited: false,
            apply: apply_row_rule_color, copy: copy_row_rule_color, longhands: &[],
        },
        RuleColor => &PropertyDef {
            id: RuleColor, name: "rule-color", inherited: false,
            apply: apply_rule_color, copy: copy_rule_color, longhands: &[ColumnRuleColor, RowRuleColor],
        },
        ColumnFill => &PropertyDef {
            id: ColumnFill,
            name: "column-fill",
            inherited: false,
            apply: apply_column_fill,
            copy: copy_column_fill,
            longhands: &[],
        },
        ColumnHeight => &PropertyDef {
            id: ColumnHeight,
            name: "column-height",
            inherited: false,
            apply: apply_column_height,
            copy: copy_column_height,
            longhands: &[],
        },
        ColumnWrap => &PropertyDef {
            id: ColumnWrap,
            name: "column-wrap",
            inherited: false,
            apply: apply_column_wrap,
            copy: copy_column_wrap,
            longhands: &[],
        },
        ColumnSpan => &PropertyDef {
            id: ColumnSpan,
            name: "column-span",
            inherited: false,
            apply: apply_column_span,
            copy: copy_column_span,
            longhands: &[],
        },

        // ── Counter ──
        CounterReset => &PropertyDef {
            id: CounterReset,
            name: "counter-reset",
            inherited: false,
            apply: apply_counter_reset,
            copy: copy_counter_reset,
            longhands: &[],
        },
        CounterIncrement => &PropertyDef {
            id: CounterIncrement,
            name: "counter-increment",
            inherited: false,
            apply: apply_counter_increment,
            copy: copy_counter_increment,
            longhands: &[],
        },
        CounterSet => &PropertyDef {
            id: CounterSet,
            name: "counter-set",
            inherited: false,
            apply: apply_counter_set,
            copy: copy_counter_set,
            longhands: &[],
        },

        // ── Misc ──
        ScrollBehavior => &PropertyDef {
            id: ScrollBehavior,
            name: "scroll-behavior",
            inherited: false,
            apply: apply_scroll_behavior,
            copy: copy_scroll_behavior,
            longhands: &[],
        },
        OverflowAnchor => &PropertyDef {
            id: OverflowAnchor,
            name: "overflow-anchor",
            inherited: false,
            apply: apply_overflow_anchor,
            copy: copy_overflow_anchor,
            longhands: &[],
        },
        OverflowClipMargin => &PropertyDef {
            id: OverflowClipMargin,
            name: "overflow-clip-margin",
            inherited: false,
            apply: apply_overflow_clip_margin,
            copy: copy_overflow_clip_margin,
            longhands: &[OverflowClipMarginTop, OverflowClipMarginRight,
                OverflowClipMarginBottom, OverflowClipMarginLeft],
        },
        OverflowClipMarginTop => &PropertyDef {
            id: OverflowClipMarginTop,
            name: "overflow-clip-margin-top",
            inherited: false,
            apply: apply_overflow_clip_margin_top,
            copy: copy_overflow_clip_margin_top,
            longhands: &[],
        },
        OverflowClipMarginRight => &PropertyDef {
            id: OverflowClipMarginRight,
            name: "overflow-clip-margin-right",
            inherited: false,
            apply: apply_overflow_clip_margin_right,
            copy: copy_overflow_clip_margin_right,
            longhands: &[],
        },
        OverflowClipMarginBottom => &PropertyDef {
            id: OverflowClipMarginBottom,
            name: "overflow-clip-margin-bottom",
            inherited: false,
            apply: apply_overflow_clip_margin_bottom,
            copy: copy_overflow_clip_margin_bottom,
            longhands: &[],
        },
        OverflowClipMarginLeft => &PropertyDef {
            id: OverflowClipMarginLeft,
            name: "overflow-clip-margin-left",
            inherited: false,
            apply: apply_overflow_clip_margin_left,
            copy: copy_overflow_clip_margin_left,
            longhands: &[],
        },
        OverflowClipMarginBlockStart => &PropertyDef {
            id: OverflowClipMarginBlockStart,
            name: "overflow-clip-margin-block-start",
            inherited: false,
            apply: apply_overflow_clip_margin_block_start,
            copy: copy_noop,
            longhands: &[],
        },
        OverflowClipMarginInlineStart => &PropertyDef {
            id: OverflowClipMarginInlineStart,
            name: "overflow-clip-margin-inline-start",
            inherited: false,
            apply: apply_overflow_clip_margin_inline_start,
            copy: copy_noop,
            longhands: &[],
        },
        OverflowClipMarginBlockEnd => &PropertyDef {
            id: OverflowClipMarginBlockEnd,
            name: "overflow-clip-margin-block-end",
            inherited: false,
            apply: apply_overflow_clip_margin_block_end,
            copy: copy_noop,
            longhands: &[],
        },
        OverflowClipMarginInlineEnd => &PropertyDef {
            id: OverflowClipMarginInlineEnd,
            name: "overflow-clip-margin-inline-end",
            inherited: false,
            apply: apply_overflow_clip_margin_inline_end,
            copy: copy_noop,
            longhands: &[],
        },
        OverflowClipMarginInline => &PropertyDef {
            id: OverflowClipMarginInline,
            name: "overflow-clip-margin-inline",
            inherited: false,
            apply: apply_overflow_clip_margin_inline,
            copy: copy_noop,
            longhands: &[OverflowClipMarginInlineStart, OverflowClipMarginInlineEnd],
        },
        OverflowClipMarginBlock => &PropertyDef {
            id: OverflowClipMarginBlock,
            name: "overflow-clip-margin-block",
            inherited: false,
            apply: apply_overflow_clip_margin_block,
            copy: copy_noop,
            longhands: &[OverflowClipMarginBlockStart, OverflowClipMarginBlockEnd],
        },
        OverscrollBehavior => &PropertyDef {
            id: OverscrollBehavior,
            name: "overscroll-behavior",
            inherited: false,
            apply: apply_overscroll_behavior,
            copy: copy_noop,
            longhands: &[OverscrollBehaviorX, OverscrollBehaviorY],
        },
        OverscrollBehaviorX => &PropertyDef {
            id: OverscrollBehaviorX,
            name: "overscroll-behavior-x",
            inherited: false,
            apply: apply_overscroll_behavior_x,
            copy: copy_overscroll_behavior_x,
            longhands: &[],
        },
        OverscrollBehaviorY => &PropertyDef {
            id: OverscrollBehaviorY,
            name: "overscroll-behavior-y",
            inherited: false,
            apply: apply_overscroll_behavior_y,
            copy: copy_overscroll_behavior_y,
            longhands: &[],
        },
        Isolation => &PropertyDef {
            id: Isolation,
            name: "isolation",
            inherited: false,
            apply: apply_isolation,
            copy: copy_isolation,
            longhands: &[],
        },
        Overlay => &PropertyDef {
            id: Overlay,
            name: "overlay",
            inherited: false,
            apply: apply_overlay,
            copy: copy_overlay,
            longhands: &[],
        },
        MixBlendMode => &PropertyDef {
            id: MixBlendMode,
            name: "mix-blend-mode",
            inherited: false,
            apply: apply_mix_blend_mode,
            copy: copy_mix_blend_mode,
            longhands: &[],
        },
        Interactivity => &PropertyDef {
            id: Interactivity,
            name: "interactivity",
            inherited: true,
            apply: apply_interactivity,
            copy: copy_interactivity,
            longhands: &[],
        },
        InterpolateSize => &PropertyDef {
            id: InterpolateSize,
            name: "interpolate-size",
            inherited: true,
            apply: apply_interpolate_size,
            copy: copy_interpolate_size,
            longhands: &[],
        },
        MarginTrim => &PropertyDef {
            id: MarginTrim,
            name: "margin-trim",
            inherited: false,
            apply: apply_margin_trim,
            copy: copy_margin_trim,
            longhands: &[],
        },

        // ── Containment ──
        Contain => &PropertyDef {
            id: Contain,
            name: "contain",
            inherited: false,
            apply: apply_contain,
            copy: copy_contain,
            longhands: &[],
        },
        ContentVisibility => &PropertyDef {
            id: ContentVisibility,
            name: "content-visibility",
            inherited: false,
            apply: apply_content_visibility,
            copy: copy_content_visibility,
            longhands: &[],
        },
        ContainIntrinsicSize => &PropertyDef {
            id: ContainIntrinsicSize,
            name: "contain-intrinsic-size",
            inherited: false,
            apply: apply_contain_intrinsic_size,
            copy: copy_noop,
            longhands: &[ContainIntrinsicWidth, ContainIntrinsicHeight],
        },
        ContainIntrinsicWidth => &PropertyDef {
            id: ContainIntrinsicWidth,
            name: "contain-intrinsic-width",
            inherited: false,
            apply: apply_contain_intrinsic_width,
            copy: copy_contain_intrinsic_width,
            longhands: &[],
        },
        ContainIntrinsicHeight => &PropertyDef {
            id: ContainIntrinsicHeight,
            name: "contain-intrinsic-height",
            inherited: false,
            apply: apply_contain_intrinsic_height,
            copy: copy_contain_intrinsic_height,
            longhands: &[],
        },
        ContainIntrinsicInlineSize => &PropertyDef {
            id: ContainIntrinsicInlineSize,
            name: "contain-intrinsic-inline-size",
            inherited: false,
            apply: apply_contain_intrinsic_inline_size,
            copy: copy_contain_intrinsic_inline_size,
            longhands: &[],
        },
        ContainIntrinsicBlockSize => &PropertyDef {
            id: ContainIntrinsicBlockSize,
            name: "contain-intrinsic-block-size",
            inherited: false,
            apply: apply_contain_intrinsic_block_size,
            copy: copy_contain_intrinsic_block_size,
            longhands: &[],
        },

        // ── Scroll snap ──
        ScrollSnapType => &PropertyDef {
            id: ScrollSnapType,
            name: "scroll-snap-type",
            inherited: false,
            apply: apply_scroll_snap_type,
            copy: copy_scroll_snap_type,
            longhands: &[],
        },
        ScrollSnapAlign => &PropertyDef {
            id: ScrollSnapAlign,
            name: "scroll-snap-align",
            inherited: false,
            apply: apply_scroll_snap_align,
            copy: copy_scroll_snap_align,
            longhands: &[],
        },
        ScrollPadding => &PropertyDef {
            id: ScrollPadding,
            name: "scroll-padding",
            inherited: false,
            apply: apply_scroll_padding,
            copy: copy_noop,
            longhands: &[
                ScrollPaddingTop,
                ScrollPaddingRight,
                ScrollPaddingBottom,
                ScrollPaddingLeft,
            ],
        },
        ScrollPaddingTop => &PropertyDef {
            id: ScrollPaddingTop,
            name: "scroll-padding-top",
            inherited: false,
            apply: apply_scroll_padding_top,
            copy: copy_scroll_padding_top,
            longhands: &[],
        },
        ScrollPaddingRight => &PropertyDef {
            id: ScrollPaddingRight,
            name: "scroll-padding-right",
            inherited: false,
            apply: apply_scroll_padding_right,
            copy: copy_scroll_padding_right,
            longhands: &[],
        },
        ScrollPaddingBottom => &PropertyDef {
            id: ScrollPaddingBottom,
            name: "scroll-padding-bottom",
            inherited: false,
            apply: apply_scroll_padding_bottom,
            copy: copy_scroll_padding_bottom,
            longhands: &[],
        },
        ScrollPaddingLeft => &PropertyDef {
            id: ScrollPaddingLeft,
            name: "scroll-padding-left",
            inherited: false,
            apply: apply_scroll_padding_left,
            copy: copy_scroll_padding_left,
            longhands: &[],
        },
        ScrollMargin => &PropertyDef {
            id: ScrollMargin,
            name: "scroll-margin",
            inherited: false,
            apply: apply_scroll_margin,
            copy: copy_noop,
            longhands: &[
                ScrollMarginTop,
                ScrollMarginRight,
                ScrollMarginBottom,
                ScrollMarginLeft,
            ],
        },
        ScrollMarginTop => &PropertyDef {
            id: ScrollMarginTop,
            name: "scroll-margin-top",
            inherited: false,
            apply: apply_scroll_margin_top,
            copy: copy_scroll_margin_top,
            longhands: &[],
        },
        ScrollMarginRight => &PropertyDef {
            id: ScrollMarginRight,
            name: "scroll-margin-right",
            inherited: false,
            apply: apply_scroll_margin_right,
            copy: copy_scroll_margin_right,
            longhands: &[],
        },
        ScrollMarginBottom => &PropertyDef {
            id: ScrollMarginBottom,
            name: "scroll-margin-bottom",
            inherited: false,
            apply: apply_scroll_margin_bottom,
            copy: copy_scroll_margin_bottom,
            longhands: &[],
        },
        ScrollMarginLeft => &PropertyDef {
            id: ScrollMarginLeft,
            name: "scroll-margin-left",
            inherited: false,
            apply: apply_scroll_margin_left,
            copy: copy_scroll_margin_left,
            longhands: &[],
        },
        ScrollPaddingBlock => &PropertyDef {
            id: ScrollPaddingBlock,
            name: "scroll-padding-block",
            inherited: false,
            apply: apply_scroll_padding_block,
            copy: copy_noop,
            longhands: &[ScrollPaddingBlockStart, ScrollPaddingBlockEnd],
        },
        ScrollPaddingBlockStart => &PropertyDef {
            id: ScrollPaddingBlockStart,
            name: "scroll-padding-block-start",
            inherited: false,
            apply: apply_scroll_padding_block_start,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollPaddingBlockEnd => &PropertyDef {
            id: ScrollPaddingBlockEnd,
            name: "scroll-padding-block-end",
            inherited: false,
            apply: apply_scroll_padding_block_end,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollPaddingInline => &PropertyDef {
            id: ScrollPaddingInline,
            name: "scroll-padding-inline",
            inherited: false,
            apply: apply_scroll_padding_inline,
            copy: copy_noop,
            longhands: &[ScrollPaddingInlineStart, ScrollPaddingInlineEnd],
        },
        ScrollPaddingInlineStart => &PropertyDef {
            id: ScrollPaddingInlineStart,
            name: "scroll-padding-inline-start",
            inherited: false,
            apply: apply_scroll_padding_inline_start,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollPaddingInlineEnd => &PropertyDef {
            id: ScrollPaddingInlineEnd,
            name: "scroll-padding-inline-end",
            inherited: false,
            apply: apply_scroll_padding_inline_end,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollMarginBlock => &PropertyDef {
            id: ScrollMarginBlock,
            name: "scroll-margin-block",
            inherited: false,
            apply: apply_scroll_margin_block,
            copy: copy_noop,
            longhands: &[ScrollMarginBlockStart, ScrollMarginBlockEnd],
        },
        ScrollMarginBlockStart => &PropertyDef {
            id: ScrollMarginBlockStart,
            name: "scroll-margin-block-start",
            inherited: false,
            apply: apply_scroll_margin_block_start,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollMarginBlockEnd => &PropertyDef {
            id: ScrollMarginBlockEnd,
            name: "scroll-margin-block-end",
            inherited: false,
            apply: apply_scroll_margin_block_end,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollMarginInline => &PropertyDef {
            id: ScrollMarginInline,
            name: "scroll-margin-inline",
            inherited: false,
            apply: apply_scroll_margin_inline,
            copy: copy_noop,
            longhands: &[ScrollMarginInlineStart, ScrollMarginInlineEnd],
        },
        ScrollMarginInlineStart => &PropertyDef {
            id: ScrollMarginInlineStart,
            name: "scroll-margin-inline-start",
            inherited: false,
            apply: apply_scroll_margin_inline_start,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollMarginInlineEnd => &PropertyDef {
            id: ScrollMarginInlineEnd,
            name: "scroll-margin-inline-end",
            inherited: false,
            apply: apply_scroll_margin_inline_end,
            copy: copy_noop,
            longhands: &[],
        },
        ScrollSnapStop => &PropertyDef {
            id: ScrollSnapStop,
            name: "scroll-snap-stop",
            inherited: false,
            apply: apply_scroll_snap_stop,
            copy: copy_scroll_snap_stop,
            longhands: &[],
        },

        // ── Logical properties ──
        MarginBlock => &PropertyDef {
            id: MarginBlock,
            name: "margin-block",
            inherited: false,
            apply: apply_margin_block,
            copy: copy_noop,
            longhands: &[MarginBlockStart, MarginBlockEnd],
        },
        MarginBlockStart => &PropertyDef {
            id: MarginBlockStart,
            name: "margin-block-start",
            inherited: false,
            apply: apply_margin_block_start,
            copy: copy_margin_top,
            longhands: &[],
        },
        MarginBlockEnd => &PropertyDef {
            id: MarginBlockEnd,
            name: "margin-block-end",
            inherited: false,
            apply: apply_margin_block_end,
            copy: copy_margin_bottom,
            longhands: &[],
        },
        MarginInline => &PropertyDef {
            id: MarginInline,
            name: "margin-inline",
            inherited: false,
            apply: apply_margin_inline,
            copy: copy_noop,
            longhands: &[MarginInlineStart, MarginInlineEnd],
        },
        MarginInlineStart => &PropertyDef {
            id: MarginInlineStart,
            name: "margin-inline-start",
            inherited: false,
            apply: apply_margin_inline_start,
            copy: copy_margin_left,
            longhands: &[],
        },
        MarginInlineEnd => &PropertyDef {
            id: MarginInlineEnd,
            name: "margin-inline-end",
            inherited: false,
            apply: apply_margin_inline_end,
            copy: copy_margin_right,
            longhands: &[],
        },
        PaddingBlock => &PropertyDef {
            id: PaddingBlock,
            name: "padding-block",
            inherited: false,
            apply: apply_padding_block,
            copy: copy_noop,
            longhands: &[PaddingBlockStart, PaddingBlockEnd],
        },
        PaddingBlockStart => &PropertyDef {
            id: PaddingBlockStart,
            name: "padding-block-start",
            inherited: false,
            apply: apply_padding_block_start,
            copy: copy_padding_top,
            longhands: &[],
        },
        PaddingBlockEnd => &PropertyDef {
            id: PaddingBlockEnd,
            name: "padding-block-end",
            inherited: false,
            apply: apply_padding_block_end,
            copy: copy_padding_bottom,
            longhands: &[],
        },
        PaddingInline => &PropertyDef {
            id: PaddingInline,
            name: "padding-inline",
            inherited: false,
            apply: apply_padding_inline,
            copy: copy_noop,
            longhands: &[PaddingInlineStart, PaddingInlineEnd],
        },
        PaddingInlineStart => &PropertyDef {
            id: PaddingInlineStart,
            name: "padding-inline-start",
            inherited: false,
            apply: apply_padding_inline_start,
            copy: copy_padding_left,
            longhands: &[],
        },
        PaddingInlineEnd => &PropertyDef {
            id: PaddingInlineEnd,
            name: "padding-inline-end",
            inherited: false,
            apply: apply_padding_inline_end,
            copy: copy_padding_right,
            longhands: &[],
        },
        BorderBlockWidth => &PropertyDef {
            id: BorderBlockWidth,
            name: "border-block-width",
            inherited: false,
            apply: apply_border_block_width,
            copy: copy_noop,
            longhands: &[BorderBlockStartWidth, BorderBlockEndWidth],
        },
        BorderInlineWidth => &PropertyDef {
            id: BorderInlineWidth,
            name: "border-inline-width",
            inherited: false,
            apply: apply_border_inline_width,
            copy: copy_noop,
            longhands: &[BorderInlineStartWidth, BorderInlineEndWidth],
        },
        BorderBlockStyle => &PropertyDef {
            id: BorderBlockStyle,
            name: "border-block-style",
            inherited: false,
            apply: apply_border_block_style,
            copy: copy_noop,
            longhands: &[BorderBlockStartStyle, BorderBlockEndStyle],
        },
        BorderInlineStyle => &PropertyDef {
            id: BorderInlineStyle,
            name: "border-inline-style",
            inherited: false,
            apply: apply_border_inline_style,
            copy: copy_noop,
            longhands: &[BorderInlineStartStyle, BorderInlineEndStyle],
        },
        BorderBlockColor => &PropertyDef {
            id: BorderBlockColor,
            name: "border-block-color",
            inherited: false,
            apply: apply_border_block_color,
            copy: copy_noop,
            longhands: &[BorderBlockStartColor, BorderBlockEndColor],
        },
        BorderInlineColor => &PropertyDef {
            id: BorderInlineColor,
            name: "border-inline-color",
            inherited: false,
            apply: apply_border_inline_color,
            copy: copy_noop,
            longhands: &[BorderInlineStartColor, BorderInlineEndColor],
        },
        BorderBlock => &PropertyDef {
            id: BorderBlock,
            name: "border-block",
            inherited: false,
            apply: apply_border_block,
            copy: copy_noop,
            longhands: &[
                BorderBlockStartWidth,
                BorderBlockEndWidth,
                BorderBlockStartStyle,
                BorderBlockEndStyle,
                BorderBlockStartColor,
                BorderBlockEndColor,
            ],
        },
        BorderBlockStart => &PropertyDef {
            id: BorderBlockStart,
            name: "border-block-start",
            inherited: false,
            apply: apply_border_block_start,
            copy: copy_noop,
            longhands: &[
                BorderBlockStartWidth,
                BorderBlockStartStyle,
                BorderBlockStartColor,
            ],
        },
        BorderBlockEnd => &PropertyDef {
            id: BorderBlockEnd,
            name: "border-block-end",
            inherited: false,
            apply: apply_border_block_end,
            copy: copy_noop,
            longhands: &[
                BorderBlockEndWidth,
                BorderBlockEndStyle,
                BorderBlockEndColor,
            ],
        },
        BorderInline => &PropertyDef {
            id: BorderInline,
            name: "border-inline",
            inherited: false,
            apply: apply_border_inline,
            copy: copy_noop,
            longhands: &[
                BorderInlineStartWidth,
                BorderInlineEndWidth,
                BorderInlineStartStyle,
                BorderInlineEndStyle,
                BorderInlineStartColor,
                BorderInlineEndColor,
            ],
        },
        BorderInlineStart => &PropertyDef {
            id: BorderInlineStart,
            name: "border-inline-start",
            inherited: false,
            apply: apply_border_inline_start,
            copy: copy_noop,
            longhands: &[
                BorderInlineStartWidth,
                BorderInlineStartStyle,
                BorderInlineStartColor,
            ],
        },
        BorderInlineEnd => &PropertyDef {
            id: BorderInlineEnd,
            name: "border-inline-end",
            inherited: false,
            apply: apply_border_inline_end,
            copy: copy_noop,
            longhands: &[
                BorderInlineEndWidth,
                BorderInlineEndStyle,
                BorderInlineEndColor,
            ],
        },
        BorderBlockStartWidth => &PropertyDef {
            id: BorderBlockStartWidth,
            name: "border-block-start-width",
            inherited: false,
            apply: apply_border_block_start_width,
            copy: copy_border_top_width,
            longhands: &[],
        },
        BorderBlockEndWidth => &PropertyDef {
            id: BorderBlockEndWidth,
            name: "border-block-end-width",
            inherited: false,
            apply: apply_border_block_end_width,
            copy: copy_border_bottom_width,
            longhands: &[],
        },
        BorderInlineStartWidth => &PropertyDef {
            id: BorderInlineStartWidth,
            name: "border-inline-start-width",
            inherited: false,
            apply: apply_border_inline_start_width,
            copy: copy_border_left_width,
            longhands: &[],
        },
        BorderInlineEndWidth => &PropertyDef {
            id: BorderInlineEndWidth,
            name: "border-inline-end-width",
            inherited: false,
            apply: apply_border_inline_end_width,
            copy: copy_border_right_width,
            longhands: &[],
        },
        BorderBlockStartStyle => &PropertyDef {
            id: BorderBlockStartStyle,
            name: "border-block-start-style",
            inherited: false,
            apply: apply_border_block_start_style,
            copy: copy_border_top_style,
            longhands: &[],
        },
        BorderBlockEndStyle => &PropertyDef {
            id: BorderBlockEndStyle,
            name: "border-block-end-style",
            inherited: false,
            apply: apply_border_block_end_style,
            copy: copy_border_bottom_style,
            longhands: &[],
        },
        BorderInlineStartStyle => &PropertyDef {
            id: BorderInlineStartStyle,
            name: "border-inline-start-style",
            inherited: false,
            apply: apply_border_inline_start_style,
            copy: copy_border_left_style,
            longhands: &[],
        },
        BorderInlineEndStyle => &PropertyDef {
            id: BorderInlineEndStyle,
            name: "border-inline-end-style",
            inherited: false,
            apply: apply_border_inline_end_style,
            copy: copy_border_right_style,
            longhands: &[],
        },
        BorderBlockStartColor => &PropertyDef {
            id: BorderBlockStartColor,
            name: "border-block-start-color",
            inherited: false,
            apply: apply_border_block_start_color,
            copy: copy_border_top_color,
            longhands: &[],
        },
        BorderBlockEndColor => &PropertyDef {
            id: BorderBlockEndColor,
            name: "border-block-end-color",
            inherited: false,
            apply: apply_border_block_end_color,
            copy: copy_border_bottom_color,
            longhands: &[],
        },
        BorderInlineStartColor => &PropertyDef {
            id: BorderInlineStartColor,
            name: "border-inline-start-color",
            inherited: false,
            apply: apply_border_inline_start_color,
            copy: copy_border_left_color,
            longhands: &[],
        },
        BorderInlineEndColor => &PropertyDef {
            id: BorderInlineEndColor,
            name: "border-inline-end-color",
            inherited: false,
            apply: apply_border_inline_end_color,
            copy: copy_border_right_color,
            longhands: &[],
        },
        InsetBlockStart => &PropertyDef {
            id: InsetBlockStart,
            name: "inset-block-start",
            inherited: false,
            apply: apply_inset_block_start,
            copy: copy_top,
            longhands: &[],
        },
        InsetBlockEnd => &PropertyDef {
            id: InsetBlockEnd,
            name: "inset-block-end",
            inherited: false,
            apply: apply_inset_block_end,
            copy: copy_bottom,
            longhands: &[],
        },
        InsetInlineStart => &PropertyDef {
            id: InsetInlineStart,
            name: "inset-inline-start",
            inherited: false,
            apply: apply_inset_inline_start,
            copy: copy_left,
            longhands: &[],
        },
        InsetInlineEnd => &PropertyDef {
            id: InsetInlineEnd,
            name: "inset-inline-end",
            inherited: false,
            apply: apply_inset_inline_end,
            copy: copy_right,
            longhands: &[],
        },
        Inset => &PropertyDef {
            id: Inset,
            name: "inset",
            inherited: false,
            apply: apply_inset,
            copy: copy_noop,
            longhands: &[Top, Right, Bottom, Left],
        },
        InsetBlock => &PropertyDef {
            id: InsetBlock,
            name: "inset-block",
            inherited: false,
            apply: apply_inset_block,
            copy: copy_noop,
            longhands: &[InsetBlockStart, InsetBlockEnd],
        },
        InsetInline => &PropertyDef {
            id: InsetInline,
            name: "inset-inline",
            inherited: false,
            apply: apply_inset_inline,
            copy: copy_noop,
            longhands: &[InsetInlineStart, InsetInlineEnd],
        },

        // ── Place shorthands ──
        PlaceSelf => &PropertyDef {
            id: PlaceSelf,
            name: "place-self",
            inherited: false,
            apply: apply_place_self,
            copy: copy_noop,
            longhands: &[AlignSelf, JustifySelf],
        },
        PlaceItems => &PropertyDef {
            id: PlaceItems,
            name: "place-items",
            inherited: false,
            apply: apply_place_items,
            copy: copy_noop,
            longhands: &[AlignItems, JustifyItems],
        },
        PlaceContent => &PropertyDef {
            id: PlaceContent,
            name: "place-content",
            inherited: false,
            apply: apply_place_content,
            copy: copy_noop,
            longhands: &[AlignContent, JustifyContent],
        },

        // ── Appearance / color-scheme / accent-color ──
        Appearance => &PropertyDef {
            id: Appearance,
            name: "appearance",
            inherited: false,
            apply: apply_appearance,
            copy: copy_appearance,
            longhands: &[],
        },
        SliderOrientation => &PropertyDef {
            id: SliderOrientation,
            name: "slider-orientation",
            inherited: false,
            apply: apply_slider_orientation,
            copy: copy_slider_orientation,
            longhands: &[],
        },
        FieldSizing => &PropertyDef {
            id: FieldSizing,
            name: "field-sizing",
            inherited: false,
            apply: apply_field_sizing,
            copy: copy_field_sizing,
            longhands: &[],
        },
        ColorScheme => &PropertyDef {
            id: ColorScheme,
            name: "color-scheme",
            inherited: true,
            apply: apply_color_scheme,
            copy: copy_color_scheme,
            longhands: &[],
        },
        ForcedColorAdjust => &PropertyDef {
            id: ForcedColorAdjust,
            name: "forced-color-adjust",
            inherited: true,
            apply: apply_forced_color_adjust,
            copy: copy_forced_color_adjust,
            longhands: &[],
        },
        ColorInterpolation => &PropertyDef {
            id: ColorInterpolation,
            name: "color-interpolation",
            inherited: true,
            apply: apply_color_interpolation,
            copy: copy_color_interpolation,
            longhands: &[],
        },
        AccentColor => &PropertyDef {
            id: AccentColor,
            name: "accent-color",
            inherited: true,
            apply: apply_accent_color,
            copy: copy_accent_color,
            longhands: &[],
        },

        MaskType => &PropertyDef {
            id: MaskType,
            name: "mask-type",
            inherited: false,
            apply: apply_mask_type,
            copy: copy_mask_type,
            longhands: &[],
        },
        VectorEffect => &PropertyDef {
            id: VectorEffect,
            name: "vector-effect",
            inherited: false,
            apply: apply_vector_effect,
            copy: copy_vector_effect,
            longhands: &[],
        },
        BoxDecorationBreak => &PropertyDef {
            id: BoxDecorationBreak,
            name: "box-decoration-break",
            inherited: false,
            apply: apply_box_decoration_break,
            copy: copy_box_decoration_break,
            longhands: &[],
        },

        // ── Image rendering ──
        ImageRendering => &PropertyDef {
            id: ImageRendering,
            name: "image-rendering",
            inherited: true,
            apply: apply_image_rendering,
            copy: copy_image_rendering,
            longhands: &[],
        },
        ImageOrientation => &PropertyDef {
            id: ImageOrientation,
            name: "image-orientation",
            inherited: true,
            apply: apply_image_orientation,
            copy: copy_image_orientation,
            longhands: &[],
        },

        // ── Touch / interaction ──
        TouchAction => &PropertyDef {
            id: TouchAction,
            name: "touch-action",
            inherited: false,
            apply: apply_touch_action,
            copy: copy_touch_action,
            longhands: &[],
        },

        // ── Logical sizing ──
        InlineSize => &PropertyDef {
            id: InlineSize,
            name: "inline-size",
            inherited: false,
            apply: apply_inline_size,
            copy: copy_width,
            longhands: &[],
        },
        BlockSize => &PropertyDef {
            id: BlockSize,
            name: "block-size",
            inherited: false,
            apply: apply_block_size,
            copy: copy_height,
            longhands: &[],
        },
        MinInlineSize => &PropertyDef {
            id: MinInlineSize,
            name: "min-inline-size",
            inherited: false,
            apply: apply_min_inline_size,
            copy: copy_min_width,
            longhands: &[],
        },
        MinBlockSize => &PropertyDef {
            id: MinBlockSize,
            name: "min-block-size",
            inherited: false,
            apply: apply_min_block_size,
            copy: copy_min_height,
            longhands: &[],
        },
        MaxInlineSize => &PropertyDef {
            id: MaxInlineSize,
            name: "max-inline-size",
            inherited: false,
            apply: apply_max_inline_size,
            copy: copy_max_width,
            longhands: &[],
        },
        MaxBlockSize => &PropertyDef {
            id: MaxBlockSize,
            name: "max-block-size",
            inherited: false,
            apply: apply_max_block_size,
            copy: copy_max_height,
            longhands: &[],
        },

        // ── Content (generated) ──
        Content => &PropertyDef {
            id: Content,
            name: "content",
            inherited: false,
            apply: apply_content,
            copy: copy_content,
            longhands: &[],
        },

        // ── Individual transform properties (CSS Transforms Level 2) ──
        Rotate => &PropertyDef {
            id: Rotate,
            name: "rotate",
            inherited: false,
            apply: apply_individual_rotate,
            copy: copy_individual_rotate,
            longhands: &[],
        },
        Scale => &PropertyDef {
            id: Scale,
            name: "scale",
            inherited: false,
            apply: apply_individual_scale,
            copy: copy_individual_scale,
            longhands: &[],
        },
        Translate => &PropertyDef {
            id: Translate,
            name: "translate",
            inherited: false,
            apply: apply_individual_translate,
            copy: copy_individual_translate,
            longhands: &[],
        },

        // ── Default ──
        _ => &UNKNOWN_DEF,
    }
}

/// Collect all inherited property IDs for use in inherit_from.
/// Inherited properties whose copy is not a whole shared group.
pub fn inherited_ids_outside_groups() -> &'static [PropertyId] {
    static IDS: std::sync::LazyLock<Vec<PropertyId>> = std::sync::LazyLock::new(|| {
        INHERITED_IDS.iter().copied()
            .filter(|id| !crate::types::computed_style::FontGroup::INHERITED_IDS.contains(id))
            .filter(|id| !crate::types::computed_style::TextGroup::INHERITED_IDS.contains(id))
            .collect()
    });
    &IDS
}

pub const INHERITED_IDS: &[PropertyId] = &[
    PropertyId::Color,
    PropertyId::Fill,
    PropertyId::Stroke,
    PropertyId::StrokeWidth,
    PropertyId::FontSize,
    PropertyId::FontFamily,
    PropertyId::FontWeight,
    PropertyId::FontStyle,
    PropertyId::LineHeight,
    PropertyId::TextAlign,
    PropertyId::TextAlignLast,
    PropertyId::TextDecorationSkipSpaces,
    PropertyId::TextBoxEdge,
    PropertyId::TextTransform,
    PropertyId::TextIndent,
    PropertyId::LetterSpacing,
    PropertyId::WordSpacing,
    PropertyId::WhiteSpaceCollapse,
    PropertyId::TextWrapMode,
    PropertyId::TextWrapStyle,
    PropertyId::Direction,
    PropertyId::Visibility,
    PropertyId::Cursor,
    PropertyId::ListStyleType,
    PropertyId::ListStylePosition,
    PropertyId::BorderCollapse,
    PropertyId::BorderSpacing,
    PropertyId::CaptionSide,
    PropertyId::EmptyCells,
    PropertyId::WordBreak,
    PropertyId::OverflowWrap,
    PropertyId::WritingMode,
    PropertyId::TextOrientation,
    PropertyId::TextCombineUpright,
    PropertyId::TabSize,
    PropertyId::Hyphens,
    PropertyId::Orphans,
    PropertyId::Widows,
    PropertyId::PointerEvents,
    PropertyId::CaretColor,
    PropertyId::CaretShape,
    PropertyId::CaretAnimation,
    PropertyId::AccentColor,
    PropertyId::Quotes,
    PropertyId::TextShadow,
    PropertyId::FontVariationSettings,
    PropertyId::FontFeatureSettings,
    PropertyId::FontVariant,
    PropertyId::FontVariantAlternates,
    PropertyId::FontVariantCaps,
    PropertyId::FontVariantEastAsian,
    PropertyId::FontVariantEmoji,
    PropertyId::FontPalette,
    PropertyId::FontVariantLigatures,
    PropertyId::FontKerning,
    PropertyId::FontSizeAdjust,
    PropertyId::FontOpticalSizing,
    PropertyId::FontLanguageOverride,
    PropertyId::FontVariantNumeric,
    PropertyId::FontVariantPosition,
    PropertyId::FontStretch,
    PropertyId::FontSynthesisWeight,
    PropertyId::FontSynthesisStyle,
    PropertyId::FontSynthesisSmallCaps,
    PropertyId::FontSynthesisPosition,
    PropertyId::TextUnderlineOffset,
    PropertyId::TextUnderlinePosition,
    PropertyId::TextDecorationSkipInk,
    PropertyId::TextEmphasisStyle,
    PropertyId::TextEmphasisColor,
    PropertyId::TextEmphasisPosition,
    PropertyId::RubyPosition,
    PropertyId::RubyAlign,
    PropertyId::RubyOverhang,
    PropertyId::TextJustify,
    PropertyId::LineBreak,
    PropertyId::TextRendering,
    PropertyId::TextAutospace,
    PropertyId::TextSpacingTrim,
    PropertyId::HyphenateCharacter,
    PropertyId::HyphenateLimitChars,
    PropertyId::HangingPunctuation,
    PropertyId::WordSpaceTransform,
    PropertyId::TextFit,
    PropertyId::WebkitTextStrokeWidth,
    PropertyId::WebkitTextStrokeColor,
    PropertyId::WebkitTextFillColor,
    PropertyId::InterpolateSize,
    PropertyId::Interactivity,
    PropertyId::ColorScheme,
    PropertyId::ForcedColorAdjust,
    PropertyId::ImageRendering,
    PropertyId::ImageOrientation,
    PropertyId::StrokeDasharray,
    PropertyId::StrokeDashoffset,
    PropertyId::ListStyleImage,
    PropertyId::ColorInterpolationFilters,
    // SVG 2 §13.4.1; these properties filled the original mask word.
    PropertyId::ColorInterpolation,
    PropertyId::FillColor,
    PropertyId::FillImage,
    PropertyId::FillPosition,
    PropertyId::FillSize,
    PropertyId::FillRepeat,
    PropertyId::FillOpacity,
    PropertyId::FillRule,
    PropertyId::FillBreak,
    PropertyId::StrokeColor,
    PropertyId::StrokeImage,
    PropertyId::StrokePosition,
    PropertyId::StrokeSize,
    PropertyId::StrokeRepeat,
    PropertyId::StrokeOpacity,
    PropertyId::StrokeAlign,
    PropertyId::StrokeLinecap,
    PropertyId::StrokeLinejoin,
    PropertyId::StrokeMiterlimit,
    PropertyId::StrokeBreak,
    PropertyId::StrokeDashCorner,
    PropertyId::StrokeDashJustify,
    PropertyId::PaintOrder,
    PropertyId::BlockEllipsis,
    PropertyId::ScrollbarColor,
    // SVG 2 (`css::svg_props`).
    // This list now uses the second 128-bit ownership word, because the
    // original inherited-property slots are full.
    PropertyId::ClipRule,
    PropertyId::TextAnchor,
    PropertyId::DominantBaseline,
    PropertyId::MarkerStart,
    PropertyId::MarkerMid,
    PropertyId::MarkerEnd,
    PropertyId::MathDepth,
    PropertyId::MathStyle,
];

pub(crate) fn inherited_property_mask(id: PropertyId) -> crate::types::InheritedPropertyMask {
    const COUNT: usize = PropertyId::Unknown as usize + 1;
    static MASKS: std::sync::LazyLock<[crate::types::InheritedPropertyMask; COUNT]> = std::sync::LazyLock::new(|| {
        assert!(INHERITED_IDS.len() <= 256);
        let mut masks = [crate::types::InheritedPropertyMask::EMPTY; COUNT];
        for (index, &id) in INHERITED_IDS.iter().enumerate() {
            masks[id as usize] = crate::types::InheritedPropertyMask::bit(index);
        }
        masks
    });
    get(id)
        .longhands
        .iter()
        .fold(MASKS[id as usize], |bits, &longhand| {
            bits | inherited_property_mask(longhand)
        })
}

#[cfg(test)]
mod grouped_inheritance_tests {
    use super::*;

    #[test]
    fn grouped_inheritance_matches_copying_every_inherited_property() {
        let mut parent = ComputedStyle::default();
        for (property, value) in [
            ("font-family", "Georgia, serif"), ("font-size", "23px"), ("font-weight", "bolder"),
            ("font-style", "italic"), ("line-height", "1.7"), ("letter-spacing", "2px"),
            ("word-spacing", "3px"), ("font-variant-caps", "small-caps"),
            ("font-variant-alternates", "historical-forms"), ("font-variant-east-asian", "jis78"),
            ("font-variant-emoji", "text"), ("font-variant-ligatures", "none"), ("font-kerning", "none"),
            ("font-variant-numeric", "tabular-nums"), ("font-variant-position", "super"),
            ("font-stretch", "75%"), ("font-synthesis", "none"), ("font-feature-settings", "\"liga\" 0"),
            ("color", "red"), ("text-align", "center"), ("white-space", "pre"), ("tab-size", "3"),
            ("margin-left", "7px"), ("width", "40px"),
        ] {
            crate::css::apply::apply_property_by_id_str(&mut parent, crate::css::properties::resolve(property), value);
        }
        parent.relative_font_weight_base = Some(FontWeight::Bold);
        let initial = ComputedStyle::default();
        assert_ne!(*parent.font, *initial.font, "the parent sets every font property");
        assert_ne!(*parent.text, *initial.text, "the parent sets text properties");

        let mut grouped = ComputedStyle::default();
        grouped.inherit_from(&parent);
        let mut copied = ComputedStyle::default();
        copied.local_inherited_properties = crate::types::InheritedPropertyMask::EMPTY;
        copied.box_parent_writing_mode = parent.child_box_writing_mode();
        for &id in INHERITED_IDS {
            (get(id).copy)(&mut copied, &parent);
        }
        if copied.rare().compiled_variant_features.is_some() || parent.rare().compiled_variant_features.is_some() {
            copied.rare_mut().compiled_variant_features = parent.rare().compiled_variant_features.clone();
        }
        assert_eq!(grouped, copied);
        assert!(grouped.font.ptr_eq(&parent.font), "the child shares the parent's font group");
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Apply functions — one per property, extracted from the giant match.
// Each takes `(style, value_str)` and sets the appropriate field.
// ═══════════════════════════════════════════════════════════════════════════════

use super::{parse_color, parse_font_size_checked, parse_length, parse_length_checked};
use crate::types::*;

fn apply_keyword_list(field: &mut String, v: &str, allowed: &[&str]) {
    let value = v.trim();
    if !value.is_empty()
        && super::syntax::split_component_values(value)
            .into_iter()
            .all(|tok| allowed.iter().any(|kw| *kw == tok))
    {
        *field = value.to_string();
    }
}

fn apply_comma_keyword_list(field: &mut String, v: &str, allowed: &[&str]) {
    let value = v.trim();
    if !value.is_empty()
        && value.split(',').all(|part| {
            let part = part.trim();
            !part.is_empty() && allowed.iter().any(|kw| *kw == part)
        })
    {
        *field = value.to_string();
    }
}

// ── Sizing ──────────────────────────────────────────────────────────────────

// The sizing properties DROP a value they cannot parse rather than falling
// back to `auto` — an invalid declaration leaves the cascade's winner in place
// (css-syntax-3 §9).
fn apply_width(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::Width, v) {
        s.box_.width = l;
    }
}
fn apply_height(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::Height, v) {
        s.box_.height = l;
    }
}
fn apply_min_width(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MinWidth, v) {
        s.box_.min_width = l;
    }
}
fn apply_min_height(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MinHeight, v) {
        s.box_.min_height = l;
    }
}
fn apply_max_width(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MaxWidth, v) {
        s.box_.max_width = l;
    }
}
fn apply_max_height(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MaxHeight, v) {
        s.box_.max_height = l;
    }
}

fn copy_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.width = s.box_.width.clone();
}
fn copy_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.height = s.box_.height.clone();
}
fn copy_min_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.min_width = s.box_.min_width.clone();
}
fn copy_min_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.min_height = s.box_.min_height.clone();
}
fn copy_max_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.max_width = s.box_.max_width.clone();
}
fn copy_max_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.max_height = s.box_.max_height.clone();
}

// ── Margin ──────────────────────────────────────────────────────────────────

fn apply_margin_top(s: &mut ComputedStyle, v: &str) {
    s.spacing.margin_top = parse_length(v);
}
fn apply_margin_right(s: &mut ComputedStyle, v: &str) {
    s.spacing.margin_right = parse_length(v);
}
fn apply_margin_bottom(s: &mut ComputedStyle, v: &str) {
    s.spacing.margin_bottom = parse_length(v);
}
fn apply_margin_left(s: &mut ComputedStyle, v: &str) {
    s.spacing.margin_left = parse_length(v);
}

fn apply_margin(s: &mut ComputedStyle, v: &str) {
    let spacing = &mut *s.spacing;
    super::apply_shorthand_4(
        v,
        &mut spacing.margin_top,
        &mut spacing.margin_right,
        &mut spacing.margin_bottom,
        &mut spacing.margin_left,
        parse_length,
    );
}

fn copy_margin_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.margin_top = s.spacing.margin_top.clone();
}
fn copy_margin_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.margin_right = s.spacing.margin_right.clone();
}
fn copy_margin_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.margin_bottom = s.spacing.margin_bottom.clone();
}
fn copy_margin_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.margin_left = s.spacing.margin_left.clone();
}

// ── Padding ─────────────────────────────────────────────────────────────────

fn apply_padding_top(s: &mut ComputedStyle, v: &str) {
    s.spacing.padding_top = parse_length(v);
}
fn apply_padding_right(s: &mut ComputedStyle, v: &str) {
    s.spacing.padding_right = parse_length(v);
}
fn apply_padding_bottom(s: &mut ComputedStyle, v: &str) {
    s.spacing.padding_bottom = parse_length(v);
}
fn apply_padding_left(s: &mut ComputedStyle, v: &str) {
    s.spacing.padding_left = parse_length(v);
}

fn apply_padding(s: &mut ComputedStyle, v: &str) {
    let spacing = &mut *s.spacing;
    super::apply_shorthand_4(
        v,
        &mut spacing.padding_top,
        &mut spacing.padding_right,
        &mut spacing.padding_bottom,
        &mut spacing.padding_left,
        parse_length,
    );
}

fn copy_padding_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.padding_top = s.spacing.padding_top.clone();
}
fn copy_padding_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.padding_right = s.spacing.padding_right.clone();
}
fn copy_padding_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.padding_bottom = s.spacing.padding_bottom.clone();
}
fn copy_padding_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.spacing.padding_left = s.spacing.padding_left.clone();
}

// ── Color / Background ──────────────────────────────────────────────────────

fn apply_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.text.color = c;
    } else if let Some(c) = super::value_parse::parse_color_with_current_color(v, s.text.color) {
        // css-color-4 §6.4: `currentcolor` in `color` is the inherited
        // value, which the style still holds (WPT `color-mix-currentcolor-003`).
        s.text.color = c;
    }
}
fn apply_background_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.background.background_color = c;
    }
}
pub(super) fn apply_svg_fill(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    // SVG 2 §13.4 `context-fill`/`context-stroke` compute to themselves;
    // SVG paint resolves them against the context element.
    if super::syntax::keyword_eq(value, "context-fill") || super::syntax::keyword_eq(value, "context-stroke") {
        s.rare_mut().svg_fill_paint = Some(value.to_ascii_lowercase());
    } else if value.starts_with("url(") {
        s.rare_mut().svg_fill_paint = Some(value.to_string());
    } else if value.eq_ignore_ascii_case("currentColor") {
        s.rare_mut().svg_fill_paint = None;
    } else if value.eq_ignore_ascii_case("none") {
        s.rare_mut().svg_fill_paint = None;
        s.svg_fill = None;
    } else if let Some(c) = parse_color(v) {
        s.rare_mut().svg_fill_paint = None;
        s.svg_fill = Some(c);
    } else if let Some(c) = super::value_parse::parse_color_with_current_color(value, s.text.color) {
        // `currentcolor` inside a color function computes to itself: the
        // paint resolves it against the used color (css-color-4 §6.4).
        s.rare_mut().svg_fill_paint = Some(value.to_string());
        s.svg_fill = Some(c);
    }
}
pub(super) fn apply_svg_stroke(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    // SVG 2 §13.4 `context-fill`/`context-stroke` compute to themselves;
    // SVG paint resolves them against the context element.
    if super::syntax::keyword_eq(value, "context-fill") || super::syntax::keyword_eq(value, "context-stroke") {
        s.rare_mut().svg_stroke_paint = Some(value.to_ascii_lowercase());
    } else if value.starts_with("url(") {
        s.rare_mut().svg_stroke_paint = Some(value.to_string());
    } else if value.eq_ignore_ascii_case("currentColor") {
        s.rare_mut().svg_stroke_paint = None;
    } else if value.eq_ignore_ascii_case("none") {
        s.rare_mut().svg_stroke_paint = None;
        s.svg_stroke = None;
    } else if let Some(c) = parse_color(v) {
        s.rare_mut().svg_stroke_paint = None;
        s.svg_stroke = Some(c);
    } else if let Some(c) = super::value_parse::parse_color_with_current_color(value, s.text.color) {
        // `currentcolor` inside a color function computes to itself: the
        // paint resolves it against the used color (css-color-4 §6.4).
        s.rare_mut().svg_stroke_paint = Some(value.to_string());
        s.svg_stroke = Some(c);
    }
}
fn apply_opacity(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_opacity_value(v) {
        super::apply::apply_css_value(s, PropertyId::Opacity, &value);
    }
}

fn apply_flood_color(s: &mut ComputedStyle, v: &str) {
    if let Some(color) = parse_color(v) { s.rare_mut().svg_flood_color = color; }
}
fn apply_filter_color_interpolation(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::SvgFilterColorInterpolation::parse(v)
        && s.rare().svg_filter_color_interpolation != value {
        s.rare_mut().svg_filter_color_interpolation = value;
    }
}
/// SVG 2 §13.4.1 `color-interpolation: auto | sRGB | linearRGB` (initial
/// sRGB): the color space of gradient interpolation.
fn apply_color_interpolation(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::SvgFilterColorInterpolation::parse(v)
        && s.rare().svg_color_interpolation != value {
        s.rare_mut().svg_color_interpolation = value;
    }
}
fn copy_color_interpolation(d: &mut ComputedStyle, s: &ComputedStyle) {
    let value = s.rare().svg_color_interpolation;
    if d.rare().svg_color_interpolation != value {
        d.rare_mut().svg_color_interpolation = value;
    }
}
fn copy_filter_color_interpolation(d: &mut ComputedStyle, s: &ComputedStyle) {
    let value = s.rare().svg_filter_color_interpolation;
    if d.rare().svg_filter_color_interpolation != value {
        d.rare_mut().svg_filter_color_interpolation = value;
    }
}
fn copy_flood_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    let rare = d.rare_mut();
    rare.svg_flood_color = s.rare().svg_flood_color;
    rare.specified_svg_paint_props |= crate::types::SPECIFIED_SVG_FLOOD_COLOR;
}
fn apply_flood_opacity(s: &mut ComputedStyle, v: &str) {
    if let Some(alpha) = super::calc::parse_alpha_value(v) { s.rare_mut().svg_flood_opacity = alpha; }
}
fn apply_stop_color(s: &mut ComputedStyle, v: &str) {
    if let Some(color) = parse_color(v) { s.rare_mut().svg_stop_color = color; }
}
fn copy_stop_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_stop_color != s.rare().svg_stop_color { d.rare_mut().svg_stop_color = s.rare().svg_stop_color; }
}
fn apply_stop_opacity(s: &mut ComputedStyle, v: &str) {
    if let Some(alpha) = super::calc::parse_alpha_value(v) { s.rare_mut().svg_stop_opacity = alpha; }
}
fn copy_stop_opacity(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_stop_opacity != s.rare().svg_stop_opacity { d.rare_mut().svg_stop_opacity = s.rare().svg_stop_opacity; }
}
fn apply_lighting_color(s: &mut ComputedStyle, v: &str) {
    if let Some(color) = parse_color(v) { s.rare_mut().svg_lighting_color = color; }
}
fn copy_lighting_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_lighting_color != s.rare().svg_lighting_color { d.rare_mut().svg_lighting_color = s.rare().svg_lighting_color; }
}
fn copy_flood_opacity(d: &mut ComputedStyle, s: &ComputedStyle) {
    let rare = d.rare_mut();
    rare.svg_flood_opacity = s.rare().svg_flood_opacity;
    rare.specified_svg_paint_props |= crate::types::SPECIFIED_SVG_FLOOD_OPACITY;
}

pub(super) fn apply_svg_stroke_width(s: &mut ComputedStyle, v: &str) {
    if let Some(length) = parse_length_checked(v) {
        let valid = match &length {
            CssLength::Px(n)
            | CssLength::Em(n)
            | CssLength::Rem(n)
            | CssLength::FontRelative(n, _)
            | CssLength::Percent(n)
            | CssLength::Vw(n)
            | CssLength::Vh(n)
            | CssLength::LogicalViewport(n, _)
            | CssLength::Vmin(n)
            | CssLength::Vmax(n)
            | CssLength::Cqw(n)
            | CssLength::Cqh(n)
            | CssLength::Cqi(n)
            | CssLength::Cqb(n)
            | CssLength::Cqmin(n)
            | CssLength::Cqmax(n) => n.is_finite() && *n >= 0.0,
            CssLength::Zero
            | CssLength::Calc(_)
            | CssLength::CalcExpr(_)
            | CssLength::Min(_)
            | CssLength::Max(_)
            | CssLength::Clamp(_) => true,
            _ => false,
        };
        if valid {
            s.rare_mut().svg_stroke_width = Some(length);
        }
    }
}

pub(crate) fn set_svg_dasharray(style: &mut ComputedStyle, values: Arc<[CssLength]>) {
    style.rare_mut().svg_stroke_dasharray = (!values.is_empty()).then_some(values);
}

pub(super) fn apply_svg_dasharray(s: &mut ComputedStyle, v: &str) {
    if let Some(values) = super::svg_stroke::parse_dasharray(v) { set_svg_dasharray(s, values); }
}

pub(super) fn copy_svg_dasharray(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_stroke_dasharray.is_some() || s.rare().svg_stroke_dasharray.is_some() {
        d.rare_mut().svg_stroke_dasharray = s.rare().svg_stroke_dasharray.clone();
    }
}

pub(super) fn apply_svg_dashoffset(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::svg_stroke::parse_distance(v, false) {
        s.rare_mut().svg_stroke_dashoffset = Some(value);
    }
}

pub(super) fn copy_svg_dashoffset(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_stroke_dashoffset.is_some() || s.rare().svg_stroke_dashoffset.is_some() {
        d.rare_mut().svg_stroke_dashoffset = s.rare().svg_stroke_dashoffset.clone();
    }
}

pub(super) fn copy_svg_stroke_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_stroke_width.is_some() || s.rare().svg_stroke_width.is_some() {
        d.rare_mut().svg_stroke_width = s.rare().svg_stroke_width.clone();
    }
}

fn copy_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.color = s.text.color;
    if d.text.unforced_color != s.text.unforced_color { d.text.unforced_color = s.text.unforced_color; }
}
fn copy_background_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.background.background_color = s.background.background_color;
    super::apply::copy_current_color_function(d, s, crate::types::CURRENT_COLOR_BACKGROUND);
}
pub(super) fn copy_svg_fill(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.svg_fill = s.svg_fill;
    if d.rare().svg_fill_paint != s.rare().svg_fill_paint {
        d.rare_mut().svg_fill_paint = s.rare().svg_fill_paint.clone();
    }
}
pub(super) fn copy_svg_stroke(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.svg_stroke = s.svg_stroke;
    if d.rare().svg_stroke_paint != s.rare().svg_stroke_paint {
        d.rare_mut().svg_stroke_paint = s.rare().svg_stroke_paint.clone();
    }
}
fn copy_opacity(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.opacity = s.effects.opacity;
    if d.rare().calculated_opacity.is_some() || s.rare().calculated_opacity.is_some() {
        d.rare_mut().calculated_opacity = s.rare().calculated_opacity.clone();
    }
}

// ── Font ────────────────────────────────────────────────────────────────────

fn apply_font_size(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_token(v.trim()).is_some_and(|keyword| keyword.eq_ignore_ascii_case("math")) {
        s.font.font_size_math = true;
        s.font.font_size_keyword = None;
        return;
    }
    if let Some(size) = parse_font_size_checked(v) {
        s.font.font_size_math = false;
        // Absolute keywords keep their `medium` multiple; relative units are
        // combined with the parent's when the size resolves.
        s.font.font_size_keyword = match (&size, super::syntax::keyword_token(v.trim())) {
            (CssLength::Px(px), Some(_)) => Some(px / 16.0),
            _ => None,
        };
        s.font.font_size = size;
    }
}
fn apply_math_depth(s: &mut ComputedStyle, v: &str) {
    use crate::types::MathDepthRule;
    let value = v.trim();
    let rule = if super::syntax::keyword_token(value).is_some_and(|keyword| keyword.eq_ignore_ascii_case("auto-add")) {
        Some(MathDepthRule::AutoAdd)
    } else if let Some(body) = value.get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("add("))
        .and_then(|_| value.get(4..))
        .and_then(|body| body.strip_suffix(')'))
    {
        super::calc::parse_css_integer(body.trim()).map(MathDepthRule::Add)
    } else {
        super::calc::parse_css_integer(value).map(MathDepthRule::Absolute)
    };
    if let Some(rule) = rule { s.font.math_depth_specified = Some(rule); }
}
fn apply_math_style(s: &mut ComputedStyle, v: &str) {
    use crate::types::MathStyle;
    match v.trim().to_ascii_lowercase().as_str() {
        "normal" => s.font.math_style = MathStyle::Normal,
        "compact" => s.font.math_style = MathStyle::Compact,
        _ => {}
    }
}
fn apply_font_family(s: &mut ComputedStyle, v: &str) {
    if let Some(families) = super::apply::normalize_font_families_memo(v) {
        s.font.font_family = families;
        s.font.sync_family_locale();
    }
}
fn apply_font_weight(s: &mut ComputedStyle, v: &str) {
    let lower = super::font::font_keyword(v).unwrap_or_default();
    s.font.font_weight = match lower.as_str() {
        "normal" => FontWeight::Normal,
        "bold" => FontWeight::Bold,
        "bolder" => super::font::relative_bolder(s.relative_font_weight_base.unwrap_or(s.font.font_weight)),
        "lighter" => super::font::relative_lighter(s.relative_font_weight_base.unwrap_or(s.font.font_weight)),
        _ => super::font::parse_absolute_font_weight(v).unwrap_or(s.font.font_weight),
    };
}

fn apply_font_style(s: &mut ComputedStyle, v: &str) {
    let Some((style, angle)) = super::font_face::parse_font_style(v) else {
        return;
    };
    crate::set_if_changed!(s.font.font_style, style);
    crate::set_if_changed!(s.font.font_style_oblique_angle, angle);
}
fn apply_font(s: &mut ComputedStyle, v: &str) {
    super::apply_font_shorthand(s, v);
}
fn apply_font_variation_settings(s: &mut ComputedStyle, v: &str) {
    let Some(settings) = super::font::parse_variation_settings_checked(v) else {
        return;
    };
    let settings = super::font::computed_font_settings(settings);
    if s.rare().font_variation_settings != settings {
        s.rare_mut().font_variation_settings = settings;
    }
}
fn apply_font_feature_settings(s: &mut ComputedStyle, v: &str) {
    let Some(settings) = super::font::parse_feature_settings_checked(v) else {
        return;
    };
    let settings = super::font::computed_font_settings(settings);
    if s.rare().font_feature_settings != settings {
        let rare = s.rare_mut();
        rare.font_feature_settings = settings;
        rare.compiled_font_feature_settings = None;
        let features = s.explicit_font_features();
        if features.is_some() {
            s.rare_mut().compiled_font_feature_settings = features;
        }
    }
}

#[cfg(test)]
mod compiled_font_feature_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn feature_metadata_is_shared_and_replaced_only_when_settings_change() {
        let mut style = ComputedStyle::default();
        assert!(style.shaping_font_features().is_none());
        apply_font_feature_settings(&mut style, "\"liga\" off, \"kern\" on, \"liga\" on");
        assert_eq!(style.rare().font_feature_settings, vec![("kern".into(), 1), ("liga".into(), 1)]);
        let first = style.shaping_font_features().unwrap();
        apply_font_feature_settings(&mut style, "\"kern\" 1, \"liga\" 1");
        assert!(Arc::ptr_eq(&first, &style.shaping_font_features().unwrap()));
        apply_font_feature_settings(&mut style, "\"invalid\" on");
        assert!(Arc::ptr_eq(&first, &style.shaping_font_features().unwrap()));
        let mut child = ComputedStyle::default();
        copy_font_feature_settings(&mut child, &style);
        assert!(Arc::ptr_eq(&first, &child.shaping_font_features().unwrap()));
        apply_font_feature_settings(&mut child, "normal");
        assert!(child.shaping_font_features().is_none());
        assert!(child.rare().compiled_font_feature_settings.is_none());
        assert!(Arc::ptr_eq(&first, &style.shaping_font_features().unwrap()));
    }

    #[test]
    fn direct_style_changes_cannot_reuse_stale_feature_metadata() {
        let mut style = ComputedStyle::default();
        apply_font_feature_settings(&mut style, "\"liga\" on");
        let first = style.shaping_font_features().unwrap();
        style.rare_mut().font_feature_settings[0].1 = 0;
        let changed = style.shaping_font_features().unwrap();
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_eq!(changed.features[0].value, 0);
        apply_font(&mut style, "20px serif");
        assert!(style.shaping_font_features().is_none());
        assert!(style.rare().compiled_font_feature_settings.is_none());
    }
}
fn apply_font_variant(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = super::font::parse_font_variant_shorthand(v) else { return; };
    s.font.small_caps = matches!(parsed.caps.as_str(), "small-caps" | "all-small-caps");
    s.font.font_variant_ligatures = parsed.ligatures;
    s.font.font_variant_caps = parsed.caps;
    s.font.font_variant_alternates = parsed.alternates;
    s.font.font_variant_numeric = parsed.numeric;
    s.font.font_variant_east_asian = parsed.east_asian;
    s.font.font_variant_position = parsed.position;
    s.font.font_variant_emoji = parsed.emoji;
}
fn apply_font_variant_caps(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::font::parse_font_variant_keyword(v, PropertyId::FontVariantCaps) else { return; };
    s.font.small_caps = matches!(value.as_str(), "small-caps" | "all-small-caps");
    s.font.font_variant_caps = value;
}
fn apply_font_variant_alternates(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_alternates(v) {
        s.font.font_variant_alternates = value;
    }
}
fn apply_font_variant_east_asian(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_groups(v, PropertyId::FontVariantEastAsian)
    {
        s.font.font_variant_east_asian = value;
    }
}
fn apply_font_variant_emoji(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_keyword(v, PropertyId::FontVariantEmoji) {
        s.font.font_variant_emoji = value;
    }
}
fn apply_font_variant_ligatures(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_groups(v, PropertyId::FontVariantLigatures)
    {
        s.font.font_variant_ligatures = value;
    }
}

pub(super) fn parse_font_kerning(v: &str) -> Option<webcanvas::canvas::FontKerning> {
    let keyword = super::syntax::keyword_token(v)?;
    webcanvas::canvas::FontKerning::parse(&keyword.to_ascii_lowercase())
}

fn apply_font_kerning(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_font_kerning(v) {
        s.font.font_kerning = value;
    }
}

fn copy_font_kerning(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_kerning = s.font.font_kerning;
}
fn apply_font_variant_numeric(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_groups(v, PropertyId::FontVariantNumeric) {
        s.font.font_variant_numeric = value;
    }
}
fn apply_font_variant_position(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_keyword(v, PropertyId::FontVariantPosition) {
        s.font.font_variant_position = value;
    }
}
fn apply_font_stretch(s: &mut ComputedStyle, v: &str) {
    if let Some(width) = super::font::parse_font_width(v) {
        s.font.font_stretch = width;
    }
}
/// css-fonts-4 `font-synthesis: none | [weight || [style | oblique-only] ||
/// small-caps || position]`, as (weight, style, small-caps, position).
/// ASCII case-insensitive; `auto` and repeated or conflicting keywords are
/// invalid (WPT `font-synthesis-valid`/`-invalid`).
pub(crate) fn parse_font_synthesis(v: &str) -> Option<(bool, FontSynthesisStyle, bool, bool)> {
    let tokens = super::syntax::split_component_tokens(v);
    if let [only] = tokens.as_slice() && super::syntax::keyword_eq(only, "none") {
        return Some((false, FontSynthesisStyle::None, false, false));
    }
    if tokens.is_empty() { return None; }
    let (mut weight, mut style, mut small_caps, mut position) = (false, None, false, false);
    for token in tokens {
        let keyword = super::syntax::keyword_token(token)?.to_ascii_lowercase();
        let flag = match keyword.as_str() {
            "weight" => &mut weight,
            "small-caps" => &mut small_caps,
            "position" => &mut position,
            "style" | "oblique-only" if style.is_none() => {
                style = Some(if keyword == "style" { FontSynthesisStyle::Auto } else { FontSynthesisStyle::ObliqueOnly });
                continue;
            }
            _ => return None,
        };
        if std::mem::replace(flag, true) { return None; }
    }
    Some((weight, style.unwrap_or(FontSynthesisStyle::None), small_caps, position))
}

fn apply_font_synthesis(s: &mut ComputedStyle, v: &str) {
    let Some((weight, style, small_caps, position)) = parse_font_synthesis(v) else { return };
    s.font.font_synthesis_weight = weight;
    s.font.font_synthesis_style = style;
    s.font.font_synthesis_small_caps = small_caps;
    s.font.font_synthesis_position = position;
}
fn apply_font_synthesis_weight(s: &mut ComputedStyle, v: &str) {
    if let Some(enabled) = parse_font_synthesis_longhand(v) {
        s.font.font_synthesis_weight = enabled;
    }
}
fn apply_font_synthesis_style(s: &mut ComputedStyle, v: &str) {
    let Some(keyword) = super::syntax::keyword_token(v) else { return; };
    s.font.font_synthesis_style = match keyword.to_ascii_lowercase().as_str() {
        "auto" => FontSynthesisStyle::Auto,
        "none" => FontSynthesisStyle::None,
        "oblique-only" => FontSynthesisStyle::ObliqueOnly,
        _ => return,
    };
}
fn apply_font_synthesis_small_caps(s: &mut ComputedStyle, v: &str) {
    if let Some(enabled) = parse_font_synthesis_longhand(v) {
        s.font.font_synthesis_small_caps = enabled;
    }
}
fn apply_font_synthesis_position(s: &mut ComputedStyle, v: &str) {
    if let Some(enabled) = parse_font_synthesis_longhand(v) {
        s.font.font_synthesis_position = enabled;
    }
}
fn parse_font_synthesis_longhand(v: &str) -> Option<bool> {
    match v.trim() {
        "auto" => Some(true),
        "none" => Some(false),
        _ => None,
    }
}
fn apply_line_height(s: &mut ComputedStyle, v: &str) {
    if let Some(height) = super::value_parse::parse_line_height_checked(v) {
        s.font.line_height = height;
    }
}

fn copy_font_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_size = s.font.font_size.clone();
    d.font.font_size_keyword = s.font.font_size_keyword;
    d.font.font_size_math = false;
}
fn copy_math_depth(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.math_depth = s.font.math_depth;
    d.font.math_depth_specified = None;
}
fn copy_math_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.math_style = s.font.math_style;
}
fn copy_font_family(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_family.clone_from(&s.font.font_family);
    d.font.sync_family_locale();
}
fn copy_font_weight(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_weight = s.font.font_weight;
}
fn copy_font_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_style = s.font.font_style;
    d.font.font_style_oblique_angle = s.font.font_style_oblique_angle;
}
fn copy_line_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.line_height = s.font.line_height.clone();
}
fn copy_font_variation_settings(d: &mut ComputedStyle, s: &ComputedStyle) {
    if !d.rare().font_variation_settings.is_empty() || !s.rare().font_variation_settings.is_empty() {
        d.rare_mut().font_variation_settings = s.rare().font_variation_settings.clone();
    }
}
fn copy_font_feature_settings(d: &mut ComputedStyle, s: &ComputedStyle) {
    if !d.rare().font_feature_settings.is_empty() || !s.rare().font_feature_settings.is_empty() {
        d.rare_mut().font_feature_settings = s.rare().font_feature_settings.clone();
        d.rare_mut().compiled_font_feature_settings = s.rare().compiled_font_feature_settings.clone();
    }
}
fn copy_font_variant(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.small_caps = s.font.small_caps;
    d.font.font_variant_caps.clone_from(&s.font.font_variant_caps);
}
fn copy_font_variant_caps(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.small_caps = s.font.small_caps;
    d.font.font_variant_caps.clone_from(&s.font.font_variant_caps);
}
fn copy_font_variant_alternates(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_variant_alternates.clone_from(&s.font.font_variant_alternates);
}
fn copy_font_variant_east_asian(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_variant_east_asian.clone_from(&s.font.font_variant_east_asian);
}
fn apply_font_palette(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font_palette::parse_font_palette(v)
        && s.font.font_palette != value {
        s.font.font_palette = value;
    }
}
fn copy_font_palette(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.font.font_palette != s.font.font_palette { d.font.font_palette.clone_from(&s.font.font_palette); }
}
fn copy_font_variant_emoji(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_variant_emoji.clone_from(&s.font.font_variant_emoji);
}
fn copy_font_variant_ligatures(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_variant_ligatures.clone_from(&s.font.font_variant_ligatures);
}
fn copy_font_variant_numeric(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_variant_numeric.clone_from(&s.font.font_variant_numeric);
}
fn copy_font_variant_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_variant_position.clone_from(&s.font.font_variant_position);
}
fn copy_font_stretch(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_stretch = s.font.font_stretch;
}
fn copy_font_synthesis_weight(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_synthesis_weight = s.font.font_synthesis_weight;
}
fn copy_font_synthesis_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_synthesis_style = s.font.font_synthesis_style;
}
fn copy_font_synthesis_small_caps(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_synthesis_small_caps = s.font.font_synthesis_small_caps;
}
fn copy_font_synthesis_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.font_synthesis_position = s.font.font_synthesis_position;
}

// ── Text ────────────────────────────────────────────────────────────────────

fn apply_text_align(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("left", TextAlign::Left), ("right", TextAlign::Right), ("center", TextAlign::Center), ("justify", TextAlign::Justify), ("end", TextAlign::End), ("start", TextAlign::Start), ("-webkit-left", TextAlign::Left), ("-webkit-right", TextAlign::Right), ("-webkit-center", TextAlign::Center), ("justify-all", TextAlign::Justify)]) {
        s.text.text_align = value;
        s.text.text_align_legacy = v.trim_start().get(..8).is_some_and(|p| p.eq_ignore_ascii_case("-webkit-"));
    }
    // css-text-3 §7.1: `justify-all` also justifies the last line, as
    // `text-align-last: justify` (WPT `text-align-justifyall-*`).
    if v.trim().eq_ignore_ascii_case("justify-all") && s.rare().text_align_last != Some(TextAlign::Justify) {
        s.rare_mut().text_align_last = Some(TextAlign::Justify);
    }
}
fn apply_text_align_last(s: &mut ComputedStyle, v: &str) {
    let align = match v.to_ascii_lowercase().as_str() {
        "auto" => None,
        "left" => Some(TextAlign::Left),
        "right" => Some(TextAlign::Right),
        "center" => Some(TextAlign::Center),
        "justify" => Some(TextAlign::Justify),
        "start" => Some(TextAlign::Start),
        "end" => Some(TextAlign::End),
        _ => return,
    };
    if s.rare().text_align_last != align {
        s.rare_mut().text_align_last = align;
    }
}
fn copy_text_align_last(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_align_last != s.rare().text_align_last {
        d.rare_mut().text_align_last = s.rare().text_align_last;
    }
}
fn apply_text_transform(s: &mut ComputedStyle, v: &str) {
    // `none | [capitalize | uppercase | lowercase] || full-width || full-size-kana | math-auto`.
    if let Some((value, extra)) = super::case_mapping::parse_text_transform(v) {
        s.text.text_transform = value;
        s.text.text_transform_extra = extra;
    }
}
/// `text-indent: hanging` (css-text-3 §7.1): every line but the ones that
/// would be indented is.
pub(crate) const TEXT_INDENT_HANGING: u8 = 1;
/// `text-indent: each-line`: lines after a forced break are indented too.
pub(crate) const TEXT_INDENT_EACH_LINE: u8 = 2;
/// Not a keyword: an anonymous block after an in-flow block sibling, whose
/// first line is no first formatted line (css-text-3 §7.1).
pub(crate) const TEXT_INDENT_CONTINUATION: u8 = 4;

/// css-text-3 §7.1 `<length-percentage> && hanging? && each-line?`, read
/// on component values so `calc()`, `min()`, `max()` and `clamp()` stay
/// whole; one keyword of each at most and exactly one length. The single
/// grammar behind `apply`, `@supports` and the specified serialization.
pub(crate) fn parse_text_indent(v: &str) -> Option<(CssLength, u8)> {
    let mut length = None;
    let mut flags = 0u8;
    for token in super::syntax::split_component_values(v) {
        let keyword = super::syntax::keyword_token(token).map(|word| word.to_ascii_lowercase());
        let flag = match keyword.as_deref() {
            Some("hanging") => TEXT_INDENT_HANGING,
            Some("each-line") => TEXT_INDENT_EACH_LINE,
            _ => 0,
        };
        if flag != 0 {
            if flags & flag != 0 { return None; }
            flags |= flag;
            continue;
        }
        if length.is_some() || !super::supports::length(token, true, true) { return None; }
        length = Some(parse_length(token));
    }
    Some((length?, flags))
}

/// The canonical text of a valid `text-indent` with keywords: the length,
/// then `hanging`, then `each-line` (CSSOM shortest serialization; WPT
/// `css-text/parsing/text-indent-valid.html`). `None` keeps the text as is.
pub(crate) fn canonical_text_indent(v: &str) -> Option<String> {
    let (_, flags) = parse_text_indent(v)?;
    if flags == 0 { return None; }
    let length = super::syntax::split_component_values(v).into_iter()
        .find(|token| super::syntax::keyword_token(token).is_none_or(|word|
            !word.eq_ignore_ascii_case("hanging") && !word.eq_ignore_ascii_case("each-line")))?;
    let mut out = length.to_string();
    if flags & TEXT_INDENT_HANGING != 0 { out.push_str(" hanging"); }
    if flags & TEXT_INDENT_EACH_LINE != 0 { out.push_str(" each-line"); }
    Some(out)
}

fn apply_text_indent(s: &mut ComputedStyle, v: &str) {
    if let Some((length, flags)) = parse_text_indent(v) {
        s.text.text_indent = length;
        s.text.text_indent_flags = flags;
    }
}
fn apply_letter_spacing(s: &mut ComputedStyle, v: &str) {
    s.font.letter_spacing = parse_length(v);
}
fn apply_word_spacing(s: &mut ComputedStyle, v: &str) {
    s.font.word_spacing = parse_length(v);
}
fn apply_white_space(s: &mut ComputedStyle, v: &str) {
    if let Some(mode) = super::rule::parse_white_space_keyword(v) {
        s.text.white_space = mode;
    }
}
fn apply_white_space_collapse(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::rule::parse_white_space_collapse(v) {
        s.text.white_space.collapse = value;
    }
}
fn apply_text_wrap_mode(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::rule::parse_text_wrap_mode(v) {
        s.text.white_space.wrap_mode = value;
    }
}
fn apply_text_wrap_style(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::rule::parse_text_wrap_style(v) {
        s.text.text_wrap_style = value;
    }
}
fn copy_white_space_collapse(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.white_space.collapse = s.text.white_space.collapse;
}
fn copy_text_wrap_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.white_space.wrap_mode = s.text.white_space.wrap_mode;
}
fn copy_text_wrap_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_wrap_style = s.text.text_wrap_style;
}
pub(crate) fn parse_direction(value: &str) -> Option<Direction> {
    keyword(value, &[("ltr", Direction::LTR), ("rtl", Direction::RTL)])
}
fn apply_direction(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_direction(v) { s.text.direction = value; }
}
fn apply_visibility(s: &mut ComputedStyle, v: &str) {
    let Some((visible, collapse)) = keyword(v, &[("visible", (true, false)), ("hidden", (false, false)),
        ("collapse", (false, true))]) else { return };
    s.text.visibility = visible;
    s.text.visibility_collapse = collapse;
}
fn apply_cursor(s: &mut ComputedStyle, v: &str) {
    // The images before the keyword (css-ui-4 §6.1) stay as written.
    let images = v.rfind(',').map(|comma| v[..comma].trim()).filter(|images| !images.is_empty());
    if s.rare().cursor_images.as_deref() != images {
        s.rare_mut().cursor_images = images.map(Into::into);
    }
    let keyword = v.split(',').last().unwrap_or(v).trim().to_ascii_lowercase();
    s.text.cursor = match keyword.as_str() {
        "pointer" => CSSCursor::Pointer,
        "text" => CSSCursor::Text,
        "default" => CSSCursor::Default,
        "move" => CSSCursor::Move,
        "not-allowed" => CSSCursor::NotAllowed,
        "grab" => CSSCursor::Grab,
        "grabbing" => CSSCursor::Grabbing,
        "copy" => CSSCursor::Copy,
        "cell" => CSSCursor::Cell,
        "context-menu" => CSSCursor::ContextMenu,
        "all-scroll" => CSSCursor::AllScroll,
        "zoom-in" => CSSCursor::ZoomIn,
        "zoom-out" => CSSCursor::ZoomOut,
        "col-resize" => CSSCursor::ColResize,
        "row-resize" => CSSCursor::RowResize,
        "ew-resize" => CSSCursor::ColResize,
        "ns-resize" => CSSCursor::RowResize,
        "crosshair" => CSSCursor::Crosshair,
        "help" => CSSCursor::Help,
        "wait" => CSSCursor::Wait,
        "progress" => CSSCursor::Wait,
        "none" => CSSCursor::None,
        "n-resize" => CSSCursor::NResize,
        "e-resize" => CSSCursor::EResize,
        "s-resize" => CSSCursor::SResize,
        "w-resize" => CSSCursor::WResize,
        "ne-resize" => CSSCursor::NEResize,
        "nw-resize" => CSSCursor::NWResize,
        "se-resize" => CSSCursor::SEResize,
        "sw-resize" => CSSCursor::SWResize,
        "nesw-resize" => CSSCursor::NEResize,
        "nwse-resize" => CSSCursor::NWResize,
        _ => CSSCursor::Auto,
    };
}

fn copy_text_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_align = s.text.text_align;
    d.text.text_align_legacy = s.text.text_align_legacy;
}
fn copy_text_transform(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_transform = s.text.text_transform;
    d.text.text_transform_extra = s.text.text_transform_extra;
}
fn copy_text_indent(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_indent = s.text.text_indent.clone();
    d.text.text_indent_flags = s.text.text_indent_flags;
}
fn copy_letter_spacing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.letter_spacing = s.font.letter_spacing.clone();
}
fn copy_word_spacing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font.word_spacing = s.font.word_spacing.clone();
}
fn copy_white_space(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.white_space = s.text.white_space;
}
fn copy_direction(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.direction = s.text.direction;
}
fn copy_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.visibility = s.text.visibility;
    d.text.visibility_collapse = s.text.visibility_collapse;
}
fn copy_cursor(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.cursor = s.text.cursor;
    if d.rare().cursor_images != s.rare().cursor_images {
        d.rare_mut().cursor_images = s.rare().cursor_images.clone();
    }
}

/// One `cursor` image to try (css-ui-4 §6.1), in order: its URL (an
/// `image-set()` contributes the option css-images-4 §4.2 picks for the
/// device pixel ratio), that option's resolution, and the authored hotspot
/// in CSS pixels of the image's natural size, if any.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorImageCandidate {
    pub url: String,
    pub resolution: f32,
    pub hotspot: Option<(f32, f32)>,
}

impl CursorImageCandidate {
    /// The hotspot in the bitmap's own pixels: css-ui-4 gives it in the
    /// image's natural coordinate space (CSS px), and a `2x` option has two
    /// bitmap pixels per CSS pixel. It is clamped into the bitmap.
    pub fn hotspot_in_pixels(&self, width: u32, height: u32) -> (u32, u32) {
        let (x, y) = self.hotspot.unwrap_or((0.0, 0.0));
        let to_px = |value: f32, size: u32| (value * self.resolution).round()
            .clamp(0.0, size.saturating_sub(1) as f32) as u32;
        (to_px(x, width), to_px(y, height))
    }
}

/// The cursor images of a stored `cursor_images` list for
/// `device_pixel_ratio`, in the order to try them; `light-dark()` takes its
/// light image.
pub fn cursor_image_candidates(images: &str, device_pixel_ratio: f32) -> Vec<CursorImageCandidate> {
    let mut out = Vec::new();
    for item in crate::css::value_parse::split_top_level_commas(images) {
        let tokens = crate::css::value_parse::split_css_values(item.trim());
        let (image, hotspot) = match tokens.as_slice() {
            [image] => (image.trim(), None),
            [image, x, y] => match (super::calc::parse_css_number(x), super::calc::parse_css_number(y)) {
                (Some(x), Some(y)) => (image.trim(), Some((x as f32, y as f32))),
                _ => continue,
            },
            _ => continue,
        };
        let mut image = image;
        if let Some(inner) = super::syntax::name_token(image).filter(|(name, _, function)| *function
            && name.eq_ignore_ascii_case("light-dark")).and_then(|_| image.find('(')
                .and_then(|open| image[open + 1..].strip_suffix(')')))
        {
            let Some(light) = crate::css::value_parse::split_top_level_commas(inner).first().copied() else { continue };
            image = light.trim();
        }
        let choice = if is_image_set_function(image) {
            image_set_choice_for_device_pixel_ratio(image, device_pixel_ratio)
        } else {
            super::apply::parse_url_function(image).filter(|(_, end)| *end == image.len())
                .map(|(url, _)| (url, 1.0))
        };
        if let Some((url, resolution)) = choice.filter(|(url, _)| !url.is_empty()) {
            out.push(CursorImageCandidate { url, resolution: resolution.max(f32::MIN_POSITIVE), hotspot });
        }
    }
    out
}

// ── Display & Layout ────────────────────────────────────────────────────────

/// One keyword from `table`, ASCII case-insensitively; anything else is an
/// invalid declaration, which must leave the property alone (css-syntax-3
/// §8; WPT `*/parsing/*-invalid.html`).
fn keyword<T: Copy>(v: &str, table: &[(&str, T)]) -> Option<T> {
    let v = v.trim();
    table.iter().find(|(name, _)| v.eq_ignore_ascii_case(name)).map(|&(_, value)| value)
}

fn apply_display(s: &mut ComputedStyle, v: &str) {
    // An invalid value is a dropped declaration: it must not change `display`.
    let Some(value) = super::display_value::parse_display_value(v) else { return };
    s.box_.normal_flow_display = None;
    s.box_.display = value.display;
    s.box_.list_item = value.list_item;
    s.box_.block_ruby = value.block_ruby;
    s.box_.grid_lanes = value.grid_lanes;
    s.box_.ruby_part = value.ruby_part;
    s.box_.webkit_box = super::display_value::is_webkit_box_keyword(v);
    set_layout_name(s, value.layout_name);
}

/// `RareStyle::layout_name`, allocating rare storage only for a
/// `layout()` value.
pub(crate) fn set_layout_name(s: &mut ComputedStyle, name: u32) {
    if s.rare.as_deref().map_or(0, |rare| rare.layout_name) != name { s.rare_mut().layout_name = name; }
}
fn apply_position(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("static", Position::Static), ("relative", Position::Relative), ("absolute", Position::Absolute), ("fixed", Position::Fixed), ("sticky", Position::Sticky)]) { s.box_.position = value; }
}
fn apply_z_index(s: &mut ComputedStyle, v: &str) {
    if v.eq_ignore_ascii_case("auto") {
        super::apply::apply_integer_value(s, PropertyId::ZIndex, 0);
        s.box_.z_index_is_auto = true;
    } else if let Some(value) = super::calc::parse_layout_integer_value(v) {
        super::apply::apply_css_value(s, PropertyId::ZIndex, &value);
    }
}
fn apply_float(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("none", Float::None), ("left", Float::Left), ("right", Float::Right),
        ("inline-start", Float::InlineStart), ("inline-end", Float::InlineEnd)]) { s.box_.float = value; }
    // Blockification is settled once, after the whole declaration block, by
    // `finalize_display` — doing it here would depend on declaration order.
}
fn apply_clear(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("none", Clear::None), ("left", Clear::Left), ("right", Clear::Right), ("both", Clear::Both), ("inline-start", Clear::InlineStart), ("inline-end", Clear::InlineEnd)]) { s.box_.clear = value; }
}
fn apply_box_sizing(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("content-box", BoxSizing::ContentBox), ("border-box", BoxSizing::BorderBox)]) { s.box_.box_sizing = value; }
}
const OVERFLOW_KEYWORDS: &[(&str, Overflow)] = &[("visible", Overflow::Visible), ("hidden", Overflow::Hidden),
    ("clip", Overflow::Clip), ("scroll", Overflow::Scroll), ("auto", Overflow::Auto),
    // css-overflow-3 §3.1 legacy alias.
    ("overlay", Overflow::Auto)];
fn apply_overflow_x(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, OVERFLOW_KEYWORDS) { s.box_.overflow_x = value; }
}
fn apply_overflow_y(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, OVERFLOW_KEYWORDS) { s.box_.overflow_y = value; }
}
fn apply_overflow(s: &mut ComputedStyle, v: &str) {
    let mut parts = v.split_ascii_whitespace();
    let Some(first) = parts.next().and_then(|part| keyword(part, OVERFLOW_KEYWORDS)) else { return };
    let second = match parts.next() {
        Some(part) => match keyword(part, OVERFLOW_KEYWORDS) { Some(value) => value, None => return },
        None => first,
    };
    if parts.next().is_some() {
        return;
    }
    s.box_.overflow_x = first;
    s.box_.overflow_y = second;
}

fn copy_display(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.display = s.box_.display;
    d.box_.list_item = s.box_.list_item;
    d.box_.block_ruby = s.box_.block_ruby;
    d.box_.grid_lanes = s.box_.grid_lanes;
    d.box_.ruby_part = s.box_.ruby_part;
    d.box_.webkit_box = s.box_.webkit_box;
    d.box_.normal_flow_display = None;
    set_layout_name(d, s.rare.as_deref().map_or(0, |rare| rare.layout_name));
}
fn copy_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.position = s.box_.position;
}
fn copy_z_index(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.z_index = s.box_.z_index;
    d.box_.z_index_is_auto = s.box_.z_index_is_auto;
    if d.rare().calculated_z_index.is_some() || s.rare().calculated_z_index.is_some() {
        d.rare_mut().calculated_z_index = s.rare().calculated_z_index.clone();
    }
}
fn copy_float(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.float = s.box_.float;
}
fn copy_clear(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.clear = s.box_.clear;
}
fn copy_box_sizing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.box_sizing = s.box_.box_sizing;
}
fn copy_overflow_x(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.overflow_x = s.box_.overflow_x;
}
fn copy_overflow_y(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.overflow_y = s.box_.overflow_y;
}

// ── Position offsets ────────────────────────────────────────────────────────

fn apply_top(s: &mut ComputedStyle, v: &str) {
    s.box_.top = super::anchor::parse_inset(v);
}
fn apply_right(s: &mut ComputedStyle, v: &str) {
    s.box_.right = super::anchor::parse_inset(v);
}
fn apply_bottom(s: &mut ComputedStyle, v: &str) {
    s.box_.bottom = super::anchor::parse_inset(v);
}
fn apply_left(s: &mut ComputedStyle, v: &str) {
    s.box_.left = super::anchor::parse_inset(v);
}

fn copy_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.top = s.box_.top.clone();
}
fn copy_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.right = s.box_.right.clone();
}
fn copy_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.bottom = s.box_.bottom.clone();
}
fn copy_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.left = s.box_.left.clone();
}

// ── Border ──────────────────────────────────────────────────────────────────

fn apply_border(s: &mut ComputedStyle, v: &str) {
    super::apply::reset_to_initial(s, super::properties::PropertyId::BorderImage);
    let border = &mut *s.border;
    reset_border_side(
        &mut border.border_top_width,
        &mut border.border_top_style,
        &mut border.border_top_color,
    );
    reset_border_side(
        &mut border.border_right_width,
        &mut border.border_right_style,
        &mut border.border_right_color,
    );
    reset_border_side(
        &mut border.border_bottom_width,
        &mut border.border_bottom_style,
        &mut border.border_bottom_color,
    );
    reset_border_side(
        &mut border.border_left_width,
        &mut border.border_left_style,
        &mut border.border_left_color,
    );
    super::apply_border_shorthand(s, v);
}
fn reset_border_side(width: &mut CssLength, style: &mut BorderStyle, color: &mut Color) {
    *width = CssLength::Px(3.0);
    *style = BorderStyle::None;
    *color = Color::BLACK;
}
fn apply_border_width(s: &mut ComputedStyle, v: &str) {
    let border = &mut *s.border;
    super::apply_shorthand_4(
        v,
        &mut border.border_top_width,
        &mut border.border_right_width,
        &mut border.border_bottom_width,
        &mut border.border_left_width,
        parse_length,
    );
}
fn apply_border_style_sh(s: &mut ComputedStyle, v: &str) {
    let parts = super::syntax::split_component_tokens(v);
    match parts.len() {
        1 => {
            let bs = super::parse_border_style(parts[0]);
            s.border.border_top_style = bs;
            s.border.border_right_style = bs;
            s.border.border_bottom_style = bs;
            s.border.border_left_style = bs;
        }
        2 => {
            let tb = super::parse_border_style(parts[0]);
            let rl = super::parse_border_style(parts[1]);
            s.border.border_top_style = tb;
            s.border.border_bottom_style = tb;
            s.border.border_right_style = rl;
            s.border.border_left_style = rl;
        }
        3 => {
            s.border.border_top_style = super::parse_border_style(parts[0]);
            let rl = super::parse_border_style(parts[1]);
            s.border.border_right_style = rl;
            s.border.border_left_style = rl;
            s.border.border_bottom_style = super::parse_border_style(parts[2]);
        }
        4 => {
            s.border.border_top_style = super::parse_border_style(parts[0]);
            s.border.border_right_style = super::parse_border_style(parts[1]);
            s.border.border_bottom_style = super::parse_border_style(parts[2]);
            s.border.border_left_style = super::parse_border_style(parts[3]);
        }
        _ => {}
    }
}
fn apply_border_color_sh(s: &mut ComputedStyle, v: &str) {
    let parts = super::syntax::split_component_tokens(v);
    match parts.len() {
        1 => {
            let bc = parse_color(parts[0]).unwrap_or(Color::BLACK);
            s.border.border_top_color = bc;
            s.border.border_right_color = bc;
            s.border.border_bottom_color = bc;
            s.border.border_left_color = bc;
        }
        2 => {
            let tb = parse_color(parts[0]).unwrap_or(Color::BLACK);
            let rl = parse_color(parts[1]).unwrap_or(Color::BLACK);
            s.border.border_top_color = tb;
            s.border.border_bottom_color = tb;
            s.border.border_right_color = rl;
            s.border.border_left_color = rl;
        }
        3 => {
            s.border.border_top_color = parse_color(parts[0]).unwrap_or(Color::BLACK);
            let rl = parse_color(parts[1]).unwrap_or(Color::BLACK);
            s.border.border_right_color = rl;
            s.border.border_left_color = rl;
            s.border.border_bottom_color = parse_color(parts[2]).unwrap_or(Color::BLACK);
        }
        4 => {
            s.border.border_top_color = parse_color(parts[0]).unwrap_or(Color::BLACK);
            s.border.border_right_color = parse_color(parts[1]).unwrap_or(Color::BLACK);
            s.border.border_bottom_color = parse_color(parts[2]).unwrap_or(Color::BLACK);
            s.border.border_left_color = parse_color(parts[3]).unwrap_or(Color::BLACK);
        }
        _ => {}
    }
}
fn apply_border_top_width(s: &mut ComputedStyle, v: &str) {
    s.border.border_top_width = parse_length(v);
}
fn apply_border_right_width(s: &mut ComputedStyle, v: &str) {
    s.border.border_right_width = parse_length(v);
}
fn apply_border_bottom_width(s: &mut ComputedStyle, v: &str) {
    s.border.border_bottom_width = parse_length(v);
}
fn apply_border_left_width(s: &mut ComputedStyle, v: &str) {
    s.border.border_left_width = parse_length(v);
}
fn apply_border_top_style(s: &mut ComputedStyle, v: &str) {
    s.border.border_top_style = super::parse_border_style(v);
}
fn apply_border_right_style(s: &mut ComputedStyle, v: &str) {
    s.border.border_right_style = super::parse_border_style(v);
}
fn apply_border_bottom_style(s: &mut ComputedStyle, v: &str) {
    s.border.border_bottom_style = super::parse_border_style(v);
}
fn apply_border_left_style(s: &mut ComputedStyle, v: &str) {
    s.border.border_left_style = super::parse_border_style(v);
}
fn apply_border_top_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border.border_top_color = c;
    }
}
fn apply_border_right_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border.border_right_color = c;
    }
}
fn apply_border_bottom_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border.border_bottom_color = c;
    }
}
fn apply_border_left_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border.border_left_color = c;
    }
}

fn apply_border_top_sh(s: &mut ComputedStyle, v: &str) {
    let border = &mut *s.border;
    reset_border_side(
        &mut border.border_top_width,
        &mut border.border_top_style,
        &mut border.border_top_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut border.border_top_width,
        &mut border.border_top_style,
        &mut border.border_top_color,
    );
}
fn apply_border_right_sh(s: &mut ComputedStyle, v: &str) {
    let border = &mut *s.border;
    reset_border_side(
        &mut border.border_right_width,
        &mut border.border_right_style,
        &mut border.border_right_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut border.border_right_width,
        &mut border.border_right_style,
        &mut border.border_right_color,
    );
}
fn apply_border_bottom_sh(s: &mut ComputedStyle, v: &str) {
    let border = &mut *s.border;
    reset_border_side(
        &mut border.border_bottom_width,
        &mut border.border_bottom_style,
        &mut border.border_bottom_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut border.border_bottom_width,
        &mut border.border_bottom_style,
        &mut border.border_bottom_color,
    );
}
fn apply_border_left_sh(s: &mut ComputedStyle, v: &str) {
    let border = &mut *s.border;
    reset_border_side(
        &mut border.border_left_width,
        &mut border.border_left_style,
        &mut border.border_left_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut border.border_left_width,
        &mut border.border_left_style,
        &mut border.border_left_color,
    );
}

fn copy_border_top_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_top_width = s.border.border_top_width.clone();
}
fn copy_border_right_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_right_width = s.border.border_right_width.clone();
}
fn copy_border_bottom_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_bottom_width = s.border.border_bottom_width.clone();
}
fn copy_border_left_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_left_width = s.border.border_left_width.clone();
}
fn copy_border_top_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_top_style = s.border.border_top_style;
}
fn copy_border_right_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_right_style = s.border.border_right_style;
}
fn copy_border_bottom_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_bottom_style = s.border.border_bottom_style;
}
fn copy_border_left_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_left_style = s.border.border_left_style;
}
fn copy_border_top_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_top_color = s.border.border_top_color;
    copy_box_current_color(d, s, CURRENT_COLOR_BORDER_TOP);
}
fn copy_border_right_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_right_color = s.border.border_right_color;
    copy_box_current_color(d, s, CURRENT_COLOR_BORDER_RIGHT);
}
fn copy_border_bottom_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_bottom_color = s.border.border_bottom_color;
    copy_box_current_color(d, s, CURRENT_COLOR_BORDER_BOTTOM);
}
fn copy_border_left_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_left_color = s.border.border_left_color;
    copy_box_current_color(d, s, CURRENT_COLOR_BORDER_LEFT);
}

fn copy_box_current_color(d: &mut ComputedStyle, s: &ComputedStyle, bit: u16) {
    d.border.box_current_color_props = (d.border.box_current_color_props & !bit) | (s.border.box_current_color_props & bit);
    super::apply::copy_current_color_function(d, s, bit);
}

// ── Border radius ───────────────────────────────────────────────────────────

fn apply_border_radius(s: &mut ComputedStyle, v: &str) {
    let (horizontal, vertical) = find_top_level_char(v, '/')
        .map(|index| (&v[..index], &v[index + 1..]))
        .unwrap_or((v, v));
    let [tl, tr, br, bl] = parse_radius_set(horizontal);
    let [tl_y, tr_y, br_y, bl_y] = parse_radius_set(vertical);
    s.border.border_radius = tl.clone();
    s.border.border_top_left_radius = tl;
    s.border.border_top_right_radius = tr;
    s.border.border_bottom_right_radius = br;
    s.border.border_bottom_left_radius = bl;
    s.border.border_top_left_radius_y = tl_y;
    s.border.border_top_right_radius_y = tr_y;
    s.border.border_bottom_right_radius_y = br_y;
    s.border.border_bottom_left_radius_y = bl_y;
}
fn apply_border_top_left_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border.border_top_left_radius = x;
    s.border.border_top_left_radius_y = y;
    s.border.border_radius = s.border.border_top_left_radius.clone();
}
fn apply_border_top_right_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border.border_top_right_radius = x;
    s.border.border_top_right_radius_y = y;
}
fn apply_border_bottom_left_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border.border_bottom_left_radius = x;
    s.border.border_bottom_left_radius_y = y;
}
fn apply_border_bottom_right_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border.border_bottom_right_radius = x;
    s.border.border_bottom_right_radius_y = y;
}
fn note_logical_corner(s: &mut ComputedStyle, slot: LogicalCornerSlot, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.rare_mut()
        .logical_declarations
        .push(LogicalDeclaration::Corner(slot, x, y));
}
fn apply_border_start_start_radius(s: &mut ComputedStyle, v: &str) {
    note_logical_corner(s, LogicalCornerSlot::StartStart, v);
}
fn apply_border_start_end_radius(s: &mut ComputedStyle, v: &str) {
    note_logical_corner(s, LogicalCornerSlot::StartEnd, v);
}
fn apply_border_end_start_radius(s: &mut ComputedStyle, v: &str) {
    note_logical_corner(s, LogicalCornerSlot::EndStart, v);
}
fn apply_border_end_end_radius(s: &mut ComputedStyle, v: &str) {
    note_logical_corner(s, LogicalCornerSlot::EndEnd, v);
}

fn copy_border_top_left_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_top_left_radius = s.border.border_top_left_radius.clone();
    d.border.border_top_left_radius_y = s.border.border_top_left_radius_y.clone();
    d.border.border_radius = s.border.border_radius.clone();
}
fn copy_border_top_right_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_top_right_radius = s.border.border_top_right_radius.clone();
    d.border.border_top_right_radius_y = s.border.border_top_right_radius_y.clone();
}
fn copy_border_bottom_left_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_bottom_left_radius = s.border.border_bottom_left_radius.clone();
    d.border.border_bottom_left_radius_y = s.border.border_bottom_left_radius_y.clone();
}
fn copy_border_bottom_right_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_bottom_right_radius = s.border.border_bottom_right_radius.clone();
    d.border.border_bottom_right_radius_y = s.border.border_bottom_right_radius_y.clone();
}

fn parse_radius_set(input: &str) -> [CssLength; 4] {
    let parts = split_top_level_whitespace(input);
    let first = parts.first().copied().unwrap_or("0");
    [
        parse_length(first),
        parse_length(parts.get(1).copied().unwrap_or(first)),
        parse_length(parts.get(2).copied().unwrap_or(first)),
        parse_length(
            parts
                .get(3)
                .copied()
                .unwrap_or(parts.get(1).copied().unwrap_or(first)),
        ),
    ]
}

fn parse_radius_pair(input: &str) -> (CssLength, CssLength) {
    let parts = split_top_level_whitespace(input);
    let x = parse_length(parts.first().copied().unwrap_or("0"));
    let y = parts
        .get(1)
        .copied()
        .map(parse_length)
        .unwrap_or_else(|| x.clone());
    (x, y)
}

// ── Border image ────────────────────────────────────────────────────────────

fn border_image_keyword(v: &str) -> Option<&'static str> {
    let name = super::syntax::keyword_token(v)?;
    ["fill", "auto", "stretch", "repeat", "round", "space"].into_iter()
        .find(|keyword| name.eq_ignore_ascii_case(keyword))
}

pub(crate) fn is_border_image_repeat_keyword(v: &str) -> bool {
    matches!(border_image_keyword(v), Some("stretch" | "repeat" | "round" | "space"))
}

fn canonical_border_image_tokens(tokens: &[&str]) -> String {
    let mut value = String::with_capacity(
        tokens.iter().map(|token| token.len()).sum::<usize>() + tokens.len().saturating_sub(1));
    for token in tokens {
        if !value.is_empty() { value.push(' '); }
        value.push_str(border_image_keyword(token).unwrap_or(token));
    }
    value
}

pub(crate) fn is_border_image_source_token(v: &str) -> bool {
    parse_background_image_layer(v).is_some()
}

fn apply_border_image_source(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let Some(parsed) = parse_background_image_layer(value) else { return; };
    let source = if matches!(parsed, ParsedBackgroundImage::None) { "none" } else { value };
    let gradient = match parsed {
        ParsedBackgroundImage::Gradient(style) => Some(std::sync::Arc::new(
            crate::types::GradientImage::gradient_image(value.to_string(), background_layer_from_style(&style)))),
        _ => None,
    };
    if gradient.is_some() || s.rare().border_image_gradient.is_some() {
        s.rare_mut().border_image_gradient = gradient;
    }
    s.border.border_image_source = source.to_string();
}

pub(crate) fn border_image_gradient(s: &ComputedStyle)
    -> Option<std::borrow::Cow<'_, crate::types::GradientImage>>
{
    if let Some(gradient) = s.rare().border_image_gradient.as_deref()
        .filter(|gradient| gradient.source == s.border.border_image_source)
    {
        return Some(std::borrow::Cow::Borrowed(gradient));
    }
    // Public style fields can be assigned directly by embedders.
    let ParsedBackgroundImage::Gradient(style) =
        parse_background_image_layer(&s.border.border_image_source)? else { return None; };
    Some(std::borrow::Cow::Owned(crate::types::GradientImage::gradient_image(
        s.border.border_image_source.clone(), background_layer_from_style(&style))))
}

/// A standalone `<gradient>` image, as `content` uses one.
pub(crate) fn gradient_image(source: &str) -> Option<crate::types::GradientImage> {
    let ParsedBackgroundImage::Gradient(style) = parse_background_image_layer(source)? else { return None; };
    Some(crate::types::GradientImage::gradient_image(source.into(), background_layer_from_style(&style)))
}

fn apply_border_image_slice(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let tokens = split_top_level_whitespace(value);
    if valid_border_image_slice_tokens(&tokens) {
        s.border.border_image_slice = canonical_border_image_tokens(&tokens);
    }
}

pub(crate) fn valid_border_image_slice_declaration(value: &str) -> bool {
    valid_border_image_slice_tokens(&split_top_level_whitespace(value))
}

fn valid_border_image_slice_tokens(tokens: &[&str]) -> bool {
    let numbers = tokens
        .iter()
        .filter(|token| border_image_keyword(token) != Some("fill"));
    let number_count = numbers.clone().count();
    (1..=4).contains(&number_count)
        && tokens.len() - number_count <= 1
        && border_image_fill_at_an_end(tokens)
        && numbers.clone().all(|token| valid_border_image_slice(token))
}

/// `[<number> | <percentage>]{1,4} && fill?`: `fill` precedes or follows all
/// the numbers (WPT `border-image-slice-invalid`: `1% fill 2%`).
fn border_image_fill_at_an_end(tokens: &[&str]) -> bool {
    tokens.iter().position(|token| border_image_keyword(token) == Some("fill"))
        .is_none_or(|index| index == 0 || index + 1 == tokens.len())
}

fn apply_border_image_width(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let tokens = split_top_level_whitespace(value);
    if (1..=4).contains(&tokens.len()) && tokens.iter().all(|token| valid_border_image_width(token))
    {
        s.border.border_image_width = canonical_border_image_tokens(&tokens);
    }
}

fn apply_border_image_outset(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let tokens = split_top_level_whitespace(value);
    if (1..=4).contains(&tokens.len())
        && tokens.iter().all(|token| valid_border_image_outset(token))
    {
        s.border.border_image_outset = value.to_string();
    }
}

fn apply_border_image_repeat(s: &mut ComputedStyle, v: &str) {
    let tokens = split_top_level_whitespace(v);
    if (1..=2).contains(&tokens.len())
        && tokens
            .iter()
            .all(|token| is_border_image_repeat_keyword(token))
    {
        s.border.border_image_repeat = canonical_border_image_tokens(&tokens);
    }
}

pub(crate) struct BorderImageComponents<'a> {
    source: &'a str,
    slices: Vec<&'a str>,
    widths: Vec<&'a str>,
    outsets: Vec<&'a str>,
    repeats: Vec<&'a str>,
}

pub(crate) fn parse_border_image(v: &str) -> Option<BorderImageComponents<'_>> {
    if v.trim().is_empty() {
        return None;
    }
    let first_slash = find_top_level_char(v, '/');
    let before_slash = first_slash.map_or(v, |index| &v[..index]).trim();
    let (width, outset) = first_slash.map_or((None, None), |index| {
        let rest = &v[index + 1..];
        find_top_level_char(rest, '/').map_or((Some(rest.trim()), None), |second| {
            (Some(rest[..second].trim()), Some(rest[second + 1..].trim()))
        })
    });
    if before_slash.is_empty()
        || outset.is_some_and(|part| part.is_empty() || find_top_level_char(part, '/').is_some())
    {
        return None;
    }
    let mut source = None;
    let mut slice_tokens = Vec::new();
    let mut repeat_tokens = Vec::new();
    for token in split_top_level_whitespace(before_slash) {
        if is_border_image_source_token(token) {
            if source.replace(token).is_some() {
                return None;
            }
        } else if is_border_image_repeat_keyword(token) {
            repeat_tokens.push(token);
        } else {
            slice_tokens.push(token);
        }
    }
    let mut width_tokens = Vec::new();
    if let Some(width) = width {
        for token in split_top_level_whitespace(width) {
            if is_border_image_repeat_keyword(token) {
                repeat_tokens.push(token);
            } else {
                width_tokens.push(token);
            }
        }
    }
    let mut outset_tokens = Vec::new();
    if let Some(outset) = outset {
        for token in split_top_level_whitespace(outset) {
            if is_border_image_repeat_keyword(token) {
                repeat_tokens.push(token);
            } else {
                outset_tokens.push(token);
            }
        }
    }
    let slice_values = slice_tokens
        .iter()
        .filter(|token| border_image_keyword(token) != Some("fill"));
    let slice_count = slice_values.clone().count();
    let fill_count = slice_tokens.len() - slice_count;
    if fill_count > 1
        || !border_image_fill_at_an_end(&slice_tokens)
        || slice_count > 4
        || slice_values
            .clone()
            .any(|token| !valid_border_image_slice(token))
        || (fill_count != 0 && slice_count == 0)
        || (first_slash.is_some() && slice_count == 0)
        || (width.is_some() && outset.is_none() && width_tokens.is_empty())
        || width_tokens.len() > 4
        || width_tokens
            .iter()
            .any(|token| !valid_border_image_width(token))
        || outset.is_some() && (outset_tokens.is_empty() || outset_tokens.len() > 4)
        || outset_tokens
            .iter()
            .any(|token| !valid_border_image_outset(token))
        || repeat_tokens.len() > 2
        || (source.is_none() && slice_tokens.is_empty() && repeat_tokens.is_empty())
    {
        return None;
    }
    Some(BorderImageComponents {
        source: source.unwrap_or("none"), slices: slice_tokens,
        widths: width_tokens, outsets: outset_tokens, repeats: repeat_tokens,
    })
}

fn apply_border_image(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = parse_border_image(v) else { return; };
    apply_border_image_source(s, parsed.source);
    s.border.border_image_slice = if parsed.slices.is_empty() {
        "100%".to_string()
    } else {
        canonical_border_image_tokens(&parsed.slices)
    };
    s.border.border_image_width = if parsed.widths.is_empty() {
        "1".to_string()
    } else {
        canonical_border_image_tokens(&parsed.widths)
    };
    s.border.border_image_outset = if parsed.outsets.is_empty() {
        "0".to_string()
    } else {
        parsed.outsets.join(" ")
    };
    s.border.border_image_repeat = if parsed.repeats.is_empty() {
        "stretch".to_string()
    } else {
        canonical_border_image_tokens(&parsed.repeats)
    };
}

fn valid_border_image_slice(token: &str) -> bool {
    parse_border_image_slice_value(token).is_some()
}

#[derive(Clone, Copy)]
pub(crate) enum BorderImageSliceValue {
    Number(f32),
    Percent(f32),
}

pub(crate) fn parse_border_image_slice_value(token: &str) -> Option<BorderImageSliceValue> {
    let token = token.trim();
    if let Some(inner) = token.strip_prefix("env(").and_then(|s| s.strip_suffix(')')) {
        let parts = crate::css::value_parse::split_top_level_commas(inner);
        if crate::css::value_parse::is_zero_env_length(parts.first()?.trim()) {
            return None;
        }
        return parse_border_image_slice_value(parts.get(1)?.trim());
    }
    let value = if let Some(percent) = token.strip_suffix('%') {
        BorderImageSliceValue::Percent(percent.parse().ok()?)
    } else if let Ok(number) = token.parse() {
        BorderImageSliceValue::Number(number)
    } else {
        let (number, percentage) = crate::css::calc::parse_math_number_or_percentage(token)?;
        if percentage { BorderImageSliceValue::Percent(number) }
        else { BorderImageSliceValue::Number(number) }
    };
    let magnitude = match value {
        BorderImageSliceValue::Number(number) | BorderImageSliceValue::Percent(number) => number,
    };
    if !magnitude.is_finite() || (magnitude < 0.0 && !crate::css::calc::is_math_function(token)) {
        return None;
    }
    Some(match value {
        BorderImageSliceValue::Number(_) => BorderImageSliceValue::Number(magnitude.max(0.0)),
        BorderImageSliceValue::Percent(_) => BorderImageSliceValue::Percent(magnitude.max(0.0)),
    })
}

pub(crate) fn valid_border_image_width(token: &str) -> bool {
    parse_border_image_side_value(token, true).is_some()
}

pub(crate) fn valid_border_image_outset(token: &str) -> bool {
    parse_border_image_side_value(token, false).is_some()
}

pub(crate) enum BorderImageSideValue {
    Number(f32),
    Length(CssLength),
    Auto,
}

pub(crate) fn parse_border_image_side_value(token: &str, width: bool) -> Option<BorderImageSideValue> {
    if border_image_keyword(token) == Some("auto") {
        return width.then_some(BorderImageSideValue::Auto);
    }
    if let Some(value) = parse_border_image_slice_value(token) {
        return match value {
            BorderImageSliceValue::Number(value) => Some(BorderImageSideValue::Number(value)),
            BorderImageSliceValue::Percent(value) if width =>
                Some(BorderImageSideValue::Length(CssLength::Percent(value))),
            _ => None,
        };
    }
    parse_border_image_length(token, width).map(BorderImageSideValue::Length)
}

fn parse_border_image_length(token: &str, allow_percent: bool) -> Option<CssLength> {
    if token.ends_with('%') || token.parse::<f32>().is_ok() {
        return None;
    }
    let length = parse_length_checked(token)?;
    if !allow_percent && length.has_percentage() { return None; }
    let valid = match &length {
        CssLength::Px(value)
        | CssLength::Em(value)
        | CssLength::Rem(value)
        | CssLength::FontRelative(value, _)
        | CssLength::Vw(value)
        | CssLength::Vh(value)
        | CssLength::LogicalViewport(value, _)
        | CssLength::Vmin(value)
        | CssLength::Vmax(value)
        | CssLength::Cqw(value)
        | CssLength::Cqh(value)
        | CssLength::Cqi(value)
        | CssLength::Cqb(value)
        | CssLength::Cqmin(value)
        | CssLength::Cqmax(value) => value.is_finite()
            && (*value >= 0.0 || crate::css::calc::is_math_function(token)),
        CssLength::Percent(value) => allow_percent && value.is_finite() && *value >= 0.0,
        CssLength::Calc(_)
        | CssLength::CalcExpr(_)
        | CssLength::Min(_)
        | CssLength::Max(_)
        | CssLength::Clamp(_)
        | CssLength::Zero => true,
        _ => false,
    };
    valid.then_some(length)
}

fn copy_border_image_source(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_image_source = s.border.border_image_source.clone();
    if s.rare().border_image_gradient.is_some() || d.rare().border_image_gradient.is_some() {
        d.rare_mut().border_image_gradient = s.rare().border_image_gradient.clone();
    }
}
fn copy_border_image_slice(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_image_slice = s.border.border_image_slice.clone();
}
fn copy_border_image_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_image_width = s.border.border_image_width.clone();
}
fn copy_border_image_outset(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_image_outset = s.border.border_image_outset.clone();
}
fn copy_border_image_repeat(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.border_image_repeat = s.border.border_image_repeat.clone();
}

// ── Table ───────────────────────────────────────────────────────────────────

fn apply_border_collapse(s: &mut ComputedStyle, v: &str) {
    s.text.border_collapse = v == "collapse";
}
fn apply_border_spacing(s: &mut ComputedStyle, v: &str) {
    if let Some(pair) = super::value_parse::parse_border_spacing(v) {
        set_border_spacing(s, pair);
    }
}
pub(crate) fn set_border_spacing(s: &mut ComputedStyle, [horizontal, vertical]: [CssLength; 2]) {
    super::table_spacing::set(s, [horizontal, vertical]);
}
fn apply_caption_side(s: &mut ComputedStyle, v: &str) {
    if let Some(side) = super::value_parse::parse_caption_side_checked(v) {
        s.text.caption_side = side;
    }
}
fn apply_empty_cells(s: &mut ComputedStyle, v: &str) {
    s.text.empty_cells_hide = v == "hide";
}
fn apply_table_layout(s: &mut ComputedStyle, v: &str) {
    s.table_layout_fixed = v == "fixed";
}

fn copy_border_collapse(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.border_collapse = s.text.border_collapse;
}
fn copy_border_spacing(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::table_spacing::copy(d, s);
}
fn copy_caption_side(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.caption_side = s.text.caption_side;
}
fn copy_empty_cells(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.empty_cells_hide = s.text.empty_cells_hide;
}
fn copy_table_layout(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.table_layout_fixed = s.table_layout_fixed;
}

// ── Vertical align ──────────────────────────────────────────────────────────

fn apply_vertical_align(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_vertical_align_checked(v) {
        s.box_.vertical_align = value;
    }
}
fn copy_vertical_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.vertical_align = s.box_.vertical_align.clone();
}

// ── Text decoration ─────────────────────────────────────────────────────────

fn apply_text_decoration(s: &mut ComputedStyle, v: &str) {
    if let Some(parsed) = super::value_parse::parse_text_decoration(v) {
        apply_prepared_text_decoration(s, &parsed);
    }
}
pub(crate) fn apply_prepared_text_decoration(s: &mut ComputedStyle, parsed: &super::value_parse::PreparedTextDecoration) {
    crate::set_if_changed!(s.box_.text_decoration, parsed.line);
    crate::set_if_changed!(s.box_.text_decoration_style, parsed.style);
    crate::set_if_changed!(s.box_.text_decoration_color, parsed.color);
    super::value_parse::set_decoration_thickness(s, parsed.thickness.clone(), parsed.from_font);
    super::apply::note_current_color(s, PropertyId::TextDecorationColor,
        if parsed.color.is_none() { "currentcolor" } else { "" });
}
fn apply_text_decoration_line(s: &mut ComputedStyle, v: &str) {
    if let Some(line) = super::value_parse::parse_decoration_line(v) { s.box_.text_decoration = line; }
}
fn apply_text_decoration_color(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_eq(v, "currentcolor") { s.box_.text_decoration_color = None; }
    else if let Some(color) = parse_color(v) { s.box_.text_decoration_color = Some(color); }
}
fn apply_text_decoration_style_fn(s: &mut ComputedStyle, v: &str) {
    if let Some(style) = super::value_parse::parse_decoration_style(v) { s.box_.text_decoration_style = style; }
}
fn apply_text_decoration_thickness(s: &mut ComputedStyle, v: &str) {
    if let Some(thickness) = super::value_parse::parse_decoration_thickness(v) {
        super::value_parse::set_decoration_thickness(s, thickness, super::syntax::keyword_eq(v, "from-font"));
    }
}
/// css-text-decor-4 §2.10.3: `none | all | [ start || end ]`.
pub(crate) fn parse_text_decoration_skip_spaces(v: &str) -> Option<u8> {
    use crate::types::{SKIP_SPACES_ALL, SKIP_SPACES_END, SKIP_SPACES_START};
    let words: Vec<String> = v.split_ascii_whitespace().map(|word| word.to_ascii_lowercase()).collect();
    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["none"] => Some(0),
        ["all"] => Some(SKIP_SPACES_ALL),
        ["start"] => Some(SKIP_SPACES_START),
        ["end"] => Some(SKIP_SPACES_END),
        ["start", "end"] | ["end", "start"] => Some(SKIP_SPACES_START | SKIP_SPACES_END),
        _ => None,
    }
}
fn apply_text_decoration_skip_spaces(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_text_decoration_skip_spaces(v)
        && s.rare().text_decoration_skip_spaces != value {
        s.rare_mut().text_decoration_skip_spaces = value;
    }
}
fn copy_text_decoration_skip_spaces(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_decoration_skip_spaces != s.rare().text_decoration_skip_spaces {
        d.rare_mut().text_decoration_skip_spaces = s.rare().text_decoration_skip_spaces;
    }
}
/// css-text-4 §7.3: `none | start | end | left | right | center`.
pub(crate) fn parse_text_group_align(v: &str) -> Option<crate::types::TextGroupAlign> {
    crate::types::TextGroupAlign::parse(v.trim())
}
fn apply_text_group_align(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_text_group_align(v) && s.rare().text_group_align != value {
        s.rare_mut().text_group_align = value;
    }
}
fn copy_text_group_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_group_align != s.rare().text_group_align {
        d.rare_mut().text_group_align = s.rare().text_group_align;
    }
}
fn apply_text_decoration_inset(s: &mut ComputedStyle, v: &str) {
    if let Some(inset) = super::value_parse::parse_text_decoration_inset(v) {
        let inset = (!inset.is_zero()).then(|| std::sync::Arc::new(inset));
        if s.rare().text_decoration_inset != inset { s.rare_mut().text_decoration_inset = inset; }
    }
}
fn copy_text_decoration_inset(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_decoration_inset != s.rare().text_decoration_inset {
        d.rare_mut().text_decoration_inset = s.rare().text_decoration_inset.clone();
    }
}
/// `text-decoration-inset` computes to absolute lengths (percentages kept).
pub(crate) fn finalize_decoration_inset(s: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    let Some(inset) = s.rare().text_decoration_inset.clone() else { return };
    let crate::types::TextDecorationInset::Lengths(start, end) = inset.as_ref() else { return };
    let (mut start, mut end) = (start.clone(), end.clone());
    super::calc::compute_length_percentage_live_viewport(&mut start, resolve);
    super::calc::compute_length_percentage_live_viewport(&mut end, resolve);
    let computed = crate::types::TextDecorationInset::Lengths(start, end);
    if computed != *inset { s.rare_mut().text_decoration_inset = Some(std::sync::Arc::new(computed)); }
}
/// fill-stroke-3 §text-decor: `match-text | <paint>` with `<paint>` =
/// `none | <color> | <url> [none | <color>]? | context-fill | context-stroke`
/// (WPT `fill-stroke/text-decoration-fill/*`). Returns `None` for an invalid
/// value, so the declaration drops.
pub(crate) fn parse_decoration_paint(v: &str) -> Option<DecorationPaint> {
    fn color(token: &str) -> Option<DecorationPaint> {
        if super::syntax::keyword_eq(token, "currentcolor") { return Some(DecorationPaint::CurrentColor); }
        parse_color(token).map(DecorationPaint::Color)
    }
    fn url(token: &str) -> Option<Arc<str>> {
        let (url, end) = super::apply::parse_url_function(token)?;
        (end == token.len()).then(|| Arc::from(url))
    }
    let tokens = super::syntax::split_component_tokens(v);
    match tokens.as_slice() {
        [one] => {
            if super::syntax::keyword_eq(one, "match-text") { return Some(DecorationPaint::MatchText); }
            if super::syntax::keyword_eq(one, "none") { return Some(DecorationPaint::None); }
            if super::syntax::keyword_eq(one, "context-fill") { return Some(DecorationPaint::ContextFill); }
            if super::syntax::keyword_eq(one, "context-stroke") { return Some(DecorationPaint::ContextStroke); }
            if let Some(url) = url(one) { return Some(DecorationPaint::Url(url, None)); }
            color(one)
        }
        [first, fallback] => {
            let url = url(first)?;
            let fallback = if super::syntax::keyword_eq(fallback, "none") { DecorationPaint::None }
                else { color(fallback)? };
            Some(DecorationPaint::Url(url, Some(Box::new(fallback))))
        }
        _ => None,
    }
}
fn apply_text_decoration_fill(s: &mut ComputedStyle, v: &str) {
    if let Some(paint) = parse_decoration_paint(v) && s.rare().text_decoration_fill != paint {
        s.rare_mut().text_decoration_fill = paint;
    }
}
fn apply_text_decoration_stroke(s: &mut ComputedStyle, v: &str) {
    if let Some(paint) = parse_decoration_paint(v) && s.rare().text_decoration_stroke != paint {
        s.rare_mut().text_decoration_stroke = paint;
    }
}
fn copy_text_decoration_fill(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_decoration_fill != s.rare().text_decoration_fill {
        d.rare_mut().text_decoration_fill = s.rare().text_decoration_fill.clone();
    }
}
fn copy_text_decoration_stroke(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_decoration_stroke != s.rare().text_decoration_stroke {
        d.rare_mut().text_decoration_stroke = s.rare().text_decoration_stroke.clone();
    }
}
fn apply_text_decoration_skip_ink(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.text.text_decoration_skip_ink, v, &["auto", "none", "all"]);
}
fn copy_text_decoration(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.text_decoration = s.box_.text_decoration;
    d.box_.text_decoration_color = s.box_.text_decoration_color;
    d.box_.text_decoration_style = s.box_.text_decoration_style;
    super::value_parse::set_decoration_thickness(d, s.box_.text_decoration_thickness.clone(), s.rare().text_decoration_from_font);
    super::decoration_thickness::copy(d, s);
    super::apply::note_current_color(d, PropertyId::TextDecorationColor, "");
    if d.rare().text_decoration_current_color != s.rare().text_decoration_current_color {
        d.rare_mut().text_decoration_current_color = s.rare().text_decoration_current_color;
    }
}
fn apply_text_emphasis(s: &mut ComputedStyle, v: &str) {
    s.text.text_emphasis_style = String::from("none");
    s.text.text_emphasis_color = None;
    let mut rest = v.trim().to_string();
    if let Some(start) = rest.find("rgb(").or_else(|| rest.find("rgba(")) {
        if let Some(end) = rest[start..].find(')') {
            let color_text = &rest[start..start + end + 1];
            s.text.text_emphasis_color = parse_color(color_text);
            rest.replace_range(start..start + end + 1, " ");
        }
    }
    let mut style_tokens = Vec::new();
    for token in super::syntax::split_component_values(&rest).into_iter() {
        // css-text-decor-4 §3.3: `currentcolor` is the color's initial value
        // (WPT css-backgrounds `clip-text-text-emphasis-ref`), not a style.
        if super::syntax::keyword_eq(token, "currentcolor") {
            s.text.text_emphasis_color = None;
        } else if let Some(color) = parse_color(token) {
            s.text.text_emphasis_color = Some(color);
        } else {
            style_tokens.push(token);
        }
    }
    if !style_tokens.is_empty() {
        apply_text_emphasis_style(s, &style_tokens.join(" "));
    }
}
fn apply_text_emphasis_style(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = normalize_text_emphasis_style(v) {
        s.text.text_emphasis_style = value;
    }
}
/// css-text-decor-4 §3.1: `none | [ filled | open ] || [ dot | circle |
/// double-circle | triangle | sesame ] | <string>`, in its computed form:
/// `filled` is the default fill and is dropped before a shape, a bare fill
/// keeps only the fill (the shape depends on the writing mode and is
/// resolved where the value is read), and a string is stored as `"…"`
/// around its unescaped text (WPT `text-emphasis-style-computed`: `filled
/// circle` → `circle`, `'*'` → `"*"`). `None` for an invalid value.
pub(crate) fn normalize_text_emphasis_style(v: &str) -> Option<String> {
    let value = v.trim();
    if value.is_empty() { return None; }
    if value.starts_with(['"', '\'']) {
        let (text, rest) = super::apply::consume_css_string(value)?;
        return rest.trim().is_empty().then(|| format!("\"{text}\""));
    }
    let tokens: Vec<String> = super::syntax::split_component_values(value)
        .into_iter().map(str::to_ascii_lowercase).collect();
    if tokens.len() == 1 && tokens[0] == "none" { return Some("none".to_owned()); }
    if tokens.is_empty() || tokens.len() > 2 { return None; }
    let mut fill: Option<&str> = None;
    let mut shape: Option<&str> = None;
    for tok in &tokens {
        match tok.as_str() {
            "filled" | "open" if fill.is_none() => fill = Some(tok),
            "dot" | "circle" | "double-circle" | "triangle" | "sesame" if shape.is_none() => shape = Some(tok),
            _ => return None,
        }
    }
    Some(match (fill, shape) {
        (Some("open"), Some(shape)) => format!("open {shape}"),
        (_, Some(shape)) => shape.to_owned(),
        (Some(fill), None) => fill.to_owned(),
        (None, None) => return None,
    })
}
fn apply_text_emphasis_color(s: &mut ComputedStyle, v: &str) {
    s.text.text_emphasis_color = if super::syntax::keyword_eq(v.trim(), "currentcolor") { None } else { parse_color(v) };
}
/// css-text-decor-4 §3.4: `auto | [ over | under ] && [ right | left ]?`,
/// serialized in its shortest form (`right` is the default side, so
/// `right under` is `under`; WPT `parsing/text-emphasis-position-*`).
pub(crate) fn parse_text_emphasis_position(v: &str) -> Option<String> {
    let tokens: Vec<String> = super::syntax::split_component_values(v).into_iter().map(str::to_ascii_lowercase).collect();
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let line = |token: &str| matches!(token, "over" | "under");
    let side = |token: &str| matches!(token, "right" | "left");
    let (over_under, left) = match tokens.as_slice() {
        ["auto"] => return Some("auto".to_owned()),
        [one] if line(one) => (*one, false),
        [a, b] if line(a) && side(b) => (*a, *b == "left"),
        [a, b] if side(a) && line(b) => (*b, *a == "left"),
        _ => return None,
    };
    Some(if left { format!("{over_under} left") } else { over_under.to_owned() })
}
fn apply_text_emphasis_position(s: &mut ComputedStyle, v: &str) {
    if let Some(position) = parse_text_emphasis_position(v) {
        s.text.text_emphasis_position = position;
    }
}
/// css-ruby-1 §3.1: `[ alternate || [ over | under ] ] | inter-character`.
pub(crate) fn parse_ruby_position(v: &str) -> Option<String> {
    let tokens: Vec<String> = super::syntax::split_component_values(v).into_iter().map(str::to_ascii_lowercase).collect();
    match tokens.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [one @ ("over" | "under" | "alternate" | "inter-character")] => Some(one.to_string()),
        ["alternate", side @ ("over" | "under")] | [side @ ("over" | "under"), "alternate"] =>
            Some(if *side == "over" { "alternate".to_string() } else { "alternate under".to_string() }),
        _ => None,
    }
}
fn apply_ruby_position(s: &mut ComputedStyle, v: &str) {
    if let Some(position) = parse_ruby_position(v) {
        s.text.ruby_position = position;
    }
}
/// css-ruby-1 §5.1: `start | center | space-between | space-around`.
pub(crate) fn parse_ruby_align(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    matches!(v.as_str(), "start" | "center" | "space-between" | "space-around").then_some(v)
}
fn apply_ruby_align(s: &mut ComputedStyle, v: &str) {
    if let Some(align) = parse_ruby_align(v) {
        s.text.ruby_align = align;
    }
}
/// css-ruby-1 §4.4: `auto | none | spaces` (Chrome 156 takes the same).
pub(crate) fn parse_ruby_overhang(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    matches!(v.as_str(), "auto" | "none" | "spaces").then_some(v)
}
fn apply_ruby_overhang(s: &mut ComputedStyle, v: &str) {
    if let Some(overhang) = parse_ruby_overhang(v) {
        s.text.ruby_overhang = overhang;
    }
}
/// css-text-3 §7.4: `auto | none | inter-word | inter-character`; the legacy
/// `distribute` computes to `inter-character`.
pub(crate) fn parse_text_justify(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    match v.as_str() {
        "auto" | "none" | "inter-word" | "inter-character" => Some(v),
        "distribute" => Some("inter-character".to_string()),
        _ => None,
    }
}
fn apply_text_justify(s: &mut ComputedStyle, v: &str) {
    if let Some(justify) = parse_text_justify(v) {
        s.text.text_justify = justify;
    }
}
fn apply_text_underline_offset(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_box_length(
        v, super::value_parse::BoxLengthGrammar::Offset,
    ) {
        s.text.text_underline_offset = value;
    }
}
fn apply_text_underline_position(s: &mut ComputedStyle, v: &str) {
    if let Some(position) = parse_text_underline_position(v) {
        s.text.text_underline_position = position;
    }
}

pub(super) fn parse_text_underline_position(value: &str) -> Option<TextUnderlinePosition> {
    use TextUnderlinePosition::*;
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() || tokens.len() > 2 {
        return None;
    }
    let mut baseline = None;
    let mut side = None;
    for token in &tokens {
        let keyword = super::syntax::keyword_token(token)?;
        if keyword.eq_ignore_ascii_case("auto") {
            return (tokens.len() == 1).then_some(Auto);
        }
        if keyword.eq_ignore_ascii_case("under") || keyword.eq_ignore_ascii_case("from-font") {
            let value = if keyword.eq_ignore_ascii_case("under") { Under } else { FromFont };
            if baseline.replace(value).is_some() {
                return None;
            }
        } else if keyword.eq_ignore_ascii_case("left") || keyword.eq_ignore_ascii_case("right") {
            let value = if keyword.eq_ignore_ascii_case("left") { Left } else { Right };
            if side.replace(value).is_some() {
                return None;
            }
        } else {
            return None;
        }
    }
    match (baseline, side) {
        (Some(Under), Some(Left)) => Some(UnderLeft),
        (Some(Under), Some(Right)) => Some(UnderRight),
        (Some(FromFont), Some(Left)) => Some(FromFontLeft),
        (Some(FromFont), Some(Right)) => Some(FromFontRight),
        (Some(value), None) | (None, Some(value)) => Some(value),
        _ => None,
    }
}
fn apply_text_overflow(s: &mut ComputedStyle, v: &str) {
    fn marker(source: &str) -> Option<(TextOverflow, &str)> {
        if source.starts_with(['\'', '"']) {
            let (text, rest) = super::apply::consume_css_string(source)?;
            return Some((TextOverflow::String(text), rest));
        }
        let end = source.find(char::is_whitespace).unwrap_or(source.len());
        let value = match source[..end].to_ascii_lowercase().as_str() {
            "clip" => TextOverflow::Clip,
            "ellipsis" => TextOverflow::Ellipsis,
            _ => return None,
        };
        Some((value, &source[end..]))
    }
    let Some((first, rest)) = marker(v.trim()) else {
        return;
    };
    let value = if rest.trim().is_empty() {
        first
    } else {
        let Some((second, rest)) = marker(rest.trim_start()) else {
            return;
        };
        if !rest.trim().is_empty() {
            return;
        }
        TextOverflow::Pair(Box::new([first, second]))
    };
    s.box_.text_overflow = value;
}
fn apply_text_wrap(s: &mut ComputedStyle, v: &str) {
    if let Some((mode, style)) = super::rule::parse_text_wrap(v) {
        s.text.white_space.wrap_mode = mode;
        s.text.text_wrap_style = style;
    }
}
fn apply_text_shadow(s: &mut ComputedStyle, v: &str) {
    super::shadow::apply_text_shadows(s, v);
}

fn copy_text_decoration_line(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.text_decoration = s.box_.text_decoration;
}
fn copy_text_decoration_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.text_decoration_color = s.box_.text_decoration_color;
    super::apply::note_current_color(d, PropertyId::TextDecorationColor, "");
    if d.rare().text_decoration_current_color != s.rare().text_decoration_current_color {
        d.rare_mut().text_decoration_current_color = s.rare().text_decoration_current_color;
    }
}
fn copy_text_decoration_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.text_decoration_style = s.box_.text_decoration_style;
}
fn copy_text_decoration_thickness(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::value_parse::set_decoration_thickness(d, s.box_.text_decoration_thickness.clone(), s.rare().text_decoration_from_font);
    super::decoration_thickness::copy(d, s);
}
pub(crate) fn decoration_thickness_needs_computation(s: &ComputedStyle) -> bool {
    !matches!(s.box_.text_decoration_thickness,
        CssLength::Auto | CssLength::None | CssLength::Zero | CssLength::Px(_) | CssLength::Percent(_))
}
pub(crate) fn finalize_decoration_thickness(s: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    // Percentages belong to the eventual decorating box. Font lengths become
    // computed in their declaring context before explicit inheritance/propagation.
    super::calc::compute_length_percentage_live_viewport(&mut s.box_.text_decoration_thickness, resolve);
}
fn copy_text_decoration_skip_ink(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_decoration_skip_ink.clone_from(&s.text.text_decoration_skip_ink);
}
fn copy_text_emphasis_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_emphasis_style.clone_from(&s.text.text_emphasis_style);
}
fn copy_text_emphasis_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_emphasis_color = s.text.text_emphasis_color;
}
fn copy_text_emphasis_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_emphasis_position.clone_from(&s.text.text_emphasis_position);
}
fn copy_ruby_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.ruby_position.clone_from(&s.text.ruby_position);
}
fn copy_ruby_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.ruby_align.clone_from(&s.text.ruby_align);
}
fn copy_ruby_overhang(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.ruby_overhang.clone_from(&s.text.ruby_overhang);
}
fn apply_page(s: &mut ComputedStyle, v: &str) {
    if let Some(name) = super::page::parse_page_property(v)
        && s.rare().page_name != name
    {
        s.rare_mut().page_name = name;
    }
}
fn copy_page(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().page_name != s.rare().page_name {
        d.rare_mut().page_name = s.rare().page_name.clone();
    }
}
fn copy_text_justify(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_justify.clone_from(&s.text.text_justify);
}
fn apply_line_break(s: &mut ComputedStyle, v: &str) {
    if let Some(mode) = crate::types::LineBreak::parse(v)
        && s.text.line_break != mode
    { s.text.line_break = mode; }
}
fn copy_line_break(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.text.line_break != s.text.line_break {
        d.text.line_break = s.text.line_break;
    }
}
fn apply_text_rendering(s: &mut ComputedStyle, v: &str) {
    if let Some(mode) = crate::types::TextRendering::parse(v)
        && s.text.text_rendering != mode
    { s.text.text_rendering = mode; }
}
fn copy_text_rendering(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.text.text_rendering != s.text.text_rendering {
        d.text.text_rendering = s.text.text_rendering;
    }
}
fn apply_text_autospace(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::text_spacing::parse_text_autospace(v) {
        s.text.text_autospace = value;
    }
}
fn copy_text_autospace(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_autospace.clone_from(&s.text.text_autospace);
}
fn apply_text_spacing_trim(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::text_spacing::parse_text_spacing_trim(v) {
        s.text.text_spacing_trim = value;
    }
}
fn copy_text_spacing_trim(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_spacing_trim.clone_from(&s.text.text_spacing_trim);
}
/// css-text-4 §6.1 `hyphenate-character: auto | <string>`; `None` is `auto`.
pub(crate) fn parse_hyphenate_character(v: &str) -> Option<Option<String>> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("auto") {
        return Some(None);
    }
    // One `<string>`; a second (`"-" "="`) makes the declaration invalid
    // (WPT `hyphenate-character-invalid`).
    let (text, rest) = super::apply::consume_css_string(v)?;
    rest.trim().is_empty().then_some(Some(text))
}
fn apply_hyphenate_character(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_hyphenate_character(v) {
        s.text.hyphenate_character = value;
    }
}
fn copy_hyphenate_character(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.hyphenate_character.clone_from(&s.text.hyphenate_character);
}
/// css-text-4 §6.5 `hyphenate-limit-chars: [ auto | <integer> ]{1,3}`:
/// word, before, after (0 is `auto`). A missing third value is the second;
/// a missing second is `auto`.
pub(crate) fn parse_hyphenate_limit_chars(v: &str) -> Option<[u8; 3]> {
    let mut parts = Vec::with_capacity(3);
    let (mut depth, mut start) = (0usize, None);
    for (at, ch) in v.char_indices().chain(std::iter::once((v.len(), ' '))) {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if ch.is_whitespace() && depth == 0 {
            if let Some(from) = start.take() { parts.push(&v[from..at]); }
        } else if start.is_none() {
            start = Some(at);
        }
    }
    if parts.is_empty() || parts.len() > 3 { return None; }
    let mut values = [0u8; 3];
    for (slot, part) in values.iter_mut().zip(&parts) {
        *slot = if part.eq_ignore_ascii_case("auto") { 0 } else {
            super::calc::parse_positive_integer(part)?.clamp(1, 255) as u8
        };
    }
    if parts.len() == 2 { values[2] = values[1]; }
    Some(values)
}
fn apply_hyphenate_limit_chars(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_hyphenate_limit_chars(v)
        && s.rare().hyphenate_limit_chars != value {
        s.rare_mut().hyphenate_limit_chars = value;
    }
}
fn copy_hyphenate_limit_chars(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().hyphenate_limit_chars != s.rare().hyphenate_limit_chars {
        d.rare_mut().hyphenate_limit_chars = s.rare().hyphenate_limit_chars;
    }
}
fn apply_hanging_punctuation(s: &mut ComputedStyle, v: &str) {
    if let Some(flags) = super::text_spacing::parse_hanging_punctuation(v) {
        s.text.hanging_punctuation = flags;
    }
}
fn copy_hanging_punctuation(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.hanging_punctuation = s.text.hanging_punctuation;
}
fn apply_word_space_transform(s: &mut ComputedStyle, v: &str) {
    if let Some(flags) = super::text_spacing::parse_word_space_transform(v) {
        s.text.word_space_transform = flags;
    }
}
fn apply_text_fit(s: &mut ComputedStyle, v: &str) {
    if let Some(fit) = super::text_spacing::parse_text_fit(v) && s.rare().text_fit != fit {
        s.rare_mut().text_fit = fit;
    }
}
fn copy_text_fit(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_fit != s.rare().text_fit {
        d.rare_mut().text_fit = s.rare().text_fit;
    }
}
fn copy_word_space_transform(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.word_space_transform = s.text.word_space_transform;
}
fn copy_text_underline_offset(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.text.text_underline_offset, s.text.text_underline_offset.clone());
}
pub(crate) fn finalize_underline_offset(s: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    let mut offset = s.text.text_underline_offset.clone();
    super::calc::compute_length_percentage_live_viewport(&mut offset, resolve);
    crate::set_if_changed!(s.text.text_underline_offset, offset);
}
fn copy_text_underline_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_underline_position = s.text.text_underline_position;
}
fn copy_text_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.white_space.wrap_mode = s.text.white_space.wrap_mode;
    d.text.text_wrap_style = s.text.text_wrap_style;
}
fn copy_text_overflow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.text_overflow = s.box_.text_overflow.clone();
}
fn copy_text_shadow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_shadow = s.text_shadow.clone();
    if d.rare.is_some() || s.rare().text_shadow_values.is_some() {
        d.rare_mut().text_shadow_values = s.rare().text_shadow_values.clone();
    }
}

// ── Word / overflow-wrap ────────────────────────────────────────────────────

fn apply_word_break(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_word_break(v) {
        s.text.word_break = value;
    }
}
fn apply_overflow_wrap(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_overflow_wrap(v) {
        s.text.overflow_wrap = value;
    }
}

fn copy_word_break(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.word_break = s.text.word_break;
}
fn copy_overflow_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.overflow_wrap = s.text.overflow_wrap;
}

// ── List style ──────────────────────────────────────────────────────────────

fn apply_list_style_type(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::value_parse::parse_list_style_type(v) else { return; };
    // A declaration from the element's own tree; `::part()` rules from an
    // enclosing tree set the scope after applying (`shadow_parts.rs`).
    s.text.counter_style_scope = 0;
    let super::value_parse::ParsedListStyleType::Identifier(value) = value else {
        if let super::value_parse::ParsedListStyleType::String(text) = value {
            s.text.list_style_type = ListStyleType::String;
            s.text.custom_list_style_type = text;
        }
        return;
    };
    let keyword = value.to_ascii_lowercase();
    s.text.custom_list_style_type.clear();
    if let Some((name, _)) = crate::css::predefined_numeric_counter(&keyword) {
        s.text.list_style_type = ListStyleType::Numeric(name);
        return;
    }
    s.text.list_style_type = match keyword.as_str() {
        "none" => ListStyleType::None,
        "disc" => ListStyleType::Disc,
        "circle" => ListStyleType::Circle,
        "square" => ListStyleType::Square,
        "decimal" => ListStyleType::Decimal,
        "decimal-leading-zero" => ListStyleType::DecimalLeadingZero,
        "lower-alpha" => ListStyleType::LowerAlpha,
        "upper-alpha" => ListStyleType::UpperAlpha,
        "lower-latin" => ListStyleType::LowerLatin,
        "upper-latin" => ListStyleType::UpperLatin,
        "lower-roman" => ListStyleType::LowerRoman,
        "upper-roman" => ListStyleType::UpperRoman,
        "lower-greek" => ListStyleType::LowerGreek,
        "armenian" => ListStyleType::Armenian,
        "upper-armenian" => ListStyleType::UpperArmenian,
        "lower-armenian" => ListStyleType::LowerArmenian,
        "georgian" => ListStyleType::Georgian,
        "hebrew" => ListStyleType::Hebrew,
        "hiragana" => ListStyleType::Hiragana,
        "katakana" => ListStyleType::Katakana,
        "hiragana-iroha" => ListStyleType::HiraganaIroha,
        "katakana-iroha" => ListStyleType::KatakanaIroha,
        "cjk-decimal" => ListStyleType::CjkDecimal,
        "disclosure-open" => ListStyleType::DisclosureOpen,
        "disclosure-closed" => ListStyleType::DisclosureClosed,
        _ => {
            s.text.custom_list_style_type = value.into_owned();
            ListStyleType::None
        }
    };
}
fn apply_list_style_position(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_list_style_position(v) {
        s.text.list_style_position = value;
    }
}
fn apply_list_style_image(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_list_style_image(v) {
        s.text.list_style_image = value;
    }
}
fn apply_list_style(s: &mut ComputedStyle, v: &str) {
    let Some((marker, position, image)) = super::value_parse::parse_list_style(v) else { return; };
    apply_list_style_type(s, &marker);
    s.text.list_style_position = position;
    s.text.list_style_image = image;
}

fn copy_list_style_type(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.list_style_type = s.text.list_style_type;
    d.text.custom_list_style_type = s.text.custom_list_style_type.clone();
    d.text.counter_style_scope = s.text.counter_style_scope;
}
fn copy_list_style_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.list_style_position = s.text.list_style_position;
}
fn copy_list_style_image(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.list_style_image = s.text.list_style_image.clone();
}

// ── Flexbox ─────────────────────────────────────────────────────────────────

fn apply_flex_direction(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("row", FlexDirection::Row), ("row-reverse", FlexDirection::RowReverse), ("column", FlexDirection::Column), ("column-reverse", FlexDirection::ColumnReverse)]) { s.layout.flex_direction = value; }
}
fn apply_flex_wrap(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = FlexWrap::parse(v.trim()) { s.layout.flex_wrap = value; }
}
fn apply_flex_grow(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_nonnegative_number(v) {
        s.layout.flex_grow = value;
    }
}
fn apply_flex_shrink(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_nonnegative_number(v) {
        s.layout.flex_shrink = value;
    }
}
fn apply_flex_basis(s: &mut ComputedStyle, v: &str) {
    if let Some(basis) = super::value_parse::parse_flex_basis(v) {
        s.layout.flex_basis = basis;
    }
}
fn apply_order(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_layout_integer_value(v) {
        super::apply::apply_css_value(s, PropertyId::Order, &value);
    }
}

fn apply_flex(s: &mut ComputedStyle, v: &str) {
    let Some((grow, shrink, basis)) = super::value_parse::parse_flex(v) else { return; };
    s.layout.flex_grow = grow;
    s.layout.flex_shrink = shrink;
    s.layout.flex_basis = basis;
}
fn apply_flex_flow(s: &mut ComputedStyle, v: &str) {
    let Some((direction, wrap)) = super::value_parse::parse_flex_flow(v) else { return; };
    s.layout.flex_direction = direction;
    s.layout.flex_wrap = wrap;
}
fn apply_box_alignment(s: &mut ComputedStyle, id: PropertyId, v: &str) {
    if let Some(parsed) = super::box_alignment::parse(id, v) {
        super::box_alignment::apply(s, parsed);
    }
}

pub const SAFETY_JUSTIFY_CONTENT: u8 = 1;
pub const SAFETY_ALIGN_CONTENT: u8 = 2;
pub const SAFETY_ALIGN_ITEMS: u8 = 4;
pub const SAFETY_ALIGN_SELF: u8 = 8;
pub const SAFETY_JUSTIFY_ITEMS: u8 = 16;
pub const SAFETY_JUSTIFY_SELF: u8 = 32;

fn apply_justify_content(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::JustifyContent, v);
}
fn apply_align_items(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::AlignItems, v);
}
fn apply_align_self(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::AlignSelf, v);
}
fn apply_align_content(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::AlignContent, v);
}
fn apply_justify_items(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::JustifyItems, v);
}
fn apply_justify_self(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::JustifySelf, v);
}
fn apply_gap(s: &mut ComputedStyle, v: &str) {
    // `gap: <row> <column>` — the one-value form applies to both. Parsing the
    // whole declaration as a single length made `gap: 10px 30px` unparseable,
    // so both gaps fell back to their initial value.
    let toks = super::split_css_shorthand_values(v);
    let row = parse_length(toks.first().map(|t| t.as_str()).unwrap_or(v));
    let col = match toks.get(1) {
        Some(t) => parse_length(t.as_str()),
        None => row.clone(),
    };
    s.layout.row_gap = row.clone();
    s.layout.column_gap = col;
    s.layout.gap = row;
}
fn apply_row_gap(s: &mut ComputedStyle, v: &str) {
    s.layout.row_gap = parse_length(v);
}
fn apply_column_gap(s: &mut ComputedStyle, v: &str) {
    s.layout.column_gap = parse_length(v);
}

fn copy_flex_direction(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.flex_direction = s.layout.flex_direction;
}
fn copy_flex_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.flex_wrap = s.layout.flex_wrap;
}
fn copy_flex_grow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.flex_grow = s.layout.flex_grow;
}
fn copy_flex_shrink(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.flex_shrink = s.layout.flex_shrink;
}
fn copy_flex_basis(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.flex_basis = s.layout.flex_basis.clone();
}
/// `flex-line-count: <integer [1,∞]>` (css-flexbox-2 §6.1).
fn apply_flex_line_count(s: &mut ComputedStyle, v: &str) {
    if let Some(n) = super::calc::parse_positive_integer(v) {
        s.layout.flex_line_count = n.max(1) as u32;
    }
}
fn copy_flex_line_count(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.flex_line_count = s.layout.flex_line_count;
}
fn copy_order(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.order = s.layout.order;
    if d.rare().calculated_order.is_some() || s.rare().calculated_order.is_some() {
        d.rare_mut().calculated_order = s.rare().calculated_order.clone();
    }
}
fn copy_justify_content(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.justify_content = s.layout.justify_content;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::JustifyContent);
}
fn copy_align_items(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.align_items = s.layout.align_items;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::AlignItems);
}
fn copy_align_self(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.align_self = s.layout.align_self;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::AlignSelf);
}
fn copy_align_content(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.align_content = s.layout.align_content;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::AlignContent);
}
fn copy_justify_items(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.justify_items = s.layout.justify_items;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::JustifyItems);
}
fn copy_justify_self(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.justify_self = s.layout.justify_self;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::JustifySelf);
}
fn copy_row_gap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.row_gap = s.layout.row_gap.clone();
    d.layout.gap = s.layout.gap.clone();
}
fn copy_column_gap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_gap = s.layout.column_gap.clone();
}

// ── Grid ────────────────────────────────────────────────────────────────────

fn apply_grid_template_columns(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = super::grid_parse::parse_track_list_checked(v) else { return; };
    apply_grid_template_columns_parsed(s, parsed);
}
fn apply_grid_template_columns_parsed(s: &mut ComputedStyle, parsed: super::grid_parse::ParsedTrackList) {
    let tracks = parsed.tracks;
    s.rare_mut().auto_repeat_columns = parsed.auto_repeat;
    s.rare_mut().auto_fit_columns = parsed.auto_fit;
    set_auto_repeat_names(s, 0, parsed.auto_repeat_names);
    if tracks.first().map(|t| t.is_subgrid()).unwrap_or(false) {
        s.layout.subgrid_columns = true;
        let rare = s.rare_mut();
        rare.subgrid_auto_fill[0] = rare.auto_repeat_columns.first().map(|track| (track.value as usize,
            rare.auto_repeat_columns.len(), track.min_value as usize));
        rare.auto_repeat_columns = Vec::new();
        rare.grid_template_columns = Vec::new();
    } else {
        s.layout.subgrid_columns = false;
        s.rare_mut().subgrid_auto_fill[0] = None;
        s.rare_mut().grid_template_columns = tracks;
    }
    s.layout.grid_col_line_names = parsed.line_names;
}
/// Store one axis's auto-repeat line names (0 columns, 1 rows), dropping the
/// box when neither axis names a line inside its pattern.
fn set_auto_repeat_names(s: &mut ComputedStyle, axis: usize,
    names: std::collections::HashMap<String, Vec<usize>>) {
    if names.is_empty() && s.rare().auto_repeat_line_names.is_none() { return; }
    let rare = s.rare_mut();
    let boxed = rare.auto_repeat_line_names.get_or_insert_with(Default::default);
    boxed[axis] = names;
    if boxed.iter().all(|names| names.is_empty()) { rare.auto_repeat_line_names = None; }
}
fn apply_grid_template_rows(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = super::grid_parse::parse_track_list_checked(v) else { return; };
    apply_grid_template_rows_parsed(s, parsed);
}
fn apply_grid_template_rows_parsed(s: &mut ComputedStyle, parsed: super::grid_parse::ParsedTrackList) {
    let tracks = parsed.tracks;
    s.rare_mut().auto_repeat_rows = parsed.auto_repeat;
    s.rare_mut().auto_fit_rows = parsed.auto_fit;
    set_auto_repeat_names(s, 1, parsed.auto_repeat_names);
    if tracks.first().map(|t| t.is_subgrid()).unwrap_or(false) {
        s.layout.subgrid_rows = true;
        let rare = s.rare_mut();
        rare.subgrid_auto_fill[1] = rare.auto_repeat_rows.first().map(|track| (track.value as usize,
            rare.auto_repeat_rows.len(), track.min_value as usize));
        rare.auto_repeat_rows = Vec::new();
        rare.grid_template_rows = Vec::new();
    } else {
        s.layout.subgrid_rows = false;
        s.rare_mut().subgrid_auto_fill[1] = None;
        s.rare_mut().grid_template_rows = tracks;
    }
    s.layout.grid_row_line_names = parsed.line_names;
}
fn apply_grid_template_areas(s: &mut ComputedStyle, v: &str) {
    let Some(areas) = super::grid_parse::parse_grid_template_areas_checked(v) else { return; };
    s.rare_mut().grid_template_areas = areas;
}
fn apply_grid_auto_columns(s: &mut ComputedStyle, v: &str) {
    let Some(tracks) = super::syntax::split_component_tokens(v).into_iter()
        .map(super::grid_parse::parse_single_track_checked).collect::<Option<Vec<_>>>()
        else { return; };
    let mut tracks = tracks.into_iter();
    let Some(first) = tracks.next() else { return; };
    s.layout.grid_auto_columns = first;
    if tracks.len() > 0 || !s.rare().grid_auto_columns_tail.is_empty() {
        s.rare_mut().grid_auto_columns_tail = tracks.collect();
    }
}
fn apply_grid_auto_rows(s: &mut ComputedStyle, v: &str) {
    let Some(tracks) = super::syntax::split_component_tokens(v).into_iter()
        .map(super::grid_parse::parse_single_track_checked).collect::<Option<Vec<_>>>()
        else { return; };
    let mut tracks = tracks.into_iter();
    let Some(first) = tracks.next() else { return; };
    s.layout.grid_auto_rows = first;
    if tracks.len() > 0 || !s.rare().grid_auto_rows_tail.is_empty() {
        s.rare_mut().grid_auto_rows_tail = tracks.collect();
    }
}
fn apply_grid_auto_flow(s: &mut ComputedStyle, v: &str) {
    if let Some(flow) = parse_grid_auto_flow(v) {
        s.layout.grid_auto_flow = flow;
    }
}
pub(super) fn parse_grid_auto_flow(v: &str) -> Option<GridAutoFlow> {
    let mut axis = None;
    let mut dense = false;
    for token in split_top_level_whitespace(v) {
        match token.to_ascii_lowercase().as_str() {
            "row" if axis.is_none() => axis = Some(false),
            "column" if axis.is_none() => axis = Some(true),
            "dense" if !dense => dense = true,
            _ => return None,
        }
    }
    if axis.is_none() && !dense { return None; }
    Some(match (axis.unwrap_or(false), dense) {
        (false, false) => GridAutoFlow::Row,
        (true, false) => GridAutoFlow::Column,
        (false, true) => GridAutoFlow::RowDense,
        (true, true) => GridAutoFlow::ColumnDense,
    })
}
fn apply_grid_column(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridColumn, v);
}
fn apply_grid_row(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridRow, v);
}
fn apply_grid_column_start(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridColumnStart, v);
}
fn apply_grid_column_end(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridColumnEnd, v);
}
fn apply_grid_row_start(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridRowStart, v);
}
fn apply_grid_row_end(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridRowEnd, v);
}
fn apply_grid_area(s: &mut ComputedStyle, v: &str) {
    apply_checked_grid_placement(s, PropertyId::GridArea, v);
}
fn apply_checked_grid_placement(s: &mut ComputedStyle, id: PropertyId, v: &str) {
    if let Some(value) = super::grid_parse::prepare_grid_placement(id, v) {
        super::grid_parse::apply_prepared_grid_placement(s, &value);
    }
}
fn apply_grid_template(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = super::grid_parse::parse_grid_template_checked(v) else { return; };
    apply_grid_template_parsed(s, parsed);
}

fn apply_grid_template_parsed(s: &mut ComputedStyle, parsed: super::grid_parse::ParsedGridTemplate) {
    apply_grid_template_rows_parsed(s, parsed.rows);
    apply_grid_template_columns_parsed(s, parsed.columns);
    s.rare_mut().grid_template_areas = parsed.areas;
}

fn apply_grid(s: &mut ComputedStyle, value: &str) {
    let Some(parsed) = super::grid_parse::parse_grid_checked(value) else { return; };
    apply_grid_parsed(s, parsed);
}

fn apply_grid_parsed(s: &mut ComputedStyle, parsed: super::grid_parse::ParsedGrid) {
    apply_grid_template_parsed(s, parsed.template);
    let mut rows = parsed.auto_rows.into_iter();
    s.layout.grid_auto_rows = rows.next().unwrap_or_else(GridTrackSize::auto);
    let mut columns = parsed.auto_columns.into_iter();
    s.layout.grid_auto_columns = columns.next().unwrap_or_else(GridTrackSize::auto);
    s.layout.grid_auto_flow = parsed.flow;
    let rare = s.rare_mut();
    rare.grid_auto_rows_tail = rows.collect();
    rare.grid_auto_columns_tail = columns.collect();
}

pub(crate) fn apply_prepared_grid_template(s: &mut ComputedStyle,
    prepared: &super::grid_parse::PreparedGridTemplate) {
    use super::grid_parse::PreparedGridTemplateValue;
    match &prepared.value {
        PreparedGridTemplateValue::Invalid => {}
        PreparedGridTemplateValue::Areas(areas) => s.rare_mut().grid_template_areas = areas.clone(),
        PreparedGridTemplateValue::Template(template) => apply_grid_template_parsed(s, template.clone()),
        PreparedGridTemplateValue::Grid(grid) => apply_grid_parsed(s, grid.clone()),
    }
}

fn copy_grid_template_columns(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().grid_template_columns = s.rare().grid_template_columns.clone();
    d.rare_mut().auto_repeat_columns = s.rare().auto_repeat_columns.clone();
    d.rare_mut().auto_fit_columns = s.rare().auto_fit_columns;
    d.rare_mut().subgrid_auto_fill[0] = s.rare().subgrid_auto_fill[0];
    set_auto_repeat_names(d, 0, s.rare().auto_repeat_line_names.as_ref()
        .map(|names| names[0].clone()).unwrap_or_default());
    d.layout.grid_col_line_names = s.layout.grid_col_line_names.clone();
    d.layout.subgrid_columns = s.layout.subgrid_columns;
}
fn copy_grid_template_rows(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().grid_template_rows = s.rare().grid_template_rows.clone();
    d.rare_mut().auto_repeat_rows = s.rare().auto_repeat_rows.clone();
    d.rare_mut().auto_fit_rows = s.rare().auto_fit_rows;
    d.rare_mut().subgrid_auto_fill[1] = s.rare().subgrid_auto_fill[1];
    set_auto_repeat_names(d, 1, s.rare().auto_repeat_line_names.as_ref()
        .map(|names| names[1].clone()).unwrap_or_default());
    d.layout.grid_row_line_names = s.layout.grid_row_line_names.clone();
    d.layout.subgrid_rows = s.layout.subgrid_rows;
}
fn copy_grid_template_areas(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().grid_template_areas = s.rare().grid_template_areas.clone();
}
fn copy_grid_auto_columns(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_auto_columns = s.layout.grid_auto_columns.clone();
    if !s.rare().grid_auto_columns_tail.is_empty() || !d.rare().grid_auto_columns_tail.is_empty() {
        d.rare_mut().grid_auto_columns_tail = s.rare().grid_auto_columns_tail.clone();
    }
}
fn copy_grid_auto_rows(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_auto_rows = s.layout.grid_auto_rows.clone();
    if !s.rare().grid_auto_rows_tail.is_empty() || !d.rare().grid_auto_rows_tail.is_empty() {
        d.rare_mut().grid_auto_rows_tail = s.rare().grid_auto_rows_tail.clone();
    }
}
/// css-grid-3 §4.2: `normal | <length-percentage [0,∞]> | infinite`.
pub(super) fn parse_flow_tolerance(v: &str) -> Option<crate::types::FlowTolerance> {
    use crate::types::FlowTolerance;
    let v = v.trim();
    if v.eq_ignore_ascii_case("normal") { return Some(FlowTolerance::Normal); }
    if v.eq_ignore_ascii_case("infinite") { return Some(FlowTolerance::Infinite); }
    super::supports::length(v, true, false).then(|| FlowTolerance::Length(parse_length(v)))
}
fn apply_flow_tolerance(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_flow_tolerance(v) && s.rare().flow_tolerance != value {
        s.rare_mut().flow_tolerance = value;
    }
}
fn copy_flow_tolerance(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().flow_tolerance != s.rare().flow_tolerance {
        d.rare_mut().flow_tolerance = s.rare().flow_tolerance.clone();
    }
}
fn apply_grid_lanes_direction(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::GridLanesDirection::parse(v) && s.rare().grid_lanes_direction != value {
        s.rare_mut().grid_lanes_direction = value;
    }
}
fn copy_grid_lanes_direction(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().grid_lanes_direction != s.rare().grid_lanes_direction {
        d.rare_mut().grid_lanes_direction = s.rare().grid_lanes_direction;
    }
}
fn apply_grid_lanes_pack(s: &mut ComputedStyle, v: &str) {
    let dense = match v.trim().to_ascii_lowercase().as_str() { "normal" => false, "dense" => true, _ => return };
    if s.rare().grid_lanes_pack_dense != dense { s.rare_mut().grid_lanes_pack_dense = dense; }
}
fn copy_grid_lanes_pack(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().grid_lanes_pack_dense != s.rare().grid_lanes_pack_dense {
        d.rare_mut().grid_lanes_pack_dense = s.rare().grid_lanes_pack_dense;
    }
}
fn copy_grid_auto_flow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_auto_flow = s.layout.grid_auto_flow;
}
fn copy_grid_column_start(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_column_start = s.layout.grid_column_start;
    d.layout.grid_column_start_name = s.layout.grid_column_start_name.clone();
    super::grid_parse::copy_grid_line_metadata(d, s, 1);
}
fn copy_grid_column_end(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_column_end = s.layout.grid_column_end;
    d.layout.grid_column_end_name = s.layout.grid_column_end_name.clone();
    super::grid_parse::copy_grid_line_metadata(d, s, 3);
}
fn copy_grid_row_start(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_row_start = s.layout.grid_row_start;
    d.layout.grid_row_start_name = s.layout.grid_row_start_name.clone();
    super::grid_parse::copy_grid_line_metadata(d, s, 0);
}
fn copy_grid_row_end(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.grid_row_end = s.layout.grid_row_end;
    d.layout.grid_row_end_name = s.layout.grid_row_end_name.clone();
    super::grid_parse::copy_grid_line_metadata(d, s, 2);
}

// ── Background ──────────────────────────────────────────────────────────────

const BG_SIZE: usize = 0;
const BG_POSITION_X: usize = 1;
const BG_POSITION_Y: usize = 2;
const BG_REPEAT: usize = 3;
const BG_CLIP: usize = 4;
const BG_ORIGIN: usize = 5;
const BG_ATTACHMENT: usize = 6;
const BG_BLEND: usize = 7;

fn apply_background(s: &mut ComputedStyle, v: &str) {
    #[cfg(test)]
    super::value_parse::solid_background_probe::record_raw_background();
    let layers = crate::css::value_parse::split_top_level_commas(v);
    if !valid_background_layers(&layers) {
        return;
    }
    if layers.len() > 1 {
        reset_background_fields(s);

        let mut all_image_layers: Vec<ComputedStyle> = Vec::new();
        let mut final_color = Color::TRANSPARENT;
        for layer in &layers {
            let mut parsed = ComputedStyle::default();
            apply_background_single_layer(&mut parsed, layer.trim());
            final_color = background_layer_color(layer.trim()).unwrap_or(parsed.background.background_color);
            all_image_layers.push(parsed);
        }

        if !all_image_layers.is_empty() {
            copy_background_layer_fields(s, &all_image_layers[0]);
            if all_image_layers.len() > 1 {
                let additional = all_image_layers[1..]
                    .iter()
                    .map(background_layer_from_style)
                    .collect();
                s.rare_mut().additional_background_layers = additional;
                sync_background_blend_layers(s);
            }
            s.rare_mut().background_list_lengths[..BG_BLEND]
                .fill(all_image_layers.len().min(u16::MAX as usize) as u16);
            s.rare_mut().background_image_count = all_image_layers.len();
        }
        s.background.background_color = final_color;
        return;
    }

    apply_background_single_layer(s, v);
}

pub(crate) fn valid_background_declaration(value: &str) -> bool {
    let layers = crate::css::value_parse::split_top_level_commas(value);
    valid_background_layers(&layers) && layers.iter().all(|layer|
        super::syntax::split_component_tokens(layer).into_iter().all(|token| {
            let image = super::syntax::url_body(token).is_some()
                || super::syntax::name_token(token).is_some_and(|(name, _, function)|
                    function && (super::apply::gradient_function_name(&name)
                        || image_set_function_name(&name) || name.eq_ignore_ascii_case("filter")
                        || solid_image_function_name(&name) || name.eq_ignore_ascii_case("paint")));
            !image || background_image_is_valid(token)
        }))
}

fn valid_background_layers(layers: &[&str]) -> bool {
    layers.iter().enumerate().all(|(index, layer)|
        valid_background_layer(layer, index + 1 == layers.len()))
        && layers.iter().filter_map(|layer| remove_top_level_function(layer, "image-set("))
            .all(|(image_set, _)| parse_background_image_layer(&image_set).is_some())
}

fn valid_background_layer(layer: &str, final_layer: bool) -> bool {
    let layer = layer.trim();
    if layer.is_empty() {
        return false;
    }
    // Custom properties are substituted by the cascade before this parser runs.
    if super::apply::contains_var_function(layer) {
        return true;
    }
    let slash = find_top_level_char(layer, '/');
    let (before_size, after_size) = slash
        .map(|index| (&layer[..index], Some(&layer[index + 1..])))
        .unwrap_or((layer, None));
    let mut image_count = 0;
    let mut color_count = 0;
    let mut attachments = 0;
    let mut boxes = 0;
    let mut repeat = Vec::new();
    let mut position = Vec::new();

    let mut size_token_count = 0;
    if let Some(after_size) = after_size {
        let size_tokens = background_size_tokens(after_size);
        size_token_count = size_tokens.len();
        if size_token_count == 0 || parse_background_size_layer(&size_tokens.join(" ")).is_none() {
            return false;
        }
    }

    for (after_slash, tokens) in [
        (false, super::syntax::split_component_tokens(before_size)),
        (
            true,
            after_size
                .map(super::syntax::split_component_tokens)
                .unwrap_or_default()
                .into_iter()
                .skip(size_token_count)
                .collect(),
        ),
    ] {
        for token in tokens {
            let keyword = super::syntax::keyword_token(token);
            let lower = keyword.as_deref().unwrap_or(token).to_ascii_lowercase();
            if lower == "none"
                || super::syntax::url_body(token).is_some()
                || super::syntax::name_token(token).is_some_and(|(name, _, function)| {
                    function
                        && (super::apply::gradient_function_name(&name)
                            || image_set_function_name(&name)
                            || (name.eq_ignore_ascii_case("filter")
                                && parse_filter_image_layer(token).is_some())
                            || (solid_image_function_name(&name)
                                && solid_image_function_layer(token).is_some())
                            // css-paint-api-1 §5 `paint()`.
                            || (name.eq_ignore_ascii_case("paint")
                                && super::paint_function::parse(token).is_some()))
                })
            {
                image_count += 1;
                if super::syntax::url_body(token).is_some()
                    && !super::apply::parse_url_function(token)
                        .is_some_and(|(_, end)| end == token.len())
                {
                    return false;
                }
            } else if parse_color(token).is_some() {
                color_count += 1;
            } else if is_background_repeat_token(token) {
                repeat.push(token);
            } else if matches!(lower.as_str(), "scroll" | "fixed" | "local") {
                attachments += 1;
            } else if matches!(
                lower.as_str(),
                "border-box" | "padding-box" | "content-box" | "text"
            ) {
                boxes += 1;
            } else if !after_slash
                && (matches!(
                    lower.as_str(),
                    "left" | "right" | "top" | "bottom" | "center"
                ) || background_position_length(token).is_some())
            {
                position.push(token);
            } else {
                return false;
            }
        }
    }

    image_count <= 1
        && color_count <= usize::from(final_layer)
        && attachments <= 1
        && boxes <= 2
        && (repeat.is_empty() || parse_background_repeat_value(&repeat.join(" ")).is_some())
        && (position.is_empty() || parse_background_position_pair(&position.join(" ")).is_some())
        && (slash.is_none() || !position.is_empty())
}

pub(super) fn apply_solid_background_color(s: &mut ComputedStyle, color: Color) {
    reset_background_fields(s);
    s.background.background_color = color;
}

fn reset_background_fields(s: &mut ComputedStyle) {
    crate::set_if_changed!(s.background.background_color, Color::TRANSPARENT);
    reset_background_image_fields(s);
    s.rare_mut().additional_background_layers.clear();
    s.rare_mut().background_list_lengths[..BG_BLEND].fill(1);
    crate::set_if_changed!(s.background.background_position_x, CssLength::Percent(0.0));
    crate::set_if_changed!(s.background.background_position_y, CssLength::Percent(0.0));
    crate::set_if_changed!(s.background.background_size, BackgroundSize::Auto);
    crate::set_if_changed!(s.background.background_size_w, CssLength::Auto);
    crate::set_if_changed!(s.background.background_size_h, CssLength::Auto);
    crate::set_if_changed!(s.background.background_repeat, BackgroundRepeat::Repeat);
    crate::set_if_changed!(s.background.background_attachment, BackgroundAttachment::Scroll);
    crate::set_if_changed!(s.background.background_origin, BackgroundClip::PaddingBox);
    crate::set_if_changed!(s.background.background_clip, BackgroundClip::BorderBox);
}

fn reset_background_image_fields(s: &mut ComputedStyle) {
    s.rare_mut().background_image_count = 1;
    if !s.background.background_image_url.is_empty() { s.background.background_image_url.clear(); }
    s.rare_mut().background_image_set_source = None;
    crate::set_if_changed!(s.background.gradient_type, GradientType::None);
    crate::set_if_changed!(s.background.gradient_angle, 180.0);
    crate::set_if_changed!(s.background.gradient_direction, GradientDirection::Angle(180.0));
    crate::set_if_changed!(s.background.gradient_radial_shape, GradientRadialShape::Ellipse);
    crate::set_if_changed!(s.background.gradient_radial_size, GradientRadialSize::FarthestCorner);
    crate::set_if_changed!(s.background.gradient_radial_radius_x, CssLength::Auto);
    crate::set_if_changed!(s.background.gradient_radial_radius_y, CssLength::Auto);
    crate::set_if_changed!(s.background.gradient_radial_position_x, CssLength::Percent(50.0));
    crate::set_if_changed!(s.background.gradient_radial_position_y, CssLength::Percent(50.0));
    s.rare_mut().gradient_stops.clear();
    s.rare_mut().gradient_interpolation = None;
    if s.rare().gradient_filter.is_some() { s.rare_mut().gradient_filter = None; }
    if s.rare().background_image_source.is_some() { s.rare_mut().background_image_source = None; }
    if s.rare().background_cross_fade.is_some() { s.rare_mut().background_cross_fade = None; }
    for layer in &mut s.rare_mut().additional_background_layers {
        reset_background_layer_image(layer);
    }
}

fn reset_background_layer_image(layer: &mut BackgroundLayer) {
    layer.image_url.clear();
    layer.image_set_source = None;
    layer.gradient_type = GradientType::None;
    layer.gradient_angle = 180.0;
    layer.gradient_direction = GradientDirection::Angle(180.0);
    layer.gradient_radial_shape = GradientRadialShape::Ellipse;
    layer.gradient_radial_size = GradientRadialSize::FarthestCorner;
    layer.gradient_radial_radius_x = CssLength::Auto;
    layer.gradient_radial_radius_y = CssLength::Auto;
    layer.gradient_radial_position_x = CssLength::Percent(50.0);
    layer.gradient_radial_position_y = CssLength::Percent(50.0);
    layer.gradient_stops.clear();
    layer.gradient_interpolation = None;
    layer.gradient_filter = None;
    layer.image_source = None;
    layer.cross_fade = None;
}

pub(crate) fn background_layer_from_style(style: &ComputedStyle) -> BackgroundLayer {
    BackgroundLayer {
        image_url: style.background.background_image_url.clone(),
        image_set_source: style.rare().background_image_set_source.clone(),
        gradient_type: style.background.gradient_type,
        gradient_angle: style.background.gradient_angle,
        gradient_direction: style.background.gradient_direction,
        gradient_radial_shape: style.background.gradient_radial_shape,
        gradient_radial_size: style.background.gradient_radial_size,
        gradient_radial_radius_x: style.background.gradient_radial_radius_x.clone(),
        gradient_radial_radius_y: style.background.gradient_radial_radius_y.clone(),
        gradient_radial_position_x: style.background.gradient_radial_position_x.clone(),
        gradient_radial_position_y: style.background.gradient_radial_position_y.clone(),
        gradient_stops: style.rare().gradient_stops.clone(),
        gradient_interpolation: style.rare().gradient_interpolation,
        gradient_filter: style.rare().gradient_filter.clone(),
        image_source: style.rare().background_image_source.clone(),
        cross_fade: style.rare().background_cross_fade.clone(),
        position_x: style.background.background_position_x.clone(),
        position_y: style.background.background_position_y.clone(),
        size: style.background.background_size,
        size_w: style.background.background_size_w.clone(),
        size_h: style.background.background_size_h.clone(),
        repeat: style.background.background_repeat,
        attachment: style.background.background_attachment,
        origin: style.background.background_origin,
        clip: style.background.background_clip,
        blend_mode: first_background_blend_mode(style),
    }
}

fn ensure_background_layer_count(s: &mut ComputedStyle, count: usize) {
    while s.rare().additional_background_layers.len() + 1 < count {
        let index = s.rare().additional_background_layers.len() + 1;
        let lengths = s.rare().background_list_lengths;
        let mut layer = background_layer_from_style(s);
        let source = |slot: usize| {
            let source_index = index % usize::from(lengths[slot].max(1));
            source_index
                .checked_sub(1)
                .and_then(|source_index| s.rare().additional_background_layers.get(source_index))
        };
        if let Some(source) = source(BG_SIZE) {
            layer.size = source.size;
            layer.size_w = source.size_w.clone();
            layer.size_h = source.size_h.clone();
        }
        if let Some(source) = source(BG_POSITION_X) {
            layer.position_x = source.position_x.clone();
        }
        if let Some(source) = source(BG_POSITION_Y) {
            layer.position_y = source.position_y.clone();
        }
        if let Some(source) = source(BG_REPEAT) {
            layer.repeat = source.repeat;
        }
        if let Some(source) = source(BG_CLIP) {
            layer.clip = source.clip;
        }
        if let Some(source) = source(BG_ORIGIN) {
            layer.origin = source.origin;
        }
        if let Some(source) = source(BG_ATTACHMENT) {
            layer.attachment = source.attachment;
        }
        if let Some(source) = source(BG_BLEND) {
            layer.blend_mode = source.blend_mode.clone();
        }
        reset_background_layer_image(&mut layer);
        s.rare_mut().additional_background_layers.push(layer);
    }
}

fn copy_background_image_to_layer(dst: &mut BackgroundLayer, src: &ComputedStyle) {
    dst.image_url = src.background.background_image_url.clone();
    dst.image_set_source = src.rare().background_image_set_source.clone();
    dst.gradient_type = src.background.gradient_type;
    dst.gradient_angle = src.background.gradient_angle;
    dst.gradient_direction = src.background.gradient_direction;
    dst.gradient_radial_shape = src.background.gradient_radial_shape;
    dst.gradient_radial_size = src.background.gradient_radial_size;
    dst.gradient_radial_radius_x = src.background.gradient_radial_radius_x.clone();
    dst.gradient_radial_radius_y = src.background.gradient_radial_radius_y.clone();
    dst.gradient_radial_position_x = src.background.gradient_radial_position_x.clone();
    dst.gradient_radial_position_y = src.background.gradient_radial_position_y.clone();
    dst.gradient_stops = src.rare().gradient_stops.clone();
    dst.gradient_interpolation = src.rare().gradient_interpolation;
    dst.gradient_filter = src.rare().gradient_filter.clone();
    dst.image_source = src.rare().background_image_source.clone();
    dst.cross_fade = src.rare().background_cross_fade.clone();
}

fn copy_background_layer_image(dst: &mut BackgroundLayer, src: &BackgroundLayer) {
    dst.image_url = src.image_url.clone();
    dst.image_set_source = src.image_set_source.clone();
    dst.gradient_type = src.gradient_type;
    dst.gradient_angle = src.gradient_angle;
    dst.gradient_direction = src.gradient_direction;
    dst.gradient_radial_shape = src.gradient_radial_shape;
    dst.gradient_radial_size = src.gradient_radial_size;
    dst.gradient_radial_radius_x = src.gradient_radial_radius_x.clone();
    dst.gradient_radial_radius_y = src.gradient_radial_radius_y.clone();
    dst.gradient_radial_position_x = src.gradient_radial_position_x.clone();
    dst.gradient_radial_position_y = src.gradient_radial_position_y.clone();
    dst.gradient_stops = src.gradient_stops.clone();
    dst.gradient_interpolation = src.gradient_interpolation;
    dst.gradient_filter = src.gradient_filter.clone();
    dst.image_source = src.image_source.clone();
    dst.cross_fade = src.cross_fade.clone();
}

fn copy_background_layer_fields(dst: &mut ComputedStyle, src: &ComputedStyle) {
    copy_background_image_fields(dst, src);
    dst.background.background_position_x = src.background.background_position_x.clone();
    dst.background.background_position_y = src.background.background_position_y.clone();
    dst.background.background_size = src.background.background_size;
    dst.background.background_size_w = src.background.background_size_w.clone();
    dst.background.background_size_h = src.background.background_size_h.clone();
    dst.background.background_repeat = src.background.background_repeat;
    dst.background.background_attachment = src.background.background_attachment;
    dst.background.background_origin = src.background.background_origin;
    dst.background.background_clip = src.background.background_clip;
}

fn copy_background_image_fields(dst: &mut ComputedStyle, src: &ComputedStyle) {
    dst.rare_mut().background_image_count = src.rare().background_image_count;
    dst.background.background_image_url = src.background.background_image_url.clone();
    dst.rare_mut().background_image_set_source = src.rare().background_image_set_source.clone();
    dst.background.gradient_type = src.background.gradient_type;
    dst.background.gradient_angle = src.background.gradient_angle;
    dst.background.gradient_direction = src.background.gradient_direction;
    dst.background.gradient_radial_shape = src.background.gradient_radial_shape;
    dst.background.gradient_radial_size = src.background.gradient_radial_size;
    dst.background.gradient_radial_radius_x = src.background.gradient_radial_radius_x.clone();
    dst.background.gradient_radial_radius_y = src.background.gradient_radial_radius_y.clone();
    dst.background.gradient_radial_position_x = src.background.gradient_radial_position_x.clone();
    dst.background.gradient_radial_position_y = src.background.gradient_radial_position_y.clone();
    dst.rare_mut().gradient_stops = src.rare().gradient_stops.clone();
    dst.rare_mut().gradient_interpolation = src.rare().gradient_interpolation;
    if dst.rare().gradient_filter != src.rare().gradient_filter {
        dst.rare_mut().gradient_filter = src.rare().gradient_filter.clone();
    }
    if dst.rare().background_image_source != src.rare().background_image_source {
        dst.rare_mut().background_image_source = src.rare().background_image_source.clone();
    }
    if dst.rare().background_cross_fade != src.rare().background_cross_fade {
        dst.rare_mut().background_cross_fade = src.rare().background_cross_fade.clone();
    }
}

fn background_layer_color(layer: &str) -> Option<Color> {
    super::syntax::split_component_tokens(layer)
        .into_iter()
        .filter_map(parse_color)
        .next()
}

fn remove_top_level_function(value: &str, marker: &str) -> Option<(String, String)> {
    let wanted = marker.strip_suffix('(')?;
    let (start, end) = super::syntax::find_top_level_function(value, |name| {
        if wanted == "gradient" {
            super::apply::gradient_function_name(name)
        } else if wanted == "image-set" {
            image_set_function_name(name)
        } else {
            name.eq_ignore_ascii_case(wanted)
        }
    })?;
    Some((
        value[start..end].to_string(),
        format!("{} {}", &value[..start], &value[end..]),
    ))
}

fn apply_background_single_layer(s: &mut ComputedStyle, v: &str) {
    reset_background_fields(s);
    let mut v_without_image = v.to_string();
    if let Some((gradient, rest)) = remove_top_level_function(v, "gradient(") {
        super::apply_gradient(s, &gradient);
        v_without_image = rest;
    }
    if let Some((image_set, rest)) = remove_top_level_function(&v_without_image, "image-set(") {
        if let Some(parsed) = parse_background_image_layer(&image_set) {
            parsed.apply_to_style(s);
            v_without_image = rest;
        }
    }
    if let Some((filter, rest)) = remove_top_level_function(&v_without_image, "filter(") {
        if let Some(parsed) = parse_background_image_layer(&filter) {
            parsed.apply_to_style(s);
            v_without_image = rest;
        }
    }
    for function in ["image(", "cross-fade(", "paint("] {
        if let Some((image, rest)) = remove_top_level_function(&v_without_image, function)
            && let Some(parsed) = parse_background_image_layer(&image)
        {
            parsed.apply_to_style(s);
            v_without_image = rest;
        }
    }

    if let Some((url_function, rest)) = remove_top_level_function(&v_without_image, "url(")
        && let Some((url, end)) = super::apply::parse_url_function(&url_function)
        && end == url_function.len()
    {
        s.background.background_image_url = url;
        v_without_image = rest;
    }
    let v_rest = v_without_image.trim();
    let (pos_part, size_part) = if let Some(slash) = find_top_level_char(v_rest, '/') {
        (&v_rest[..slash], Some(&v_rest[slash + 1..]))
    } else {
        (v_rest, None)
    };
    if let Some(size_str) = size_part {
        let size_tokens = background_size_tokens(size_str);
        if let Some((size, width, height)) = parse_background_size_layer(&size_tokens.join(" ")) {
            s.background.background_size = size;
            s.background.background_size_w = width;
            s.background.background_size_h = height;
        }
        let repeat_tokens: Vec<&str> = split_top_level_whitespace(size_str)
            .into_iter()
            .skip(1)
            .filter(|tok| is_background_repeat_token(tok))
            .collect();
        apply_background_repeat_tokens(s, &repeat_tokens);
        let misc_tokens: Vec<&str> = split_top_level_whitespace(size_str)
            .into_iter()
            .skip(1)
            .collect();
        apply_background_misc_tokens(s, &misc_tokens);
    }
    let mut pos_tokens: Vec<String> = Vec::new();
    let mut repeat_tokens: Vec<&str> = Vec::new();
    let mut misc_tokens: Vec<&str> = Vec::new();
    for token in split_top_level_whitespace(pos_part) {
        let keyword = super::syntax::keyword_token(token);
        let token_lower = keyword.as_deref().unwrap_or(token).to_ascii_lowercase();
        match token_lower.as_str() {
            "none" => {
                s.background.background_image_url.clear();
            }
            "no-repeat" | "repeat-x" | "repeat-y" | "repeat" | "space" | "round" => {
                repeat_tokens.push(token);
            }
            "scroll" | "fixed" | "local" | "border-box" | "padding-box" | "content-box"
            | "text" => {
                misc_tokens.push(token);
            }
            "left" | "center" | "right" | "top" | "bottom" => {
                pos_tokens.push(token_lower);
            }
            _ => {
                if let Some(c) = parse_color(token) {
                    s.background.background_color = c;
                } else if is_background_position_length_token(token) {
                    pos_tokens.push(token.to_string());
                }
            }
        }
    }
    apply_background_repeat_tokens(s, &repeat_tokens);
    apply_background_misc_tokens(s, &misc_tokens);
    if !pos_tokens.is_empty() {
        if let Some((x, y)) = parse_background_position_pair(&pos_tokens.join(" ")) {
            s.background.background_position_x = x;
            s.background.background_position_y = y;
        }
    }
    if let Some(color) = background_layer_color(v) {
        s.background.background_color = color;
    }
}

fn find_top_level_char(s: &str, needle: char) -> Option<usize> {
    let delimiter = u8::try_from(needle).ok()?;
    super::syntax::top_level_delimiters(s, delimiter).next()
}

pub(crate) fn split_top_level_whitespace(s: &str) -> Vec<&str> {
    super::syntax::split_component_values(s)
}

fn is_background_position_length_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    parse_length_checked(token).is_some()
        || lower.starts_with("calc(")
        || lower.starts_with("min(")
        || lower.starts_with("max(")
        || lower.starts_with("clamp(")
}

fn background_size_tokens(value: &str) -> Vec<&str> {
    split_top_level_whitespace(value)
        .into_iter()
        .take_while(|tok| {
            let lower = tok.to_ascii_lowercase();
            lower == "auto"
                || lower == "cover"
                || lower == "contain"
                || parse_length_checked(tok).is_some()
        })
        .take(2)
        .collect()
}

fn apply_background_misc_tokens(s: &mut ComputedStyle, tokens: &[&str]) {
    let mut boxes = Vec::new();
    for token in tokens {
        let Some(keyword) = super::syntax::keyword_token(token) else { continue; };
        match keyword.to_ascii_lowercase().as_str() {
            "scroll" | "fixed" | "local" => apply_background_attachment(s, token),
            "border-box" | "padding-box" | "content-box" | "text" => boxes.push(*token),
            _ => {}
        }
    }
    if let Some(first) = boxes.first().copied() {
        apply_background_origin(s, first);
        apply_background_clip(s, boxes.get(1).copied().unwrap_or(first));
    }
}

fn apply_background_image(s: &mut ComputedStyle, v: &str) {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    let Some(parsed): Option<Vec<_>> = layers
        .iter()
        .map(|layer| parse_background_image_layer(layer.trim()))
        .collect()
    else {
        return;
    };
    let Some(first) = parsed.first() else {
        return;
    };
    reset_background_image_fields(s);
    first.apply_to_style(s);
    s.rare_mut().background_image_count = parsed.len();
    if parsed.len() > 1 {
        ensure_background_layer_count(s, parsed.len());
        for (dst, src) in s
            .rare_mut()
            .additional_background_layers
            .iter_mut()
            .zip(&parsed[1..])
        {
            src.apply_to_layer(dst);
        }
        sync_background_blend_layers(s);
    }
}

/// The layer an `image()` or `cross-fade()` of solid colours paints as:
/// css-images-4 §2.1 `image(<color>)` is a solid-colour image with no natural
/// size, which is what a two-stop `linear-gradient()` of that colour paints
/// (WPT css-images `image-color-*`); `image(<url> | <string>)` alone is that
/// image. §2.6 `cross-fade()` of colours (or `image(<color>)`s) is one solid
/// colour: arguments without a percentage share what the others leave of
/// 100% (0 if they leave none), weights summing past 100% are scaled down to
/// it, and the colours are summed premultiplied, so weights under 100% leave
/// the result translucent (WPT `cross-fade-basic`/`-premultiplied-alpha`).
/// `image()` fallback lists, `image(<src>, <color>)` and `cross-fade()` over
/// real images are not supported and keep the declaration invalid.
fn solid_image_function_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("image") || name.eq_ignore_ascii_case("cross-fade")
}

fn solid_image_function_layer(v: &str) -> Option<(String, Option<Box<str>>)> {
    let v = v.trim();
    // Ordinary layers (`url(`, gradients, `none`) skip the tokenizer.
    if !matches!(v.as_bytes().first(), Some(b'i' | b'I' | b'c' | b'C')) { return None; }
    let (name, _, function) = super::syntax::name_token(v)?;
    if !function { return None; }
    let name = name.to_ascii_lowercase();
    if name != "image" && name != "cross-fade" { return None; }
    let inner = v.get(name.len() + 1..)?.strip_suffix(')')?;
    let image_color = |arg: &str| -> Option<String> {
        let arg = arg.trim();
        let (inner_name, _, function) = super::syntax::name_token(arg)?;
        if !function || !inner_name.eq_ignore_ascii_case("image") { return None; }
        let color = arg.get(6..)?.strip_suffix(')')?.trim();
        (super::syntax::keyword_eq(color, "currentcolor") || parse_color(color).is_some())
            .then(|| color.to_string())
    };
    if name == "image" {
        let args = crate::css::value_parse::split_top_level_commas(inner);
        if let [src, color] = args.as_slice() {
            let (url, color) = image_fallback_parts(src, color)?;
            let text = if super::syntax::keyword_eq(&color, "currentcolor") { "currentcolor".to_string() }
                else { crate::dom::computed_style::serialize_color(parse_color(&color)?) };
            return Some((format!("linear-gradient({color}, {color})"),
                Some(format!("image({url}, {text})").into())));
        }
        let [arg] = args.as_slice() else { return None };
        let arg = arg.trim();
        if arg.starts_with('"') || arg.starts_with('\'') {
            return Some((format!("url({arg})"), None));
        }
        if super::syntax::name_token(arg).is_some_and(|(n, _, f)| f && n.eq_ignore_ascii_case("url")) {
            return Some((arg.to_string(), None));
        }
        let color = image_color(v)?;
        return Some((format!("linear-gradient({color}, {color})"), Some("".into())));
    }
    // css-images-4 §2.6 over real images: the layer keeps a transparent
    // placeholder gradient (so it is a present image everywhere layers are
    // counted) and its computed text, which paint reads back as the
    // arguments (`image_cross_fade`).
    if let Some(text) = image_cross_fade_text(inner) {
        return Some(("linear-gradient(transparent, transparent)".to_string(), Some(text.into())));
    }
    let mut parts = Vec::new();
    // css-images-4 §2.6 computed value: each colour computed, a percentage
    // kept only where authored, after its image (WPT `cross-fade-computed-value`).
    let mut computed = Vec::new();
    for arg in crate::css::value_parse::split_top_level_commas(inner) {
        let tokens = split_top_level_whitespace(arg.trim());
        let (percent, image): (Vec<&str>, Vec<&str>) = tokens.iter().partition(|token| token.ends_with('%')
            && token.trim_end_matches('%').parse::<f32>().is_ok());
        if percent.len() > 1 || image.is_empty() { return None; }
        let authored = match percent.first() {
            Some(p) => {
                let value = p.trim_end_matches('%').parse::<f32>().ok()?;
                if !(0.0..=100.0).contains(&value) { return None; }
                Some(value)
            }
            None => None,
        };
        let percent = authored.map(|value| value / 100.0);
        let image = image.join(" ");
        let wrapped = image_color(&image);
        let is_image = wrapped.is_some();
        let color = wrapped.unwrap_or(image);
        if super::syntax::keyword_eq(&color, "currentcolor") { return None; }
        let color = parse_color(&color)?;
        let text = crate::dom::computed_style::serialize_color(color);
        let text = if is_image { format!("image({text})") } else { text };
        computed.push(match authored {
            Some(value) => format!("{text} {value}%"),
            None => text,
        });
        parts.push((percent, color));
    }
    if parts.is_empty() { return None; }
    let specified: f32 = parts.iter().filter_map(|(p, _)| *p).sum();
    let missing = parts.iter().filter(|(p, _)| p.is_none()).count();
    let share = if missing > 0 { (1.0 - specified).max(0.0) / missing as f32 } else { 0.0 };
    let weights: Vec<f32> = parts.iter().map(|(p, _)| p.unwrap_or(share)).collect();
    let total: f32 = weights.iter().sum();
    let scale = if total > 1.0 { 1.0 / total } else { 1.0 };
    let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for ((_, color), weight) in parts.iter().zip(&weights) {
        let alpha = color.a as f32 / 255.0 * weight * scale;
        r += color.r as f32 * alpha;
        g += color.g as f32 * alpha;
        b += color.b as f32 * alpha;
        a += alpha;
    }
    let mixed = if a > 0.0 { format!("rgba({}, {}, {}, {})", r / a, g / a, b / a, a) }
        else { "transparent".to_string() };
    Some((format!("linear-gradient({mixed}, {mixed})"),
        Some(format!("cross-fade({})", computed.join(", ")).into())))
}

/// One `cross-fade()` argument (css-images-4 §2.6): its authored
/// percentage, if any, and its image or colour text.
fn cross_fade_argument(arg: &str) -> Option<(Option<f32>, String)> {
    let tokens = split_top_level_whitespace(arg.trim());
    let (percent, image): (Vec<&str>, Vec<&str>) = tokens.iter().partition(|token| token.ends_with('%')
        && token.trim_end_matches('%').parse::<f32>().is_ok());
    if percent.len() > 1 || image.is_empty() { return None; }
    let authored = match percent.first() {
        Some(p) => {
            let value = p.trim_end_matches('%').parse::<f32>().ok()?;
            if !(0.0..=100.0).contains(&value) { return None; }
            Some(value)
        }
        None => None,
    };
    Some((authored, image.join(" ")))
}

/// The computed text of a `cross-fade()` with at least one argument that is
/// an image, not a colour: each argument as written, its authored
/// percentage after it. `None` when every argument is a colour (the solid
/// path) or one is not an `<image>`/`<color>`.
fn image_cross_fade_text(inner: &str) -> Option<String> {
    let mut texts = Vec::new();
    let mut has_image = false;
    for arg in crate::css::value_parse::split_top_level_commas(inner) {
        let (percent, image) = cross_fade_argument(arg)?;
        if parse_color(&image).is_none() && !super::syntax::keyword_eq(&image, "currentcolor") {
            let solid = super::syntax::name_token(&image).is_some_and(|(name, _, function)| function
                && name.eq_ignore_ascii_case("image")) && solid_image_function_layer(&image)
                .is_some_and(|(_, source)| source.as_deref() == Some(""));
            if !solid {
                parse_background_image_layer(&image)?;
                has_image = true;
            }
        } else if super::syntax::keyword_eq(&image, "currentcolor") {
            return None;
        }
        texts.push(match percent { Some(value) => format!("{image} {value}%"), None => image });
    }
    has_image.then(|| format!("cross-fade({})", texts.join(", ")))
}

/// One weighted input of a `cross-fade()` over images.
#[derive(Debug, PartialEq)]
pub enum CrossFadeItem {
    /// An image by URL (an `image-set()` contributes its 1x choice).
    Url(String),
    /// A gradient, or a colour as its solid two-stop gradient, which has no
    /// natural size.
    Gradient(Box<BackgroundLayer>),
}

/// A `cross-fade()` with image arguments, ready to paint: each input with
/// its final weight (css-images-4 §2.6: omitted percentages share what the
/// others leave of 100%, a sum over 100% is scaled down to it, and a sum
/// under it leaves the rest transparent).
#[derive(Debug, PartialEq)]
pub struct CrossFadeImage {
    pub(crate) items: Vec<(f32, CrossFadeItem)>,
}

/// The paint form of a computed `cross-fade(…)` text with image arguments;
/// `None` for anything else (colour cross-fades paint as their solid colour).
pub(crate) fn parse_image_cross_fade(source: &str) -> Option<CrossFadeImage> {
    if !(source.len() > 11 && source.is_char_boundary(11) && source[..11].eq_ignore_ascii_case("cross-fade(")) {
        return None;
    }
    let inner = source.get(11..)?.strip_suffix(')')?;
    let mut items = Vec::new();
    let mut has_image = false;
    for arg in crate::css::value_parse::split_top_level_commas(inner) {
        let (percent, image) = cross_fade_argument(arg)?;
        let parsed = if let Some(color) = parse_color(&image) {
            let color = crate::dom::computed_style::serialize_color(color);
            parse_background_image_layer(&format!("linear-gradient({color}, {color})"))?
        } else {
            // Any `<image>` (a gradient too) makes this the image form.
            has_image = true;
            parse_background_image_layer(&image)?
        };
        let item = match parsed {
            ParsedBackgroundImage::Url(url) => CrossFadeItem::Url(url),
            ParsedBackgroundImage::ImageSet { url, .. } => CrossFadeItem::Url(url),
            ParsedBackgroundImage::Gradient(style) => CrossFadeItem::Gradient(Box::new(background_layer_from_style(&style))),
            // A `paint()` input would need the worklet at the fade's size.
            ParsedBackgroundImage::None | ParsedBackgroundImage::Paint(_) => return None,
        };
        items.push((percent.map(|value| value / 100.0), item));
    }
    if !has_image || items.is_empty() { return None; }
    let specified: f32 = items.iter().filter_map(|(p, _)| *p).sum();
    let missing = items.iter().filter(|(p, _)| p.is_none()).count();
    let share = if missing > 0 { (1.0 - specified).max(0.0) / missing as f32 } else { 0.0 };
    let total: f32 = items.iter().map(|(p, _)| p.unwrap_or(share)).sum();
    let scale = if total > 1.0 { 1.0 / total } else { 1.0 };
    Some(CrossFadeImage { items: items.into_iter().map(|(p, item)| (p.unwrap_or(share) * scale, item)).collect() })
}

/// css-images-5 §2.1 `image(<image-src>, <color>)`: the source as a
/// `url(…)` and the colour, or `None` when either is not one.
fn image_fallback_parts(src: &str, color: &str) -> Option<(String, String)> {
    let (src, color) = (src.trim(), color.trim());
    let url = if src.starts_with('"') || src.starts_with('\'') {
        format!("url({src})")
    } else if super::syntax::name_token(src).is_some_and(|(n, _, f)| f && n.eq_ignore_ascii_case("url"))
        || super::syntax::url_body(src).is_some() {
        src.to_string()
    } else {
        return None;
    };
    super::apply::parse_url_function(&url).filter(|(_, end)| *end == url.len())?;
    (super::syntax::keyword_eq(color, "currentcolor") || parse_color(color).is_some())
        .then(|| (url, color.to_string()))
}

/// Whether a layer's `image_source` is an `image(<src>, <color>)`, whose
/// colour paints only while its image is not available (css-images-5
/// §2.1.1: an invalid or loading image).
pub(crate) fn is_image_fallback_source(source: Option<&str>) -> bool {
    source.is_some_and(|source| source.starts_with("image(url("))
}

pub(crate) enum ParsedBackgroundImage {
    None,
    Url(String),
    ImageSet { url: String, source: String },
    Gradient(Box<ComputedStyle>),
    /// css-paint-api-1 §5 `paint()`: its canonical text (`paint_function`).
    Paint(Box<str>),
}

impl ParsedBackgroundImage {
    fn apply_to_style(&self, style: &mut ComputedStyle) {
        match self {
            Self::None => {}
            Self::Url(url) => style.background.background_image_url = url.clone(),
            Self::ImageSet { url, source } => {
                style.background.background_image_url = url.clone();
                style.rare_mut().background_image_set_source = Some(source.clone());
            }
            Self::Gradient(gradient) => copy_background_image_fields(style, gradient),
            Self::Paint(source) => style.rare_mut().background_image_source = Some(source.clone()),
        }
    }

    fn apply_to_layer(&self, layer: &mut BackgroundLayer) {
        match self {
            Self::None => {}
            Self::Url(url) => layer.image_url = url.clone(),
            Self::ImageSet { url, source } => {
                layer.image_url = url.clone();
                layer.image_set_source = Some(source.clone());
            }
            Self::Gradient(gradient) => copy_background_image_to_layer(layer, gradient),
            Self::Paint(source) => layer.image_source = Some(source.clone()),
        }
    }
}

pub(crate) fn parse_background_image_layer(v: &str) -> Option<ParsedBackgroundImage> {
    if super::syntax::keyword_token(v).is_some_and(|name| name.eq_ignore_ascii_case("none")) {
        return Some(ParsedBackgroundImage::None);
    }
    if let Some(source) = super::paint_function::canonical(v) {
        return Some(ParsedBackgroundImage::Paint(source.into()));
    }
    if let Some((equivalent, source)) = solid_image_function_layer(v) {
        let mut parsed = parse_background_image_layer(&equivalent)?;
        if let (ParsedBackgroundImage::Gradient(gradient), Some(source)) = (&mut parsed, source) {
            // `image(<src>, <color>)` keeps both: the image paints when it is
            // available, the colour's gradient otherwise.
            if is_image_fallback_source(Some(&source))
                && let Some((url, _)) = super::apply::parse_url_function(&source["image(".len()..]) {
                gradient.background.background_image_url = url;
            }
            // A `cross-fade()` over images is parsed for paint once, here.
            gradient.rare_mut().background_cross_fade = parse_image_cross_fade(&source).map(std::sync::Arc::new);
            gradient.rare_mut().background_image_source = Some(source);
        }
        return Some(parsed);
    }
    if is_image_set_function(v) {
        // css-images-4 §4.2: options may be any `<image>`. A set of URL and
        // string options keeps DPR reselection; one with gradient options is
        // resolved for a 1x display (a chosen gradient paints as the layer).
        let url = match extract_image_set_url(v) {
            Some(url) => url,
            None => match content_image_set_part(v)? {
                crate::types::GeneratedContentPart::Gradient(source) => {
                    return parse_background_image_layer(&source);
                }
                crate::types::GeneratedContentPart::Image(url) => url,
                _ => return None,
            },
        };
        return Some(ParsedBackgroundImage::ImageSet {
            url,
            source: v.trim().to_string(),
        });
    } else if super::syntax::name_token(v.trim())
        .is_some_and(|(name, _, function)| function && name.eq_ignore_ascii_case("filter"))
    {
        return parse_filter_image_layer(v);
    } else if super::syntax::name_token(v.trim())
        .is_some_and(|(name, _, function)| function && super::apply::gradient_function_name(&name))
    {
        if !remove_top_level_function(v, "gradient(")
            .is_some_and(|(function, rest)| function == v.trim() && rest.trim().is_empty())
        {
            return None;
        }
        let mut s = Box::new(ComputedStyle::default());
        super::apply_gradient(&mut s, v);
        if s.background.gradient_type == GradientType::None {
            return None;
        }
        return Some(ParsedBackgroundImage::Gradient(s));
    } else if let Some((url, end)) = super::apply::parse_url_function(v.trim()) {
        if end != v.trim().len() {
            return None;
        }
        return Some(ParsedBackgroundImage::Url(url));
    }
    None
}

/// Filter Effects 1 §FilterCSSImageValue `filter(<image>, <filter-value-list>)`
/// over a gradient. The filter list is applied to each colour stop, which
/// equals filtering the painted gradient when every function is per-pixel
/// and affine on the interpolated colours (`invert()`, `opacity()`,
/// `brightness()`, `contrast()`, `grayscale()`, `sepia()`, `saturate()`,
/// `hue-rotate()` over sRGB interpolation of opaque stops). A list with a
/// spatial function (`blur()`, `drop-shadow()`) or a `url()` filter keeps
/// the stops and the whole source (`gradient_filter`); painters rasterize
/// the gradient at its concrete size and run the list over it
/// (`gradient_raster_filter_ops`).
///
/// Over a URL image the layer keeps the URL for loading and the whole
/// `filter()` text as its source (the `ImageSet` slot, which also serializes
/// it); painters run the list over the image at its concrete size
/// (`filter_image_ops`).
fn parse_filter_image_layer(v: &str) -> Option<ParsedBackgroundImage> {
    let v = v.trim();
    let (image, filters) = filter_image_parts(v)?;
    if let ParsedBackgroundImage::Url(url) = parse_background_image_layer(image.trim())? {
        return filter_image_ops(v).map(|_| ParsedBackgroundImage::ImageSet { url, source: v.to_string() });
    }
    let filters = super::apply::parse_css_filter_checked(filters.trim(), crate::types::Color::BLACK)?;
    if filters.ops.iter().any(|op| matches!(op, FilterOp::Blur(_) | FilterOp::DropShadow { .. } | FilterOp::Url(_))) {
        let ParsedBackgroundImage::Gradient(mut gradient) = parse_background_image_layer(image.trim())? else {
            return None;
        };
        gradient.rare_mut().gradient_filter = Some(v.to_string());
        return Some(ParsedBackgroundImage::Gradient(gradient));
    }
    let mut kinds = Vec::new();
    for op in &filters.ops {
        kinds.push(match op {
            FilterOp::Brightness(v) => (1, *v),
            FilterOp::Contrast(v) => (2, *v),
            FilterOp::Grayscale(v) => (3, *v),
            FilterOp::HueRotate(v) => (4, *v),
            FilterOp::Invert(v) => (5, *v),
            FilterOp::Opacity(v) => (6, *v),
            FilterOp::Saturate(v) => (7, *v),
            FilterOp::Sepia(v) => (8, *v),
            _ => return None,
        });
    }
    let ParsedBackgroundImage::Gradient(mut gradient) = parse_background_image_layer(image.trim())? else {
        return None;
    };
    for stop in &mut gradient.rare_mut().gradient_stops {
        stop.color = filter_color_with_pixel_ops(stop.color, &kinds);
        stop.authored = None;
        stop.current_color = false;
        stop.resolved_current_color = false;
    }
    Some(ParsedBackgroundImage::Gradient(gradient))
}

/// The `<image>` and filter list texts of a whole `filter(<image>, <filters>)` value.
fn filter_image_parts(v: &str) -> Option<(&str, &str)> {
    let v = v.trim();
    let (function, rest) = remove_top_level_function(v, "filter(")?;
    if function != v || !rest.trim().is_empty() { return None; }
    let open = v.find('(')?;
    let inner = v.strip_suffix(')')?.get(open + 1..)?;
    let comma = crate::css::value_parse::split_top_level_commas(inner);
    let [image, filters] = comma.as_slice() else { return None; };
    Some((image, filters))
}

/// Whether an image source text is a `filter()` image.
pub(crate) fn filter_image_source(source: &str) -> bool {
    super::syntax::name_token(source.trim())
        .is_some_and(|(name, _, function)| function && name.eq_ignore_ascii_case("filter"))
}

/// The filter list of a `filter(<image>, <filters>)` source. `url()`
/// references stay `FilterOp::Url`; painters resolve them against the
/// document with the image's concrete size as the reference box
/// (`display_list_builder::filter_image_chain`). `currentcolor` in a
/// `drop-shadow()` resolves to black.
pub(crate) fn filter_image_ops(source: &str) -> Option<crate::types::CssFilters> {
    if !filter_image_source(source) { return None; }
    let (_, filters) = filter_image_parts(source)?;
    super::apply::parse_css_filter_checked(filters.trim(), crate::types::Color::BLACK)
}

/// The filter list of a `filter(<gradient>, <filters>)` source that runs
/// over the rasterized gradient: one with `blur()`, `drop-shadow()` or a
/// `url()` filter. A per-pixel list was folded into the stops when the value
/// was parsed and gives `None` here, as does any other source.
pub(crate) fn gradient_raster_filter_ops(source: &str) -> Option<crate::types::CssFilters> {
    let filters = filter_image_ops(source)?;
    let (image, _) = filter_image_parts(source)?;
    matches!(parse_background_image_layer(image.trim())?, ParsedBackgroundImage::Gradient(_)).then_some(())?;
    filters.ops.iter()
        .any(|op| matches!(op, FilterOp::Blur(_) | FilterOp::DropShadow { .. } | FilterOp::Url(_)))
        .then_some(filters)
}

/// Runs the renderer's per-pixel CSS filter functions over one colour.
pub(crate) fn filter_color_with_pixel_ops(color: Color, kinds: &[(u8, f32)]) -> Color {
    let Some(mut pixel) = tiny_skia::Pixmap::new(1, 1) else { return color; };
    pixel.fill(tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a));
    for &(kind, amount) in kinds {
        crate::renderer::display_list_replay::apply_pixel_filter(&mut pixel, kind, amount);
    }
    let out = pixel.pixels()[0].demultiply();
    Color::rgba(out.red(), out.green(), out.blue(), out.alpha())
}

pub(super) fn background_image_is_valid(value: &str) -> bool {
    let layers = crate::css::value_parse::split_top_level_commas(value);
    !layers.is_empty()
        && layers
            .iter()
            .all(|layer| parse_background_image_layer(layer).is_some() || light_dark_image_is_valid(layer))
}

/// css-color-5 §7: `light-dark(<image>, <image>)` is an `<image>`; it is
/// resolved by the element's used color scheme before the layer is parsed,
/// so the declaration grammar only checks both branches (WPT css-images
/// `image-light-dark`).
fn light_dark_image_is_valid(layer: &str) -> bool {
    matches!(crate::css::value_parse::light_dark_arguments(layer.trim()), Some(Some((light, dark)))
        if parse_background_image_layer(light.trim()).is_some() && parse_background_image_layer(dark.trim()).is_some())
}

#[derive(Clone)]
pub(crate) struct ImageSetCandidate {
    pub(crate) url: String,
    pub(crate) resolution: f32,
    pub(crate) mime_type: Option<String>,
    supported_type: bool,
}

impl ImageSetCandidate {
    fn is_usable(&self) -> bool {
        self.supported_type && self.resolution > 0.0
    }
}

fn extract_image_set_url(v: &str) -> Option<String> {
    extract_image_set_url_for_device_pixel_ratio(v, 1.0)
}

fn is_image_set_function(v: &str) -> bool {
    super::syntax::name_token(v.trim())
        .is_some_and(|(name, _, function)| function && image_set_function_name(&name))
}

fn image_set_function_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("image-set") || name.eq_ignore_ascii_case("-webkit-image-set")
}

pub(crate) fn extract_image_set_url_for_device_pixel_ratio(
    v: &str,
    device_pixel_ratio: f32,
) -> Option<String> {
    image_set_choice_for_device_pixel_ratio(v, device_pixel_ratio).map(|(url, _)| url)
}

/// The option an `image-set()` selects for `device_pixel_ratio` (css-images-4
/// §4.2): the lowest resolution at or above it, else the highest; its URL and
/// resolution (an empty URL when no option is usable).
pub(crate) fn image_set_choice_for_device_pixel_ratio(
    v: &str,
    device_pixel_ratio: f32,
) -> Option<(String, f32)> {
    let candidates = parse_image_set_candidates(v)?;
    if !candidates.iter().any(ImageSetCandidate::is_usable) {
        return Some((String::new(), 1.0));
    }
    let device_pixel_ratio = device_pixel_ratio.max(0.01);
    candidates
        .iter()
        .filter(|candidate| candidate.is_usable())
        .filter(|candidate| candidate.resolution >= device_pixel_ratio)
        .min_by(|a, b| a.resolution.total_cmp(&b.resolution))
        .or_else(|| {
            candidates
                .iter()
                .filter(|candidate| candidate.is_usable())
                // min_by keeps the first equal candidate; CSS Images removes
                // later options with the same resolution before selection.
                .min_by(|a, b| b.resolution.total_cmp(&a.resolution))
        })
        .map(|candidate| (candidate.url.clone(), candidate.resolution))
}

/// `image-set()` in `content` (css-images-4 §4.2): the candidate for a 1x
/// display among URL *and* gradient candidates. A gradient candidate yields a
/// `Gradient` part (an element replaced by it has nothing to fetch); a set
/// with no usable candidate is an invalid image, an empty URL.
pub(crate) fn content_image_set_part(v: &str) -> Option<crate::types::GeneratedContentPart> {
    content_image_set_choice(v).map(|(part, _)| part)
}

/// The `image-set()` option for a 1x display and its resolution (1.0 when
/// none is usable).
pub(crate) fn content_image_set_choice(v: &str) -> Option<(crate::types::GeneratedContentPart, f32)> {
    use crate::types::GeneratedContentPart;
    let value = v.trim();
    let (name, body_start, function) = super::syntax::name_token(value)?;
    if !function || !image_set_function_name(&name) {
        return None;
    }
    let (inner, end) = super::syntax::function_body(value, body_start)?;
    if end + super::syntax::trivia_prefix(&value[end..]).0 != value.len() {
        return None;
    }
    let mut candidates = Vec::new();
    for candidate in super::split_top_level_commas(inner) {
        let candidate = candidate.trim();
        let gradient = super::syntax::name_token(candidate)
            .filter(|(name, _, function)| *function && super::apply::gradient_function_name(name))
            .map(|(_, start, _)| start);
        if let Some(start) = gradient {
            let (_, gradient_end) = super::syntax::function_body(candidate, start)?;
            let source = &candidate[..gradient_end];
            if !matches!(parse_background_image_layer(source), Some(ParsedBackgroundImage::Gradient(_))) {
                return None;
            }
            // Descriptors parse as they do after a URL string.
            let parsed = parse_image_set_candidate(&format!("\"\"{}", &candidate[gradient_end..])).ok()?;
            candidates.push((parsed, Some(source.to_owned())));
        } else {
            candidates.push((parse_image_set_candidate(candidate).ok()?, None));
        }
    }
    let usable = || candidates.iter().filter(|(candidate, _)| candidate.is_usable());
    let chosen = usable().filter(|(candidate, _)| candidate.resolution >= 1.0)
        .min_by(|a, b| a.0.resolution.total_cmp(&b.0.resolution))
        .or_else(|| usable().min_by(|a, b| b.0.resolution.total_cmp(&a.0.resolution)));
    Some(match chosen {
        Some((candidate, Some(gradient))) => (GeneratedContentPart::Gradient(gradient.clone()), candidate.resolution),
        Some((candidate, None)) => (GeneratedContentPart::Image(candidate.url.clone()), candidate.resolution),
        None => (GeneratedContentPart::Image(String::new()), 1.0),
    })
}

pub(crate) fn image_set_resolution_for_url(
    source: &str,
    resolved_url: &str,
    base_url: &str,
) -> Option<f32> {
    // A `filter(url(...), ...)` layer keeps its whole text in the image-set
    // slot; its one image is used at 1x.
    if filter_image_source(source) {
        let (image, _) = filter_image_parts(source)?;
        let (url, _) = super::apply::parse_url_function(image.trim())?;
        return (crate::html::resolve_url(&url, base_url) == resolved_url).then_some(1.0);
    }
    parse_image_set_candidates(source)?
        .into_iter()
        .filter(ImageSetCandidate::is_usable)
        .find(|candidate| crate::html::resolve_url(&candidate.url, base_url) == resolved_url)
        .map(|candidate| candidate.resolution)
}

pub(crate) fn parse_image_set_candidates(v: &str) -> Option<Vec<ImageSetCandidate>> {
    let value = v.trim();
    let (name, body_start, function) = super::syntax::name_token(value)?;
    if !function || !image_set_function_name(&name) {
        return None;
    }
    let (inner, end) = super::syntax::function_body(value, body_start)?;
    if end + super::syntax::trivia_prefix(&value[end..]).0 != value.len() {
        return None;
    }

    let mut candidates = Vec::new();
    for candidate in super::split_top_level_commas(inner) {
        candidates.push(parse_image_set_candidate(candidate.trim()).ok()?);
    }

    Some(candidates)
}

fn parse_image_set_candidate(candidate: &str) -> Result<ImageSetCandidate, ()> {
    let candidate = &candidate[super::syntax::trivia_prefix(candidate).0..];
    let (url, descriptors) = if candidate.starts_with(['\'', '"']) {
        super::apply::consume_css_string(candidate).ok_or(())?
    } else {
        let (url, consumed) = super::apply::parse_url_function(candidate).ok_or(())?;
        (url, &candidate[consumed..])
    };
    let mut resolution = None;
    let mut mime_type = None;
    let mut supported_type = true;
    for descriptor in split_top_level_whitespace(descriptors) {
        if super::syntax::name_token(descriptor)
            .is_some_and(|(name, _, function)| function && name.eq_ignore_ascii_case("type"))
        {
            if mime_type.is_some() {
                return Err(());
            }
            let (mime, supported) = parse_image_set_candidate_type(descriptor).ok_or(())?;
            mime_type = Some(mime);
            supported_type = supported;
        } else if resolution.is_none() {
            resolution = Some(parse_image_set_resolution_descriptor(descriptor).ok_or(())?);
        } else {
            return Err(());
        }
    }
    let resolution = resolution.unwrap_or(1.0);
    Ok(ImageSetCandidate {
        url,
        resolution,
        mime_type,
        supported_type,
    })
}

fn parse_image_set_resolution_descriptor(token: &str) -> Option<f32> {
    let token = token.trim();
    if super::calc::is_math_function(token) {
        return super::calc::parse_math_resolution_dppx(token)
            .or_else(|| super::calc::parse_contextual_resolution_dppx(token))
            .filter(|value| value.is_finite())
            .map(|value| value.max(0.0));
    }
    const CSS_DOTS_PER_INCH: f32 = 96.0;
    const CENTIMETERS_PER_INCH: f32 = 2.54;
    let (number, unit) = super::syntax::number_and_unit(token)?;
    let value = if unit.eq_ignore_ascii_case("x") || unit.eq_ignore_ascii_case("dppx") {
        number
    } else if unit.eq_ignore_ascii_case("dpi") {
        number / CSS_DOTS_PER_INCH
    } else if unit.eq_ignore_ascii_case("dpcm") {
        number * CENTIMETERS_PER_INCH / CSS_DOTS_PER_INCH
    } else {
        return None;
    };
    (value.is_finite() && value >= 0.0).then_some(value.max(0.0))
}

fn parse_image_set_candidate_type(descriptor: &str) -> Option<(String, bool)> {
    let (name, body_start, function) = super::syntax::name_token(descriptor)?;
    if !function || !name.eq_ignore_ascii_case("type") {
        return None;
    }
    let (inner, end) = super::syntax::function_body(descriptor, body_start)?;
    if end != descriptor.len() {
        return None;
    }
    let inner = &inner[super::syntax::trivia_prefix(inner).0..];
    let Some((mime, rest)) = super::apply::consume_css_string(inner) else {
        return None;
    };
    if super::syntax::trivia_prefix(rest).0 != rest.len() {
        return None;
    }
    let supported = crate::images::supports_image_mime_type(&mime);
    Some((mime, supported))
}
pub(crate) fn parse_background_size_layer(
    v: &str,
) -> Option<(BackgroundSize, CssLength, CssLength)> {
    fn component(token: &str) -> Option<CssLength> {
        if token.eq_ignore_ascii_case("auto") {
            return Some(CssLength::Auto);
        }
        let length = parse_length_checked(token)?;
        match &length {
            CssLength::Px(n)
            | CssLength::Em(n)
            | CssLength::Rem(n)
            | CssLength::FontRelative(n, _)
            | CssLength::Percent(n)
            | CssLength::Vw(n)
            | CssLength::Vh(n)
            | CssLength::LogicalViewport(n, _)
            | CssLength::Vmin(n)
            | CssLength::Vmax(n)
            | CssLength::Cqw(n)
            | CssLength::Cqh(n)
            | CssLength::Cqi(n)
            | CssLength::Cqb(n)
            | CssLength::Cqmin(n)
            | CssLength::Cqmax(n)
                if *n < 0.0 =>
            {
                None
            }
            CssLength::Auto
            | CssLength::Content
            | CssLength::None
            | CssLength::MinContent
            | CssLength::MaxContent
            | CssLength::FitContent
            | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
            | CssLength::Stretch => None,
            _ => Some(length),
        }
    }
    let tokens = split_top_level_whitespace(v);
    match tokens.as_slice() {
        [one] if one.eq_ignore_ascii_case("cover") => {
            Some((BackgroundSize::Cover, CssLength::Auto, CssLength::Auto))
        }
        [one] if one.eq_ignore_ascii_case("contain") => {
            Some((BackgroundSize::Contain, CssLength::Auto, CssLength::Auto))
        }
        [one] if one.eq_ignore_ascii_case("auto") => {
            Some((BackgroundSize::Auto, CssLength::Auto, CssLength::Auto))
        }
        [one] => Some((BackgroundSize::Explicit, component(one)?, CssLength::Auto)),
        [width, height] => Some((
            BackgroundSize::Explicit,
            component(width)?,
            component(height)?,
        )),
        _ => None,
    }
}

fn apply_background_size(s: &mut ComputedStyle, v: &str) {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    let layer_values: Vec<&str> = if layers.is_empty() {
        vec![v]
    } else {
        layers.iter().copied().collect()
    };
    let Some(sizes) = layer_values
        .iter()
        .map(|value| parse_background_size_layer(value.trim()))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_SIZE] =
        layer_values.len().min(u16::MAX as usize) as u16;
    let (size, size_w, size_h) = sizes[0].clone();
    s.background.background_size = size;
    s.background.background_size_w = size_w;
    s.background.background_size_h = size_h;
    ensure_background_layer_count(s, layer_values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        let (size, size_w, size_h) = &sizes[(idx + 1) % sizes.len()];
        layer.size = *size;
        layer.size_w = size_w.clone();
        layer.size_h = size_h.clone();
    }
}

fn edge_offset_position(edge: &str, offset: Option<CssLength>) -> CssLength {
    let lower = edge.to_ascii_lowercase();
    let base = match lower.as_str() {
        "right" | "bottom" => CssLength::Percent(100.0),
        "center" => CssLength::Percent(50.0),
        _ => CssLength::Percent(0.0),
    };
    let Some(offset) = offset else {
        return base;
    };
    match lower.as_str() {
        "right" | "bottom" => CssLength::CalcExpr(Box::new(CalcNode::Sub(
            Box::new(CalcNode::Value(CssLength::Percent(100.0))),
            Box::new(CalcNode::Value(offset)),
        ))),
        "center" => base,
        _ => offset,
    }
}

fn background_position_length(token: &str) -> Option<CssLength> {
    super::value_parse::parse_box_length(token, super::value_parse::BoxLengthGrammar::Offset)
        .filter(|length| !matches!(length, CssLength::Auto))
}

fn position_keyword(token: &str) -> Option<&'static str> {
    let name = super::syntax::keyword_token(token)?;
    ["left", "right", "top", "bottom", "center"]
        .into_iter()
        .find(|keyword| name.eq_ignore_ascii_case(keyword))
}

pub(crate) fn parse_background_position_pair(v: &str) -> Option<(CssLength, CssLength)> {
    let parts = split_top_level_whitespace(v);
    parse_position_pair_tokens(&parts)
}

pub(crate) fn parse_object_position_pair(v: &str) -> Option<(CssLength, CssLength)> {
    let parts = split_top_level_whitespace(v);
    if !matches!(parts.len(), 1 | 2 | 4) {
        return None;
    }
    parse_position_pair_tokens(&parts)
}

pub(crate) fn parse_position_pair_tokens(parts: &[&str]) -> Option<(CssLength, CssLength)> {
    let center = || CssLength::Percent(50.0);
    match parts {
        [] => return None,
        [one] => {
            return match position_keyword(one) {
                Some(edge @ ("left" | "right")) => Some((edge_offset_position(edge, None), center())),
                Some(edge @ ("top" | "bottom")) => Some((center(), edge_offset_position(edge, None))),
                Some("center") => Some((center(), center())),
                _ => Some((background_position_length(one)?, center())),
            };
        }
        [first, second] => {
            let first = position_keyword(first).unwrap_or(first);
            let second = position_keyword(second).unwrap_or(second);
            let x_keyword = |token: &str| matches!(token, "left" | "right" | "center");
            let y_keyword = |token: &str| matches!(token, "top" | "bottom" | "center");
            if x_keyword(&first) && y_keyword(&second) {
                return Some((
                    edge_offset_position(&first, None),
                    edge_offset_position(&second, None),
                ));
            }
            if y_keyword(&first) && x_keyword(&second) {
                return Some((
                    edge_offset_position(&second, None),
                    edge_offset_position(&first, None),
                ));
            }
            if x_keyword(&first) {
                return Some((
                    edge_offset_position(&first, None),
                    background_position_length(&second)?,
                ));
            }
            if y_keyword(&second) {
                return Some((
                    background_position_length(&first)?,
                    edge_offset_position(&second, None),
                ));
            }
            return Some((
                background_position_length(&first)?,
                background_position_length(&second)?,
            ));
        }
        [_, _, _] | [_, _, _, _] => {}
        _ => return None,
    }

    let mut x = None;
    let mut y = None;
    let mut centers = 0usize;
    let mut index = 0usize;
    while index < parts.len() {
        let edge = position_keyword(parts[index])?;
        match edge {
            "left" | "right" | "top" | "bottom" => {
                let offset = parts
                    .get(index + 1)
                    .and_then(|next| background_position_length(next));
                if offset.is_some() {
                    index += 1;
                }
                let value = edge_offset_position(&edge, offset);
                if matches!(edge, "left" | "right") {
                    if x.replace(value).is_some() {
                        return None;
                    }
                } else if y.replace(value).is_some() {
                    return None;
                }
            }
            "center" => centers += 1,
            _ => return None,
        }
        index += 1;
    }
    for _ in 0..centers {
        if x.is_none() {
            x = Some(center());
        } else if y.is_none() {
            y = Some(center());
        } else {
            return None;
        }
    }
    Some((x?, y?))
}

fn apply_background_position(s: &mut ComputedStyle, v: &str) {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    let layer_values: Vec<&str> = if layers.is_empty() {
        vec![v]
    } else {
        layers.iter().copied().collect()
    };
    let Some(positions) = layer_values
        .iter()
        .map(|value| parse_background_position_pair(value.trim()))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let count = layer_values.len().min(u16::MAX as usize) as u16;
    s.rare_mut().background_list_lengths[BG_POSITION_X] = count;
    s.rare_mut().background_list_lengths[BG_POSITION_Y] = count;
    let (x, y) = positions[0].clone();
    s.background.background_position_x = x;
    s.background.background_position_y = y;
    ensure_background_layer_count(s, layer_values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        let (x, y) = &positions[(idx + 1) % positions.len()];
        layer.position_x = x.clone();
        layer.position_y = y.clone();
    }
}
pub(crate) fn parse_background_position_axis(value: &str, horizontal: bool) -> Option<CssLength> {
    let parts = split_top_level_whitespace(value);
    match parts.as_slice() {
        [single] if position_keyword(single) == Some("center") => Some(CssLength::Percent(50.0)),
        [single] if matches_axis_edge(single, horizontal) => {
            Some(edge_offset_position(position_keyword(single)?, None))
        }
        [single] => background_position_length(single),
        [edge, offset] if matches_axis_edge(edge, horizontal) => Some(edge_offset_position(
            position_keyword(edge)?,
            Some(background_position_length(offset)?),
        )),
        _ => None,
    }
}

fn matches_axis_edge(value: &str, horizontal: bool) -> bool {
    if horizontal {
        matches!(position_keyword(value), Some("left" | "right"))
    } else {
        matches!(position_keyword(value), Some("top" | "bottom"))
    }
}

fn apply_background_position_x(s: &mut ComputedStyle, v: &str) {
    let Some(values) =
        parse_background_layer_values(v, |value| parse_background_position_axis(value, true))
    else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_POSITION_X] =
        values.len().min(u16::MAX as usize) as u16;
    s.background.background_position_x = values[0].clone();
    ensure_background_layer_count(s, values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.position_x = values[(idx + 1) % values.len()].clone();
    }
}
fn apply_background_position_y(s: &mut ComputedStyle, v: &str) {
    let Some(values) =
        parse_background_layer_values(v, |value| parse_background_position_axis(value, false))
    else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_POSITION_Y] =
        values.len().min(u16::MAX as usize) as u16;
    s.background.background_position_y = values[0].clone();
    ensure_background_layer_count(s, values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.position_y = values[(idx + 1) % values.len()].clone();
    }
}
fn apply_background_repeat(s: &mut ComputedStyle, v: &str) {
    let Some(values) = parse_background_layer_values(v, parse_background_repeat_value) else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_REPEAT] = values.len().min(u16::MAX as usize) as u16;
    crate::set_if_changed!(s.background.background_repeat, values[0]);
    ensure_background_layer_count(s, values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.repeat = values[(idx + 1) % values.len()];
    }
}

fn parse_background_layer_values<T>(v: &str, parse: impl Fn(&str) -> Option<T>) -> Option<Vec<T>> {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    let layers = if layers.is_empty() { vec![v] } else { layers };
    layers
        .into_iter()
        .map(|layer| parse(layer.trim()))
        .collect()
}

fn is_background_repeat_token(token: &str) -> bool {
    let Some(keyword) = super::syntax::keyword_token(token) else { return false; };
    ["repeat", "space", "round", "no-repeat", "repeat-x", "repeat-y"]
        .iter().any(|expected| keyword.eq_ignore_ascii_case(expected))
}

fn background_repeat_axis(keyword: &str) -> Option<BackgroundRepeatAxis> {
    match keyword {
        value if value.eq_ignore_ascii_case("repeat") => Some(BackgroundRepeatAxis::Repeat),
        value if value.eq_ignore_ascii_case("space") => Some(BackgroundRepeatAxis::Space),
        value if value.eq_ignore_ascii_case("round") => Some(BackgroundRepeatAxis::Round),
        value if value.eq_ignore_ascii_case("no-repeat") => Some(BackgroundRepeatAxis::NoRepeat),
        _ => None,
    }
}

pub(crate) fn parse_background_repeat_value(value: &str) -> Option<BackgroundRepeat> {
    let tokens = super::syntax::split_component_values(value);
    match tokens.as_slice() {
        [token] => {
            let keyword = super::syntax::keyword_token(token)?;
            if keyword.eq_ignore_ascii_case("repeat-x") { return Some(BackgroundRepeat::RepeatX); }
            if keyword.eq_ignore_ascii_case("repeat-y") { return Some(BackgroundRepeat::RepeatY); }
            Some(match background_repeat_axis(&keyword)? {
                BackgroundRepeatAxis::Repeat => BackgroundRepeat::Repeat,
                BackgroundRepeatAxis::NoRepeat => BackgroundRepeat::NoRepeat,
                BackgroundRepeatAxis::Space => BackgroundRepeat::Space,
                BackgroundRepeatAxis::Round => BackgroundRepeat::Round,
            })
        }
        [x, y] => {
            let x = super::syntax::keyword_token(x)?;
            let y = super::syntax::keyword_token(y)?;
            Some(BackgroundRepeat::TwoValue(
                background_repeat_axis(&x)?,
                background_repeat_axis(&y)?,
            ))
        }
        _ => None,
    }
}

fn apply_background_repeat_tokens(s: &mut ComputedStyle, tokens: &[&str]) {
    let value = tokens.join(" ");
    let Some(repeat) = parse_background_repeat_value(&value) else {
        return;
    };
    s.background.background_repeat = repeat;
    let repeat = s.background.background_repeat;
    for layer in &mut s.rare_mut().additional_background_layers {
        layer.repeat = repeat;
    }
}
pub(crate) fn parse_background_clip_value(v: &str) -> Option<BackgroundClip> {
    // css-backgrounds-4 `<bg-clip> = <visual-box> | [border-area || text]`.
    let words: Vec<&str> = super::syntax::split_component_values(v).into_iter().collect();
    if let [first, second] = words.as_slice() {
        let is = |word: &str, keyword: &str| super::syntax::keyword_token(word)
            .is_some_and(|token| token.eq_ignore_ascii_case(keyword));
        // A pair of other words may be one escaped keyword (`p\61 dding-box`).
        if (is(first, "border-area") && is(second, "text")) || (is(first, "text") && is(second, "border-area")) {
            return Some(BackgroundClip::BorderAreaText);
        }
    }
    let keyword = super::syntax::keyword_token(v)?;
    match keyword.as_ref() {
        value if value.eq_ignore_ascii_case("border-box") => Some(BackgroundClip::BorderBox),
        value if value.eq_ignore_ascii_case("padding-box") => Some(BackgroundClip::PaddingBox),
        value if value.eq_ignore_ascii_case("content-box") => Some(BackgroundClip::ContentBox),
        value if value.eq_ignore_ascii_case("text") => Some(BackgroundClip::Text),
        value if value.eq_ignore_ascii_case("border-area") => Some(BackgroundClip::BorderArea),
        _ => None,
    }
}

pub(crate) fn parse_background_origin_value(v: &str) -> Option<BackgroundClip> {
    parse_background_clip_value(v)
        .filter(|value| !matches!(value, BackgroundClip::Text | BackgroundClip::BorderArea | BackgroundClip::BorderAreaText))
}

pub(crate) fn parse_background_attachment_value(v: &str) -> Option<BackgroundAttachment> {
    let keyword = super::syntax::keyword_token(v)?;
    match keyword.as_ref() {
        value if value.eq_ignore_ascii_case("fixed") => Some(BackgroundAttachment::Fixed),
        value if value.eq_ignore_ascii_case("local") => Some(BackgroundAttachment::Local),
        value if value.eq_ignore_ascii_case("scroll") => Some(BackgroundAttachment::Scroll),
        _ => None,
    }
}

fn apply_background_clip(s: &mut ComputedStyle, v: &str) {
    let Some(values) = parse_background_layer_values(v, parse_background_clip_value) else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_CLIP] = values.len().min(u16::MAX as usize) as u16;
    s.background.background_clip = values[0];
    ensure_background_layer_count(s, values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.clip = values[(idx + 1) % values.len()];
    }
}
fn apply_background_origin(s: &mut ComputedStyle, v: &str) {
    let Some(values) = parse_background_layer_values(v, parse_background_origin_value) else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_ORIGIN] = values.len().min(u16::MAX as usize) as u16;
    s.background.background_origin = values[0];
    ensure_background_layer_count(s, values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.origin = values[(idx + 1) % values.len()];
    }
}
fn apply_background_attachment(s: &mut ComputedStyle, v: &str) {
    let Some(values) = parse_background_layer_values(v, parse_background_attachment_value) else {
        return;
    };
    s.rare_mut().background_list_lengths[BG_ATTACHMENT] =
        values.len().min(u16::MAX as usize) as u16;
    s.background.background_attachment = values[0];
    ensure_background_layer_count(s, values.len());
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.attachment = values[(idx + 1) % values.len()];
    }
}
fn apply_background_blend_mode(s: &mut ComputedStyle, v: &str) {
    // compositing-2 `background-blend-mode: <mix-blend-mode>#`, from the one
    // `BLEND_MODES` table; keywords are ASCII case-insensitive and stored
    // lowercase, which `background_blend_mode_to_u8` reads.
    let old = s.background.background_blend_mode.clone();
    let value = v.trim();
    if !value.is_empty() && value.split(',').all(|part| parse_mix_blend_mode(part).is_some()) {
        s.background.background_blend_mode = value.to_ascii_lowercase();
    }
    if s.background.background_blend_mode == old && s.background.background_blend_mode != v.trim() {
        return;
    }
    sync_background_blend_layers(s);
}

fn sync_background_blend_layers(s: &mut ComputedStyle) {
    let layers = crate::css::value_parse::split_top_level_commas(&s.background.background_blend_mode);
    let layer_values: Vec<String> = if layers.is_empty() {
        vec![s.background.background_blend_mode.clone()]
    } else {
        layers.iter().map(|layer| (*layer).to_string()).collect()
    };
    s.rare_mut().background_list_lengths[BG_BLEND] =
        layer_values.len().min(u16::MAX as usize) as u16;
    for (idx, layer) in s
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.blend_mode = layer_values[(idx + 1) % layer_values.len()]
            .trim()
            .to_string();
    }
}

fn copy_background_image(d: &mut ComputedStyle, s: &ComputedStyle) {
    reset_background_image_fields(d);
    ensure_background_layer_count(d, s.rare().additional_background_layers.len() + 1);
    copy_background_image_fields(d, s);
    for (dst, src) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .zip(&s.rare().additional_background_layers)
    {
        copy_background_layer_image(dst, src);
    }
    // css-color-4 §6.4: `currentcolor` computes to itself and inherits as the
    // keyword, so an inherited gradient's `currentcolor` stops take this
    // element's `color` when `finalize_current_color` runs, not the parent's
    // (WPT css-images `color-stop-currentcolor`).
    let reopen = |stops: &mut Vec<crate::types::GradientStop>| for stop in stops.iter_mut() {
        if stop.resolved_current_color {
            stop.current_color = true;
            stop.resolved_current_color = false;
        }
    };
    if d.rare().gradient_stops.iter().any(|stop| stop.resolved_current_color)
        || d.rare().additional_background_layers.iter()
            .any(|layer| layer.gradient_stops.iter().any(|stop| stop.resolved_current_color))
    {
        let rare = d.rare_mut();
        reopen(&mut rare.gradient_stops);
        for layer in rare.additional_background_layers.iter_mut() { reopen(&mut layer.gradient_stops); }
    }
}

fn background_source_for_slot(
    style: &ComputedStyle,
    additional_index: usize,
    slot: usize,
) -> Option<&BackgroundLayer> {
    let count = usize::from(style.rare().background_list_lengths[slot].max(1));
    ((additional_index + 1) % count)
        .checked_sub(1)
        .and_then(|index| style.rare().additional_background_layers.get(index))
}

fn first_background_blend_mode(style: &ComputedStyle) -> String {
    crate::css::value_parse::split_top_level_commas(&style.background.background_blend_mode)
        .first()
        .copied()
        .unwrap_or(style.background.background_blend_mode.as_str())
        .trim()
        .to_string()
}

fn copy_background_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_SIZE] = s.rare().background_list_lengths[BG_SIZE];
    d.background.background_size = s.background.background_size;
    d.background.background_size_w = s.background.background_size_w.clone();
    d.background.background_size_h = s.background.background_size_h.clone();
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        let src = background_source_for_slot(s, idx, BG_SIZE);
        if let Some(src) = src {
            layer.size = src.size;
            layer.size_w = src.size_w.clone();
            layer.size_h = src.size_h.clone();
        } else {
            layer.size = s.background.background_size;
            layer.size_w = s.background.background_size_w.clone();
            layer.size_h = s.background.background_size_h.clone();
        }
    }
}
fn copy_background_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_POSITION_X..=BG_POSITION_Y]
        .copy_from_slice(&s.rare().background_list_lengths[BG_POSITION_X..=BG_POSITION_Y]);
    d.background.background_position_x = s.background.background_position_x.clone();
    d.background.background_position_y = s.background.background_position_y.clone();
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.position_x = background_source_for_slot(s, idx, BG_POSITION_X)
            .map(|src| src.position_x.clone())
            .unwrap_or_else(|| s.background.background_position_x.clone());
        layer.position_y = background_source_for_slot(s, idx, BG_POSITION_Y)
            .map(|src| src.position_y.clone())
            .unwrap_or_else(|| s.background.background_position_y.clone());
    }
}
fn copy_background_repeat(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_REPEAT] = s.rare().background_list_lengths[BG_REPEAT];
    d.background.background_repeat = s.background.background_repeat;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.repeat = background_source_for_slot(s, idx, BG_REPEAT)
            .map(|src| src.repeat)
            .unwrap_or(s.background.background_repeat);
    }
}
fn copy_background_clip(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_CLIP] = s.rare().background_list_lengths[BG_CLIP];
    d.background.background_clip = s.background.background_clip;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.clip = background_source_for_slot(s, idx, BG_CLIP)
            .map(|src| src.clip)
            .unwrap_or(s.background.background_clip);
    }
}
fn copy_background_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_ORIGIN] = s.rare().background_list_lengths[BG_ORIGIN];
    d.background.background_origin = s.background.background_origin;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.origin = background_source_for_slot(s, idx, BG_ORIGIN)
            .map(|src| src.origin)
            .unwrap_or(s.background.background_origin);
    }
}
fn copy_background_attachment(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_ATTACHMENT] =
        s.rare().background_list_lengths[BG_ATTACHMENT];
    d.background.background_attachment = s.background.background_attachment;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.attachment = background_source_for_slot(s, idx, BG_ATTACHMENT)
            .map(|src| src.attachment)
            .unwrap_or(s.background.background_attachment);
    }
}
fn copy_background_blend_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_BLEND] = s.rare().background_list_lengths[BG_BLEND];
    d.background.background_blend_mode = s.background.background_blend_mode.clone();
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.blend_mode = background_source_for_slot(s, idx, BG_BLEND)
            .map(|src| src.blend_mode.clone())
            .unwrap_or_else(|| first_background_blend_mode(s));
    }
}

struct MaskShorthandLayer {
    image: crate::types::MaskImageSource,
    mode: String,
    repeat: String,
    position: String,
    size: String,
    origin: String,
    clip: String,
    composite: String,
}

pub(super) fn mask_shorthand_is_valid(value: &str) -> bool {
    let layers = crate::css::value_parse::split_top_level_commas(value);
    !layers.is_empty()
        && layers
            .into_iter()
            .all(|layer| parse_mask_shorthand_layer(layer).is_some())
}

pub(super) fn mask_image_is_valid(value: &str) -> bool {
    let layers = crate::css::value_parse::split_top_level_commas(value);
    !layers.is_empty()
        && layers
            .into_iter()
            .all(|layer| parse_mask_image_source(layer).is_some())
}

fn apply_mask(s: &mut ComputedStyle, v: &str) {
    let Some(mut parsed) = crate::css::value_parse::split_top_level_commas(v)
        .into_iter()
        .map(parse_mask_shorthand_layer)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if parsed.is_empty() {
        return;
    }
    if parsed.len() == 1 {
        let layer = parsed.pop().unwrap();
        let rare = s.rare_mut();
        rare.mask_image_url = layer.image.url;
        rare.mask_image_set_source = layer.image.image_set_source;
        rare.mask_gradient = layer.image.gradient;
        rare.additional_mask_images.clear();
        rare.mask_mode = layer.mode;
        rare.mask_repeat = layer.repeat;
        rare.mask_position = layer.position;
        rare.mask_size = layer.size;
        rare.mask_origin = layer.origin;
        rare.mask_clip = layer.clip;
        rare.mask_composite = layer.composite;
        return;
    }
    let layer_list = |value: fn(&MaskShorthandLayer) -> &str, initial: &str| {
        parsed
            .iter()
            .map(|layer| {
                let part = value(layer);
                if part.is_empty() { initial } else { part }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let rare = s.rare_mut();
    rare.mask_mode = layer_list(|layer| &layer.mode, "match-source");
    rare.mask_repeat = layer_list(|layer| &layer.repeat, "repeat");
    rare.mask_position = layer_list(|layer| &layer.position, "0% 0%");
    rare.mask_size = layer_list(|layer| &layer.size, "auto");
    rare.mask_origin = layer_list(|layer| &layer.origin, "border-box");
    rare.mask_clip = layer_list(|layer| &layer.clip, "border-box");
    rare.mask_composite = layer_list(|layer| &layer.composite, "add");
    let mut layers = parsed.into_iter().map(|layer| layer.image);
    let first = layers.next().unwrap();
    rare.mask_image_url = first.url;
    rare.mask_image_set_source = first.image_set_source;
    rare.mask_gradient = first.gradient;
    rare.additional_mask_images = layers.collect();
}

fn parse_mask_shorthand_layer(v: &str) -> Option<MaskShorthandLayer> {
    let layer = v.trim();
    if layer.is_empty() {
        return None;
    }
    let slash = find_top_level_char(layer, '/');
    let (before, after) = slash
        .map(|index| (&layer[..index], &layer[index + 1..]))
        .unwrap_or((layer, ""));
    if find_top_level_char(after, '/').is_some() {
        return None;
    }
    let mut before_tokens = super::syntax::split_component_tokens(before);
    let mut after_tokens = super::syntax::split_component_tokens(after);
    let before_len = before_tokens.len();
    let size = if slash.is_some() {
        let width = after_tokens.first().copied().unwrap_or("");
        if width.is_empty() {
            return None;
        }
        let pair = after_tokens
            .get(1)
            .map(|height| format!("{width} {height}"));
        let (size, consumed) = if pair
            .as_deref()
            .and_then(parse_background_size_layer)
            .is_some()
        {
            (pair.unwrap(), 2)
        } else if parse_background_size_layer(width).is_some() {
            (width.to_string(), 1)
        } else {
            return None;
        };
        after_tokens.drain(..consumed);
        Some(size)
    } else {
        None
    };
    let mut image = None;
    let mut mode = None;
    let mut composite = None;
    let mut boxes = Vec::new();
    let mut repeat = Vec::new();
    let mut position = Vec::new();
    let mut position_closed = false;
    for (index, token) in before_tokens
        .drain(..)
        .chain(after_tokens.drain(..))
        .enumerate()
    {
        let keyword = super::syntax::keyword_token(token);
        let lower = keyword.as_deref().unwrap_or(token).to_ascii_lowercase();
        let is_image = lower == "none"
            || super::syntax::url_body(token).is_some()
            || is_image_set_function(token)
            || super::syntax::name_token(token).is_some_and(|(name, _, function)| {
                function && super::apply::gradient_function_name(&name)
            });
        if is_image {
            if image.is_some() {
                return None;
            }
            image = Some(parse_mask_image_source(token)?);
        } else if matches!(lower.as_str(), "alpha" | "luminance" | "match-source") {
            if mode.replace(lower).is_some() {
                return None;
            }
        } else if matches!(lower.as_str(), "add" | "subtract" | "intersect" | "exclude") {
            if composite.replace(lower).is_some() {
                return None;
            }
        } else if matches!(
            lower.as_str(),
            "border-box"
                | "padding-box"
                | "content-box"
                | "fill-box"
                | "stroke-box"
                | "view-box"
                | "no-clip"
        ) {
            boxes.push(lower);
            if boxes.len() > 2 {
                return None;
            }
        } else if matches!(
            lower.as_str(),
            "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round"
        ) {
            repeat.push(lower);
            if repeat.len() > 2 {
                return None;
            }
        } else {
            if slash.is_some() && index >= before_len {
                return None;
            }
            if position_closed {
                return None;
            }
            position.push(token);
            if position.len() > 4 {
                return None;
            }
            continue;
        }
        if !position.is_empty() {
            position_closed = true;
        }
    }
    let position = position.join(" ");
    let repeat = repeat.join(" ");
    // `<position>`: no three-value form (Chrome 154 still accepts one in the
    // shorthand, though not in `mask-position`).
    if (!position.is_empty() && parse_object_position_pair(&position).is_none())
        || (!repeat.is_empty() && parse_background_repeat_value(&repeat).is_none())
        || (slash.is_some() && position.is_empty())
        || (boxes.len() == 2 && boxes[0] == "no-clip" && boxes[1] == "no-clip")
    {
        return None;
    }
    let (origin, clip) = match boxes.as_slice() {
        [] => ("", ""),
        [single] if single == "no-clip" => ("", "no-clip"),
        [single] => (single.as_str(), single.as_str()),
        [first, second] if first == "no-clip" => (second.as_str(), "no-clip"),
        [first, second] if second == "no-clip" => (first.as_str(), "no-clip"),
        [origin, clip] => (origin.as_str(), clip.as_str()),
        _ => return None,
    };
    Some(MaskShorthandLayer {
        image: image.unwrap_or_default(),
        mode: mode.unwrap_or_default(),
        repeat,
        position,
        size: size.unwrap_or_default(),
        origin: origin.to_string(),
        clip: clip.to_string(),
        composite: composite.unwrap_or_default(),
    })
}

fn apply_mask_image(s: &mut ComputedStyle, v: &str) {
    let Some(layers) = crate::css::value_parse::split_top_level_commas(v)
        .into_iter()
        .map(parse_mask_image_source)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let mut layers = layers.into_iter();
    let Some(first) = layers.next() else {
        return;
    };
    let rare = s.rare_mut();
    rare.mask_image_url = first.url;
    rare.mask_image_set_source = first.image_set_source;
    rare.mask_gradient = first.gradient;
    rare.additional_mask_images = layers.collect();
}

fn parse_mask_image_source(value: &str) -> Option<crate::types::MaskImageSource> {
    let value = value.trim();
    Some(match parse_background_image_layer(value)? {
        ParsedBackgroundImage::None => crate::types::MaskImageSource::default(),
        // css-paint-api-1 §5: `paint()` is an `<image>` in a mask layer too;
        // it masks with the paint worklet's image (`PaintSlot::Mask`).
        ParsedBackgroundImage::Paint(source) => crate::types::MaskImageSource {
            gradient: Some(std::sync::Arc::new(crate::types::GeneratedImage::paint(source.into()))),
            ..Default::default()
        },
        ParsedBackgroundImage::Url(url) => crate::types::MaskImageSource {
            url,
            ..Default::default()
        },
        // `filter(url(…), …)` keeps its source here; mask layers run the
        // list over the image at its painted size (WPT `filter-function-004`).
        ParsedBackgroundImage::ImageSet { url, source } => crate::types::MaskImageSource {
            url,
            image_set_source: Some(source),
            gradient: None,
        },
        // css-images-4 `cross-fade()` over images and css-images-5
        // `image(<src>, <color>)` paint only as background layers (their
        // gradient here is a placeholder), so a mask rejects them rather than
        // masking with the placeholder. Chrome 157 rejects unprefixed
        // `cross-fade()` everywhere (`CSS.supports`), so this matches it.
        ParsedBackgroundImage::Gradient(style) if style.rare().background_cross_fade.is_some()
            || is_image_fallback_source(style.rare().background_image_source.as_deref()) => return None,
        ParsedBackgroundImage::Gradient(style) => crate::types::MaskImageSource {
            gradient: Some(std::sync::Arc::new(crate::types::GradientImage::gradient_image(
                value.to_string(), background_layer_from_style(&style)))),
            ..Default::default()
        },
    })
}
fn copy_mask_image(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_image_url = s.rare().mask_image_url.clone();
    d.rare_mut().mask_image_set_source = s.rare().mask_image_set_source.clone();
    d.rare_mut().mask_gradient = s.rare().mask_gradient.clone();
    d.rare_mut().additional_mask_images = s.rare().additional_mask_images.clone();
}
fn apply_mask_mode(s: &mut ComputedStyle, v: &str) {
    // A comma-separated per-layer list (`content-box, border-box`).
    apply_comma_keyword_list(
        &mut s.rare_mut().mask_mode,
        v,
        &["alpha", "luminance", "match-source"],
    );
}
fn copy_mask_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_mode = s.rare().mask_mode.clone();
}
fn apply_mask_repeat(s: &mut ComputedStyle, v: &str) {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    if !layers.is_empty()
        && layers
            .iter()
            .all(|layer| parse_background_repeat_value(layer.trim()).is_some())
    {
        s.rare_mut().mask_repeat = v.trim().to_string();
    }
}
fn copy_mask_repeat(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_repeat = s.rare().mask_repeat.clone();
}
fn apply_mask_position(s: &mut ComputedStyle, v: &str) {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    if !layers.is_empty()
        && layers
            .iter()
            .all(|layer| parse_object_position_pair(layer.trim()).is_some())
    {
        s.rare_mut().mask_position = v.trim().to_string();
    }
}
fn copy_mask_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_position = s.rare().mask_position.clone();
}
fn apply_mask_size(s: &mut ComputedStyle, v: &str) {
    let layers = crate::css::value_parse::split_top_level_commas(v);
    if !layers.is_empty()
        && layers
            .iter()
            .all(|layer| parse_background_size_layer(layer.trim()).is_some())
    {
        s.rare_mut().mask_size = v.trim().to_string();
    }
}
fn copy_mask_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_size = s.rare().mask_size.clone();
}
fn apply_mask_clip(s: &mut ComputedStyle, v: &str) {
    // A comma-separated per-layer list (`content-box, border-box`).
    apply_comma_keyword_list(
        &mut s.rare_mut().mask_clip,
        v,
        &[
            "border-box",
            "padding-box",
            "content-box",
            "fill-box",
            "stroke-box",
            "view-box",
            "no-clip",
        ],
    );
}
fn copy_mask_clip(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_clip = s.rare().mask_clip.clone();
}
fn apply_mask_origin(s: &mut ComputedStyle, v: &str) {
    // A comma-separated per-layer list (`content-box, border-box`).
    apply_comma_keyword_list(
        &mut s.rare_mut().mask_origin,
        v,
        &[
            "border-box",
            "padding-box",
            "content-box",
            "fill-box",
            "stroke-box",
            "view-box",
        ],
    );
}
fn copy_mask_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_origin = s.rare().mask_origin.clone();
}
/// Layer `index`'s value of a `mask-*` longhand list, repeated to the
/// layer count (css-masking-1 §7). The computed style stores an unset
/// longhand, or a single shorthand layer that omits it, as an empty string;
/// `initial` (the longhand's initial value, e.g. `add` for
/// `mask-composite`) stands for it, as `getComputedStyle` reports it.
pub(crate) fn mask_list_value<'a>(values: &'a [&'a str], index: usize, initial: &'a str) -> &'a str {
    values
        .get(index % values.len().max(1))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or(initial)
}
fn apply_mask_composite(s: &mut ComputedStyle, v: &str) {
    // A comma-separated per-layer list (`content-box, border-box`).
    apply_comma_keyword_list(
        &mut s.rare_mut().mask_composite,
        v,
        &["add", "subtract", "intersect", "exclude"],
    );
}
fn copy_mask_composite(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().mask_composite = s.rare().mask_composite.clone();
}

// ── Outline ─────────────────────────────────────────────────────────────────

fn apply_outline(s: &mut ComputedStyle, v: &str) {
    if let Some(components) = super::value_parse::parse_outline_components(v) {
        apply_outline_components(s, components, v);
    }
}
pub(super) fn apply_outline_components(s: &mut ComputedStyle,
    components: (CssLength, BorderStyle, Option<Color>, bool), v: &str) {
    let (width, style, color, auto) = components;
    s.border.outline_auto = auto;
    // An omitted colour is the initial `auto`; an explicit `currentcolor`
    // is not (they differ only for `outline-style: auto`).
    let current = color.is_none().then(|| !super::syntax::split_component_values(v).iter()
        .any(|token| super::syntax::keyword_eq(token, "currentcolor")));
    set_outline_color_keyword(s, current);
    s.border.outline_width = width;
    s.border.outline_style = style;
    s.border.outline_color = color.unwrap_or(s.text.color);
}
fn apply_outline_style(s: &mut ComputedStyle, v: &str) {
    if let Some((style, auto)) = super::value_parse::parse_outline_style(v) {
        s.border.outline_style = style;
        s.border.outline_auto = auto;
    }
}
fn apply_outline_color(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_eq(v.trim(), "auto") {
        set_outline_color_keyword(s, Some(true));
    } else if super::syntax::keyword_eq(v.trim(), "currentcolor") {
        set_outline_color_keyword(s, Some(false));
    } else if let Some(c) = parse_color(v) {
        s.border.outline_color = c;
        set_outline_color_keyword(s, None);
    }
}
/// Record `outline-color` as `Some(auto)` for the `auto`/`currentcolor`
/// keywords (resolved in `finalize_current_color`), or `None` for a colour.
pub(super) fn set_outline_color_keyword(s: &mut ComputedStyle, keyword: Option<bool>) {
    let bit = crate::types::CURRENT_COLOR_OUTLINE;
    let props = s.border.box_current_color_props;
    crate::set_if_changed!(s.border.box_current_color_props,
        if keyword.is_some() { props | bit } else { props & !bit });
    crate::set_if_changed!(s.border.outline_color_auto, keyword == Some(true));
    if s.rare().current_color_props & bit != 0 { s.rare_mut().current_color_props &= !bit; }
}
fn apply_outline_width(s: &mut ComputedStyle, v: &str) {
    if let Some(w) = super::value_parse::parse_border_width(v) {
        s.border.outline_width = w;
    }
}
fn apply_outline_offset(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_eq(v.trim(), "inset") {
        s.border.outline_offset = CssLength::Zero;
        crate::set_if_changed!(s.border.outline_offset_inset, true);
    } else if let Some(w) = super::value_parse::parse_outline_offset(v) {
        s.border.outline_offset = w;
        crate::set_if_changed!(s.border.outline_offset_inset, false);
    }
}

fn copy_outline_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.outline_style = s.border.outline_style;
    d.border.outline_auto = s.border.outline_auto;
}
fn copy_outline_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.outline_color = s.border.outline_color;
    copy_box_current_color(d, s, crate::types::CURRENT_COLOR_OUTLINE);
    crate::set_if_changed!(d.border.outline_color_auto, s.border.outline_color_auto);
}
fn copy_outline_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.outline_width = s.border.outline_width.clone();
}
fn copy_outline_offset(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border.outline_offset = s.border.outline_offset.clone();
    crate::set_if_changed!(d.border.outline_offset_inset, s.border.outline_offset_inset);
}

// ── Box shadow ──────────────────────────────────────────────────────────────

fn apply_box_shadow(s: &mut ComputedStyle, v: &str) {
    super::shadow::apply_box_shadows(s, v);
}
fn copy_box_shadow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.box_shadow = s.effects.box_shadow.clone();
    // Finalized parent styles have no pending values; rollback of an unfinished
    // cascade retains its parsed values until this element's finalization.
    if d.rare.is_some() || s.rare().box_shadow_values.is_some() {
        d.rare_mut().box_shadow_values = s.rare().box_shadow_values.clone();
    }
}

// ── Pointer events ──────────────────────────────────────────────────────────

fn apply_pointer_events(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = PointerEvents::parse(v) { s.text.pointer_events = value; }
}
fn copy_pointer_events(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.pointer_events = s.text.pointer_events;
}

// ── User interaction ────────────────────────────────────────────────────────

fn apply_user_select(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("auto", UserSelect::Auto), ("none", UserSelect::None), ("text", UserSelect::Text), ("all", UserSelect::All), ("contain", UserSelect::Contain)]) { s.user_select = value; }
}
fn apply_resize(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("none", Resize::None), ("both", Resize::Both), ("horizontal", Resize::Horizontal), ("vertical", Resize::Vertical), ("block", Resize::Block), ("inline", Resize::Inline)]) { s.resize = value; }
}

fn copy_user_select(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.user_select = s.user_select;
}
fn copy_resize(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.resize = s.resize;
}

// ── Object fit/position ─────────────────────────────────────────────────────

fn apply_object_fit(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("fill", ObjectFit::Fill), ("contain", ObjectFit::Contain), ("cover", ObjectFit::Cover), ("none", ObjectFit::None), ("scale-down", ObjectFit::ScaleDown)]) { s.box_.object_fit = value; }
}
fn apply_object_position(s: &mut ComputedStyle, v: &str) {
    if let Some((x, y)) = parse_object_position_pair(v) {
        s.box_.object_position_x = x;
        s.box_.object_position_y = y;
    }
}

fn parse_object_position_tokens(parts: &[&str]) -> (CssLength, CssLength) {
    match parts {
        [] => (CssLength::Percent(50.0), CssLength::Percent(50.0)),
        [one] => match position_axis(*one) {
            Some(PositionAxis::Horizontal(x)) => (x, CssLength::Percent(50.0)),
            Some(PositionAxis::Vertical(y)) => (CssLength::Percent(50.0), y),
            Some(PositionAxis::Center) => (CssLength::Percent(50.0), CssLength::Percent(50.0)),
            None => (parse_length(one), CssLength::Percent(50.0)),
        },
        [first, second] => {
            let a = position_axis(first);
            let b = position_axis(second);
            match (a, b) {
                (Some(PositionAxis::Horizontal(x)), Some(PositionAxis::Vertical(y)))
                | (Some(PositionAxis::Vertical(y)), Some(PositionAxis::Horizontal(x))) => (x, y),
                (Some(PositionAxis::Horizontal(x)), Some(PositionAxis::Center)) => {
                    (x, CssLength::Percent(50.0))
                }
                (Some(PositionAxis::Center), Some(PositionAxis::Horizontal(x))) => {
                    (x, CssLength::Percent(50.0))
                }
                (Some(PositionAxis::Vertical(y)), Some(PositionAxis::Center)) => {
                    (CssLength::Percent(50.0), y)
                }
                (Some(PositionAxis::Center), Some(PositionAxis::Vertical(y))) => {
                    (CssLength::Percent(50.0), y)
                }
                (Some(PositionAxis::Horizontal(x)), None) => (x, parse_length(second)),
                (Some(PositionAxis::Vertical(y)), None) => (parse_length(second), y),
                (None, Some(PositionAxis::Horizontal(x))) => (x, parse_length(first)),
                (None, Some(PositionAxis::Vertical(y))) => (parse_length(first), y),
                _ => (parse_length(first), parse_length(second)),
            }
        }
        [a, b, c] | [a, b, c, ..] => {
            if let Some((x, consumed)) = edge_position_component(parts, true) {
                if let Some((y, _)) = edge_position_component(&parts[consumed..], false) {
                    return (x, y);
                }
            }
            if let Some((y, consumed)) = edge_position_component(parts, false) {
                if let Some((x, _)) = edge_position_component(&parts[consumed..], true) {
                    return (x, y);
                }
            }
            parse_object_position_tokens(&[*a, *b, *c][..2])
        }
    }
}

#[derive(Clone)]
enum PositionAxis {
    Horizontal(CssLength),
    Vertical(CssLength),
    Center,
}

fn position_axis(token: &str) -> Option<PositionAxis> {
    match token.to_ascii_lowercase().as_str() {
        "left" => Some(PositionAxis::Horizontal(CssLength::Percent(0.0))),
        "right" => Some(PositionAxis::Horizontal(CssLength::Percent(100.0))),
        "top" => Some(PositionAxis::Vertical(CssLength::Percent(0.0))),
        "bottom" => Some(PositionAxis::Vertical(CssLength::Percent(100.0))),
        "center" => Some(PositionAxis::Center),
        _ => None,
    }
}

fn edge_position_component(parts: &[&str], horizontal: bool) -> Option<(CssLength, usize)> {
    let edge = parts.first()?.to_ascii_lowercase();
    let is_start = if horizontal {
        edge == "left"
    } else {
        edge == "top"
    };
    let is_end = if horizontal {
        edge == "right"
    } else {
        edge == "bottom"
    };
    if !is_start && !is_end {
        return None;
    }

    let offset = parts.get(1).copied();
    let value = match (is_start, offset) {
        (_, None) => {
            if is_start {
                CssLength::Percent(0.0)
            } else {
                CssLength::Percent(100.0)
            }
        }
        (true, Some(offset)) => parse_length(offset),
        (false, Some(offset)) => parse_length(&format!("calc(100% - {offset})")),
    };
    Some((value, if offset.is_some() { 2 } else { 1 }))
}
pub(crate) fn parse_aspect_ratio(v: &str) -> Option<(bool, Option<(f32, f32)>)> {
    let mut tokens = super::syntax::split_component_tokens(v);
    if tokens.is_empty() {
        return None;
    }
    let has_auto = if tokens
        .first()
        .is_some_and(|t| super::syntax::keyword_eq(t, "auto"))
    {
        tokens.remove(0);
        true
    } else if tokens
        .last()
        .is_some_and(|t| super::syntax::keyword_eq(t, "auto"))
    {
        tokens.pop();
        true
    } else {
        false
    };
    if tokens.is_empty() {
        return has_auto.then_some((true, None));
    }
    let number = |value: &str| {
        if super::calc::is_math_function(value) {
            return super::parse_nonnegative_number(value);
        }
        let (number, unit, end) = super::syntax::numeric_token(value)?;
        (unit.is_empty() && end == value.len() && number.is_finite() && number >= 0.0)
            .then_some(number)
    };
    let pair = match tokens.as_slice() {
        [numerator] => (number(numerator)?, 1.0),
        [numerator, "/", denominator] => (number(numerator)?, number(denominator)?),
        _ => return None,
    };
    Some((has_auto, Some(pair)))
}

fn apply_aspect_ratio(s: &mut ComputedStyle, v: &str) {
    let Some((has_auto, components)) = parse_aspect_ratio(v) else { return; };
    set_aspect_ratio(s, has_auto, components);
}

pub(crate) fn set_aspect_ratio(
    s: &mut ComputedStyle,
    has_auto: bool,
    components: Option<(f32, f32)>,
) {
    // A zero component is a valid but degenerate ratio, with auto sizing.
    s.box_.aspect_ratio = components.and_then(|(w, h)| (w > 0.0 && h > 0.0).then_some(w / h));
    s.box_.aspect_ratio_auto = has_auto;
    if let Some(components) = components {
        s.rare_mut().aspect_ratio_components = Some(components);
    } else if let Some(rare) = s.rare.as_mut() {
        rare.aspect_ratio_components = None;
    }
}

fn copy_object_fit(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.object_fit = s.box_.object_fit;
}
/// css-images-5 `object-view-box: none | <basic-shape-rect>`: `Some(None)`
/// for `none`, `None` for an invalid value. `rect()` and `xywh()` become
/// their `inset()` (`shape::rect_shape_as_inset`); a `round` radius is
/// accepted and has no effect on the view box.
pub(crate) fn parse_object_view_box(v: &str) -> Option<Option<crate::types::ObjectViewBox>> {
    let v = v.trim();
    if super::syntax::keyword_eq(v, "none") { return Some(None); }
    if !super::shape::valid_basic_shape(v) { return None; }
    let name = v.split_once('(')?.0.trim().to_ascii_lowercase();
    if !matches!(name.as_str(), "inset" | "rect" | "xywh") { return None; }
    let inset = if name == "inset" { v.to_string() } else { super::shape::rect_shape_as_inset(v)? };
    let inner = inset.trim().split_once('(')?.1.strip_suffix(')')?;
    let tokens = super::value_parse::split_css_values(inner);
    let edges: Vec<CssLength> = tokens.iter()
        .take_while(|token| !token.eq_ignore_ascii_case("round"))
        .map(|token| super::value_parse::parse_length_checked(token.trim()).or_else(||
            (token.trim() == "0").then_some(CssLength::Px(0.0))))
        .collect::<Option<_>>()?;
    let insets = match edges.as_slice() {
        [a] => [a.clone(), a.clone(), a.clone(), a.clone()],
        [a, b] => [a.clone(), b.clone(), a.clone(), b.clone()],
        [a, b, c] => [a.clone(), b.clone(), c.clone(), b.clone()],
        [a, b, c, d] => [a.clone(), b.clone(), c.clone(), d.clone()],
        _ => return None,
    };
    Some(Some(crate::types::ObjectViewBox { text: v.into(), insets }))
}

fn apply_object_view_box(s: &mut ComputedStyle, v: &str) {
    let Some(value) = parse_object_view_box(v) else { return };
    let value = value.map(Box::new);
    if s.rare().object_view_box != value { s.rare_mut().object_view_box = value; }
}

fn copy_object_view_box(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().object_view_box != s.rare().object_view_box {
        d.rare_mut().object_view_box = s.rare().object_view_box.clone();
    }
}

/// css-link-params-1 §2 `link-parameters: none | <param()>#`, where
/// `param(<dashed-ident>, <declaration-value>?)` needs its comma (csswg
/// issue 13767). `Some(None)` is `none`.
pub(crate) fn parse_link_parameters(v: &str) -> Option<Option<crate::types::LinkParameters>> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("none") { return Some(None); }
    let mut params = Vec::new();
    for item in super::value_parse::split_top_level_commas(v) {
        let item = item.trim();
        let head = item.get(..6)?;
        if !head.eq_ignore_ascii_case("param(") || !item.ends_with(')') { return None; }
        let inner = &item[6..item.len() - 1];
        // The `)` that closes `param(` must be the last character.
        if super::syntax::top_level_delimiters(inner, b')').next().is_some() { return None; }
        let (name, value) = super::apply::split_top_level_comma(inner)?;
        let name = name.trim();
        if !name.starts_with("--")
            || !name[2..].chars().all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_' || !ch.is_ascii()) {
            return None;
        }
        params.push((name.to_owned(), value.trim().to_owned()));
    }
    Some(Some(crate::types::LinkParameters { params }))
}

fn apply_link_parameters(s: &mut ComputedStyle, v: &str) {
    let Some(value) = parse_link_parameters(v) else { return };
    let value = value.map(std::sync::Arc::new);
    if s.rare().link_parameters != value { s.rare_mut().link_parameters = value; }
}

fn copy_link_parameters(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().link_parameters != s.rare().link_parameters {
        d.rare_mut().link_parameters = s.rare().link_parameters.clone();
    }
}

fn copy_object_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.object_position_x = s.box_.object_position_x.clone();
    d.box_.object_position_y = s.box_.object_position_y.clone();
}
fn copy_aspect_ratio(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.aspect_ratio = s.box_.aspect_ratio;
    d.box_.aspect_ratio_auto = s.box_.aspect_ratio_auto;
    if let Some(components) = s.rare().aspect_ratio_components {
        d.rare_mut().aspect_ratio_components = Some(components);
    } else if let Some(rare) = d.rare.as_mut() {
        rare.aspect_ratio_components = None;
    }
}

// ── Transform / filter ──────────────────────────────────────────────────────

fn apply_transform(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_css_transform_checked(v) {
        let none = v.trim().eq_ignore_ascii_case("none");
        s.effects.transform = if none { String::new() } else { v.to_string() };
        s.effects.css_transform = transform;
        s.effects.transform_none = none;
    }
}
fn apply_individual_translate(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_individual_translate(v) {
        s.effects.css_translate = transform;
    }
}
fn apply_individual_rotate(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_individual_rotate(v) {
        s.effects.css_rotate = transform;
    }
}
fn apply_individual_scale(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_individual_scale(v) {
        s.effects.css_scale = transform;
    }
}
fn apply_transform_box(s: &mut ComputedStyle, v: &str) {
    // One keyword (css-transforms-1 §transform-box), matched ASCII
    // case-insensitively and stored lowercase.
    let value = v.trim().to_ascii_lowercase();
    if matches!(value.as_str(), "content-box" | "border-box" | "fill-box" | "stroke-box" | "view-box") {
        s.effects.transform_box = value;
    }
}
fn apply_transform_origin(s: &mut ComputedStyle, v: &str) {
    if let Some(origin) = super::transform_parse::parse_transform_origin_checked(v) {
        s.rare_mut().transform_origin = Some(std::sync::Arc::new(origin));
    }
}
fn apply_transform_style_3d(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.transform_style_3d, v, &["flat", "preserve-3d"]);
}
fn apply_perspective(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value == "none" || parse_length_checked(value).is_some() {
        s.effects.perspective = value.to_string();
    }
}
fn apply_perspective_origin(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if let Some((x, y)) = parse_object_position_pair(value) {
        s.rare_mut().perspective_origin = Some(std::sync::Arc::new([x, y]));
    }
}
fn apply_backface_visibility(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.effects.backface_visibility, v, &["visible", "hidden"]);
}
fn apply_filter(s: &mut ComputedStyle, v: &str) {
    let Some(filters) = super::parse_css_filter_checked(v, s.text.color) else {
        return;
    };
    s.rare_mut().filter = v.to_string();
    s.effects.css_filter = filters;
}
fn apply_backdrop_filter(s: &mut ComputedStyle, v: &str) {
    if super::parse_css_filter_checked(v, s.text.color).is_none() {
        return;
    }
    s.rare_mut().backdrop_filter = v.to_string();
}

fn copy_transform(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.transform = s.effects.transform.clone();
    d.effects.css_transform = s.effects.css_transform.clone();
    d.effects.transform_none = s.effects.transform_none;
    // css-transforms-1 §transform-property: the computed value has absolute
    // lengths, so an inherited `1em` keeps the source element's font size
    // (WPT `transform-inherit-001`). The copy's `em` lengths become pixels
    // when that font size is already absolute.
    if let crate::types::CssLength::Px(font_px) = s.font.font_size {
        use crate::types::{CssLength, TransformOp};
        let absolute = |length: &mut CssLength| if let CssLength::Em(value) = *length {
            *length = CssLength::Px(value * font_px);
        };
        for op in &mut d.effects.css_transform.ops {
            match op {
                TransformOp::Translate(x, y) => { absolute(x); absolute(y); }
                TransformOp::TranslateX(length) | TransformOp::TranslateY(length)
                | TransformOp::TranslateZ(length) | TransformOp::Perspective(length) => absolute(length),
                _ => {}
            }
        }
    }
}
fn copy_individual_translate(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.css_translate = s.effects.css_translate.clone();
}
fn copy_individual_rotate(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.css_rotate = s.effects.css_rotate.clone();
}
fn copy_individual_scale(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.css_scale = s.effects.css_scale.clone();
}
fn copy_transform_box(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.transform_box = s.effects.transform_box.clone();
}
fn copy_transform_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    let mut origin = s.rare().transform_origin.clone();
    // As `copy_transform`: inherited `em` offsets keep the source's font
    // size (WPT `transform-inherit-origin-001`).
    if let (Some(value), crate::types::CssLength::Px(font_px)) = (origin.as_mut(), &s.font.font_size) {
        use crate::types::CssLength;
        if [&value.x, &value.y, &value.z].iter().any(|length| matches!(length, CssLength::Em(_))) {
            let value = std::sync::Arc::make_mut(value);
            for length in [&mut value.x, &mut value.y, &mut value.z] {
                if let CssLength::Em(em) = *length { *length = CssLength::Px(em * *font_px); }
            }
        }
    }
    d.rare_mut().transform_origin = origin;
}
fn copy_transform_style_3d(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.transform_style_3d = s.transform_style_3d.clone();
}
fn copy_perspective(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.perspective = s.effects.perspective.clone();
}
fn copy_perspective_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().perspective_origin = s.rare().perspective_origin.clone();
}
fn copy_backface_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.backface_visibility = s.effects.backface_visibility.clone();
}
fn copy_filter(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().filter = s.rare().filter.clone();
    d.effects.css_filter = s.effects.css_filter.clone();
}
fn copy_backdrop_filter(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().backdrop_filter = s.rare().backdrop_filter.clone();
}

// ── Transition / animation ──────────────────────────────────────────────────

fn apply_transition(s: &mut ComputedStyle, v: &str) {
    let Some(transitions) = super::animation::parse_transition_checked(v) else { return; };
    let longhands = TransitionLonghands::from_transitions(&transitions);
    let rare = s.rare_mut();
    rare.transitions = longhands.transitions();
    rare.transition_longhands = Some(Box::new(longhands));
}

fn set_transition_longhand(s: &mut ComputedStyle, field: TransitionLonghand, values: &[ParsedTransition]) {
    let rare = s.rare_mut();
    let longhands = rare.transition_longhands.get_or_insert_with(|| {
        Box::new(TransitionLonghands::from_transitions(&rare.transitions))
    });
    longhands.set(field, values);
    rare.transitions = longhands.transitions();
}

fn transition_list_values(v: &str) -> Vec<&str> {
    super::split_top_level_commas(v)
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

macro_rules! transition_longhand {
    ($apply:ident, $copy:ident, $field:ident, $member:ident, $parse:expr) => {
        fn $apply(s: &mut ComputedStyle, v: &str) {
            let values = transition_list_values(v);
            if values.is_empty() { return; }
            let values = values.into_iter().map(|value| ParsedTransition {
                $member: ($parse)(value), ..Default::default()
            }).collect::<Vec<_>>();
            set_transition_longhand(s, TransitionLonghand::$field, &values);
        }
        fn $copy(d: &mut ComputedStyle, s: &ComputedStyle) {
            copy_transition_longhand(d, s, TransitionLonghand::$field);
        }
    };
}
fn apply_transition_property(s: &mut ComputedStyle, v: &str) {
    let Some(properties) = super::animation::parse_transition_property_list(v) else { return; };
    let values = properties.into_iter().map(|property| ParsedTransition {
        property, ..Default::default()
    }).collect::<Vec<_>>();
    set_transition_longhand(s, TransitionLonghand::Property, &values);
}
fn copy_transition_property(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_transition_longhand(d, s, TransitionLonghand::Property);
}
macro_rules! time_longhand {
    ($apply:ident, $copy:ident, $parsed:ident, $set:ident, $copy_values:ident, $field:path, $member:ident, $nonnegative:expr) => {
        fn $apply(s: &mut ComputedStyle, v: &str) {
            let Some(times) = super::animation::parse_time_list(v, $nonnegative) else { return; };
            let values = times.into_iter().map(|time| $parsed {
                $member: time, ..Default::default()
            }).collect::<Vec<_>>();
            $set(s, $field, &values);
        }
        fn $copy(d: &mut ComputedStyle, s: &ComputedStyle) {
            $copy_values(d, s, $field);
        }
    };
}
time_longhand!(apply_transition_duration, copy_transition_duration, ParsedTransition,
    set_transition_longhand, copy_transition_longhand, TransitionLonghand::Duration, duration_ms, true);
time_longhand!(apply_transition_delay, copy_transition_delay, ParsedTransition,
    set_transition_longhand, copy_transition_longhand, TransitionLonghand::Delay, delay_ms, false);
macro_rules! easing_longhand {
    ($apply:ident, $copy:ident, $parsed:ident, $set:ident, $copy_values:ident, $field:path) => {
        fn $apply(s: &mut ComputedStyle, v: &str) {
            let Some(easings) = super::animation::parse_easing_list(v) else { return; };
            let values = easings.into_iter().map(|timing_fn| $parsed {
                timing_fn, ..Default::default()
            }).collect::<Vec<_>>();
            $set(s, $field, &values);
        }
        fn $copy(d: &mut ComputedStyle, s: &ComputedStyle) {
            $copy_values(d, s, $field);
        }
    };
}
easing_longhand!(apply_transition_timing_function, copy_transition_timing_function, ParsedTransition,
    set_transition_longhand, copy_transition_longhand, TransitionLonghand::TimingFunction);
transition_longhand!(apply_transition_behavior, copy_transition_behavior, Behavior, allow_discrete,
    |value: &str| value == "allow-discrete");

fn copy_transition_longhand(d: &mut ComputedStyle, s: &ComputedStyle, field: TransitionLonghand) {
    let fallback;
    let longhands = if let Some(longhands) = &s.rare().transition_longhands {
        longhands
    } else {
        fallback = TransitionLonghands::from_transitions(&s.rare().transitions);
        &fallback
    };
    set_transition_longhand(d, field, longhands.values(field));
}

fn apply_animation(s: &mut ComputedStyle, v: &str) {
    let Some(animations) = super::animation::parse_animation_checked(v) else { return; };
    let mut longhands = AnimationLonghands::from_animations(&animations);
    longhands.set(AnimationLonghand::Composition, &[ParsedAnimation::default()]);
    // `animation` resets `animation-timeline` (scroll-animations-1 §4.1).
    if s.animation_timeline != "auto" { s.animation_timeline = "auto".to_owned(); }
    // ... and `animation-range` (css-animations-2 §animation shorthand).
    if s.rare().animation_range.is_some() { s.rare_mut().animation_range = None; }
    let rare = s.rare_mut();
    rare.animations = animations;
    rare.animation_longhands = Some(Box::new(longhands));
    rare.tree_scopes[super::tree_scope::ANIMATION_NAME] = 0;
}
fn set_animation_longhand(s: &mut ComputedStyle, field: AnimationLonghand, values: &[ParsedAnimation]) {
    let rare = s.rare_mut();
    let longhands = rare.animation_longhands.get_or_insert_with(|| {
        Box::new(AnimationLonghands::from_animations(&rare.animations))
    });
    longhands.set(field, values);
    rare.animations = longhands.animations();
}

fn parse_animation_iteration_count(value: &str) -> f32 {
    if value.trim() == "infinite" {
        f32::INFINITY
    } else {
        value.trim().parse().unwrap_or(1.0)
    }
}

fn parse_animation_direction(value: &str) -> AnimDirection {
    match value.trim() {
        "reverse" => AnimDirection::Reverse,
        "alternate" => AnimDirection::Alternate,
        "alternate-reverse" => AnimDirection::AlternateReverse,
        _ => AnimDirection::Normal,
    }
}

fn parse_animation_fill_mode(value: &str) -> FillMode {
    match value.trim() {
        "forwards" => FillMode::Forwards,
        "backwards" => FillMode::Backwards,
        "both" => FillMode::Both,
        _ => FillMode::None,
    }
}

fn parse_animation_composition(value: &str) -> AnimationComposition {
    match value.trim() {
        "add" => AnimationComposition::Add,
        "accumulate" => AnimationComposition::Accumulate,
        _ => AnimationComposition::Replace,
    }
}

fn apply_animation_name(s: &mut ComputedStyle, v: &str) {
    let values = transition_list_values(v);
    let Some(names) = values
        .iter()
        .map(|value| {
            if value.eq_ignore_ascii_case("none") {
                Some(String::new())
            } else {
                super::keyframes::keyframes_name(value)
            }
        })
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if names.is_empty() { return; }
    let values = names.into_iter().map(|name| ParsedAnimation { name, ..Default::default() }).collect::<Vec<_>>();
    set_animation_longhand(s, AnimationLonghand::Name, &values);
    super::tree_scope::clear_slot(s, super::tree_scope::ANIMATION_NAME);
}

macro_rules! animation_longhand {
    ($apply:ident, $copy:ident, $field:ident, $member:ident, $parse:expr) => {
        fn $apply(s: &mut ComputedStyle, v: &str) {
            let values = transition_list_values(v);
            if values.is_empty() { return; }
            let values = values.into_iter().map(|value| ParsedAnimation {
                $member: ($parse)(value), ..Default::default()
            }).collect::<Vec<_>>();
            set_animation_longhand(s, AnimationLonghand::$field, &values);
        }
        fn $copy(d: &mut ComputedStyle, s: &ComputedStyle) {
            copy_animation_longhand(d, s, AnimationLonghand::$field);
        }
    };
}
time_longhand!(apply_animation_duration, copy_animation_duration, ParsedAnimation,
    set_animation_longhand, copy_animation_longhand, AnimationLonghand::Duration, duration_ms, true);
time_longhand!(apply_animation_delay, copy_animation_delay, ParsedAnimation,
    set_animation_longhand, copy_animation_longhand, AnimationLonghand::Delay, delay_ms, false);
easing_longhand!(apply_animation_timing_function, copy_animation_timing_function, ParsedAnimation,
    set_animation_longhand, copy_animation_longhand, AnimationLonghand::TimingFunction);
animation_longhand!(apply_animation_iteration_count, copy_animation_iteration_count, IterationCount, iteration_count, parse_animation_iteration_count);
animation_longhand!(apply_animation_direction, copy_animation_direction, Direction, direction, parse_animation_direction);
animation_longhand!(apply_animation_fill_mode, copy_animation_fill_mode, FillMode, fill_mode, parse_animation_fill_mode);
animation_longhand!(apply_animation_play_state, copy_animation_play_state, PlayState, play_state_paused,
    |value: &str| value == "paused");
animation_longhand!(apply_animation_composition, copy_animation_composition, Composition, composition, parse_animation_composition);

fn copy_animation_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_animation_longhand(d, s, AnimationLonghand::Name);
    super::tree_scope::copy_slot(d, s, super::tree_scope::ANIMATION_NAME);
}

fn copy_animation_longhand(d: &mut ComputedStyle, s: &ComputedStyle, field: AnimationLonghand) {
    let fallback;
    let longhands = if let Some(longhands) = &s.rare().animation_longhands {
        longhands
    } else {
        fallback = AnimationLonghands::from_animations(&s.rare().animations);
        &fallback
    };
    set_animation_longhand(d, field, longhands.values(field));
}
fn apply_will_change(s: &mut ComputedStyle, v: &str) {
    let mut filter_containing_block = false;
    let Some((transform, stacking)) = for_each_will_change_name(v, |name| {
        filter_containing_block |= name.eq_ignore_ascii_case("filter")
            || name.eq_ignore_ascii_case("backdrop-filter");
    }) else {
        return;
    };
    s.effects.will_change = v.to_string();
    s.effects.will_change_transform = transform;
    if stacking || s.rare().will_change_stacking {
        s.rare_mut().will_change_stacking = stacking;
    }
    if filter_containing_block || s.rare().will_change_filter_containing_block {
        s.rare_mut().will_change_filter_containing_block = filter_containing_block;
    }
}

pub(super) fn parse_will_change_hints(value: &str) -> Option<(bool, bool)> {
    for_each_will_change_name(value, |_| {})
}

pub(crate) fn for_each_will_change_name(
    value: &str,
    mut visit: impl FnMut(&str),
) -> Option<(bool, bool)> {
    let normalized = super::syntax::normalize_input(value);
    let mut source = normalized.trim();
    if source.eq_ignore_ascii_case("auto") {
        visit("auto");
        return Some((false, false));
    }
    let mut transform = false;
    let mut stacking = false;
    let mut first = true;
    loop {
        let (name, consumed, function) = super::syntax::name_token(source)?;
        if first
            && !function
            && name.eq_ignore_ascii_case("auto")
            && source[consumed..].trim().is_empty()
        {
            visit("auto");
            return Some((false, false));
        }
        if function
            || [
                "auto",
                "none",
                "all",
                "will-change",
                "initial",
                "inherit",
                "unset",
                "revert",
                "revert-layer",
                "default",
            ]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            return None;
        }
        // css-transforms-2: `perspective` and `transform-style` also
        // establish stacking contexts and containing blocks.
        transform |= ["transform", "translate", "rotate", "scale", "perspective", "transform-style"]
            .iter()
            .any(|property| name.eq_ignore_ascii_case(property));
        // css-masking-1: `mask`, `mask-image` and `mask-border` create
        // stacking contexts too (WPT `backdrop-filter-backdrop-root-mask`).
        // css-contain-2: `contain: paint` and `content-visibility: hidden`
        // (paint containment) create stacking contexts (WPT
        // `contain-paint-stacking-context-001b`).
        stacking |= ["opacity", "isolation", "mix-blend-mode", "z-index", "clip-path",
            "filter", "backdrop-filter", "mask", "mask-image", "mask-border", "-webkit-mask",
            "-webkit-mask-image", "-webkit-mask-box-image", "contain", "content-visibility",
            "view-transition-name"]
            .iter()
            .any(|property| name.eq_ignore_ascii_case(property));
        visit(&name);
        source = source[consumed..].trim_start();
        if source.is_empty() {
            return Some((transform, stacking));
        }
        source = source.strip_prefix(',')?.trim_start();
        first = false;
    }
}

fn copy_transition(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().transitions = s.rare().transitions.clone();
    d.rare_mut().transition_longhands = s.rare().transition_longhands.clone();
}
fn copy_animation(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().animations = s.rare().animations.clone();
    d.rare_mut().animation_longhands = s.rare().animation_longhands.clone();
    super::tree_scope::copy_slot(d, s, super::tree_scope::ANIMATION_NAME);
}
fn copy_will_change(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.will_change = s.effects.will_change.clone();
    d.effects.will_change_transform = s.effects.will_change_transform;
    if s.rare().will_change_stacking || d.rare().will_change_stacking {
        d.rare_mut().will_change_stacking = s.rare().will_change_stacking;
    }
    if s.rare().will_change_filter_containing_block || d.rare().will_change_filter_containing_block {
        d.rare_mut().will_change_filter_containing_block = s.rare().will_change_filter_containing_block;
    }
}

// ── Unicode-bidi & writing ──────────────────────────────────────────────────

fn apply_unicode_bidi(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = keyword(v, &[("normal", UnicodeBidi::Normal), ("embed", UnicodeBidi::Embed), ("bidi-override", UnicodeBidi::Override), ("isolate", UnicodeBidi::Isolate), ("isolate-override", UnicodeBidi::IsolateOverride), ("plaintext", UnicodeBidi::Plaintext)]) { s.box_.unicode_bidi = value; }
}
pub(crate) fn parse_writing_mode(value: &str) -> Option<WritingMode> {
    keyword(value, &[("horizontal-tb", WritingMode::HorizontalTB), ("vertical-rl", WritingMode::VerticalRL), ("vertical-lr", WritingMode::VerticalLR), ("sideways-rl", WritingMode::SidewaysRL), ("sideways-lr", WritingMode::SidewaysLR), ("lr", WritingMode::HorizontalTB), ("lr-tb", WritingMode::HorizontalTB), ("rl", WritingMode::HorizontalTB), ("rl-tb", WritingMode::HorizontalTB), ("tb", WritingMode::VerticalRL), ("tb-rl", WritingMode::VerticalRL)])
}
fn apply_writing_mode(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_writing_mode(v) { s.text.writing_mode = value; }
}
fn apply_text_orientation(s: &mut ComputedStyle, v: &str) {
    s.text.text_orientation = match v {
        "mixed" => TextOrientation::Mixed,
        "upright" => TextOrientation::Upright,
        "sideways" => TextOrientation::Sideways,
        _ => return,
    };
}
fn apply_text_combine_upright(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value == "none" || value == "all" || value == "digits" {
        s.text.text_combine_upright = value.to_string();
        return;
    }
    if let Some(rest) = value.strip_prefix("digits ") {
        if rest.parse::<u8>().is_ok_and(|n| (2..=4).contains(&n)) {
            s.text.text_combine_upright = value.to_string();
        }
    }
}

fn copy_unicode_bidi(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.unicode_bidi = s.box_.unicode_bidi;
}
fn copy_writing_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.writing_mode = s.text.writing_mode;
}
fn copy_text_orientation(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_orientation = s.text.text_orientation;
}
fn copy_text_combine_upright(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.text_combine_upright.clone_from(&s.text.text_combine_upright);
}

// ── Hyphens / tab-size / text extras ────────────────────────────────────────

fn apply_tab_size(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_tab_size(v) {
        if s.text.tab_size != value {
            s.text.tab_size = value;
        }
    }
}

/// `em` in `top`/`right`/`bottom`/`left` computes to an absolute length
/// (CSS 2.1 §9.3.2: "computed value: for length the absolute value"), so
/// `inherit` hands children the parent's pixels, not its `em` (WPT CSS2
/// `inherit-static-offset-003`). Percentages, anchors and other units stay.
pub(crate) fn finalize_inset_em(s: &mut ComputedStyle, font_px: f32) {
    fn has_em(length: &CssLength) -> bool {
        match length {
            CssLength::Em(_) => true,
            CssLength::Calc(terms) => terms[2] != 0.0,
            _ => false,
        }
    }
    let b = &s.box_;
    if !(has_em(&b.top) || has_em(&b.right) || has_em(&b.bottom) || has_em(&b.left)) { return; }
    let box_ = &mut *s.box_;
    for length in [&mut box_.top, &mut box_.right, &mut box_.bottom, &mut box_.left] {
        match length {
            CssLength::Em(value) => *length = CssLength::Px(*value * font_px),
            CssLength::Calc(terms) if terms[2] != 0.0 => {
                terms[1] += terms[2] * font_px;
                terms[2] = 0.0;
            }
            _ => {}
        }
    }
}
pub(crate) fn finalize_tab_size(s: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    if let TabSize::Length(length) = &s.text.tab_size {
        let computed = TabSize::Length(CssLength::Px(resolve(length).max(0.0)));
        if s.text.tab_size != computed {
            s.text.tab_size = computed;
        }
    }
}
fn apply_hyphens(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_hyphens(v) {
        s.text.hyphens = value;
    }
}
fn apply_widows(s: &mut ComputedStyle, v: &str) {
    if let Some(n) = super::calc::parse_positive_integer(v) {
        s.text.widows = n;
    }
}
fn apply_orphans(s: &mut ComputedStyle, v: &str) {
    if let Some(n) = super::calc::parse_positive_integer(v) {
        s.text.orphans = n;
    }
}

fn copy_tab_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.text.tab_size != s.text.tab_size {
        d.text.tab_size = s.text.tab_size.clone();
    }
}
fn copy_hyphens(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.hyphens = s.text.hyphens;
}
fn copy_widows(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.widows = s.text.widows;
}
fn copy_orphans(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.orphans = s.text.orphans;
}

// ── Scrollbar & caret ───────────────────────────────────────────────────────

fn apply_scrollbar_color(s: &mut ComputedStyle, v: &str) {
    if v == "auto" {
        s.scrollbar_thumb_color = None;
        s.scrollbar_track_color = None;
        return;
    }
    if let Some(idx) = super::find_split_space(v) {
        let thumb = v[..idx].trim();
        let track = v[idx + 1..].trim();
        // `currentColor` resolves once the cascade is final (`note_current_color`).
        let color = |token: &str| if super::syntax::keyword_eq(token, "currentcolor") {
            Some(Color::BLACK)
        } else {
            parse_color(token)
        };
        if let (Some(thumb), Some(track)) = (color(thumb), color(track)) {
            s.scrollbar_thumb_color = Some(thumb);
            s.scrollbar_track_color = Some(track);
        }
    }
}
fn apply_scrollbar_width(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_scrollbar_width(v) {
        s.scrollbar_width.clear();
        s.scrollbar_width.push_str(value);
    }
}
fn apply_scrollbar_gutter(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_scrollbar_gutter(v) {
        s.scrollbar_gutter.clear();
        s.scrollbar_gutter.push_str(value);
    }
}

fn copy_scrollbar_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scrollbar_thumb_color = s.scrollbar_thumb_color;
    d.scrollbar_track_color = s.scrollbar_track_color;
    // `currentColor` components inherit as the keyword (resolved again by
    // `finalize_current_color` against the inheriting element's `color`).
    const BOTH: u16 = crate::types::CURRENT_COLOR_SCROLLBAR_THUMB | crate::types::CURRENT_COLOR_SCROLLBAR_TRACK;
    let bits = s.rare().current_color_props & BOTH;
    if d.rare().current_color_props & BOTH != bits {
        let rare = d.rare_mut();
        rare.current_color_props = (rare.current_color_props & !BOTH) | bits;
    }
}
fn copy_scrollbar_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scrollbar_width = s.scrollbar_width.clone();
}
fn copy_scrollbar_gutter(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scrollbar_gutter = s.scrollbar_gutter.clone();
}

// ── Quotes ──────────────────────────────────────────────────────────────────

fn apply_quotes(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::value_parse::parse_quotes(v) else { return; };
    s.rare_mut().quotes = value;
}

fn copy_quotes(d: &mut ComputedStyle, s: &ComputedStyle) {
    if !d.rare().quotes.is_auto() || !s.rare().quotes.is_auto() {
        d.rare_mut().quotes = s.rare().quotes.clone();
    }
}

#[cfg(test)]
mod cold_inheritance_tests {
    use super::*;
    use crate::types::{CssLength, RareStyle};

    #[test]
    fn default_inheritance_keeps_rare_storage_unallocated() {
        let parent = ComputedStyle::default();
        let mut allocations = 0;
        for _ in 0..5111 {
            let mut child = ComputedStyle::default();
            child.inherit_from(&parent);
            allocations += usize::from(child.rare.is_some());
            assert_eq!(child.rare(), parent.rare());
        }
        assert_eq!(allocations, 0, "previous unconditional callbacks allocated once per child");
        // An unrelated authored rare property on the parent does not inherit.
        let mut parent = parent;
        parent.rare_mut().content = "not inherited".into();
        let mut child = ComputedStyle::default();
        child.inherit_from(&parent);
        assert!(child.rare.is_none());
    }

    #[test]
    fn authored_rare_values_copy_and_default_parent_clears_stale_values() {
        let mut parent = ComputedStyle::default();
        parent.rare_mut().svg_stroke_width = Some(CssLength::Px(3.0));
        parent.rare_mut().font_variation_settings = vec![("wght".into(), 600.0)];
        parent.rare_mut().font_feature_settings = vec![("liga".into(), 0)];
        parent.rare_mut().quotes = CssQuotes::Pairs(vec!["open".into(), "close".into()].into());
        parent.font.small_caps = true;
        let mut child = ComputedStyle::default();
        child.inherit_from(&parent);
        assert_eq!(child.rare(), parent.rare());
        if let (CssQuotes::Pairs(source), CssQuotes::Pairs(inherited)) =
            (&parent.rare().quotes, &child.rare().quotes)
        {
            assert!(std::sync::Arc::ptr_eq(source, inherited),
                "inherited quote strings share immutable storage");
        } else {
            panic!("explicit quote pairs must retain their typed identity");
        }
        assert!(child.font.small_caps);
        child.rare_mut().content = "retained non-inherited field".into();
        child.inherit_from(&ComputedStyle::default());
        assert_eq!(child.rare().svg_stroke_width, None);
        assert!(child.rare().font_variation_settings.is_empty());
        assert!(child.rare().font_feature_settings.is_empty());
        assert_eq!(child.rare().quotes, CssQuotes::Auto);
        assert!(!child.font.small_caps);
        assert_eq!(child.rare().content, "retained non-inherited field");
    }

    #[test]
    fn copy_callbacks_preserve_explicit_empty_quotes_and_existing_storage() {
        let mut source = ComputedStyle::default();
        source.rare_mut().quotes = CssQuotes::None;
        let mut child = ComputedStyle::default();
        copy_quotes(&mut child, &source);
        assert_eq!(child.rare().quotes, CssQuotes::None, "quotes:none is not quotes:auto");
        for &id in &[PropertyId::StrokeWidth, PropertyId::FontVariationSettings,
            PropertyId::FontFeatureSettings, PropertyId::Quotes]
        {
            let mut dst = ComputedStyle::default();
            dst.rare = Some(Box::new(RareStyle::default()));
            let storage = dst.rare.as_deref().unwrap() as *const RareStyle;
            (get(id).copy)(&mut dst, &ComputedStyle::default());
            assert_eq!(dst.rare.as_deref().unwrap() as *const RareStyle, storage);
            assert_eq!(dst.rare(), &RareStyle::default());
        }
    }
}

// ── Container queries ───────────────────────────────────────────────────────

fn apply_container_type(s: &mut ComputedStyle, v: &str) {
    let Some((kind, scroll_state, anchored)) = super::scroll_state::parse_container_type(v) else { return; };
    s.container_type = kind;
    if s.rare().container_scroll_state != scroll_state {
        s.rare_mut().container_scroll_state = scroll_state;
    }
    if s.rare().container_anchored != anchored {
        s.rare_mut().container_anchored = anchored;
    }
}
fn apply_container_name(s: &mut ComputedStyle, v: &str) {
    s.container_name = v.to_string();
}
/// `container: <'container-name'> [ / <'container-type'> ]?`; an omitted
/// type resets to `normal`, and a bare `size` is a name (Chrome 155 agrees).
fn apply_container(s: &mut ComputedStyle, v: &str) {
    if let Some(slash) = v.find('/') {
        s.container_name = v[..slash].trim().to_string();
        apply_container_type(s, v[slash + 1..].trim());
    } else {
        s.container_name = v.trim().to_string();
        apply_container_type(s, "normal");
    }
}

fn copy_container_type(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.container_type = s.container_type;
    if d.rare().container_scroll_state != s.rare().container_scroll_state {
        d.rare_mut().container_scroll_state = s.rare().container_scroll_state;
    }
    if d.rare().container_anchored != s.rare().container_anchored {
        d.rare_mut().container_anchored = s.rare().container_anchored;
    }
}
fn copy_container_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.container_name = s.container_name.clone();
}

// ── Clip ────────────────────────────────────────────────────────────────────

fn apply_clip(s: &mut ComputedStyle, v: &str) {
    if v == "auto" || v == "none" {
        s.box_.clip_rect = None;
    } else if let Some(inner) = v.strip_prefix("rect(").and_then(|sv| sv.strip_suffix(')')) {
        let parts: Vec<&str> = if inner.contains(',') {
            inner.split(',').map(|sv| sv.trim()).collect()
        } else {
            super::syntax::split_component_values(inner).into_iter().collect()
        };
        if parts.len() == 4 {
            let parse_val = |sv: &str| -> f32 {
                let sv = sv.trim();
                if sv == "auto" {
                    return f32::MAX;
                }
                if let Some(px) = sv.strip_suffix("px") {
                    return px.trim().parse().unwrap_or(0.0);
                }
                sv.parse().unwrap_or(0.0)
            };
            s.box_.clip_rect = Some([
                parse_val(parts[0]),
                parse_val(parts[1]),
                parse_val(parts[2]),
                parse_val(parts[3]),
            ]);
        }
    }
}
fn apply_clip_path(s: &mut ComputedStyle, v: &str) {
    apply_clip_path_checked(s, v);
}

pub(crate) fn valid_clip_path(v: &str) -> bool {
    apply_clip_path_checked(&mut ComputedStyle::default(), v)
}

fn apply_clip_path_checked(s: &mut ComputedStyle, v: &str) -> bool {
    if v.trim().is_empty() {
        return false;
    }
    let mut reference_box = None;
    let mut shape = None;
    for token in split_top_level_whitespace(v.trim()) {
        let geometry_box = match token.to_ascii_lowercase().as_str() {
            "margin-box" => Some(ClipPathBox::Margin),
            "border-box" => Some(ClipPathBox::Border),
            "padding-box" => Some(ClipPathBox::Padding),
            // css-masking-1 §3.1: on a CSS layout box, fill-box uses the
            // content box and stroke-box/view-box use the border box.
            "content-box" | "fill-box" => Some(ClipPathBox::Content),
            "stroke-box" | "view-box" => Some(ClipPathBox::Border),
            _ => None,
        };
        if let Some(geometry_box) = geometry_box {
            if reference_box.replace(geometry_box).is_some() {
                return false;
            }
        } else if shape.replace(token).is_some() {
            return false;
        }
    }
    // css-masking-1 §5.1 `<url>`: a reference to an SVG `<clipPath>`, alone.
    if let Some(url) = shape.filter(|token| token.get(..4).is_some_and(|name| name.eq_ignore_ascii_case("url("))) {
        if reference_box.is_some() || !url.ends_with(')') { return false; }
        if let Some(rare) = s.rare.as_mut() {
            rare.clip_path_inset_round = None;
            rare.clip_path_data = None;
        }
        s.effects.clip_path = ClipPath::default();
        s.effects.clip_path.source = Some(std::sync::Arc::from(url));
        return true;
    }
    let box_only = shape.is_none();
    let shape = shape.unwrap_or("inset(0)");
    if shape.eq_ignore_ascii_case("none") && reference_box.is_some() {
        return false;
    }
    let parsed_path = if shape
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("path("))
    {
        let Some(parsed) = parse_css_clip_path_data(shape) else {
            return false;
        };
        Some(parsed)
    } else {
        None
    };
    if !shape.eq_ignore_ascii_case("none")
        && parsed_path.is_none()
        && (!shape.ends_with(')')
            || ![
                "inset(", "xywh(", "rect(", "circle(", "ellipse(", "polygon(", "shape(",
            ]
            .iter()
            .any(|prefix| clip_path_function(shape, prefix)))
    {
        return false;
    }
    let parsed_inset = if !box_only && clip_path_function(shape, "inset(") {
        let inner = shape[6..shape.len() - 1].trim();
        let Some(parsed) = parse_clip_path_inset(inner) else {
            return false;
        };
        Some(parsed)
    } else if clip_path_function(shape, "xywh(") || clip_path_function(shape, "rect(") {
        let Some(parsed) = parse_clip_path_rectangle(shape) else {
            return false;
        };
        Some(parsed)
    } else {
        None
    };
    let parsed_radial =
        if clip_path_function(shape, "circle(") || clip_path_function(shape, "ellipse(") {
            let Some(parsed) = parse_clip_path_radial(shape) else {
                return false;
            };
            Some(parsed)
        } else {
            None
        };
    let parsed_polygon = if clip_path_function(shape, "polygon(") {
        let Some(parsed) = parse_clip_path_polygon(shape) else {
            return false;
        };
        Some(parsed)
    } else if clip_path_function(shape, "shape(") {
        let Some(parsed) = parse_clip_path_shape(shape) else {
            return false;
        };
        Some(parsed)
    } else {
        None
    };
    if let Some(rare) = s.rare.as_mut() {
        rare.clip_path_inset_round = None;
        if parsed_path.is_none() {
            rare.clip_path_data = None;
        }
    }
    if box_only {
        s.effects.clip_path = ClipPath::default();
        s.effects.clip_path.kind = ClipPathKind::Box;
    } else if let Some(path) = parsed_path {
        s.effects.clip_path = ClipPath::default();
        s.effects.clip_path.kind = ClipPathKind::Path;
        s.rare_mut().clip_path_data = Some(path);
    } else if let Some((insets, round)) = parsed_inset {
        s.effects.clip_path = ClipPath::default();
        s.effects.clip_path.kind = ClipPathKind::Inset;
        s.effects.clip_path.inset_top = insets[0].clone();
        s.effects.clip_path.inset_right = insets[1].clone();
        s.effects.clip_path.inset_bottom = insets[2].clone();
        s.effects.clip_path.inset_left = insets[3].clone();
        if let Some(round) = round {
            s.rare_mut().clip_path_inset_round = Some(round);
        }
    } else if let Some(radial) = parsed_radial {
        s.effects.clip_path = radial;
    } else if let Some(polygon) = parsed_polygon {
        s.effects.clip_path = polygon;
    } else {
        s.effects.clip_path = ClipPath::default();
    }
    if let Some(reference_box) = reference_box {
        s.effects.clip_path.reference_box = reference_box;
    }
    s.effects.clip_path.source = (!shape.eq_ignore_ascii_case("none"))
        .then(|| std::sync::Arc::from(v.trim()));
    true
}

fn parse_clip_path_radial(shape: &str) -> Option<ClipPath> {
    let circle = clip_path_function(shape, "circle(");
    let prefix = if circle { "circle(" } else { "ellipse(" };
    let inner = shape.get(prefix.len()..shape.len() - 1)?;
    let tokens = split_top_level_whitespace(inner.trim());
    let at = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("at"));
    let size_tokens = &tokens[..at.unwrap_or(tokens.len())];
    let mut clip = ClipPath::default();
    clip.kind = if circle {
        ClipPathKind::Circle
    } else {
        ClipPathKind::Ellipse
    };
    let extent = |token: &str| match token.to_ascii_lowercase().as_str() {
        "closest-side" => Some(ShapeRadius::ClosestSide),
        "farthest-side" => Some(ShapeRadius::FarthestSide),
        "closest-corner" => Some(ShapeRadius::ClosestCorner),
        "farthest-corner" => Some(ShapeRadius::FarthestCorner),
        _ => None,
    };
    if circle {
        clip.circle_radius = match size_tokens {
            [] => ShapeRadius::ClosestSide,
            [one] => match extent(one) {
                Some(radius) => radius,
                None => ShapeRadius::Length(parse_clip_nonnegative_length(one)?),
            },
            _ => return None,
        };
    } else {
        let (rx, ry) = match size_tokens {
            [] => (ShapeRadius::ClosestSide, ShapeRadius::ClosestSide),
            // One extent is not an ellipse radius (WPT `clip-path-invalid`,
            // Chrome 155: `ellipse(closest-side)`).
            // Two radii, a length or a `<radial-extent>` per axis
            // (Chrome 154 accepts `ellipse(10px farthest-side)`). css-shapes-1
            // now takes css-images' `<radial-size>`, so the corner keywords
            // are valid per axis (WPT `clip-path-ellipse-closest-farthest-corner`,
            // css-borders `border-shape-ellipse-corner-keywords`, csswg#14010).
            [x, y] => {
                let radius = |token: &str| match extent(token) {
                    Some(extent) => Some(extent),
                    None => Some(ShapeRadius::Length(parse_clip_nonnegative_length(token)?)),
                };
                (radius(x)?, radius(y)?)
            }
            _ => return None,
        };
        clip.ellipse_rx = rx;
        clip.ellipse_ry = ry;
    }
    let position = if let Some(index) = at {
        let position = tokens.get(index + 1..)?;
        if position.is_empty() {
            return None;
        }
        position
    } else {
        &[]
    };
    let (x, y) = parse_clip_path_radial_position(position)?;
    clip.center_x = x;
    clip.center_y = y;
    Some(clip)
}

fn parse_clip_path_radial_position(parts: &[&str]) -> Option<(CssLength, CssLength)> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Part {
        Horizontal,
        Vertical,
        Center,
        Length,
    }
    let classify = |token: &str| match position_axis(token) {
        Some(PositionAxis::Horizontal(_)) => Some(Part::Horizontal),
        Some(PositionAxis::Vertical(_)) => Some(Part::Vertical),
        Some(PositionAxis::Center) => Some(Part::Center),
        None => {
            parse_clip_path_length(token)?;
            Some(Part::Length)
        }
    };
    use Part::{Center, Horizontal, Length, Vertical};
    let valid = match parts {
        [] => true,
        [one] => classify(one).is_some(),
        [a, b] => matches!(
            (classify(a)?, classify(b)?),
            (Horizontal, Vertical | Center | Length)
                | (Vertical, Horizontal | Center)
                | (Center, Horizontal | Vertical | Center | Length)
                | (Length, Vertical | Center | Length)
        ),
        [a, b, c, d] => matches!(
            (classify(a)?, classify(b)?, classify(c)?, classify(d)?),
            (Horizontal, Length, Vertical, Length) | (Vertical, Length, Horizontal, Length)
        ),
        _ => false,
    };
    if !valid {
        return None;
    }
    match parts {
        [a, b] if classify(a) == Some(Center) && classify(b) == Some(Length) => {
            Some((CssLength::Percent(50.0), parse_length(b)))
        }
        [a, b] if classify(a) == Some(Length) && classify(b) == Some(Center) => {
            Some((parse_length(a), CssLength::Percent(50.0)))
        }
        [a, b] if classify(a) == Some(Center) && classify(b) == Some(Center) => {
            Some((CssLength::Percent(50.0), CssLength::Percent(50.0)))
        }
        _ => Some(parse_object_position_tokens(parts)),
    }
}

/// css-shapes-2 `shape( <fill-rule>? from <position>, <shape-command># )`.
fn parse_clip_path_shape(value: &str) -> Option<ClipPath> {
    let inner = value.get(6..value.len().checked_sub(1)?)?.trim();
    let parts = crate::css::value_parse::split_top_level_commas(inner);
    let (head, commands) = parts.split_first()?;
    if commands.is_empty() {
        return None;
    }
    let mut clip = ClipPath::default();
    clip.kind = ClipPathKind::Polygon;
    let mut head = split_top_level_whitespace(head.trim());
    match head.first().map(|token| token.to_ascii_lowercase()).as_deref() {
        Some("evenodd") => {
            clip.polygon_even_odd = true;
            head.remove(0);
        }
        Some("nonzero") => {
            head.remove(0);
        }
        _ => {}
    }
    if !head.first()?.eq_ignore_ascii_case("from") || head.len() < 2 {
        return None;
    }
    let (x, y) = parse_clip_path_radial_position(&head[1..])?;
    clip.shape.push(ShapeCommand::Move { by: false, x, y });
    for command in commands {
        // The control-point `/` needs no surrounding whitespace.
        let mut tokens = Vec::new();
        for token in split_top_level_whitespace(command.trim()) {
            if token.contains('(') || !token.contains('/') {
                tokens.push(token);
                continue;
            }
            for (index, piece) in token.split('/').enumerate() {
                if index > 0 {
                    tokens.push("/");
                }
                if !piece.is_empty() {
                    tokens.push(piece);
                }
            }
        }
        clip.shape.push(parse_shape_command(&tokens)?);
    }
    Some(clip)
}

fn parse_shape_command(tokens: &[&str]) -> Option<ShapeCommand> {
    let name = tokens.first()?.to_ascii_lowercase();
    if name == "close" {
        return (tokens.len() == 1).then_some(ShapeCommand::Close);
    }
    let by = match tokens.get(1)?.to_ascii_lowercase().as_str() {
        "to" => false,
        "by" => true,
        _ => return None,
    };
    let rest = &tokens[2..];
    let end = |tokens: &[&str]| match tokens {
        [x, y] if by => Some((parse_clip_path_length(x)?, parse_clip_path_length(y)?)),
        _ if by || tokens.is_empty() => None,
        _ => parse_clip_path_radial_position(tokens),
    };
    // A `to` control point that parses as a <position> is box-absolute;
    // otherwise it is a coordinate pair measured `from` start/end/origin.
    let control = |tokens: &[&str]| {
        let from = tokens.iter().position(|token| token.eq_ignore_ascii_case("from"));
        let (pair, anchor) = match from {
            Some(index) => {
                let anchor = match tokens.get(index + 1..)? {
                    [anchor] => match anchor.to_ascii_lowercase().as_str() {
                        "start" => ShapeAnchor::Start,
                        "end" => ShapeAnchor::End,
                        "origin" => ShapeAnchor::Origin,
                        _ => return None,
                    },
                    _ => return None,
                };
                (&tokens[..index], anchor)
            }
            None if by => (tokens, ShapeAnchor::Start),
            None => {
                if tokens.is_empty() {
                    return None;
                }
                let (x, y) = parse_clip_path_radial_position(tokens)?;
                return Some(ShapeControl { x, y, anchor: ShapeAnchor::Origin });
            }
        };
        let [x, y] = pair else { return None; };
        Some(ShapeControl { x: parse_clip_path_length(x)?, y: parse_clip_path_length(y)?, anchor })
    };
    let keyword = |token: &str, words: &[&str]| words.iter().any(|word| token.eq_ignore_ascii_case(word));
    match name.as_str() {
        "move" | "line" => {
            let (x, y) = end(rest)?;
            Some(if name == "move" {
                ShapeCommand::Move { by, x, y }
            } else {
                ShapeCommand::Line { by, x, y }
            })
        }
        "hline" | "vline" => {
            let [value] = rest else { return None; };
            let horizontal = name == "hline";
            let lower = value.to_ascii_lowercase();
            let keyword_value = match lower.as_str() {
                "center" if !by => Some(50.0),
                "left" | "x-start" if horizontal && !by => Some(0.0),
                "right" | "x-end" if horizontal && !by => Some(100.0),
                "top" | "y-start" if !horizontal && !by => Some(0.0),
                "bottom" | "y-end" if !horizontal && !by => Some(100.0),
                _ => None,
            };
            let length = match keyword_value {
                Some(percent) => CssLength::Percent(percent),
                None => parse_clip_path_length(value)?,
            };
            Some(if horizontal {
                ShapeCommand::HLine { by, x: length }
            } else {
                ShapeCommand::VLine { by, y: length }
            })
        }
        "curve" | "smooth" => {
            let with = rest.iter().position(|token| token.eq_ignore_ascii_case("with"));
            let (x, y) = end(&rest[..with.unwrap_or(rest.len())])?;
            let controls: Vec<&[&str]> = match with {
                Some(index) => rest[index + 1..].split(|token| *token == "/").collect(),
                None => Vec::new(),
            };
            if name == "curve" {
                let (c1, c2) = match controls.as_slice() {
                    [c1] => (control(c1)?, None),
                    [c1, c2] => (control(c1)?, Some(control(c2)?)),
                    _ => return None,
                };
                Some(ShapeCommand::Curve { by, x, y, c1, c2 })
            } else {
                let c = match controls.as_slice() {
                    [] if with.is_none() => None,
                    [c] => Some(control(c)?),
                    _ => return None,
                };
                Some(ShapeCommand::Smooth { by, x, y, c })
            }
        }
        "arc" => {
            let modifiers = ["of", "cw", "ccw", "large", "small", "rotate"];
            let split = rest.iter().position(|token| keyword(token, &modifiers)).unwrap_or(rest.len());
            let (x, y) = end(&rest[..split])?;
            let (mut radii, mut sweep, mut size, mut rotate) = (None, None, None, None);
            let mut index = split;
            while let Some(token) = rest.get(index) {
                let lower = token.to_ascii_lowercase();
                index += 1;
                match lower.as_str() {
                    "of" if radii.is_none() => {
                        let count = rest[index..].iter()
                            .take_while(|token| !keyword(token, &modifiers)).count();
                        radii = Some(match &rest[index..index + count] {
                            [r] => (parse_clip_path_length(r)?, None),
                            [rx, ry] => (parse_clip_path_length(rx)?,
                                Some(parse_clip_path_length(ry)?)),
                            _ => return None,
                        });
                        index += count;
                    }
                    "cw" | "ccw" if sweep.is_none() => sweep = Some(lower == "cw"),
                    "large" | "small" if size.is_none() => size = Some(lower == "large"),
                    "rotate" if rotate.is_none() => {
                        rotate = Some(crate::css::calc::parse_css_angle_or_zero_deg(rest.get(index)?)?);
                        index += 1;
                    }
                    _ => return None,
                }
            }
            let (rx, ry) = radii?;
            Some(ShapeCommand::Arc {
                by,
                x,
                y,
                rx,
                ry,
                cw: sweep.unwrap_or(false),
                large: size.unwrap_or(false),
                rotate_deg: rotate.unwrap_or(0.0),
            })
        }
        _ => None,
    }
}

fn parse_clip_nonnegative_length(value: &str) -> Option<CssLength> {
    let length = parse_clip_path_length(value)?;
    let negative = matches!(&length,
        CssLength::Px(v) | CssLength::Em(v) | CssLength::Rem(v) | CssLength::Percent(v)
        | CssLength::FontRelative(v, _)
        | CssLength::Vw(v) | CssLength::Vh(v) | CssLength::Vmin(v) | CssLength::Vmax(v)
        | CssLength::LogicalViewport(v, _)
        | CssLength::Cqw(v) | CssLength::Cqh(v) | CssLength::Cqi(v) | CssLength::Cqb(v)
        | CssLength::Cqmin(v) | CssLength::Cqmax(v) if *v < 0.0);
    (!negative).then_some(length)
}

fn clip_path_function(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn parse_clip_path_inset(
    inner: &str,
) -> Option<([CssLength; 4], Option<([CssLength; 4], [CssLength; 4])>)> {
    let tokens = split_top_level_whitespace(inner);
    let round_at = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("round"));
    let inset_tokens = &tokens[..round_at.unwrap_or(tokens.len())];
    if !(1..=4).contains(&inset_tokens.len()) {
        return None;
    }
    let mut parsed = Vec::with_capacity(inset_tokens.len());
    for token in inset_tokens {
        parsed.push(parse_clip_path_length(token)?);
    }
    let insets = [
        parsed[0].clone(),
        parsed.get(1).unwrap_or(&parsed[0]).clone(),
        parsed.get(2).unwrap_or(&parsed[0]).clone(),
        parsed
            .get(3)
            .unwrap_or(parsed.get(1).unwrap_or(&parsed[0]))
            .clone(),
    ];
    let round = if let Some(index) = round_at {
        let radii = tokens.get(index + 1..)?.join(" ");
        Some(parse_shape_round_radii(&radii)?)
    } else {
        None
    };
    Some((insets, round))
}

fn parse_clip_path_rectangle(
    shape: &str,
) -> Option<([CssLength; 4], Option<([CssLength; 4], [CssLength; 4])>)> {
    let xywh = clip_path_function(shape, "xywh(");
    let prefix = if xywh { "xywh(" } else { "rect(" };
    let inner = shape.get(prefix.len()..shape.len() - 1)?;
    let tokens = split_top_level_whitespace(inner.trim());
    let round_at = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("round"));
    let positions = &tokens[..round_at.unwrap_or(tokens.len())];
    if positions.len() != 4 {
        return None;
    }
    let mut values = Vec::with_capacity(4);
    for (index, token) in positions.iter().enumerate() {
        if !xywh && token.eq_ignore_ascii_case("auto") {
            values.push(CssLength::Percent(if index == 0 || index == 3 {
                0.0
            } else {
                100.0
            }));
        } else {
            values.push(parse_clip_path_length(token)?);
        }
    }
    let round = if let Some(index) = round_at {
        let radii = tokens.get(index + 1..)?.join(" ");
        Some(parse_shape_round_radii(&radii)?)
    } else {
        None
    };
    let percent_minus = |value: CssLength| {
        CssLength::CalcExpr(Box::new(CalcNode::Sub(
            Box::new(CalcNode::Value(CssLength::Percent(100.0))),
            Box::new(CalcNode::Value(value)),
        )))
    };
    if xywh {
        if parse_clip_nonnegative_length(positions[2]).is_none()
            || parse_clip_nonnegative_length(positions[3]).is_none()
        {
            return None;
        }
        let right_edge = CssLength::CalcExpr(Box::new(CalcNode::Add(
            Box::new(CalcNode::Value(values[0].clone())),
            Box::new(CalcNode::Value(values[2].clone())),
        )));
        let bottom_edge = CssLength::CalcExpr(Box::new(CalcNode::Add(
            Box::new(CalcNode::Value(values[1].clone())),
            Box::new(CalcNode::Value(values[3].clone())),
        )));
        Some((
            [
                values[1].clone(),
                percent_minus(right_edge),
                percent_minus(bottom_edge),
                values[0].clone(),
            ],
            round,
        ))
    } else {
        // rect() coordinates are measured from the top/left. Crossed edges
        // collapse at the start edge, unlike inset()'s proportional reduction.
        let right_edge = CssLength::Max(Box::new(vec![values[3].clone(), values[1].clone()]));
        let bottom_edge = CssLength::Max(Box::new(vec![values[0].clone(), values[2].clone()]));
        Some((
            [
                values[0].clone(),
                percent_minus(right_edge),
                percent_minus(bottom_edge),
                values[3].clone(),
            ],
            round,
        ))
    }
}

pub(crate) fn parse_shape_round_radii(input: &str) -> Option<([CssLength; 4], [CssLength; 4])> {
    let (horizontal, vertical) = find_top_level_char(input, '/')
        .map(|slash| (&input[..slash], &input[slash + 1..]))
        .unwrap_or((input, input));
    Some((
        parse_clip_round_set(horizontal)?,
        parse_clip_round_set(vertical)?,
    ))
}

fn parse_clip_round_set(input: &str) -> Option<[CssLength; 4]> {
    let tokens = split_top_level_whitespace(input);
    if !(1..=4).contains(&tokens.len()) {
        return None;
    }
    // `<border-radius>` components are non-negative (Chrome 154 rejects
    // `inset(1px round -2px)`).
    for token in tokens {
        parse_clip_nonnegative_length(token)?;
    }
    Some(parse_radius_set(input))
}

fn parse_clip_path_length(value: &str) -> Option<CssLength> {
    if value
        .trim()
        .parse::<f32>()
        .is_ok_and(|number| number != 0.0)
    {
        return None;
    }
    let length = parse_length(value);
    (!matches!(
        length,
        CssLength::Auto
            | CssLength::None
            | CssLength::Stretch
            | CssLength::MinContent
            | CssLength::MaxContent
            | CssLength::FitContent
            | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
    ))
    .then_some(length)
}

pub(crate) fn parse_css_clip_path_data(
    value: &str,
) -> Option<(std::sync::Arc<tiny_skia::Path>, tiny_skia::FillRule)> {
    if !value.get(..5)?.eq_ignore_ascii_case("path(") || !value.ends_with(')') {
        return None;
    }
    let inner = value.get(5..value.len() - 1)?.trim();
    let parts = crate::css::value_parse::split_top_level_commas(inner);
    let (rule, data) = match parts.as_slice() {
        [data] => (tiny_skia::FillRule::Winding, data.trim()),
        [rule, data] => {
            let rule = match rule.trim().to_ascii_lowercase().as_str() {
                "nonzero" => tiny_skia::FillRule::Winding,
                "evenodd" => tiny_skia::FillRule::EvenOdd,
                _ => return None,
            };
            (rule, data.trim())
        }
        _ => return None,
    };
    let quote = data.chars().next()?;
    if !matches!(quote, '"' | '\'') || !data.ends_with(quote) || data.len() < 2 {
        return None;
    }
    let path_data = super::apply::unescape_css_string(&data[1..data.len() - 1]);
    let path = match crate::svg::path::parse_path_data(&path_data) {
        Some(path) => path,
        // A lone moveto is valid path data with no area (Chrome 154 accepts
        // `path("M0 0")` and clips everything away).
        None => lone_moveto_path(&path_data)?,
    };
    (path.len() > 0).then(|| (std::sync::Arc::new(path), rule))
}

fn lone_moveto_path(data: &str) -> Option<tiny_skia::Path> {
    let rest = data.trim().strip_prefix(['M', 'm'])?;
    let numbers = rest.split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<f32>().ok().filter(|value| value.is_finite()))
        .collect::<Option<Vec<_>>>()?;
    let [x, y] = numbers.as_slice() else { return None };
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(*x, *y);
    builder.line_to(*x, *y);
    builder.finish()
}

fn parse_clip_path_polygon(value: &str) -> Option<ClipPath> {
    let inner = value.get(8..value.len().checked_sub(1)?)?.trim();
    let pairs = crate::css::value_parse::split_top_level_commas(inner);
    if pairs.is_empty() {
        return None;
    }
    let mut clip = ClipPath::default();
    clip.kind = ClipPathKind::Polygon;
    let first = split_top_level_whitespace(pairs[0].trim());
    let mut header_index = 0;
    if first
        .first()
        .is_some_and(|token| token.eq_ignore_ascii_case("evenodd"))
    {
        clip.polygon_even_odd = true;
        header_index += 1;
    } else if first
        .first()
        .is_some_and(|token| token.eq_ignore_ascii_case("nonzero"))
    {
        header_index += 1;
    }
    if first
        .get(header_index)
        .is_some_and(|token| token.eq_ignore_ascii_case("round"))
    {
        let value = *first.get(header_index + 1)?;
        if value.contains('%') {
            return None;
        }
        clip.polygon_round = Some(parse_clip_nonnegative_length(value)?);
        header_index += 2;
    }
    let coordinate_start = if header_index == 0 {
        0
    } else if header_index == first.len() {
        1
    } else {
        return None;
    };
    if coordinate_start == pairs.len() {
        return None;
    }
    for pair in &pairs[coordinate_start..] {
        let coordinates = split_top_level_whitespace(pair.trim());
        if coordinates.len() != 2 {
            return None;
        }
        clip.points.push((
            parse_clip_path_length(coordinates[0])?,
            parse_clip_path_length(coordinates[1])?,
        ));
    }
    Some(clip)
}

fn copy_clip(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.clip_rect = s.box_.clip_rect;
}
fn copy_clip_path(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.clip_path = s.effects.clip_path.clone();
    let data = s.rare.as_ref().and_then(|rare| rare.clip_path_data.clone());
    let inset_round = s
        .rare
        .as_ref()
        .and_then(|rare| rare.clip_path_inset_round.clone());
    if let Some(data) = data {
        d.rare_mut().clip_path_data = Some(data);
    } else if let Some(rare) = d.rare.as_mut() {
        rare.clip_path_data = None;
    }
    if let Some(inset_round) = inset_round {
        d.rare_mut().clip_path_inset_round = Some(inset_round);
    } else if let Some(rare) = d.rare.as_mut() {
        rare.clip_path_inset_round = None;
    }
}

fn apply_shape_outside(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if super::shape::valid_shape_outside_non_image(value) || super::supports::image(value) {
        s.shape_outside = value.to_string();
    }
}

fn copy_shape_outside(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.shape_outside = s.shape_outside.clone();
}

fn apply_shape_margin(s: &mut ComputedStyle, v: &str) {
    if super::shape::valid_shape_margin(v) {
        s.shape_margin = parse_length(v);
    }
}

fn copy_shape_margin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.shape_margin = s.shape_margin.clone();
}

fn apply_shape_image_threshold(s: &mut ComputedStyle, v: &str) {
    if let Some(alpha) = super::calc::parse_alpha_value(v) { s.shape_image_threshold = alpha; }
}

fn copy_shape_image_threshold(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.shape_image_threshold = s.shape_image_threshold;
}

// ── Break / page-break ──────────────────────────────────────────────────────

fn apply_break_before(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_break_before_after(v, false) { s.break_before = value; }
}
fn apply_break_after(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_break_before_after(v, false) { s.break_after = value; }
}
fn apply_break_inside(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_break_inside(v, false) { s.break_inside = value; }
}
fn apply_page_break_before(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_break_before_after(v, true) { s.break_before = value; }
}
fn apply_page_break_after(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_break_before_after(v, true) { s.break_after = value; }
}
fn apply_page_break_inside(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_break_inside(v, true) { s.break_inside = value; }
}
fn set_line_clamp(s: &mut ComputedStyle, lines: Option<u32>, ellipsis: crate::types::BlockEllipsis,
    continuation: crate::types::OverflowContinue, height_too: bool) {
    s.box_.line_clamp = lines;
    if s.rare().line_clamp_height_too != height_too { s.rare_mut().line_clamp_height_too = height_too; }
    if s.rare().block_ellipsis != ellipsis { s.rare_mut().block_ellipsis = ellipsis; }
    if s.rare().overflow_continue != continuation { s.rare_mut().overflow_continue = continuation; }
}
fn apply_line_clamp(s: &mut ComputedStyle, v: &str) {
    if let Some((lines, ellipsis, continuation, height_too)) = super::value_parse::parse_line_clamp_shorthand(v) {
        set_line_clamp(s, lines, ellipsis, continuation, height_too);
    }
}
/// `-webkit-line-clamp: none | <integer>` is `line-clamp: <integer> -webkit-legacy`.
fn apply_webkit_line_clamp(s: &mut ComputedStyle, v: &str) {
    use crate::types::{BlockEllipsis, OverflowContinue};
    match super::value_parse::parse_line_clamp(v) {
        Some(None) => set_line_clamp(s, None, BlockEllipsis::NoEllipsis, OverflowContinue::Auto, false),
        Some(lines) => set_line_clamp(s, lines, BlockEllipsis::Auto, OverflowContinue::WebkitLegacy, false),
        None => {}
    }
}
/// `-webkit-box-orient: horizontal | vertical | inline-axis | block-axis`
/// (Compat): `block-axis` computes to `vertical`, `inline-axis` to
/// `horizontal`, as in Chrome.
pub(crate) fn parse_webkit_box_orient(v: &str) -> Option<bool> {
    let v = v.trim();
    [("horizontal", false), ("inline-axis", false), ("vertical", true), ("block-axis", true)]
        .into_iter().find(|(name, _)| v.eq_ignore_ascii_case(name)).map(|(_, vertical)| vertical)
}
fn apply_webkit_box_orient(s: &mut ComputedStyle, v: &str) {
    if let Some(vertical) = parse_webkit_box_orient(v) { s.box_.webkit_box_orient_vertical = vertical; }
}
fn copy_webkit_box_orient(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.webkit_box_orient_vertical = s.box_.webkit_box_orient_vertical;
}
/// `-webkit-box-align: start | end | center | baseline | stretch` (Compat).
pub(crate) fn parse_webkit_box_align(v: &str) -> Option<crate::types::AlignItems> {
    use crate::types::AlignItems::*;
    let v = v.trim();
    [("start", FlexStart), ("end", FlexEnd), ("center", Center), ("baseline", Baseline), ("stretch", Stretch)]
        .into_iter().find(|(name, _)| v.eq_ignore_ascii_case(name)).map(|(_, align)| align)
}
fn apply_webkit_box_align(s: &mut ComputedStyle, v: &str) {
    if let Some(align) = parse_webkit_box_align(v) { crate::set_if_changed!(s.box_.webkit_box_align, align); }
}
fn copy_webkit_box_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.box_.webkit_box_align, s.box_.webkit_box_align);
}
/// `-webkit-box-pack: start | end | center | justify` (Compat).
pub(crate) fn parse_webkit_box_pack(v: &str) -> Option<crate::types::JustifyContent> {
    use crate::types::JustifyContent::*;
    let v = v.trim();
    [("start", FlexStart), ("end", FlexEnd), ("center", Center), ("justify", SpaceBetween)]
        .into_iter().find(|(name, _)| v.eq_ignore_ascii_case(name)).map(|(_, pack)| pack)
}
fn apply_webkit_box_pack(s: &mut ComputedStyle, v: &str) {
    if let Some(pack) = parse_webkit_box_pack(v) { crate::set_if_changed!(s.box_.webkit_box_pack, pack); }
}
fn copy_webkit_box_pack(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.box_.webkit_box_pack, s.box_.webkit_box_pack);
}
/// `-webkit-box-direction: normal | reverse` (Compat); `true` for reverse.
pub(crate) fn parse_webkit_box_direction(v: &str) -> Option<bool> {
    let v = v.trim();
    [("normal", false), ("reverse", true)]
        .into_iter().find(|(name, _)| v.eq_ignore_ascii_case(name)).map(|(_, reverse)| reverse)
}
fn apply_webkit_box_direction(s: &mut ComputedStyle, v: &str) {
    if let Some(reverse) = parse_webkit_box_direction(v) { crate::set_if_changed!(s.box_.webkit_box_reverse, reverse); }
}
fn copy_webkit_box_direction(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.box_.webkit_box_reverse, s.box_.webkit_box_reverse);
}
/// `-webkit-box-flex: <number [0,∞]>` (Compat).
pub(crate) fn parse_webkit_box_flex(v: &str) -> Option<f32> {
    v.trim().parse::<f32>().ok().filter(|value| value.is_finite() && *value >= 0.0)
}
fn apply_webkit_box_flex(s: &mut ComputedStyle, v: &str) {
    if let Some(flex) = parse_webkit_box_flex(v) { crate::set_if_changed!(s.box_.webkit_box_flex, flex); }
}
fn copy_webkit_box_flex(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.box_.webkit_box_flex, s.box_.webkit_box_flex);
}
fn apply_max_lines(s: &mut ComputedStyle, v: &str) {
    if let Some(lines) = super::value_parse::parse_max_lines(v) {
        s.box_.line_clamp = lines;
        if s.rare().line_clamp_height_too { s.rare_mut().line_clamp_height_too = false; }
    }
}
fn copy_max_lines(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.line_clamp = s.box_.line_clamp;
}
fn apply_block_ellipsis(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_block_ellipsis(v)
        && s.rare().block_ellipsis != value { s.rare_mut().block_ellipsis = value; }
}
fn copy_block_ellipsis(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().block_ellipsis != s.rare().block_ellipsis {
        d.rare_mut().block_ellipsis = s.rare().block_ellipsis.clone();
    }
}
fn apply_continue(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::OverflowContinue::parse(v)
        && s.rare().overflow_continue != value { s.rare_mut().overflow_continue = value; }
}
fn copy_continue(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().overflow_continue != s.rare().overflow_continue {
        d.rare_mut().overflow_continue = s.rare().overflow_continue;
    }
}

fn copy_break_before(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.break_before = s.break_before;
}
fn copy_break_after(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.break_after = s.break_after;
}
fn copy_break_inside(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.break_inside = s.break_inside;
}
fn copy_line_clamp(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_max_lines(d, s);
    if d.rare().line_clamp_height_too != s.rare().line_clamp_height_too {
        d.rare_mut().line_clamp_height_too = s.rare().line_clamp_height_too;
    }
    copy_block_ellipsis(d, s);
    copy_continue(d, s);
}

// ── Multi-column ────────────────────────────────────────────────────────────

fn apply_column_count(s: &mut ComputedStyle, v: &str) {
    if let Some(count) = super::value_parse::parse_column_count(v) {
        s.layout.column_count = count;
    }
}
fn apply_column_width(s: &mut ComputedStyle, v: &str) {
    if let Some(width) = super::value_parse::parse_column_width(v) {
        s.layout.column_width = width;
    }
}
fn apply_columns(s: &mut ComputedStyle, v: &str) {
    let Some((count, width, height)) = super::value_parse::parse_columns(v) else { return; };
    s.layout.column_count = count;
    s.layout.column_width = width;
    s.layout.column_height = height;
    // css-multicol-2 §4.3: `columns` also resets `column-wrap`.
    s.layout.column_wrap = crate::types::ColumnWrap::Auto;
}
fn apply_column_height(s: &mut ComputedStyle, v: &str) {
    if let Some(height) = super::value_parse::parse_column_height(v) {
        s.layout.column_height = height;
    }
}
fn apply_column_wrap(s: &mut ComputedStyle, v: &str) {
    if let Some(wrap) = crate::types::ColumnWrap::parse(v) {
        s.layout.column_wrap = wrap;
    }
}
fn apply_column_rule(s: &mut ComputedStyle, v: &str) {
    let Some((width, style, color)) = super::value_parse::parse_line_rule_components(v) else { return; };
    s.layout.column_rule_width = width;
    s.layout.column_rule_style = style;
    s.layout.column_rule_color = color.unwrap_or(s.text.color);
    s.layout.gap_rule_colors[0] = None;
    if color.is_none() {
        s.border.box_current_color_props |= CURRENT_COLOR_COLUMN_RULE;
    } else {
        s.border.box_current_color_props &= !CURRENT_COLOR_COLUMN_RULE;
    }
}
fn apply_column_rule_width(s: &mut ComputedStyle, v: &str) {
    if let Some(width) = super::value_parse::parse_border_width(v) {
        s.layout.column_rule_width = width;
    }
}
fn apply_column_rule_style(s: &mut ComputedStyle, v: &str) {
    s.layout.column_rule_style = super::parse_border_style(v);
}
fn apply_column_rule_color(s: &mut ComputedStyle, v: &str) {
    if let Some(list) = super::gap_rule_colors::GapRuleColorList::parse(v) {
        s.layout.gap_rule_colors[0] = Some(std::sync::Arc::new(list));
    } else if let Some(c) = parse_color(v) {
        s.layout.column_rule_color = c;
        s.layout.gap_rule_colors[0] = None;
    } else if super::syntax::keyword_eq(v, "currentcolor")
        || super::value_parse::is_current_color_function(v)
    {
        s.layout.gap_rule_colors[0] = None;
    }
}
fn apply_row_rule(s: &mut ComputedStyle, value: &str) {
    let Some((width, border, color)) = super::value_parse::parse_line_rule_components(value) else { return; };
    s.layout.row_rule_width = width;
    s.layout.row_rule_style = border;
    s.layout.row_rule_color = color;
    s.layout.gap_rule_colors[1] = None;
    s.layout.row_rule_color_function = super::syntax::split_component_values(value).into_iter()
        .find(|part| super::value_parse::is_current_color_function(part)).map(Box::from);
}
fn apply_row_rule_width(s: &mut ComputedStyle, value: &str) {
    if let Some(width) = super::value_parse::parse_border_width(value) { s.layout.row_rule_width = width; }
}
fn apply_row_rule_style(s: &mut ComputedStyle, value: &str) {
    if let Some(border) = super::value_parse::try_parse_border_style(value) { s.layout.row_rule_style = border; }
}
fn apply_row_rule_color(s: &mut ComputedStyle, value: &str) {
    if let Some(list) = super::gap_rule_colors::GapRuleColorList::parse(value) {
        s.layout.gap_rule_colors[1] = Some(std::sync::Arc::new(list));
        return;
    }
    let color = parse_color(value);
    let function = super::value_parse::is_current_color_function(value).then(|| Box::from(value));
    if color.is_some() || function.is_some() || super::syntax::keyword_eq(value, "currentcolor") {
        s.layout.row_rule_color = color;
        s.layout.row_rule_color_function = function;
        s.layout.gap_rule_colors[1] = None;
    }
}
fn apply_rule_color(s: &mut ComputedStyle, value: &str) {
    apply_column_rule_color(s, value);
    if let Some(pattern) = s.layout.gap_rule_colors[0].clone() {
        s.layout.gap_rule_colors[1] = Some(pattern);
    } else {
        apply_row_rule_color(s, value);
    }
}
fn apply_column_fill(s: &mut ComputedStyle, v: &str) {
    if let Some(fill) = ColumnFill::parse(v) {
        s.layout.column_fill = fill;
    }
}
fn apply_column_span(s: &mut ComputedStyle, v: &str) {
    s.layout.column_span_all = v == "all";
}

fn copy_column_count(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_count = s.layout.column_count;
}
fn copy_column_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_width = s.layout.column_width.clone();
}
fn copy_column_rule_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_rule_width = s.layout.column_rule_width.clone();
}
fn copy_column_rule_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_rule_style = s.layout.column_rule_style;
}
fn copy_column_rule_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_rule_color = s.layout.column_rule_color;
    d.layout.gap_rule_colors[0].clone_from(&s.layout.gap_rule_colors[0]);
    copy_box_current_color(d, s, CURRENT_COLOR_COLUMN_RULE);
}
fn copy_row_rule_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.row_rule_width = s.layout.row_rule_width.clone();
}
fn copy_row_rule_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.row_rule_style = s.layout.row_rule_style;
}
fn copy_row_rule_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.row_rule_color = s.layout.row_rule_color;
    d.layout.gap_rule_colors[1].clone_from(&s.layout.gap_rule_colors[1]);
    d.layout.row_rule_color_function = s.layout.row_rule_color_function.clone();
}
fn copy_rule_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_column_rule_color(d, s);
    copy_row_rule_color(d, s);
}
fn copy_column_fill(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_fill = s.layout.column_fill;
}
fn copy_column_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_height = s.layout.column_height.clone();
}
fn copy_column_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_wrap = s.layout.column_wrap;
}
fn copy_column_span(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.layout.column_span_all = s.layout.column_span_all;
}

// ── Counter ─────────────────────────────────────────────────────────────────

fn apply_counter_reset(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::apply::parse_counter_reset_checked(v) {
        s.counter_reset = value;
    }
}
fn apply_counter_increment(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::apply::parse_counter_list_checked(v, 1) {
        s.counter_increment = value;
    }
}
fn apply_counter_set(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::apply::parse_counter_list_checked(v, 0) {
        s.counter_set = value;
    }
}

fn copy_counter_reset(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.counter_reset = s.counter_reset.clone();
}
fn copy_counter_increment(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.counter_increment = s.counter_increment.clone();
}
fn copy_counter_set(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.counter_set = s.counter_set.clone();
}

// ── Misc ────────────────────────────────────────────────────────────────────

fn apply_scroll_behavior(s: &mut ComputedStyle, v: &str) {
    s.scroll_behavior = if v == "smooth" {
        ScrollBehavior::Smooth
    } else {
        ScrollBehavior::Auto
    };
}
fn apply_overflow_anchor(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.overflow_anchor, v, &["auto", "none"]);
}
fn apply_overflow_clip_margin(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMargin, v);
}
fn apply_overflow_clip_margin_top(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginTop, v);
}
fn copy_overflow_clip_margin_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::overflow_clip::copy_clip_margin_side(d, s, crate::types::PhysicalSide::Top);
}
fn apply_overflow_clip_margin_right(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginRight, v);
}
fn copy_overflow_clip_margin_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::overflow_clip::copy_clip_margin_side(d, s, crate::types::PhysicalSide::Right);
}
fn apply_overflow_clip_margin_bottom(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginBottom, v);
}
fn copy_overflow_clip_margin_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::overflow_clip::copy_clip_margin_side(d, s, crate::types::PhysicalSide::Bottom);
}
fn apply_overflow_clip_margin_left(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginLeft, v);
}
fn copy_overflow_clip_margin_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::overflow_clip::copy_clip_margin_side(d, s, crate::types::PhysicalSide::Left);
}
fn apply_overflow_clip_margin_block_start(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginBlockStart, v);
}
fn apply_overflow_clip_margin_inline_start(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginInlineStart, v);
}
fn apply_overflow_clip_margin_block_end(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginBlockEnd, v);
}
fn apply_overflow_clip_margin_inline_end(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginInlineEnd, v);
}
fn apply_overflow_clip_margin_inline(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginInline, v);
}
fn apply_overflow_clip_margin_block(s: &mut ComputedStyle, v: &str) {
    super::overflow_clip::apply_clip_margin_declaration(s, PropertyId::OverflowClipMarginBlock, v);
}
fn apply_overscroll_behavior(s: &mut ComputedStyle, v: &str) {
    let val = super::parse_overscroll(super::syntax::split_component_values(v).into_iter().next().unwrap_or("auto"));
    s.overscroll_behavior_x = val;
    s.overscroll_behavior_y = val;
}
fn apply_overscroll_behavior_x(s: &mut ComputedStyle, v: &str) {
    s.overscroll_behavior_x = super::parse_overscroll(v);
}
fn apply_overscroll_behavior_y(s: &mut ComputedStyle, v: &str) {
    s.overscroll_behavior_y = super::parse_overscroll(v);
}
/// css-position-4 §3.4: `overlay` parses (`none | auto`) but authors cannot
/// set it — the UA's `* { overlay: none !important }` and top-layer
/// `overlay: auto !important` always win, so the computed value is derived
/// from top-layer state (`WebCore::overlay_auto`). Only a transition sample
/// (`inherit::apply_animation_property`) writes `effects.overlay_sample`.
fn apply_overlay(_: &mut ComputedStyle, _: &str) {}
fn copy_overlay(_: &mut ComputedStyle, _: &ComputedStyle) {}
fn apply_isolation(s: &mut ComputedStyle, v: &str) {
    s.effects.isolation = v == "isolate";
}
fn apply_mix_blend_mode(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_mix_blend_mode(v) { s.effects.mix_blend_mode = value; }
}
/// compositing-1 §10 `<blend-mode>` keywords (`mix-blend-mode`; also the
/// SVG painter's own style declarations).
pub(crate) fn parse_mix_blend_mode(v: &str) -> Option<MixBlendMode> {
    keyword(v, BLEND_MODES)
}
/// The one keyword table for `mix-blend-mode`, `background-blend-mode` and
/// their `@supports` checks: compositing-1 §10 `<blend-mode>` in spec order
/// plus compositing-2 `plus-lighter`. (`plus-darker` is left out: Chrome 156
/// does not support it either, so `@supports` stays honest.)
pub(crate) const BLEND_MODES: &[(&str, MixBlendMode)] = &[("normal", MixBlendMode::Normal), ("multiply", MixBlendMode::Multiply), ("screen", MixBlendMode::Screen), ("overlay", MixBlendMode::Overlay), ("darken", MixBlendMode::Darken), ("lighten", MixBlendMode::Lighten), ("color-dodge", MixBlendMode::ColorDodge), ("color-burn", MixBlendMode::ColorBurn), ("hard-light", MixBlendMode::HardLight), ("soft-light", MixBlendMode::SoftLight), ("difference", MixBlendMode::Difference), ("exclusion", MixBlendMode::Exclusion), ("hue", MixBlendMode::Hue), ("saturation", MixBlendMode::Saturation), ("color", MixBlendMode::Color), ("luminosity", MixBlendMode::Luminosity), ("plus-lighter", MixBlendMode::PlusLighter)];
/// css-ui-4 §6.1 `interactivity: auto | inert`.
pub(crate) fn parse_interactivity(v: &str) -> Option<bool> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("auto") { Some(false) } else if v.eq_ignore_ascii_case("inert") { Some(true) } else { None }
}
fn apply_interactivity(s: &mut ComputedStyle, v: &str) {
    if let Some(inert) = parse_interactivity(v) {
        crate::set_if_changed!(s.text.interactivity_inert, inert);
    }
}
fn copy_interactivity(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.text.interactivity_inert, s.text.interactivity_inert);
}
fn apply_interpolate_size(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.text.interpolate_size,
        v,
        &["numeric-only", "allow-keywords"],
    );
}
/// css-box-4 §3.3 `none | block | [ block-start || block-end ]`, returned as
/// the canonical computed set: `block-start block-end` in either order is
/// `block`. The 2026-08 draft dropped the inline keywords along with flex and
/// grid trimming (csswg-drafts#13731).
pub(crate) fn parse_margin_trim(v: &str) -> Option<&'static str> {
    let tokens: Vec<&str> = v.split_ascii_whitespace().collect();
    match tokens.as_slice() {
        [one] if one.eq_ignore_ascii_case("none") => return Some("none"),
        [one] if one.eq_ignore_ascii_case("block") => return Some("block"),
        [] => return None,
        sides if sides.len() > 2 => return None,
        _ => {}
    }
    let (mut start, mut end) = (false, false);
    for token in tokens {
        let side = if token.eq_ignore_ascii_case("block-start") { &mut start }
            else if token.eq_ignore_ascii_case("block-end") { &mut end }
            else { return None };
        if std::mem::replace(side, true) { return None; }
    }
    Some(match (start, end) { (true, true) => "block", (true, false) => "block-start", _ => "block-end" })
}
fn apply_margin_trim(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_margin_trim(v) {
        s.margin_trim = value.to_string();
    }
}
fn apply_custom_ident_or_none(field: &mut String, v: &str) {
    let value = v.trim();
    if value == "none"
        || (!value.is_empty()
            && value
                .split(',')
                .all(|part| part.trim().starts_with("--") || is_custom_ident(part.trim())))
    {
        *field = value.to_string();
    }
}
fn apply_raw_or_keyword(field: &mut String, v: &str, allowed_keywords: &[&str]) {
    let value = v.trim();
    if value.is_empty() {
        return;
    }
    if allowed_keywords.iter().any(|kw| *kw == value)
        || value.contains('(')
        || value.starts_with("--")
        || is_custom_ident(value)
    {
        *field = value.to_string();
    }
}
fn is_custom_ident(value: &str) -> bool {
    let Some(first) = value.chars().next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic() || first == '-')
        && !matches!(
            value,
            "initial" | "inherit" | "unset" | "revert" | "revert-layer"
        )
}
fn apply_anchor_name(s: &mut ComputedStyle, v: &str) {
    apply_custom_ident_or_none(&mut s.anchor_name, v);
    super::tree_scope::clear_slot(s, super::tree_scope::ANCHOR_NAME);
}
fn apply_position_anchor(s: &mut ComputedStyle, v: &str) {
    super::tree_scope::clear_slot(s, super::tree_scope::POSITION_ANCHOR);
    let value = v.trim();
    if let Some(keyword) = ["auto", "none", "normal", "match-parent"].into_iter().find(|keyword| value.eq_ignore_ascii_case(keyword)) {
        s.position_anchor = keyword.to_owned();
    } else if value.starts_with("--") && value.len() > 2 && super::syntax::keyword_token(value).is_some() {
        s.position_anchor = value.to_owned();
    }
}
fn apply_view_transition_name(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::view_transition::name_value(v) else { return; };
    if s.view_transition_name != value { s.view_transition_name = value.to_owned(); }
    super::tree_scope::clear_slot(s, super::tree_scope::VIEW_TRANSITION_NAME);
}
fn apply_animation_timeline(s: &mut ComputedStyle, v: &str) {
    if crate::types::AnimationTimeline::parse_list(v).is_some() {
        s.animation_timeline = v.trim().to_owned();
    }
}
fn apply_scroll_timeline(s: &mut ComputedStyle, v: &str) {
    if crate::types::scroll_timeline_valid(v) { s.scroll_timeline = v.trim().to_owned(); }
}
fn apply_offset_path(s: &mut ComputedStyle, v: &str) {
    let Some(path) = crate::types::motion::parse_offset_path(v) else { return; };
    s.offset_path = if path == crate::types::OffsetPath::None { "none".to_owned() } else { v.trim().to_owned() };
    s.update_motion(|motion| motion.path = path);
}
fn apply_offset_distance(s: &mut ComputedStyle, v: &str) {
    if let Some(distance) = crate::types::motion::parse_offset_distance(v) { s.update_motion(|motion| motion.distance = distance); }
}
fn apply_offset_rotate(s: &mut ComputedStyle, v: &str) {
    if let Some((auto, degrees)) = crate::types::motion::parse_offset_rotate(v) {
        s.update_motion(|motion| (motion.rotate_auto, motion.rotate_deg) = (auto, degrees));
    }
}
fn apply_offset_anchor(s: &mut ComputedStyle, v: &str) {
    if let Some(anchor) = crate::types::motion::parse_offset_anchor(v) { s.update_motion(|motion| motion.anchor = anchor); }
}
fn apply_offset_position(s: &mut ComputedStyle, v: &str) {
    if let Some(position) = crate::types::motion::parse_offset_position(v) { s.update_motion(|motion| motion.position = position); }
}
/// `offset: [<position>? [<path> [<distance> || <rotate>]?]?]! [/ <anchor>]?`;
/// omitted longhands reset.
fn apply_offset(s: &mut ComputedStyle, v: &str) {
    let Some(parts) = crate::types::motion::parse_offset_shorthand(v) else { return; };
    s.offset_path = parts.path_source;
    let mut motion = crate::types::MotionStyle::default();
    motion.path = parts.path;
    motion.position = parts.position;
    motion.distance = parts.distance;
    (motion.rotate_auto, motion.rotate_deg) = parts.rotate;
    motion.anchor = parts.anchor;
    s.update_motion(|current| *current = motion);
}
/// Copies every motion longhand; the record holds them together.
fn copy_offset(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_offset_path(d, s);
    copy_offset_distance(d, s);
    copy_offset_rotate(d, s);
    copy_offset_anchor(d, s);
    copy_offset_position(d, s);
}
fn copy_offset_distance(d: &mut ComputedStyle, s: &ComputedStyle) {
    let value = s.motion().map_or(CssLength::Zero, |motion| motion.distance.clone());
    d.update_motion(|motion| motion.distance = value);
}
fn copy_offset_rotate(d: &mut ComputedStyle, s: &ComputedStyle) {
    let value = s.motion().map_or((true, 0.0), |motion| (motion.rotate_auto, motion.rotate_deg));
    d.update_motion(|motion| (motion.rotate_auto, motion.rotate_deg) = value);
}
fn copy_offset_anchor(d: &mut ComputedStyle, s: &ComputedStyle) {
    let value = s.motion().and_then(|motion| motion.anchor.clone());
    d.update_motion(|motion| motion.anchor = value);
}
fn copy_offset_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    let value = s.motion().map_or(crate::types::OffsetPosition::Normal, |motion| motion.position.clone());
    d.update_motion(|motion| motion.position = value);
}
/// The `clip-path` basic-shape and `path()` grammar, for `offset-path`.
pub(crate) fn apply_clip_path_shape(s: &mut ComputedStyle, v: &str) -> bool {
    apply_clip_path_checked(s, v)
}
fn apply_field_sizing(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.field_sizing, v, &["fixed", "content"]);
}
fn apply_slider_orientation(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::SliderOrientation::parse(v)
        && s.rare().slider_orientation != value
    {
        s.rare_mut().slider_orientation = value;
    }
}

fn copy_slider_orientation(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().slider_orientation != s.rare().slider_orientation {
        d.rare_mut().slider_orientation = s.rare().slider_orientation;
    }
}

/// css-ui-4 §7.1 `appearance`: `none | auto | <compat-auto> | <compat-special>`.
pub(crate) const APPEARANCE_KEYWORDS: &[&str] = &[
    "none", "auto",
    // <compat-auto>
    "searchfield", "textarea", "checkbox", "radio", "menulist", "listbox", "meter", "progress-bar", "button",
    // <compat-special>
    "textfield", "menulist-button",
];

fn apply_appearance(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.appearance, v, APPEARANCE_KEYWORDS);
}

fn copy_scroll_behavior(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_behavior = s.scroll_behavior;
}
fn copy_overflow_anchor(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_anchor = s.overflow_anchor.clone();
}
fn copy_overflow_clip_margin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_clip_margin = s.overflow_clip_margin.clone();
    if d.rare().overflow_clip_margin_sides != s.rare().overflow_clip_margin_sides {
        d.rare_mut().overflow_clip_margin_sides = s.rare().overflow_clip_margin_sides.clone();
    }
}
fn copy_overscroll_behavior_x(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overscroll_behavior_x = s.overscroll_behavior_x;
}
fn copy_overscroll_behavior_y(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overscroll_behavior_y = s.overscroll_behavior_y;
}
fn copy_isolation(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.isolation = s.effects.isolation;
}
fn copy_mix_blend_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.effects.mix_blend_mode = s.effects.mix_blend_mode;
}
fn copy_interpolate_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.interpolate_size.clone_from(&s.text.interpolate_size);
}
fn copy_margin_trim(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.margin_trim = s.margin_trim.clone();
}
fn apply_anchor_scope(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::anchor::parse_anchor_scope(v) else { return; };
    let value = if value == "none" { crate::types::AnchorText::NONE } else { crate::types::AnchorText::new(value) };
    if s.rare().anchor_scope != value { s.rare_mut().anchor_scope = value; }
}
fn copy_anchor_scope(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().anchor_scope != s.rare().anchor_scope {
        d.rare_mut().anchor_scope = s.rare().anchor_scope.clone();
    }
}
fn copy_anchor_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.anchor_name = s.anchor_name.clone();
    super::tree_scope::copy_slot(d, s, super::tree_scope::ANCHOR_NAME);
}
fn apply_position_area(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_eq(v, "none") {
        if !s.rare().position_area.is_none() { s.rare_mut().position_area = crate::types::AnchorText::NONE; }
    } else if let Some(keywords) = super::anchor::parse_position_area(v) {
        s.rare_mut().position_area = crate::types::AnchorText::new(super::anchor::serialize_position_area(&keywords));
    }
}
fn apply_position_try_fallbacks(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_eq(v, "none") {
        if !s.rare().position_try_fallbacks.is_none() {
            s.rare_mut().position_try_fallbacks = crate::types::AnchorText::NONE;
        }
    } else if let Some(options) = super::anchor::parse_try_fallbacks(v) {
        s.rare_mut().position_try_fallbacks = crate::types::AnchorText::new(super::anchor::serialize_try_fallbacks(&options));
    }
}
fn copy_position_try_fallbacks(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().position_try_fallbacks != s.rare().position_try_fallbacks {
        d.rare_mut().position_try_fallbacks = s.rare().position_try_fallbacks.clone();
    }
}
fn apply_position_try_order(s: &mut ComputedStyle, v: &str) {
    if let Some(order) = crate::types::PositionTryOrder::parse(v) {
        if s.rare().position_try_order != order { s.rare_mut().position_try_order = order; }
    }
}
/// The initial `anchors-visible` is stored as none, so only other values
/// count towards the anchor-positioning gate.
fn apply_position_visibility(s: &mut ComputedStyle, v: &str) {
    let Some(flags) = super::anchor::parse_position_visibility(v) else { return; };
    let value = if flags == super::anchor::ANCHORS_VISIBLE { crate::types::AnchorText::NONE } else {
        crate::types::AnchorText::new(super::anchor::serialize_position_visibility(flags).to_owned())
    };
    if s.rare().position_visibility != value { s.rare_mut().position_visibility = value; }
}
fn copy_position_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().position_visibility != s.rare().position_visibility {
        d.rare_mut().position_visibility = s.rare().position_visibility.clone();
    }
}
fn copy_position_try_order(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().position_try_order != s.rare().position_try_order {
        d.rare_mut().position_try_order = s.rare().position_try_order;
    }
}
/// `position-try: <'position-try-order'>? <'position-try-fallbacks'>`.
fn apply_position_try(s: &mut ComputedStyle, v: &str) {
    let Some((order, fallbacks)) = super::anchor::split_position_try(v) else { return; };
    apply_position_try_order(s, order.as_css_str());
    apply_position_try_fallbacks(s, fallbacks);
}
fn copy_position_area(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().position_area != s.rare().position_area {
        d.rare_mut().position_area = s.rare().position_area.clone();
    }
}
fn copy_position_anchor(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.position_anchor = s.position_anchor.clone();
    super::tree_scope::copy_slot(d, s, super::tree_scope::POSITION_ANCHOR);
}
fn apply_view_transition_class(s: &mut ComputedStyle, v: &str) {
    let Some(classes) = super::view_transition::parse_class_value(v) else { return };
    let value = (!classes.is_empty()).then_some(crate::types::ViewTransitionClasses(classes));
    s.edit_view_transition_values(|values| values.classes = value);
    super::tree_scope::clear_slot(s, super::tree_scope::VIEW_TRANSITION_CLASS);
}
fn copy_view_transition_class(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().view_transition_class() != s.rare().view_transition_class() {
        d.edit_view_transition_values(|values| values.classes = s.rare().view_transition_class().cloned());
    }
    super::tree_scope::copy_slot(d, s, super::tree_scope::VIEW_TRANSITION_CLASS);
}
fn apply_view_transition_scope(s: &mut ComputedStyle, value: &str) {
    if let Some(scope_all) = super::view_transition::parse_scope_value(value) {
        s.edit_view_transition_values(|values| values.scope_all = scope_all);
    }
}
fn copy_view_transition_scope(d: &mut ComputedStyle, s: &ComputedStyle) {
    let scope_all = s.rare().view_transition_scope_all();
    if d.rare().view_transition_scope_all() != scope_all {
        d.edit_view_transition_values(|values| values.scope_all = scope_all);
    }
}
fn apply_view_transition_group(s: &mut ComputedStyle, value: &str) {
    if let Some(group) = super::view_transition::parse_group_value(value) {
        s.edit_view_transition_values(|values| {
            values.group = group;
            values.group_raw_scope = 0;
        });
    }
}
fn copy_view_transition_group(d: &mut ComputedStyle, s: &ComputedStyle) {
    let group = s.rare().view_transition_group().clone();
    let raw_scope = s.rare().view_transition_values.as_deref().map_or(0, |values| values.group_raw_scope);
    d.edit_view_transition_values(|values| {
        values.group = group;
        values.group_raw_scope = raw_scope;
    });
}
fn copy_view_transition_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.view_transition_name = s.view_transition_name.clone();
    super::tree_scope::copy_slot(d, s, super::tree_scope::VIEW_TRANSITION_NAME);
}
fn copy_animation_timeline(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.animation_timeline = s.animation_timeline.clone();
}
fn copy_scroll_timeline(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_timeline = s.scroll_timeline.clone();
}

// ── Scroll-driven animation ranges and timelines (scroll-animations-1) ──

fn set_animation_range(s: &mut ComputedStyle, starts: Option<String>, ends: Option<String>) {
    let current = s.rare().animation_range.as_deref().cloned()
        .unwrap_or_else(|| ("normal".to_owned(), "normal".to_owned()));
    let next = (starts.unwrap_or(current.0), ends.unwrap_or(current.1));
    let value = (next.0 != "normal" || next.1 != "normal").then(|| Box::new(next));
    if s.rare().animation_range != value { s.rare_mut().animation_range = value; }
}
fn apply_animation_range(s: &mut ComputedStyle, v: &str) {
    let Some((starts, ends)) = crate::types::parse_animation_range(v) else { return; };
    set_animation_range(s, Some(crate::types::serialize_range_list(&starts, false)),
        Some(crate::types::serialize_range_list(&ends, true)));
}
fn apply_animation_range_start(s: &mut ComputedStyle, v: &str) {
    let Some(starts) = crate::types::TimelineRangeEdge::parse_list(v) else { return; };
    set_animation_range(s, Some(crate::types::serialize_range_list(&starts, false)), None);
}
fn apply_animation_range_end(s: &mut ComputedStyle, v: &str) {
    let Some(ends) = crate::types::TimelineRangeEdge::parse_list(v) else { return; };
    set_animation_range(s, None, Some(crate::types::serialize_range_list(&ends, true)));
}
fn copy_animation_range(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().animation_range != s.rare().animation_range {
        d.rare_mut().animation_range = s.rare().animation_range.clone();
    }
}
fn copy_animation_range_start(d: &mut ComputedStyle, s: &ComputedStyle) {
    let starts = s.rare().animation_range.as_deref().map_or("normal".to_owned(), |range| range.0.clone());
    set_animation_range(d, Some(starts), None);
}
fn copy_animation_range_end(d: &mut ComputedStyle, s: &ComputedStyle) {
    let ends = s.rare().animation_range.as_deref().map_or("normal".to_owned(), |range| range.1.clone());
    set_animation_range(d, None, Some(ends));
}

/// `scroll-timeline` entries as (name, axis) pairs.
fn scroll_timeline_entries(s: &ComputedStyle) -> Vec<(String, String)> {
    if s.scroll_timeline.eq_ignore_ascii_case("none") { return vec![("none".to_owned(), "block".to_owned())]; }
    crate::css::split_top_level_commas(&s.scroll_timeline).into_iter().map(|entry| {
        let mut words = entry.split_ascii_whitespace();
        (words.next().unwrap_or("none").to_owned(), words.next().unwrap_or("block").to_ascii_lowercase())
    }).collect()
}
fn set_scroll_timeline_entries(s: &mut ComputedStyle, entries: Vec<(String, String)>) {
    let value = entries.iter().map(|(name, axis)| if axis == "block" { name.clone() } else { format!("{name} {axis}") })
        .collect::<Vec<_>>().join(", ");
    if s.scroll_timeline != value { s.scroll_timeline = value; }
}
pub(crate) fn serialize_scroll_timeline_part(s: &ComputedStyle, axis: bool) -> String {
    scroll_timeline_entries(s).into_iter().map(|(name, value)| if axis { value } else { name })
        .collect::<Vec<_>>().join(", ")
}
fn apply_scroll_timeline_name(s: &mut ComputedStyle, v: &str) {
    let Some(names) = crate::types::parse_view_timeline_names(v) else { return; };
    let axes: Vec<String> = scroll_timeline_entries(s).into_iter().map(|(_, axis)| axis).collect();
    let entries = names.into_iter().enumerate().map(|(index, name)|
        (name.unwrap_or_else(|| "none".to_owned()), axes[index % axes.len()].clone())).collect();
    set_scroll_timeline_entries(s, entries);
}
fn apply_scroll_timeline_axis(s: &mut ComputedStyle, v: &str) {
    if crate::types::parse_timeline_axes(v).is_none() { return; }
    let axes: Vec<String> = crate::css::split_top_level_commas(v).into_iter().map(|axis| axis.trim().to_ascii_lowercase()).collect();
    let entries = scroll_timeline_entries(s).into_iter().enumerate()
        .map(|(index, (name, _))| (name, axes[index % axes.len()].clone())).collect();
    set_scroll_timeline_entries(s, entries);
}
fn copy_scroll_timeline_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    let names: Vec<String> = scroll_timeline_entries(s).into_iter().map(|(name, _)| name).collect();
    apply_scroll_timeline_name(d, &names.join(", "));
}
fn copy_scroll_timeline_axis(d: &mut ComputedStyle, s: &ComputedStyle) {
    apply_scroll_timeline_axis(d, &serialize_scroll_timeline_part(s, true));
}

pub(crate) fn view_timeline_entries(s: &ComputedStyle) -> Vec<crate::types::ViewTimelineEntry> {
    s.rare().view_timeline.as_deref().and_then(crate::types::parse_view_timeline).unwrap_or_else(||
        vec![crate::types::ViewTimelineEntry { name: None, axis: Default::default(), inset: [None, None] }])
}
fn set_view_timeline(s: &mut ComputedStyle, entries: &[crate::types::ViewTimelineEntry]) {
    let serialized = crate::types::serialize_view_timeline(entries);
    let value = (serialized != "none").then(|| serialized.into_boxed_str());
    if s.rare().view_timeline != value { s.rare_mut().view_timeline = value; }
}
fn apply_view_timeline(s: &mut ComputedStyle, v: &str) {
    if let Some(entries) = crate::types::parse_view_timeline(v) { set_view_timeline(s, &entries); }
}
fn apply_view_timeline_name(s: &mut ComputedStyle, v: &str) {
    let Some(names) = crate::types::parse_view_timeline_names(v) else { return; };
    let entries = crate::types::with_view_timeline_part(&view_timeline_entries(s), Some(names), None, None);
    set_view_timeline(s, &entries);
}
fn apply_view_timeline_axis(s: &mut ComputedStyle, v: &str) {
    let Some(axes) = crate::types::parse_timeline_axes(v) else { return; };
    let entries = crate::types::with_view_timeline_part(&view_timeline_entries(s), None, Some(axes), None);
    set_view_timeline(s, &entries);
}
fn apply_view_timeline_inset(s: &mut ComputedStyle, v: &str) {
    let Some(insets) = crate::types::parse_view_timeline_insets(v) else { return; };
    let entries = crate::types::with_view_timeline_part(&view_timeline_entries(s), None, None, Some(insets));
    set_view_timeline(s, &entries);
}
fn copy_view_timeline(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().view_timeline != s.rare().view_timeline {
        d.rare_mut().view_timeline = s.rare().view_timeline.clone();
    }
}
fn copy_view_timeline_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    let names = view_timeline_entries(s).into_iter().map(|entry| entry.name).collect();
    let entries = crate::types::with_view_timeline_part(&view_timeline_entries(d), Some(names), None, None);
    set_view_timeline(d, &entries);
}
fn copy_view_timeline_axis(d: &mut ComputedStyle, s: &ComputedStyle) {
    let axes = view_timeline_entries(s).into_iter().map(|entry| entry.axis).collect();
    let entries = crate::types::with_view_timeline_part(&view_timeline_entries(d), None, Some(axes), None);
    set_view_timeline(d, &entries);
}
fn copy_view_timeline_inset(d: &mut ComputedStyle, s: &ComputedStyle) {
    let insets = view_timeline_entries(s).into_iter().map(|entry| entry.inset).collect();
    let entries = crate::types::with_view_timeline_part(&view_timeline_entries(d), None, None, Some(insets));
    set_view_timeline(d, &entries);
}

fn apply_timeline_scope(s: &mut ComputedStyle, v: &str) {
    if !crate::types::timeline_scope_valid(v) { return; }
    let v = v.trim();
    let value = (!v.eq_ignore_ascii_case("none")).then(|| {
        if v.eq_ignore_ascii_case("all") { "all".into() } else {
            crate::css::split_top_level_commas(v).into_iter().map(str::trim).collect::<Vec<_>>().join(", ").into_boxed_str()
        }
    });
    if s.rare().timeline_scope != value { s.rare_mut().timeline_scope = value; }
}
fn copy_timeline_scope(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().timeline_scope != s.rare().timeline_scope {
        d.rare_mut().timeline_scope = s.rare().timeline_scope.clone();
    }
}
fn copy_offset_path(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.offset_path = s.offset_path.clone();
    let path = s.motion().map_or(crate::types::OffsetPath::None, |motion| motion.path.clone());
    d.update_motion(|motion| motion.path = path);
}
fn copy_field_sizing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.field_sizing = s.field_sizing.clone();
}
fn copy_appearance(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.appearance = s.appearance.clone();
}
fn copy_forced_color_adjust(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.forced_color_adjust.clone_from(&s.text.forced_color_adjust);
}

fn apply_color_scheme(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value == "normal"
        || value == "light"
        || value == "dark"
        || value == "light dark"
        || value == "dark light"
        || value == "only light"
        || value == "only dark"
    {
        s.text.color_scheme = value.to_string();
    }
}

fn copy_color_scheme(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text.color_scheme.clone_from(&s.text.color_scheme);
}

fn apply_forced_color_adjust(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if matches!(value, "auto" | "none" | "preserve-parent-color") {
        s.text.forced_color_adjust = value.to_string();
    }
}

// ── Containment ─────────────────────────────────────────────────────────────

fn apply_contain(s: &mut ComputedStyle, v: &str) {
    let value = v.trim().to_ascii_lowercase();
    let tokens: Vec<_> = value.split_ascii_whitespace().collect();
    let (size, inline_size, layout, style, paint, serialized) = match tokens.as_slice() {
        ["none"] => (false, false, false, false, false, String::new()),
        ["strict"] => (true, false, true, true, true, value.clone()),
        ["content"] => (false, false, true, true, true, value.clone()),
        [] => return,
        _ => {
            let mut seen = std::collections::HashSet::new();
            for token in &tokens {
                if !matches!(
                    *token,
                    "size" | "inline-size" | "layout" | "style" | "paint"
                ) || !seen.insert(*token)
                {
                    return;
                }
            }
            if seen.contains("size") && seen.contains("inline-size") {
                return;
            }
            let ordered: Vec<_> = ["size", "inline-size", "layout", "style", "paint"]
                .into_iter()
                .filter(|token| seen.contains(token))
                .collect();
            (
                seen.contains("size"),
                seen.contains("inline-size"),
                seen.contains("layout"),
                seen.contains("style"),
                seen.contains("paint"),
                ordered.join(" "),
            )
        }
    };
    s.box_.contain_size = size;
    s.box_.contain_inline_size = inline_size;
    s.box_.contain_layout = layout;
    s.box_.contain_style = style;
    s.box_.contain_paint = paint;
    if !serialized.is_empty() || !s.rare().contain.is_empty() {
        s.rare_mut().contain = serialized;
    }
}

fn copy_contain(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.contain_layout = s.box_.contain_layout;
    d.box_.contain_paint = s.box_.contain_paint;
    d.box_.contain_size = s.box_.contain_size;
    d.box_.contain_inline_size = s.box_.contain_inline_size;
    d.box_.contain_style = s.box_.contain_style;
    if !s.rare().contain.is_empty() || !d.rare().contain.is_empty() {
        d.rare_mut().contain = s.rare().contain.clone();
    }
}

fn apply_content_visibility(s: &mut ComputedStyle, v: &str) {
    s.box_.content_visibility = match v.trim() {
        "visible" => ContentVisibility::Visible,
        "auto" => ContentVisibility::Auto,
        "hidden" => ContentVisibility::Hidden,
        _ => return,
    };
}

fn copy_content_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_.content_visibility = s.box_.content_visibility;
}

fn apply_contain_intrinsic_size(s: &mut ComputedStyle, v: &str) {
    let _ = apply_contain_intrinsic_declaration(s, PropertyId::ContainIntrinsicSize, v);
}

pub(crate) fn apply_contain_intrinsic_declaration(
    s: &mut ComputedStyle,
    id: PropertyId,
    v: &str,
) -> Option<bool> {
    let axis = match id {
        PropertyId::ContainIntrinsicWidth => LogicalSizeAxis::Width,
        PropertyId::ContainIntrinsicHeight => LogicalSizeAxis::Height,
        PropertyId::ContainIntrinsicInlineSize => LogicalSizeAxis::Inline,
        PropertyId::ContainIntrinsicBlockSize => LogicalSizeAxis::Block,
        PropertyId::ContainIntrinsicSize => {
            let Some([(width, width_auto), (height, height_auto)]) =
                super::value_parse::parse_contain_intrinsic_size(v)
            else {
                return Some(false);
            };
            set_contain_intrinsic_axis(s, LogicalSizeAxis::Width, width, width_auto);
            set_contain_intrinsic_axis(s, LogicalSizeAxis::Height, height, height_auto);
            return Some(true);
        }
        _ => return None,
    };
    Some(apply_contain_intrinsic_axis(s, v, axis))
}

pub(crate) fn contain_intrinsic_axis(
    s: &ComputedStyle,
    axis: LogicalSizeAxis,
) -> (&CssLength, bool) {
    if axis.is_width(s.text.writing_mode) {
        (
            &s.box_.contain_intrinsic_width,
            s.rare().contain_intrinsic_width_auto,
        )
    } else {
        (
            &s.box_.contain_intrinsic_height,
            s.rare().contain_intrinsic_height_auto,
        )
    }
}

pub(crate) fn set_contain_intrinsic_axis(
    s: &mut ComputedStyle,
    axis: LogicalSizeAxis,
    length: CssLength,
    auto: bool,
) {
    if axis.is_width(s.text.writing_mode) {
        s.box_.contain_intrinsic_width = length;
        if s.rare().contain_intrinsic_width_auto != auto {
            s.rare_mut().contain_intrinsic_width_auto = auto;
        }
    } else {
        s.box_.contain_intrinsic_height = length;
        if s.rare().contain_intrinsic_height_auto != auto {
            s.rare_mut().contain_intrinsic_height_auto = auto;
        }
    }
}

fn apply_contain_intrinsic_axis(s: &mut ComputedStyle, value: &str, axis: LogicalSizeAxis) -> bool {
    let Some((length, auto)) = super::value_parse::parse_contain_intrinsic_axis(value) else {
        return false;
    };
    if matches!(axis, LogicalSizeAxis::Inline | LogicalSizeAxis::Block) {
        s.rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::ContainIntrinsicSize(axis, length, auto));
    } else {
        set_contain_intrinsic_axis(s, axis, length, auto);
    }
    true
}

fn copy_contain_intrinsic_axis(d: &mut ComputedStyle, s: &ComputedStyle, axis: LogicalSizeAxis) {
    let (length, auto) = contain_intrinsic_axis(s, axis);
    if matches!(axis, LogicalSizeAxis::Inline | LogicalSizeAxis::Block) {
        d.rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::ContainIntrinsicSize(
                axis,
                length.clone(),
                auto,
            ));
    } else {
        set_contain_intrinsic_axis(d, axis, length.clone(), auto);
    }
}

fn apply_contain_intrinsic_width(s: &mut ComputedStyle, v: &str) {
    apply_contain_intrinsic_axis(s, v, LogicalSizeAxis::Width);
}
fn apply_contain_intrinsic_height(s: &mut ComputedStyle, v: &str) {
    apply_contain_intrinsic_axis(s, v, LogicalSizeAxis::Height);
}
fn apply_contain_intrinsic_inline_size(s: &mut ComputedStyle, v: &str) {
    apply_contain_intrinsic_axis(s, v, LogicalSizeAxis::Inline);
}
fn apply_contain_intrinsic_block_size(s: &mut ComputedStyle, v: &str) {
    apply_contain_intrinsic_axis(s, v, LogicalSizeAxis::Block);
}
fn copy_contain_intrinsic_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_contain_intrinsic_axis(d, s, LogicalSizeAxis::Width);
}
fn copy_contain_intrinsic_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_contain_intrinsic_axis(d, s, LogicalSizeAxis::Height);
}
fn copy_contain_intrinsic_inline_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_contain_intrinsic_axis(d, s, LogicalSizeAxis::Inline);
}
fn copy_contain_intrinsic_block_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    copy_contain_intrinsic_axis(d, s, LogicalSizeAxis::Block);
}

// ── Scroll snap ─────────────────────────────────────────────────────────────

fn apply_scroll_snap_type(s: &mut ComputedStyle, v: &str) {
    let mut words = super::syntax::split_component_values(v).into_iter();
    let axis = match words.next().unwrap_or("none") {
        "x" => ScrollSnapAxis::X,
        "y" => ScrollSnapAxis::Y,
        "both" => ScrollSnapAxis::Both,
        "block" => ScrollSnapAxis::Block,
        "inline" => ScrollSnapAxis::Inline,
        _ => ScrollSnapAxis::None,
    };
    let mandatory = matches!(words.next().unwrap_or("proximity"), "mandatory");
    s.scroll_snap_type = ScrollSnapType { axis, mandatory };
}
fn apply_scroll_snap_align(s: &mut ComputedStyle, v: &str) {
    let parse = |word| match word {
        "none" => Some(ScrollSnapAlignValue::None),
        "start" => Some(ScrollSnapAlignValue::Start),
        "end" => Some(ScrollSnapAlignValue::End),
        "center" => Some(ScrollSnapAlignValue::Center),
        _ => None,
    };
    let mut words = super::syntax::split_component_values(v).into_iter();
    let Some(block) = words.next().and_then(parse) else {
        return;
    };
    let inline = words.next().map(parse);
    if words.next().is_some() {
        return;
    }
    s.scroll_snap_align = match inline {
        Some(Some(inline)) => ScrollSnapAlign::two(block, inline),
        Some(None) => return,
        None => match block {
            ScrollSnapAlignValue::None => ScrollSnapAlign::None,
            ScrollSnapAlignValue::Start => ScrollSnapAlign::Start,
            ScrollSnapAlignValue::End => ScrollSnapAlign::End,
            ScrollSnapAlignValue::Center => ScrollSnapAlign::Center,
        },
    };
}
fn apply_scroll_snap_stop(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.scroll_snap_stop, v, &["normal", "always"]);
}
fn apply_scroll_padding(s: &mut ComputedStyle, v: &str) {
    let Some([top, right, bottom, left]) = super::scroll_spacing::shorthand(v, true) else { return; };
    s.scroll_padding_top = top;
    s.scroll_padding_right = right;
    s.scroll_padding_bottom = bottom;
    s.scroll_padding_left = left;
}
fn apply_scroll_padding_top(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::padding(v) { s.scroll_padding_top = value; }
}
fn apply_scroll_padding_right(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::padding(v) { s.scroll_padding_right = value; }
}
fn apply_scroll_padding_bottom(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::padding(v) { s.scroll_padding_bottom = value; }
}
fn apply_scroll_padding_left(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::padding(v) { s.scroll_padding_left = value; }
}
fn apply_scroll_margin(s: &mut ComputedStyle, v: &str) {
    let Some([top, right, bottom, left]) = super::scroll_spacing::shorthand(v, false) else { return; };
    s.scroll_margin_top = top;
    s.scroll_margin_right = right;
    s.scroll_margin_bottom = bottom;
    s.scroll_margin_left = left;
}
fn apply_scroll_margin_top(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::margin(v) { s.scroll_margin_top = value; }
}
fn apply_scroll_margin_right(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::margin(v) { s.scroll_margin_right = value; }
}
fn apply_scroll_margin_bottom(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::margin(v) { s.scroll_margin_bottom = value; }
}
fn apply_scroll_margin_left(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::scroll_spacing::margin(v) { s.scroll_margin_left = value; }
}

fn copy_scroll_snap_type(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_snap_type = s.scroll_snap_type;
}
fn copy_scroll_snap_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_snap_align = s.scroll_snap_align;
}
fn copy_scroll_snap_stop(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_snap_stop = s.scroll_snap_stop.clone();
}
fn copy_scroll_padding_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_padding_top = s.scroll_padding_top.clone();
}
fn copy_scroll_padding_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_padding_right = s.scroll_padding_right.clone();
}
fn copy_scroll_padding_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_padding_bottom = s.scroll_padding_bottom.clone();
}
fn copy_scroll_padding_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_padding_left = s.scroll_padding_left.clone();
}
fn copy_scroll_margin_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_margin_top = s.scroll_margin_top.clone();
}
fn copy_scroll_margin_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_margin_right = s.scroll_margin_right.clone();
}
fn copy_scroll_margin_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_margin_bottom = s.scroll_margin_bottom.clone();
}
fn copy_scroll_margin_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_margin_left = s.scroll_margin_left.clone();
}

// ── Logical properties ──────────────────────────────────────────────────────

// ── Flow-relative box properties ────────────────────────────────────────────
//
// ⛔ RECORDED, not mapped. Which physical side `inline-start` names depends on
// the element's COMPUTED `direction` and `writing-mode`, so mapping here read
// whatever those held mid-cascade: `margin-inline-start` ignored `direction`
// outright (Tailwind's `ms-*`/`me-*` mirrored wrongly on every RTL page), and
// `inset-inline-start` answered differently depending on whether `direction`
// was declared above or below it. `finalize_logical` replays these in order,
// once, with the final values.
fn apply_scroll_padding_block_start(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollPaddingBlockStart, v, true);
}
fn apply_scroll_padding_block_end(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollPaddingBlockEnd, v, true);
}
fn apply_scroll_padding_block(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note_pair(s, LogicalSlot::ScrollPaddingBlockStart,
        LogicalSlot::ScrollPaddingBlockEnd, v, true);
}
fn apply_scroll_padding_inline_start(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollPaddingInlineStart, v, true);
}
fn apply_scroll_padding_inline_end(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollPaddingInlineEnd, v, true);
}
fn apply_scroll_padding_inline(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note_pair(s, LogicalSlot::ScrollPaddingInlineStart,
        LogicalSlot::ScrollPaddingInlineEnd, v, true);
}
fn apply_scroll_margin_block_start(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollMarginBlockStart, v, false);
}
fn apply_scroll_margin_block_end(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollMarginBlockEnd, v, false);
}
fn apply_scroll_margin_block(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note_pair(s, LogicalSlot::ScrollMarginBlockStart,
        LogicalSlot::ScrollMarginBlockEnd, v, false);
}
fn apply_scroll_margin_inline_start(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollMarginInlineStart, v, false);
}
fn apply_scroll_margin_inline_end(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note(s, LogicalSlot::ScrollMarginInlineEnd, v, false);
}
fn apply_scroll_margin_inline(s: &mut ComputedStyle, v: &str) {
    super::scroll_spacing::note_pair(s, LogicalSlot::ScrollMarginInlineStart,
        LogicalSlot::ScrollMarginInlineEnd, v, false);
}

fn note_logical(s: &mut ComputedStyle, slot: LogicalSlot, v: &str) {
    let sizing = match slot {
        LogicalSlot::InlineSize => Some(PropertyId::InlineSize),
        LogicalSlot::BlockSize => Some(PropertyId::BlockSize),
        LogicalSlot::MinInlineSize => Some(PropertyId::MinInlineSize),
        LogicalSlot::MinBlockSize => Some(PropertyId::MinBlockSize),
        LogicalSlot::MaxInlineSize => Some(PropertyId::MaxInlineSize),
        LogicalSlot::MaxBlockSize => Some(PropertyId::MaxBlockSize),
        _ => None,
    };
    let inset = matches!(slot, LogicalSlot::InsetBlockStart | LogicalSlot::InsetBlockEnd
        | LogicalSlot::InsetInlineStart | LogicalSlot::InsetInlineEnd);
    let other = || if inset {
        super::anchor::parse_inset(v)
    } else if super::anchor::mentions_anchor(v) {
        super::anchor::parse(v, super::anchor::AnchorContext::Margin).unwrap_or(CssLength::Zero)
    } else {
        parse_length(v)
    };
    let Some(l) = sizing.map_or_else(|| Some(other()),
        |id| super::value_parse::parse_sizing_length(id, v)) else { return; };
    s.rare_mut()
        .logical_declarations
        .push(LogicalDeclaration::Length(slot, l));
}
fn note_logical_pair(s: &mut ComputedStyle, start: LogicalSlot, end: LogicalSlot, v: &str) {
    let parts = split_top_level_whitespace(v);
    if parts.is_empty() || parts.len() > 2 {
        return;
    }
    note_logical(s, start, parts[0]);
    note_logical(s, end, parts.get(1).copied().unwrap_or(parts[0]));
}
fn apply_margin_block(s: &mut ComputedStyle, v: &str) {
    note_logical_pair(
        s,
        LogicalSlot::MarginBlockStart,
        LogicalSlot::MarginBlockEnd,
        v,
    );
}
fn apply_margin_block_start(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MarginBlockStart, v);
}
fn apply_margin_block_end(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MarginBlockEnd, v);
}
fn apply_margin_inline(s: &mut ComputedStyle, v: &str) {
    note_logical_pair(
        s,
        LogicalSlot::MarginInlineStart,
        LogicalSlot::MarginInlineEnd,
        v,
    );
}
fn apply_margin_inline_start(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MarginInlineStart, v);
}
fn apply_margin_inline_end(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MarginInlineEnd, v);
}
fn apply_padding_block(s: &mut ComputedStyle, v: &str) {
    note_logical_pair(
        s,
        LogicalSlot::PaddingBlockStart,
        LogicalSlot::PaddingBlockEnd,
        v,
    );
}
fn apply_padding_block_start(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::PaddingBlockStart, v);
}
fn apply_padding_block_end(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::PaddingBlockEnd, v);
}
fn apply_padding_inline(s: &mut ComputedStyle, v: &str) {
    note_logical_pair(
        s,
        LogicalSlot::PaddingInlineStart,
        LogicalSlot::PaddingInlineEnd,
        v,
    );
}
fn apply_padding_inline_start(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::PaddingInlineStart, v);
}
fn apply_padding_inline_end(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::PaddingInlineEnd, v);
}

fn note_logical_border(
    s: &mut ComputedStyle,
    slot: LogicalBorderSlot,
    width: Option<CssLength>,
    style: Option<BorderStyle>,
    color: Option<Color>,
    current_color: bool,
) {
    s.rare_mut()
        .logical_declarations
        .push(LogicalDeclaration::Border(LogicalBorderValue {
            slot,
            width,
            style,
            color,
            current_color,
        }));
}

fn note_logical_border_width(s: &mut ComputedStyle, slot: LogicalBorderSlot, v: &str) {
    note_logical_border(s, slot, Some(parse_length(v)), None, None, false);
}

fn note_logical_border_style(s: &mut ComputedStyle, slot: LogicalBorderSlot, v: &str) {
    note_logical_border(
        s,
        slot,
        None,
        Some(super::parse_border_style(v)),
        None,
        false,
    );
}

fn note_logical_border_color(s: &mut ComputedStyle, slot: LogicalBorderSlot, v: &str) {
    if super::syntax::keyword_eq(v, "currentcolor") {
        note_logical_border(s, slot, None, None, None, true);
    } else if let Some(color) = parse_color(v) {
        note_logical_border(s, slot, None, None, Some(color), false);
    }
}

fn note_logical_border_shorthand(s: &mut ComputedStyle, slot: LogicalBorderSlot, v: &str) {
    let mut width = super::apply::initial_border_width();
    let mut style = BorderStyle::None;
    let mut color = Color::BLACK;
    super::apply_border_side_shorthand(v, &mut width, &mut style, &mut color);
    let current_color = !super::syntax::split_component_tokens(v)
        .iter()
        .any(|token| !super::syntax::keyword_eq(token, "currentcolor") && parse_color(token).is_some());
    note_logical_border(
        s,
        slot,
        Some(width),
        Some(style),
        Some(color),
        current_color,
    );
}

fn apply_logical_border_pair(s: &mut ComputedStyle, v: &str, id: PropertyId) {
    if super::value_parse::border_declaration_valid(id, v) != Some(true) {
        return;
    }
    let parts = super::syntax::split_component_tokens(v);
    let longhands = get(id).longhands;
    super::apply::apply_property_by_id_str(s, longhands[0], parts[0]);
    super::apply::apply_property_by_id_str(
        s,
        longhands[1],
        parts.get(1).copied().unwrap_or(parts[0]),
    );
}

fn apply_border_block_width(s: &mut ComputedStyle, v: &str) {
    apply_logical_border_pair(s, v, PropertyId::BorderBlockWidth);
}
fn apply_border_inline_width(s: &mut ComputedStyle, v: &str) {
    apply_logical_border_pair(s, v, PropertyId::BorderInlineWidth);
}
fn apply_border_block_style(s: &mut ComputedStyle, v: &str) {
    apply_logical_border_pair(s, v, PropertyId::BorderBlockStyle);
}
fn apply_border_inline_style(s: &mut ComputedStyle, v: &str) {
    apply_logical_border_pair(s, v, PropertyId::BorderInlineStyle);
}
fn apply_border_block_color(s: &mut ComputedStyle, v: &str) {
    apply_logical_border_pair(s, v, PropertyId::BorderBlockColor);
}
fn apply_border_inline_color(s: &mut ComputedStyle, v: &str) {
    apply_logical_border_pair(s, v, PropertyId::BorderInlineColor);
}

fn apply_border_inline_start(s: &mut ComputedStyle, v: &str) {
    note_logical_border_shorthand(s, LogicalBorderSlot::InlineStart, v);
}
fn apply_border_inline_end(s: &mut ComputedStyle, v: &str) {
    note_logical_border_shorthand(s, LogicalBorderSlot::InlineEnd, v);
}
fn apply_border_block_start(s: &mut ComputedStyle, v: &str) {
    note_logical_border_shorthand(s, LogicalBorderSlot::BlockStart, v);
}
fn apply_border_block_end(s: &mut ComputedStyle, v: &str) {
    note_logical_border_shorthand(s, LogicalBorderSlot::BlockEnd, v);
}
fn apply_border_inline(s: &mut ComputedStyle, v: &str) {
    apply_border_inline_start(s, v);
    apply_border_inline_end(s, v);
}
fn apply_border_block(s: &mut ComputedStyle, v: &str) {
    apply_border_block_start(s, v);
    apply_border_block_end(s, v);
}
fn apply_border_inline_start_width(s: &mut ComputedStyle, v: &str) {
    note_logical_border_width(s, LogicalBorderSlot::InlineStart, v);
}
fn apply_border_inline_end_width(s: &mut ComputedStyle, v: &str) {
    note_logical_border_width(s, LogicalBorderSlot::InlineEnd, v);
}
fn apply_border_block_start_width(s: &mut ComputedStyle, v: &str) {
    note_logical_border_width(s, LogicalBorderSlot::BlockStart, v);
}
fn apply_border_block_end_width(s: &mut ComputedStyle, v: &str) {
    note_logical_border_width(s, LogicalBorderSlot::BlockEnd, v);
}
fn apply_border_inline_start_style(s: &mut ComputedStyle, v: &str) {
    note_logical_border_style(s, LogicalBorderSlot::InlineStart, v);
}
fn apply_border_inline_end_style(s: &mut ComputedStyle, v: &str) {
    note_logical_border_style(s, LogicalBorderSlot::InlineEnd, v);
}
fn apply_border_block_start_style(s: &mut ComputedStyle, v: &str) {
    note_logical_border_style(s, LogicalBorderSlot::BlockStart, v);
}
fn apply_border_block_end_style(s: &mut ComputedStyle, v: &str) {
    note_logical_border_style(s, LogicalBorderSlot::BlockEnd, v);
}
fn apply_border_inline_start_color(s: &mut ComputedStyle, v: &str) {
    note_logical_border_color(s, LogicalBorderSlot::InlineStart, v);
}
fn apply_border_inline_end_color(s: &mut ComputedStyle, v: &str) {
    note_logical_border_color(s, LogicalBorderSlot::InlineEnd, v);
}
fn apply_border_block_start_color(s: &mut ComputedStyle, v: &str) {
    note_logical_border_color(s, LogicalBorderSlot::BlockStart, v);
}
fn apply_border_block_end_color(s: &mut ComputedStyle, v: &str) {
    note_logical_border_color(s, LogicalBorderSlot::BlockEnd, v);
}

fn apply_inset_block_start(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::InsetBlockStart, v);
}
fn apply_inset_block_end(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::InsetBlockEnd, v);
}
fn apply_inset_inline_start(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::InsetInlineStart, v);
}
fn apply_inset_inline_end(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::InsetInlineEnd, v);
}
fn apply_inline_size(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::InlineSize, v);
}
fn apply_block_size(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::BlockSize, v);
}
fn apply_min_inline_size(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MinInlineSize, v);
}
fn apply_min_block_size(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MinBlockSize, v);
}
fn apply_max_inline_size(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MaxInlineSize, v);
}
fn apply_max_block_size(s: &mut ComputedStyle, v: &str) {
    note_logical(s, LogicalSlot::MaxBlockSize, v);
}
fn apply_inset(s: &mut ComputedStyle, v: &str) {
    let box_ = &mut *s.box_;
    super::apply_shorthand_4(
        v,
        &mut box_.top,
        &mut box_.right,
        &mut box_.bottom,
        &mut box_.left,
        super::anchor::parse_inset,
    );
}
fn apply_inset_block(s: &mut ComputedStyle, v: &str) {
    note_logical_pair(
        s,
        LogicalSlot::InsetBlockStart,
        LogicalSlot::InsetBlockEnd,
        v,
    );
}
fn apply_inset_inline(s: &mut ComputedStyle, v: &str) {
    note_logical_pair(
        s,
        LogicalSlot::InsetInlineStart,
        LogicalSlot::InsetInlineEnd,
        v,
    );
}

// ── Place shorthands ────────────────────────────────────────────────────────

fn apply_place_self(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::PlaceSelf, v);
}
fn apply_place_items(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::PlaceItems, v);
}
fn apply_place_content(s: &mut ComputedStyle, v: &str) {
    apply_box_alignment(s, PropertyId::PlaceContent, v);
}

// ── Accent color ────────────────────────────────────────────────────────────


// ── SVG 2 geometry properties ───────────────────────────────────────────────

/// The SVG 2 geometry property names, in `RareStyle::svg_geometry` slot order.
pub(crate) const SVG_GEOMETRY_NAMES: [&str; 7] = ["x", "y", "cx", "cy", "r", "rx", "ry"];

/// SVG 2 §geometry properties: `x`/`y`/`cx`/`cy` take `<length-percentage>`,
/// `r` a nonnegative one, `rx`/`ry` also `auto`.
pub(crate) fn svg_geometry_value_valid(name: &str, value: &str) -> bool {
    let v = value.trim();
    match name {
        "x" | "y" | "cx" | "cy" => super::supports::length(v, true, true),
        "r" => super::supports::length(v, true, false),
        "rx" | "ry" => v.eq_ignore_ascii_case("auto") || super::supports::length(v, true, false),
        _ => false,
    }
}

fn apply_svg_geometry(s: &mut ComputedStyle, slot: usize, v: &str) {
    if !svg_geometry_value_valid(SVG_GEOMETRY_NAMES[slot], v) { return; }
    let value = v.trim();
    if s.rare().svg_geometry[slot].as_deref() == Some(value) { return; }
    s.rare_mut().svg_geometry[slot] = Some(value.into());
}

fn copy_svg_geometry(d: &mut ComputedStyle, s: &ComputedStyle, slot: usize) {
    if d.rare().svg_geometry[slot] != s.rare().svg_geometry[slot] {
        d.rare_mut().svg_geometry[slot] = s.rare().svg_geometry[slot].clone();
    }
}
fn apply_svg_geometry_x(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 0, v); }
fn copy_svg_geometry_x(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 0); }
fn apply_svg_geometry_y(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 1, v); }
fn copy_svg_geometry_y(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 1); }
fn apply_svg_geometry_cx(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 2, v); }
fn copy_svg_geometry_cx(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 2); }
fn apply_svg_geometry_cy(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 3, v); }
fn copy_svg_geometry_cy(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 3); }
fn apply_svg_geometry_r(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 4, v); }
fn copy_svg_geometry_r(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 4); }
fn apply_svg_geometry_rx(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 5, v); }
fn copy_svg_geometry_rx(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 5); }
fn apply_svg_geometry_ry(s: &mut ComputedStyle, v: &str) { apply_svg_geometry(s, 6, v); }
fn copy_svg_geometry_ry(d: &mut ComputedStyle, s: &ComputedStyle) { copy_svg_geometry(d, s, 6); }

fn apply_mask_type(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::SvgMaskType::parse(v)
        && s.rare().svg_mask_type != value {
        s.rare_mut().svg_mask_type = value;
    }
}

/// SVG 2 §VectorEffects `vector-effect: none | non-scaling-stroke` (the
/// keywords Chrome 155 implements; the other SVG 2 effects are invalid
/// here, as there). Stored as a flag on the rare group.
fn apply_vector_effect(s: &mut ComputedStyle, v: &str) {
    let value = match v.trim() {
        v if v.eq_ignore_ascii_case("none") => false,
        v if v.eq_ignore_ascii_case("non-scaling-stroke") => true,
        _ => return,
    };
    if s.rare().svg_non_scaling_stroke != value {
        s.rare_mut().svg_non_scaling_stroke = value;
    }
}

fn copy_vector_effect(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_non_scaling_stroke != s.rare().svg_non_scaling_stroke {
        d.rare_mut().svg_non_scaling_stroke = s.rare().svg_non_scaling_stroke;
    }
}

fn copy_mask_type(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().svg_mask_type != s.rare().svg_mask_type {
        d.rare_mut().svg_mask_type = s.rare().svg_mask_type;
    }
}

fn apply_box_decoration_break(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::BoxDecorationBreak::parse(v)
        && s.rare().box_decoration_break != value
    {
        s.rare_mut().box_decoration_break = value;
    }
}

fn copy_box_decoration_break(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().box_decoration_break != s.rare().box_decoration_break {
        d.rare_mut().box_decoration_break = s.rare().box_decoration_break;
    }
}

fn apply_touch_action(s: &mut ComputedStyle, v: &str) {
    if let Some(action) = crate::types::TouchAction::parse(v)
        && s.rare().touch_action != action
    { s.rare_mut().touch_action = action; }
}

fn copy_touch_action(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().touch_action != s.rare().touch_action {
        d.rare_mut().touch_action = s.rare().touch_action;
    }
}

fn apply_image_rendering(s: &mut ComputedStyle, v: &str) {
    if let Some(mode) = crate::types::ImageRendering::parse(v)
        && s.rare().image_rendering != mode
    { s.rare_mut().image_rendering = mode; }
}

fn copy_image_rendering(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().image_rendering != s.rare().image_rendering {
        d.rare_mut().image_rendering = s.rare().image_rendering;
    }
}

fn apply_image_orientation(s: &mut ComputedStyle, v: &str) {
    let none = if super::syntax::keyword_eq(v, "none") { true }
        else if super::syntax::keyword_eq(v, "from-image") { false }
        else { return };
    if s.rare().image_orientation_none != none { s.rare_mut().image_orientation_none = none; }
}

fn copy_image_orientation(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().image_orientation_none != s.rare().image_orientation_none {
        d.rare_mut().image_orientation_none = s.rare().image_orientation_none;
    }
}

fn apply_accent_color(s: &mut ComputedStyle, v: &str) {
    let current = super::syntax::keyword_eq(v, "currentcolor");
    let color = if v.eq_ignore_ascii_case("auto") {
        None
    } else if current {
        Some(Color::BLACK)
    } else if let Some(color) = parse_color(v) {
        Some(color)
    } else {
        return;
    };
    if s.rare().accent_color != color || s.rare().accent_current_color != current {
        let rare = s.rare_mut();
        rare.accent_color = color;
        rare.accent_current_color = current;
    }
}

fn copy_accent_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().accent_color != s.rare().accent_color
        || d.rare().accent_current_color != s.rare().accent_current_color
    {
        let rare = d.rare_mut();
        rare.accent_color = s.rare().accent_color;
        rare.accent_current_color = s.rare().accent_current_color;
    }
}
