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

/// Get the property definition for a PropertyId.
/// Returns a static reference — zero allocation, zero-cost lookup.
/// The compiler optimizes the match to a jump table.
pub fn get(id: PropertyId) -> &'static PropertyDef {
    if let Some(def) = super::fill_stroke::property_def(id) { return def; }
    use PropertyId::*;
    match id {
        PaintOrder => &PropertyDef {
            id: PaintOrder, name: "paint-order", inherited: true,
            apply: super::paint_order::apply, copy: super::paint_order::copy, longhands: &[],
        },
        All => {
            static LONGHANDS: std::sync::LazyLock<Vec<PropertyId>> = std::sync::LazyLock::new(|| {
                super::properties::PROPERTY_IDS.iter().copied().filter(|id| {
                    !matches!(id, PropertyId::All | PropertyId::Unknown | PropertyId::Direction | PropertyId::UnicodeBidi)
                        && get(*id).longhands.is_empty()
                }).collect()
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
        TextDecorationSkipInk => &PropertyDef {
            id: TextDecorationSkipInk,
            name: "text-decoration-skip-ink",
            inherited: true,
            apply: apply_text_decoration_skip_ink,
            copy: copy_text_decoration_skip_ink,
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
            longhands: &[],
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
            inherited: false,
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
        CaretColor => &PropertyDef {
            id: CaretColor,
            name: "caret-color",
            inherited: true,
            apply: apply_caret_color,
            copy: copy_caret_color,
            longhands: &[],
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
        PositionAnchor => &PropertyDef {
            id: PositionAnchor,
            name: "position-anchor",
            inherited: false,
            apply: apply_position_anchor,
            copy: copy_position_anchor,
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
        OffsetPath => &PropertyDef {
            id: OffsetPath,
            name: "offset-path",
            inherited: false,
            apply: apply_offset_path,
            copy: copy_offset_path,
            longhands: &[],
        },

        // ── Break / page-break ──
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
            longhands: &[ColumnCount, ColumnWidth],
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
        ColumnFill => &PropertyDef {
            id: ColumnFill,
            name: "column-fill",
            inherited: false,
            apply: apply_column_fill,
            copy: copy_column_fill,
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
            longhands: &[],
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
        MixBlendMode => &PropertyDef {
            id: MixBlendMode,
            name: "mix-blend-mode",
            inherited: false,
            apply: apply_mix_blend_mode,
            copy: copy_mix_blend_mode,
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
            apply: apply_noop,
            copy: copy_noop,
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
            apply: apply_noop,
            copy: copy_noop,
            longhands: &[],
        },

        // ── Touch / interaction ──
        TouchAction => &PropertyDef {
            id: TouchAction,
            name: "touch-action",
            inherited: false,
            apply: apply_noop,
            copy: copy_noop,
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
    PropertyId::TextTransform,
    PropertyId::TextIndent,
    PropertyId::LetterSpacing,
    PropertyId::WordSpacing,
    PropertyId::WhiteSpace,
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
    PropertyId::FontVariantLigatures,
    PropertyId::FontKerning,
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
    PropertyId::WebkitTextStrokeWidth,
    PropertyId::WebkitTextStrokeColor,
    PropertyId::WebkitTextFillColor,
    PropertyId::TextWrap,
    PropertyId::InterpolateSize,
    PropertyId::ColorScheme,
    PropertyId::ForcedColorAdjust,
    PropertyId::ImageRendering,
    PropertyId::StrokeDasharray,
    PropertyId::StrokeDashoffset,
    PropertyId::ListStyleImage,
    PropertyId::ColorInterpolationFilters,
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
];

pub(crate) fn inherited_property_mask(id: PropertyId) -> u128 {
    const COUNT: usize = PropertyId::Unknown as usize + 1;
    static MASKS: std::sync::LazyLock<[u128; COUNT]> = std::sync::LazyLock::new(|| {
        assert!(INHERITED_IDS.len() <= u128::BITS as usize);
        let mut masks = [0; COUNT];
        for (index, &id) in INHERITED_IDS.iter().enumerate() {
            masks[id as usize] = 1u128 << index;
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

// ═══════════════════════════════════════════════════════════════════════════════
// Apply functions — one per property, extracted from the giant match.
// Each takes `(style, value_str)` and sets the appropriate field.
// ═══════════════════════════════════════════════════════════════════════════════

use super::{parse_color, parse_font_size_checked, parse_length, parse_length_checked};
use crate::types::*;

fn apply_keyword_list(field: &mut String, v: &str, allowed: &[&str]) {
    let value = v.trim();
    if !value.is_empty()
        && value
            .split_whitespace()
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
        s.width = l;
    }
}
fn apply_height(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::Height, v) {
        s.height = l;
    }
}
fn apply_min_width(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MinWidth, v) {
        s.min_width = l;
    }
}
fn apply_min_height(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MinHeight, v) {
        s.min_height = l;
    }
}
fn apply_max_width(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MaxWidth, v) {
        s.max_width = l;
    }
}
fn apply_max_height(s: &mut ComputedStyle, v: &str) {
    if let Some(l) = super::value_parse::parse_sizing_length(PropertyId::MaxHeight, v) {
        s.max_height = l;
    }
}

fn copy_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.width = s.width.clone();
}
fn copy_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.height = s.height.clone();
}
fn copy_min_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.min_width = s.min_width.clone();
}
fn copy_min_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.min_height = s.min_height.clone();
}
fn copy_max_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.max_width = s.max_width.clone();
}
fn copy_max_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.max_height = s.max_height.clone();
}

// ── Margin ──────────────────────────────────────────────────────────────────

fn apply_margin_top(s: &mut ComputedStyle, v: &str) {
    s.margin_top = parse_length(v);
}
fn apply_margin_right(s: &mut ComputedStyle, v: &str) {
    s.margin_right = parse_length(v);
}
fn apply_margin_bottom(s: &mut ComputedStyle, v: &str) {
    s.margin_bottom = parse_length(v);
}
fn apply_margin_left(s: &mut ComputedStyle, v: &str) {
    s.margin_left = parse_length(v);
}

fn apply_margin(s: &mut ComputedStyle, v: &str) {
    super::apply_shorthand_4(
        v,
        &mut s.margin_top,
        &mut s.margin_right,
        &mut s.margin_bottom,
        &mut s.margin_left,
        parse_length,
    );
}

fn copy_margin_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.margin_top = s.margin_top.clone();
}
fn copy_margin_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.margin_right = s.margin_right.clone();
}
fn copy_margin_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.margin_bottom = s.margin_bottom.clone();
}
fn copy_margin_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.margin_left = s.margin_left.clone();
}

// ── Padding ─────────────────────────────────────────────────────────────────

fn apply_padding_top(s: &mut ComputedStyle, v: &str) {
    s.padding_top = parse_length(v);
}
fn apply_padding_right(s: &mut ComputedStyle, v: &str) {
    s.padding_right = parse_length(v);
}
fn apply_padding_bottom(s: &mut ComputedStyle, v: &str) {
    s.padding_bottom = parse_length(v);
}
fn apply_padding_left(s: &mut ComputedStyle, v: &str) {
    s.padding_left = parse_length(v);
}

fn apply_padding(s: &mut ComputedStyle, v: &str) {
    super::apply_shorthand_4(
        v,
        &mut s.padding_top,
        &mut s.padding_right,
        &mut s.padding_bottom,
        &mut s.padding_left,
        parse_length,
    );
}

fn copy_padding_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.padding_top = s.padding_top.clone();
}
fn copy_padding_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.padding_right = s.padding_right.clone();
}
fn copy_padding_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.padding_bottom = s.padding_bottom.clone();
}
fn copy_padding_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.padding_left = s.padding_left.clone();
}

// ── Color / Background ──────────────────────────────────────────────────────

fn apply_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.color = c;
    }
}
fn apply_background_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.background_color = c;
    }
}
pub(super) fn apply_svg_fill(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value.starts_with("url(") {
        s.rare_mut().svg_fill_paint = Some(value.to_string());
    } else if value.eq_ignore_ascii_case("currentColor") {
        s.rare_mut().svg_fill_paint = None;
    } else if value.eq_ignore_ascii_case("none") {
        s.rare_mut().svg_fill_paint = None;
        s.svg_fill = None;
    } else if let Some(c) = parse_color(v) {
        s.rare_mut().svg_fill_paint = None;
        s.svg_fill = Some(c);
    }
}
pub(super) fn apply_svg_stroke(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value.starts_with("url(") {
        s.rare_mut().svg_stroke_paint = Some(value.to_string());
    } else if value.eq_ignore_ascii_case("currentColor") {
        s.rare_mut().svg_stroke_paint = None;
    } else if value.eq_ignore_ascii_case("none") {
        s.rare_mut().svg_stroke_paint = None;
        s.svg_stroke = None;
    } else if let Some(c) = parse_color(v) {
        s.rare_mut().svg_stroke_paint = None;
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
    d.color = s.color;
}
fn copy_background_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.background_color = s.background_color;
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
    d.opacity = s.opacity;
    if d.rare().calculated_opacity.is_some() || s.rare().calculated_opacity.is_some() {
        d.rare_mut().calculated_opacity = s.rare().calculated_opacity.clone();
    }
}

// ── Font ────────────────────────────────────────────────────────────────────

fn apply_font_size(s: &mut ComputedStyle, v: &str) {
    if let Some(size) = parse_font_size_checked(v) {
        s.font_size = size;
    }
}
fn apply_font_family(s: &mut ComputedStyle, v: &str) {
    if let Some(families) = super::font::normalize_font_families(v) {
        s.font_family = families;
    }
}
fn apply_font_weight(s: &mut ComputedStyle, v: &str) {
    let lower = super::font::font_keyword(v).unwrap_or_default();
    s.font_weight = match lower.as_str() {
        "normal" => FontWeight::Normal,
        "bold" => FontWeight::Bold,
        "bolder" => super::font::relative_bolder(s.relative_font_weight_base.unwrap_or(s.font_weight)),
        "lighter" => super::font::relative_lighter(s.relative_font_weight_base.unwrap_or(s.font_weight)),
        _ => super::font::parse_absolute_font_weight(v).unwrap_or(s.font_weight),
    };
}

fn apply_font_style(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::font_face::normalize_font_style(v, false) else {
        return;
    };
    let first = value.split_whitespace().next().unwrap_or(&value);
    s.font_style = match first {
        "italic" => FontStyle::Italic,
        "oblique" => FontStyle::Oblique,
        _ => FontStyle::Normal,
    };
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
    s.small_caps = matches!(parsed.caps.as_str(), "small-caps" | "all-small-caps");
    s.font_variant_ligatures = parsed.ligatures;
    s.font_variant_caps = parsed.caps;
    s.font_variant_alternates = parsed.alternates;
    s.font_variant_numeric = parsed.numeric;
    s.font_variant_east_asian = parsed.east_asian;
    s.font_variant_position = parsed.position;
    s.font_variant_emoji = parsed.emoji;
}
fn apply_font_variant_caps(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::font::parse_font_variant_keyword(v, PropertyId::FontVariantCaps) else { return; };
    s.small_caps = matches!(value.as_str(), "small-caps" | "all-small-caps");
    s.font_variant_caps = value;
}
fn apply_font_variant_alternates(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_alternates(v) {
        s.font_variant_alternates = value;
    }
}
fn apply_font_variant_east_asian(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_groups(v, PropertyId::FontVariantEastAsian)
    {
        s.font_variant_east_asian = value;
    }
}
fn apply_font_variant_emoji(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_keyword(v, PropertyId::FontVariantEmoji) {
        s.font_variant_emoji = value;
    }
}
fn apply_font_variant_ligatures(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_groups(v, PropertyId::FontVariantLigatures)
    {
        s.font_variant_ligatures = value;
    }
}

pub(super) fn parse_font_kerning(v: &str) -> Option<webcanvas::canvas::FontKerning> {
    let keyword = super::syntax::keyword_token(v)?;
    webcanvas::canvas::FontKerning::parse(&keyword.to_ascii_lowercase())
}

fn apply_font_kerning(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = parse_font_kerning(v) {
        s.font_kerning = value;
    }
}

fn copy_font_kerning(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_kerning = s.font_kerning;
}
fn apply_font_variant_numeric(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_groups(v, PropertyId::FontVariantNumeric) {
        s.font_variant_numeric = value;
    }
}
fn apply_font_variant_position(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::font::parse_font_variant_keyword(v, PropertyId::FontVariantPosition) {
        s.font_variant_position = value;
    }
}
fn apply_font_stretch(s: &mut ComputedStyle, v: &str) {
    if let Some(width) = super::font::parse_font_width(v) {
        s.font_stretch = width;
    }
}
fn apply_font_synthesis(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value == "none" {
        s.font_synthesis_weight = false;
        s.font_synthesis_style = FontSynthesisStyle::None;
        s.font_synthesis_small_caps = false;
        s.font_synthesis_position = false;
        return;
    }
    if value == "auto" {
        s.font_synthesis_weight = true;
        s.font_synthesis_style = FontSynthesisStyle::Auto;
        s.font_synthesis_small_caps = true;
        s.font_synthesis_position = true;
        return;
    }

    let mut seen = false;
    let mut weight = false;
    let mut style = false;
    let mut small_caps = false;
    let mut position = false;
    for tok in value.split_whitespace() {
        match tok {
            "weight" => {
                weight = true;
                seen = true;
            }
            "style" => {
                style = true;
                seen = true;
            }
            "small-caps" => {
                small_caps = true;
                seen = true;
            }
            "position" => {
                position = true;
                seen = true;
            }
            _ => return,
        }
    }
    if seen {
        s.font_synthesis_weight = weight;
        s.font_synthesis_style = if style { FontSynthesisStyle::Auto } else { FontSynthesisStyle::None };
        s.font_synthesis_small_caps = small_caps;
        s.font_synthesis_position = position;
    }
}
fn apply_font_synthesis_weight(s: &mut ComputedStyle, v: &str) {
    if let Some(enabled) = parse_font_synthesis_longhand(v) {
        s.font_synthesis_weight = enabled;
    }
}
fn apply_font_synthesis_style(s: &mut ComputedStyle, v: &str) {
    let Some(keyword) = super::syntax::keyword_token(v) else { return; };
    s.font_synthesis_style = match keyword.to_ascii_lowercase().as_str() {
        "auto" => FontSynthesisStyle::Auto,
        "none" => FontSynthesisStyle::None,
        "oblique-only" => FontSynthesisStyle::ObliqueOnly,
        _ => return,
    };
}
fn apply_font_synthesis_small_caps(s: &mut ComputedStyle, v: &str) {
    if let Some(enabled) = parse_font_synthesis_longhand(v) {
        s.font_synthesis_small_caps = enabled;
    }
}
fn apply_font_synthesis_position(s: &mut ComputedStyle, v: &str) {
    if let Some(enabled) = parse_font_synthesis_longhand(v) {
        s.font_synthesis_position = enabled;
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
        s.line_height = height;
    }
}

fn copy_font_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_size = s.font_size.clone();
}
fn copy_font_family(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_family.clone_from(&s.font_family);
}
fn copy_font_weight(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_weight = s.font_weight;
}
fn copy_font_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_style = s.font_style;
}
fn copy_line_height(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.line_height = s.line_height.clone();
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
    d.small_caps = s.small_caps;
    d.font_variant_caps.clone_from(&s.font_variant_caps);
}
fn copy_font_variant_caps(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.small_caps = s.small_caps;
    d.font_variant_caps.clone_from(&s.font_variant_caps);
}
fn copy_font_variant_alternates(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_variant_alternates.clone_from(&s.font_variant_alternates);
}
fn copy_font_variant_east_asian(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_variant_east_asian.clone_from(&s.font_variant_east_asian);
}
fn copy_font_variant_emoji(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_variant_emoji.clone_from(&s.font_variant_emoji);
}
fn copy_font_variant_ligatures(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_variant_ligatures.clone_from(&s.font_variant_ligatures);
}
fn copy_font_variant_numeric(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_variant_numeric.clone_from(&s.font_variant_numeric);
}
fn copy_font_variant_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_variant_position.clone_from(&s.font_variant_position);
}
fn copy_font_stretch(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_stretch = s.font_stretch;
}
fn copy_font_synthesis_weight(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_synthesis_weight = s.font_synthesis_weight;
}
fn copy_font_synthesis_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_synthesis_style = s.font_synthesis_style;
}
fn copy_font_synthesis_small_caps(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_synthesis_small_caps = s.font_synthesis_small_caps;
}
fn copy_font_synthesis_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.font_synthesis_position = s.font_synthesis_position;
}

// ── Text ────────────────────────────────────────────────────────────────────

fn apply_text_align(s: &mut ComputedStyle, v: &str) {
    s.text_align = match v {
        "right" => TextAlign::Right,
        "center" => TextAlign::Center,
        "justify" => TextAlign::Justify,
        "end" => TextAlign::End,
        "start" => TextAlign::Start,
        _ => TextAlign::Left,
    };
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
    s.text_transform = match v {
        "uppercase" => TextTransform::Uppercase,
        "lowercase" => TextTransform::Lowercase,
        "capitalize" => TextTransform::Capitalize,
        "full-width" => TextTransform::FullWidth,
        "full-size-kana" => TextTransform::FullSizeKana,
        "math-auto" => TextTransform::MathAuto,
        _ => TextTransform::None,
    };
}
fn apply_text_indent(s: &mut ComputedStyle, v: &str) {
    s.text_indent = parse_length(v);
}
fn apply_letter_spacing(s: &mut ComputedStyle, v: &str) {
    s.letter_spacing = parse_length(v);
}
fn apply_word_spacing(s: &mut ComputedStyle, v: &str) {
    s.word_spacing = parse_length(v);
}
fn apply_white_space(s: &mut ComputedStyle, v: &str) {
    if let Some(mode) = super::rule::parse_white_space_keyword(v) {
        s.white_space = mode;
    }
}
fn apply_direction(s: &mut ComputedStyle, v: &str) {
    s.direction = match v {
        "rtl" => Direction::RTL,
        _ => Direction::LTR,
    };
}
fn apply_visibility(s: &mut ComputedStyle, v: &str) {
    s.visibility = v != "hidden" && v != "collapse";
}
fn apply_cursor(s: &mut ComputedStyle, v: &str) {
    let keyword = v.split(',').last().unwrap_or(v).trim();
    s.cursor = match keyword {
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
    d.text_align = s.text_align;
}
fn copy_text_transform(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_transform = s.text_transform;
}
fn copy_text_indent(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_indent = s.text_indent.clone();
}
fn copy_letter_spacing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.letter_spacing = s.letter_spacing.clone();
}
fn copy_word_spacing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.word_spacing = s.word_spacing.clone();
}
fn copy_white_space(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.white_space = s.white_space;
}
fn copy_direction(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.direction = s.direction;
}
fn copy_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.visibility = s.visibility;
}
fn copy_cursor(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.cursor = s.cursor;
}

// ── Display & Layout ────────────────────────────────────────────────────────

fn apply_display(s: &mut ComputedStyle, v: &str) {
    s.normal_flow_display = None;
    s.display = match v {
        "none" => Display::None,
        "block" => Display::Block,
        "inline" => Display::Inline,
        "inline-block" => Display::InlineBlock,
        "flex" => Display::Flex,
        "inline-flex" => Display::InlineFlex,
        "-webkit-box" => Display::Block,
        "-webkit-inline-box" => Display::InlineBlock,
        "grid" => Display::Grid,
        "inline-grid" => Display::InlineGrid,
        "table" => Display::Table,
        "table-row" => Display::TableRow,
        "table-cell" => Display::TableCell,
        "table-caption" => Display::TableCaption,
        "table-column" => Display::TableColumn,
        "table-column-group" => Display::TableColumnGroup,
        "table-header-group" => Display::TableHeaderGroup,
        "table-footer-group" => Display::TableFooterGroup,
        "table-row-group" => Display::TableRowGroup,
        "list-item" => Display::ListItem,
        "flow-root" => Display::FlowRoot,
        "contents" => Display::Contents,
        "ruby" => Display::Ruby,
        "ruby-text" => Display::RubyText,
        _ => Display::Inline,
    };
}
fn apply_position(s: &mut ComputedStyle, v: &str) {
    s.position = match v {
        "static" => Position::Static,
        "relative" => Position::Relative,
        "absolute" => Position::Absolute,
        "fixed" => Position::Fixed,
        "sticky" => Position::Sticky,
        _ => Position::Static,
    };
}
fn apply_z_index(s: &mut ComputedStyle, v: &str) {
    if v.eq_ignore_ascii_case("auto") {
        super::apply::apply_integer_value(s, PropertyId::ZIndex, 0);
        s.z_index_is_auto = true;
    } else if let Some(value) = super::calc::parse_integer_value(v) {
        super::apply::apply_css_value(s, PropertyId::ZIndex, &value);
    }
}
fn apply_float(s: &mut ComputedStyle, v: &str) {
    s.float = match v {
        "left" => Float::Left,
        "right" => Float::Right,
        "inline-start" => Float::InlineStart,
        "inline-end" => Float::InlineEnd,
        _ => Float::None,
    };
    // Blockification is settled once, after the whole declaration block, by
    // `finalize_display` — doing it here would depend on declaration order.
}
fn apply_clear(s: &mut ComputedStyle, v: &str) {
    s.clear = match v {
        "left" => Clear::Left,
        "right" => Clear::Right,
        "both" => Clear::Both,
        "inline-start" => Clear::InlineStart,
        "inline-end" => Clear::InlineEnd,
        _ => Clear::None,
    };
}
fn apply_box_sizing(s: &mut ComputedStyle, v: &str) {
    s.box_sizing = match v {
        "border-box" => BoxSizing::BorderBox,
        _ => BoxSizing::ContentBox,
    };
}
fn apply_overflow_x(s: &mut ComputedStyle, v: &str) {
    s.overflow_x = super::parse_overflow(v);
}
fn apply_overflow_y(s: &mut ComputedStyle, v: &str) {
    s.overflow_y = super::parse_overflow(v);
}
fn apply_overflow(s: &mut ComputedStyle, v: &str) {
    let mut parts = v.split_whitespace();
    let first = parts.next().unwrap_or("");
    let second = parts.next();
    if parts.next().is_some() {
        return;
    }
    let ov_x = super::parse_overflow(first);
    let ov_y = second.map(super::parse_overflow).unwrap_or(ov_x);
    s.overflow_x = ov_x;
    s.overflow_y = ov_y;
}

fn copy_display(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.display = s.display;
    d.normal_flow_display = None;
}
fn copy_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.position = s.position;
}
fn copy_z_index(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.z_index = s.z_index;
    d.z_index_is_auto = s.z_index_is_auto;
    if d.rare().calculated_z_index.is_some() || s.rare().calculated_z_index.is_some() {
        d.rare_mut().calculated_z_index = s.rare().calculated_z_index.clone();
    }
}
fn copy_float(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.float = s.float;
}
fn copy_clear(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.clear = s.clear;
}
fn copy_box_sizing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_sizing = s.box_sizing;
}
fn copy_overflow_x(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_x = s.overflow_x;
}
fn copy_overflow_y(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_y = s.overflow_y;
}

// ── Position offsets ────────────────────────────────────────────────────────

fn apply_top(s: &mut ComputedStyle, v: &str) {
    s.top = parse_length(v);
}
fn apply_right(s: &mut ComputedStyle, v: &str) {
    s.right = parse_length(v);
}
fn apply_bottom(s: &mut ComputedStyle, v: &str) {
    s.bottom = parse_length(v);
}
fn apply_left(s: &mut ComputedStyle, v: &str) {
    s.left = parse_length(v);
}

fn copy_top(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.top = s.top.clone();
}
fn copy_right(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.right = s.right.clone();
}
fn copy_bottom(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.bottom = s.bottom.clone();
}
fn copy_left(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.left = s.left.clone();
}

// ── Border ──────────────────────────────────────────────────────────────────

fn apply_border(s: &mut ComputedStyle, v: &str) {
    super::apply::reset_to_initial(s, super::properties::PropertyId::BorderImage);
    reset_border_side(
        &mut s.border_top_width,
        &mut s.border_top_style,
        &mut s.border_top_color,
    );
    reset_border_side(
        &mut s.border_right_width,
        &mut s.border_right_style,
        &mut s.border_right_color,
    );
    reset_border_side(
        &mut s.border_bottom_width,
        &mut s.border_bottom_style,
        &mut s.border_bottom_color,
    );
    reset_border_side(
        &mut s.border_left_width,
        &mut s.border_left_style,
        &mut s.border_left_color,
    );
    super::apply_border_shorthand(s, v);
}
fn reset_border_side(width: &mut CssLength, style: &mut BorderStyle, color: &mut Color) {
    *width = CssLength::Px(3.0);
    *style = BorderStyle::None;
    *color = Color::BLACK;
}
fn apply_border_width(s: &mut ComputedStyle, v: &str) {
    super::apply_shorthand_4(
        v,
        &mut s.border_top_width,
        &mut s.border_right_width,
        &mut s.border_bottom_width,
        &mut s.border_left_width,
        parse_length,
    );
}
fn apply_border_style_sh(s: &mut ComputedStyle, v: &str) {
    let parts = super::syntax::split_component_tokens(v);
    match parts.len() {
        1 => {
            let bs = super::parse_border_style(parts[0]);
            s.border_top_style = bs;
            s.border_right_style = bs;
            s.border_bottom_style = bs;
            s.border_left_style = bs;
        }
        2 => {
            let tb = super::parse_border_style(parts[0]);
            let rl = super::parse_border_style(parts[1]);
            s.border_top_style = tb;
            s.border_bottom_style = tb;
            s.border_right_style = rl;
            s.border_left_style = rl;
        }
        3 => {
            s.border_top_style = super::parse_border_style(parts[0]);
            let rl = super::parse_border_style(parts[1]);
            s.border_right_style = rl;
            s.border_left_style = rl;
            s.border_bottom_style = super::parse_border_style(parts[2]);
        }
        4 => {
            s.border_top_style = super::parse_border_style(parts[0]);
            s.border_right_style = super::parse_border_style(parts[1]);
            s.border_bottom_style = super::parse_border_style(parts[2]);
            s.border_left_style = super::parse_border_style(parts[3]);
        }
        _ => {}
    }
}
fn apply_border_color_sh(s: &mut ComputedStyle, v: &str) {
    let parts = super::syntax::split_component_tokens(v);
    match parts.len() {
        1 => {
            let bc = parse_color(parts[0]).unwrap_or(Color::BLACK);
            s.border_top_color = bc;
            s.border_right_color = bc;
            s.border_bottom_color = bc;
            s.border_left_color = bc;
        }
        2 => {
            let tb = parse_color(parts[0]).unwrap_or(Color::BLACK);
            let rl = parse_color(parts[1]).unwrap_or(Color::BLACK);
            s.border_top_color = tb;
            s.border_bottom_color = tb;
            s.border_right_color = rl;
            s.border_left_color = rl;
        }
        3 => {
            s.border_top_color = parse_color(parts[0]).unwrap_or(Color::BLACK);
            let rl = parse_color(parts[1]).unwrap_or(Color::BLACK);
            s.border_right_color = rl;
            s.border_left_color = rl;
            s.border_bottom_color = parse_color(parts[2]).unwrap_or(Color::BLACK);
        }
        4 => {
            s.border_top_color = parse_color(parts[0]).unwrap_or(Color::BLACK);
            s.border_right_color = parse_color(parts[1]).unwrap_or(Color::BLACK);
            s.border_bottom_color = parse_color(parts[2]).unwrap_or(Color::BLACK);
            s.border_left_color = parse_color(parts[3]).unwrap_or(Color::BLACK);
        }
        _ => {}
    }
}
fn apply_border_top_width(s: &mut ComputedStyle, v: &str) {
    s.border_top_width = parse_length(v);
}
fn apply_border_right_width(s: &mut ComputedStyle, v: &str) {
    s.border_right_width = parse_length(v);
}
fn apply_border_bottom_width(s: &mut ComputedStyle, v: &str) {
    s.border_bottom_width = parse_length(v);
}
fn apply_border_left_width(s: &mut ComputedStyle, v: &str) {
    s.border_left_width = parse_length(v);
}
fn apply_border_top_style(s: &mut ComputedStyle, v: &str) {
    s.border_top_style = super::parse_border_style(v);
}
fn apply_border_right_style(s: &mut ComputedStyle, v: &str) {
    s.border_right_style = super::parse_border_style(v);
}
fn apply_border_bottom_style(s: &mut ComputedStyle, v: &str) {
    s.border_bottom_style = super::parse_border_style(v);
}
fn apply_border_left_style(s: &mut ComputedStyle, v: &str) {
    s.border_left_style = super::parse_border_style(v);
}
fn apply_border_top_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border_top_color = c;
    }
}
fn apply_border_right_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border_right_color = c;
    }
}
fn apply_border_bottom_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border_bottom_color = c;
    }
}
fn apply_border_left_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.border_left_color = c;
    }
}

fn apply_border_top_sh(s: &mut ComputedStyle, v: &str) {
    reset_border_side(
        &mut s.border_top_width,
        &mut s.border_top_style,
        &mut s.border_top_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut s.border_top_width,
        &mut s.border_top_style,
        &mut s.border_top_color,
    );
}
fn apply_border_right_sh(s: &mut ComputedStyle, v: &str) {
    reset_border_side(
        &mut s.border_right_width,
        &mut s.border_right_style,
        &mut s.border_right_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut s.border_right_width,
        &mut s.border_right_style,
        &mut s.border_right_color,
    );
}
fn apply_border_bottom_sh(s: &mut ComputedStyle, v: &str) {
    reset_border_side(
        &mut s.border_bottom_width,
        &mut s.border_bottom_style,
        &mut s.border_bottom_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut s.border_bottom_width,
        &mut s.border_bottom_style,
        &mut s.border_bottom_color,
    );
}
fn apply_border_left_sh(s: &mut ComputedStyle, v: &str) {
    reset_border_side(
        &mut s.border_left_width,
        &mut s.border_left_style,
        &mut s.border_left_color,
    );
    super::apply_border_side_shorthand(
        v,
        &mut s.border_left_width,
        &mut s.border_left_style,
        &mut s.border_left_color,
    );
}

fn copy_border_top_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_top_width = s.border_top_width.clone();
}
fn copy_border_right_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_right_width = s.border_right_width.clone();
}
fn copy_border_bottom_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_bottom_width = s.border_bottom_width.clone();
}
fn copy_border_left_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_left_width = s.border_left_width.clone();
}
fn copy_border_top_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_top_style = s.border_top_style;
}
fn copy_border_right_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_right_style = s.border_right_style;
}
fn copy_border_bottom_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_bottom_style = s.border_bottom_style;
}
fn copy_border_left_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_left_style = s.border_left_style;
}
fn copy_border_top_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_top_color = s.border_top_color;
}
fn copy_border_right_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_right_color = s.border_right_color;
}
fn copy_border_bottom_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_bottom_color = s.border_bottom_color;
}
fn copy_border_left_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_left_color = s.border_left_color;
}

// ── Border radius ───────────────────────────────────────────────────────────

fn apply_border_radius(s: &mut ComputedStyle, v: &str) {
    let (horizontal, vertical) = find_top_level_char(v, '/')
        .map(|index| (&v[..index], &v[index + 1..]))
        .unwrap_or((v, v));
    let [tl, tr, br, bl] = parse_radius_set(horizontal);
    let [tl_y, tr_y, br_y, bl_y] = parse_radius_set(vertical);
    s.border_radius = tl.clone();
    s.border_top_left_radius = tl;
    s.border_top_right_radius = tr;
    s.border_bottom_right_radius = br;
    s.border_bottom_left_radius = bl;
    s.border_top_left_radius_y = tl_y;
    s.border_top_right_radius_y = tr_y;
    s.border_bottom_right_radius_y = br_y;
    s.border_bottom_left_radius_y = bl_y;
}
fn apply_border_top_left_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border_top_left_radius = x;
    s.border_top_left_radius_y = y;
    s.border_radius = s.border_top_left_radius.clone();
}
fn apply_border_top_right_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border_top_right_radius = x;
    s.border_top_right_radius_y = y;
}
fn apply_border_bottom_left_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border_bottom_left_radius = x;
    s.border_bottom_left_radius_y = y;
}
fn apply_border_bottom_right_radius(s: &mut ComputedStyle, v: &str) {
    let (x, y) = parse_radius_pair(v);
    s.border_bottom_right_radius = x;
    s.border_bottom_right_radius_y = y;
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
    d.border_top_left_radius = s.border_top_left_radius.clone();
    d.border_top_left_radius_y = s.border_top_left_radius_y.clone();
    d.border_radius = s.border_radius.clone();
}
fn copy_border_top_right_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_top_right_radius = s.border_top_right_radius.clone();
    d.border_top_right_radius_y = s.border_top_right_radius_y.clone();
}
fn copy_border_bottom_left_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_bottom_left_radius = s.border_bottom_left_radius.clone();
    d.border_bottom_left_radius_y = s.border_bottom_left_radius_y.clone();
}
fn copy_border_bottom_right_radius(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_bottom_right_radius = s.border_bottom_right_radius.clone();
    d.border_bottom_right_radius_y = s.border_bottom_right_radius_y.clone();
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
            crate::types::GradientImage {
                source: value.to_string(),
                image: background_layer_from_style(&style),
            })),
        _ => None,
    };
    if gradient.is_some() || s.rare().border_image_gradient.is_some() {
        s.rare_mut().border_image_gradient = gradient;
    }
    s.border_image_source = source.to_string();
}

pub(crate) fn border_image_gradient(s: &ComputedStyle)
    -> Option<std::borrow::Cow<'_, crate::types::GradientImage>>
{
    if let Some(gradient) = s.rare().border_image_gradient.as_deref()
        .filter(|gradient| gradient.source == s.border_image_source)
    {
        return Some(std::borrow::Cow::Borrowed(gradient));
    }
    // Public style fields can be assigned directly by embedders.
    let ParsedBackgroundImage::Gradient(style) =
        parse_background_image_layer(&s.border_image_source)? else { return None; };
    Some(std::borrow::Cow::Owned(crate::types::GradientImage {
        source: s.border_image_source.clone(),
        image: background_layer_from_style(&style),
    }))
}

fn apply_border_image_slice(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let tokens = split_top_level_whitespace(value);
    if valid_border_image_slice_tokens(&tokens) {
        s.border_image_slice = canonical_border_image_tokens(&tokens);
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
        && numbers.clone().all(|token| valid_border_image_slice(token))
}

fn apply_border_image_width(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let tokens = split_top_level_whitespace(value);
    if (1..=4).contains(&tokens.len()) && tokens.iter().all(|token| valid_border_image_width(token))
    {
        s.border_image_width = canonical_border_image_tokens(&tokens);
    }
}

fn apply_border_image_outset(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    let tokens = split_top_level_whitespace(value);
    if (1..=4).contains(&tokens.len())
        && tokens.iter().all(|token| valid_border_image_outset(token))
    {
        s.border_image_outset = value.to_string();
    }
}

fn apply_border_image_repeat(s: &mut ComputedStyle, v: &str) {
    let tokens = split_top_level_whitespace(v);
    if (1..=2).contains(&tokens.len())
        && tokens
            .iter()
            .all(|token| is_border_image_repeat_keyword(token))
    {
        s.border_image_repeat = canonical_border_image_tokens(&tokens);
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
    s.border_image_slice = if parsed.slices.is_empty() {
        "100%".to_string()
    } else {
        canonical_border_image_tokens(&parsed.slices)
    };
    s.border_image_width = if parsed.widths.is_empty() {
        "1".to_string()
    } else {
        canonical_border_image_tokens(&parsed.widths)
    };
    s.border_image_outset = if parsed.outsets.is_empty() {
        "0".to_string()
    } else {
        parsed.outsets.join(" ")
    };
    s.border_image_repeat = if parsed.repeats.is_empty() {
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
    d.border_image_source = s.border_image_source.clone();
    if s.rare().border_image_gradient.is_some() || d.rare().border_image_gradient.is_some() {
        d.rare_mut().border_image_gradient = s.rare().border_image_gradient.clone();
    }
}
fn copy_border_image_slice(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_image_slice = s.border_image_slice.clone();
}
fn copy_border_image_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_image_width = s.border_image_width.clone();
}
fn copy_border_image_outset(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_image_outset = s.border_image_outset.clone();
}
fn copy_border_image_repeat(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_image_repeat = s.border_image_repeat.clone();
}

// ── Table ───────────────────────────────────────────────────────────────────

fn apply_border_collapse(s: &mut ComputedStyle, v: &str) {
    s.border_collapse = v == "collapse";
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
        s.caption_side = side;
    }
}
fn apply_empty_cells(s: &mut ComputedStyle, v: &str) {
    s.empty_cells_hide = v == "hide";
}
fn apply_table_layout(s: &mut ComputedStyle, v: &str) {
    s.table_layout_fixed = v == "fixed";
}

fn copy_border_collapse(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.border_collapse = s.border_collapse;
}
fn copy_border_spacing(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::table_spacing::copy(d, s);
}
fn copy_caption_side(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.caption_side = s.caption_side;
}
fn copy_empty_cells(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.empty_cells_hide = s.empty_cells_hide;
}
fn copy_table_layout(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.table_layout_fixed = s.table_layout_fixed;
}

// ── Vertical align ──────────────────────────────────────────────────────────

fn apply_vertical_align(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_vertical_align_checked(v) {
        s.vertical_align = value;
    }
}
fn copy_vertical_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.vertical_align = s.vertical_align.clone();
}

// ── Text decoration ─────────────────────────────────────────────────────────

fn apply_text_decoration(s: &mut ComputedStyle, v: &str) {
    if let Some(parsed) = super::value_parse::parse_text_decoration(v) {
        apply_prepared_text_decoration(s, &parsed);
    }
}
pub(crate) fn apply_prepared_text_decoration(s: &mut ComputedStyle, parsed: &super::value_parse::PreparedTextDecoration) {
    s.text_decoration = parsed.line;
    s.text_decoration_style = parsed.style;
    s.text_decoration_color = parsed.color;
    super::value_parse::set_decoration_thickness(s, parsed.thickness.clone(), parsed.from_font);
    super::apply::note_current_color(s, PropertyId::TextDecorationColor,
        if parsed.color.is_none() { "currentcolor" } else { "" });
}
fn apply_text_decoration_line(s: &mut ComputedStyle, v: &str) {
    if let Some(line) = super::value_parse::parse_decoration_line(v) { s.text_decoration = line; }
}
fn apply_text_decoration_color(s: &mut ComputedStyle, v: &str) {
    if super::syntax::keyword_eq(v, "currentcolor") { s.text_decoration_color = None; }
    else if let Some(color) = parse_color(v) { s.text_decoration_color = Some(color); }
}
fn apply_text_decoration_style_fn(s: &mut ComputedStyle, v: &str) {
    if let Some(style) = super::value_parse::parse_decoration_style(v) { s.text_decoration_style = style; }
}
fn apply_text_decoration_thickness(s: &mut ComputedStyle, v: &str) {
    if let Some(thickness) = super::value_parse::parse_decoration_thickness(v) {
        super::value_parse::set_decoration_thickness(s, thickness, super::syntax::keyword_eq(v, "from-font"));
    }
}
fn apply_text_decoration_skip_ink(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.text_decoration_skip_ink, v, &["auto", "none", "all"]);
}
fn copy_text_decoration(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_decoration = s.text_decoration;
    d.text_decoration_color = s.text_decoration_color;
    d.text_decoration_style = s.text_decoration_style;
    super::value_parse::set_decoration_thickness(d, s.text_decoration_thickness.clone(), s.rare().text_decoration_from_font);
    super::apply::note_current_color(d, PropertyId::TextDecorationColor, "");
    if d.rare().text_decoration_current_color != s.rare().text_decoration_current_color {
        d.rare_mut().text_decoration_current_color = s.rare().text_decoration_current_color;
    }
}
fn apply_text_emphasis(s: &mut ComputedStyle, v: &str) {
    s.text_emphasis_style = String::from("none");
    s.text_emphasis_color = None;
    let mut rest = v.trim().to_string();
    if let Some(start) = rest.find("rgb(").or_else(|| rest.find("rgba(")) {
        if let Some(end) = rest[start..].find(')') {
            let color_text = &rest[start..start + end + 1];
            s.text_emphasis_color = parse_color(color_text);
            rest.replace_range(start..start + end + 1, " ");
        }
    }
    let mut style_tokens = Vec::new();
    for token in rest.split_whitespace() {
        if let Some(color) = parse_color(token) {
            s.text_emphasis_color = Some(color);
        } else {
            style_tokens.push(token);
        }
    }
    if !style_tokens.is_empty() {
        apply_text_emphasis_style(s, &style_tokens.join(" "));
    }
}
fn apply_text_emphasis_style(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value == "none"
        || value == "filled"
        || value == "open"
        || value == "dot"
        || value == "circle"
        || value == "double-circle"
        || value == "triangle"
        || value == "sesame"
        || value.starts_with('"')
        || value.starts_with('\'')
        || value.split_whitespace().all(|tok| {
            matches!(
                tok,
                "filled" | "open" | "dot" | "circle" | "double-circle" | "triangle" | "sesame"
            )
        })
    {
        s.text_emphasis_style = value.to_string();
    }
}
fn apply_text_emphasis_color(s: &mut ComputedStyle, v: &str) {
    s.text_emphasis_color = parse_color(v);
}
fn apply_text_emphasis_position(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.text_emphasis_position,
        v,
        &["over", "under", "right", "left"],
    );
}
fn apply_text_underline_offset(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_box_length(
        v, super::value_parse::BoxLengthGrammar::Offset,
    ) {
        s.text_underline_offset = value;
    }
}
fn apply_text_underline_position(s: &mut ComputedStyle, v: &str) {
    if let Some(position) = parse_text_underline_position(v) {
        s.text_underline_position = position;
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
    s.text_overflow = value;
}
fn apply_text_wrap(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.text_wrap,
        v,
        &["wrap", "nowrap", "balance", "pretty", "stable"],
    );
    // CSS Text 4 split wrapping out from the older `white-space` shorthand.
    // Layout still models the effective wrap mode through `white_space`, so
    // bridge the modern property here. This keeps Tailwind's `text-nowrap`
    // from measuring as min-content and then painting over adjacent items.
    match v {
        "nowrap" => s.white_space = WhiteSpace::Nowrap,
        "wrap" | "balance" | "pretty" | "stable" if s.white_space == WhiteSpace::Nowrap => {
            s.white_space = WhiteSpace::Normal;
        }
        _ => {}
    }
}
fn apply_text_shadow(s: &mut ComputedStyle, v: &str) {
    super::shadow::apply_text_shadows(s, v);
}

fn copy_text_decoration_line(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_decoration = s.text_decoration;
}
fn copy_text_decoration_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_decoration_color = s.text_decoration_color;
    super::apply::note_current_color(d, PropertyId::TextDecorationColor, "");
    if d.rare().text_decoration_current_color != s.rare().text_decoration_current_color {
        d.rare_mut().text_decoration_current_color = s.rare().text_decoration_current_color;
    }
}
fn copy_text_decoration_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_decoration_style = s.text_decoration_style;
}
fn copy_text_decoration_thickness(d: &mut ComputedStyle, s: &ComputedStyle) {
    super::value_parse::set_decoration_thickness(d, s.text_decoration_thickness.clone(), s.rare().text_decoration_from_font);
}
fn copy_text_decoration_skip_ink(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_decoration_skip_ink.clone_from(&s.text_decoration_skip_ink);
}
fn copy_text_emphasis_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_emphasis_style.clone_from(&s.text_emphasis_style);
}
fn copy_text_emphasis_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_emphasis_color = s.text_emphasis_color;
}
fn copy_text_emphasis_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_emphasis_position.clone_from(&s.text_emphasis_position);
}
fn copy_text_underline_offset(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_underline_offset = s.text_underline_offset.clone();
}
pub(crate) fn finalize_underline_offset(s: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    super::calc::compute_length_percentage_live_viewport(&mut s.text_underline_offset, resolve);
}
fn copy_text_underline_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_underline_position = s.text_underline_position;
}
fn copy_text_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_wrap.clone_from(&s.text_wrap);
}
fn copy_text_overflow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_overflow = s.text_overflow.clone();
}
fn copy_text_shadow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_shadow = s.text_shadow.clone();
    if d.rare.is_some() || s.rare().text_shadow_values.is_some() {
        d.rare_mut().text_shadow_values = s.rare().text_shadow_values.clone();
    }
}

// ── Word / overflow-wrap ────────────────────────────────────────────────────

fn apply_word_break(s: &mut ComputedStyle, v: &str) {
    s.word_break = match v {
        "break-all" => WordBreak::BreakAll,
        "keep-all" => WordBreak::KeepAll,
        "break-word" => WordBreak::BreakWord,
        _ => WordBreak::Normal,
    };
}
fn apply_overflow_wrap(s: &mut ComputedStyle, v: &str) {
    s.overflow_wrap = match v {
        "break-word" => OverflowWrap::BreakWord,
        "anywhere" => OverflowWrap::Anywhere,
        _ => OverflowWrap::Normal,
    };
}

fn copy_word_break(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.word_break = s.word_break;
}
fn copy_overflow_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_wrap = s.overflow_wrap;
}

// ── List style ──────────────────────────────────────────────────────────────

fn apply_list_style_type(s: &mut ComputedStyle, v: &str) {
    let Some(value) = super::value_parse::parse_list_style_type(v) else { return; };
    let super::value_parse::ParsedListStyleType::Identifier(value) = value else {
        if let super::value_parse::ParsedListStyleType::String(text) = value {
            s.list_style_type = ListStyleType::String;
            s.custom_list_style_type = text;
        }
        return;
    };
    let keyword = value.to_ascii_lowercase();
    s.custom_list_style_type.clear();
    if let Some((name, _)) = crate::css::predefined_numeric_counter(&keyword) {
        s.list_style_type = ListStyleType::Numeric(name);
        return;
    }
    s.list_style_type = match keyword.as_str() {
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
            s.custom_list_style_type = value.into_owned();
            ListStyleType::None
        }
    };
}
fn apply_list_style_position(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_list_style_position(v) {
        s.list_style_position = value;
    }
}
fn apply_list_style_image(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_list_style_image(v) {
        s.list_style_image = value;
    }
}
fn apply_list_style(s: &mut ComputedStyle, v: &str) {
    let Some((marker, position, image)) = super::value_parse::parse_list_style(v) else { return; };
    apply_list_style_type(s, &marker);
    s.list_style_position = position;
    s.list_style_image = image;
}

fn copy_list_style_type(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.list_style_type = s.list_style_type;
    d.custom_list_style_type = s.custom_list_style_type.clone();
}
fn copy_list_style_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.list_style_position = s.list_style_position;
}
fn copy_list_style_image(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.list_style_image = s.list_style_image.clone();
}

// ── Flexbox ─────────────────────────────────────────────────────────────────

fn apply_flex_direction(s: &mut ComputedStyle, v: &str) {
    s.flex_direction = match v {
        "row-reverse" => FlexDirection::RowReverse,
        "column" => FlexDirection::Column,
        "column-reverse" => FlexDirection::ColumnReverse,
        _ => FlexDirection::Row,
    };
}
fn apply_flex_wrap(s: &mut ComputedStyle, v: &str) {
    s.flex_wrap = match v {
        "wrap" => FlexWrap::Wrap,
        "wrap-reverse" => FlexWrap::WrapReverse,
        _ => FlexWrap::Nowrap,
    };
}
fn apply_flex_grow(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_nonnegative_number(v) {
        s.flex_grow = value;
    }
}
fn apply_flex_shrink(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_nonnegative_number(v) {
        s.flex_shrink = value;
    }
}
fn apply_flex_basis(s: &mut ComputedStyle, v: &str) {
    if let Some(basis) = super::value_parse::parse_flex_basis(v) {
        s.flex_basis = basis;
    }
}
fn apply_order(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::calc::parse_integer_value(v) {
        super::apply::apply_css_value(s, PropertyId::Order, &value);
    }
}

fn apply_flex(s: &mut ComputedStyle, v: &str) {
    let Some((grow, shrink, basis)) = super::value_parse::parse_flex(v) else { return; };
    s.flex_grow = grow;
    s.flex_shrink = shrink;
    s.flex_basis = basis;
}
fn apply_flex_flow(s: &mut ComputedStyle, v: &str) {
    let Some((direction, wrap)) = super::value_parse::parse_flex_flow(v) else { return; };
    s.flex_direction = direction;
    s.flex_wrap = wrap;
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
    s.row_gap = row.clone();
    s.column_gap = col;
    s.gap = row;
}
fn apply_row_gap(s: &mut ComputedStyle, v: &str) {
    s.row_gap = parse_length(v);
}
fn apply_column_gap(s: &mut ComputedStyle, v: &str) {
    s.column_gap = parse_length(v);
}

fn copy_flex_direction(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.flex_direction = s.flex_direction;
}
fn copy_flex_wrap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.flex_wrap = s.flex_wrap;
}
fn copy_flex_grow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.flex_grow = s.flex_grow;
}
fn copy_flex_shrink(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.flex_shrink = s.flex_shrink;
}
fn copy_flex_basis(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.flex_basis = s.flex_basis.clone();
}
fn copy_order(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.order = s.order;
    if d.rare().calculated_order.is_some() || s.rare().calculated_order.is_some() {
        d.rare_mut().calculated_order = s.rare().calculated_order.clone();
    }
}
fn copy_justify_content(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.justify_content = s.justify_content;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::JustifyContent);
}
fn copy_align_items(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.align_items = s.align_items;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::AlignItems);
}
fn copy_align_self(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.align_self = s.align_self;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::AlignSelf);
}
fn copy_align_content(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.align_content = s.align_content;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::AlignContent);
}
fn copy_justify_items(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.justify_items = s.justify_items;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::JustifyItems);
}
fn copy_justify_self(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.justify_self = s.justify_self;
    super::box_alignment::copy_metadata(d, s, super::box_alignment::AlignmentProperty::JustifySelf);
}
fn copy_row_gap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.row_gap = s.row_gap.clone();
    d.gap = s.gap.clone();
}
fn copy_column_gap(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_gap = s.column_gap.clone();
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
    if tracks.first().map(|t| t.is_subgrid()).unwrap_or(false) {
        s.subgrid_columns = true;
        s.rare_mut().grid_template_columns = Vec::new();
    } else {
        s.subgrid_columns = false;
        s.rare_mut().grid_template_columns = tracks;
    }
    s.grid_col_line_names = parsed.line_names;
}
fn apply_grid_template_rows(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = super::grid_parse::parse_track_list_checked(v) else { return; };
    apply_grid_template_rows_parsed(s, parsed);
}
fn apply_grid_template_rows_parsed(s: &mut ComputedStyle, parsed: super::grid_parse::ParsedTrackList) {
    let tracks = parsed.tracks;
    if tracks.first().map(|t| t.is_subgrid()).unwrap_or(false) {
        s.subgrid_rows = true;
        s.rare_mut().grid_template_rows = Vec::new();
    } else {
        s.subgrid_rows = false;
        s.rare_mut().grid_template_rows = tracks;
    }
    s.grid_row_line_names = parsed.line_names;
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
    s.grid_auto_columns = first;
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
    s.grid_auto_rows = first;
    if tracks.len() > 0 || !s.rare().grid_auto_rows_tail.is_empty() {
        s.rare_mut().grid_auto_rows_tail = tracks.collect();
    }
}
fn apply_grid_auto_flow(s: &mut ComputedStyle, v: &str) {
    if let Some(flow) = parse_grid_auto_flow(v) {
        s.grid_auto_flow = flow;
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
    if let Some(slash) = v.find('/') {
        let (sv, sn) = super::parse_grid_line_named(v[..slash].trim());
        let (ev, en) = super::parse_grid_line_named(v[slash + 1..].trim());
        s.grid_column_start = sv;
        s.grid_column_end = ev;
        s.grid_column_start_name = sn;
        s.grid_column_end_name = en;
    } else {
        let (val, name) = super::parse_grid_line_named(v);
        s.grid_column_start = val;
        s.grid_column_end = 0;
        // Only a bare custom-ident is copied to the omitted end (Grid 1 section 8.4).
        s.grid_column_end_name = if name.split_whitespace().count() == 1 {
            name.clone()
        } else {
            String::new()
        };
        s.grid_column_start_name = name;
    }
}
fn apply_grid_row(s: &mut ComputedStyle, v: &str) {
    if let Some(slash) = v.find('/') {
        let (sv, sn) = super::parse_grid_line_named(v[..slash].trim());
        let (ev, en) = super::parse_grid_line_named(v[slash + 1..].trim());
        s.grid_row_start = sv;
        s.grid_row_end = ev;
        s.grid_row_start_name = sn;
        s.grid_row_end_name = en;
    } else {
        let (val, name) = super::parse_grid_line_named(v);
        s.grid_row_start = val;
        s.grid_row_end = 0;
        // Area-edge lookup happens in layout; keep the authored identifier intact.
        s.grid_row_end_name = if name.split_whitespace().count() == 1 {
            name.clone()
        } else {
            String::new()
        };
        s.grid_row_start_name = name;
    }
}
fn apply_grid_column_start(s: &mut ComputedStyle, v: &str) {
    let (val, name) = super::parse_grid_line_named(v);
    s.grid_column_start = val;
    s.grid_column_start_name = name;
}
fn apply_grid_column_end(s: &mut ComputedStyle, v: &str) {
    let (val, name) = super::parse_grid_line_named(v);
    s.grid_column_end = val;
    s.grid_column_end_name = name;
}
fn apply_grid_row_start(s: &mut ComputedStyle, v: &str) {
    let (val, name) = super::parse_grid_line_named(v);
    s.grid_row_start = val;
    s.grid_row_start_name = name;
}
fn apply_grid_row_end(s: &mut ComputedStyle, v: &str) {
    let (val, name) = super::parse_grid_line_named(v);
    s.grid_row_end = val;
    s.grid_row_end_name = name;
}
fn apply_grid_area(s: &mut ComputedStyle, v: &str) {
    let parts: Vec<&str> = v.splitn(4, '/').collect();
    if parts.len() == 1 && super::parse_grid_line_named(parts[0].trim()).1 == v.trim() {
        s.grid_area = v.to_string();
        return;
    }

    let (rs, rs_name) = super::parse_grid_line_named(parts[0].trim());
    let (cs, cs_name) = parts
        .get(1)
        .map(|part| super::parse_grid_line_named(part.trim()))
        .unwrap_or_else(|| (0, rs_name.clone()));
    let (re, re_name) = parts
        .get(2)
        .map(|part| super::parse_grid_line_named(part.trim()))
        .unwrap_or_else(|| (0, rs_name.clone()));
    let (ce, ce_name) = parts
        .get(3)
        .map(|part| super::parse_grid_line_named(part.trim()))
        .unwrap_or_else(|| (0, cs_name.clone()));
    s.grid_area.clear();
    s.grid_row_start = rs;
    s.grid_row_start_name = rs_name;
    s.grid_column_start = cs;
    s.grid_column_start_name = cs_name;
    s.grid_row_end = re;
    s.grid_row_end_name = re_name;
    s.grid_column_end = ce;
    s.grid_column_end_name = ce_name;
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
    s.grid_auto_rows = rows.next().unwrap_or_else(GridTrackSize::auto);
    let mut columns = parsed.auto_columns.into_iter();
    s.grid_auto_columns = columns.next().unwrap_or_else(GridTrackSize::auto);
    s.grid_auto_flow = parsed.flow;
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
    d.grid_col_line_names = s.grid_col_line_names.clone();
    d.subgrid_columns = s.subgrid_columns;
}
fn copy_grid_template_rows(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().grid_template_rows = s.rare().grid_template_rows.clone();
    d.grid_row_line_names = s.grid_row_line_names.clone();
    d.subgrid_rows = s.subgrid_rows;
}
fn copy_grid_template_areas(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().grid_template_areas = s.rare().grid_template_areas.clone();
}
fn copy_grid_auto_columns(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_auto_columns = s.grid_auto_columns.clone();
    if !s.rare().grid_auto_columns_tail.is_empty() || !d.rare().grid_auto_columns_tail.is_empty() {
        d.rare_mut().grid_auto_columns_tail = s.rare().grid_auto_columns_tail.clone();
    }
}
fn copy_grid_auto_rows(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_auto_rows = s.grid_auto_rows.clone();
    if !s.rare().grid_auto_rows_tail.is_empty() || !d.rare().grid_auto_rows_tail.is_empty() {
        d.rare_mut().grid_auto_rows_tail = s.rare().grid_auto_rows_tail.clone();
    }
}
fn copy_grid_auto_flow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_auto_flow = s.grid_auto_flow;
}
fn copy_grid_column_start(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_column_start = s.grid_column_start;
    d.grid_column_start_name = s.grid_column_start_name.clone();
}
fn copy_grid_column_end(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_column_end = s.grid_column_end;
    d.grid_column_end_name = s.grid_column_end_name.clone();
}
fn copy_grid_row_start(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_row_start = s.grid_row_start;
    d.grid_row_start_name = s.grid_row_start_name.clone();
}
fn copy_grid_row_end(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.grid_row_end = s.grid_row_end;
    d.grid_row_end_name = s.grid_row_end_name.clone();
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
            final_color = background_layer_color(layer.trim()).unwrap_or(parsed.background_color);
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
        s.background_color = final_color;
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
                        || image_set_function_name(&name)));
            !image || background_image_is_valid(token)
        }))
}

fn valid_background_layers(layers: &[&str]) -> bool {
    layers.iter().enumerate().all(|(index, layer)|
        valid_background_layer(layer, index + 1 == layers.len()))
        && layers.iter().filter_map(|layer| remove_top_level_function(layer, "image-set("))
            .all(|(image_set, _)| extract_image_set_url(&image_set).is_some())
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
                            || image_set_function_name(&name))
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
    s.background_color = color;
}

fn reset_background_fields(s: &mut ComputedStyle) {
    s.background_color = Color::TRANSPARENT;
    reset_background_image_fields(s);
    s.rare_mut().additional_background_layers.clear();
    s.rare_mut().background_list_lengths[..BG_BLEND].fill(1);
    s.background_position_x = CssLength::Zero;
    s.background_position_y = CssLength::Zero;
    s.background_size = BackgroundSize::Auto;
    s.background_size_w = CssLength::Auto;
    s.background_size_h = CssLength::Auto;
    s.background_repeat = BackgroundRepeat::Repeat;
    s.background_attachment = BackgroundAttachment::Scroll;
    s.background_origin = BackgroundClip::PaddingBox;
    s.background_clip = BackgroundClip::BorderBox;
}

fn reset_background_image_fields(s: &mut ComputedStyle) {
    s.rare_mut().background_image_count = 1;
    s.background_image_url.clear();
    s.rare_mut().background_image_set_source = None;
    s.gradient_type = GradientType::None;
    s.gradient_angle = 180.0;
    s.gradient_direction = GradientDirection::Angle(180.0);
    s.gradient_radial_shape = GradientRadialShape::Ellipse;
    s.gradient_radial_size = GradientRadialSize::FarthestCorner;
    s.gradient_radial_radius_x = CssLength::Auto;
    s.gradient_radial_radius_y = CssLength::Auto;
    s.gradient_radial_position_x = CssLength::Percent(50.0);
    s.gradient_radial_position_y = CssLength::Percent(50.0);
    s.rare_mut().gradient_stops.clear();
    s.rare_mut().gradient_interpolation = None;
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
}

pub(crate) fn background_layer_from_style(style: &ComputedStyle) -> BackgroundLayer {
    BackgroundLayer {
        image_url: style.background_image_url.clone(),
        image_set_source: style.rare().background_image_set_source.clone(),
        gradient_type: style.gradient_type,
        gradient_angle: style.gradient_angle,
        gradient_direction: style.gradient_direction,
        gradient_radial_shape: style.gradient_radial_shape,
        gradient_radial_size: style.gradient_radial_size,
        gradient_radial_radius_x: style.gradient_radial_radius_x.clone(),
        gradient_radial_radius_y: style.gradient_radial_radius_y.clone(),
        gradient_radial_position_x: style.gradient_radial_position_x.clone(),
        gradient_radial_position_y: style.gradient_radial_position_y.clone(),
        gradient_stops: style.rare().gradient_stops.clone(),
        gradient_interpolation: style.rare().gradient_interpolation,
        position_x: style.background_position_x.clone(),
        position_y: style.background_position_y.clone(),
        size: style.background_size,
        size_w: style.background_size_w.clone(),
        size_h: style.background_size_h.clone(),
        repeat: style.background_repeat,
        attachment: style.background_attachment,
        origin: style.background_origin,
        clip: style.background_clip,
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
    dst.image_url = src.background_image_url.clone();
    dst.image_set_source = src.rare().background_image_set_source.clone();
    dst.gradient_type = src.gradient_type;
    dst.gradient_angle = src.gradient_angle;
    dst.gradient_direction = src.gradient_direction;
    dst.gradient_radial_shape = src.gradient_radial_shape;
    dst.gradient_radial_size = src.gradient_radial_size;
    dst.gradient_radial_radius_x = src.gradient_radial_radius_x.clone();
    dst.gradient_radial_radius_y = src.gradient_radial_radius_y.clone();
    dst.gradient_radial_position_x = src.gradient_radial_position_x.clone();
    dst.gradient_radial_position_y = src.gradient_radial_position_y.clone();
    dst.gradient_stops = src.rare().gradient_stops.clone();
    dst.gradient_interpolation = src.rare().gradient_interpolation;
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
}

fn copy_background_layer_fields(dst: &mut ComputedStyle, src: &ComputedStyle) {
    copy_background_image_fields(dst, src);
    dst.background_position_x = src.background_position_x.clone();
    dst.background_position_y = src.background_position_y.clone();
    dst.background_size = src.background_size;
    dst.background_size_w = src.background_size_w.clone();
    dst.background_size_h = src.background_size_h.clone();
    dst.background_repeat = src.background_repeat;
    dst.background_attachment = src.background_attachment;
    dst.background_origin = src.background_origin;
    dst.background_clip = src.background_clip;
}

fn copy_background_image_fields(dst: &mut ComputedStyle, src: &ComputedStyle) {
    dst.rare_mut().background_image_count = src.rare().background_image_count;
    dst.background_image_url = src.background_image_url.clone();
    dst.rare_mut().background_image_set_source = src.rare().background_image_set_source.clone();
    dst.gradient_type = src.gradient_type;
    dst.gradient_angle = src.gradient_angle;
    dst.gradient_direction = src.gradient_direction;
    dst.gradient_radial_shape = src.gradient_radial_shape;
    dst.gradient_radial_size = src.gradient_radial_size;
    dst.gradient_radial_radius_x = src.gradient_radial_radius_x.clone();
    dst.gradient_radial_radius_y = src.gradient_radial_radius_y.clone();
    dst.gradient_radial_position_x = src.gradient_radial_position_x.clone();
    dst.gradient_radial_position_y = src.gradient_radial_position_y.clone();
    dst.rare_mut().gradient_stops = src.rare().gradient_stops.clone();
    dst.rare_mut().gradient_interpolation = src.rare().gradient_interpolation;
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
        if let Some(url) = extract_image_set_url(&image_set) {
            s.background_image_url = url;
            s.rare_mut().background_image_set_source = Some(image_set);
            v_without_image = rest;
        }
    }

    if let Some((url_function, rest)) = remove_top_level_function(&v_without_image, "url(")
        && let Some((url, end)) = super::apply::parse_url_function(&url_function)
        && end == url_function.len()
    {
        s.background_image_url = url;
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
            s.background_size = size;
            s.background_size_w = width;
            s.background_size_h = height;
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
                s.background_image_url.clear();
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
                    s.background_color = c;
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
            s.background_position_x = x;
            s.background_position_y = y;
        }
    }
    if let Some(color) = background_layer_color(v) {
        s.background_color = color;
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

enum ParsedBackgroundImage {
    None,
    Url(String),
    ImageSet { url: String, source: String },
    Gradient(Box<ComputedStyle>),
}

impl ParsedBackgroundImage {
    fn apply_to_style(&self, style: &mut ComputedStyle) {
        match self {
            Self::None => {}
            Self::Url(url) => style.background_image_url = url.clone(),
            Self::ImageSet { url, source } => {
                style.background_image_url = url.clone();
                style.rare_mut().background_image_set_source = Some(source.clone());
            }
            Self::Gradient(gradient) => copy_background_image_fields(style, gradient),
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
        }
    }
}

fn parse_background_image_layer(v: &str) -> Option<ParsedBackgroundImage> {
    if super::syntax::keyword_token(v).is_some_and(|name| name.eq_ignore_ascii_case("none")) {
        return Some(ParsedBackgroundImage::None);
    }
    if is_image_set_function(v) {
        let url = extract_image_set_url(v)?;
        return Some(ParsedBackgroundImage::ImageSet {
            url,
            source: v.trim().to_string(),
        });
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
        if s.gradient_type == GradientType::None {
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

pub(super) fn background_image_is_valid(value: &str) -> bool {
    let layers = crate::css::value_parse::split_top_level_commas(value);
    !layers.is_empty()
        && layers
            .iter()
            .all(|layer| parse_background_image_layer(layer).is_some())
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
    let candidates = parse_image_set_candidates(v)?;
    if !candidates.iter().any(ImageSetCandidate::is_usable) {
        return Some(String::new());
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
        .map(|candidate| candidate.url.clone())
}

pub(crate) fn image_set_resolution_for_url(
    source: &str,
    resolved_url: &str,
    base_url: &str,
) -> Option<f32> {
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
            | CssLength::FitContentArg(_)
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
    s.background_size = size;
    s.background_size_w = size_w;
    s.background_size_h = size_h;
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
    s.background_position_x = x;
    s.background_position_y = y;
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
    s.background_position_x = values[0].clone();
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
    s.background_position_y = values[0].clone();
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
    s.background_repeat = values[0];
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
    s.background_repeat = repeat;
    let repeat = s.background_repeat;
    for layer in &mut s.rare_mut().additional_background_layers {
        layer.repeat = repeat;
    }
}
pub(crate) fn parse_background_clip_value(v: &str) -> Option<BackgroundClip> {
    let keyword = super::syntax::keyword_token(v)?;
    match keyword.as_ref() {
        value if value.eq_ignore_ascii_case("border-box") => Some(BackgroundClip::BorderBox),
        value if value.eq_ignore_ascii_case("padding-box") => Some(BackgroundClip::PaddingBox),
        value if value.eq_ignore_ascii_case("content-box") => Some(BackgroundClip::ContentBox),
        value if value.eq_ignore_ascii_case("text") => Some(BackgroundClip::Text),
        _ => None,
    }
}

pub(crate) fn parse_background_origin_value(v: &str) -> Option<BackgroundClip> {
    parse_background_clip_value(v).filter(|value| *value != BackgroundClip::Text)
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
    s.background_clip = values[0];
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
    s.background_origin = values[0];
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
    s.background_attachment = values[0];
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
    const ALLOWED: &[&str] = &[
        "normal",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "color-dodge",
        "color-burn",
        "hard-light",
        "soft-light",
        "difference",
        "exclusion",
        "hue",
        "saturation",
        "color",
        "luminosity",
    ];
    let old = s.background_blend_mode.clone();
    apply_comma_keyword_list(&mut s.background_blend_mode, v, ALLOWED);
    if s.background_blend_mode == old && s.background_blend_mode != v.trim() {
        return;
    }
    sync_background_blend_layers(s);
}

fn sync_background_blend_layers(s: &mut ComputedStyle) {
    let layers = crate::css::value_parse::split_top_level_commas(&s.background_blend_mode);
    let layer_values: Vec<String> = if layers.is_empty() {
        vec![s.background_blend_mode.clone()]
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
    crate::css::value_parse::split_top_level_commas(&style.background_blend_mode)
        .first()
        .copied()
        .unwrap_or(style.background_blend_mode.as_str())
        .trim()
        .to_string()
}

fn copy_background_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_SIZE] = s.rare().background_list_lengths[BG_SIZE];
    d.background_size = s.background_size;
    d.background_size_w = s.background_size_w.clone();
    d.background_size_h = s.background_size_h.clone();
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
            layer.size = s.background_size;
            layer.size_w = s.background_size_w.clone();
            layer.size_h = s.background_size_h.clone();
        }
    }
}
fn copy_background_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_POSITION_X..=BG_POSITION_Y]
        .copy_from_slice(&s.rare().background_list_lengths[BG_POSITION_X..=BG_POSITION_Y]);
    d.background_position_x = s.background_position_x.clone();
    d.background_position_y = s.background_position_y.clone();
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.position_x = background_source_for_slot(s, idx, BG_POSITION_X)
            .map(|src| src.position_x.clone())
            .unwrap_or_else(|| s.background_position_x.clone());
        layer.position_y = background_source_for_slot(s, idx, BG_POSITION_Y)
            .map(|src| src.position_y.clone())
            .unwrap_or_else(|| s.background_position_y.clone());
    }
}
fn copy_background_repeat(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_REPEAT] = s.rare().background_list_lengths[BG_REPEAT];
    d.background_repeat = s.background_repeat;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.repeat = background_source_for_slot(s, idx, BG_REPEAT)
            .map(|src| src.repeat)
            .unwrap_or(s.background_repeat);
    }
}
fn copy_background_clip(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_CLIP] = s.rare().background_list_lengths[BG_CLIP];
    d.background_clip = s.background_clip;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.clip = background_source_for_slot(s, idx, BG_CLIP)
            .map(|src| src.clip)
            .unwrap_or(s.background_clip);
    }
}
fn copy_background_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_ORIGIN] = s.rare().background_list_lengths[BG_ORIGIN];
    d.background_origin = s.background_origin;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.origin = background_source_for_slot(s, idx, BG_ORIGIN)
            .map(|src| src.origin)
            .unwrap_or(s.background_origin);
    }
}
fn copy_background_attachment(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_ATTACHMENT] =
        s.rare().background_list_lengths[BG_ATTACHMENT];
    d.background_attachment = s.background_attachment;
    for (idx, layer) in d
        .rare_mut()
        .additional_background_layers
        .iter_mut()
        .enumerate()
    {
        layer.attachment = background_source_for_slot(s, idx, BG_ATTACHMENT)
            .map(|src| src.attachment)
            .unwrap_or(s.background_attachment);
    }
}
fn copy_background_blend_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().background_list_lengths[BG_BLEND] = s.rare().background_list_lengths[BG_BLEND];
    d.background_blend_mode = s.background_blend_mode.clone();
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
    if (!position.is_empty() && parse_background_position_pair(&position).is_none())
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
        ParsedBackgroundImage::Url(url) => crate::types::MaskImageSource {
            url,
            ..Default::default()
        },
        ParsedBackgroundImage::ImageSet { url, source } => crate::types::MaskImageSource {
            url,
            image_set_source: Some(source),
            gradient: None,
        },
        ParsedBackgroundImage::Gradient(style) => crate::types::MaskImageSource {
            gradient: Some(std::sync::Arc::new(crate::types::GradientImage {
                source: value.to_string(),
                image: background_layer_from_style(&style),
            })),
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
    apply_keyword_list(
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
            .all(|layer| parse_background_position_pair(layer.trim()).is_some())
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
    apply_keyword_list(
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
    apply_keyword_list(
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
fn apply_mask_composite(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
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
        apply_outline_components(s, components);
    }
}
pub(super) fn apply_outline_components(s: &mut ComputedStyle, components: (CssLength, BorderStyle, Option<Color>)) {
    let (width, style, color) = components;
    let bit = crate::types::CURRENT_COLOR_OUTLINE;
    if color.is_none() {
        s.rare_mut().current_color_props |= bit;
    } else if s.rare().current_color_props & bit != 0 {
        s.rare_mut().current_color_props &= !bit;
    }
    s.outline_width = width;
    s.outline_style = style;
    s.outline_color = color.unwrap_or(s.color);
}
fn apply_outline_style(s: &mut ComputedStyle, v: &str) {
    s.outline_style = super::parse_border_style(v);
}
fn apply_outline_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.outline_color = c;
    }
}
fn apply_outline_width(s: &mut ComputedStyle, v: &str) {
    if let Some(w) = super::value_parse::parse_border_width(v) {
        s.outline_width = w;
    }
}
fn apply_outline_offset(s: &mut ComputedStyle, v: &str) {
    if let Some(w) = super::value_parse::parse_outline_offset(v) {
        s.outline_offset = w;
    }
}

fn copy_outline_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.outline_style = s.outline_style;
}
fn copy_outline_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.outline_color = s.outline_color;
}
fn copy_outline_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.outline_width = s.outline_width.clone();
}
fn copy_outline_offset(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.outline_offset = s.outline_offset.clone();
}

// ── Box shadow ──────────────────────────────────────────────────────────────

fn apply_box_shadow(s: &mut ComputedStyle, v: &str) {
    super::shadow::apply_box_shadows(s, v);
}
fn copy_box_shadow(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.box_shadow = s.box_shadow.clone();
    // Finalized parent styles have no pending values; rollback of an unfinished
    // cascade retains its parsed values until this element's finalization.
    if d.rare.is_some() || s.rare().box_shadow_values.is_some() {
        d.rare_mut().box_shadow_values = s.rare().box_shadow_values.clone();
    }
}

// ── Pointer events ──────────────────────────────────────────────────────────

fn apply_pointer_events(s: &mut ComputedStyle, v: &str) {
    s.pointer_events = match v {
        "none" => PointerEvents::None,
        "visiblePainted" => PointerEvents::VisiblePainted,
        "visibleFill" => PointerEvents::VisibleFill,
        "visibleStroke" => PointerEvents::VisibleStroke,
        "visible" => PointerEvents::Visible,
        "painted" => PointerEvents::Painted,
        "fill" => PointerEvents::Fill,
        "stroke" => PointerEvents::Stroke,
        "all" => PointerEvents::All,
        _ => PointerEvents::Auto,
    };
}
fn copy_pointer_events(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.pointer_events = s.pointer_events;
}

// ── User interaction ────────────────────────────────────────────────────────

fn apply_user_select(s: &mut ComputedStyle, v: &str) {
    s.user_select = match v {
        "none" => UserSelect::None,
        "text" => UserSelect::Text,
        "all" => UserSelect::All,
        "contain" => UserSelect::Contain,
        _ => UserSelect::Auto,
    };
}
fn apply_resize(s: &mut ComputedStyle, v: &str) {
    s.resize = match v {
        "both" => Resize::Both,
        "horizontal" => Resize::Horizontal,
        "vertical" => Resize::Vertical,
        "block" => Resize::Block,
        "inline" => Resize::Inline,
        _ => Resize::None,
    };
}

fn copy_user_select(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.user_select = s.user_select;
}
fn copy_resize(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.resize = s.resize;
}

// ── Object fit/position ─────────────────────────────────────────────────────

fn apply_object_fit(s: &mut ComputedStyle, v: &str) {
    s.object_fit = match v.to_ascii_lowercase().as_str() {
        "contain" => ObjectFit::Contain,
        "cover" => ObjectFit::Cover,
        "none" => ObjectFit::None,
        "scale-down" => ObjectFit::ScaleDown,
        _ => ObjectFit::Fill,
    };
}
fn apply_object_position(s: &mut ComputedStyle, v: &str) {
    if let Some((x, y)) = parse_object_position_pair(v) {
        s.object_position_x = x;
        s.object_position_y = y;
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
    s.aspect_ratio = components.and_then(|(w, h)| (w > 0.0 && h > 0.0).then_some(w / h));
    s.aspect_ratio_auto = has_auto;
    if let Some(components) = components {
        s.rare_mut().aspect_ratio_components = Some(components);
    } else if let Some(rare) = s.rare.as_mut() {
        rare.aspect_ratio_components = None;
    }
}

fn copy_object_fit(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.object_fit = s.object_fit;
}
fn copy_object_position(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.object_position_x = s.object_position_x.clone();
    d.object_position_y = s.object_position_y.clone();
}
fn copy_aspect_ratio(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.aspect_ratio = s.aspect_ratio;
    d.aspect_ratio_auto = s.aspect_ratio_auto;
    if let Some(components) = s.rare().aspect_ratio_components {
        d.rare_mut().aspect_ratio_components = Some(components);
    } else if let Some(rare) = d.rare.as_mut() {
        rare.aspect_ratio_components = None;
    }
}

// ── Transform / filter ──────────────────────────────────────────────────────

fn apply_transform(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_css_transform_checked(v) {
        s.transform = if v.trim().eq_ignore_ascii_case("none") {
            String::new()
        } else {
            v.to_string()
        };
        s.css_transform = transform;
    }
}
fn apply_individual_translate(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_individual_translate(v) {
        s.css_translate = transform;
    }
}
fn apply_individual_rotate(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_individual_rotate(v) {
        s.css_rotate = transform;
    }
}
fn apply_individual_scale(s: &mut ComputedStyle, v: &str) {
    if let Some(transform) = super::parse_individual_scale(v) {
        s.css_scale = transform;
    }
}
fn apply_transform_box(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.transform_box,
        v,
        &[
            "content-box",
            "border-box",
            "fill-box",
            "stroke-box",
            "view-box",
        ],
    );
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
        s.perspective = value.to_string();
    }
}
fn apply_perspective_origin(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if let Some((x, y)) = parse_object_position_pair(value) {
        s.rare_mut().perspective_origin = Some(std::sync::Arc::new([x, y]));
    }
}
fn apply_backface_visibility(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(&mut s.backface_visibility, v, &["visible", "hidden"]);
}
fn apply_filter(s: &mut ComputedStyle, v: &str) {
    let Some(filters) = super::parse_css_filter_checked(v, s.color) else {
        return;
    };
    s.rare_mut().filter = v.to_string();
    s.css_filter = filters;
}
fn apply_backdrop_filter(s: &mut ComputedStyle, v: &str) {
    if super::parse_css_filter_checked(v, s.color).is_none() {
        return;
    }
    s.rare_mut().backdrop_filter = v.to_string();
}

fn copy_transform(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.transform = s.transform.clone();
    d.css_transform = s.css_transform.clone();
}
fn copy_individual_translate(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.css_translate = s.css_translate.clone();
}
fn copy_individual_rotate(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.css_rotate = s.css_rotate.clone();
}
fn copy_individual_scale(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.css_scale = s.css_scale.clone();
}
fn copy_transform_box(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.transform_box = s.transform_box.clone();
}
fn copy_transform_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().transform_origin = s.rare().transform_origin.clone();
}
fn copy_transform_style_3d(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.transform_style_3d = s.transform_style_3d.clone();
}
fn copy_perspective(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.perspective = s.perspective.clone();
}
fn copy_perspective_origin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().perspective_origin = s.rare().perspective_origin.clone();
}
fn copy_backface_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.backface_visibility = s.backface_visibility.clone();
}
fn copy_filter(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.rare_mut().filter = s.rare().filter.clone();
    d.css_filter = s.css_filter.clone();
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
    let rare = s.rare_mut();
    rare.animations = animations;
    rare.animation_longhands = Some(Box::new(longhands));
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
    s.will_change = v.to_string();
    s.will_change_transform = transform;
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
        transform |= ["transform", "translate", "rotate", "scale"]
            .iter()
            .any(|property| name.eq_ignore_ascii_case(property));
        stacking |= ["opacity", "isolation", "mix-blend-mode", "z-index", "clip-path",
            "filter", "backdrop-filter"]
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
}
fn copy_will_change(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.will_change = s.will_change.clone();
    d.will_change_transform = s.will_change_transform;
    if s.rare().will_change_stacking || d.rare().will_change_stacking {
        d.rare_mut().will_change_stacking = s.rare().will_change_stacking;
    }
    if s.rare().will_change_filter_containing_block || d.rare().will_change_filter_containing_block {
        d.rare_mut().will_change_filter_containing_block = s.rare().will_change_filter_containing_block;
    }
}

// ── Unicode-bidi & writing ──────────────────────────────────────────────────

fn apply_unicode_bidi(s: &mut ComputedStyle, v: &str) {
    s.unicode_bidi = match v {
        "normal" => UnicodeBidi::Normal,
        "embed" => UnicodeBidi::Embed,
        "bidi-override" => UnicodeBidi::Override,
        "isolate" => UnicodeBidi::Isolate,
        "isolate-override" => UnicodeBidi::IsolateOverride,
        "plaintext" => UnicodeBidi::Plaintext,
        _ => UnicodeBidi::Normal,
    };
}
fn apply_writing_mode(s: &mut ComputedStyle, v: &str) {
    s.writing_mode = match v {
        "vertical-rl" => WritingMode::VerticalRL,
        "vertical-lr" => WritingMode::VerticalLR,
        "sideways-rl" => WritingMode::SidewaysRL,
        "sideways-lr" => WritingMode::SidewaysLR,
        _ => WritingMode::HorizontalTB,
    };
}
fn apply_text_orientation(s: &mut ComputedStyle, v: &str) {
    s.text_orientation = match v {
        "mixed" => TextOrientation::Mixed,
        "upright" => TextOrientation::Upright,
        "sideways" => TextOrientation::Sideways,
        _ => return,
    };
}
fn apply_text_combine_upright(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if value == "none" || value == "all" || value == "digits" {
        s.text_combine_upright = value.to_string();
        return;
    }
    if let Some(rest) = value.strip_prefix("digits ") {
        if rest.parse::<u8>().is_ok_and(|n| (2..=4).contains(&n)) {
            s.text_combine_upright = value.to_string();
        }
    }
}

fn copy_unicode_bidi(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.unicode_bidi = s.unicode_bidi;
}
fn copy_writing_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.writing_mode = s.writing_mode;
}
fn copy_text_orientation(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_orientation = s.text_orientation;
}
fn copy_text_combine_upright(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.text_combine_upright.clone_from(&s.text_combine_upright);
}

// ── Hyphens / tab-size / text extras ────────────────────────────────────────

fn apply_tab_size(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = super::value_parse::parse_tab_size(v) {
        if s.rare().tab_size != value {
            s.rare_mut().tab_size = value;
        }
    }
}

pub(crate) fn finalize_tab_size(s: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    if let TabSize::Length(length) = &s.rare().tab_size {
        let computed = TabSize::Length(CssLength::Px(resolve(length).max(0.0)));
        if s.rare().tab_size != computed {
            s.rare_mut().tab_size = computed;
        }
    }
}
fn apply_hyphens(s: &mut ComputedStyle, v: &str) {
    s.hyphens = match v {
        "none" => Hyphens::None,
        "manual" => Hyphens::Manual,
        "auto" => Hyphens::Auto,
        _ => Hyphens::Manual,
    };
}
fn apply_widows(s: &mut ComputedStyle, v: &str) {
    if let Some(n) = super::calc::parse_positive_integer(v) {
        s.widows = n;
    }
}
fn apply_orphans(s: &mut ComputedStyle, v: &str) {
    if let Some(n) = super::calc::parse_positive_integer(v) {
        s.orphans = n;
    }
}

fn copy_tab_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().tab_size != s.rare().tab_size {
        d.rare_mut().tab_size = s.rare().tab_size.clone();
    }
}
fn copy_hyphens(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.hyphens = s.hyphens;
}
fn copy_widows(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.widows = s.widows;
}
fn copy_orphans(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.orphans = s.orphans;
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
        if let (Some(thumb), Some(track)) = (parse_color(thumb), parse_color(track)) {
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
fn apply_caret_color(s: &mut ComputedStyle, v: &str) {
    s.caret_color = if v == "auto" { None } else { parse_color(v) };
}

fn copy_scrollbar_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scrollbar_thumb_color = s.scrollbar_thumb_color;
    d.scrollbar_track_color = s.scrollbar_track_color;
}
fn copy_scrollbar_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scrollbar_width = s.scrollbar_width.clone();
}
fn copy_scrollbar_gutter(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scrollbar_gutter = s.scrollbar_gutter.clone();
}
fn copy_caret_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.caret_color = s.caret_color;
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
        parent.small_caps = true;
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
        assert!(child.small_caps);
        child.rare_mut().content = "retained non-inherited field".into();
        child.inherit_from(&ComputedStyle::default());
        assert_eq!(child.rare().svg_stroke_width, None);
        assert!(child.rare().font_variation_settings.is_empty());
        assert!(child.rare().font_feature_settings.is_empty());
        assert_eq!(child.rare().quotes, CssQuotes::Auto);
        assert!(!child.small_caps);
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
    s.container_type = match v {
        "size" => ContainerType::Size,
        "inline-size" => ContainerType::InlineSize,
        _ => ContainerType::Normal,
    };
}
fn apply_container_name(s: &mut ComputedStyle, v: &str) {
    s.container_name = v.to_string();
}
fn apply_container(s: &mut ComputedStyle, v: &str) {
    if let Some(slash) = v.find('/') {
        s.container_name = v[..slash].trim().to_string();
        apply_container_type(s, v[slash + 1..].trim());
    } else {
        match v {
            "size" | "inline-size" => apply_container_type(s, v),
            _ => s.container_name = v.to_string(),
        }
    }
}

fn copy_container_type(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.container_type = s.container_type;
}
fn copy_container_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.container_name = s.container_name.clone();
}

// ── Clip ────────────────────────────────────────────────────────────────────

fn apply_clip(s: &mut ComputedStyle, v: &str) {
    if v == "auto" || v == "none" {
        s.clip_rect = None;
    } else if let Some(inner) = v.strip_prefix("rect(").and_then(|sv| sv.strip_suffix(')')) {
        let parts: Vec<&str> = if inner.contains(',') {
            inner.split(',').map(|sv| sv.trim()).collect()
        } else {
            inner.split_whitespace().collect()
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
            s.clip_rect = Some([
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
            "content-box" => Some(ClipPathBox::Content),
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
                "inset(", "xywh(", "rect(", "circle(", "ellipse(", "polygon(",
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
        s.clip_path = ClipPath::default();
        s.clip_path.kind = ClipPathKind::Box;
    } else if let Some(path) = parsed_path {
        s.clip_path = ClipPath::default();
        s.clip_path.kind = ClipPathKind::Path;
        s.rare_mut().clip_path_data = Some(path);
    } else if let Some((insets, round)) = parsed_inset {
        s.clip_path = ClipPath::default();
        s.clip_path.kind = ClipPathKind::Inset;
        s.clip_path.inset_top = insets[0].clone();
        s.clip_path.inset_right = insets[1].clone();
        s.clip_path.inset_bottom = insets[2].clone();
        s.clip_path.inset_left = insets[3].clone();
        if let Some(round) = round {
            s.rare_mut().clip_path_inset_round = Some(round);
        }
    } else if let Some(radial) = parsed_radial {
        s.clip_path = radial;
    } else if let Some(polygon) = parsed_polygon {
        s.clip_path = polygon;
    } else {
        s.clip_path = ClipPath::default();
    }
    if let Some(reference_box) = reference_box {
        s.clip_path.reference_box = reference_box;
    }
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
            [one] => {
                let radius = extent(one)?;
                (radius.clone(), radius)
            }
            [x, y] => (
                ShapeRadius::Length(parse_clip_nonnegative_length(x)?),
                ShapeRadius::Length(parse_clip_nonnegative_length(y)?),
            ),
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
    for token in tokens {
        parse_clip_path_length(token)?;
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
            | CssLength::FitContentArg(_)
    ))
    .then_some(length)
}

fn parse_css_clip_path_data(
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
    let path = crate::svg::path::parse_path_data(&path_data)?;
    (path.len() > 0).then(|| (std::sync::Arc::new(path), rule))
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
    d.clip_rect = s.clip_rect;
}
fn copy_clip_path(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.clip_path = s.clip_path.clone();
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
fn apply_line_clamp(s: &mut ComputedStyle, v: &str) {
    if let Some(lines) = super::value_parse::parse_line_clamp(v) {
        s.line_clamp = lines;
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
    d.line_clamp = s.line_clamp;
}

// ── Multi-column ────────────────────────────────────────────────────────────

fn apply_column_count(s: &mut ComputedStyle, v: &str) {
    if let Some(count) = super::value_parse::parse_column_count(v) {
        s.column_count = count;
    }
}
fn apply_column_width(s: &mut ComputedStyle, v: &str) {
    if let Some(width) = super::value_parse::parse_column_width(v) {
        s.column_width = width;
    }
}
fn apply_columns(s: &mut ComputedStyle, v: &str) {
    let Some((count, width)) = super::value_parse::parse_columns(v) else { return; };
    s.column_count = count;
    s.column_width = width;
}
fn apply_column_rule(s: &mut ComputedStyle, v: &str) {
    super::apply_border_side_shorthand(
        v,
        &mut s.column_rule_width,
        &mut s.column_rule_style,
        &mut s.column_rule_color,
    );
}
fn apply_column_rule_width(s: &mut ComputedStyle, v: &str) {
    s.column_rule_width = parse_length(v);
}
fn apply_column_rule_style(s: &mut ComputedStyle, v: &str) {
    s.column_rule_style = super::parse_border_style(v);
}
fn apply_column_rule_color(s: &mut ComputedStyle, v: &str) {
    if let Some(c) = parse_color(v) {
        s.column_rule_color = c;
    }
}
fn apply_column_fill(s: &mut ComputedStyle, v: &str) {
    s.column_fill = v == "balance";
}
fn apply_column_span(s: &mut ComputedStyle, v: &str) {
    s.column_span_all = v == "all";
}

fn copy_column_count(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_count = s.column_count;
}
fn copy_column_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_width = s.column_width.clone();
}
fn copy_column_rule_width(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_rule_width = s.column_rule_width.clone();
}
fn copy_column_rule_style(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_rule_style = s.column_rule_style;
}
fn copy_column_rule_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_rule_color = s.column_rule_color;
}
fn copy_column_fill(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_fill = s.column_fill;
}
fn copy_column_span(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.column_span_all = s.column_span_all;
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
    let value = v.trim();
    if super::parse_overflow_clip_margin(value).is_some() {
        s.overflow_clip_margin = value.to_string();
    }
}
fn apply_overscroll_behavior(s: &mut ComputedStyle, v: &str) {
    let val = super::parse_overscroll(v.split_whitespace().next().unwrap_or("auto"));
    s.overscroll_behavior_x = val;
    s.overscroll_behavior_y = val;
}
fn apply_overscroll_behavior_x(s: &mut ComputedStyle, v: &str) {
    s.overscroll_behavior_x = super::parse_overscroll(v);
}
fn apply_overscroll_behavior_y(s: &mut ComputedStyle, v: &str) {
    s.overscroll_behavior_y = super::parse_overscroll(v);
}
fn apply_isolation(s: &mut ComputedStyle, v: &str) {
    s.isolation = v == "isolate";
}
fn apply_mix_blend_mode(s: &mut ComputedStyle, v: &str) {
    s.mix_blend_mode = match v {
        "multiply" => MixBlendMode::Multiply,
        "screen" => MixBlendMode::Screen,
        "overlay" => MixBlendMode::Overlay,
        "darken" => MixBlendMode::Darken,
        "lighten" => MixBlendMode::Lighten,
        "color-dodge" => MixBlendMode::ColorDodge,
        "color-burn" => MixBlendMode::ColorBurn,
        "hard-light" => MixBlendMode::HardLight,
        "soft-light" => MixBlendMode::SoftLight,
        "difference" => MixBlendMode::Difference,
        "exclusion" => MixBlendMode::Exclusion,
        "hue" => MixBlendMode::Hue,
        "saturation" => MixBlendMode::Saturation,
        "color" => MixBlendMode::Color,
        "luminosity" => MixBlendMode::Luminosity,
        _ => MixBlendMode::Normal,
    };
}
fn apply_interpolate_size(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.interpolate_size,
        v,
        &["numeric-only", "allow-keywords"],
    );
}
fn apply_margin_trim(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.margin_trim,
        v,
        &[
            "none",
            "block",
            "block-start",
            "block-end",
            "inline",
            "inline-start",
            "inline-end",
        ],
    );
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
}
fn apply_position_anchor(s: &mut ComputedStyle, v: &str) {
    apply_raw_or_keyword(&mut s.position_anchor, v, &["auto"]);
}
fn apply_view_transition_name(s: &mut ComputedStyle, v: &str) {
    apply_custom_ident_or_none(&mut s.view_transition_name, v);
}
fn apply_animation_timeline(s: &mut ComputedStyle, v: &str) {
    apply_raw_or_keyword(&mut s.animation_timeline, v, &["auto", "none"]);
}
fn apply_scroll_timeline(s: &mut ComputedStyle, v: &str) {
    apply_raw_or_keyword(&mut s.scroll_timeline, v, &["none"]);
}
fn apply_offset_path(s: &mut ComputedStyle, v: &str) {
    apply_raw_or_keyword(&mut s.offset_path, v, &["none"]);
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

fn apply_appearance(s: &mut ComputedStyle, v: &str) {
    apply_keyword_list(
        &mut s.appearance,
        v,
        &[
            "auto",
            "none",
            "textfield",
            "menulist-button",
            "button",
            "checkbox",
            "radio",
            "searchfield",
            "textarea",
            "meter",
            "progress-bar",
        ],
    );
}

fn copy_scroll_behavior(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_behavior = s.scroll_behavior;
}
fn copy_overflow_anchor(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_anchor = s.overflow_anchor.clone();
}
fn copy_overflow_clip_margin(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overflow_clip_margin = s.overflow_clip_margin.clone();
}
fn copy_overscroll_behavior_x(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overscroll_behavior_x = s.overscroll_behavior_x;
}
fn copy_overscroll_behavior_y(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.overscroll_behavior_y = s.overscroll_behavior_y;
}
fn copy_isolation(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.isolation = s.isolation;
}
fn copy_mix_blend_mode(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.mix_blend_mode = s.mix_blend_mode;
}
fn copy_interpolate_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.interpolate_size.clone_from(&s.interpolate_size);
}
fn copy_margin_trim(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.margin_trim = s.margin_trim.clone();
}
fn copy_anchor_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.anchor_name = s.anchor_name.clone();
}
fn copy_position_anchor(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.position_anchor = s.position_anchor.clone();
}
fn copy_view_transition_name(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.view_transition_name = s.view_transition_name.clone();
}
fn copy_animation_timeline(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.animation_timeline = s.animation_timeline.clone();
}
fn copy_scroll_timeline(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.scroll_timeline = s.scroll_timeline.clone();
}
fn copy_offset_path(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.offset_path = s.offset_path.clone();
}
fn copy_field_sizing(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.field_sizing = s.field_sizing.clone();
}
fn copy_appearance(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.appearance = s.appearance.clone();
}
fn copy_forced_color_adjust(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.forced_color_adjust.clone_from(&s.forced_color_adjust);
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
        s.color_scheme = value.to_string();
    }
}

fn copy_color_scheme(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.color_scheme.clone_from(&s.color_scheme);
}

fn apply_forced_color_adjust(s: &mut ComputedStyle, v: &str) {
    let value = v.trim();
    if matches!(value, "auto" | "none" | "preserve-parent-color") {
        s.forced_color_adjust = value.to_string();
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
    s.contain_size = size;
    s.contain_inline_size = inline_size;
    s.contain_layout = layout;
    s.contain_style = style;
    s.contain_paint = paint;
    if !serialized.is_empty() || !s.rare().contain.is_empty() {
        s.rare_mut().contain = serialized;
    }
}

fn copy_contain(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.contain_layout = s.contain_layout;
    d.contain_paint = s.contain_paint;
    d.contain_size = s.contain_size;
    d.contain_inline_size = s.contain_inline_size;
    d.contain_style = s.contain_style;
    if !s.rare().contain.is_empty() || !d.rare().contain.is_empty() {
        d.rare_mut().contain = s.rare().contain.clone();
    }
}

fn apply_content_visibility(s: &mut ComputedStyle, v: &str) {
    s.content_visibility = match v.trim() {
        "visible" => ContentVisibility::Visible,
        "auto" => ContentVisibility::Auto,
        "hidden" => ContentVisibility::Hidden,
        _ => return,
    };
}

fn copy_content_visibility(d: &mut ComputedStyle, s: &ComputedStyle) {
    d.content_visibility = s.content_visibility;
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
    if axis.is_width(s.writing_mode) {
        (
            &s.contain_intrinsic_width,
            s.rare().contain_intrinsic_width_auto,
        )
    } else {
        (
            &s.contain_intrinsic_height,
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
    if axis.is_width(s.writing_mode) {
        s.contain_intrinsic_width = length;
        if s.rare().contain_intrinsic_width_auto != auto {
            s.rare_mut().contain_intrinsic_width_auto = auto;
        }
    } else {
        s.contain_intrinsic_height = length;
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
    let mut words = v.split_whitespace();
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
    let mut words = v.split_whitespace();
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
    let Some(l) = sizing.map_or_else(|| Some(parse_length(v)),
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
    super::apply_shorthand_4(
        v,
        &mut s.top,
        &mut s.right,
        &mut s.bottom,
        &mut s.left,
        parse_length,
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

fn apply_mask_type(s: &mut ComputedStyle, v: &str) {
    if let Some(value) = crate::types::SvgMaskType::parse(v)
        && s.rare().svg_mask_type != value {
        s.rare_mut().svg_mask_type = value;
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
